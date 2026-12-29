// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTimeoutPreemptively;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.net.URI;
import java.nio.charset.StandardCharsets;
import java.nio.file.FileVisitResult;
import java.nio.file.Files;
import java.nio.file.LinkOption;
import java.nio.file.Path;
import java.nio.file.SimpleFileVisitor;
import java.nio.file.StandardCopyOption;
import java.nio.file.attribute.BasicFileAttributes;
import java.nio.file.attribute.PosixFilePermissions;
import java.time.Duration;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.TreeSet;
import java.util.regex.Pattern;
import java.util.zip.GZIPOutputStream;
import org.junit.jupiter.api.Assumptions;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

/**
 * The JVM host against the shared file-safety cases (specs/021 contracts/host-file-safety.md
 * FS-12): every {@code replace-only} case that applies here, with {@link FhMigratePaths}, {@link
 * FhAtomicOutput} and {@link FhEngine#migrateFile}. The runner mirrors the engine's
 * (crates/fair-bioheaders-tools/tests/file_safety.rs) and the JS host's.
 */
class FileSafetyTest {
    private static final Path REPO = Path.of("").toAbsolutePath().resolve(System.getProperty("fhcore.repo", "../../.."));
    private static final String OS = System.getProperty("os.name").toLowerCase(java.util.Locale.ROOT);
    private static final boolean WINDOWS = OS.contains("windows");
    private static final boolean LINUX = OS.contains("linux");
    private static final boolean UTF8_NAMES = System.getProperty("sun.jnu.encoding", "UTF-8").equalsIgnoreCase("UTF-8") || WINDOWS;
    private static final ObjectMapper JSON = new ObjectMapper();

    @TempDir
    Path temporary;

    private FhEngine engine;
    private byte[] migrates;
    private byte[] migrated;

    private void load() throws Exception {
        engine = FhCore.load().engine();
        migrates = Files.readAllBytes(REPO.resolve("examples/example.fhr.fasta"));
        migrated = engine.migrate(migrates).data();
    }

    /** What a call did: the result class, the roles its message names, and the message. */
    private record Outcome(String result, TreeSet<String> roles, String message) {
        static final Outcome OK = new Outcome("ok", new TreeSet<>(), "");
    }

    private record Entry(String kind, int mode, byte[] bytes, String link) {
        boolean same(Entry o) {
            return o != null && kind.equals(o.kind) && mode == o.mode && java.util.Arrays.equals(bytes, o.bytes)
                    && java.util.Objects.equals(link, o.link);
        }
    }

    private static Entry entry(Path p) throws IOException {
        if (!Files.exists(p, LinkOption.NOFOLLOW_LINKS)) {
            return null;
        }
        int mode = WINDOWS || p.getFileSystem() != java.nio.file.FileSystems.getDefault() ? 0 : (int) Files.getAttribute(p, "unix:mode", LinkOption.NOFOLLOW_LINKS) & 07777;
        if (Files.isSymbolicLink(p)) {
            return new Entry("link", mode, null, Files.readSymbolicLink(p).toString());
        }
        if (Files.isDirectory(p)) {
            return new Entry("dir", mode, null, null);
        }
        return Files.isRegularFile(p) ? new Entry("file", mode, Files.readAllBytes(p), null) : new Entry("other", mode, null, null);
    }

    private static Map<Path, Entry> tree(Path dir) throws IOException {
        Map<Path, Entry> out = new TreeMap<>();
        Files.walkFileTree(dir, new SimpleFileVisitor<>() {
            @Override
            public FileVisitResult visitFile(Path p, BasicFileAttributes a) throws IOException {
                out.put(p, entry(p));
                return FileVisitResult.CONTINUE;
            }

            @Override
            public FileVisitResult preVisitDirectory(Path p, BasicFileAttributes a) throws IOException {
                if (!p.equals(dir)) {
                    out.put(p, entry(p));
                }
                return FileVisitResult.CONTINUE;
            }
        });
        return out;
    }

