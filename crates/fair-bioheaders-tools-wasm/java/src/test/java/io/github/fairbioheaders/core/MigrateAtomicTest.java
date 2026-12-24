// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.nio.file.FileSystems;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.attribute.PosixFilePermission;
import java.nio.file.attribute.PosixFilePermissions;
import java.util.List;
import java.util.Set;
import java.util.stream.Stream;
import org.junit.jupiter.api.Assumptions;
import org.junit.jupiter.api.Test;
import org.junit.jupiter.api.io.TempDir;

/**
 * The JVM host's atomic write and same-file checks for migrate (specs/020 contracts/migrate.md
 * M10.6, M13.1; interface 0.12): the module has no file system, so {@link FhEngine#migrateFile},
 * {@link FhMigratePaths} and {@link FhAtomicOutput} are this host's own. A read-only directory, a
 * failure before the rename, a status that writes nothing: the target is left as it was and no
 * temporary file stays.
 */
class MigrateAtomicTest {
    private static final byte[] PREVIOUS = "the previous output\n".getBytes(StandardCharsets.UTF_8);
    private static final boolean POSIX = FileSystems.getDefault().supportedFileAttributeViews().contains("posix");

    private static byte[] corpus(String rel) throws Exception {
        String spec = System.getenv("FH_SPEC_34BBE21A");
        FhCoreTest.need(spec != null, "set FH_SPEC_34BBE21A");
        return Files.readAllBytes(Path.of(spec, "conformance", rel));
    }

    @TempDir
    Path dir;

    private Path input;
    private Path output;

    private void files() throws Exception {
        input = dir.resolve("input.fhr.fa");
        output = dir.resolve("output.fhr.fa");
        Files.write(input, corpus("valid/fasta-lf.fhr.fasta"));
        Files.write(output, PREVIOUS);
    }

    /** No temporary file of ours is left in {@code dir}. */
    private void noStray() throws IOException {
        try (Stream<Path> s = Files.list(dir)) {
            assertEquals(List.of(), s.map(p -> p.getFileName().toString()).filter(n -> n.contains(".fhmigrate-")).toList());
        }
    }

    /** {@code tampered.fhr.fa} in {@code dir}: the corpus file with one sequence byte changed (refused). */
    private Path tampered() throws Exception {
        byte[] tampered = corpus("valid/fasta-lf.fhr.fasta");
        int last = tampered.length - 2;
        tampered[last] = (byte) (tampered[last] == 'A' ? 'C' : 'A');
        Path bad = dir.resolve("tampered.fhr.fa");
        Files.write(bad, tampered);
        return bad;
    }

    private static String status(String json) {
        return FhStripStream.stringOf(json, "status");
    }

    @Test
    void theOutputIsPutInPlaceWithTheTargetsModeAndNoTemporaryFile() throws Exception {
        files();
        FhEngine engine = FhCore.load().engine();
        if (POSIX) {
            Files.setPosixFilePermissions(output, PosixFilePermissions.fromString("rw-r-----"));
        }
        byte[] before = Files.readAllBytes(input);
        assertEquals("migrated", status(engine.migrateFile(input, output, FhCore.C_AUTO, null, 4096)));
        assertArrayEquals(engine.migrate(before).data(), Files.readAllBytes(output));
        assertArrayEquals(before, Files.readAllBytes(input));
        if (POSIX) {
            assertEquals("rw-r-----", PosixFilePermissions.toString(Files.getPosixFilePermissions(output)));
        }
        Path fresh = dir.resolve("fresh.fhr.fa");
        assertEquals("migrated", status(engine.migrateFile(input, fresh, FhCore.C_AUTO, null, 65536)));
        Path again = dir.resolve("again.fhr.fa");
        assertEquals("unchanged", status(engine.migrateFile(fresh, again, FhCore.C_AUTO, null, 65536)));
        assertTrue(Files.notExists(again));
        noStray();
    }

