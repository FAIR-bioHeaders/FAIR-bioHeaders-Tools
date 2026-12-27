// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import com.fasterxml.jackson.databind.node.ObjectNode;
import java.io.BufferedReader;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.Base64;
import java.util.HexFormat;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import org.junit.jupiter.api.Assumptions;
import org.junit.jupiter.api.Test;

/**
 * Wasm == native parity under Chicory (specs/017-wasm-core, FR-008): replay every line of the
 * native case file ({@code tests/parity_cases.rs}) through the module bundled in the jar and
 * require the identical rc, JSON bytes and binary output. {@code -Dfhcore.cases=PATH}; {@code
 * -Dfhcore.mode} picks the machine: {@code precompiled} (the default, {@link FhCore#load()}),
 * {@code compiled} (translated at run time) or {@code interpreted}.
 */
class ParityTest {
    private static final ObjectMapper JSON = new ObjectMapper();
    // The most one strip stream feed may release: 1 MiB budget + one input step.
    private static final int FEED_BOUND = (1 << 20) + 1032 * 1024 + (64 << 10);

    // The most one combine stream write may release: the stamped header and 1 MiB budget + one input step.
    private static final int COMBINE_BOUND = (1 << 21) + 1032 * 1024 + (64 << 10);

    // A pass's piece sizes: the listed "<pass>_chunks", or "<pass>_chunk" bytes at a time.
    private static int[] sizes(JsonNode c, String pass, int len) {
        JsonNode listed = c.get(pass + "_chunks");
        if (listed != null && !listed.isNull()) {
            int[] out = new int[listed.size()];
            for (int k = 0; k < out.length; k++) {
                out[k] = listed.get(k).asInt();
            }
            return out;
        }
        int chunk = c.get(pass + "_chunk").asInt();
        int[] out = new int[(len + chunk - 1) / chunk];
        for (int k = 0; k < out.length; k++) {
            out[k] = Math.min(chunk, len - k * chunk);
        }
        return out;
    }

    private static byte[] input(JsonNode spec) throws Exception {
        if (spec.has("path")) {
            return Files.readAllBytes(Path.of(spec.get("path").asText()));
        }
        return Base64.getDecoder().decode(spec.get("b64").asText());
    }

    private static byte[] utf8(String s) {
        return s.getBytes(StandardCharsets.UTF_8);
    }