    private static Path at(Path dir, JsonNode name) {
        if (name.isTextual()) {
            return dir.resolve(name.asText());
        }
        assertTrue(name.has("absolute"), "a name this host cannot have: " + name);
        return Path.of(name.get("absolute").asText());
    }

    private static int mode(JsonNode step) {
        return step.has("mode") ? Integer.parseInt(step.get("mode").asText().substring(2), 8) : -1;
    }

    private static void setUp(Path dir, JsonNode steps) throws Exception {
        for (JsonNode step : steps) {
            Path p = at(dir, step.get("path"));
            switch (step.get("op").asText()) {
                case "dir" -> Files.createDirectory(p);
                case "file" -> Files.writeString(p, step.get("bytes").asText());
                case "symlink" -> Files.createSymbolicLink(p, step.get("to").isTextual()
                        ? Path.of(step.get("to").asText()) : at(dir, step.get("to")));
                case "hardlink" -> Files.createLink(p, at(dir, step.get("to")));
                case "fifo" -> assertEquals(0, new ProcessBuilder("mkfifo", p.toString()).start().waitFor());
                case "device" -> Files.createSymbolicLink(p, Path.of("/dev/null"));
                case "readonly-attr" -> Files.setAttribute(p, "dos:readonly", true);
                case "chmod" -> { }
                default -> throw new AssertionError("unknown step " + step);
            }
            if (mode(step) >= 0) {
                Files.setAttribute(p, "unix:mode", (int) Files.getAttribute(p, "unix:mode") & ~07777 | mode(step));
                assertEquals(mode(step), entry(p).mode(), "the file system did not keep the mode");
            }
        }
    }

    private boolean holds(String tag) throws IOException {
        return switch (tag) {
            case "unix" -> !WINDOWS;
            case "linux" -> LINUX;
            case "macos" -> OS.contains("mac");
            case "windows" -> WINDOWS;
            // A name that is not text is refused (FS-9; its own test below).
            case "non-utf8", "windows-surrogate" -> false;
            case "needs-symlink-privilege" -> {
                Path link = temporary.resolve("can-link");
                try {
                    Files.createSymbolicLink(link, Path.of("target"));
                    Files.delete(link);
                    yield true;
                } catch (IOException | UnsupportedOperationException e) {
                    // Only a Windows user may lack the privilege; CI's has it, so no case is
                    // left out there unnoticed.
                    assertTrue(WINDOWS && System.getenv("CI") == null, "no symbolic links here: " + e);
                    yield false;
                }
            }
            case "root-skips" -> !WINDOWS && !"root".equals(System.getProperty("user.name"));
            case "race", "unicode-version-sensitive" -> true;
            default -> throw new AssertionError("unknown tag " + tag);
        };
    }

    private static final Pattern ROLE = Pattern.compile("(?:^|and )the (input|output|report|patch|ledger \\d+) ");

    private static Outcome outcome(FhException e) {
        TreeSet<String> roles = new TreeSet<>();
        var m = ROLE.matcher(String.valueOf(e.getMessage()));
        while (m.find()) {
            roles.add(m.group(1));
        }
        String result = e.code() == 5 ? "state" : e.code() == 6 ? "io" : String.valueOf(e.reason());
        return new Outcome(result, roles, String.valueOf(e.getMessage()));
    }

    private void replace(Path input) throws IOException {
        Path fresh = input.resolveSibling("replacement");
        Files.write(fresh, Files.readAllBytes(input));
        // Windows tells files apart by their times here (no file key).
        Files.setLastModifiedTime(fresh, java.nio.file.attribute.FileTime.fromMillis(1_000_000_000_000L));
        if (!WINDOWS) {
            Files.move(fresh, input, StandardCopyOption.REPLACE_EXISTING);
            return;
        }
        // Windows renames nothing over an open file, but lets it be moved away.
        Path old = input.resolveSibling("replaced");
        Files.move(input, old);
        Files.move(fresh, input);
        Files.delete(old);
    }