    @Test
    void aReadOnlyDirectoryIsAnIoErrorAndNothingIsTouched() throws Exception {
        Assumptions.assumeTrue(POSIX, "POSIX permissions");
        Assumptions.assumeTrue(!"root".equals(System.getProperty("user.name")), "root ignores permissions");
        files();
        Path bad = tampered();
        FhEngine engine = FhCore.load().engine();
        Set<PosixFilePermission> mode = Files.getPosixFilePermissions(dir);
        Files.setPosixFilePermissions(dir, PosixFilePermissions.fromString("r-x------"));
        try {
            assertEquals(6, assertThrows(FhException.class,
                    () -> engine.migrateFile(input, output, FhCore.C_AUTO, null, 65536)).code());
            assertEquals(6, assertThrows(FhException.class,
                    () -> engine.migrateFile(input, dir.resolve("new.fhr.fa"), FhCore.C_AUTO, null, 65536)).code());
            // An input that does not migrate makes no temporary file, so needs no writable
            // directory (the temporary file is created once pass 1 says there is output).
            assertEquals("refused", status(engine.migrateFile(bad, output, FhCore.C_AUTO, null, 65536)));
            assertEquals("needs-input", status(engine.migrateFile(input, output, FhCore.C_AUTO,
                    "{\"edits\":[{\"op\":\"remove\",\"path\":\"/taxon/uri\"}]}", 65536)));
        } finally {
            Files.setPosixFilePermissions(dir, mode);
        }
        assertArrayEquals(PREVIOUS, Files.readAllBytes(output));
        try (Stream<Path> s = Files.list(dir)) {
            assertEquals(List.of("input.fhr.fa", "output.fhr.fa", "tampered.fhr.fa"),
                    s.map(p -> p.getFileName().toString()).sorted().toList());
        }
    }

    @Test
    void refusedNeedsInputACheckAndAUsageErrorLeaveTheTargetAsItWas() throws Exception {
        files();
        FhEngine engine = FhCore.load().engine();
        Path bad = tampered();
        assertEquals("refused", status(engine.migrateFile(bad, output, FhCore.C_AUTO, null, 65536)));
        assertEquals("refused", status(engine.migrateFile(bad, null, FhCore.C_AUTO, null, 65536)));
        assertEquals("needs-input", status(engine.migrateFile(input, output, FhCore.C_AUTO,
                "{\"edits\":[{\"op\":\"remove\",\"path\":\"/taxon/uri\"}]}", 65536)));
        // A check takes a null output: given one, it is bad-options (it writes nothing); an input
        // that migrates without check_only needs an output (review of P12, M1 and M2).
        assertEquals("bad-options", assertThrows(FhException.class, () -> engine.migrateFile(input, output,
                FhCore.C_AUTO, "{\"check_only\":true}", 65536)).reason());
        assertEquals("migrated", status(engine.migrateFile(input, null, FhCore.C_AUTO, "{\"check_only\":true}", 65536)));
        FhException noOutput = assertThrows(FhException.class, () -> engine.migrateFile(input, null, FhCore.C_AUTO, null, 65536));
        assertEquals(3, noOutput.code());
        assertEquals("bad-options", noOutput.reason());
        FhException e = assertThrows(FhException.class, () -> engine.migrateFile(input, output, FhCore.C_AUTO,
                "{\"edits\":[{\"op\":\"remove\",\"path\":\"/nope\"}]}", 65536));
        assertEquals("pointer-not-found", e.reason());
        assertTrue(e.document() != null);
        assertArrayEquals(PREVIOUS, Files.readAllBytes(output));
        noStray();
    }

    @Test
    void closeWithoutCommitDeletesTheTemporaryFileAndAFailedRenameKeepsTheTarget() throws Exception {
        Assumptions.assumeTrue(POSIX, "POSIX rename semantics");
        files();
        FhAtomicOutput a = FhAtomicOutput.create(output);
        a.write("new bytes".getBytes(StandardCharsets.UTF_8));
        assertTrue(Files.isRegularFile(a.temporary()));
        assertTrue(a.temporary().getFileName().toString().matches("\\.output\\.fhr\\.fa\\.fhmigrate-[A-Za-z0-9]{6}"));
        a.close();
        a.close();
        noStray();
        assertArrayEquals(PREVIOUS, Files.readAllBytes(output));
        assertEquals(5, assertThrows(FhException.class, () -> a.write(new byte[1])).code());

        // The rename fails (the target became a directory after the output was created): code 6,
        // the temporary file deleted, the target kept.
        Path target = dir.resolve("becomes-a-directory");
        Files.write(target, new byte[] {'x'});
        FhAtomicOutput b = FhAtomicOutput.create(target);
        b.write("new bytes".getBytes(StandardCharsets.UTF_8));
        Files.delete(target);
        Files.createDirectory(target);
        Files.write(target.resolve("inside"), PREVIOUS);
        assertEquals(6, assertThrows(FhException.class, b::commit).code());
        FhException again = assertThrows(FhException.class, b::commit);
        assertEquals(5, again.code());
        assertTrue(again.getMessage().contains("commit failed"), again.getMessage());
        b.close();
        assertArrayEquals(PREVIOUS, Files.readAllBytes(target.resolve("inside")));
        noStray();

        try (FhAtomicOutput c = FhAtomicOutput.create(output)) {
            c.write("new bytes".getBytes(StandardCharsets.UTF_8));
            c.commit();
        }
        assertEquals("new bytes", Files.readString(output));
        noStray();
        assertEquals("bad-options", assertThrows(FhException.class, () -> FhAtomicOutput.create(dir)).reason());
    }

