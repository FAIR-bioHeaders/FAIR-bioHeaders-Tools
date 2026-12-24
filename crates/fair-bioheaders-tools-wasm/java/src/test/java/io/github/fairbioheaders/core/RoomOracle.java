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
import java.util.ArrayList;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.function.IntFunction;

/**
 * The room oracle's JVM side (specs/021 research R-01, FR-014, SC-002), as {@code js/test/room-oracle.js}:
 * {@code -Dfhcore.oracleModule} is a build with the {@code room-oracle} feature, whose allocator
 * records each reservation of room the call then overran. {@link #check} reads those after a
 * parity case or a sweep step and fails on any not covered by the baseline
 * ({@code tests/data/room-oracle-baseline.json}, by export and {@code what}, up to its
 * {@code max_excess}). Stale entries are the Node lane's check ({@code ci/room-oracle-check.mjs}).
 */
final class RoomOracle {
    private static final ObjectMapper JSON = new ObjectMapper();

    static final String MODULE = System.getProperty("fhcore.oracleModule", "");
    static final boolean ON = !MODULE.isEmpty();
    /** Most crossings probed for one case (each probe replays it). */
    static final int PROBE_LIMIT = Integer.getInteger("fhcore.oracleProbes", 48);

    private static WasmModule module;
    private static Map<String, JsonNode> baseline;

    private RoomOracle() {}

    static synchronized WasmModule module() throws Exception {
        if (module == null) {
            module = Parser.parse(Path.of(MODULE));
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

    static synchronized Map<String, JsonNode> baseline() throws Exception {
        if (baseline == null) {
            Path path = Path.of(System.getProperty("fhcore.oracleBaseline", "../tests/data/room-oracle-baseline.json"));
            JsonNode doc = JSON.readTree(Files.readString(path));
            assertEquals(1, doc.get("version").asInt(), "room-oracle-baseline.json: version");
            Map<String, JsonNode> entries = new HashMap<>();
            for (JsonNode e : doc.get("entries")) {
                entries.put(key(e.get("export").asText(), e.get("what").asText()), e);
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

    /** Read the instance's overruns and fail on any the baseline does not cover. */
    static List<JsonNode> check(FhCore core, String where) throws Exception {
        if (core.poisoned()) {
            return List.of();
        }
        List<JsonNode> found = violations(core);
        List<String> fresh = new ArrayList<>();
        for (JsonNode v : found) {
            assertTrue(v.get("dropped") == null, where + ": the oracle's table overflowed");
            JsonNode e = baseline().get(key(v.get("export").asText(), v.get("what").asText()));
            if (e == null || (!e.get("max_excess").isNull() && v.get("excess").asLong() > e.get("max_excess").asLong())) {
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

    /**
     * Probe the crossings of a call that overran its room: {@code replay} replays it on a fresh
     * instance with the probe refusing crossing {@code k}. A trap is a block allocated
     * infallibly past the room: a real miss, which fails unless the baseline lists the entry as
     * one ({@code "trap": true}).
     */
    static void probeCrossings(List<JsonNode> found, int n, IntFunction<FhCore> replay, String where)
            throws Exception {
        List<Integer> traps = new ArrayList<>();
        for (int k = 0; k < Math.min(n, PROBE_LIMIT); k++) {
            if (replay.apply(k).poisoned()) {
                traps.add(k);
            }
        }
        if (traps.isEmpty()) {
            return;
        }
        for (JsonNode v : found) {
            JsonNode e = baseline().get(key(v.get("export").asText(), v.get("what").asText()));
            assertTrue(e != null && e.get("trap").asBoolean(), where + ": " + v.get("export").asText() + " / "
                    + v.get("what").asText() + " traps when memory ends at its room (crossings " + traps + " of "
                    + n + "): a real miss not in the baseline as one");
        }
    }

    // The sweeps' instances, checked one step at a time (each may hold most of 2 GiB).
    private static final List<FhCore> TRACKED = new ArrayList<>();

    /** A sweep step's instance: the oracle build when it is on (tracked), else {@link FhCore#load()}. */
    static FhCore sweepCore() throws Exception {
        if (!ON) {
            return FhCore.load();
        }
        checkStep("the step before");
        FhCore core = core();
        TRACKED.add(core);
        return core;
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
