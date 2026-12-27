// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;
import static org.junit.jupiter.api.Assertions.fail;

import com.dylibso.chicory.wasm.Parser;
import com.dylibso.chicory.wasm.WasmModule;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.nio.file.Files;
import java.nio.file.Path;
import java.nio.file.StandardOpenOption;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.HexFormat;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeSet;
import java.util.function.IntFunction;

/**
 * The room oracle's JVM side (specs/021 research R-01, FR-014, SC-002), as {@code js/test/room-oracle.js}:
 * {@code -Dfhcore.oracleModule} is a build with the {@code room-oracle} feature, whose allocator
 * records each reservation of room the call then overran. {@link #check} reads those after a
 * parity case or a sweep step and fails on any not covered by the baseline
 * ({@code tests/data/room-oracle-baseline.json}, by export and {@code what}, up to its
 * {@code max_excess}). What it saw (and whether a probe of it trapped) is written at exit to
 * {@code -Dfhcore.oracleSeen} ({@code java-chicory.json}), which {@code ci/room-oracle-check.mjs}
 * merges with the Node lane's to find stale entries. {@code -Dfhcore.oracleRequire=true}: fail
 * when no oracle module is set (CI's oracle lane). {@code -Dfhcore.oracleRecord} (a file): every
 * overrun is appended to it as a JSON line, with where it was seen, and none fails (for writing
 * the baseline); a trap under a probe still must be listed.
 */
final class RoomOracle {
    private static final ObjectMapper JSON = new ObjectMapper();

    static final String MODULE = System.getProperty("fhcore.oracleModule", "");
    static final boolean ON = !MODULE.isEmpty();
    private static final String RECORD = System.getProperty("fhcore.oracleRecord", "");
    /** Most crossings probed for one call (each probe replays it), besides those around each violation. */
    static final int PROBE_LIMIT = Integer.getInteger("fhcore.oracleProbes", 48);

    private static WasmModule module;
    /** The SHA-256 of the loaded module, so the check can refuse files another build left. */
    private static String digest;
    private static Map<String, JsonNode> baseline;
    /** The entries seen, by key: export, what, and whether a probe of the call trapped. */
    private static final Map<String, Map<String, Object>> SEEN = new LinkedHashMap<>();

    static {
        if (Boolean.getBoolean("fhcore.oracleRequire") && !ON) {
            throw new IllegalStateException(
                    "-Dfhcore.oracleRequire=true but -Dfhcore.oracleModule is not set: the room oracle would not run");
        }
        String seenDir = System.getProperty("fhcore.oracleSeen", "");
        if (ON && !seenDir.isEmpty()) {
            Runtime.getRuntime().addShutdownHook(new Thread(() -> {
                try {
                    Path dir = Path.of(seenDir);
                    Files.createDirectories(dir);
                    synchronized (RoomOracle.class) {
                        if (digest == null) {
                            return; // The oracle never ran.
                        }
                        Map<String, Object> out = new LinkedHashMap<>();
                        out.put("module", digest);
                        out.put("entries", SEEN.values());
                        Files.writeString(dir.resolve("java-chicory.json"),
                                JSON.writerWithDefaultPrettyPrinter().writeValueAsString(out) + "\n");
                    }
                } catch (Exception e) {
                    throw new RuntimeException(e);
                }
            }));
        }
    }

    private RoomOracle() {}