    private Outcome perform(Path dir, JsonNode c, Map<Path, Entry> before) throws Exception {
        JsonNode call = c.get("call");
        switch (call.get("op").asText()) {
            case "check-paths" -> {
                JsonNode roles = call.get("roles");
                List<Path> ledgers = new ArrayList<>();
                roles.fieldNames().forEachRemaining(r -> {
                    if (r.startsWith("ledger ")) {
                        ledgers.add(at(dir, roles.get(r)));
                    }
                });
                java.util.function.Function<String, Path> of = r -> roles.has(r) ? at(dir, roles.get(r)) : null;
                FhMigratePaths.check(of.apply("input"), of.apply("output"), of.apply("report"), ledgers, of.apply("patch"));
            }
            case "atomic-write" -> {
                try (FhAtomicOutput out = FhAtomicOutput.create(at(dir, call.get("target")))) {
                    List<Path> made = new ArrayList<>(tree(dir).keySet());
                    made.removeAll(before.keySet());
                    assertEquals(List.of(out.temporary()), made);
                    // FS-5: beside the target, `.NAME.fhmigrate-XXXXXX`, NAME cut.
                    var m = Pattern.compile("\\.(.*)\\.fhmigrate-[a-z0-9]{6}").matcher(out.temporary().getFileName().toString());
                    assertTrue(m.matches(), out.temporary().toString());
                    String name = m.group(1);
                    assertTrue(name.codePointCount(0, name.length()) <= 64
                            && name.getBytes(StandardCharsets.UTF_8).length <= 128, name);
                    out.write(call.get("bytes").asText().getBytes(StandardCharsets.UTF_8));
                    if (call.get("commit").asBoolean()) {
                        out.commit();
                    }
                }
            }
            case "migrate-file" -> {
                Path input = at(dir, call.get("input"));
                Path output = at(dir, call.get("output"));
                String hook = c.path("hook").asText("");
                int[] done = {0};
                engine.moments = moment -> {
                    try {
                        if (hook.equals("replace-input-after-check") && moment.equals("before-open")
                                || hook.equals("replace-input-between-passes") && moment.equals("between-passes")) {
                            replace(input);
                            done[0]++;
                        } else if (hook.equals("make-output-the-input-before-commit") && moment.equals("before-commit")) {
                            Files.deleteIfExists(output);
                            Files.createSymbolicLink(output, input);
                            done[0]++;
                        }
                    } catch (IOException e) {
                        throw new AssertionError(e);
                    }
                };
                String r;
                Exception thrown = null;
                try {
                    r = engine.migrateFile(input, output, FhCore.C_AUTO, null, 1 << 16);
                } catch (Exception e) {
                    thrown = e;
                    throw e;
                } finally {
                    engine.moments = moment -> { };
                    int expected = hook.isEmpty() ? 0 : 1;
                    if (done[0] != expected) {
                        // Also when the call failed, whose error stays visible as the cause.
                        throw new AssertionError("the hook ran " + done[0] + " times, not " + expected, thrown);
                    }
                }
                if (inputChanged(r)) {
                    return new Outcome("input-changed", new TreeSet<>(), r);
                }
                boolean wanted = call.get("migrates").asBoolean();
                assertEquals(wanted ? "migrated" : "unchanged", FhStripStream.stringOf(r, "status"));
                if (wanted) {
                    assertArrayEquals(migrated, Files.readAllBytes(output));
                }
            }
            default -> throw new AssertionError("unknown call " + call);
        }
        return Outcome.OK;
    }

    private static boolean inputChanged(String document) throws IOException {
        JsonNode r = JSON.readTree(document);
        return r.get("status").asText().equals("refused") && r.get("diagnostics").size() == 1
                && r.get("diagnostics").get(0).get("code").asText().equals("MIGRATE.input-changed");
    }