    @Test
    void aSymbolicOutputKeepsTheLinkAndReplacesItsTarget() throws Exception {
        Assumptions.assumeTrue(POSIX, "symbolic links");
        files();
        Path link = dir.resolve("link.fhr.fa");
        Files.createSymbolicLink(link, Path.of("output.fhr.fa"));
        assertEquals("migrated", status(FhCore.load().engine().migrateFile(input, link, FhCore.C_AUTO, null, 65536)));
        assertTrue(Files.isSymbolicLink(link));
        assertTrue(Files.readString(output).contains("v1.0.0"));
        noStray();
    }

    @Test
    void sameFileIsRefusedWithoutADocument() throws Exception {
        Assumptions.assumeTrue(POSIX, "hard and symbolic links");
        files();
        FhEngine engine = FhCore.load().engine();
        byte[] before = Files.readAllBytes(input);
        Path hard = Files.createLink(dir.resolve("hard.fhr.fa"), input);
        Path soft = Files.createSymbolicLink(dir.resolve("soft.fhr.fa"), Path.of("input.fhr.fa"));
        Path dangling = Files.createSymbolicLink(dir.resolve("dangling.fhr.fa"), Path.of("New.fa"));
        for (Path out : new Path[] {input, hard, soft, dir.resolve(".").resolve("input.fhr.fa")}) {
            FhException e = assertThrows(FhException.class, () -> engine.migrateFile(input, out, FhCore.C_AUTO, null, 65536),
                    out.toString());
            assertEquals(3, e.code());
            assertEquals("same-file", e.reason());
            assertNull(e.document());
        }
        for (Object[] c : new Object[][] {
            {dir.resolve("New.fa"), dir.resolve("new.fa"), List.of()},
            {dangling, dir.resolve("NEW.FA"), List.of()},
            {output, null, List.of(dir.resolve("ledger.json"), output)},
        }) {
            @SuppressWarnings("unchecked")
            List<Path> ledgers = (List<Path>) c[2];
            FhException e = assertThrows(FhException.class,
                    () -> FhMigratePaths.check(input, (Path) c[0], (Path) c[1], ledgers, null), c[0].toString());
            assertEquals("same-file", e.reason());
        }
        assertEquals("same-file", assertThrows(FhException.class,
                () -> FhMigratePaths.check(input, dir.resolve("a"), null, List.of(), dir.resolve("A"))).reason());
        assertEquals("bad-options", assertThrows(FhException.class,
                () -> FhMigratePaths.check(input, output, null, List.of(dir), null)).reason());
        assertEquals("bad-options", assertThrows(FhException.class,
                () -> engine.migrateFile(input, dir, FhCore.C_AUTO, null, 65536)).reason());
        FhMigratePaths.check(input, output, dir.resolve("report.json"), List.of(dir.resolve("ledger.json")), null);
        assertArrayEquals(before, Files.readAllBytes(input));
        assertArrayEquals(PREVIOUS, Files.readAllBytes(output));
        noStray();
    }