    static synchronized WasmModule module() throws Exception {
        if (module == null) {
            byte[] bytes = Files.readAllBytes(Path.of(MODULE));
            module = Parser.parse(bytes);
            digest = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(bytes));
        }
        return module;
    }

    /** A fresh instance of the oracle module (Chicory's runtime compiler). */
    static FhCore core() throws Exception {
        return new FhCore(module(), true);
    }

    private static String key(String export, String what) {
        return export + "\u0000" + what;
    }

    private static String key(JsonNode v) {
        return key(v.get("export").asText(), v.get("what").asText());
    }

    static synchronized Map<String, JsonNode> baseline() throws Exception {
        if (baseline == null) {
            Path path = Path.of(System.getProperty("fhcore.oracleBaseline", "../tests/data/room-oracle-baseline.json"));
            JsonNode doc = JSON.readTree(Files.readString(path));
            assertEquals(1, doc.get("version").asInt(), "room-oracle-baseline.json: version");
            // Empty since spec 021's PR-11 (SC-002), and it stays so: an overrun is a bug to fix.
            assertEquals(0, doc.get("entries").size(), "room-oracle-baseline.json: entries");
            Map<String, JsonNode> entries = new HashMap<>();
            for (JsonNode e : doc.get("entries")) {
                List<String> fields = new ArrayList<>();
                e.fieldNames().forEachRemaining(fields::add);
                fields.sort(null);
                assertEquals(List.of("cause", "export", "fix_in", "max_excess", "trap", "what"), fields, "fields: " + e);
                for (String host : List.of("node", "chicory")) {
                    JsonNode n = e.path("max_excess").path(host);
                    assertTrue(n.isIntegralNumber() && n.asLong() > 0, "max_excess (positive numbers of bytes): " + e);
                }
                assertTrue(e.get("trap").isBoolean() && e.get("cause").isTextual() && e.get("fix_in").isTextual(),
                        "trap, cause, fix_in: " + e);
                assertTrue(entries.put(key(e), e) == null, "listed twice: " + e);
            }
            baseline = entries;
        }
        return baseline;
    }

    /** The overruns the instance recorded since the last read (then cleared). */
    static List<JsonNode> violations(FhCore core) throws Exception {
        List<JsonNode> out = new ArrayList<>();
        // The count first: it allocates nothing.
        if (core.call("fh_test_room_violations")[0] == 0) {
            return out;
        }
        FhCore.Result r = core.raw("fh_test_room_report");
        assertEquals(0, r.rc(), r.json());
        for (String line : r.json().split("\n")) {
            if (!line.isEmpty()) {
                out.add(JSON.readTree(line));
            }
        }
        return out;
    }

    private static void seen(JsonNode v, boolean trapped) {
        seen(v.get("export").asText(), v.get("what").asText(), trapped);
    }

    private static synchronized void seen(String export, String what, boolean trapped) {
        Map<String, Object> e = SEEN.computeIfAbsent(key(export, what), k -> {
            Map<String, Object> m = new LinkedHashMap<>();
            m.put("export", export);
            m.put("what", what);
            m.put("trapped", false);
            return m;
        });
        if (trapped) {
            e.put("trapped", true);
        }
    }

    /** Read the instance's overruns and fail on any the baseline does not cover. */
    static List<JsonNode> check(FhCore core, String where) throws Exception {
        if (core.poisoned()) {
            return List.of();
        }
        List<JsonNode> found = violations(core);
        List<String> fresh = new ArrayList<>();
        for (JsonNode v : found) {
            assertTrue(v.get("dropped") == null, where + ": the oracle's table overflowed");
            seen(v, false);
            if (!RECORD.isEmpty()) {
                ((com.fasterxml.jackson.databind.node.ObjectNode) v).put("where", where);
                Files.writeString(Path.of(RECORD), v + "\n", StandardOpenOption.CREATE, StandardOpenOption.APPEND);
                continue;
            }
            JsonNode e = baseline().get(key(v));
            if (e == null || v.get("excess").asLong() > e.get("max_excess").get("chicory").asLong()) {
                fresh.add(v.toString());
            }
        }
        if (!fresh.isEmpty()) {
            fail(where + ": room overrun not in the baseline, or past its entry's max_excess"
                    + " (tests/data/room-oracle-baseline.json):\n" + String.join("\n", fresh));
        }
        return found;
    }

    /** Set the probe ({@code k < 0}: off); the crossings count from 0 again. */
    static void probe(FhCore core, int k) {
        core.call("fh_test_room_probe", k);
    }

    /** Crossings since the probe was set. */
    static int crossings(FhCore core) {
        return (int) (core.call("fh_test_room_crossings")[0] >>> 1);
    }

    /** Whether the probe refused its crossing. */
    static boolean probed(FhCore core) {
        return (core.call("fh_test_room_crossings")[0] & 1) == 1;
    }

    /**
     * The crossings to probe of a call with {@code n}: every one when {@code n} is at most {@link
     * #PROBE_LIMIT}; else the first, the last and evenly spaced between, plus the crossing that
     * first passed each violation's ceiling and the two before it. As {@code probePoints} in
     * {@code js/test/room-oracle.js}.
     */
    static List<Integer> probePoints(int n, List<JsonNode> found) {
        TreeSet<Integer> points = new TreeSet<>();
        if (n <= PROBE_LIMIT) {
            for (int k = 0; k < n; k++) {
                points.add(k);
            }
        } else {
            for (int i = 0; i < PROBE_LIMIT; i++) {
                points.add((int) Math.round((double) i * (n - 1) / (PROBE_LIMIT - 1)));
            }
            for (JsonNode v : found) {
                int at = v.path("at").asInt(0);
                for (int k = at - 3; k < at; k++) {
                    if (k >= 0 && k < n) {
                        points.add(k);
                    }
                }
            }
        }
        return new ArrayList<>(points);
    }

    /** Calls probed per export and {@code what}, besides any with a new largest excess. */
    static final int PROBE_CASES = Integer.getInteger("fhcore.oracleProbeCases", 8);

    private static final Map<String, long[]> PROBED_CASES = new HashMap<>();

    /**
     * Whether to probe a call whose violations are {@code found}: while some export and {@code
     * what} among them has been probed in fewer than {@link #PROBE_CASES} calls, or the call
     * passed one's largest excess probed so far. As {@code shouldProbe} in {@code
     * js/test/room-oracle.js}. Counts the call as probed.
     */
    static synchronized boolean shouldProbe(List<JsonNode> found) {
        boolean probe = false;
        for (JsonNode v : found) {
            long[] p = PROBED_CASES.getOrDefault(key(v), new long[] {0, -1});
            if (p[0] < PROBE_CASES || v.get("excess").asLong() > p[1]) {
                probe = true;
            }
        }
        if (probe) {
            for (JsonNode v : found) {
                long[] p = PROBED_CASES.getOrDefault(key(v), new long[] {0, -1});
                PROBED_CASES.put(key(v), new long[] {p[0] + 1, Math.max(p[1], v.get("excess").asLong())});
            }
        }
        return probe;
    }

    /** One replay of a call: its instance and the error it ended with (null if none). */
    record Replay(FhCore core, String error) {}

    private static final java.util.regex.Pattern REFUSED =
            java.util.regex.Pattern.compile("room oracle refused: ([^\\n]*?) / ([^\\n]*)");

    /**
     * The export and {@code what} of the last block the probe refused before a trap (the oracle
     * writes {@code room oracle refused: <export> / <what>} on stderr at each refusal, and the
     * trap's message carries it), or null.
     */
    static String[] refusedIn(String message) {
        if (message == null) {
            return null;
        }
        java.util.regex.Matcher m = REFUSED.matcher(message);
        String[] last = null;
        while (m.find()) {
            last = new String[] {m.group(1), m.group(2).trim()};
        }
        return last;
    }

    /**
     * Probe the crossings of a call that overran its room: {@code replay} replays it on a fresh
     * instance with the probe refusing crossing {@code k} ({@code k < 0}: no probe). The crossings
     * are counted on a fresh replay without the probe; each chosen crossing is then replayed: a
     * trap is a block allocated infallibly past the room, a real miss, which fails unless the
     * baseline lists the export and {@code what} of the last refusal before it as one ({@code "trap": true}); a replay that did not trap must
     * have refused its crossing.
     */
    static void probeCrossings(List<JsonNode> found, IntFunction<Replay> replay, String where) throws Exception {
        FhCore fresh = replay.apply(-1).core();
        assertTrue(!fresh.poisoned(), where + ": the replay without a probe trapped");
        int n = crossings(fresh);
        List<JsonNode> again = violations(fresh);
        List<Integer> points = probePoints(n, again.isEmpty() ? found : again);
        if (points.size() < n) {
            System.out.println("room oracle: " + where + ": " + n + " crossings, " + points.size()
                    + " probed (first, last, evenly spaced, and around each violation)");
        }
        Map<String, List<Integer>> blame = new LinkedHashMap<>();
        Map<String, String[]> names = new HashMap<>();
        for (int k : points) {
            Replay r = replay.apply(k);
            if (r.core().poisoned()) {
                String[] w = refusedIn(r.error());
                assertTrue(w != null, where + ": crossing " + k + " of " + n
                        + " trapped, but its error names no refused block (was the trap's own error replaced?): " + r.error());
                blame.computeIfAbsent(key(w[0], w[1]), x -> new ArrayList<>()).add(k);
                names.put(key(w[0], w[1]), w);
            } else {
                assertTrue(probed(r.core()), where + ": the probe of crossing " + k + " of " + n
                        + " did not fire (the replay took another path)");
            }
        }
        for (Map.Entry<String, List<Integer>> b : blame.entrySet()) {
            String[] w = names.get(b.getKey());
            seen(w[0], w[1], true);
            JsonNode e = baseline().get(b.getKey());
            assertTrue(e != null && e.get("trap").asBoolean(), where + ": " + w[0] + " / " + w[1]
                    + " traps when memory ends there (crossings " + b.getValue() + " of " + n
                    + "): a real miss not in the baseline as one");
        }
    }

    // The sweeps' instances, checked one step at a time (each may hold most of 2 GiB).
    private static final List<FhCore> TRACKED = new ArrayList<>();

    /**
     * A memory test's instance: the oracle build when it is on (tracked, checked by the next
     * {@link #checkStep}), else {@link FhCore#load()}.
     */
    static FhCore sweepCore() {
        if (!ON) {
            return FhCore.load();
        }
        try {
            checkStep("the step before");
            FhCore core = core();
            TRACKED.add(core);
            return core;
        } catch (RuntimeException | Error e) {
            throw e;
        } catch (Exception e) {
            throw new RuntimeException(e);
        }
    }

    /** Check and forget the tracked instances. */
    static void checkStep(String where) throws Exception {
        List<FhCore> step = new ArrayList<>(TRACKED);
        TRACKED.clear();
        for (FhCore core : step) {
            check(core, where);
        }
    }
}