    private List<String> differences(Path dir, JsonNode c, Map<Path, Entry> before, Outcome outcome) throws IOException {
        List<String> out = new ArrayList<>();
        JsonNode expect = c.get("expect");
        if (!outcome.result().equals(expect.get("result").asText())) {
            out.add("result " + outcome.result() + ", expected " + expect.get("result") + " (" + outcome.message() + ")");
        }
        if (expect.has("roles")) {
            TreeSet<String> roles = new TreeSet<>();
            expect.get("roles").forEach(r -> roles.add(r.asText()));
            if (!roles.equals(outcome.roles())) {
                out.add("roles " + outcome.roles() + ", expected " + roles);
            }
        }
        for (Path p : tree(dir).keySet()) {
            if (p.getFileName().toString().matches("\\..*\\.fh(migrate|strip).*")) {
                out.add("temporary file left: " + p);
            }
        }
        for (JsonNode check : expect.path("fs")) {
            Path p = at(dir, check.get("path"));
            Entry now = entry(p);
            if (check.path("unchanged").asBoolean() && (now == null || !now.same(before.get(p)))) {
                out.add(p + " changed");
            }
            if (check.has("exists") && check.get("exists").asBoolean() != (now != null)) {
                out.add(p + " exists: " + (now != null));
            }
            if (now == null) {
                if (check.has("bytes") || check.has("mode") || check.has("is_link") || check.has("link_to")) {
                    out.add(p + " does not exist");
                }
                continue;
            }
            if (check.has("bytes") && !Files.readString(p).equals(check.get("bytes").asText())) {
                out.add(p + " has other bytes");
            }
            if (mode(check) >= 0 && now.mode() != mode(check)) {
                out.add(p + " has mode " + Integer.toOctalString(now.mode()));
            }
            if (check.has("is_link") && check.get("is_link").asBoolean() != now.kind().equals("link")) {
                out.add(p + " is a " + now.kind());
            }
            if (check.has("link_to") && !Path.of(check.get("link_to").asText()).toString().equals(now.link())) {
                out.add(p + " links to " + now.link());
            }
        }
        return out;
    }

    @Test
    void everyCaseThatAppliesHerePasses() throws Exception {
        FhCoreTest.need(UTF8_NAMES, "a JVM whose file names are UTF-8 (sun.jnu.encoding)");
        load();
        JsonNode cases = JSON.readTree(REPO.resolve(
                "crates/fair-bioheaders-tools/tests/data/file-safety/cases.json").toFile()).get("cases");
        Map<String, List<String>> wrong = new TreeMap<>();
        List<String> skipped = new ArrayList<>();
        java.util.Set<String> never = new TreeSet<>(List.of("non-utf8", "windows-surrogate"));
        never.addAll(WINDOWS ? List.of("unix", "linux", "macos") : List.of("windows", LINUX ? "macos" : "linux"));
        List<String> unreasoned = new ArrayList<>();
        int ran = 0;
        int known = 0;
        for (JsonNode c : cases) {
            if (c.get("profile").asText().equals("replace-or-in-place")) {
                continue;
            }
            known++;
            String id = c.get("id").asText();
            boolean applies = true;
            for (JsonNode tag : c.get("tags")) {
                applies &= holds(tag.asText());
            }
            if (!applies) {
                skipped.add(id);
                boolean reason = false;
                for (JsonNode tag : c.get("tags")) {
                    // By the platform, or by what this user may do.
                    reason |= never.contains(tag.asText()) || (WINDOWS && tag.asText().equals("needs-symlink-privilege"))
                            || (tag.asText().equals("root-skips") && "root".equals(System.getProperty("user.name")));
                }
                if (!reason) {
                    unreasoned.add(id);
                }
                continue;
            }
            Path dir = Files.createDirectory(temporary.toRealPath().resolve(id));
            setUp(dir, c.get("setup"));
            if (c.get("call").get("op").asText().equals("migrate-file")) {
                Path input = at(dir, c.get("call").get("input"));
                if (Files.isRegularFile(input)) {
                    // In place: links to the input stay links to it.
                    Files.write(input, c.get("call").get("migrates").asBoolean() ? migrates : migrated);
                }
            }
            Map<Path, Entry> before = tree(dir);
            // A call that waits for a FIFO's other end fails by the time limit.
            Outcome outcome = assertTimeoutPreemptively(Duration.ofSeconds(60), () -> {
                try {
                    return perform(dir, c, before);
                } catch (FhException e) {
                    return outcome(e);
                }
            }, id);
            List<String> found = differences(dir, c, before, outcome);
            for (JsonNode tag : c.get("tags")) {
                if (tag.asText().equals("unicode-version-sensitive")) {
                    // The JDK's own Unicode version decides (F9): the outcome is recorded, not judged.
                    System.out.println("file safety, " + id + ", Java " + Runtime.version() + ": "
                            + (found.isEmpty() ? "as the engine" : found));
                    found.removeIf(f -> f.startsWith("result ") || f.startsWith("roles "));
                }
            }
            if (!found.isEmpty()) {
                wrong.put(id, found);
            }
            for (Map.Entry<Path, Entry> e : tree(dir).entrySet()) {
                if (e.getValue().kind().equals("dir") && !WINDOWS) {
                    Files.setPosixFilePermissions(e.getKey(), PosixFilePermissions.fromString("rwx------"));
                } else if (WINDOWS && e.getValue().kind().equals("file")) {
                    Files.setAttribute(e.getKey(), "dos:readonly", false);
                }
            }
            ran++;
        }
        System.out.println("file safety: " + ran + " cases ran, not here: " + skipped);
        assertEquals(Map.of(), wrong);
        assertTrue(known >= 67, known + " cases");
        // A case that is skipped without a reason fails (FS-12).
        assertEquals(List.of(), unreasoned);
    }