    @Test
    void sameFileThroughASymbolicDirectoryAndDotDotIsRefused() throws Exception {
        // Review of P12 (H2): other/l is a link to ../real/sub, so other/l/.. is real (the kernel
        // reads ".." after the link), not other. A path collapsed lexically would miss that
        // other/l/../in.fa is real/in.fa, or put a new output in other/ instead of real/.
        Assumptions.assumeTrue(POSIX, "symbolic links");
        Path real = Files.createDirectories(dir.resolve("real").resolve("sub")).getParent();
        Path other = Files.createDirectory(dir.resolve("other"));
        Files.createSymbolicLink(other.resolve("l"), Path.of("..", "real", "sub"));
        Path in = real.resolve("in.fa");
        Files.write(in, corpus("valid/fasta-lf.fhr.fasta"));
        Path via = other.resolve("l").resolve("..").resolve("in.fa");
        FhEngine engine = FhCore.load().engine();
        for (Path[] pair : new Path[][] {{in, via}, {via, in}}) {
            FhException e = assertThrows(FhException.class,
                    () -> engine.migrateFile(pair[0], pair[1], FhCore.C_AUTO, null, 65536), pair[1].toString());
            assertEquals("same-file", e.reason());
            assertEquals("same-file", assertThrows(FhException.class,
                    () -> FhMigratePaths.check(pair[0], pair[1])).reason());
        }
        // A new output through the link lands where the kernel puts it, real/out.fa.
        Path out = other.resolve("l").resolve("..").resolve("out.fa");
        assertEquals("migrated", status(engine.migrateFile(in, out, FhCore.C_AUTO, null, 65536)));
        assertTrue(Files.isRegularFile(real.resolve("out.fa")));
        assertTrue(Files.notExists(other.resolve("out.fa")));
        // Two new names through it fold together.
        assertEquals("same-file", assertThrows(FhException.class, () -> FhMigratePaths.check(in,
                other.resolve("l").resolve("..").resolve("New.fa"), real.resolve("new.fa"), List.of(), null)).reason());
    }

    @Test
    void aMissingInputIsCodeSixAndADirectoryInputBadOptions() throws Exception {
        files();
        FhEngine engine = FhCore.load().engine();
        assertEquals(6, assertThrows(FhException.class,
                () -> engine.migrateFile(dir.resolve("missing.fa"), output, FhCore.C_AUTO, null, 65536)).code());
        FhException e = assertThrows(FhException.class,
                () -> engine.migrateFile(dir, dir.resolve("new.fa"), FhCore.C_AUTO, null, 65536));
        assertEquals(3, e.code());
        assertEquals("bad-options", e.reason());
        assertArrayEquals(PREVIOUS, Files.readAllBytes(output));
        assertTrue(Files.notExists(dir.resolve("new.fa")));
        noStray();
    }

    @Test
    void aCheckWithAnOutputIsRefusedUpFrontAndAFifoInputIsBadOptions() throws Exception {
        // Review of P12, round 2: a check with an output is bad-options before any file is
        // touched, whatever the input's status (as the JS host); the options are scanned for a
        // top-level check_only only.
        files();
        FhEngine engine = FhCore.load().engine();
        Path bad = tampered();
        assertEquals("bad-options", assertThrows(FhException.class, () -> engine.migrateFile(bad, output,
                FhCore.C_AUTO, "{\"check_only\":true}", 65536)).reason());
        assertTrue(FhEngine.checkOnly("{\"check_only\":true}"));
        assertTrue(FhEngine.checkOnly(" { \"label\" : \"a,b}\" , \"check\\u005fonly\" : true } "));
        assertTrue(!FhEngine.checkOnly("{\"label\":\"\\\"check_only\\\":true\"}"));
        assertTrue(!FhEngine.checkOnly("{\"operations\":[{\"op\":\"add\",\"path\":\"/x\",\"value\":{\"check_only\":true}}]}"));
        assertTrue(!FhEngine.checkOnly("{\"check_only\":false}"));
        assertTrue(!FhEngine.checkOnly(null));
        assertTrue(!FhEngine.checkOnly("[true]"));
        assertArrayEquals(PREVIOUS, Files.readAllBytes(output));
        noStray();
        // A FIFO is not a regular file: refused before it is opened (an open with no writer
        // would block).
        Assumptions.assumeTrue(POSIX, "FIFOs");
        Path fifo = dir.resolve("pipe.fa");
        Process p = new ProcessBuilder("mkfifo", fifo.toString()).start();
        Assumptions.assumeTrue(p.waitFor() == 0, "mkfifo");
        assertEquals("bad-options", assertThrows(FhException.class,
                () -> engine.migrateFile(fifo, output, FhCore.C_AUTO, null, 65536)).reason());
        Files.delete(fifo);
        assertArrayEquals(PREVIOUS, Files.readAllBytes(output));
        noStray();
    }
}