    private static String sha256(byte[] b) throws Exception {
        return HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(b));
    }

    private static FhCore.Result run(FhCore core, Map<String, Integer> engines, JsonNode c)
            throws Exception {
        String call = c.get("call").asText();
        java.util.function.Supplier<Integer> engine = () -> engines.computeIfAbsent(
                c.get("engine").asText(), o -> {
                    FhCore.Result r = core.raw("fh_engine_new", (Object) utf8(o));
                    assertEquals(0, r.rc(), r.json());
                    return r.handle();
                });
        switch (call) {
            case "verify":
                return core.raw("fh_verify_bytes", engine.get(), c.get("op").asInt(),
                        c.get("container").asInt(), input(c.get("data")));
            case "stream": {
                int op = c.get("op").asInt();
                FhCore.Result s = core.raw("fh_stream_new", engine.get(), op, c.get("container").asInt());
                if (s.rc() != 0) {
                    return s;
                }
                try {
                    byte[] data = input(c.get("data"));
                    int chunk = c.get("chunk").asInt();
                    for (int i = 0; i < data.length; i += chunk) {
                        byte[] piece = Arrays.copyOfRange(data, i, Math.min(data.length, i + chunk));
                        FhCore.Result f = core.raw("fh_stream_feed", s.handle(), piece);
                        if (f.rc() != 0) {
                            return f;
                        }
                        if (op == 0 && f.json().contains("\"complete\"")) {
                            break;
                        }
                    }
                    return core.raw("fh_stream_finish", s.handle());
                } finally {
                    if (!core.poisoned()) {
                        core.call("fh_stream_free", s.handle());
                    }
                }
            }
            case "header_report":
                return core.raw("fh_gff3_header_report", engine.get(), utf8(c.get("label").asText()),
                        input(c.get("data")), c.get("genome_c").asInt(),
                        utf8(c.has("genome_label") ? c.get("genome_label").asText() : ""),
                        c.has("genome") ? input(c.get("genome")) : new byte[0]);
            case "strip":
                return core.raw("fh_strip_bytes", engine.get(), c.get("container").asInt(), input(c.get("data")));
            case "strip_stream": {
                // Feed until the end or a rejection, then finish; the data is every payload byte
                // released, concatenated.
                FhCore.Result s = core.raw("fh_strip_stream_new", engine.get(), c.get("container").asInt());
                if (s.rc() != 0) {
                    return s;
                }
                try {
                    byte[] data = input(c.get("data"));
                    int chunk = c.get("chunk").asInt();
                    java.io.ByteArrayOutputStream released = new java.io.ByteArrayOutputStream();
                    chunks:
                    for (int i = 0; i < data.length; i += chunk) {
                        int end = Math.min(data.length, i + chunk);
                        // Each chunk's unconsumed rest is fed again until it is consumed.
                        for (int at = i; at < end; ) {
                            byte[] piece = Arrays.copyOfRange(data, at, end);
                            FhCore.Result f = core.raw("fh_strip_stream_feed", s.handle(), piece);
                            if (f.rc() != 0) {
                                return f;
                            }
                            if (f.data().length >= FEED_BOUND) {
                                throw new AssertionError(c.get("id").asText() + ": one feed released " + f.data().length);
                            }
                            released.write(f.data());
                            JsonNode progress = JSON.readTree(f.json());
                            if (progress.get("progress").asText().equals("rejected")) {
                                break chunks;
                            }
                            int consumed = progress.get("consumed").asInt();
                            if (consumed <= 0) {
                                throw new AssertionError(c.get("id").asText() + ": no progress");
                            }
                            at += consumed;
                        }
                    }
                    FhCore.Result fin = core.raw("fh_strip_stream_finish", s.handle());
                    released.write(fin.data());
                    return new FhCore.Result(fin.rc(), fin.json(), released.toByteArray(), fin.handle());
                } finally {
                    if (!core.poisoned()) {
                        core.call("fh_stream_free", s.handle());
                    }
                }
            }
            case "seqcol":
                return core.raw("fh_seqcol_bytes", engine.get(), input(c.get("data")));
            case "vital_stats":
                return core.raw("fh_vital_stats_bytes", engine.get(), input(c.get("data")));
            case "seqcol_stream": {
                FhCore.Result s = core.raw("fh_seqcol_stream_new", engine.get());
                if (s.rc() != 0) {
                    return s;
                }
                try {
                    byte[] data = input(c.get("data"));
                    // Pieces of "chunk" bytes, or of the listed sizes ("chunks"); with
                    // "after_rejected", feeding goes on after a rejection, and every later
                    // feed must answer "rejected" too.
                    JsonNode sizes = c.get("chunks");
                    boolean afterRejected = c.has("after_rejected") && c.get("after_rejected").asBoolean();
                    boolean rejected = false;
                    for (int i = 0, k = 0; i < data.length; k++) {
                        int n = sizes == null ? c.get("chunk").asInt()
                                : k < sizes.size() ? sizes.get(k).asInt() : data.length - i;
                        byte[] piece = Arrays.copyOfRange(data, i, Math.min(data.length, i + n));
                        i += n;
                        FhCore.Result f = core.raw("fh_seqcol_stream_feed", s.handle(), piece);
                        if (f.rc() != 0) {
                            return f;
                        }
                        boolean now = f.json().contains("\"rejected\"");
                        if (rejected && !now) {
                            return new FhCore.Result(-1, "a feed after the rejection answered " + f.json(),
                                    new byte[0], 0);
                        }
                        if (now) {
                            rejected = true;
                            if (!afterRejected) {
                                break;
                            }
                        }
                    }
                    return core.raw("fh_seqcol_stream_finish", s.handle());
                } finally {
                    if (!core.poisoned()) {
                        core.call("fh_stream_free", s.handle());
                    }
                }
            }
            case "vital_stats_stream": {
                FhCore.Result s = core.raw("fh_vital_stats_stream_new", engine.get());
                if (s.rc() != 0) {
                    return s;
                }
                try {
                    byte[] data = input(c.get("data"));
                    // Pieces of "chunk" bytes, or exactly the listed sizes ("chunks", empty ones
                    // fed too); with "after_complete", feeding goes on after the verdict, and
                    // every later feed must answer "complete" too.
                    JsonNode sizes = c.get("chunks");
                    boolean afterComplete = c.has("after_complete") && c.get("after_complete").asBoolean();
                    boolean complete = false;
                    for (int i = 0, k = 0; sizes != null ? k < sizes.size() : i < data.length; k++) {
                        int n = sizes == null ? c.get("chunk").asInt() : sizes.get(k).asInt();
                        byte[] piece = Arrays.copyOfRange(data, i, Math.min(data.length, i + n));
                        i += n;
                        FhCore.Result f = core.raw("fh_vital_stats_stream_feed", s.handle(), piece);
                        if (f.rc() != 0) {
                            return f;
                        }
                        boolean now = f.json().contains("\"complete\"");
                        if (complete && !now) {
                            return new FhCore.Result(-1, "a feed after the verdict answered " + f.json(),
                                    new byte[0], 0);
                        }
                        if (now) {
                            complete = true;
                            if (!afterComplete) {
                                break;
                            }
                        }
                    }
                    return core.raw("fh_vital_stats_stream_finish", s.handle());
                } finally {
                    if (!core.poisoned()) {
                        core.call("fh_stream_free", s.handle());
                    }
                }
            }
            case "combine":
                return core.raw("fh_combine_bytes", engine.get(), c.get("meta_c").asInt(),
                        input(c.get("metadata")), c.get("seq_c").asInt(), input(c.get("sequence")));
            case "combine_stream": {
                // New; pass 1 (the sequence in "hash_chunk" pieces or the listed "hash_chunks",
                // until the end or "rejected"); its end; pass 2 (the "second" input or the
                // sequence again, each piece fed again from what it consumed, until the end or
                // "rejected"); finish. The data is every output byte released, concatenated.
                FhCore.Result s = core.raw("fh_combine_stream_new", engine.get(), c.get("meta_c").asInt(),
                        input(c.get("metadata")), c.get("seq_c").asInt());
                if (s.rc() != 0) {
                    return s;
                }
                try {
                    byte[] data = input(c.get("sequence"));
                    boolean rejected = s.json().contains("\"rejected\"");
                    int at = 0;
                    for (int n : sizes(c, "hash", data.length)) {
                        if (rejected) {
                            break;
                        }
                        FhCore.Result f = core.raw("fh_combine_stream_hash", s.handle(),
                                Arrays.copyOfRange(data, at, Math.min(data.length, at + n)));
                        at += n;
                        if (f.rc() != 0) {
                            return f;
                        }
                        rejected = f.json().contains("\"rejected\"");
                    }
                    FhCore.Result end = core.raw("fh_combine_stream_hash_end", s.handle());
                    if (end.rc() != 0) {
                        return end;
                    }
                    java.io.ByteArrayOutputStream released = new java.io.ByteArrayOutputStream();
                    if (end.json().contains("\"write\"")) {
                        byte[] again = c.hasNonNull("second") ? input(c.get("second")) : data;
                        int from = 0;
                        pieces:
                        for (int n : sizes(c, "write", again.length)) {
                            int stop = Math.min(again.length, from + n);
                            // At least one call for an empty piece.
                            for (int i = from; i < stop || i == from; ) {
                                FhCore.Result f = core.raw("fh_combine_stream_write", s.handle(),
                                        Arrays.copyOfRange(again, i, stop));
                                if (f.rc() != 0) {
                                    return f;
                                }
                                if (f.data().length >= COMBINE_BOUND) {
                                    throw new AssertionError(c.get("id").asText() + ": one write released " + f.data().length);
                                }
                                released.write(f.data());
                                JsonNode progress = JSON.readTree(f.json());
                                if (progress.get("progress").asText().equals("rejected")) {
                                    break pieces;
                                }
                                int consumed = progress.get("consumed").asInt();
                                if (stop > i && consumed <= 0) {
                                    throw new AssertionError(c.get("id").asText() + ": no progress");
                                }
                                i += consumed;
                                if (i >= stop) {
                                    break;
                                }
                            }
                            from = stop;
                        }
                    }
                    FhCore.Result fin = core.raw("fh_combine_stream_finish", s.handle());
                    if (fin.rc() != 0) {
                        return fin;
                    }
                    released.write(fin.data());
                    return new FhCore.Result(fin.rc(), fin.json(), released.toByteArray(), fin.handle());
                } finally {
                    if (!core.poisoned()) {
                        core.call("fh_stream_free", s.handle());
                    }
                }
            }
            case "convert":
                return core.raw("fh_convert_bytes", engine.get(), c.get("from_c").asInt(),
                        input(c.get("data")), c.get("to_c").asInt());
            case "convert_stream": {
                // Interface 0.10: pieces as for "vital_stats_stream", then the finish, whose data
                // is the converted document.
                FhCore.Result s = core.raw("fh_convert_stream_new", engine.get(), c.get("from_c").asInt(),
                        c.get("to_c").asInt());
                if (s.rc() != 0) {
                    return s;
                }
                try {
                    byte[] data = input(c.get("data"));
                    JsonNode sizes = c.get("chunks");
                    boolean afterComplete = c.has("after_complete") && c.get("after_complete").asBoolean();
                    boolean complete = false;
                    for (int i = 0, k = 0; sizes != null ? k < sizes.size() : i < data.length; k++) {
                        int n = sizes == null ? c.get("chunk").asInt() : sizes.get(k).asInt();
                        byte[] piece = Arrays.copyOfRange(data, i, Math.min(data.length, i + n));
                        i += n;
                        FhCore.Result f = core.raw("fh_convert_stream_feed", s.handle(), piece);
                        if (f.rc() != 0) {
                            return f;
                        }
                        boolean now = f.json().contains("\"complete\"");
                        if (complete && !now) {
                            return new FhCore.Result(-1, "a feed after the verdict answered " + f.json(),
                                    new byte[0], 0);
                        }
                        if (now) {
                            complete = true;
                            if (!afterComplete) {
                                break;
                            }
                        }
                    }
                    return core.raw("fh_convert_stream_finish", s.handle());
                } finally {
                    if (!core.poisoned()) {
                        core.call("fh_stream_free", s.handle());
                    }
                }
            }
            case "migrate":
                // Interface 0.12.
                return core.raw("fh_migrate_bytes", engine.get(), c.get("container").asInt(),
                        input(c.get("data")), utf8(c.get("migrate_options").asText()));
            case "migrate_stream": {
                // Interface 0.12. New; pass 1 (the input in "hash_chunk" pieces or the listed
                // "hash_chunks"); its end; when it says "write", pass 2 (the "second" input or the
                // input again, each piece fed again from what it consumed); finish. The data is
                // every output byte released, concatenated.
                FhCore.Result s = core.raw("fh_migrate_stream_new", engine.get(), c.get("container").asInt(),
                        utf8(c.get("migrate_options").asText()));
                if (s.rc() != 0) {
                    return s;
                }
                try {
                    byte[] data = input(c.get("data"));
                    int at = 0;
                    for (int n : sizes(c, "hash", data.length)) {
                        FhCore.Result f = core.raw("fh_migrate_stream_hash", s.handle(),
                                Arrays.copyOfRange(data, at, Math.min(data.length, at + n)));
                        at += n;
                        if (f.rc() != 0) {
                            return f;
                        }
                    }
                    FhCore.Result end = core.raw("fh_migrate_stream_hash_end", s.handle());
                    if (end.rc() != 0) {
                        return end;
                    }
                    java.io.ByteArrayOutputStream released = new java.io.ByteArrayOutputStream();
                    if (JSON.readTree(end.json()).get("progress").asText().equals("write")) {
                        byte[] again = c.hasNonNull("second") ? input(c.get("second")) : data;
                        int from = 0;
                        for (int n : sizes(c, "write", again.length)) {
                            int stop = Math.min(again.length, from + n);
                            // At least one call for an empty piece.
                            for (int i = from; i < stop || i == from; ) {
                                FhCore.Result f = core.raw("fh_migrate_stream_write", s.handle(),
                                        Arrays.copyOfRange(again, i, stop));
                                if (f.rc() != 0) {
                                    return f;
                                }
                                if (f.data().length >= COMBINE_BOUND) {
                                    throw new AssertionError(c.get("id").asText() + ": one write released " + f.data().length);
                                }
                                released.write(f.data());
                                int consumed = JSON.readTree(f.json()).get("consumed").asInt();
                                if (stop > i && consumed <= 0) {
                                    throw new AssertionError(c.get("id").asText() + ": no progress");
                                }
                                i += consumed;
                                if (i >= stop) {
                                    break;
                                }
                            }
                            from = stop;
                        }
                    }
                    FhCore.Result fin = core.raw("fh_migrate_stream_finish", s.handle());
                    if (fin.rc() != 0) {
                        return fin;
                    }
                    released.write(fin.data());
                    return new FhCore.Result(fin.rc(), fin.json(), released.toByteArray(), fin.handle());
                } finally {
                    if (!core.poisoned()) {
                        core.call("fh_stream_free", s.handle());
                    }
                }
            }
            case "ledger_merge":
                return core.raw("fh_migrate_ledger_merge", engine.get(), input(c.get("ledger")),
                        input(c.get("entry")));
            case "parent_links": {
                // A file named by several parents is read and copied in once.
                Map<String, byte[]> files = new HashMap<>();
                java.util.function.Function<JsonNode, byte[]> data = spec -> files.computeIfAbsent(
                        spec.has("path") ? spec.get("path").asText() : spec.get("b64").asText(), k -> {
                            try {
                                return input(spec);
                            } catch (Exception e) {
                                throw new RuntimeException(e);
                            }
                        });
                List<FhParent> parents = new ArrayList<>();
                for (JsonNode p : c.get("parents")) {
                    parents.add(new FhParent(Base64.getDecoder().decode(p.get("label_b64").asText()),
                            p.get("container").asInt(), data.apply(p.get("data"))));
                }
                return core.rawParentLinks(engine.get(), c.get("target_c").asInt(),
                        data.apply(c.get("target")), parents, (int) c.get("flags").asLong());
            }
            case "fhgm": {
                // The same bytes named twice are read and copied in once.
                Map<String, byte[]> files = new HashMap<>();
                java.util.function.Function<JsonNode, byte[]> data = spec -> files.computeIfAbsent(
                        spec.has("path") ? spec.get("path").asText() : spec.get("b64").asText(), k -> {
                            try {
                                return input(spec);
                            } catch (Exception e) {
                                throw new RuntimeException(e);
                            }
                        });
                List<byte[]> predecessors = new ArrayList<>();
                for (JsonNode p : c.get("predecessors")) {
                    predecessors.add(data.apply(p));
                }
                return core.rawFhgm(engine.get(), data.apply(c.get("data")), predecessors,
                        c.get("contract").asInt(), (int) c.get("flags").asLong());
            }
            case "engine_new": {
                FhCore.Result r = core.raw("fh_engine_new", (Object) utf8(c.get("options").asText()));
                if (r.rc() != 0) {
                    return r;
                }
                FhCore.Result info = core.raw("fh_engine_info", r.handle());
                core.call("fh_engine_free", r.handle());
                return info;
            }
            case "container_for_name":
                return new FhCore.Result(0, Integer.toString(core.containerForName(c.get("name").asText())),
                        new byte[0], 0);
            default:
                throw new IllegalArgumentException("unknown call " + call);
        }
    }

    @Test
    void wasmEqualsNativeOverEveryParityCase() throws Exception {
        String cases = System.getProperty("fhcore.cases", "");
        FhCoreTest.need(!cases.isEmpty(), "set -Dfhcore.cases to the native case file");
        String nativeReceipt = System.getProperty("fhcore.nativeReceipt", "");
        FhCoreTest.need(!nativeReceipt.isEmpty(), "set -Dfhcore.nativeReceipt to the native receipt");
        String mode = System.getProperty("fhcore.mode", "precompiled");
        long t0 = System.nanoTime();
        FhCore core = switch (mode) {
            case "precompiled" -> FhCore.load();
            case "compiled" -> new FhCore(FhCore.bundledModule(), true);
            case "interpreted" -> FhCore.loadInterpreted();
            default -> throw new IllegalArgumentException("-Dfhcore.mode: precompiled, compiled or interpreted, not " + mode);
        };
        long t1 = System.nanoTime();
        Map<String, Integer> engines = new HashMap<>();
        Map<String, Integer> byCall = new TreeMap<>();
        List<String> failures = new ArrayList<>();
        int n = 0;
        try (BufferedReader in = Files.newBufferedReader(Path.of(cases), StandardCharsets.UTF_8)) {
            String line;
            while ((line = in.readLine()) != null) {
                if (line.isEmpty()) {
                    continue;
                }
                JsonNode c = JSON.readTree(line);
                n++;
                byCall.merge(c.get("call").asText(), 1, Integer::sum);
                FhCore.Result got = run(core, engines, c);
                String data = c.get("data_sha256").isNull() ? null : sha256(got.data());
                String want = c.get("data_sha256").isNull() ? null : c.get("data_sha256").asText();
                if (got.rc() != c.get("rc").asInt() || !got.json().equals(c.get("json").asText())
                        || !java.util.Objects.equals(data, want)) {
                    failures.add(c.get("id").asText() + " rc=" + got.rc() + "/" + c.get("rc").asInt());
                }
            }
        }
        ObjectNode receipt = JSON.createObjectNode();
        receipt.put("harness", "mvn test (java/.../ParityTest.java), Chicory " + mode);
        receipt.put("mode", mode);
        receipt.put("java", System.getProperty("java.version"));
        receipt.put("chicory", System.getProperty("chicory.version", "see pom.xml"));
        receipt.put("cases", n);
        receipt.set("byCall", JSON.valueToTree(byCall));
        receipt.put("equal", n - failures.size());
        receipt.put("failureCount", failures.size());
        receipt.set("failures", JSON.valueToTree(failures.subList(0, Math.min(50, failures.size()))));
        receipt.put("instantiateSeconds", (t1 - t0) / 1e9);
        receipt.put("seconds", (System.nanoTime() - t0) / 1e9);
        receipt.put("ciRunId", System.getenv("GITHUB_RUN_ID"));
        String text = JSON.writerWithDefaultPrettyPrinter().writeValueAsString(receipt);
        System.out.println(text);
        String receiptPath = System.getProperty("fhcore.receipt", "");
        if (!receiptPath.isEmpty()) {
            Path p = Path.of(receiptPath);
            Files.createDirectories(p.getParent());
            Files.writeString(p, text + "\n");
        }
        assertEquals(0, failures.size(), failures.size() + " cases differ: " + failures);
        assertTrue(n > 9000, "only " + n + " cases");
        if (!nativeReceipt.isEmpty()) {
            JsonNode nat = JSON.readTree(Path.of(nativeReceipt).toFile());
            assertEquals(nat.get("cases").asInt(), n, "case count differs from the native receipt");
            assertEquals(nat.get("byCall"), JSON.valueToTree(byCall), "per-call counts differ from the native receipt");
        }
    }

    /**
     * The room oracle over every parity case (specs/021 R-01, SC-002, T008): the cases replayed on
     * the {@code room-oracle} build ({@code -Dfhcore.oracleModule}), the same bytes required, and
     * after each case no overrun; a case of each call has its crossings probed ({@link RoomOracle#probeCrossings}).
     */
    @Test
    void theRoomOracleOverEveryParityCase() throws Exception {
        String cases = System.getProperty("fhcore.cases", "");
        Assumptions.assumeTrue(RoomOracle.ON && !cases.isEmpty(), "set -Dfhcore.oracleModule and -Dfhcore.cases");
        String only = System.getProperty("fhcore.oracleOnly", "");
        FhCore core = RoomOracle.core();
        Map<String, Integer> engines = new HashMap<>();
        List<String> differ = new ArrayList<>();
        int n = 0;
        int overruns = 0;
        int probed = 0;
        try (BufferedReader in = Files.newBufferedReader(Path.of(cases), StandardCharsets.UTF_8)) {
            String line;
            while ((line = in.readLine()) != null) {
                if (line.isEmpty()) {
                    continue;
                }
                JsonNode c = JSON.readTree(line);
                String id = c.get("id").asText();
                if (!only.isEmpty() && !java.util.regex.Pattern.compile(only).matcher(id).find()) {
                    continue;
                }
                n++;
                String call = c.get("call").asText();
                // The engine is made before the crossings count (as each probe does).
                if (c.has("engine") && !call.equals("engine_new") && !engines.containsKey(c.get("engine").asText())) {
                    engines.put(c.get("engine").asText(),
                            core.raw("fh_engine_new", (Object) utf8(c.get("engine").asText())).handle());
                }
                RoomOracle.check(core, "the engine of parity case " + id);
                RoomOracle.probe(core, -1);
                FhCore.Result got = run(core, engines, c);
                String data = c.get("data_sha256").isNull() ? null : sha256(got.data());
                String want = c.get("data_sha256").isNull() ? null : c.get("data_sha256").asText();
                if (got.rc() != c.get("rc").asInt() || !got.json().equals(c.get("json").asText())
                        || !java.util.Objects.equals(data, want)) {
                    differ.add(id);
                }
                List<JsonNode> found = RoomOracle.check(core, "parity case " + id);
                overruns += found.size();
                if (RoomOracle.shouldProbe(call, RoomOracle.crossings(core))) {
                    probed++;
                    RoomOracle.probeCrossings(found, k -> {
                        try {
                            FhCore probe = RoomOracle.core();
                            Map<String, Integer> own = new HashMap<>();
                            if (c.has("engine") && !call.equals("engine_new")) {
                                own.put(c.get("engine").asText(),
                                        probe.raw("fh_engine_new", (Object) utf8(c.get("engine").asText())).handle());
                                RoomOracle.violations(probe);
                            }
                            RoomOracle.probe(probe, k);
                            String error = null;
                            try {
                                run(probe, own, c);
                            } catch (FhException e) {
                                // A host error after a refused block, or the trap: probe.poisoned() says which.
                                error = e.getMessage();
                            }
                            return new RoomOracle.Replay(probe, error);
                        } catch (Exception e) {
                            throw new RuntimeException(e);
                        }
                    }, "parity case " + id);
                }
            }
        }
        System.out.println("room oracle: " + n + " parity cases, " + overruns + " baseline overruns, " + probed + " cases probed");
        assertEquals(List.of(), differ.subList(0, Math.min(50, differ.size())), differ.size() + " cases differ on the oracle build");
    }
}