    @Test
    void aNameThatIsNotTextIsRefusedAsAnOutput() throws Exception {
        Assumptions.assumeTrue(LINUX, "file names are bytes");
        load();
        Path dir = temporary.toRealPath();
        Path a = Path.of(URI.create(dir.toUri() + "o%FF"));
        Path b = Path.of(URI.create(dir.toUri() + "o%FE"));
        Assumptions.assumeTrue(!a.equals(b), "exact names");
        Path input = Files.write(dir.resolve("in.fa"), migrates);
        for (boolean exists : new boolean[] {false, true}) {
            if (exists) {
                Files.writeString(a, "before");
            }
            assertEquals("bad-options", assertThrows(FhException.class, () -> FhMigratePaths.check(input, a)).reason());
            assertEquals("bad-options", assertThrows(FhException.class,
                    () -> FhMigratePaths.check(input, null, b, List.of(), null)).reason());
            assertEquals("bad-options", assertThrows(FhException.class, () -> FhAtomicOutput.create(a)).reason());
            assertEquals("bad-options", assertThrows(FhException.class,
                    () -> engine.migrateFile(input, a, FhCore.C_AUTO, null, 1 << 16)).reason());
        }
        assertEquals("before", Files.readString(a));
        // As an input it is read, never written.
        Files.write(a, migrates);
        engine.migrateFile(a, dir.resolve("out.fa"), FhCore.C_AUTO, null, 1 << 16);
        assertArrayEquals(migrated, Files.readAllBytes(dir.resolve("out.fa")));
    }

    @Test
    void onlyTheLastNameHasToBeText() throws Exception {
        Assumptions.assumeTrue(LINUX, "file names are bytes");
        load();
        Path dir = Files.createDirectory(Path.of(URI.create(temporary.toRealPath().toUri() + "d%FF")));
        Path input = Files.write(dir.resolve("in.fa"), migrates);
        for (int i = 0; i < 2; i++) {
            engine.migrateFile(input, dir.resolve("out.fa"), FhCore.C_AUTO, null, 1 << 16);
            assertArrayEquals(migrated, Files.readAllBytes(dir.resolve("out.fa")));
        }
        assertEquals("same-file", assertThrows(FhException.class,
                () -> FhMigratePaths.check(input, dir.resolve("New"), dir.resolve("new"), List.of(), null)).reason());
        Assumptions.assumeTrue(UTF8_NAMES, "the name U+FFFD");
        // A read role is never compared by a lossy decoding.
        Path patch = Path.of(URI.create(temporary.toRealPath().toUri() + "o%FF"));
        FhMigratePaths.check(null, Path.of(patch.toString()), null, List.of(), patch);
    }

    @Test
    void aFileSystemWithoutPosixOrDosAttributesWorks() throws Exception {
        load();
        Path input = Files.write(temporary.resolve("in.fa"), migrates);
        URI zip = URI.create("jar:" + temporary.resolve("files.zip").toUri());
        try (var files = java.nio.file.FileSystems.newFileSystem(zip, Map.of("create", "true"))) {
            Path output = files.getPath("/out.fa");
            for (int i = 0; i < 2; i++) {
                assertEquals("migrated", FhStripStream.stringOf(
                        engine.migrateFile(input, output, FhCore.C_AUTO, null, 1 << 16), "status"));
                assertArrayEquals(migrated, Files.readAllBytes(output));
            }
            assertEquals(List.of(output), List.copyOf(tree(files.getPath("/")).keySet()));
        }
    }

    @Test
    void aPathThroughAFileIsANewPathAndCreatesNothing() throws Exception {
        load();
        Path input = Files.write(temporary.resolve("in.fa"), migrates);
        Path through = input.resolve("out.fa");
        FhMigratePaths.check(input, through);
        assertEquals(6, assertThrows(FhException.class,
                () -> engine.migrateFile(input, through, FhCore.C_AUTO, null, 1 << 16)).code());
        assertArrayEquals(migrates, Files.readAllBytes(input));
    }

    @Test
    void everySpellingOfADescriptorIsRefused() throws Exception {
        Assumptions.assumeTrue(LINUX, "/proc");
        Path dir = temporary.toRealPath();
        Files.createSymbolicLink(dir.resolve("dev"), Path.of("/dev"));
        Files.createSymbolicLink(dir.resolve("link"), Path.of("/dev/fd/1"));
        Files.createDirectory(dir.resolve("fd"));
        for (String p : new String[] {"/dev/fd/1", "/proc/self/fd/1", "/proc/" + ProcessHandle.current().pid() + "/fd/1",
            dir + "/dev/stdout", dir + "/link", "/dev/stdin", "/dev/stderr"}) {
            assertEquals("bad-options", assertThrows(FhException.class, () -> FhAtomicOutput.create(Path.of(p)), p).reason());
            assertEquals("bad-options", assertThrows(FhException.class,
                    () -> FhMigratePaths.check(null, null, Path.of(p), List.of(), null), p).reason());
        }
        // Such names elsewhere are ordinary, however they are spelled.
        FhMigratePaths.check(null, dir.resolve("fd/1"), dir.resolve("stdout"), List.of(), null);
        FhMigratePaths.check(null, Path.of("/proc/.." + dir + "/fd/1"));
    }

    @Test
    void anInputReplacedAfterOrDuringAPassIsInputChangedForEveryKind() throws Exception {
        load();
        ByteArrayOutputStream gz = new ByteArrayOutputStream();
        try (GZIPOutputStream z = new GZIPOutputStream(gz)) {
            z.write(migrates);
        }
        Map<String, byte[]> kinds = new TreeMap<>(Map.of("fasta", migrates, "gz", gz.toByteArray()));
        for (String kind : new String[] {"yaml", "json", "gfa"}) {
            kinds.put(kind, Files.readAllBytes(REPO.resolve("examples/example.fhr." + kind)));
        }
        for (Map.Entry<String, byte[]> kind : kinds.entrySet()) {
            for (String when : new String[] {"between-passes", "second-pass"}) {
                for (int chunk : new int[] {64, 1 << 20}) {
                    Path dir = Files.createDirectory(temporary.resolve(kind.getKey() + when + chunk));
                    Path input = Files.write(dir.resolve("in"), kind.getValue());
                    engine.moments = moment -> {
                        try {
                            if (moment.equals(when)) {
                                replace(input);
                            }
                        } catch (IOException e) {
                            throw new AssertionError(e);
                        }
                    };
                    String r;
                    try {
                        r = engine.migrateFile(input, dir.resolve("out"), FhCore.C_AUTO, null, chunk);
                    } finally {
                        engine.moments = moment -> { };
                    }
                    assertTrue(inputChanged(r), kind.getKey() + " " + when + " " + chunk + ": " + r);
                    assertEquals(List.of(input), List.copyOf(tree(dir).keySet()));
                }
            }
        }
    }

    /** FS-1: {@code Path.of} drops a separator at the end, a link's text keeps it. */
    @Test
    void aLinkToANameThatEndsInASeparatorReplacesNothing() throws Exception {
        Assumptions.assumeTrue(!WINDOWS, "ln");
        load();
        Path input = Files.write(temporary.resolve("in.fa"), migrates);
        for (String text : new String[] {"in.fa/", "new.fa/"}) {
            Path link = temporary.resolve("link");
            assertEquals(0, new ProcessBuilder("ln", "-s", text, link.toString()).start().waitFor());
            assertEquals(6, assertThrows(FhException.class,
                    () -> engine.migrateFile(input, link, FhCore.C_AUTO, null, 1 << 16)).code(), text);
            assertEquals(6, assertThrows(FhException.class, () -> FhAtomicOutput.create(link)).code(), text);
            assertArrayEquals(migrates, Files.readAllBytes(input));
            assertEquals(List.of(input, link), List.copyOf(tree(temporary).keySet()));
            Files.delete(link);
        }
        Path directory = Files.createDirectory(temporary.resolve("d"));
        Path link = temporary.resolve("link");
        assertEquals(0, new ProcessBuilder("ln", "-s", "d/", link.toString()).start().waitFor());
        assertEquals("bad-options", assertThrows(FhException.class,
                () -> engine.migrateFile(input, link, FhCore.C_AUTO, null, 1 << 16)).reason());
        assertEquals("bad-options", assertThrows(FhException.class, () -> FhAtomicOutput.create(link)).reason());
        assertEquals(List.of(), List.copyOf(tree(directory).keySet()));
    }

    @Test
    void aFailedWriteLeavesAnOutputThatCannotBeCommitted() throws Exception {
        Path target = Files.writeString(temporary.resolve("out.fa"), "before");
        FhAtomicOutput out = FhAtomicOutput.create(target);
        // A thread that is interrupted cannot write to a channel: an I/O error from write itself.
        Thread.currentThread().interrupt();
        FhException failed;
        try {
            failed = assertThrows(FhException.class, () -> out.write(new byte[] {'x'}));
        } finally {
            Thread.interrupted();
        }
        assertEquals(6, failed.code());
        assertEquals(5, assertThrows(FhException.class, () -> out.write(new byte[] {'x'})).code());
        assertEquals(5, assertThrows(FhException.class, out::commit).code());
        out.close();
        assertEquals("before", Files.readString(target));
        assertEquals(List.of(target), List.copyOf(tree(temporary).keySet()));
    }

    @Test
    void theTemporaryNameHoldsNoHalfCharacter() {
        assertEquals("a".repeat(64), FhAtomicOutput.cut("a".repeat(65)));
        assertEquals("\u20ac".repeat(42), FhAtomicOutput.cut("\u20ac".repeat(64)));
        assertEquals("\ud83e\uddec".repeat(32), FhAtomicOutput.cut("\ud83e\uddec".repeat(64)));
        assertEquals("out.fa", FhAtomicOutput.cut("out.fa"));
    }
}
