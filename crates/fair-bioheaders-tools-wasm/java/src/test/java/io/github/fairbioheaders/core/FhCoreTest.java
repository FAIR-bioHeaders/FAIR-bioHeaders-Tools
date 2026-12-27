// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import static org.junit.jupiter.api.Assertions.assertArrayEquals;
import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.dylibso.chicory.wasm.Parser;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.io.ByteArrayInputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import java.security.MessageDigest;
import java.util.ArrayList;
import java.util.HexFormat;
import java.util.List;
import org.junit.jupiter.api.AfterEach;
import org.junit.jupiter.api.Assumptions;
import org.junit.jupiter.api.Test;

/** The JVM host's API (specs/017-wasm-core): calls, handles, failures and traps. */
class FhCoreTest {
    private static final ObjectMapper JSON = new ObjectMapper();

    /**
     * The room oracle (specs/021 R-01): every instance a test made with {@link
     * RoomOracle#sweepCore()} is checked when the test ends, if a sweep step did not check it
     * already.
     */
    @AfterEach
    void checkTheRoomOracle() throws Exception {
        RoomOracle.checkStep("the end of the test");
    }

    // -Dfhcore.require=true (CI): a missing input fails instead of skipping.
    static final boolean REQUIRE = Boolean.getBoolean("fhcore.require");

    static void need(boolean present, String what) {
        if (REQUIRE) {
            assertTrue(present, what + " (required: -Dfhcore.require=true)");
        } else {
            Assumptions.assumeTrue(present, what);
        }
    }

    private static byte[] corpus(String rel) throws Exception {
        String spec = System.getenv("FH_SPEC_34BBE21A");
        need(spec != null, "set FH_SPEC_34BBE21A");
        return Files.readAllBytes(Path.of(spec, "conformance", rel));
    }

    @Test
    void infoVerifyValidateAndStream() throws Exception {
        FhCore core = FhCore.load();
        try (FhEngine engine = core.engine()) {
            JsonNode info = JSON.readTree(engine.info());
            assertEquals(FhCore.WASM_INTERFACE_MAJOR + "." + FhCore.WASM_INTERFACE_MINOR, info.get("wasm_interface").asText());
            // The default profile is family-1 (specs/020); python stays selectable.
            assertEquals("family-1", info.get("provenance").get("profile_id").asText());
            try (FhEngine python = core.engine("{\"profile\":\"python\"}")) {
                assertEquals("python", JSON.readTree(python.info()).get("provenance").get("profile_id").asText());
            }
            byte[] file = corpus("valid/fasta-lf.fhr.fasta");
            JsonNode report = JSON.readTree(engine.verify(file));
            assertEquals("valid", report.get("outcome").asText());
            assertTrue(report.get("checksum").get("matches").asBoolean());
            JsonNode validated = JSON.readTree(engine.validate(file, FhCore.C_FASTA));
            assertEquals("valid", validated.get("outcome").asText());
            String streamed = engine.verify(new ByteArrayInputStream(file), FhCore.OP_VERIFY, FhCore.C_FASTA, 7);
            assertEquals(engine.verify(file, FhCore.OP_VERIFY, FhCore.C_FASTA), streamed);
        }
    }

    @Test
    void theThreeMachinesGiveTheSameResults() throws Exception {
        // load(): the jar's build-time translation; the run-time compiler; the interpreter.
        // The corpus files when FH_SPEC_34BBE21A is set (required in CI); otherwise small inputs
        // of the same kinds, so the comparison runs without the corpus.
        boolean haveCorpus = System.getenv("FH_SPEC_34BBE21A") != null || REQUIRE;
        byte[] fasta = haveCorpus ? corpus("valid/fasta-lf.fhr.fasta")
                : ">s1 a sequence\nACGTACGTAC\nGT\n".getBytes(StandardCharsets.US_ASCII);
        byte[] gff = haveCorpus ? corpus("valid/fhgff3-crlf.fhgff3.gff3")
                : "##gff-version 3\r\nchr1\t.\tgene\t1\t10\t.\t+\t.\tID=g1\r\n".getBytes(StandardCharsets.US_ASCII);
        List<String> results = new ArrayList<>();
        for (FhCore core : List.of(
                FhCore.load(), new FhCore(FhCore.bundledModule(), true), FhCore.loadInterpreted())) {
            try (FhEngine engine = core.engine()) {
                results.add(engine.info() + engine.verify(fasta) + engine.headerReport("in.gff3", gff)
                        + engine.strip(fasta, FhCore.C_AUTO).json());
            }
        }
        assertEquals(results.get(0), results.get(1));
        assertEquals(results.get(0), results.get(2));
    }

    @Test
    void theJarCarriesTheLicenceFilesAndTheTranslatedModule() throws Exception {
        for (String name : List.of(
                "META-INF/LICENSE", "META-INF/THIRD-PARTY-LICENSES.yaml",
                "META-INF/THIRD-PARTY-LICENSES-SUPPLEMENT.json", "META-INF/CPYTHON-3.13.16-LICENSE.txt",
                "io/github/fairbioheaders/core/fhcore.wasm", "io/github/fairbioheaders/core/FhcoreModule.meta")) {
            try (InputStream in = FhCore.class.getClassLoader().getResourceAsStream(name)) {
                assertTrue(in != null && in.read() >= 0, name + " is not on the class path");
            }
        }
        try (InputStream in = FhCore.class.getClassLoader().getResourceAsStream("META-INF/THIRD-PARTY-LICENSES.yaml")) {
            String notices = new String(in.readAllBytes(), StandardCharsets.UTF_8);
            assertTrue(notices.startsWith("root_name: fair-bioheaders-tools-wasm\n"), "Wasm workspace notices");
            assertTrue(!notices.contains("NOT FOUND"), "notices with NOT FOUND licence texts");
        }
        // The translated classes (FhCore.load()) and fhcore.wasm (the interpreter and the
        // run-time compiler) are of the same module: the build records the SHA-256 of the module
        // it translated, and it is fhcore.wasm's.
        ClassLoader loader = FhCore.class.getClassLoader();
        try (InputStream wasm = loader.getResourceAsStream("io/github/fairbioheaders/core/fhcore.wasm");
                InputStream recorded = loader.getResourceAsStream("io/github/fairbioheaders/core/FhcoreModule.wasm.sha256")) {
            assertTrue(recorded != null, "FhcoreModule.wasm.sha256 is not on the class path");
            String sha = HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(wasm.readAllBytes()));
            assertEquals(sha, new String(recorded.readAllBytes(), StandardCharsets.US_ASCII).strip(),
                    "the Chicory classes were translated from another module than fhcore.wasm");
        }
    }

    @Test
    void headerReportAndStrip() throws Exception {
        try (FhEngine engine = FhCore.load().engine()) {
            JsonNode hr = JSON.readTree(engine.headerReport("input.gff3", corpus("valid/fhgff3-crlf.fhgff3.gff3")));
            assertEquals("report", hr.get("status").asText());
            FhCore.Result stripped = engine.strip(corpus("valid/fasta-lf.fhr.fasta"), FhCore.C_FASTA);
            JsonNode s = JSON.readTree(stripped.json());
            assertEquals("stripped", s.get("status").asText());
            assertEquals(s.get("payload_bytes").asInt(), stripped.data().length);
            assertTrue(!new String(stripped.data(), StandardCharsets.UTF_8).contains(";~"));
        }
    }

    @Test
    void seqcolWholeAndChunkedAndVitalStats() throws Exception {
        try (FhEngine engine = FhCore.load().engine()) {
            byte[] file = corpus("valid/fasta-lf.fhr.fasta");
            String whole = engine.seqcol(file);
            JsonNode w = JSON.readTree(whole);
            assertEquals("computed", w.get("status").asText());
            assertEquals(32, w.get("digest").asText().length());
            assertEquals(whole, engine.seqcol(new ByteArrayInputStream(file), 7));
            byte[] late = ";~a: b\n>s\nA\n;~late: x\n".getBytes(StandardCharsets.UTF_8);
            assertEquals("rejected", JSON.readTree(engine.seqcol(late)).get("status").asText());
            try (FhSeqColStream s = engine.seqcolStream()) {
                assertTrue(s.feed(late));
                assertEquals(engine.seqcol(late), s.finish());
                assertEquals(5, assertThrows(FhException.class, s::finish).code());
            }
            JsonNode stats = JSON.readTree(engine.vitalStats(file));
            assertEquals("computed", stats.get("status").asText());
            long total = 0;
            for (JsonNode n : w.get("lengths")) {
                total += n.asLong();
            }
            assertEquals(total, stats.get("total_base_pairs").asLong());
            assertEquals("no-stats", JSON.readTree(engine.vitalStats(">s\n".getBytes(StandardCharsets.UTF_8))).get("status").asText());
        }
    }

    @Test
    void seqcolBombsStopAtTheSeqColMemoryBytesLimitAndWhitespaceRunsAreNotHeld() throws Exception {
        FhCore core = RoomOracle.sweepCore();
        long base = core.memoryBytes();
        // A 1 MiB seqcol_memory_bytes: a small gzip of one 64 MiB name, or of 20,000 records, is a limit
        // rejection, not a trap, whole or chunked.
        try (FhEngine engine = core.engine("{\"limits\":{\"seqcol_memory_bytes\":1048576}}")) {
            byte[] name = new byte[64 << 20];
            java.util.Arrays.fill(name, (byte) 'a');
            name[0] = '>';
            java.io.ByteArrayOutputStream named = new java.io.ByteArrayOutputStream();
            named.write(name);
            named.write("\nACGT\n".getBytes(StandardCharsets.UTF_8));
            for (byte[] bomb : new byte[][] {gzip(named.toByteArray(), 9),
                    gzip(">r\nA\n".repeat(20000).getBytes(StandardCharsets.UTF_8), 9)}) {
                assertTrue(bomb.length < 1 << 20, bomb.length + " compressed bytes");
                for (String json : new String[] {engine.seqcol(bomb), engine.seqcol(new ByteArrayInputStream(bomb), 4096)}) {
                    JsonNode r = JSON.readTree(json);
                    assertEquals("rejected", r.get("status").asText());
                    assertEquals("LIMIT.seqcol-memory-bytes", r.get("diagnostic").get("code").asText());
                    assertTrue(r.get("diagnostic").get("message").asText().contains("seqcol_memory_bytes limit of 1048576 bytes"));
                }
            }
            assertTrue(core.memoryBytes() - base <= 16 << 20, "linear memory grew " + (core.memoryBytes() - base));
            assertEquals("computed", JSON.readTree(engine.seqcol(">s\nACGT\n".getBytes(StandardCharsets.UTF_8)))
                    .get("status").asText());
        }
        // A 1 MiB in_memory_decompressed_bytes no longer bounds a collection (interface 0.5).
        try (FhEngine engine = core.engine("{\"limits\":{\"in_memory_decompressed_bytes\":1048576}}")) {
            JsonNode r = JSON.readTree(engine.seqcol(gzip(">r\nA\n".repeat(20000).getBytes(StandardCharsets.UTF_8), 9)));
            assertEquals("computed", r.get("status").asText());
            assertEquals(20000, r.get("names").size());
        }
        // 256 MiB of spaces inside a sequence line, default limits: computed, and the run is
        // hashed as it is read, not held.
        java.io.ByteArrayOutputStream spaced = new java.io.ByteArrayOutputStream();
        spaced.write(">r\nA".getBytes(StandardCharsets.UTF_8));
        byte[] spaces = new byte[256 << 20];
        java.util.Arrays.fill(spaces, (byte) ' ');
        spaced.write(spaces);
        spaced.write("C\n".getBytes(StandardCharsets.UTF_8));
        byte[] seq = gzip(spaced.toByteArray(), 9);
        spaced = null;
        long before = core.memoryBytes();
        try (FhEngine engine = core.engine()) {
            JsonNode r = JSON.readTree(engine.seqcol(seq));
            assertEquals("computed", r.get("status").asText());
            assertEquals(spaces.length + 2L, r.get("lengths").get(0).asLong());
        }
        assertTrue(core.memoryBytes() - before <= 16 << 20, "linear memory grew " + (core.memoryBytes() - before));
        assertTrue(!core.poisoned());
    }

    // What the digester counts against seqcol_memory_bytes (seqcol.rs): the document's
    // fixed part, then per record RECORD_BYTES and twice each (ASCII) name byte, and at each step
    // of a name's buffer (0 to 8 bytes, then doubling) the old and the new buffer too.
    private static final long DOCUMENT_BYTES = 1024;
    private static final long RECORD_BYTES = 256;

    private static int[] cycled(int[] cycle, int n) {
        int[] out = new int[n];
        for (int i = 0; i < n; i++) {
            out[i] = cycle[i % cycle.length];
        }
        return out;
    }

    private static boolean accepted(long max, int[] lengths) {
        long held = DOCUMENT_BYTES;
        for (int len : lengths) {
            held += RECORD_BYTES;
            if (held > max) {
                return false;
            }
            long capacity = 0;
            while (capacity < len) {
                long at = capacity + 1;
                long target = Math.max(Math.max(2 * capacity, 8), at);
                if (held + 2 * at + capacity + target > max) {
                    return false;
                }
                capacity = target;
            }
            held += 2L * len;
            if (held > max) {
                return false;
            }
        }
        return true;
    }

    /** The largest count of records cycling through {@code cycle} that {@code max} accepts. */
    private static int largest(long max, int[] cycle) {
        int lo = 0;
        int hi = 1;
        while (accepted(max, cycled(cycle, hi))) {
            lo = hi;
            hi *= 2;
        }
        while (hi - lo > 1) {
            int mid = (lo + hi) >>> 1;
            if (accepted(max, cycled(cycle, mid))) {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        return lo;
    }

    private static byte[] seqcolGzip(int[] lengths) throws Exception {
        java.util.Map<Integer, byte[]> members = new java.util.HashMap<>();
        java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
        for (int n : lengths) {
            byte[] member = members.get(n);
            if (member == null) {
                byte[] record = new byte[1 + n + 6];
                java.util.Arrays.fill(record, (byte) 'a');
                record[0] = '>';
                System.arraycopy("\nACGT\n".getBytes(StandardCharsets.UTF_8), 0, record, 1 + n, 6);
                member = gzip(record, 9);
                members.put(n, member);
            }
            out.write(member);
        }
        return out.toByteArray();
    }

    @Test
    void seqcolMemoryBytesIsItsOwnLimitWithA2GiBDefault() throws Exception {
        FhCore core = FhCore.load();
        try (FhEngine engine = core.engine()) {
            JsonNode applied = JSON.readTree(engine.info()).get("provenance").get("limits_applied");
            assertEquals(1L << 31, applied.get("seqcol_memory_bytes").get("value").asLong());
            assertEquals(false, applied.get("seqcol_memory_bytes").get("raised").asBoolean());
            assertEquals(1L << 30, applied.get("in_memory_decompressed_bytes").get("value").asLong());
            String last = null;
            for (java.util.Iterator<String> it = applied.fieldNames(); it.hasNext(); ) {
                last = it.next();
            }
            assertEquals("seqcol_memory_bytes", last);
        }
        FhException e = assertThrows(FhException.class, () -> core.engine("{\"limits\":{\"seqcol_memory_bytes\":2147483649}}"));
        assertEquals(3, e.code(), e.getMessage());
        assertTrue(e.getMessage().contains("seqcol_memory_bytes"), e.getMessage());
        try (FhEngine raised = core.engine("{\"raise_limits\":{\"seqcol_memory_bytes\":3221225472}}")) {
            JsonNode s = JSON.readTree(raised.info()).get("provenance").get("limits_applied").get("seqcol_memory_bytes");
            assertEquals(3L << 30, s.get("value").asLong());
            assertEquals(true, s.get("raised").asBoolean());
        }
        // The boundary: 1,000 one-byte names fit in exactly 1,024 + 1,000 x 258 + 8 bytes.
        byte[] records = ">r\nA\n".repeat(1000).getBytes(StandardCharsets.UTF_8);
        long fits = 1024 + 1000 * 258 + 8;
        try (FhEngine at = core.engine("{\"limits\":{\"seqcol_memory_bytes\":" + fits + "}}");
                FhEngine below = core.engine("{\"limits\":{\"seqcol_memory_bytes\":" + (fits - 1) + "}}")) {
            JsonNode r = JSON.readTree(at.seqcol(records));
            assertEquals("computed", r.get("status").asText());
            assertEquals(1000, r.get("names").size());
            r = JSON.readTree(below.seqcol(records));
            assertEquals("rejected", r.get("status").asText());
            assertEquals("LIMIT.seqcol-memory-bytes", r.get("diagnostic").get("code").asText());
            assertTrue(r.get("diagnostic").get("message").asText()
                    .contains("seqcol_memory_bytes limit of " + (fits - 1) + " bytes at record 1000"));
        }
        // The FHR header lines the strip stage holds are still bounded by
        // in_memory_decompressed_bytes.
        StringBuilder header = new StringBuilder();
        for (int i = 0; i < 600; i++) {
            header.append(";~key").append(i).append(": ").append("v".repeat(40)).append('\n');
        }
        header.append(">s\nACGT\n");
        try (FhEngine small = core.engine("{\"limits\":{\"in_memory_decompressed_bytes\":65536}}")) {
            JsonNode r = JSON.readTree(small.seqcol(header.toString().getBytes(StandardCharsets.UTF_8)));
            assertEquals("rejected", r.get("status").asText());
            assertEquals("LIMIT.in-memory-decompressed-bytes", r.get("diagnostic").get("code").asText());
        }
    }

    @Test
    void seqcolAtTheLimitStaysNearItAtTheLargestAcceptedCount() throws Exception {
        // A 64 MiB seqcol_memory_bytes; names of 2^16 and 2^16 + 1, 2^20 and 2^20 + 1
        // bytes (a buffer that doubled as the name grew) and mixed lengths, whole and chunked.
        // The largest count the limit accepts is computed and one more record is rejected. The
        // module's memory grows to about the limit: the allocator's fragmentation comes on top,
        // and a whole call holds its input too.
        final long limit = 64L << 20;
        final long slack = 4L << 20;
        int[] mixed = {1, (1 << 12) + 1, 300, (1 << 16) + 1, 17, 1 << 14};
        Object[][] cases = {
            {new int[] {1 << 16}, false},
            {new int[] {(1 << 16) + 1}, false},
            {new int[] {1 << 20}, false},
            {new int[] {(1 << 20) + 1}, false},
            {mixed, false},
            {new int[] {(1 << 16) + 1}, true},
            {mixed, true},
        };
        for (Object[] k : cases) {
            int[] cycle = (int[]) k[0];
            boolean chunked = (Boolean) k[1];
            int fits = largest(limit, cycle);
            for (int count : new int[] {fits, fits + 1}) {
                boolean computed = count == fits;
                byte[] input = seqcolGzip(cycled(cycle, count));
                String what = java.util.Arrays.toString(cycle) + " x " + count + (chunked ? " (chunked)" : "");
                FhCore core = RoomOracle.sweepCore();
                try (FhEngine engine = core.engine("{\"limits\":{\"seqcol_memory_bytes\":" + limit + "}}")) {
                    long base = core.memoryBytes();
                    String json = chunked
                            ? engine.seqcol(new ByteArrayInputStream(input), 64 << 10)
                            : engine.seqcol(input);
                    JsonNode r = JSON.readTree(json);
                    if (computed) {
                        assertEquals("computed", r.get("status").asText(), what);
                        assertEquals(count, r.get("names").size());
                    } else {
                        assertEquals("rejected", r.get("status").asText(), what);
                        assertTrue(r.get("diagnostic").get("message").asText()
                                .contains("raise the seqcol_memory_bytes limit"));
                    }
                    long grew = core.memoryBytes() - base;
                    double bound = 1.25 * limit + slack + (chunked ? 0 : input.length);
                    System.out.printf("SeqCol %s %s: linear memory grew %d bytes (%.3f of the limit)%n",
                            what, computed ? "computed" : "rejected", grew, (double) grew / limit);
                    assertTrue(grew <= bound, what + ": linear memory grew " + grew + " > " + bound);
                }
            }
        }
    }

    @Test
    void aResultDocumentOverTheHostsBoundIsARangeErrorAndDoesNotPoison() throws Exception {
        FhCore core = RoomOracle.sweepCore();
        try (FhEngine engine = core.engine()) {
            byte[] file = ">a\nACGT\n>b\nACGT\n".getBytes(StandardCharsets.UTF_8);
            String whole = engine.seqcol(file);
            core.maxResultJsonBytes = whole.length() - 1;
            FhException e = assertThrows(FhException.class, () -> engine.seqcol(file));
            assertEquals(4, e.code());
            assertTrue(!core.poisoned());
            core.maxResultJsonBytes = FhCore.MAX_RESULT_JSON_BYTES;
            assertEquals(whole, engine.seqcol(file));
        }
    }

    // A FASTA body (no header) of `size` bytes: one record of 80-column lines.
    private static byte[] fastaBody(int size) {
        byte[] body = new byte[size];
        java.util.Arrays.fill(body, (byte) 'A');
        body[0] = '>';
        body[1] = 's';
        body[2] = '\n';
        for (int i = 3 + 80; i < size; i += 81) {
            body[i] = '\n';
        }
        body[size - 1] = '\n';
        return body;
    }

    @Test
    void combineAndConvert() throws Exception {
        FhCore core = FhCore.load();
        try (FhEngine engine = core.engine()) {
            byte[] file = corpus("valid/fasta-lf.fhr.fasta");
            int start = new String(file, StandardCharsets.ISO_8859_1).indexOf('>');
            byte[] body = java.util.Arrays.copyOfRange(file, start, file.length);
            FhCore.Result c = engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, body);
            JsonNode doc = JSON.readTree(c.json());
            assertEquals("written", doc.get("status").asText());
            assertEquals("FHR", doc.get("header_type").asText());
            assertEquals(c.data().length, doc.get("output_bytes").asInt());
            assertTrue(doc.get("diagnostic").isNull());
            JsonNode v = JSON.readTree(engine.verify(c.data()));
            assertEquals("valid", v.get("outcome").asText());
            assertEquals(doc.get("checksum").asText(), v.get("checksum").get("computed").asText());
            // Restamping (the file as both inputs) and a gzip sequence give the same plain output.
            assertTrue(java.util.Arrays.equals(c.data(),
                    engine.combine(FhCore.C_FASTA, c.data(), FhCore.C_FASTA, c.data()).data()));
            assertTrue(java.util.Arrays.equals(c.data(),
                    engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, gzip(body, 6)).data()));
            // A rejection is a verdict: no output.
            FhCore.Result late = engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA,
                    ">s\nA\n;~late: x\n".getBytes(StandardCharsets.UTF_8));
            JsonNode rejected = JSON.readTree(late.json());
            assertEquals("rejected", rejected.get("status").asText());
            assertEquals("R10.late-header", rejected.get("diagnostic").get("code").asText());
            assertEquals(0, late.data().length);
            // The containers are checked before anything is read.
            for (int[] bad : new int[][] {{FhCore.C_AUTO, FhCore.C_FASTA}, {FhCore.C_FASTA, FhCore.C_AUTO},
                    {FhCore.C_FASTA, FhCore.C_METADATA_YAML}, {42, FhCore.C_FASTA}}) {
                assertEquals(3, assertThrows(FhException.class,
                        () -> engine.combine(bad[0], file, bad[1], body)).code());
            }
            FhCore.Result y = engine.convert(FhCore.C_FASTA, file, FhCore.C_METADATA_YAML);
            JsonNode ydoc = JSON.readTree(y.json());
            assertEquals("written", ydoc.get("status").asText());
            assertTrue(ydoc.get("checksum").isNull());
            assertEquals(y.data().length, ydoc.get("output_bytes").asInt());
            FhCore.Result j = engine.convert(FhCore.C_METADATA_YAML, y.data(), FhCore.C_METADATA_JSON);
            assertTrue(JSON.readTree(j.data()).isObject());
            FhCore.Result header = engine.convert(FhCore.C_METADATA_JSON, j.data(), FhCore.C_FASTA);
            assertTrue(new String(header.data(), StandardCharsets.UTF_8).startsWith(";~"));
            assertTrue(java.util.Arrays.equals(y.data(),
                    engine.convert(FhCore.C_FASTA, header.data(), FhCore.C_METADATA_YAML).data()));
            FhCore.Result list = engine.convert(FhCore.C_METADATA_YAML, "- a\n".getBytes(StandardCharsets.UTF_8),
                    FhCore.C_METADATA_JSON);
            assertEquals("rejected", JSON.readTree(list.json()).get("status").asText());
            assertEquals(0, list.data().length);
            assertEquals(3, assertThrows(FhException.class,
                    () -> engine.convert(FhCore.C_FASTA, file, FhCore.C_AUTO)).code());
        }
        assertTrue(!core.poisoned());
    }

    @Test
    void combineHoldsItsInputAndOutput() throws Exception {
        // A 160 MiB FASTA, plain and gzip (about 290:1). Measured on a fresh instance: the module
        // holds the input and one output buffer (for gzip, sized by counting the decompressed
        // bytes first).
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] big = fastaBody(160 << 20);
        byte[] packed = gzip(big, 9);
        for (Object[] c : new Object[][] {{"plain", big}, {"gzip", packed}}) {
            String what = (String) c[0];
            byte[] seq = (byte[]) c[1];
            FhCore core = RoomOracle.sweepCore();
            FhEngine engine = core.engine();
            long base = core.memoryBytes();
            FhCore.Result r = engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, seq);
            long grew = core.memoryBytes() - base;
            System.out.printf("combine %s (%d bytes in, %d out): linear memory grew %d bytes (%.3f of the output)%n",
                    what, seq.length, r.data().length, grew, (double) grew / r.data().length);
            assertTrue(grew <= seq.length + r.data().length + (16L << 20), what + ": grew " + grew);
            assertTrue(java.util.Arrays.equals(big, 0, 1000, r.data(), r.data().length - big.length,
                    r.data().length - big.length + 1000), what);
        }
    }

    // The extension-fields vector's record with `keys` more extension keys of `width` bytes each.
    private static byte[] extensionMetadata(int keys, int width) throws Exception {
        StringBuilder s = new StringBuilder();
        for (String line : new String(corpus("valid/fasta-extension-fields.fhr.fasta"), StandardCharsets.ISO_8859_1)
                .split("\n")) {
            if (line.startsWith(";~") && !line.startsWith(";~checksum")) {
                s.append(line.substring(2)).append('\n');
            }
        }
        for (int i = 0; i < keys; i++) {
            s.append("x-k").append(i).append(": ").append("v".repeat(width)).append('\n');
        }
        return s.toString().getBytes(StandardCharsets.UTF_8);
    }

    /**
     * Free memory swept across the point where a call first gives its result: {@code attempt}
     * runs the call with {@code free} bytes left and says whether it gave its result (true) or
     * FH_E_RANGE (false; anything else fails the test). 1 MiB steps up to the first result, then
     * {@code fine} steps from 2 MiB below it to 1 MiB past the first result (review of #315: CI
     * time). Every step is FH_E_RANGE or the result, and once the result fits it always fits.
     * Returns the first fit and the FH_E_RANGE steps.
     */
    /** One step of {@link #sweepFree}. */
    private interface Attempt {
        boolean test(long free) throws Exception;
    }

    /**
     * The width above a call's first result within which a call that checks a record may still
     * run out by chance: its lazily compiled schema validator follows the module's CSPRNG-seeded
     * hashing (review of #322), and so does the heap a stream made first leaves (Tools#371: the
     * combine stream's plain case gives its result from 573,440 or from 655,360 bytes free by
     * the heap's layout). Such sweeps assert no exact edge (decided 2026-12-13); none may trap.
     * Sweeps of calls that check no record keep an exact edge.
     */
    private static final long BAND = 1 << 18;

    private static long[] sweepFree(String what, long start, long fine, Attempt attempt) throws Exception {
        return sweepFree(what, start, fine, 0, attempt);
    }

    /**
     * {@link #sweepFree(String, long, long, Attempt)} for a call whose first result may vary by
     * {@code band} ({@link #BAND} for one that checks a record on a fresh engine). The fine pass
     * starts a coarse step and the band below the coarse fit, so a chance FH_E_RANGE at the
     * coarse step just above the true fit cannot hide every FH_E_RANGE step.
     */
    private static long[] sweepFree(String what, long start, long fine, long band, Attempt attempt)
            throws Exception {
        return sweepFree(what, start, 1 << 20, fine, band, attempt);
    }

    /**
     * {@link #sweepFree(String, long, long, long, Attempt)} with coarse steps of {@code up}
     * bytes (CI time, Tools#336: a call whose every step reads a large input); the fine pass
     * then starts at least that far below the coarse fit, so it still spans the first result.
     */
    private static long[] sweepFree(String what, long start, long up, long fine, long band, Attempt attempt)
            throws Exception {
        // Each step is also checked by the room oracle when it is on (RoomOracle).
        Attempt step = free -> {
            boolean got = attempt.test(free);
            RoomOracle.checkStep(what + ", " + free + " bytes free");
            return got;
        };
        long coarse = Long.MAX_VALUE;
        for (long free = start; coarse == Long.MAX_VALUE; free += up) {
            if (step.test(free)) {
                coarse = free;
            }
        }
        long fits = Long.MAX_VALUE;
        long range = 0;
        // On the fine grid through the coarse fit: whole fine steps below it, at least 2 MiB and
        // the band, but not below the start.
        long below = (Math.max(2L << 20, up) + band + fine - 1) / fine * fine;
        long lowest = coarse - below;
        while (lowest < start) {
            lowest += fine;
        }
        for (long free = lowest; free <= Math.min(fits, coarse) + (1 << 20); free += fine) {
            if (step.test(free)) {
                fits = Math.min(fits, free);
            } else {
                assertTrue(fits == Long.MAX_VALUE || free <= fits + band, what + ": FH_E_RANGE with " + free
                        + " bytes free, its result from " + fits);
                range++;
            }
        }
        assertTrue(fits <= coarse + band && range > 0, what + ": " + range + " ranges, fits " + fits);
        return new long[] {fits, range};
    }

    /** Hold all of Chicory's 2 GiB but {@code free} bytes (a few KiB more, by pages). */
    private static List<long[]> holdAllBut(FhCore core, long free, String what) {
        long toHold = 32767L * 65536 - core.memoryBytes() - free;
        List<long[]> held = new ArrayList<>();
        while (toHold > (1 << 16)) {
            long before = core.memoryBytes();
            long n = Math.min(Integer.MAX_VALUE - 131072, toHold - 32);
            long p = core.call("fh_alloc", n)[0];
            assertTrue(p != 0, what);
            held.add(new long[] {p, n});
            toHold -= core.memoryBytes() - before;
        }
        return held;
    }

    private static JsonNode readJson(String json) {
        try {
            return JSON.readTree(json);
        } catch (java.io.IOException e) {
            throw new java.io.UncheckedIOException(e);
        }
    }

    /**
     * Review of #315: an FHR record whose {@code relatedLink} list fails the schema item by item (a
     * schema error and a link warning each), as a FASTA header or as YAML metadata.
     */
    private static byte[] failingList(boolean fasta, int items) {
        String[] lines = {"schema: https://w3id.org/fair-bioheaders/fhr/v0.5.0", "schemaVersion: '2.1'", "genome: g",
            "relatedLink: [" + "v, ".repeat(items) + "v]"};
        StringBuilder out = new StringBuilder();
        for (String line : lines) {
            out.append(fasta ? ";~" : "").append(line).append('\n');
        }
        if (fasta) {
            out.append(">s\nACGT\n");
        }
        return out.toString().getBytes(StandardCharsets.UTF_8);
    }

    @Test
    void combineAcrossThePointWhereMemoryRunsOutIsRangeOrItsResultNeverATrap() throws Exception {
        // Review of #305 (M1): free memory swept from where the inputs just fit to 1 MiB past where
        // the combine first gives its result (written, or its rejection): 1 MiB steps, then each
        // case's finer steps from 2 MiB below the first result ({@code sweepFree}).
        // Every step is FH_E_RANGE (the host's condition, naming the remedy) or that result, and
        // the instance stays usable: the output buffer and the working room for the rest of the
        // call are reserved fallibly. Each step holds the rest of Chicory's 2 GiB, so the cases
        // are fewer and smaller than the JS host's: plain, dense metadata (many small nodes), a
        // restamp (the same array as both inputs is copied in once), a gzip GFF3 that is one
        // line (its line 1 is held up to the header limit), and the third review's metadata.
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] body = fastaBody(1 << 20);
        byte[] restamp = new byte[file.length + body.length];
        System.arraycopy(file, 0, restamp, 0, file.length);
        System.arraycopy(body, 0, restamp, file.length, body.length);
        byte[] oneLine = new byte[1 << 20];
        java.util.Arrays.fill(oneLine, (byte) 'A');
        byte[] version = "##gff-version 3".getBytes(StandardCharsets.US_ASCII);
        System.arraycopy(version, 0, oneLine, 0, version.length);
        byte[] dense = ("{\"schema\":\"https://w3id.org/fair-bioheaders/fhr/v0.4.0\",\"schemaVersion\":\"2.0\",\"x\":["
                + "{\"a\":1},".repeat(2000) + "1]}").getBytes(StandardCharsets.UTF_8);
        // Third review of #305: metadata whose room was misjudged (gzip charged by its compressed
        // bytes, a header that expands when written or read, a FASTA header after a stray first
        // line), each with a tiny sequence.
        byte[] tiny = fastaBody(1024);
        String b = "schema: https://w3id.org/fair-bioheaders/fhr/v0.4.0\nschemaVersion: '2.0'\n";
        String j = "\"schema\":\"https://w3id.org/fair-bioheaders/fhr/v0.4.0\",\"schemaVersion\":\"2.0\"";
        byte[] denseGzip = gzip(("{" + j + ",\"x\":[" + "{\"a\":1},".repeat(6500) + "1]}")
                .getBytes(StandardCharsets.UTF_8), 9);
        byte[] lineBreaks = (b + "x: \"" + "a\\n".repeat(60000) + "\"\n").getBytes(StandardCharsets.UTF_8);
        byte[] floats = ("{" + j + ",\"x\":[" + "1.5e300,".repeat(19000) + "1]}").getBytes(StandardCharsets.UTF_8);
        byte[] dotExp = (b + "x: [" + "1.e+300,".repeat(19000) + "1]\n").getBytes(StandardCharsets.UTF_8);
        byte[] gfaVt = ("\u000b\n#~" + b.replace("\n", "\n#~") + "x:\n" + "#~- a\n".repeat(9000) + "S\t1\tACGT\n")
                .getBytes(StandardCharsets.UTF_8);
        byte[] strayLine = ("ACGT junk first line\n;~" + b.replace("\n", "\n;~") + "x:\n" + ";~- a\n".repeat(9000)
                + ">s\nACGT\n").getBytes(StandardCharsets.UTF_8);
        Object[][] cases = {
            {"plain", file, FhCore.C_FASTA, body, FhCore.C_FASTA},
            {"dense metadata", dense, FhCore.C_METADATA_JSON, body, FhCore.C_FASTA},
            {"restamp", restamp, FhCore.C_FASTA, restamp, FhCore.C_FASTA},
            {"gff3 one line gzip", corpus("valid/fhgff3-crlf.fhgff3.gff3"), FhCore.C_GFF3, gzip(oneLine, 9), FhCore.C_GFF3},
            // These need tens of MiB to fit, so they are swept in 256 KiB steps (the windows
            // where they trapped were 1.5 MiB wide or more).
            {"gzip dense metadata", denseGzip, FhCore.C_METADATA_JSON, tiny, FhCore.C_FASTA, 1L << 18},
            {"a scalar of line breaks", lineBreaks, FhCore.C_METADATA_YAML, tiny, FhCore.C_FASTA, 1L << 18},
            {"many large floats", floats, FhCore.C_METADATA_JSON, tiny, FhCore.C_FASTA, 1L << 18},
            {"a FASTA header after a stray line", strayLine, FhCore.C_FASTA, tiny, FhCore.C_FASTA, 1L << 18},
            // Review of #308: `1.e+300` is a number too; a GFA whose first line is a vertical tab
            // (blank to the framer) keeps its header phase open.
            {"exponents after a bare point", dotExp, FhCore.C_METADATA_YAML, tiny, FhCore.C_FASTA, 1L << 18},
            {"a GFA header after a vertical tab", gfaVt, FhCore.C_GFA, tiny, FhCore.C_FASTA, 1L << 18},
            // Raised header limits let a header of 120,000 short lines through; room for writing
            // it and for its lines is reserved.
            {"raised header limits, many lines",
                (b + "x: \"" + "\\n".repeat(60000) + "\"\n").getBytes(StandardCharsets.UTF_8),
                FhCore.C_METADATA_YAML, tiny, FhCore.C_FASTA, 1L << 18,
                "{\"raise_limits\":{\"header_bytes\":67108864,\"header_lines\":10000000}}"},
            // Re-review of #308: `10000e-1004` is held as 1e-1000 and expanded.
            {"normalized exponents",
                ("{" + j + ",\"x\":[" + "10000e-1004,".repeat(19000) + "1]}").getBytes(StandardCharsets.UTF_8),
                FhCore.C_METADATA_JSON, tiny, FhCore.C_FASTA, 1L << 18},
            // Review of #315: metadata that fails its schema item by item (several errors a node,
            // all built at once).
            {"metadata failing its schema item by item", failingList(false, 3000), FhCore.C_METADATA_YAML, tiny,
                FhCore.C_FASTA, 1L << 20},
            // Spec 017 T087 (Tools#314): a gzip/BGZF sequence is measured by a dry run of the strip,
            // which returns its rejection before anything its size is reserved and sizes the
            // framer's room by what it holds (before, a gzip sequence was charged the header limit:
            // under a raised limit it never fitted).
            {"a BOM, gzip (rejected)", file, FhCore.C_FASTA, gzip(concat(new byte[] {(byte) 0xef, (byte) 0xbb, (byte) 0xbf}, body), 6),
                FhCore.C_FASTA},
            {"a late header line, BGZF (rejected)", file, FhCore.C_FASTA,
                gzipMembers(concat(">s\nACGT\n;~late: 1\n".getBytes(StandardCharsets.US_ASCII), body), 65280), FhCore.C_FASTA},
            {"gzip, header_bytes raised", file, FhCore.C_FASTA, gzip(body, 9), FhCore.C_FASTA, 1L << 16,
                "{\"raise_limits\":{\"header_bytes\":1073741824}}"},
        };
        for (Object[] c : cases) {
            long step = c.length > 5 ? (long) c[5] : 1 << 16;
            String options = c.length > 6 ? (String) c[6] : null;
            String what = (String) c[0];
            byte[] metadata = (byte[]) c[1];
            int metadataContainer = (int) c[2];
            byte[] seq = (byte[]) c[3];
            int container = (int) c[4];
            FhCore.Result reference = (options == null ? FhCore.load().engine() : FhCore.load().engine(options))
                    .combine(metadataContainer, metadata, container, seq);
            String expected = outcome(reference);
            long[] swept = sweepFree(what, metadata == seq ? seq.length : seq.length + metadata.length, step, BAND,
                    free -> {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = options == null ? core.engine() : core.engine(options);
                List<long[]> held = holdAllBut(core, free, what);
                String where = what + ", " + free + " bytes free";
                boolean result;
                try {
                    FhCore.Result r = engine.combine(metadataContainer, metadata, container, seq);
                    assertEquals(expected, outcome(r), where);
                    assertTrue(java.util.Arrays.equals(reference.data(), r.data()), where);
                    result = true;
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + ": " + e.getMessage());
                    assertTrue(e.getMessage().contains("memory ran out") || e.getMessage().contains("cannot allocate"),
                            e.getMessage());
                    result = false;
                }
                assertTrue(!core.poisoned(), where);
                // Usable: with the held memory released, the instance verifies.
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertEquals("valid", readJson(engine.verify(file)).get("outcome").asText(), where);
                return result;
            });
            System.out.println("combine " + what + ": first result with " + swept[0] + " bytes free (" + swept[1]
                    + " range steps)");
        }
    }

    @Test
    void stripAcrossThePointWhereMemoryRunsOutIsRangeOrItsResultNeverATrap() throws Exception {
        // Spec 017 T013g: the whole-input strip's payload buffer is allocated fallibly and
        // exactly (a gzip/BGZF input's decompressed size counted first, so it never grows by
        // doubling), with the strip's working room reserved beside it. Free memory swept in 64 KiB
        // steps from where the input just fits to 1 MiB past where the strip first gives its
        // result: every step is FH_E_RANGE or that result (payload byte-identical), and the
        // instance stays usable. Before, the buffer was allocated infallibly and grew by
        // doubling for gzip: running out trapped.
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] body = fastaBody(1 << 20);
        byte[] withHeader = new byte[file.length + body.length];
        System.arraycopy(file, 0, withHeader, 0, file.length);
        System.arraycopy(body, 0, withHeader, file.length, body.length);
        java.io.ByteArrayOutputStream bgzf = new java.io.ByteArrayOutputStream();
        for (int i = 0; i < withHeader.length; i += 65280) {
            bgzf.write(gzip(java.util.Arrays.copyOfRange(withHeader, i, Math.min(withHeader.length, i + 65280)), 6));
        }
        bgzf.write(gzip(new byte[0], 6));
        byte[] oneLine = new byte[1 << 20];
        java.util.Arrays.fill(oneLine, (byte) 'A');
        byte[] version = "##gff-version 3".getBytes(StandardCharsets.US_ASCII);
        System.arraycopy(version, 0, oneLine, 0, version.length);
        byte[] late = (">s\nACGT\n;~schema: late\n" + "A".repeat(1 << 20) + "\n").getBytes(StandardCharsets.US_ASCII);
        // Review of #313 (F1): GFF3's line 1 split across gzip members, with and without a raised
        // header limit and sniffed, and a line 1 led by 100,000 blanks.
        String gffLines = "chr1\t.\tgene\t1\t2\t.\t+\t.\tID=x\n".repeat(30000);
        java.io.ByteArrayOutputStream split = new java.io.ByteArrayOutputStream();
        split.write(gzip("##gff".getBytes(StandardCharsets.US_ASCII), 6));
        split.write(gzip(("-version 3\n#~schema: x\n" + gffLines).getBytes(StandardCharsets.US_ASCII), 6));
        java.io.ByteArrayOutputStream split17 = new java.io.ByteArrayOutputStream();
        split17.write(gzip("##gff-version 3.1".getBytes(StandardCharsets.US_ASCII), 6));
        split17.write(gzip((".26\n#~schema: x\n" + gffLines).getBytes(StandardCharsets.US_ASCII), 6));
        byte[] blankLed = gzip((" ".repeat(100000) + "##gff-version 3\n" + gffLines).getBytes(StandardCharsets.US_ASCII), 6);
        String raised = "{\"raise_limits\":{\"header_bytes\":1073741824}}";
        Object[][] cases = {
            {"plain", withHeader, FhCore.C_FASTA},
            {"plain, sniffed", withHeader, FhCore.C_AUTO},
            {"gzip", gzip(withHeader, 9), FhCore.C_FASTA},
            {"gzip, sniffed", gzip(withHeader, 9), FhCore.C_AUTO},
            {"bgzf", bgzf.toByteArray(), FhCore.C_FASTA},
            {"gff3 one line gzip", gzip(oneLine, 9), FhCore.C_GFF3},
            {"a late header line (rejected)", late, FhCore.C_FASTA},
            {"gff3 line 1 split across gzip members", split.toByteArray(), FhCore.C_GFF3},
            {"gff3 line 1 split, raised header limit", split.toByteArray(), FhCore.C_GFF3, raised},
            {"gff3 line 1 split at 17 bytes, sniffed, raised", split17.toByteArray(), FhCore.C_AUTO, raised},
            {"gff3 one line gzip, raised header limit", gzip(oneLine, 9), FhCore.C_GFF3, raised},
            {"gff3 line 1 led by blanks, gzip", blankLed, FhCore.C_GFF3},
            {"gff3 line 1 led by blanks, gzip, raised", blankLed, FhCore.C_GFF3, raised},
        };
        long max = 32767L * 65536;
        for (Object[] c : cases) {
            String what = (String) c[0];
            byte[] input = (byte[]) c[1];
            int container = (int) c[2];
            String options = c.length > 3 ? (String) c[3] : null;
            FhCore.Result reference = (options == null ? FhCore.load().engine() : FhCore.load().engine(options))
                    .strip(input, container);
            String expected = stripOutcome(reference);
            int range = 0;
            long fits = Long.MAX_VALUE;
            for (long free = input.length; fits == Long.MAX_VALUE || free <= fits + (1 << 20); free += 1 << 16) {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = options == null ? core.engine() : core.engine(options);
                long toHold = max - core.memoryBytes() - free;
                List<long[]> held = new ArrayList<>();
                while (toHold > (1 << 16)) {
                    long before = core.memoryBytes();
                    long n = Math.min(Integer.MAX_VALUE - 131072, toHold - 32);
                    long p = core.call("fh_alloc", n)[0];
                    assertTrue(p != 0, what);
                    held.add(new long[] {p, n});
                    toHold -= core.memoryBytes() - before;
                }
                String where = what + ", " + free + " bytes free";
                try {
                    FhCore.Result r = engine.strip(input, container);
                    assertEquals(expected, stripOutcome(r), where);
                    assertTrue(java.util.Arrays.equals(reference.data(), r.data()), where);
                    fits = Math.min(fits, free);
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + ": " + e.getMessage());
                    assertTrue(e.getMessage().contains("memory ran out") || e.getMessage().contains("cannot allocate"),
                            e.getMessage());
                    assertEquals(Long.MAX_VALUE, fits, where + ": its result with " + fits);
                    range++;
                }
                assertTrue(!core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertEquals("valid", JSON.readTree(engine.verify(file)).get("outcome").asText(), where);
            }
            // A rejection found early needs no input-sized memory (the dry run finds it first), so
            // it may be the result at every step.
            assertTrue(fits < Long.MAX_VALUE && (range > 0 || expected.startsWith("rejected")),
                    what + ": " + range + " ranges, fits " + fits);
        }
    }

    @Test
    void aStripRejectionComesBeforeItsPayloadIsReserved() throws Exception {
        // Review of #313: a 32 MiB gzip payload with 4 MiB free gives the rejection (or the call
        // failure) main gave, found by the dry run before anything input-sized is reserved.
        byte[] big = new byte[32 << 20];
        java.util.Arrays.fill(big, (byte) 'A');
        Object[][] cases = {
            {"\u00ef\u00bb\u00bf>s\n", FhCore.C_FASTA, "rejected:R7.byte-order-mark"},
            {">s\nACGT\n;~late: 1\n", FhCore.C_FASTA, "rejected:R10.late-header"},
            {"#~a: 1\n", FhCore.C_GFF3, "rejected:G1.header-before-version-line"},
            {";~a: " + "x".repeat(1100000) + "\n>s\n", FhCore.C_FASTA, "rejected:LIMIT.header-bytes"},
            {"schema: x\n", FhCore.C_AUTO, "error:3"},
        };
        for (Object[] c : cases) {
            byte[] head = ((String) c[0]).getBytes(StandardCharsets.ISO_8859_1);
            byte[] whole = new byte[head.length + big.length];
            System.arraycopy(head, 0, whole, 0, head.length);
            System.arraycopy(big, 0, whole, head.length, big.length);
            byte[] input = gzip(whole, 6);
            FhCore core = RoomOracle.sweepCore();
            FhEngine engine = core.engine();
            long toHold = 32767L * 65536 - core.memoryBytes() - (4L << 20);
            while (toHold > (1 << 16)) {
                long before = core.memoryBytes();
                assertTrue(core.call("fh_alloc", Math.min(Integer.MAX_VALUE - 131072, toHold - 32))[0] != 0);
                toHold -= core.memoryBytes() - before;
            }
            String got;
            try {
                got = stripOutcome(engine.strip(input, (int) c[1]));
            } catch (FhException e) {
                got = "error:" + e.code();
            }
            assertEquals(c[2], got, (String) c[2]);
            assertTrue(!core.poisoned());
        }
    }

    // "stripped", or "rejected:" and the diagnostic's code.
    private static String stripOutcome(FhCore.Result r) throws Exception {
        JsonNode doc = JSON.readTree(r.json());
        String status = doc.get("status").asText();
        return status.equals("stripped") ? status : status + ":" + doc.get("diagnostic").get("code").asText();
    }

    @Test
    void strayLinesInAHeaderPhaseAreNotChargedRoom() throws Exception {
        // Re-review of #308: a restamp of a FASTA with 3 MB of stray lines before its first `>`
        // is written with 32 MiB free (a plain scan of the header phase charges only its header
        // lines; a bound on it charged both header limits, about 85 MiB).
        String text = new String(corpus("valid/fasta-lf.fhr.fasta"), StandardCharsets.ISO_8859_1);
        int at = text.indexOf('>');
        byte[] file = (text.substring(0, at) + ("ACGT".repeat(16) + "\n").repeat(50000) + text.substring(at))
                .getBytes(StandardCharsets.ISO_8859_1);
        FhCore.Result reference = FhCore.load().engine().combine(FhCore.C_FASTA, file, FhCore.C_FASTA, file);
        assertEquals("written", outcome(reference));
        FhCore core = RoomOracle.sweepCore();
        FhEngine engine = core.engine();
        long toHold = 32767L * 65536 - core.memoryBytes() - (32L << 20);
        while (toHold > (1 << 16)) {
            long before = core.memoryBytes();
            assertTrue(core.call("fh_alloc", Math.min(Integer.MAX_VALUE - 131072, toHold - 32))[0] != 0);
            toHold -= core.memoryBytes() - before;
        }
        FhCore.Result r = engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, file);
        assertEquals("written", outcome(r));
        assertTrue(java.util.Arrays.equals(reference.data(), r.data()));
    }

    @Test
    void aCombineRejectionComesBeforeItsOutputIsReserved() throws Exception {
        // Spec 017 T087 (Tools#314): a 32 MiB payload with 4 MiB free beside the inputs gives the
        // rejection memory enough gives, plain, gzip and BGZF, not FH_E_RANGE: a gzip/BGZF sequence
        // is measured by a dry run of the strip before anything its size is reserved, and a plain
        // one whose buffer does not fit is measured before the error. A clean sequence is
        // FH_E_RANGE. Before, the buffer was reserved first (for gzip after inflating the whole
        // sequence).
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] gff3 = corpus("valid/fhgff3-crlf.fhgff3.gff3");
        byte[] big = java.util.Arrays.copyOfRange(fastaBody(32 << 20), 3, 32 << 20);
        Object[][] cases = {
            {file, FhCore.C_FASTA, "\u00ef\u00bb\u00bf>s\n", "rejected:R7.byte-order-mark"},
            {file, FhCore.C_FASTA, ">s\nACGT\n;~late: 1\n", "rejected:R10.late-header"},
            {gff3, FhCore.C_GFF3, "#~a: 1\n", "rejected:G1.header-before-version-line"},
            {file, FhCore.C_FASTA, ";~a: " + "x".repeat(1100000) + "\n>s\n", "rejected:LIMIT.header-bytes"},
            {gff3, FhCore.C_GFF3, "chr1\t.\tgene\n", "rejected:G1.bad-version-line"},
            {file, FhCore.C_FASTA, ">s\n", "error:4"},
        };
        for (Object[] c : cases) {
            byte[] metadata = (byte[]) c[0];
            int container = (int) c[1];
            byte[] plain = concat(((String) c[2]).getBytes(StandardCharsets.ISO_8859_1), big);
            Object[][] variants = {{"plain", plain}, {"gzip", gzip(plain, 6)}, {"bgzf", gzipMembers(plain, 65280)}};
            for (Object[] v : variants) {
                byte[] seq = (byte[]) v[1];
                String where = c[3] + " " + v[0];
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                holdAllBut(core, (4L << 20) + seq.length + metadata.length, where);
                String got;
                try {
                    got = outcome(engine.combine(container, metadata, container, seq));
                } catch (FhException e) {
                    got = "error:" + e.code();
                    assertTrue(e.getMessage().contains("memory ran out holding the combined output in memory"),
                            where + ": " + e.getMessage());
                }
                assertEquals(c[3], got, where);
                assertTrue(!core.poisoned(), where);
            }
        }
    }

    // "written", or "rejected:" and the diagnostic's code.
    private static String outcome(FhCore.Result r) throws Exception {
        JsonNode doc = JSON.readTree(r.json());
        String status = doc.get("status").asText();
        return status.equals("written") ? status : status + ":" + doc.get("diagnostic").get("code").asText();
    }

    @Test
    void anOutputOverTheHostsBoundIsARangeErrorAndDoesNotPoison() throws Exception {
        FhCore core = RoomOracle.sweepCore();
        try (FhEngine engine = core.engine()) {
            byte[] file = corpus("valid/fasta-lf.fhr.fasta");
            FhCore.Result whole = engine.convert(FhCore.C_FASTA, file, FhCore.C_METADATA_JSON);
            core.maxResultDataBytes = whole.data().length - 1;
            FhException e = assertThrows(FhException.class,
                    () -> engine.convert(FhCore.C_FASTA, file, FhCore.C_METADATA_JSON));
            assertEquals(4, e.code());
            assertTrue(e.getMessage().contains("over the"), e.getMessage());
            assertTrue(!core.poisoned());
            core.maxResultDataBytes = FhCore.MAX_RESULT_DATA_BYTES;
            assertTrue(java.util.Arrays.equals(whole.data(),
                    engine.convert(FhCore.C_FASTA, file, FhCore.C_METADATA_JSON).data()));
        }
    }

    @Test
    void callFailuresCarryTheCAbiCodes() {
        FhCore core = FhCore.load();
        assertEquals(8, assertThrows(FhException.class, () -> core.engine("{\"profile\":\"nope\"}")).code());
        FhException bad = assertThrows(FhException.class, () -> core.engine("{\"limits\":{\"nope\":1}}"));
        assertEquals("invalid-argument", bad.error());
        assertTrue(bad.getMessage().contains("nope"), bad.getMessage());
        FhEngine engine = core.engine();
        assertEquals(3, assertThrows(FhException.class, () -> engine.verify(new byte[0], 1, 42)).code());
        FhStream s = engine.stream(FhCore.OP_VERIFY, FhCore.C_AUTO);
        s.feed(">a\nACGT\n".getBytes(StandardCharsets.UTF_8));
        s.finish();
        assertEquals(5, assertThrows(FhException.class, s::finish).code());
        s.close();
        assertEquals(2, core.raw("fh_engine_info", 987654).rc());
        assertEquals(2, core.raw("fh_stream_finish", engine.handle()).rc());
        assertEquals(FhCore.C_FASTA, core.containerForName("a.fna.gz"));
        assertEquals(FhCore.C_UNSUPPORTED, core.containerForName("a.txt"));
        // -3 (a name that is not UTF-8) is not -2 (no genome): as a genome container it is refused.
        byte[] gff = "##gff-version 3\n".getBytes(StandardCharsets.UTF_8);
        assertEquals(3, core.raw("fh_gff3_header_report", engine.handle(), "x.gff3".getBytes(StandardCharsets.UTF_8),
                gff, FhCore.C_INVALID_NAME, "g.fa".getBytes(StandardCharsets.UTF_8), ">a\nA\n".getBytes(StandardCharsets.UTF_8)).rc());
        engine.close();
        engine.close();
        assertTrue(!core.poisoned());
    }

    @Test
    void aLongFailureMessageIsReadWithoutRecursion() {
        FhCore core = FhCore.load();
        String key = "k".repeat(200_000);
        FhException e = assertThrows(FhException.class, () -> core.engine("{\"" + key + "\":1}"));
        assertEquals(3, e.code());
        assertTrue(e.getMessage().contains(key), "the message carries the key");
        assertEquals("a\"b\\c\u00e9", FhException.messageOf("{\"error\":\"x\",\"code\":3,\"message\":\"a\\\"b\\\\c\\u00e9\"}"));
    }

    @Test
    void anInputTheModuleCannotHoldIsRangeAndDoesNotPoison() throws Exception {
        FhCore core = RoomOracle.sweepCore();
        FhEngine engine = core.engine();
        assertEquals(0, core.call("fh_alloc", Integer.MAX_VALUE)[0]); // over the allocator's largest block
        // Fill Chicory's linear memory (at most 32,767 pages), then pass an input that cannot fit.
        long held = core.call("fh_alloc", 1_900_000_000)[0];
        assertTrue(held != 0, "could not hold 1.9 GB");
        FhException e = assertThrows(FhException.class, () -> engine.verify(new byte[400_000_000]));
        assertEquals(4, e.code(), e.getMessage());
        assertTrue(!core.poisoned());
        core.call("fh_free", held, 1_900_000_000);
        assertEquals("valid", JSON.readTree(engine.verify(corpus("valid/fasta-lf.fhr.fasta"))).get("outcome").asText());
    }

    @Test
    void seqcolWhenTheModulesMemoryRunsOutIsRangeAndDoesNotPoison() throws Exception {
        // Fill Chicory's linear memory (under 2 GiB) but for about 240 MB and compute 3 million
        // records with 20-byte names under the default seqcol_memory_bytes (2 GiB, more than this host's
        // memory): the arrays and the small per-record strings run out below the limit. Running
        // out of memory is the host's condition, not the file's: FH_E_RANGE naming the remedy,
        // and the instance stays usable.
        FhCore core = RoomOracle.sweepCore();
        FhEngine engine = core.engine();
        byte[] record = ">aaaaaaaaaaaaaaaaaaaa\nACGT\n".getBytes(StandardCharsets.UTF_8);
        java.io.ByteArrayOutputStream plain = new java.io.ByteArrayOutputStream();
        for (int i = 0; i < 100_000; i++) {
            plain.write(record);
        }
        byte[] block = gzip(plain.toByteArray(), 9);
        java.io.ByteArrayOutputStream input = new java.io.ByteArrayOutputStream();
        for (int i = 0; i < 30; i++) {
            input.write(block);
        }
        long held = core.call("fh_alloc", 1_900_000_000)[0];
        assertTrue(held != 0, "could not hold 1.9 GB");
        FhException e = assertThrows(FhException.class, () -> engine.seqcol(input.toByteArray()));
        assertEquals(4, e.code(), e.getMessage());
        assertTrue(e.getMessage().contains("memory ran out computing the sequence collection")
                && e.getMessage().contains("below the seqcol_memory_bytes limit of 2147483648 bytes")
                && e.getMessage().contains("use a host with more memory, or read the input in chunks if it was passed whole"), e.getMessage());
        assertTrue(!core.poisoned());
        core.call("fh_free", held, 1_900_000_000);
        JsonNode r = JSON.readTree(engine.seqcol(">s\nACGT\n".getBytes(StandardCharsets.UTF_8)));
        assertEquals("computed", r.get("status").asText());
    }

    @Test
    void resultsDoNotDependOnTheCallersStack() throws Exception {
        // Depth raised past the defaults: deep enough to need more than a small thread stack.
        String options = "{\"raise_limits\":{\"yaml_depth\":100000,\"yaml_nodes\":10000000}}";
        int n = 3000;
        byte[] doc = ("{\"a\":" + "[".repeat(n) + "]".repeat(n) + "}").getBytes(StandardCharsets.UTF_8);
        String here = FhCore.load().engine(options).verify(doc, FhCore.OP_VERIFY, FhCore.C_METADATA_JSON);
        String[] small = new String[1];
        Throwable[] failed = new Throwable[1];
        Thread t = new Thread(null, () -> {
            try {
                small[0] = FhCore.load().engine(options).verify(doc, FhCore.OP_VERIFY, FhCore.C_METADATA_JSON);
            } catch (Throwable x) {
                failed[0] = x;
            }
        }, "small-stack", 128 * 1024);
        t.start();
        t.join();
        assertEquals(null, failed[0]);
        assertEquals(here, small[0]);
    }

    @Test
    void aStackOverflowInTheModulePoisonsTheInstance() {
        FhCore core = FhCore.load();
        FhEngine engine = core.engine("{\"raise_limits\":{\"yaml_depth\":10000000,\"yaml_nodes\":100000000}}");
        int n = 200_000;
        byte[] doc = ("{\"a\":" + "[".repeat(n) + "]".repeat(n) + "}").getBytes(StandardCharsets.UTF_8);
        FhException e = assertThrows(FhException.class, () -> engine.verify(doc, FhCore.OP_VERIFY, FhCore.C_METADATA_JSON));
        assertEquals(9, e.code());
        assertTrue(core.poisoned());
        assertEquals(5, assertThrows(FhException.class, engine::info).code());
    }

    @Test
    void aTrapIsInternalAndPoisonsTheInstance() throws Exception {
        String fault = System.getProperty("fhcore.faultModule", "");
        need(!fault.isEmpty(), "set -Dfhcore.faultModule");
        FhCore core = new FhCore(Parser.parse(Path.of(fault)), true);
        FhEngine engine = core.engine();
        FhException e = assertThrows(FhException.class, () -> core.raw("fh_test_panic", engine.handle()));
        assertEquals(9, e.code());
        assertTrue(e.getMessage().contains("fault-injection: deliberate engine panic"), e.getMessage());
        assertTrue(core.poisoned());
        assertEquals(5, assertThrows(FhException.class, engine::info).code());
    }

    @Test
    void aChunkedStripMatchesTheWholeStripAndReportsARejection() throws Exception {
        FhCore core = FhCore.load();
        try (FhEngine engine = core.engine()) {
            byte[] file = corpus("valid/fasta-lf.fhr.fasta");
            FhCore.Result whole = engine.strip(file, FhCore.C_FASTA);
            for (int size : new int[] {1, 3, 64, file.length}) {
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                String json = engine.strip(new ByteArrayInputStream(file), out, FhCore.C_FASTA, size);
                assertEquals(whole.json(), json);
                assertTrue(java.util.Arrays.equals(whole.data(), out.toByteArray()), "payload at chunk " + size);
            }
            try (FhStripStream s = engine.stripStream(FhCore.C_FASTA)) {
                byte[] first = s.feed(";~a: b\n>s\nACGT\n".getBytes(StandardCharsets.UTF_8));
                assertEquals(">s\nACGT\n", new String(first, StandardCharsets.UTF_8));
                assertEquals(0, s.feed(">t\nA\n;~late: x\n".getBytes(StandardCharsets.UTF_8)).length);
                assertTrue(s.rejected());
                assertEquals(0, s.feed(">u\nC\n".getBytes(StandardCharsets.UTF_8)).length);
                JsonNode rejected = JSON.readTree(s.finish().json());
                assertEquals("rejected", rejected.get("status").asText());
                assertEquals(first.length, rejected.get("written_bytes").asInt());
                assertEquals(5, assertThrows(FhException.class, s::finish).code());
            }
            assertEquals(3, assertThrows(FhException.class, () -> engine.stripStream(FhCore.C_METADATA_YAML)).code());

            // strip(in, out) throws on a rejection, after the payload it already wrote: a late
            // header line while feeding; a truncated or corrupt gzip member only at the end (its
            // whole payload went out first).
            byte[] plain = (";~a: b\n>s\n" + "ACGT\n".repeat(20000)).getBytes(StandardCharsets.US_ASCII);
            byte[] gz = gzip(plain, 6);
            byte[] badCrc = gz.clone();
            java.util.Arrays.fill(badCrc, gz.length - 8, gz.length - 4, (byte) 0);
            Object[][] rejections = {
                {";~a: b\n>s\nACGT\n;~late: x\n".getBytes(StandardCharsets.US_ASCII), "R10.late-header", false},
                {java.util.Arrays.copyOf(gz, gz.length - 4), "R1.gzip-truncated", true},
                {badCrc, "R1.gzip-crc-mismatch", true},
            };
            for (Object[] r : rejections) {
                byte[] data = (byte[]) r[0];
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                FhStripRejectedException e = assertThrows(
                        FhStripRejectedException.class,
                        () -> engine.strip(new ByteArrayInputStream(data), out, FhCore.C_AUTO, 100));
                assertEquals(r[1], e.code());
                assertEquals(out.size(), e.writtenBytes());
                assertEquals("rejected", JSON.readTree(e.json()).get("status").asText());
                if ((Boolean) r[2]) {
                    assertEquals(plain.length - 7, out.size());
                }
            }

            // A chunk size must be positive.
            for (int bad : new int[] {0, -1}) {
                assertThrows(IllegalArgumentException.class,
                        () -> engine.strip(new ByteArrayInputStream(file), new java.io.ByteArrayOutputStream(), FhCore.C_FASTA, bad));
                assertThrows(IllegalArgumentException.class,
                        () -> engine.verify(new ByteArrayInputStream(file), FhCore.OP_VERIFY, FhCore.C_FASTA, bad));
            }
        }
        assertTrue(!core.poisoned());
    }

    private static byte[] gzip(byte[] data, int level) throws java.io.IOException {
        java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
        try (java.util.zip.GZIPOutputStream z = new java.util.zip.GZIPOutputStream(out) {
            {
                def.setLevel(level);
            }
        }) {
            z.write(data);
        }
        return out.toByteArray();
    }

    @Test
    void aGzipOfNLinesLargerThanChicorysMemoryStripsInBoundedMemory() throws Exception {
        // Gzip members of 1 MiB of N lines each (about 3.6 KiB compressed), 2,500 of them: 9 MB
        // compressed read in 4 MiB chunks, 2.6 GB of payload, past Chicory's 2 GiB of
        // linear memory. A feed stops once it has released its budget, so linear memory stays
        // small however compressible the input is.
        int line = 81;
        byte[] block = new byte[line * 12945];
        java.util.Arrays.fill(block, (byte) 'N');
        for (int i = 80; i < block.length; i += line) {
            block[i] = '\n';
        }
        int members = 2500;
        byte[] head = gzip(";~a: b\n>chr\n".getBytes(StandardCharsets.US_ASCII), 9);
        byte[] member = gzip(block, 9);
        byte[] gz = new byte[head.length + members * member.length];
        System.arraycopy(head, 0, gz, 0, head.length);
        for (int i = 0; i < members; i++) {
            System.arraycopy(member, 0, gz, head.length + i * member.length, member.length);
        }
        java.security.MessageDigest want = java.security.MessageDigest.getInstance("SHA-256");
        want.update(">chr\n".getBytes(StandardCharsets.US_ASCII));
        for (int i = 0; i < members; i++) {
            want.update(block);
        }
        java.security.MessageDigest got = java.security.MessageDigest.getInstance("SHA-256");
        long[] seen = {0, 0}; // released, largest write
        java.io.OutputStream sink = new java.io.OutputStream() {
            @Override
            public void write(int b) {
                write(new byte[] {(byte) b}, 0, 1);
            }

            @Override
            public void write(byte[] b, int off, int len) {
                got.update(b, off, len);
                seen[0] += len;
                seen[1] = Math.max(seen[1], len);
            }
        };
        FhCore core = FhCore.load();
        JsonNode result;
        try (FhEngine engine = core.engine()) {
            result = JSON.readTree(engine.strip(new ByteArrayInputStream(gz), sink, FhCore.C_AUTO, 4 << 20));
        }
        long payload = 5 + (long) members * block.length;
        assertEquals("stripped", result.get("status").asText());
        assertEquals(payload, result.get("payload_bytes").asLong());
        assertEquals(payload, seen[0]);
        assertTrue(java.security.MessageDigest.isEqual(want.digest(), got.digest()), "payload digest");
        assertTrue(seen[1] < (long) (2.1 * (1 << 20)), "a write of " + seen[1] + " bytes");
        long bound = 32L << 20;
        assertTrue(core.memoryBytes() <= bound, "linear memory " + core.memoryBytes() + " > " + bound);
        System.out.println("2.6 GB gzip strip (" + gz.length + " compressed bytes): linear memory "
                + core.memoryBytes() + " bytes, largest write " + seen[1]);
    }

    @Test
    void aModuleOfAnotherMinorIsRefused() {
        // Hand-built modules exporting the interface version and stubs for what the host looks
        // up; the minor is the compatibility unit while the major is 0.
        int major = FhCore.WASM_INTERFACE_MAJOR;
        int minor = FhCore.WASM_INTERFACE_MINOR;
        assertTrue(!new FhCore(Parser.parse(new ByteArrayInputStream(versionModule(major, minor))), false).poisoned());
        for (int[] v : new int[][] {{major, minor - 1}, {major, minor + 1}, {major + 1, minor}}) {
            FhException e = assertThrows(FhException.class,
                    () -> new FhCore(Parser.parse(new ByteArrayInputStream(versionModule(v[0], v[1]))), false));
            assertEquals(8, e.code());
            assertTrue(e.getMessage().contains(v[0] + "." + v[1]), e.getMessage());
        }
    }

    // A module with one memory and two functions, () -> i32 returning 0 and () -> i32 returning
    // the minor; the major and every other export the host looks up are the first.
    static byte[] versionModule(int major, int minor) {
        java.io.ByteArrayOutputStream exports = new java.io.ByteArrayOutputStream();
        String[] zero = {
            "_initialize", "fh_alloc", "fh_free", "fh_result_rc", "fh_result_json_ptr", "fh_result_json_len",
            "fh_result_data_ptr", "fh_result_data_len", "fh_result_handle", "fh_result_free",
        };
        int count = 0;
        for (String name : zero) {
            export(exports, name, 0, 0);
            count++;
        }
        export(exports, "fh_wasm_interface_major", 0, 1);
        export(exports, "fh_wasm_interface_minor", 0, 2);
        export(exports, "memory", 2, 0);
        count += 3;
        java.io.ByteArrayOutputStream m = new java.io.ByteArrayOutputStream();
        m.writeBytes(new byte[] {0, 'a', 's', 'm', 1, 0, 0, 0});
        section(m, 1, new byte[] {1, 0x60, 0, 1, 0x7f});
        section(m, 3, new byte[] {3, 0, 0, 0});
        section(m, 5, new byte[] {1, 0, 1});
        java.io.ByteArrayOutputStream e = new java.io.ByteArrayOutputStream();
        e.write(count);
        e.writeBytes(exports.toByteArray());
        section(m, 7, e.toByteArray());
        section(m, 10, new byte[] {
            3,
            4, 0, 0x41, 0, 0x0b,
            4, 0, 0x41, (byte) major, 0x0b,
            4, 0, 0x41, (byte) minor, 0x0b,
        });
        return m.toByteArray();
    }

    private static void export(java.io.ByteArrayOutputStream out, String name, int kind, int index) {
        byte[] b = name.getBytes(StandardCharsets.US_ASCII);
        out.write(b.length);
        out.writeBytes(b);
        out.write(kind);
        out.write(index);
    }

    static void section(java.io.ByteArrayOutputStream out, int id, byte[] body) {
        out.write(id);
        int n = body.length;
        do {
            int b = n & 0x7f;
            n >>>= 7;
            out.write(n == 0 ? b : b | 0x80);
        } while (n != 0);
        out.writeBytes(body);
    }

    @Test
    void aFastaLargerThanChicorysMemoryStripsInBoundedMemory() throws Exception {
        // 2.5 GB, past Chicory's 2 GiB linear-memory cap, generated chunk by chunk and never held.
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        int headerEnd = new String(file, StandardCharsets.ISO_8859_1).indexOf('>');
        byte[] header = java.util.Arrays.copyOf(file, headerEnd);
        int chunkSize = 1 << 20;
        byte[] body = new byte[chunkSize];
        java.util.Arrays.fill(body, (byte) 'A');
        System.arraycopy(">chr\n".getBytes(StandardCharsets.US_ASCII), 0, body, 0, 5);
        for (int i = 5 + 80; i < chunkSize; i += 81) {
            body[i] = '\n';
        }
        body[chunkSize - 1] = '\n';
        int chunks = 2385; // 2.5 GB of body
        FhCore core = RoomOracle.sweepCore();
        java.security.MessageDigest want = java.security.MessageDigest.getInstance("SHA-256");
        java.security.MessageDigest got = java.security.MessageDigest.getInstance("SHA-256");
        long released = 0;
        long base;
        JsonNode result;
        try (FhEngine engine = core.engine(); FhStripStream s = engine.stripStream(FhCore.C_FASTA)) {
            got.update(s.feed(header));
            base = core.memoryBytes();
            for (int i = 0; i < chunks; i++) {
                want.update(body);
                byte[] piece = s.feed(body);
                released += piece.length;
                got.update(piece);
            }
            FhCore.Result fin = s.finish();
            got.update(fin.data());
            released += fin.data().length;
            result = JSON.readTree(fin.json());
        }
        assertEquals("stripped", result.get("status").asText());
        assertEquals((long) chunks * chunkSize, result.get("payload_bytes").asLong());
        assertEquals((long) chunks * chunkSize, released);
        assertTrue(java.security.MessageDigest.isEqual(want.digest(), got.digest()), "payload digest");
        long bound = 32L << 20;
        assertTrue(core.memoryBytes() <= bound, "linear memory " + core.memoryBytes() + " > " + bound);
        assertTrue(core.memoryBytes() - base <= 8L << 20, "linear memory grew " + (core.memoryBytes() - base));
        System.out.println("2.5 GB strip: linear memory " + core.memoryBytes() + " bytes (after the header " + base + ")");
    }

    // ------------------------------------------------------------ parent links (interface 0.6)

    private static byte[] fht(String rel) throws Exception {
        return corpus("fht-v0.7.0/" + rel);
    }

    private static byte[] devParent(String name) throws Exception {
        String spec = System.getenv("FH_SPEC_34BBE21A");
        need(spec != null, "set FH_SPEC_34BBE21A");
        return Files.readAllBytes(Path.of(spec, "drafts/fht/upstream/conformance/parents", name));
    }

    private static byte[] concat(byte[] a, byte[] b) {
        byte[] out = java.util.Arrays.copyOf(a, a.length + b.length);
        System.arraycopy(b, 0, out, a.length, b.length);
        return out;
    }

    // A FASTA whose header holds `keys` extension keys of `width` bytes, with a `body`-byte body.
    private static byte[] parentWithHeader(int keys, int width, int body) throws Exception {
        StringBuilder header = new StringBuilder();
        for (String line : new String(extensionMetadata(keys, width), StandardCharsets.UTF_8).split("\n")) {
            if (!line.isEmpty()) {
                header.append(";~").append(line).append('\n');
            }
        }
        return concat(header.toString().getBytes(StandardCharsets.UTF_8), fastaBody(body));
    }

    @Test
    void parentLinksVerdictsShapesAndArguments() throws Exception {
        FhCore core = FhCore.load();
        FhEngine engine = core.engine();
        byte[] parent = devParent("parent-genome.fhr.fasta");
        byte[] target = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
        List<FhParent> one = List.of(FhParent.of("parents/parent-genome.fhr.fasta", parent));
        JsonNode r = JSON.readTree(engine.verifyParentLinks(target, one));
        List<String> keys = new ArrayList<>();
        r.fieldNames().forEachRemaining(keys::add);
        assertEquals(List.of("status", "require_all", "claims", "parents", "target", "diagnostics", "notices"), keys);
        assertEquals("fail", r.get("status").asText());
        assertEquals("checked-fail", r.get("claims").get(0).get("verdict").asText());
        assertEquals("compared-no-match", r.get("parents").get(0).get("disposition").asText());
        JsonNode reference = r.get("parents").get(0).get("reference");
        assertEquals("read", reference.get("status").asText());
        assertTrue(reference.get("exact").isNull());
        assertEquals(r.get("parents").get(0).get("report").get("checksum").get("computed"), reference.get("checksum"));
        assertEquals("valid", r.get("target").get("outcome").asText());
        assertEquals(0, r.get("diagnostics").get(1).get("parent").asInt());
        // No parents: not-run, never pass; require-all makes it a failure.
        assertEquals("not-run", JSON.readTree(engine.verifyParentLinks(target, List.of())).get("status").asText());
        assertEquals("fail", JSON.readTree(engine.verifyParentLinks(FhCore.C_AUTO, target, List.of(), true))
                .get("status").asText());
        // gzip parents and target give the same document; the same array given twice is copied
        // once and gives what two copies give.
        String plain = engine.verifyParentLinks(target, one);
        assertEquals(plain, engine.verifyParentLinks(gzip(target, 9), List.of(
                new FhParent(one.get(0).label(), FhCore.C_FASTA, gzip(parent, 6)))));
        String twice = engine.verifyParentLinks(target, List.of(FhParent.of("a", parent), FhParent.of("a", parent)));
        assertEquals(twice, engine.verifyParentLinks(target, List.of(FhParent.of("a", parent), FhParent.of("a", parent.clone()))));
        // The reference view's exact flag: an order-dependent reason is inexact.
        byte[] inexact = concat((";~x-junk: [" + "9".repeat(4301) + ", " + "9".repeat(4302) + "]\n")
                .getBytes(StandardCharsets.UTF_8), parent);
        // The parent's own report carries the long numbers: read it without Jackson's
        // 1,000-digit cap.
        ObjectMapper longNumbers = new ObjectMapper(com.fasterxml.jackson.core.JsonFactory.builder()
                .streamReadConstraints(com.fasterxml.jackson.core.StreamReadConstraints.builder()
                        .maxNumberLength(Integer.MAX_VALUE).build())
                .build());
        JsonNode view = longNumbers.readTree(engine.verifyParentLinks(parent, List.of(
                FhParent.of("twice.fa", FhCore.C_FASTA, inexact), FhParent.of("m.yaml", FhCore.C_METADATA_YAML, parent))))
                .get("parents");
        assertEquals("unread", view.get(0).get("reference").get("status").asText());
        assertEquals(false, view.get(0).get("reference").get("exact").asBoolean());
        assertEquals("unsupported file type", view.get(1).get("reference").get("reason").asText());

        // Arguments: codes, before the limits; limits raisable.
        FhException e = assertThrows(FhException.class, () -> engine.verifyParentLinks(7, target, one, false));
        assertEquals(3, e.code());
        assertEquals(3, assertThrows(FhException.class, () -> engine.verifyParentLinks(target,
                List.of(new FhParent(new byte[] {(byte) 0xff}, 0, parent)))).code());
        assertEquals(3, core.rawParentLinks(engine.handle(), 0, target, one, 2).rc());
        assertEquals(2, core.rawParentLinks(987654, 0, target, one, 0).rc());
        assertEquals(3, core.raw("fh_verify_parent_links", engine.handle(), 0, target, new byte[19], 0).rc());
        byte[] nullLabel = java.nio.ByteBuffer.allocate(20).order(java.nio.ByteOrder.LITTLE_ENDIAN)
                .putInt(0).putInt(5).putInt(0).putInt(0).putInt(0).array();
        assertEquals(1, core.raw("fh_verify_parent_links", engine.handle(), 0, target, nullLabel, 0).rc());
        FhEngine narrow = core.engine("{\"limits\":{\"parent_link_parents\":1,\"parent_link_label_bytes\":4}}");
        e = assertThrows(FhException.class, () -> narrow.verifyParentLinks(target, List.of(one.get(0), one.get(0))));
        assertEquals(3, e.code());
        assertTrue(e.getMessage().contains("2 parents supplied; the parent_link_parents limit is 1"), e.getMessage());
        e = assertThrows(FhException.class, () -> narrow.verifyParentLinks(target, List.of(FhParent.of("12345", parent))));
        assertTrue(e.getMessage().contains("parent 0: label is 5 bytes"), e.getMessage());
        List<FhParent> many = new ArrayList<>();
        byte[] tiny = ">s\nA\n".getBytes(StandardCharsets.US_ASCII);
        for (int i = 0; i < 4097; i++) {
            many.add(FhParent.of("p" + i, tiny));
        }
        assertEquals(3, assertThrows(FhException.class, () -> engine.verifyParentLinks(target, many)).code());
        JsonNode raised = JSON.readTree(core.engine("{\"raise_limits\":{\"parent_link_parents\":5000}}")
                .verifyParentLinks(target, many));
        assertEquals(4097, raised.get("parents").size());
        assertTrue(!core.poisoned());
    }

    @Test
    void parentLinksAcrossThePointWhereMemoryRunsOutIsRangeOrItsResultNeverATrap() throws Exception {
        // Spec 017 T013c: free memory swept from where the inputs just fit to 1 MiB past where the
        // call first gives its result. Every step is FH_E_RANGE or that result, byte for byte,
        // and the instance stays usable. Fewer and smaller cases, in coarser steps, than the JS
        // host's (each step loads an instance and holds the rest of Chicory's 2 GiB; review of
        // #315: CI time): the golden vector, gzip parents, a large header, many claims, and a
        // target and a parent that fail their schema item by item (review of #315).
        byte[] target = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
        byte[] parent = devParent("parent-genome.fhr.fasta");
        byte[] tiny = ">s\nA\n".getBytes(StandardCharsets.US_ASCII);
        StringBuilder claims = new StringBuilder(";~schema: https://w3id.org/fair-bioheaders/fht/v0.7.0\n;~derivedFrom:\n");
        for (int i = 0; i < 1000; i++) {
            claims.append(";~- headerType: FHR\n;~  checksum: c").append(i).append('\n');
        }
        byte[] manyClaims = (claims + ">s\nACGT\n").getBytes(StandardCharsets.UTF_8);
        byte[] failing = failingList(true, 3000);
        List<FhParent> claimParents = new ArrayList<>();
        for (int i = 0; i < 50; i++) {
            claimParents.add(FhParent.of("p" + i, i % 2 == 0 ? tiny : parent));
        }
        Object[][] cases = {
            {"golden", target, List.of(FhParent.of("parents/parent-genome.fhr.fasta", parent)), 1L << 16},
            {"gzip parents", target, List.of(FhParent.of("g0", gzip(parentWithHeader(10, 20, 1 << 20), 9)),
                FhParent.of("g1", gzip(parentWithHeader(11, 20, 1 << 20), 9))), 1L << 19},
            {"a large header", target, List.of(FhParent.of("h", FhCore.C_FASTA, parentWithHeader(2000, 100, 4096))), 1L << 20},
            {"many claims", manyClaims, claimParents, 1L << 20},
            {"a target failing its schema item by item", failing, List.of(), 1L << 20},
            {"a parent failing its schema item by item", tiny, List.of(FhParent.of("p", failing)), 1L << 20},
        };
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        for (Object[] c : cases) {
            String what = (String) c[0];
            byte[] t = (byte[]) c[1];
            @SuppressWarnings("unchecked")
            List<FhParent> parents = (List<FhParent>) c[2];
            long step = (long) c[3];
            String expected = FhCore.load().engine().verifyParentLinks(t, parents);
            java.util.IdentityHashMap<byte[], Boolean> inputs = new java.util.IdentityHashMap<>();
            inputs.put(t, true);
            parents.forEach(p -> inputs.put(p.data(), true));
            long start = inputs.keySet().stream().mapToLong(b -> b.length).sum();
            long[] swept = sweepFree(what, start, step, BAND, free -> {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                List<long[]> held = holdAllBut(core, free, what);
                String where = what + ", " + free + " bytes free";
                boolean result;
                try {
                    assertEquals(expected, engine.verifyParentLinks(t, parents), where);
                    result = true;
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + ": " + e.getMessage());
                    assertTrue(e.getMessage().contains("memory ran out") || e.getMessage().contains("cannot allocate")
                            || e.getMessage().contains("does not fit"), e.getMessage());
                    result = false;
                }
                assertTrue(!core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertEquals("valid", readJson(engine.verify(file)).get("outcome").asText(), where);
                return result;
            });
            System.out.println("parent links " + what + ": inputs " + start + " bytes, first result with " + swept[0]
                    + " bytes free (" + swept[1] + " range steps)");
        }
    }


    // ------------------------------------------------------------ FHGM (interface 0.7)

    private static final String FHGM_GENOME =
            "{\"accession\":\"SYNTHETIC_ASSEMBLY.1\",\"seqcol_id\":\"J3Hvvqu0USaOuxA-3wRFyZ3YPdnSEDCp\"}";

    /**
     * A synthetic FHGFF3 carrier (as the JS host's {@code fhgmCarrier}): {@code models} model
     * records and gene rows, {@code rows} more mRNA rows, each record a revision of {@code
     * previous}'s when given, {@code record} appended to each record and {@code extra} header
     * lines; its checksum is the engine's.
     */
    private static byte[] fhgmCarrier(FhEngine engine, int models, int rows, byte[] previous, String record,
            String extra) {
        return fhgmCarrier(engine, models, rows, previous, record, extra, new byte[0]);
    }

    /** {@link #fhgmCarrier}, with raw bytes (not necessarily UTF-8) after the rows. */
    private static byte[] fhgmCarrier(FhEngine engine, int models, int rows, byte[] previous, String record,
            String extra, byte[] tail) {
        String prev = null;
        if (previous != null) {
            for (String line : new String(previous, StandardCharsets.UTF_8).split("\n")) {
                if (line.startsWith("#~checksum: ")) {
                    prev = line.substring(12);
                }
            }
        }
        int version = prev == null ? 1 : 2;
        StringBuilder recs = new StringBuilder();
        for (int i = 0; i < models; i++) {
            String pred = prev == null ? "" : ",\"predecessor\":{\"annotationChecksum\":\"" + prev + "\",\"modelId\":\"m" + i
                    + "\",\"modelVersion\":\"1\"}";
            recs.append(i == 0 ? "" : ",").append("{\"featureId\":\"g").append(i).append("\",\"modelId\":\"m").append(i)
                    .append("\",\"modelVersion\":\"").append(version).append('"').append(pred)
                    .append(",\"reference\":{\"genomeReference\":").append(FHGM_GENOME).append('}').append(record)
                    .append('}');
        }
        StringBuilder t = new StringBuilder("##gff-version 3\n")
                .append("#~schema: \"https://w3id.org/fair-bioheaders/fhgff3/v0.5.0\"\n#~schemaVersion: \"1.1\"\n")
                .append("#~annotation: \"Synthetic\"\n#~taxon: {\"name\":\"Synthetic example\"}\n")
                .append("#~metadataAuthor: [{\"name\":\"Example curator\"}]\n#~dateCreated: \"2026-11-10\"\n")
                .append("#~genomeReference: ").append(FHGM_GENOME).append("\n#~version: \"").append(version).append("\"\n")
                .append(extra.isEmpty() ? "" : "#~" + extra + "\n")
                .append("#~x-fhgm-models: [").append(recs).append("]\n#~checksum: CHECKSUM\n");
        for (int i = 0; i < models; i++) {
            t.append("chr1\tsynthetic\tgene\t").append(10 * i + 1).append('\t').append(10 * i + 9)
                    .append("\t.\t+\t.\tID=g").append(i).append('\n');
        }
        for (int i = 0; i < rows; i++) {
            t.append("chr1\tsynthetic\tmRNA\t").append(i + 1).append('\t').append(i + 5).append("\t.\t+\t.\tID=r")
                    .append(i).append(";Parent=g").append(i % Math.max(models, 1)).append('\n');
        }
        byte[] text = t.toString().getBytes(StandardCharsets.UTF_8);
        byte[] all = concat(text, tail);
        String computed = readJson(engine.verify(all, FhCore.OP_VERIFY, FhCore.C_GFF3))
                .get("checksum").get("computed").asText();
        int at = t.substring(0, t.indexOf("CHECKSUM")).getBytes(StandardCharsets.UTF_8).length;
        byte[] sum = computed.getBytes(StandardCharsets.UTF_8);
        byte[] out = new byte[all.length - 8 + sum.length];
        System.arraycopy(all, 0, out, 0, at);
        System.arraycopy(sum, 0, out, at, sum.length);
        System.arraycopy(all, at + 8, out, at + sum.length, all.length - at - 8);
        return out;
    }

    /**
     * A gene row whose ID is {@code n} bytes of 0xff and a truncated escape: its refusal shows the
     * ID backslash-replaced and repr'd, up to nine bytes a byte (review of #316, P1).
     */
    private static byte[] fhgmBadIdRow(int n) {
        byte[] head = "chr1\ts\tgene\t1\t2\t.\t+\t.\tID=".getBytes(StandardCharsets.UTF_8);
        byte[] ids = new byte[n];
        java.util.Arrays.fill(ids, (byte) 0xff);
        return concat(concat(head, ids), "%\n".getBytes(StandardCharsets.UTF_8));
    }

    private static byte[] fhgmCarrier(FhEngine engine) {
        return fhgmCarrier(engine, 1, 0, null, "", "");
    }

    private static List<String> keys(JsonNode node) {
        List<String> keys = new ArrayList<>();
        node.fieldNames().forEachRemaining(keys::add);
        return keys;
    }

    @Test
    void fhgmVerdictsShapesAndArguments() throws Exception {
        FhCore core = FhCore.load();
        FhEngine engine = core.engine();
        byte[] c1 = fhgmCarrier(engine);
        byte[] c2 = fhgmCarrier(engine, 1, 0, c1, "", "");
        String json = engine.fhgmCheckModels(c2, List.of(c1), true);
        JsonNode r = JSON.readTree(json);
        assertEquals(List.of("status", "report", "inexact", "divergences", "message", "raised", "diagnostic"), keys(r));
        assertEquals("report", r.get("status").asText());
        JsonNode report = r.get("report");
        assertEquals(List.of("label", "contract", "model", "header", "checksum", "feature", "feature_reason", "rule",
                "reason", "base", "base_sha256", "records", "pointers", "history", "disclosure", "rules", "snapshots",
                "warnings", "lines"), keys(report));
        assertEquals("pass", report.get("model").asText());
        assertEquals("released", report.get("contract").get("status").asText());
        assertEquals("resolvable", report.get("pointers").get(0).get("verdict").asText());
        assertEquals(List.of("modelId", "verdict", "detail"), keys(report.get("pointers").get(0)));
        assertEquals(List.of("K1", "K2", "K3", "K4", "K5", "K6"), keys(report.get("rules")));
        assertEquals(List.of("subject", "rules"), keys(report.get("snapshots").get(0)));
        // Without its predecessor: K6. Closed by default; the draft lane.
        JsonNode k6 = JSON.readTree(engine.fhgmCheckModels(c2, List.of(), true)).get("report");
        assertEquals("K6", k6.get("rule").asText());
        JsonNode closed = JSON.readTree(engine.fhgmCheckModels(c2, List.of(c1), false));
        assertEquals("lane", closed.get("status").asText());
        assertTrue(closed.get("message").asText().startsWith("the FHGM model 0.1 is closed"));
        JsonNode draft = JSON.readTree(engine.fhgmCheckModels(c2, List.of(c1), true, "draft")).get("report");
        assertEquals("FHGM draft lane", draft.get("label").asText());
        assertEquals(1, draft.get("warnings").size());
        // A raise and a limit.
        byte[] raising = concat("##gff-version 3\n#~y: ".getBytes(StandardCharsets.UTF_8), new byte[] {(byte) 0xff, 10});
        JsonNode raised = JSON.readTree(engine.fhgmCheckModels(raising, List.of(), true));
        assertEquals("raised", raised.get("status").asText());
        assertEquals(List.of("type", "message", "exact"), keys(raised.get("raised")));
        JsonNode limit = JSON.readTree(core.engine("{\"limits\":{\"header_lines\":3}}").fhgmCheckModels(c2, List.of(c1), true));
        assertEquals("LIMIT.header-lines", limit.get("diagnostic").get("code").asText());
        // An array given more than once (and as the carrier) is copied once and gives what copies give.
        assertEquals(engine.fhgmCheckModels(c2, List.of(c1.clone(), c2.clone(), c1.clone()), true),
                engine.fhgmCheckModels(c2, List.of(c1, c2, c1), true));

        // Arguments: the host's null checks, then the module's codes in order (flags, contract,
        // the table, each predecessor).
        assertEquals("data", assertThrows(NullPointerException.class,
                () -> engine.fhgmCheckModels(null, List.of(), true)).getMessage());
        assertEquals("predecessors", assertThrows(NullPointerException.class,
                () -> engine.fhgmCheckModels(c1, null, true)).getMessage());
        assertEquals("contract", assertThrows(NullPointerException.class,
                () -> engine.fhgmCheckModels(c1, List.of(), true, null)).getMessage());
        List<byte[]> withNull = new ArrayList<>();
        withNull.add(c1);
        withNull.add(null);
        assertEquals("predecessor 1", assertThrows(NullPointerException.class,
                () -> engine.fhgmCheckModels(c1, withNull, true)).getMessage());
        assertThrows(IllegalArgumentException.class, () -> engine.fhgmCheckModels(c1, List.of(), true, "Native"));
        assertEquals(3, core.rawFhgm(engine.handle(), c1, List.of(), 0, 2).rc());
        assertEquals("unknown flags 0x80000000",
                readJson(core.rawFhgm(engine.handle(), c1, List.of(), 0, 0x80000000).json()).get("message").asText());
        assertEquals("contract must be FH_FHGM_NATIVE or FH_FHGM_DRAFT",
                readJson(core.rawFhgm(engine.handle(), c1, List.of(), -1, 1).json()).get("message").asText());
        assertEquals("unknown flags 0x2",
                readJson(core.rawFhgm(engine.handle(), c1, List.of(), 2, 2).json()).get("message").asText());
        assertEquals(2, core.rawFhgm(987654, c1, List.of(), 0, 0).rc());
        assertEquals(3, core.raw("fh_fhgm_check_models", engine.handle(), c1, new byte[7], 0, 1).rc());
        byte[] nullPredecessor = java.nio.ByteBuffer.allocate(8).order(java.nio.ByteOrder.LITTLE_ENDIAN)
                .putInt(0).putInt(9).array();
        FhCore.Result np = core.raw("fh_fhgm_check_models", engine.handle(), c1, nullPredecessor, 0, 1);
        assertEquals(1, np.rc());
        assertEquals("predecessor 0 is NULL with nonzero length", readJson(np.json()).get("message").asText());
        assertEquals(1, core.raw("fh_fhgm_check_models", engine.handle(), 0, 5, 0, 0, 0, 1).rc());
        assertEquals(1, core.raw("fh_fhgm_check_models", engine.handle(), c1, 0, 8, 0, 1).rc());
        assertEquals(json, engine.fhgmCheckModels(c2, List.of(c1), true));
        assertTrue(!core.poisoned());
    }

    @Test
    void aClosedFhgmLaneNeedsNoContractsRoom() throws Exception {
        // Review of #316 (P3): a closed lane reads only the registry, so with 512 KiB free it is
        // its result on a fresh instance and after closed runs.
        byte[] c1 = fhgmCarrier(FhCore.load().engine());
        for (boolean warm : new boolean[] {false, true}) {
            FhCore core = RoomOracle.sweepCore();
            FhEngine engine = core.engine();
            if (warm) {
                engine.fhgmCheckModels(c1, List.of(), false);
            }
            List<long[]> held = holdAllBut(core, 1 << 19, "closed lane");
            for (int i = 0; i < 3; i++) {
                assertEquals("lane", readJson(engine.fhgmCheckModels(c1, List.of(), false)).get("status").asText());
            }
            assertTrue(!core.poisoned());
            for (long[] h : held) {
                core.call("fh_free", h[0], h[1]);
            }
        }
    }

    @Test
    void fhgmAcrossThePointWhereMemoryRunsOutIsRangeOrItsResultNeverATrap() throws Exception {
        // Spec 017 T013d: as the parent-link sweep, fewer and coarser (CI time): the golden
        // revision, 20,000 rows, 100 predecessors, a long schema and record items failing their
        // schema.
        FhEngine base = FhCore.load().engine();
        byte[] c1 = fhgmCarrier(base);
        byte[] c2 = fhgmCarrier(base, 1, 0, c1, "", "");
        List<byte[]> hundred = new ArrayList<>();
        for (int i = 0; i < 100; i++) {
            hundred.add(c1);
        }
        StringBuilder items = new StringBuilder(",\"contributors\":[{}");
        for (int i = 1; i < 3000; i++) {
            items.append(",{}");
        }
        String failing = items.append(']').toString();
        byte[] badPredecessor = fhgmCarrier(base, 1, 0, null, "", "", fhgmBadIdRow(110000));
        byte[] longSchema = new String(fhgmCarrier(base), StandardCharsets.UTF_8)
                .replace("\"https://w3id.org/fair-bioheaders/fhgff3/v0.5.0\"", "\"" + "x".repeat(500000) + "\"")
                .getBytes(StandardCharsets.UTF_8);
        Object[][] cases = {
            {"golden", c2, List.of(c1), 1L << 16},
            {"20,000 rows", fhgmCarrier(base, 5, 20000, null, "", ""), List.of(), 1L << 19},
            {"100 predecessors", c2, hundred, 1L << 18},
            {"a long schema", longSchema, List.of(), 1L << 19},
            {"record items failing their schema", fhgmCarrier(base, 1, 0, null, failing, ""), List.of(), 1L << 20},
            // Review of #316 (P1): a row ID that is not UTF-8 with a bad escape, in the carrier
            // and in a predecessor.
            {"a row ID of 420,000 0xff and a bad escape", fhgmCarrier(base, 1, 0, null, "", "", fhgmBadIdRow(420000)),
                List.of(), 1L << 20},
            {"a predecessor's row ID of 110,000 0xff and a bad escape", fhgmCarrier(base, 1, 0, badPredecessor, "", ""),
                List.of(badPredecessor), 1L << 18},
        };
        for (Object[] c : cases) {
            String what = (String) c[0];
            byte[] data = (byte[]) c[1];
            @SuppressWarnings("unchecked")
            List<byte[]> predecessors = (List<byte[]>) c[2];
            long step = (long) c[3];
            String expected = FhCore.load().engine().fhgmCheckModels(data, predecessors, true);
            java.util.IdentityHashMap<byte[], Boolean> inputs = new java.util.IdentityHashMap<>();
            inputs.put(data, true);
            predecessors.forEach(p -> inputs.put(p, true));
            long start = inputs.keySet().stream().mapToLong(b -> b.length).sum();
            long[] swept = sweepFree(what, start, step, BAND, free -> {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                List<long[]> held = holdAllBut(core, free, what);
                String where = what + ", " + free + " bytes free";
                boolean result;
                try {
                    assertEquals(expected, engine.fhgmCheckModels(data, predecessors, true), where);
                    result = true;
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + ": " + e.getMessage());
                    assertTrue(e.getMessage().contains("memory ran out") || e.getMessage().contains("cannot allocate")
                            || e.getMessage().contains("does not fit"), e.getMessage());
                    result = false;
                }
                assertTrue(!core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertEquals("pass", readJson(engine.fhgmCheckModels(c1, List.of(), true)).get("report").get("model")
                        .asText(), where);
                return result;
            });
            System.out.println("FHGM " + what + ": inputs " + start + " bytes, first result with " + swept[0]
                    + " bytes free (" + swept[1] + " range steps)");
        }
    }

    @Test
    void withAlmostNothingLeftAfterTheInputsACallIsRangeNeverATrap() throws Exception {
        // Review of #315 (P3): all of linear memory taken but one block of the inputs' size plus
        // `delta` bytes. The call's failure is built from the module's emergency block, so it is
        // FH_E_RANGE (or the result), never a trap, and the instance stays usable. Coarser than
        // the JS host's sweep (each step loads an instance).
        byte[] target = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
        byte[] parent = devParent("parent-genome.fhr.fasta");
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        String label = "parents/parent-genome.fhr.fasta";
        List<FhParent> parents = List.of(FhParent.of(label, parent));
        FhEngine fhgmBase = FhCore.load().engine();
        byte[] fhgmSmall = fhgmCarrier(fhgmBase);
        byte[] fhgmRevision = fhgmCarrier(fhgmBase, 1, 0, fhgmSmall, "", "");
        Object[][] calls = {
            {"parent links", (long) target.length + parent.length + label.length() + 20},
            {"combine", 2L * file.length},
            {"fhgm", (long) fhgmRevision.length + fhgmSmall.length + 8},
            {"vitalStats", (long) file.length},
            {"vitalStats stream", (long) file.length},
            {"combine stream", (long) file.length},
            {"verify stream", (long) file.length},
            {"gzip verify", -1L},
            {"convert", (long) file.length},
            {"convert stream", (long) file.length},
        };
        for (Object[] c : calls) {
            String what = (String) c[0];
            byte[] zipped = gzip(file, 6);
            long inputs = (long) c[1] < 0 ? zipped.length : (long) c[1];
            int range = 0;
            for (long delta = -64; delta <= 1600; delta += 128) {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                long budget = inputs + delta;
                long block = core.call("fh_alloc", budget)[0];
                assertTrue(block != 0, what);
                List<long[]> held = new ArrayList<>();
                for (long size : new long[] {Integer.MAX_VALUE - 131072, 1 << 26, 1 << 22, 1 << 18, 1 << 14, 1024,
                    128, 32, 8, 1}) {
                    for (;;) {
                        long p = core.call("fh_alloc", size)[0];
                        if (p == 0) {
                            break;
                        }
                        held.add(new long[] {p, size});
                    }
                }
                core.call("fh_free", block, budget);
                String where = what + ", delta " + delta;
                try {
                    if (what.equals("combine")) {
                        engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, file.clone());
                    } else if (what.equals("fhgm")) {
                        engine.fhgmCheckModels(fhgmRevision, List.of(fhgmSmall), true);
                    } else if (what.equals("vitalStats")) {
                        engine.vitalStats(file);
                    } else if (what.equals("vitalStats stream")) {
                        try (FhVitalStatsStream s = engine.vitalStatsStream()) {
                            s.feed(file);
                            s.finish();
                        }
                    } else if (what.equals("verify stream")) {
                        try (FhStream s = engine.stream(FhCore.OP_VERIFY, FhCore.C_FASTA)) {
                            s.feed(file);
                            s.finish();
                        }
                    } else if (what.equals("gzip verify")) {
                        engine.verify(zipped);
                    } else if (what.equals("convert")) {
                        engine.convert(FhCore.C_FASTA, file, FhCore.C_METADATA_YAML);
                    } else if (what.equals("convert stream")) {
                        try (FhConvertStream s = engine.convertStream(FhCore.C_FASTA, FhCore.C_METADATA_YAML)) {
                            s.feed(file);
                            s.finish();
                        }
                    } else if (what.equals("combine stream")) {
                        try (FhCombineStream s = engine.combineStream(FhCore.C_FASTA, file, FhCore.C_FASTA)) {
                            s.hash(file);
                            s.endHash();
                            s.write(file);
                            s.finish();
                        }
                    } else {
                        engine.verifyParentLinks(target, parents);
                    }
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + ": " + e.getMessage());
                    range++;
                }
                assertTrue(!core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertEquals("valid", JSON.readTree(engine.verify(file)).get("outcome").asText(), where);
            }
            assertTrue(range > 0, what);
        }
    }

    // ------------------------------------------------------- chunked vitalStats (interface 0.8)

    private static byte[] utf8(String s) {
        return s.getBytes(StandardCharsets.UTF_8);
    }

    private static String vitalStreamed(FhEngine engine, byte[] data, int size) {
        try (FhVitalStatsStream s = engine.vitalStatsStream()) {
            for (int i = 0; i < data.length; i += size) {
                if (s.feed(java.util.Arrays.copyOfRange(data, i, Math.min(data.length, i + size)))) {
                    break;
                }
            }
            return s.finish();
        }
    }

    @Test
    void aChunkedVitalStatsMatchesTheWholeInputAndReportsAVerdict() throws Exception {
        FhCore core = FhCore.load();
        FhEngine engine = core.engine();
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[][] inputs = {
            file, gzip(file, 6), utf8(";~a: b\r\n>s\r\nACGTN\r\nNNAC\r\n>e\r\n"),
            utf8(";~a: b\n>s\nACGT\n;~late: x\n"), utf8(">s\nACGX\n"), new byte[0],
        };
        for (byte[] data : inputs) {
            String whole = engine.vitalStats(data);
            for (int size : new int[] {1, 7, 65536}) {
                assertEquals(whole, vitalStreamed(engine, data, size), "chunks of " + size);
                assertEquals(whole, engine.vitalStats(new java.io.ByteArrayInputStream(data), size), "stream " + size);
            }
        }
        // A verdict is known once its 1 MiB window is framed; later feeds read nothing.
        byte[] rest = new byte[1 << 20];
        java.util.Arrays.fill(rest, (byte) 'A');
        try (FhVitalStatsStream s = engine.vitalStatsStream()) {
            assertFalse(s.feed(utf8(";~a: b\n>s\nA\n;~late: x\n>t\n")));
            assertTrue(s.feed(rest));
            assertTrue(s.feed(utf8(">u\nACGT\n")));
            JsonNode late = JSON.readTree(s.finish());
            assertEquals("rejected", late.get("status").asText());
            assertEquals("R10.late-header", late.get("diagnostic").get("code").asText());
            // Use after finish: FH_E_STATE.
            FhException again = assertThrows(FhException.class, s::finish);
            assertEquals(5, again.code());
            assertEquals(5, assertThrows(FhException.class, () -> s.feed(utf8("A"))).code());
        }
        // After close: FH_E_INVALID_HANDLE; closing twice is harmless.
        FhVitalStatsStream closed = engine.vitalStatsStream();
        closed.close();
        closed.close();
        assertEquals(2, assertThrows(FhException.class, () -> closed.feed(utf8("A"))).code());
        assertEquals(2, assertThrows(FhException.class, closed::finish).code());
        // Null and bad arguments are the host's own errors and do not poison.
        try (FhVitalStatsStream s = engine.vitalStatsStream()) {
            assertThrows(NullPointerException.class, () -> s.feed(null));
            assertFalse(s.feed(utf8(">s\nAC")));
            assertEquals(2, JSON.readTree(s.finish()).get("total_base_pairs").asInt());
        }
        assertThrows(NullPointerException.class, () -> engine.vitalStats((java.io.InputStream) null, 1));
        assertThrows(IllegalArgumentException.class,
                () -> engine.vitalStats(new java.io.ByteArrayInputStream(file), 0));
        // A NULL pointer with a nonzero length: FH_E_NULL_ARG, and the stream is finished.
        FhCore.Result made = core.raw("fh_vital_stats_stream_new", engine.handle());
        assertEquals(0, made.rc());
        assertEquals(1, core.raw("fh_vital_stats_stream_feed", (long) made.handle(), 0L, 5L).rc());
        assertEquals(5, core.raw("fh_vital_stats_stream_finish", (long) made.handle()).rc());
        core.call("fh_stream_free", made.handle());
        assertEquals(2, core.raw("fh_vital_stats_stream_new", 0L).rc());
        assertFalse(core.poisoned());
    }

    @Test
    void aChunkedVitalStatsAcrossThePointWhereMemoryRunsOutIsRangeOrItsResultNeverATrap() throws Exception {
        // Spec 017 T013e, coarser than the JS host's sweep (CI time): many tiny records (the
        // length lists grow), one huge sequence as one gzip chunk and a long header line. Every
        // step is FH_E_RANGE (a feed or the finish) or the whole input's result, byte for byte;
        // a stream that ran out is finished (FH_E_STATE after), a stream made before is unharmed
        // and the instance usable.
        byte[] tiny = utf8(">s\nAN\n".repeat(200_000));
        byte[] huge = new byte[12 << 20];
        java.util.Arrays.fill(huge, (byte) 'G');
        System.arraycopy(utf8(">one\n"), 0, huge, 0, 5);
        Object[][] cases = {
            {"many tiny records", tiny, 65536},
            {"one huge sequence, gzip, one chunk", gzip(huge, 9), 1 << 26},
            {"long header line", utf8(";~k: " + "v".repeat(900_000) + "\n>s\nACGT\n"), 65536},
        };
        for (Object[] c : cases) {
            String what = (String) c[0];
            byte[] input = (byte[]) c[1];
            int size = (int) c[2];
            String expected = FhCore.load().engine().vitalStats(input);
            long[] swept = sweepFree(what, 0, 1 << 18, free -> {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                FhVitalStatsStream before = engine.vitalStatsStream();
                List<long[]> held = holdAllBut(core, free, what);
                String where = what + ", " + free + " bytes free";
                boolean result;
                FhVitalStatsStream s = null;
                try {
                    s = engine.vitalStatsStream();
                    for (int i = 0; i < input.length; i += size) {
                        if (s.feed(java.util.Arrays.copyOfRange(input, i, Math.min(input.length, i + size)))) {
                            break;
                        }
                    }
                    assertEquals(expected, s.finish(), where);
                    result = true;
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + ": " + e.getMessage());
                    String m = e.getMessage();
                    assertTrue(m.contains("memory ran out") || m.contains("cannot allocate") || m.contains("does not fit"),
                            m);
                    if (s != null && !m.contains("cannot allocate")) {
                        FhVitalStatsStream t = s;
                        assertEquals(5, assertThrows(FhException.class, () -> t.feed(utf8("A"))).code(), where);
                    }
                    result = false;
                } finally {
                    if (s != null) {
                        s.close();
                    }
                }
                assertTrue(!core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertFalse(before.feed(utf8(">s\nACGT\n")), where);
                assertEquals(4, JSON.readTree(before.finish()).get("total_base_pairs").asInt(), where);
                before.close();
                return result;
            });
            System.out.println("vitalStats stream " + what + ": first result with " + swept[0]
                    + " bytes free beside the engine (" + swept[1] + " range steps)");
        }
    }

    // ---------------------------------------------------------- chunked combine (interface 0.9)

    // The most one combine stream write may release: the header, a 1 MiB budget and one step.
    private static final int COMBINE_PIECE = (1 << 21) + 1032 * 1024 + (64 << 10);

    /**
     * {@code metadata} combined with {@code seq} through a chunked combine: pass 1 in {@code
     * hashSize}-byte chunks, pass 2 in {@code writeSize}-byte chunks of {@code second}. The result
     * JSON and the output concatenated (empty unless written).
     */
    private static FhCore.Result combineStreamed(FhEngine engine, int mc, byte[] metadata, byte[] seq, int sc,
            int hashSize, int writeSize, byte[] second) throws Exception {
        try (FhCombineStream s = engine.combineStream(mc, metadata, sc)) {
            if (!s.rejected()) {
                for (int i = 0; i < seq.length; i += hashSize) {
                    if (s.hash(java.util.Arrays.copyOfRange(seq, i, Math.min(seq.length, i + hashSize)))) {
                        break;
                    }
                }
            }
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            if (s.endHash()) {
                for (int i = 0; i == 0 || i < second.length; i += writeSize) {
                    s.write(second, i, Math.min(second.length, i + writeSize) - i, piece -> {
                        assertTrue(piece.length <= COMBINE_PIECE, "a piece of " + piece.length);
                        out.write(piece);
                    });
                    if (s.rejected()) {
                        break;
                    }
                }
            }
            FhCore.Result r = s.finish();
            out.write(r.data());
            boolean written = r.json().contains("\"status\":\"written\"");
            return new FhCore.Result(r.rc(), r.json(), written ? out.toByteArray() : new byte[0], 0);
        }
    }

    private static byte[] gzipMembers(byte[] data, int size) throws Exception {
        java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
        for (int i = 0; i < data.length; i += size) {
            out.write(gzip(java.util.Arrays.copyOfRange(data, i, Math.min(data.length, i + size)), 6));
        }
        return out.toByteArray();
    }

    @Test
    void aChunkedCombineMatchesCombineHoweverEachPassIsSplit() throws Exception {
        FhCore core = FhCore.load();
        FhEngine engine = core.engine();
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        int start = new String(file, StandardCharsets.ISO_8859_1).indexOf('>');
        byte[] body = java.util.Arrays.copyOfRange(file, start, file.length);
        byte[] gff3 = corpus("valid/fhgff3-crlf.fhgff3.gff3");
        byte[] crlf = utf8(">s\r\nACGTN\r\nNNAC\r\n>e\r\n\r\n>t\r\n" + "ACGT".repeat(500) + "\r\n");
        Object[][] cases = {
            {"plain", FhCore.C_FASTA, file, body, FhCore.C_FASTA},
            {"CRLF", FhCore.C_FASTA, file, crlf, FhCore.C_FASTA},
            {"gzip members", FhCore.C_FASTA, file, gzipMembers(concat(crlf, fastaBody(20000)), 3000), FhCore.C_FASTA},
            {"restamp", FhCore.C_FASTA, file, file, FhCore.C_FASTA},
            {"empty", FhCore.C_FASTA, file, new byte[0], FhCore.C_FASTA},
            {"gff3", FhCore.C_GFF3, gff3, gff3, FhCore.C_GFF3},
            {"late header", FhCore.C_FASTA, file, utf8(">s\nACGT\n;~late: x\n"), FhCore.C_FASTA},
            {"truncated gzip", FhCore.C_FASTA, file, java.util.Arrays.copyOf(gzip(fastaBody(5000), 6), 900), FhCore.C_FASTA},
            {"metadata failing its schema", FhCore.C_METADATA_YAML, failingList(false, 30), body, FhCore.C_FASTA},
            {"metadata not a record", FhCore.C_METADATA_YAML, utf8("- a\n"), body, FhCore.C_FASTA},
        };
        int[] sizes = {1, 7, 4096, 1 << 26};
        for (Object[] c : cases) {
            String what = (String) c[0];
            int mc = (int) c[1];
            byte[] metadata = (byte[]) c[2];
            byte[] seq = (byte[]) c[3];
            int sc = (int) c[4];
            FhCore.Result whole = engine.combine(mc, metadata, sc, seq);
            for (int k = 0; k < sizes.length; k++) {
                int writeSize = sizes[(k + 1) % sizes.length];
                FhCore.Result r = combineStreamed(engine, mc, metadata, seq, sc, sizes[k], writeSize, seq);
                String where = what + ", pass 1 in " + sizes[k] + ", pass 2 in " + writeSize;
                assertEquals(whole.json(), r.json(), where);
                assertEquals(HexFormat.of().formatHex(whole.data()), HexFormat.of().formatHex(r.data()), where);
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                String json = engine.combine(mc, metadata, sc, () -> new ByteArrayInputStream(seq), out, sizes[k]);
                assertEquals(whole.json(), json, where + " (streams)");
                if (whole.json().contains("\"written\"")) {
                    assertTrue(java.util.Arrays.equals(whole.data(), out.toByteArray()), where + " (streams)");
                } else {
                    assertEquals(0, out.size(), where + ": no output for a rejection in pass 1");
                }
            }
        }
        // A 3 MiB chunk in pass 2, plain and gzip: bounded pieces.
        byte[] big = fastaBody(3 << 20);
        for (byte[] seq : new byte[][] {big, gzip(big, 9)}) {
            FhCore.Result r = combineStreamed(engine, FhCore.C_FASTA, file, seq, FhCore.C_FASTA, 1 << 26, 1 << 26, seq);
            assertTrue(java.util.Arrays.equals(engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, seq).data(), r.data()));
        }
        // A rejection in pass 1 reads the sequence once.
        int[] opened = {0};
        String late = engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, () -> {
            opened[0]++;
            return new ByteArrayInputStream(utf8(">s\nA\n;~late: x\n"));
        }, java.io.OutputStream.nullOutputStream(), 4);
        assertEquals("R10.late-header", JSON.readTree(late).get("diagnostic").get("code").asText());
        assertEquals(1, opened[0]);
        // A second pass that differs: code 3 at finish; one that frames differently: rejected.
        byte[] flipped = body.clone();
        flipped[flipped.length - 3] ^= 1;
        for (byte[] second : new byte[][] {flipped, java.util.Arrays.copyOf(body, body.length - 1), concat(body, body)}) {
            FhException e = assertThrows(FhException.class,
                    () -> combineStreamed(engine, FhCore.C_FASTA, file, body, FhCore.C_FASTA, 64, 64, second));
            assertEquals(3, e.code());
            assertTrue(e.getMessage().contains("changed"), e.getMessage());
            assertEquals("sequence-changed", e.reason());
        }
        assertNull(new FhException(3, "x").reason());
        assertEquals("r", FhException.stringOf(
                "{\"error\":\"x\",\"code\":3,\"message\":\"a \\\"reason\\\":\\\"no\\\"\",\"reason\":\"r\"}", "reason"));
        assertNull(FhException.stringOf("{\"error\":\"x\",\"code\":3,\"message\":\"\\\"reason\\\":\\\"no\\\"\"}", "reason"));
        FhCore.Result reframed = combineStreamed(engine, FhCore.C_FASTA, file, body, FhCore.C_FASTA, 64, 64,
                utf8(">s\nACGT\n;~late: x\n"));
        assertEquals("R10.late-header", JSON.readTree(reframed.json()).get("diagnostic").get("code").asText());
        int[] reads = {0};
        assertEquals(3, assertThrows(FhException.class, () -> engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA,
                () -> new ByteArrayInputStream(reads[0]++ == 0 ? body : flipped), java.io.OutputStream.nullOutputStream(),
                64)).code());
        assertFalse(core.poisoned());
    }

    /** Everything but one block of {@code n} bytes; returns what to release. */
    private static List<long[]> leaveOnly(FhCore core, long n) {
        long budget = n > 0 ? core.call("fh_alloc", n)[0] : 0;
        List<long[]> held = new ArrayList<>();
        for (long size = Integer.MAX_VALUE - 131071L; size >= 16; size = size > 256 ? size >>> 1 : size - 16) {
            for (long p; (p = core.call("fh_alloc", size)[0]) != 0; ) {
                held.add(new long[] {p, size});
            }
        }
        if (budget != 0) {
            core.call("fh_free", budget, n);
        }
        return held;
    }

    @Test
    void a64KiBChunkWithNoMemoryLeftIsRangeNeverATrap() throws Exception {
        // Review of #318 (P2-2): a write's fallible 64 KiB output buffer took the emergency block
        // and the failure that followed trapped. Combine and strip streams, chunk 64 KiB.
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        int chunk = 65536;
        String line = "ACGTNacgtn".repeat(6) + "\n";
        byte[] seq = utf8((">s1\n" + line.repeat(20000)).substring(0, 8 * chunk));
        for (String what : new String[] {"combine", "strip"}) {
            FhCore core = RoomOracle.sweepCore();
            FhEngine engine = core.engine();
            FhCombineStream c = null;
            FhStripStream st = null;
            if (what.equals("combine")) {
                c = engine.combineStream(FhCore.C_FASTA, file, FhCore.C_FASTA);
                for (int i = 0; i < 8; i++) {
                    c.hash(java.util.Arrays.copyOfRange(seq, i * chunk, (i + 1) * chunk));
                }
                c.endHash();
                c.write(java.util.Arrays.copyOfRange(seq, 0, chunk));
            } else {
                st = engine.stripStream(FhCore.C_FASTA);
                st.feed(java.util.Arrays.copyOfRange(seq, 0, chunk));
            }
            byte[] next = java.util.Arrays.copyOfRange(seq, chunk, 2 * chunk);
            List<long[]> held = leaveOnly(core, chunk); // the host's copy of the chunk takes it
            FhCombineStream cs = c;
            FhStripStream ss = st;
            FhException e = assertThrows(FhException.class, () -> {
                if (cs != null) {
                    cs.write(next);
                } else {
                    ss.feed(next);
                }
            }, what);
            assertEquals(4, e.code(), what + ": " + e.getMessage());
            assertFalse(core.poisoned(), what);
            for (long[] h : held) {
                core.call("fh_free", h[0], h[1]);
            }
            // With nothing free the call is refused before it began, so its stream is untouched:
            // the same call goes on once memory is free.
            assertTrue(e.getMessage().contains("before the call began"), e.getMessage());
            if (cs != null) {
                cs.write(next);
                cs.close();
            } else {
                ss.feed(next);
                ss.close();
            }
            assertEquals("valid", readJson(engine.verify(file)).get("outcome").asText(), what);
        }
    }

    /** A little more than the room every call begins with (4 KiB). */
    private static final long BEGIN = 4096 + 32;

    /** The {@code chunk}-byte pieces of {@code input}. */
    private static List<byte[]> piecesOf(byte[] input, int chunk) {
        List<byte[]> parts = new ArrayList<>();
        for (int i = 0; i < input.length; i += chunk) {
            parts.add(java.util.Arrays.copyOfRange(input, i, Math.min(input.length, i + chunk)));
        }
        return parts;
    }

    /**
     * One SeqCol stream fed {@code parts} (whose concatenation is {@code input}) on a fresh instance,
     * all but {@code free} bytes beside the host's copy of part {@code at} taken while it runs. A feed
     * that begins must answer need-more (a stream reports running out of memory from finish, never
     * from a feed) and never trap; one refused before it began took nothing, and the same feed works
     * with the memory given back. The outcome is "same" (finish gives the reference), "range" (finish
     * is FH_E_RANGE) or "refused" (then the reference). The instance then gives the reference again,
     * whole and chunked.
     */
    private static String seqcolAtEdge(List<byte[]> parts, byte[] input, String reference, int at, long free, String label)
            throws Exception {
        FhCore core = RoomOracle.sweepCore();
        FhEngine engine = core.engine();
        String outcome;
        boolean refused = false;
        try (FhSeqColStream s = engine.seqcolStream()) {
            for (int i = 0; i < parts.size(); i++) {
                byte[] part = parts.get(i);
                List<long[]> held = i == at ? leaveOnly(core, part.length + free) : List.of();
                try {
                    assertFalse(s.feed(part), label);
                } catch (FhException e) {
                    refused = i == at && e.code() == 4 && !core.poisoned()
                            && e.getMessage().startsWith("memory ran out before the call began");
                    if (!refused) throw new AssertionError(label + ": feed " + i + ": " + e.code() + " " + e.getMessage()
                            + " (poisoned: " + core.poisoned() + ")", e);
                } finally {
                    if (!core.poisoned()) {
                        for (long[] h : held) {
                            core.call("fh_free", h[0], h[1]);
                        }
                    }
                }
                if (refused && i == at) {
                    assertFalse(s.feed(part), label);
                }
            }
            try {
                assertEquals(reference, s.finish(), label);
                outcome = refused ? "refused" : "same";
            } catch (FhException e) {
                assertFalse(core.poisoned(), label + ": " + e.getMessage());
                assertEquals(4, e.code(), label + ": " + e.getMessage());
                assertTrue(e.getMessage().contains("memory ran out computing the sequence collection"), label + ": " + e.getMessage());
                assertFalse(refused, label + ": " + e.getMessage());
                outcome = "range";
            }
        }
        assertEquals(reference, engine.seqcol(input), label);
        assertEquals(reference, engine.seqcol(new ByteArrayInputStream(input), 65536), label);
        assertFalse(core.poisoned(), label);
        return outcome;
    }

    @Test
    void aSeqColStreamOfShortNamesWithLittleMemoryLeftIsRangeNeverATrap() throws Exception {
        // Review of #327: 130 tiny records, then one feed of 21 records with 3,000-byte names and 40
        // with 7-byte names with about 1.2 KB free beside it: a small failed allocation released the
        // emergency block, the later records spent it, and the feed's result trapped.
        byte[] first = utf8(">a\nA\n".repeat(130));
        byte[] second = utf8((">" + "n".repeat(3000) + "\nA\n").repeat(21) + ">abcdefg\nA\n".repeat(40));
        byte[] input = new byte[first.length + second.length];
        System.arraycopy(first, 0, input, 0, first.length);
        System.arraycopy(second, 0, input, first.length, second.length);
        String reference = FhCore.load().engine().seqcol(input);
        List<byte[]> parts = List.of(first, second);
        // Past the room a call begins with, which was not there then.
        for (long free = BEGIN + 1104; free <= BEGIN + 1320; free += 8) {
            assertEquals("range", seqcolAtEdge(parts, input, reference, 1, free, free + " bytes free"));
        }
        assertEquals("refused", seqcolAtEdge(parts, input, reference, 1, 0, "0 bytes free"));
        assertEquals("same", seqcolAtEdge(parts, input, reference, 1, 1 << 18, "256 KiB free"));
    }

    @Test
    void aSeqColStreamWhoseRecordsSpendTheBlockBeforeABadByteIsNeverATrap() throws Exception {
        // Review of #327: 3,000 tiny records, then one feed of 1,040 more and a byte that is not
        // UTF-8 with about 1 KB free beside it: the records spent the released emergency block
        // within one step and the not-UTF-8 error trapped. Now the collection is dropped first.
        byte[] first = ">abcdefg\nA\n".repeat(3000).getBytes(StandardCharsets.ISO_8859_1);
        byte[] second = (">abcdefg\nA\n".repeat(1040) + ">x\nAC\u00ffGT\n").getBytes(StandardCharsets.ISO_8859_1);
        byte[] input = new byte[first.length + second.length];
        System.arraycopy(first, 0, input, 0, first.length);
        System.arraycopy(second, 0, input, first.length, second.length);
        String reference = FhCore.load().engine().seqcol(input);
        assertEquals("not-utf8", readJson(reference).get("status").asText());
        List<byte[]> parts = List.of(first, second);
        // Past the room a call begins with, which was not there then.
        for (long free = BEGIN + 1024; free <= BEGIN + 1480; free += 8) {
            assertNotEquals("refused", seqcolAtEdge(parts, input, reference, 1, free, free + " bytes free"));
        }
        assertEquals("same", seqcolAtEdge(parts, input, reference, 1, 1 << 16, "64 KiB free"));
    }

    @Test
    void aSeqColStreamOfLongNamesAtEveryFreeMemoryEdgeIsRangeOrItsResultNeverATrap() throws Exception {
        // Tools#320: a 64 KiB chunk of one long name with almost no memory free trapped (the name's
        // buffer grew fallibly into the released emergency block, then the feed's result did not
        // fit). Now a collection that spends the block stops as out of memory: FH_E_RANGE from finish.
        int issue = 0;
        int same = 0;
        int range = 0;
        for (int nameLength : new int[] {65535, (1 << 18) + 1}) {
            byte[] input = utf8(">" + "n".repeat(nameLength) + " description\nACGT\n>b\nAC\n");
            String reference = FhCore.load().engine().seqcol(input);
            for (int chunk : new int[] {65536, 65400}) {
                int feeds = (input.length + chunk - 1) / chunk;
                for (int at : java.util.stream.IntStream.of(0, 1, feeds - 1).distinct().filter(a -> a < feeds).toArray()) {
                    for (long free : new long[] {0, BEGIN, BEGIN + 16, BEGIN + 32, BEGIN + 48, BEGIN + 64, BEGIN + 128,
                        BEGIN + 256, 1 << 16, (1 << 18) - 64, 1 << 18, 1 << 22}) {
                        String label = "name " + nameLength + ", chunk " + chunk + ", feed " + at + ", " + free + " bytes free";
                        String outcome = seqcolAtEdge(piecesOf(input, chunk), input, reference, at, free, label);
                        assertEquals(free == 0, outcome.equals("refused"), label);
                        if (outcome.equals("same")) {
                            same++;
                        } else if (outcome.equals("range")) {
                            range++;
                        }
                        if (at == 0 && free >= BEGIN && free <= BEGIN + 64 && nameLength == 65535) {
                            assertEquals("range", outcome, label); // the issue's shape
                            issue++;
                        }
                        if (free == 1 << 22) {
                            assertEquals("same", outcome, label);
                        }
                    }
                }
            }
        }
        assertEquals(10, issue);
        assertTrue(same > 0 && range > 0, same + " same, " + range + " range");
    }

    @Test
    void aChunkedCombinesArgumentOrderAndHandleChecksNeverPoison() throws Exception {
        FhCore core = FhCore.load();
        FhEngine engine = core.engine();
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        int start = new String(file, StandardCharsets.ISO_8859_1).indexOf('>');
        byte[] body = java.util.Arrays.copyOfRange(file, start, file.length);
        // Null arguments: the host's own NullPointerException, before the module.
        assertThrows(NullPointerException.class, () -> engine.combineStream(FhCore.C_FASTA, null, FhCore.C_FASTA));
        assertThrows(NullPointerException.class, () -> engine.combine(FhCore.C_FASTA, null, FhCore.C_FASTA,
                () -> new ByteArrayInputStream(body), java.io.OutputStream.nullOutputStream(), 64));
        assertThrows(NullPointerException.class, () -> engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA,
                (FhEngine.SequenceSource) null, java.io.OutputStream.nullOutputStream(), 64));
        assertThrows(NullPointerException.class, () -> engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA,
                () -> new ByteArrayInputStream(body), null, 64));
        assertThrows(NullPointerException.class, () -> engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA,
                () -> null, java.io.OutputStream.nullOutputStream(), 64));
        assertThrows(IllegalArgumentException.class, () -> engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA,
                () -> new ByteArrayInputStream(body), java.io.OutputStream.nullOutputStream(), 0));
        // Containers: auto, a metadata container for the sequence, an unknown code.
        for (int[] cs : new int[][] {{FhCore.C_AUTO, FhCore.C_FASTA}, {FhCore.C_FASTA, FhCore.C_AUTO},
            {FhCore.C_FASTA, FhCore.C_METADATA_YAML}, {FhCore.C_FASTA, 99}}) {
            assertEquals(3, assertThrows(FhException.class, () -> engine.combineStream(cs[0], file, cs[1])).code());
        }
        try (FhCombineStream s = engine.combineStream(FhCore.C_FASTA, file, FhCore.C_FASTA)) {
            assertThrows(NullPointerException.class, () -> s.hash(null));
            assertFalse(s.hash(body));
            assertTrue(s.endHash());
            assertThrows(NullPointerException.class, () -> s.write(null));
            assertThrows(NullPointerException.class, () -> s.write(body, 0, 1, null));
            assertThrows(IndexOutOfBoundsException.class, () -> s.write(body, 1, body.length, piece -> { }));
            byte[] out = concat(s.write(body), s.finish().data());
            assertTrue(java.util.Arrays.equals(engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, body).data(), out));
            // After finish: FH_E_STATE.
            assertEquals(5, assertThrows(FhException.class, () -> s.hash(body)).code());
            assertEquals(5, assertThrows(FhException.class, s::endHash).code());
            assertEquals(5, assertThrows(FhException.class, () -> s.write(body)).code());
            assertEquals(5, assertThrows(FhException.class, s::finish).code());
        }
        // Out of order: FH_E_STATE, and the stream is finished.
        java.util.List<java.util.function.Consumer<FhCombineStream>> outOfOrder = List.of(
                t -> t.write(body), t -> t.finish(), t -> { t.endHash(); t.hash(body); }, t -> { t.endHash(); t.endHash(); });
        for (java.util.function.Consumer<FhCombineStream> call : outOfOrder) {
            try (FhCombineStream t = engine.combineStream(FhCore.C_FASTA, file, FhCore.C_FASTA)) {
                t.hash(body);
                FhException e = assertThrows(FhException.class, () -> call.accept(t));
                assertEquals(5, e.code());
                assertTrue(e.getMessage().contains("first pass"), e.getMessage());
                assertEquals(5, assertThrows(FhException.class, t::finish).code());
            }
        }
        // After close: FH_E_INVALID_HANDLE; closing twice is harmless.
        FhCombineStream closed = engine.combineStream(FhCore.C_FASTA, file, FhCore.C_FASTA);
        closed.close();
        closed.close();
        assertEquals(2, assertThrows(FhException.class, () -> closed.hash(body)).code());
        assertEquals(2, assertThrows(FhException.class, closed::finish).code());
        // The order check before the arguments: a NULL pointer with a length is FH_E_STATE in
        // the wrong pass, FH_E_NULL_ARG (finishing the stream) in the right one.
        FhCore.Result made = core.raw("fh_combine_stream_new", engine.handle(), FhCore.C_FASTA, file, FhCore.C_FASTA);
        assertEquals(0, made.rc());
        long h = made.handle();
        assertEquals(5, core.raw("fh_combine_stream_write", h, 0L, 5L).rc());
        core.call("fh_stream_free", made.handle());
        made = core.raw("fh_combine_stream_new", engine.handle(), FhCore.C_FASTA, file, FhCore.C_FASTA);
        h = made.handle();
        assertEquals(1, core.raw("fh_combine_stream_hash", h, 0L, 5L).rc());
        assertEquals(5, core.raw("fh_combine_stream_hash_end", h).rc());
        core.call("fh_stream_free", made.handle());
        // A handle of another kind; an engine handle that is not one.
        int vital = core.raw("fh_vital_stats_stream_new", engine.handle()).handle();
        try (FhStripStream st = engine.stripStream(FhCore.C_AUTO)) {
            for (long other : new long[] {vital, st.handle(), engine.handle(), 0L}) {
                assertEquals(2, core.raw("fh_combine_stream_hash", other, 0L, 0L).rc());
                assertEquals(2, core.raw("fh_combine_stream_hash_end", other).rc());
                assertEquals(2, core.raw("fh_combine_stream_write", other, 0L, 0L).rc());
                assertEquals(2, core.raw("fh_combine_stream_finish", other).rc());
            }
            try (FhCombineStream c = engine.combineStream(FhCore.C_FASTA, file, FhCore.C_FASTA)) {
                assertEquals(2, core.raw("fh_vital_stats_stream_feed", (long) c.handle(), 0L, 0L).rc());
                assertEquals(2, core.raw("fh_strip_stream_feed", (long) c.handle(), 0L, 0L).rc());
                assertFalse(c.hash(body), "untouched by calls of other kinds");
            }
        }
        core.call("fh_stream_free", vital);
        assertEquals(2, core.raw("fh_combine_stream_new", 0L, (long) FhCore.C_FASTA, 0L, 0L, (long) FhCore.C_FASTA).rc());
        assertFalse(core.poisoned());
    }

    @Test
    void aChunkedCombineAcrossThePointWhereMemoryRunsOutIsRangeOrItsResultNeverATrap() throws Exception {
        // Spec 017 T013f, coarser than the JS host's sweep (CI time): every step is FH_E_RANGE
        // (from whichever call ran out) or combine's result, byte for byte (past the first result
        // plus BAND, always the result); a stream that ran out
        // is finished (FH_E_STATE after), a stream made before is unharmed and the instance usable.
        // The shapes run out in pass 1 after earlier chunks hashed (a long header line in the
        // sequence) and in pass 2 after earlier writes (small chunks, then large).
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] body = fastaBody(2 << 20);
        byte[] tiny = utf8(">s\nAN\n".repeat(200_000));
        Object[][] cases = {
            {"plain", body, 65536, 65536},
            {"gzip, whole chunks", gzip(tiny, 9), 1 << 26, 1 << 26},
            {"a sequence with a 900 KB header line", utf8(";~k: " + "v".repeat(900_000) + "\n>s\nACGT\n"), 4096, 65536},
            {"plain, pass 2 growing", body, 65536, -1},
        };
        for (Object[] c : cases) {
            String what = (String) c[0];
            byte[] seq = (byte[]) c[1];
            int hashSize = (int) c[2];
            int writeSize = (int) c[3];
            FhCore.Result expected = FhCore.load().engine().combine(FhCore.C_FASTA, file, FhCore.C_FASTA, seq);
            java.util.Set<String> ranOut = new java.util.TreeSet<>();
            // The stamped header is checked at the end of pass 1: BAND.
            long[] swept = sweepFree(what, 0, 1 << 18, BAND, free -> {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                FhCombineStream before = engine.combineStream(FhCore.C_FASTA, file, FhCore.C_FASTA);
                List<long[]> held = holdAllBut(core, free, what);
                String where = what + ", " + free + " bytes free";
                String[] phase = {"new", ""};
                boolean result;
                FhCombineStream s = null;
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                try {
                    s = engine.combineStream(FhCore.C_FASTA, file, FhCore.C_FASTA);
                    for (int i = 0; i < seq.length; i += hashSize) {
                        phase[1] = phase[0].equals("hash") ? " after hash" : "";
                        phase[0] = "hash";
                        s.hash(java.util.Arrays.copyOfRange(seq, i, Math.min(seq.length, i + hashSize)));
                    }
                    phase[0] = "endHash";
                    phase[1] = "";
                    assertTrue(s.endHash(), where);
                    for (int i = 0, k = 0; i < seq.length; k++) {
                        int n = writeSize > 0 ? writeSize : k < 16 ? 4096 : 1 << 20;
                        phase[1] = phase[0].equals("write") ? " after write" : "";
                        phase[0] = "write";
                        s.write(seq, i, Math.min(seq.length, i + n) - i, out::write);
                        i += n;
                    }
                    phase[0] = "finish";
                    phase[1] = "";
                    FhCore.Result r = s.finish();
                    out.write(r.data());
                    assertEquals(expected.json(), r.json(), where);
                    assertTrue(java.util.Arrays.equals(expected.data(), out.toByteArray()), where);
                    result = true;
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + " (" + phase[0] + "): " + e.getMessage());
                    String m = e.getMessage();
                    assertTrue(m.contains("memory ran out") || m.contains("cannot allocate") || m.contains("does not fit"),
                            m);
                    if (!m.contains("cannot allocate")) {
                        // A call refused before it began left its stream as it was.
                        boolean refused = m.contains("before the call began");
                        ranOut.add(phase[0] + (refused ? " (refused)" : phase[1]));
                        if (s != null && !refused) {
                            FhCombineStream t = s;
                            assertEquals(5, assertThrows(FhException.class, t::finish).code(), where);
                        }
                    }
                    result = false;
                } finally {
                    if (s != null) {
                        s.close();
                    }
                }
                assertTrue(!core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertFalse(before.hash(utf8(">s\nACGT\n")), where);
                assertTrue(before.endHash(), where);
                before.write(utf8(">s\nACGT\n"));
                assertTrue(before.finish().json().contains("\"written\""), where);
                before.close();
                return result;
            });
            System.out.println("combine stream " + what + ": first result with " + swept[0]
                    + " bytes free beside the engine (" + swept[1] + " range steps); ran out in " + ranOut);
            if (what.contains("header line")) {
                assertTrue(ranOut.contains("hash after hash"), what + ": " + ranOut);
            }
            if (what.contains("growing")) {
                assertTrue(ranOut.contains("write after write"), what + ": " + ranOut);
            }
        }
    }

    // ---------------------------------------------------------- chunked convert (interface 0.10)

    private static FhCore.Result convertStreamed(FhEngine engine, int from, byte[] data, int size, int to) {
        try (FhConvertStream s = engine.convertStream(from, to)) {
            for (int i = 0; i < data.length; i += size) {
                if (s.feed(java.util.Arrays.copyOfRange(data, i, Math.min(data.length, i + size)))) {
                    break;
                }
            }
            return s.finish();
        }
    }

    private static void sameResult(FhCore.Result want, FhCore.Result got, String where) {
        assertEquals(want.rc(), got.rc(), where);
        assertEquals(want.json(), got.json(), where);
        assertArrayEquals(want.data(), got.data(), where);
    }

    @Test
    void aChunkedConvertMatchesConvertHoweverItIsSplit() throws Exception {
        FhCore core = FhCore.load();
        FhEngine engine = core.engine();
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] yaml = engine.convert(FhCore.C_FASTA, file, FhCore.C_METADATA_YAML).data();
        byte[] big = new byte[file.length + (3 << 20)];
        System.arraycopy(file, 0, big, 0, file.length);
        byte[] body = utf8(">s\n" + "ACGTACGTAC".repeat(30_000) + "\n");
        for (int i = file.length; i < big.length; i += body.length) {
            System.arraycopy(body, 0, big, i, Math.min(body.length, big.length - i));
        }
        Object[][] inputs = {
            {"fasta", file, FhCore.C_FASTA},
            {"fasta, gzip", gzip(file, 6), FhCore.C_FASTA},
            {"fasta, gzip members", gzipMembers(file, 97), FhCore.C_FASTA},
            {"fasta and 3 MiB of body", big, FhCore.C_FASTA},
            {"yaml", yaml, FhCore.C_METADATA_YAML},
            {"a late header line", utf8(";~a: b\n>s\nACGT\n;~late: x\n"), FhCore.C_FASTA},
            {"empty", new byte[0], FhCore.C_FASTA},
        };
        for (Object[] c : inputs) {
            String what = (String) c[0];
            byte[] data = (byte[]) c[1];
            int from = (int) c[2];
            for (int to : new int[] {FhCore.C_METADATA_YAML, FhCore.C_METADATA_JSON, FhCore.C_FASTA, FhCore.C_GFA}) {
                FhCore.Result whole = engine.convert(from, data, to);
                for (int size : data.length > 4096 ? new int[] {61, 65536} : new int[] {1, 7, 61, 65536}) {
                    String where = what + " -> " + to + ", chunks of " + size;
                    sameResult(whole, convertStreamed(engine, from, data, size, to), where);
                }
                sameResult(whole, engine.convert(from, new java.io.ByteArrayInputStream(data), to, 4099), what);
            }
        }
        // A failed read: complete from the feed that meets it, later feeds too; convert's rejection.
        try (FhConvertStream s = engine.convertStream(FhCore.C_FASTA, FhCore.C_METADATA_YAML)) {
            assertFalse(s.feed(utf8(";~a: b\n>s\nACGT\n")));
            assertTrue(s.feed(utf8(";~late: x\n")));
            assertTrue(s.feed(utf8(">t\nACGT\n")));
            FhCore.Result late = s.finish();
            assertEquals(engine.convert(FhCore.C_FASTA, utf8(";~a: b\n>s\nACGT\n;~late: x\n>t\nACGT\n"),
                    FhCore.C_METADATA_YAML).json(), late.json());
            assertTrue(late.json().contains("\"status\":\"rejected\""), late.json());
        }
        // The verify stream gives verify's report however the input is split.
        for (byte[] data : new byte[][] {file, gzip(file, 6)}) {
            String whole = engine.verify(data);
            for (int size : new int[] {1, 2, 7, 65536}) {
                try (FhStream s = engine.stream(FhCore.OP_VERIFY, FhCore.C_AUTO)) {
                    for (int i = 0; i < data.length; i += size) {
                        s.feed(java.util.Arrays.copyOfRange(data, i, Math.min(data.length, i + size)));
                    }
                    assertEquals(whole, s.finish(), "verify stream, chunks of " + size);
                }
            }
        }
        assertFalse(core.poisoned());
    }

    @Test
    void aChunkedConvertsArgumentAndHandleChecksNeverPoison() throws Exception {
        FhCore core = FhCore.load();
        FhEngine engine = core.engine();
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        for (int[] bad : new int[][] {{FhCore.C_AUTO, FhCore.C_FASTA}, {FhCore.C_FASTA, FhCore.C_AUTO}, {42, 1}, {1, -1}}) {
            assertEquals(3, assertThrows(FhException.class, () -> engine.convertStream(bad[0], bad[1])).code(),
                    bad[0] + " " + bad[1]);
        }
        FhConvertStream s = engine.convertStream(FhCore.C_FASTA, FhCore.C_METADATA_YAML);
        assertThrows(RuntimeException.class, () -> s.feed(null));
        for (int i = 0; i < file.length; i += 50) {
            assertFalse(s.feed(java.util.Arrays.copyOfRange(file, i, Math.min(file.length, i + 50))));
        }
        sameResult(engine.convert(FhCore.C_FASTA, file, FhCore.C_METADATA_YAML), s.finish(), "after a refused chunk");
        assertEquals(5, assertThrows(FhException.class, () -> s.feed(utf8("A"))).code());
        assertEquals(5, assertThrows(FhException.class, s::finish).code());
        s.close();
        s.close();
        // A stream outlives a refused one beside it.
        try (FhConvertStream t = engine.convertStream(FhCore.C_FASTA, FhCore.C_FASTA)) {
            assertEquals(3, assertThrows(FhException.class, () -> engine.convertStream(FhCore.C_FASTA, 42)).code());
            assertFalse(t.feed(file));
            assertTrue(t.finish().json().contains("\"status\":\"written\""));
        }
        assertFalse(core.poisoned());
    }

    @Test
    void aChunkedConvertAndVerifyStreamAcrossThePointWhereMemoryRunsOutAreRangeOrTheResultNeverATrap()
            throws Exception {
        // Spec 017 T013h, coarser than the JS host's sweep (CI time). Every step is FH_E_RANGE (a
        // feed or the finish) or the whole input's result, byte for byte; a stream that ran out
        // is finished (FH_E_STATE after), a stream made before is unharmed and the instance usable.
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] huge = new byte[file.length + (12 << 20)];
        java.util.Arrays.fill(huge, (byte) 'G');
        System.arraycopy(file, 0, huge, 0, file.length);
        System.arraycopy(utf8(">one\n"), 0, huge, file.length, 5);
        Object[][] cases = {
            {"one huge sequence", huge, 65536, FhCore.C_FASTA},
            {"one huge sequence, gzip, one chunk", gzip(huge, 9), 1 << 26, FhCore.C_FASTA},
            {"long header line", utf8(";~x-k: " + "v".repeat(900_000) + "\n>s\nACGT\n"), 65536, FhCore.C_FASTA},
            // Review of #322 (H1): GFF3 native directives of invalid UTF-8, quoted in warnings.
            {"GFF3 directives, one chunk", directiveGff3(), 1 << 26, FhCore.C_GFF3},
        };
        for (Object[] c : cases) {
            for (boolean convert : new boolean[] {true, false}) {
                String what = (convert ? "convert stream, " : "verify stream, ") + c[0];
                byte[] input = (byte[]) c[1];
                int size = (int) c[2];
                int from = (int) c[3];
                FhEngine base = FhCore.load().engine();
                FhCore.Result expected = convert ? base.convert(from, input, FhCore.C_METADATA_YAML) : null;
                String report = convert ? null : base.verify(input, FhCore.OP_VERIFY, from);
                long[] swept = sweepFree(what, 0, 1 << 18, BAND, free -> {
                    FhCore core = RoomOracle.sweepCore();
                    FhEngine engine = core.engine();
                    FhConvertStream before = engine.convertStream(FhCore.C_FASTA, FhCore.C_METADATA_JSON);
                    List<long[]> held = holdAllBut(core, free, what);
                    String where = what + ", " + free + " bytes free";
                    boolean result;
                    AutoCloseable s = null;
                    try {
                        FhConvertStream cs = null;
                        FhStream vs = null;
                        if (convert) {
                            s = cs = engine.convertStream(from, FhCore.C_METADATA_YAML);
                        } else {
                            s = vs = engine.stream(FhCore.OP_VERIFY, from);
                        }
                        for (int i = 0; i < input.length; i += size) {
                            byte[] chunk = java.util.Arrays.copyOfRange(input, i, Math.min(input.length, i + size));
                            if (convert) {
                                if (cs.feed(chunk)) {
                                    break;
                                }
                            } else {
                                vs.feed(chunk);
                            }
                        }
                        if (convert) {
                            sameResult(expected, cs.finish(), where);
                        } else {
                            assertEquals(report, vs.finish(), where);
                        }
                        result = true;
                    } catch (FhException e) {
                        assertEquals(4, e.code(), where + ": " + e.getMessage());
                        String m = e.getMessage();
                        assertTrue(m.contains("memory ran out") || m.contains("cannot allocate") || m.contains("does not fit"),
                                m);
                        if (s != null && !m.contains("cannot allocate")) {
                            int code = convert
                                    ? assertThrows(FhException.class, ((FhConvertStream) s)::finish).code()
                                    : assertThrows(FhException.class, ((FhStream) s)::finish).code();
                            assertEquals(5, code, where);
                        }
                        result = false;
                    } finally {
                        if (s != null) {
                            s.close();
                        }
                    }
                    assertTrue(!core.poisoned(), where);
                    for (long[] h : held) {
                        core.call("fh_free", h[0], h[1]);
                    }
                    assertFalse(before.feed(file), where);
                    assertTrue(before.finish().json().contains("\"status\":\"written\""), where);
                    before.close();
                    return result;
                });
                System.out.println(what + ": first result with " + swept[0] + " bytes free beside the engine ("
                        + swept[1] + " range steps)");
            }
        }
    }

    /**
     * GFF3 with the four compared native directive lines of 64 KiB, values of 0xFF (decoded at 3
     * bytes a byte), an FHGFF3 record whose directive warnings quote them, and one row.
     */
    private static byte[] directiveGff3() throws Exception {
        java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
        out.write(utf8("##gff-version 3\n"));
        for (String name : new String[] {"##species", "##genome-build", "#!genome-build-accession", "#!genome-build"}) {
            byte[] line = new byte[65536];
            java.util.Arrays.fill(line, (byte) 0xff);
            byte[] head = utf8(name + " ");
            System.arraycopy(head, 0, line, 0, head.length);
            line[65535] = '\n';
            out.write(line);
        }
        out.write(utf8("#~schema: https://w3id.org/fair-bioheaders/fhgff3/v0.4.0\n#~schemaVersion: '1.0'\n"
                + "#~taxon:\n#~  uri: https://identifiers.org/taxonomy:9606\n#~genomeReference:\n"
                + "#~  accession: GCA_1\nctg1\ts\tgene\t1\t2\t.\t+\t.\tID=g1\n"));
        return out.toByteArray();
    }

    @Test
    void wholeInputVerifyAndConvertOfLongGff3DirectivesAreRangeOrTheResultNeverATrap() throws Exception {
        // Review of #322 (H1): fh_verify_bytes of the directive shape gzipped (it trapped from
        // about 0.2 to 1 MiB free) and fh_convert_bytes of it plain, across the point where memory
        // runs out: FH_E_RANGE or the result, byte for byte, and the instance stays usable.
        byte[] plain = directiveGff3();
        byte[] gz = gzip(plain, 6);
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        FhEngine base = FhCore.load().engine();
        String report = base.verify(gz, FhCore.OP_VERIFY, FhCore.C_GFF3);
        FhCore.Result converted = base.convert(FhCore.C_GFF3, plain, FhCore.C_METADATA_YAML);
        for (boolean convert : new boolean[] {false, true}) {
            String what = convert ? "convert, GFF3 directives" : "verify, GFF3 directives, gzip";
            byte[] input = convert ? plain : gz;
            long[] swept = sweepFree(what, input.length, 1 << 18, BAND, free -> {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                List<long[]> held = holdAllBut(core, free, what);
                String where = what + ", " + free + " bytes free";
                boolean result;
                try {
                    if (convert) {
                        sameResult(converted, engine.convert(FhCore.C_GFF3, input, FhCore.C_METADATA_YAML), where);
                    } else {
                        assertEquals(report, engine.verify(input, FhCore.OP_VERIFY, FhCore.C_GFF3), where);
                    }
                    result = true;
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + ": " + e.getMessage());
                    result = false;
                }
                assertTrue(!core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertEquals("valid", JSON.readTree(engine.verify(file)).get("outcome").asText(), where);
                return result;
            });
            System.out.println(what + ": first result with " + swept[0] + " bytes free (" + swept[1] + " range steps)");
        }
    }

    // ------------------------------------------- a YAML flow collection's check (Tools#336)

    /**
     * The extension-fields vector's record with {@code x-m:} a one-line flow list of 150,001
     * copies of {@code item} ({@code [1, 1, ...]}): past {@code yaml_nodes}, so rejected at the node
     * limit, as metadata or (with {@code fasta}) a FASTA header.
     */
    private static byte[] flowRecord(String item, boolean fasta) throws Exception {
        return flowRecordOf("[" + (item + ", ").repeat(150_000) + item + "]", fasta);
    }

    /** As {@link #flowRecord}, with {@code x-m:} the flow collection {@code collection}. */
    private static byte[] flowRecordOf(String collection, boolean fasta) throws Exception {
        String text = new String(extensionMetadata(0, 0), StandardCharsets.UTF_8) + "x-m: "
                + collection + "\n";
        if (!fasta) {
            return utf8(text);
        }
        StringBuilder out = new StringBuilder();
        for (String line : text.split("\n")) {
            out.append(";~").append(line).append('\n');
        }
        return utf8(out.append(">s\nACGT\n").toString());
    }

    @Test
    void aYamlFlowCollectionOf150001ItemsIsRangeOrTheResultNeverATrap() throws Exception {
        // Spec 017 T090 (Tools#336): the YAML reader checks an outermost flow collection against
        // PyYAML's reading whole before its first node is read, so the check's tables (tokens,
        // events, the scalars' text, the text as chars) grow with every item, past yaml_nodes
        // and past the read's room, which is charged by nodes up to that limit. They now grow
        // fallibly in the calls that arm room for their record checks. On main these trapped
        // ("memory allocation of 4194304 bytes failed") from about 16 MiB free (the windows were
        // several MiB wide). Every step is FH_E_RANGE or the result, and the instance stays
        // usable. Each step reads about 1 MB of YAML, so (CI time) the sweep takes 4 MiB steps
        // to the first result and 512 KiB steps around it, over a few shapes: the issue's list of
        // integers (combine), and shapes that outgrow the read's room, so that their steps reach
        // a failed fallible growth: one-item lists (combine) and (review of #339) scalars over
        // the emergency block's 4 KiB after (combine) and before (validate) items enough to take
        // most of memory in the check's tokens. The Node sweeps (api-memory-1, -9) cover every
        // shape and call at finer steps.
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] integers = flowRecord("1", false);
        byte[] lists = flowRecord("[1]", false);
        String strings = String.join(",", java.util.Collections.nCopies(4, "\"" + "a".repeat(100_000) + "\""));
        byte[] after = flowRecordOf("[" + "[],".repeat(177_000) + strings + "]", false);
        byte[] before = flowRecordOf("[" + strings + "," + "[],".repeat(177_000) + "[]]", false);
        byte[] tiny = fastaBody(1024);
        FhEngine base = FhCore.load().engine();
        record Shape(String what, long inputs, java.util.function.Function<FhEngine, Object> call) {}
        Shape[] shapes = {
            new Shape("combine, a flow list of 150,001 integers", integers.length + tiny.length,
                    e -> e.combine(FhCore.C_METADATA_YAML, integers, FhCore.C_FASTA, tiny)),
            new Shape("combine, a flow list of 150,001 one-item lists", lists.length + tiny.length,
                    e -> e.combine(FhCore.C_METADATA_YAML, lists, FhCore.C_FASTA, tiny)),
            new Shape("combine, long strings after 177,000 empty lists", after.length + tiny.length,
                    e -> e.combine(FhCore.C_METADATA_YAML, after, FhCore.C_FASTA, tiny)),
            new Shape("validate, long strings before 177,000 empty lists", before.length,
                    e -> e.verify(before, FhCore.OP_VALIDATE, FhCore.C_METADATA_YAML)),
        };
        for (Shape shape : shapes) {
            Object reference = shape.call().apply(base);
            String what = shape.what();
            long[] swept = sweepFree(what, shape.inputs(), 4L << 20, 1 << 19, BAND, free -> {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                List<long[]> held = holdAllBut(core, free, what);
                String where = what + ", " + free + " bytes free";
                boolean result;
                try {
                    Object got = shape.call().apply(engine);
                    if (reference instanceof FhCore.Result want) {
                        sameResult(want, (FhCore.Result) got, where);
                    } else {
                        assertEquals(reference, got, where);
                    }
                    result = true;
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + ": " + e.getMessage());
                    assertTrue(e.getMessage().contains("memory ran out") || e.getMessage().contains("cannot allocate"),
                            e.getMessage());
                    result = false;
                }
                assertTrue(!core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertEquals("valid", JSON.readTree(engine.verify(file)).get("outcome").asText(), where);
                return result;
            });
            System.out.println(what + ": first result with " + swept[0] + " bytes free (" + swept[1] + " range steps)");
        }
    }

    // ------------------------------------------------- the gzip decoder's memory (Tools#310)

    /** A call or stream that decodes gzip: what the host holds for it, its stream, its call. */
    private record GzipCall(String what, long inputs, java.util.function.Function<FhEngine, Object> make,
            java.util.function.BiFunction<FhEngine, Object, Object> call) {}

    private static List<GzipCall> gzipDecoderCalls() throws Exception {
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] gz = gzip(file, 6);
        byte[] parent = gzip(devParent("parent-genome.fhr.fasta"), 6);
        byte[] target = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
        java.util.function.Function<FhEngine, Object> none = e -> null;
        // The FHGFF3 header report (review of #329: it reserves no working room, and a gzip target
        // trapped at its decoder on main): a gzip target whose header is misplaced (its read, then
        // the check for a later gzip fault), and a plain target with a gzip genome whose framing
        // fails (the genome's read, then the same check over it).
        byte[] annotation = example("fhgff3/annotation.fhgff3.gff3");
        byte[] misplaced = gzip(concat(annotation, "#~funding: added after the features\n".getBytes(StandardCharsets.UTF_8)), 6);
        byte[] badGenome = gzip(concat(example("fhgff3/genome.fhr.fasta"),
                ";~funding: added after the sequence data\n".getBytes(StandardCharsets.UTF_8)), 6);
        return List.of(
                new GzipCall("strip", gz.length, none, (e, s) -> e.strip(gz, FhCore.C_AUTO)),
                new GzipCall("verify", gz.length, none, (e, s) -> e.verify(gz)),
                new GzipCall("validate", gz.length, none, (e, s) -> e.validate(gz, FhCore.C_AUTO)),
                new GzipCall("seqcol", gz.length, none, (e, s) -> e.seqcol(gz)),
                new GzipCall("vitalStats", gz.length, none, (e, s) -> e.vitalStats(gz)),
                new GzipCall("combine", file.length + gz.length, none,
                        (e, s) -> e.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, gz)),
                new GzipCall("convert", gz.length, none, (e, s) -> e.convert(FhCore.C_FASTA, gz, FhCore.C_METADATA_YAML)),
                new GzipCall("parent links", target.length + parent.length + 16, none,
                        (e, s) -> e.verifyParentLinks(target, List.of(FhParent.of("g", parent)))),
                new GzipCall("verify stream", gz.length, e -> e.stream(FhCore.OP_VERIFY, FhCore.C_AUTO),
                        (e, s) -> List.of(((FhStream) s).feed(gz), ((FhStream) s).finish())),
                new GzipCall("validate stream", gz.length, e -> e.stream(FhCore.OP_VALIDATE, FhCore.C_AUTO),
                        (e, s) -> List.of(((FhStream) s).feed(gz), ((FhStream) s).finish())),
                new GzipCall("strip stream", gz.length, e -> e.stripStream(FhCore.C_AUTO),
                        (e, s) -> List.of(((FhStripStream) s).feed(gz), ((FhStripStream) s).finish())),
                new GzipCall("seqcol stream", gz.length, e -> e.seqcolStream(),
                        (e, s) -> List.of(((FhSeqColStream) s).feed(gz), ((FhSeqColStream) s).finish())),
                new GzipCall("vitalStats stream", gz.length, e -> e.vitalStatsStream(),
                        (e, s) -> List.of(((FhVitalStatsStream) s).feed(gz), ((FhVitalStatsStream) s).finish())),
                new GzipCall("convert stream", gz.length, e -> e.convertStream(FhCore.C_FASTA, FhCore.C_METADATA_YAML),
                        (e, s) -> List.of(((FhConvertStream) s).feed(gz), ((FhConvertStream) s).finish())),
                new GzipCall("combine stream", gz.length, e -> e.combineStream(FhCore.C_FASTA, file, FhCore.C_FASTA),
                        (e, s) -> {
                            FhCombineStream c = (FhCombineStream) s;
                            return List.of(c.hash(gz), c.endHash(), c.write(gz), c.finish());
                        }),
                new GzipCall("header report", 16 + misplaced.length, none,
                        (e, s) -> e.headerReport("a.gff3.gz", misplaced)),
                new GzipCall("header report genome", 16 + annotation.length + 32 + badGenome.length, none,
                        (e, s) -> e.headerReport("a.gff3", annotation, FhCore.C_FASTA, "genome.fhr.fasta.gz", badGenome)));
    }

    /** A file under the repository's {@code examples/}. */
    private static byte[] example(String rel) throws java.io.IOException {
        return Files.readAllBytes(Path.of("../../../examples").resolve(rel));
    }

    /** A result as text, its binary parts by digest. */
    private static String canon(Object value) {
        if (value instanceof byte[] b) {
            try {
                return HexFormat.of().formatHex(MessageDigest.getInstance("SHA-256").digest(b));
            } catch (java.security.NoSuchAlgorithmException e) {
                throw new IllegalStateException(e);
            }
        }
        if (value instanceof FhCore.Result r) {
            return "Result(" + r.rc() + ", " + r.json() + ", " + canon(r.data()) + ")";
        }
        if (value instanceof List<?> l) {
            StringBuilder out = new StringBuilder("[");
            for (Object o : l) {
                out.append(canon(o)).append(", ");
            }
            return out.append(']').toString();
        }
        return String.valueOf(value);
    }

    /**
     * One run of {@code c} with all of the module's memory taken but its inputs and {@code free}
     * bytes: true for its result (equal to {@code want}), false for FH_E_RANGE; never a trap, and
     * the instance stays usable.
     */
    private static boolean gzipDecoderRun(GzipCall c, long free, String want) {
        FhCore core = RoomOracle.sweepCore();
        FhEngine engine = core.engine();
        Object state = c.make().apply(engine);
        List<long[]> held = leaveOnly(core, c.inputs() + free);
        boolean result;
        try {
            assertEquals(want, canon(c.call().apply(engine, state)), c.what() + ", " + free + " bytes free");
            result = true;
        } catch (FhException e) {
            assertFalse(core.poisoned(), c.what() + ", " + free + " bytes free: trapped (" + e.getMessage() + ")");
            assertEquals(4, e.code(), c.what() + ", " + free + " bytes free: " + e.getMessage());
            result = false;
        }
        for (long[] h : held) {
            core.call("fh_free", h[0], h[1]);
        }
        assertEquals(want, canon(c.call().apply(engine, c.make().apply(engine))), c.what() + ": usable after");
        return result;
    }

    /**
     * Tools#310: zlib-rs's inflater constructor asserts that its allocation succeeds, so making a
     * gzip decoder with memory nearly full trapped (FH_E_INTERNAL, the instance poisoned). Every
     * call and stream that decodes gzip, with all but its inputs and {@code free} bytes taken: 0
     * to 256 KiB in 4 KiB steps, 1 KiB steps across the call's own edge, and for the chunked
     * SeqCol (no working room before the decoder) 512-byte steps from 40 to 120 KiB: FH_E_RANGE or
     * the result, never a trap, and the instance usable after.
     */
    @Test
    void aGzipDecoderMadeWithMemoryNearlyFullIsRangeNeverATrap() throws Exception {
        for (GzipCall c : gzipDecoderCalls()) {
            String want;
            {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                want = canon(c.call().apply(engine, c.make().apply(engine)));
            }
            int[] seen = {0, 0};
            java.util.function.LongConsumer run = free -> seen[gzipDecoderRun(c, free, want) ? 1 : 0]++;
            for (long free = 0; free <= 256 << 10; free += 4096) {
                run.accept(free);
            }
            long lo = 0;
            long hi = 16 << 20;
            assertTrue(gzipDecoderRun(c, hi, want), c.what() + ": 16 MiB free");
            while (hi - lo > 1024) {
                long mid = (lo + hi) / 2048 * 1024;
                if (gzipDecoderRun(c, mid, want)) {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            for (long free = Math.max(0, hi - (8 << 10)); free <= hi + (4 << 10); free += 1024) {
                run.accept(free);
            }
            if (c.what().equals("seqcol stream")) {
                for (long free = 40 << 10; free <= 120 << 10; free += 512) {
                    run.accept(free);
                }
            }
            assertTrue(seen[0] > 0 && seen[1] > 0, c.what() + ": " + seen[0] + " range, " + seen[1] + " result");
            System.out.println("gzip decoder sweep, " + c.what() + ": edge " + hi + " bytes free, " + seen[0]
                    + " range, " + seen[1] + " result");
        }
    }

    @Test
    void theInflatersAllocationIsTheBlockTheEngineReserved() throws Exception {
        // Tools#310: the fault-injection build's fh_test_inflater is 1 when the layout zlib-rs asks
        // for is gzip::INFLATER_BYTES / INFLATER_ALIGN, so the allocator hands the reserved block
        // over and the request cannot fail. Interpreted: the compiled-factory cache is keyed by an
        // equal module, so a second parse of the fault module must not leave a factory in it.
        String fault = System.getProperty("fhcore.faultModule", "");
        need(!fault.isEmpty(), "set -Dfhcore.faultModule");
        FhCore core = new FhCore(Parser.parse(Path.of(fault)), false);
        assertEquals(1L, core.call("fh_test_inflater")[0]);
        assertFalse(core.poisoned());
    }

    // ----------------------------------------------------------------- migrate (0.12)

    /**
     * A migratable FHR FASTA: the corpus record combined with a one-record body of {@code size}
     * bytes of pseudo-random bases (its gzip about a quarter of its size), the checksum stamped.
     */
    static byte[] migratable(FhEngine engine, byte[] file, int size) {
        byte[] body = fastaBody(size);
        int x = 12345;
        byte[] bases = {'A', 'C', 'G', 'T'};
        for (int i = 3; i < size - 1; i++) {
            if (body[i] != '\n') {
                x = x * 1103515245 + 12345;
                body[i] = bases[x >>> 30];
            }
        }
        return engine.combine(FhCore.C_FASTA, file, FhCore.C_FASTA, body).data();
    }

    /** Migrate {@code data} through a migrate stream: pass 1 in {@code hash}-byte chunks, pass 2 in {@code write}. */
    private static FhCore.Result migrateStreamed(FhEngine engine, byte[] data, String options, int hash, int write,
            byte[] second) throws Exception {
        try (FhMigrateStream s = engine.migrateStream(FhCore.C_AUTO, options)) {
            for (byte[] part : piecesOf(data, hash)) {
                s.hash(part);
            }
            java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
            if (s.endHash()) {
                for (byte[] part : piecesOf(second, write)) {
                    s.write(part, 0, part.length, out::write);
                }
            }
            FhCore.Result r = s.finish();
            out.write(r.data());
            return new FhCore.Result(r.rc(), r.json(), out.toByteArray(), r.handle());
        }
    }

    @Test
    void migrateWholeChunkedAndTheLedger() throws Exception {
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        FhCore core = FhCore.load();
        try (FhEngine engine = core.engine()) {
            FhCore.Result r = engine.migrate(FhCore.C_FASTA, file, null);
            JsonNode doc = JSON.readTree(r.json());
            assertEquals("migrated", doc.get("status").asText());
            assertEquals("v1.0.0", doc.get("target").get("release").asText());
            assertEquals(doc.get("output_bytes").asLong(), r.data().length);
            assertEquals("unchanged", JSON.readTree(engine.migrate(r.data()).json()).get("status").asText());
            FhCore.Result check = engine.migrate(FhCore.C_AUTO, file, "{\"check_only\":true}");
            assertEquals("migrated", JSON.readTree(check.json()).get("status").asText());
            assertEquals(0, check.data().length);
            FhCore.Result needs = engine.migrate(FhCore.C_AUTO, file,
                    "{\"edits\":[{\"op\":\"remove\",\"path\":\"/taxon/uri\"}]}");
            assertEquals("needs-input", JSON.readTree(needs.json()).get("status").asText());
            assertEquals(0, needs.data().length);
            // A usage error: code 3, its code the reason, the M9.2 document.
            FhException e = assertThrows(FhException.class, () -> engine.migrate(FhCore.C_AUTO, file,
                    "{\"edits\":[{\"op\":\"remove\",\"path\":\"/nope\"}]}"));
            assertEquals(3, e.code());
            assertEquals("pointer-not-found", e.reason());
            JsonNode error = JSON.readTree(e.document());
            assertEquals("usage-error", error.get("status").asText());
            assertEquals("pointer-not-found", error.get("error").get("code").asText());
            e = assertThrows(FhException.class, () -> engine.migrate(42, file, null));
            assertEquals("bad-options", e.reason());
            assertEquals(3, assertThrows(FhException.class, () -> engine.migrate(FhCore.C_AUTO, file, "{")).code());
            // Other calls' failures have no document.
            assertNull(assertThrows(FhException.class, () -> engine.verify(file, 7, FhCore.C_AUTO)).document());

            // Chunked: the same document and output however the passes are split, plain or gzip.
            byte[] big = migratable(engine, file, 1 << 20);
            FhCore.Result reference = engine.migrate(big);
            for (byte[] data : new byte[][] {big, gzip(big, 6), gzipMembers(big, 65280)}) {
                FhCore.Result whole = engine.migrate(data);
                assertArrayEquals(reference.data(), whole.data());
                for (int[] sizes : new int[][] {{1 << 20, 1 << 20}, {4093, 65536}, {65536, 7}}) {
                    if (sizes[1] == 7 && data != big) {
                        continue;
                    }
                    FhCore.Result streamed = migrateStreamed(engine, data, null, sizes[0], sizes[1], data);
                    assertEquals(whole.json(), streamed.json());
                    assertArrayEquals(reference.data(), streamed.data());
                }
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                String json = engine.migrate(FhCore.C_AUTO, () -> new ByteArrayInputStream(data), out, null, 65536);
                assertEquals(whole.json(), json);
                assertArrayEquals(reference.data(), out.toByteArray());
            }
            // Pass 1 decides every status but migrated: no pass 2.
            try (FhMigrateStream s = engine.migrateStream(FhCore.C_AUTO, "{\"check_only\":true}")) {
                s.hash(big);
                assertFalse(s.endHash());
                assertEquals(-1, s.outputBytes());
                assertEquals("migrated", JSON.readTree(s.finish().json()).get("status").asText());
            }
            // A second pass that differs is refused (MIGRATE.input-changed), the output dropped.
            byte[] changed = big.clone();
            changed[changed.length - 2] = (byte) (changed[changed.length - 2] == 'A' ? 'C' : 'A');
            FhCore.Result refused = migrateStreamed(engine, big, null, 65536, 65536, changed);
            assertEquals("refused", JSON.readTree(refused.json()).get("status").asText());
            assertTrue(refused.json().contains("MIGRATE.input-changed"), refused.json());
            // Calls out of order are code 5 and finish the stream.
            try (FhMigrateStream s = engine.migrateStream(FhCore.C_AUTO, null)) {
                assertEquals(5, assertThrows(FhException.class, () -> s.write(file)).code());
                assertEquals(5, assertThrows(FhException.class, s::finish).code());
            }
            try (FhMigrateStream s = engine.migrateStream(FhCore.C_AUTO, null)) {
                s.hash(file);
                assertTrue(s.endHash());
                assertEquals(5, assertThrows(FhException.class, () -> s.hash(file)).code());
            }

            // The ledger: an entry merged, the same again no change, a conflict, a bad ledger.
            String entry = JSON.readTree(engine.migrate(FhCore.C_AUTO, file, "{\"label\":\"genome.fhr.fa\"}").json())
                    .get("ledger_entry").toString();
            String ledger = engine.ledgerMerge(null, entry);
            assertEquals("genome.fhr.fa", JSON.readTree(ledger).get("entries").get(0).get("file").asText());
            assertEquals(ledger, engine.ledgerMerge(ledger, entry));
            assertEquals(ledger, engine.ledgerMerge(ledger, null));
            String conflict = entry.replaceAll("\"new\":\"[^\"]*\"", "\"new\":\"" + "B".repeat(42) + "A=\"");
            assertEquals("ledger-conflict", assertThrows(FhException.class, () -> engine.ledgerMerge(ledger, conflict)).reason());
            assertEquals("bad-ledger", assertThrows(FhException.class, () -> engine.ledgerMerge("{", null)).reason());
            assertEquals(3, assertThrows(FhException.class, () -> engine.ledgerMerge(ledger, "{\"file\":\"x\"}")).code());
        }
        assertFalse(core.poisoned());
    }

    @Test
    void engineOptionsWithAKeyGivenTwiceOrOverTheLimitsAreRefused() throws Exception {
        // Spec 021 F3: read by the engine's reader, as every other options document.
        FhCore core = FhCore.load();
        for (String text : List.of("{\"limits\":{\"header_bytes\":1000,\"header_bytes\":2000}}",
                "{\"profile\":\"python\",\"profile\":\"family-1\"}")) {
            FhException e = assertThrows(FhException.class, () -> core.engine(text), text);
            assertEquals(3, e.code(), text);
            assertTrue(e.getMessage().contains("Duplicate JSON object key"), e.getMessage());
        }
        FhException big = assertThrows(FhException.class,
                () -> core.engine("{\"profile\":\"family-1\"" + " ".repeat(1 << 26) + "}"));
        assertEquals(3, big.code());
        assertTrue(big.getMessage().contains("over the metadata_bytes limit"), big.getMessage());
        FhException many = assertThrows(FhException.class,
                () -> core.engine("{\"draft_lanes\":[" + "\"\",".repeat(200_000) + "\"\"]}"));
        assertEquals(3, many.code());
        assertTrue(many.getMessage().contains("over a limit"), many.getMessage());
        FhException scalar = assertThrows(FhException.class,
                () -> core.engine("{\"profile\":\"" + "x".repeat((1 << 20) + 1) + "\"}"));
        assertEquals(3, scalar.code());
        assertTrue(scalar.getMessage().contains("over a limit"), scalar.getMessage());
        core.engine(" {\"limits\":{\"header_bytes\":1000}}\n").close();
        assertFalse(core.poisoned());
    }

    @Test
    void aChunkedMigrateAcrossThePointWhereMemoryRunsOutIsRangeOrItsResultNeverATrap() throws Exception {
        // As the JS host's sweep (api.test.js, memory-10): free memory beside the engine (and a
        // migrate stream made before) swept upward until the chunked migrate gives its result,
        // then finer: every step is FH_E_RANGE (from whichever call ran out: making the stream,
        // pass 1, its end, pass 2 or the finish) or the reference document and output byte for
        // byte, never a trap; past the first result plus BAND, always the result. Each hash and
        // write call reserves its working room first; pass 1 of a gzip input holds two decoders
        // and the restamp at once. A call that runs out finishes only its stream, the stream made
        // before is unharmed and the instance stays usable. No exact edge (BAND, Tools#371).
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] big = migratable(FhCore.load().engine(), file, 1 << 20);
        java.util.Set<String> ranOut = new java.util.TreeSet<>();
        java.util.Set<String> hashAbove = new java.util.TreeSet<>();
        Object[][] cases = {
            {"plain", big},
            {"gzip (two decoders and the restamp in pass 1)", gzip(big, 9)},
        };
        for (Object[] c : cases) {
            String what = (String) c[0];
            byte[] data = (byte[]) c[1];
            FhCore.Result reference = FhCore.load().engine().migrate(data);
            // Review of P12 (M3): coarse steps of 4 MiB, so that the fine pass runs from 0 bytes
            // free (the fit is within 4 MiB) and visits the first edge, where pass 1 itself runs
            // out, not only the ones above a coarse step.
            long[] swept = sweepFree(what, 0, 4L << 20, 1 << 16, BAND, free -> {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                FhMigrateStream before = engine.migrateStream(FhCore.C_AUTO, null);
                List<long[]> held = holdAllBut(core, free, what);
                String where = what + ", " + free + " bytes free";
                String phase = "new";
                boolean result;
                FhMigrateStream s = null;
                try {
                    s = engine.migrateStream(FhCore.C_AUTO, null);
                    java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                    phase = "hash";
                    for (byte[] part : piecesOf(data, 65536)) {
                        s.hash(part);
                    }
                    phase = "endHash";
                    assertTrue(s.endHash(), where);
                    phase = "write";
                    for (byte[] part : piecesOf(data, 65536)) {
                        s.write(part, 0, part.length, out::write);
                    }
                    phase = "finish";
                    FhCore.Result r = s.finish();
                    out.write(r.data());
                    assertEquals(reference.json(), r.json(), where);
                    assertArrayEquals(reference.data(), out.toByteArray(), where);
                    result = true;
                } catch (FhException e) {
                    assertEquals(4, e.code(), where + " (" + phase + "): " + e.getMessage());
                    assertTrue(e.getMessage().contains("memory ran out") || e.getMessage().contains("cannot allocate")
                            || e.getMessage().contains("does not fit"), e.getMessage());
                    if (!e.getMessage().contains("cannot allocate")) {
                        ranOut.add(phase);
                        if (phase.equals("hash") && free > 0) {
                            hashAbove.add(what);
                        }
                        if (s != null) {
                            assertEquals(5, assertThrows(FhException.class, s::finish).code(), where);
                        }
                    }
                    result = false;
                } finally {
                    if (s != null) {
                        s.close();
                    }
                }
                assertFalse(core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                // The stream made before, and the instance, still work.
                before.hash(file);
                assertTrue(before.endHash(), where);
                before.write(file);
                assertEquals("migrated", readJson(before.finish().json()).get("status").asText(), where);
                before.close();
                assertEquals("valid", readJson(engine.verify(file)).get("outcome").asText(), where);
                return result;
            });
            System.out.println("migrate stream " + what + ": first result with " + swept[0] + " bytes free ("
                    + swept[1] + " range steps); ran out in " + ranOut);
        }
        // The module itself ran out in both passes, each call's working room reserved first.
        assertTrue(ranOut.contains("hash"), ranOut.toString());
        assertTrue(ranOut.contains("write"), ranOut.toString());
        // Pass 1 ran out with memory free, above the first step, in each case: the sweep
        // reached that edge rather than starting past it.
        assertEquals(java.util.Set.of("plain", "gzip (two decoders and the restamp in pass 1)"), hashAbove);
    }

    @Test
    void migratesOptionsLedgersAndEntriesAcrossThePointWhereMemoryRunsOutAreRangeOrTheResult() throws Exception {
        // Review of P12 (H1), as the JS host's memory-11 sweep but smaller (each Chicory step
        // holds the rest of its 2 GiB): a long label and a large operation for fh_migrate_bytes,
        // a ledger option for fh_migrate_stream_new, a large ledger and a large entry for
        // fh_migrate_ledger_merge. Each call reserves room in proportion to its options, ledger
        // and entry before it parses them: every step is FH_E_RANGE or the reference outcome
        // (the result, or the usage error with its reason), never a trap, and the instance stays
        // usable.
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        int k256 = 1 << 18;
        java.util.function.IntFunction<String> b64 = i -> {
            try {
                return java.util.Base64.getEncoder().encodeToString(java.security.MessageDigest.getInstance("SHA-256")
                        .digest(("v" + i).getBytes(StandardCharsets.UTF_8)));
            } catch (java.security.NoSuchAlgorithmException e) {
                throw new IllegalStateException(e);
            }
        };
        StringBuilder entries = new StringBuilder();
        for (int i = 0; i < 1500; i++) {
            entries.append(i == 0 ? "" : ",").append("{\"file\":\"f").append(i).append(".fa\",\"header_type\":\"FHR\",")
                    .append("\"old\":\"").append(b64.apply(2 * i)).append("\",\"new\":\"").append(b64.apply(2 * i + 1))
                    .append("\"}");
        }
        String ledger = "{\"ledger_version\":\"1.0\",\"entries\":[" + entries + "]}";
        String label = "{\"label\":\"" + "x".repeat(k256) + "\"}";
        String ops = "{\"operations\":[{\"op\":\"add\",\"path\":\"/x\",\"value\":\"" + "a".repeat(k256) + "\"}]}";
        String pointer = "{\"edits\":[{\"op\":\"remove\",\"path\":\"/" + "a".repeat(k256) + "\"}]}";
        String ledgerOption = "{\"ledger\":[{\"source\":\"l.json\",\"document\":" + JSON.writeValueAsString(ledger) + "}]}";
        String entry = "{\"file\":\"" + "f".repeat(k256) + "\",\"header_type\":\"FHR\",\"old\":\"" + b64.apply(0)
                + "\",\"new\":\"" + b64.apply(1) + "\"}";
        interface Call {
            Object run(FhEngine e) throws Exception;
        }
        Call streamed = e -> {
            try (FhMigrateStream s = e.migrateStream(FhCore.C_AUTO, ledgerOption)) {
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                s.hash(file);
                if (s.endHash()) {
                    s.write(file, 0, file.length, out::write);
                }
                FhCore.Result r = s.finish();
                out.write(r.data());
                return List.of(r.json(), java.util.HexFormat.of().formatHex(out.toByteArray()));
            }
        };
        // Review of P12, round 2 (M1): a ledger's source name is held once per ledger, not per
        // entry (a long name over many entries trapped).
        String longSource = "{\"ledger\":[{\"source\":\"" + "s".repeat(4000) + "\",\"document\":"
                + JSON.writeValueAsString(ledger) + "}]}";
        StringBuilder many = new StringBuilder("{\"ledger\":[");
        for (int k = 0; k < 10; k++) {
            StringBuilder es = new StringBuilder();
            for (int i = 0; i < 100; i++) {
                es.append(i == 0 ? "" : ",").append("{\"file\":\"f").append(i).append(".fa\",\"header_type\":\"FHR\",")
                        .append("\"old\":\"").append(b64.apply(100000 + 1000 * k + 2 * i)).append("\",\"new\":\"")
                        .append(b64.apply(100000 + 1000 * k + 2 * i + 1)).append("\"}");
            }
            many.append(k == 0 ? "" : ",").append("{\"source\":\"").append("s".repeat(20000)).append(k)
                    .append(".json\",\"document\":")
                    .append(JSON.writeValueAsString("{\"ledger_version\":\"1.0\",\"entries\":[" + es + "]}"))
                    .append("}");
        }
        String manyLedgers = many.append("]}").toString();
        Call streamedMany = e -> {
            try (FhMigrateStream s = e.migrateStream(FhCore.C_AUTO, manyLedgers)) {
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                s.hash(file);
                if (s.endHash()) {
                    s.write(file, 0, file.length, out::write);
                }
                FhCore.Result r = s.finish();
                out.write(r.data());
                return List.of(r.json(), java.util.HexFormat.of().formatHex(out.toByteArray()));
            }
        };
        Object[][] cases = {
            {"fh_migrate_bytes, a ledger of 1,500 entries named by 4,000 bytes",
                (Call) e -> whole(e.migrate(FhCore.C_AUTO, file, longSource))},
            {"fh_migrate_stream_new, 10 ledgers of 100 entries, each named by 20,000 bytes", streamedMany},
            {"fh_migrate_bytes, a 256 KiB label", (Call) e -> whole(e.migrate(FhCore.C_AUTO, file, label))},
            {"fh_migrate_bytes, an operation adding 256 KiB", (Call) e -> whole(e.migrate(FhCore.C_AUTO, file, ops))},
            {"fh_migrate_bytes, a usage error at a 256 KiB pointer", (Call) e -> whole(e.migrate(FhCore.C_AUTO, file, pointer))},
            {"fh_migrate_stream_new, a ledger option of 1,500 entries", streamed},
            {"fh_migrate_ledger_merge, a ledger of 1,500 entries", (Call) e -> e.ledgerMerge(ledger, null)},
            {"fh_migrate_ledger_merge, an entry with a 256 KiB file", (Call) e -> e.ledgerMerge(null, entry)},
        };
        for (Object[] c : cases) {
            String what = (String) c[0];
            Call call = (Call) c[1];
            Call outcome = e -> {
                try {
                    return call.run(e);
                } catch (FhException x) {
                    if (x.code() == 4 || x.code() == 9) {
                        throw x;
                    }
                    return List.of(x.code(), String.valueOf(x.reason()));
                }
            };
            Object reference = outcome.run(FhCore.load().engine());
            // Coarse steps of 8 MiB, so the fine pass (256 KiB) runs from 0 for a fit within
            // 8 MiB: every edge below the first result is visited (review of P12, round 2).
            long[] swept = sweepFree(what, 0, 8L << 20, 1 << 18, BAND, free -> {
                FhCore core = RoomOracle.sweepCore();
                FhEngine engine = core.engine();
                List<long[]> held = holdAllBut(core, free, what);
                String where = what + ", " + free + " bytes free";
                Object r = null;
                try {
                    r = outcome.run(engine);
                } catch (FhException x) {
                    assertEquals(4, x.code(), where + ": " + x.getMessage());
                }
                assertFalse(core.poisoned(), where);
                for (long[] h : held) {
                    core.call("fh_free", h[0], h[1]);
                }
                assertEquals("valid", readJson(engine.verify(file)).get("outcome").asText(), where);
                if (r == null) {
                    return false;
                }
                assertEquals(reference, r, where);
                return true;
            });
            System.out.println(what + ": first result with " + swept[0] + " bytes free (" + swept[1] + " range steps)");
        }
    }

    private static List<String> whole(FhCore.Result r) {
        return List.of(r.json(), java.util.HexFormat.of().formatHex(r.data()));
    }

    @Test
    void aMigrateStreamsLaterCallsHeldAfterTheStreamIsMadeAreRangeOrTheResult() throws Exception {
        // Review of P12, round 3, as the JS host's memory-11: a stream's later calls reserve
        // room for the operations they copy, sized from the parsed options. A ledger document
        // whose delimiters are escaped (backslash-u002c, ...) in the options text (Java passes the text
        // raw) once cancelled that room, and hash trapped at 2 to 3 MiB free. Memory is taken
        // after the stream is made (and after pass 1's hash) with leaveOnly: holdAllBut counts
        // only memory not yet grown and would test nothing here.
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        String old = java.util.Base64.getEncoder().encodeToString(
                java.security.MessageDigest.getInstance("SHA-256").digest("a".getBytes(StandardCharsets.UTF_8)));
        String neu = java.util.Base64.getEncoder().encodeToString(
                java.security.MessageDigest.getInstance("SHA-256").digest("b".getBytes(StandardCharsets.UTF_8)));
        String document = "{\"ledger_version\":\"1.0\",\"entries\":[{\"file\":\"" + ",".repeat(19010)
                + "\",\"header_type\":\"FHR\",\"old\":\"" + old + "\",\"new\":\"" + neu + "\"}]}";
        StringBuilder escaped = new StringBuilder();
        for (char c : JSON.writeValueAsString(document).toCharArray()) {
            if (c == ',' || c == ':' || c == '{' || c == '[') {
                escaped.append(String.format("\\u%04x", (int) c));
            } else {
                escaped.append(c);
            }
        }
        String options = "{\"operations\":[{\"op\":\"add\",\"path\":\"/x\",\"value\":["
                + "0,".repeat(18999) + "0]}],\"ledger\":[{\"source\":\"l.json\",\"document\":" + escaped + "}]}";
        // Review of P12, round 4: a number keeps its source text, which later calls copy
        // ("1." and 900,000 zeros is 900 KB; its canonical text "1.0"), and the room once
        // counted only the canonical text.
        String zeros = "0".repeat(900000);
        String[][] cases = {
            {"19,000 items added, a ledger of 19,010 escaped commas", options},
            {"an operation adding 1. and 900,000 zeros",
                "{\"operations\":[{\"op\":\"add\",\"path\":\"/x\",\"value\":1." + zeros + "}]}"},
            {"an operation adding 1e, 900,000 zeros and 1",
                "{\"operations\":[{\"op\":\"add\",\"path\":\"/x\",\"value\":1e" + zeros + "1}]}"},
            {"an edit setting 1. and 900,000 zeros",
                "{\"edits\":[{\"op\":\"set\",\"path\":\"/x\",\"value\":1." + zeros + "}]}"},
        };
        for (String[] c : cases) {
            String what = c[0];
            String opts = c[1];
            String reference;
            byte[] referenceOut;
            try (FhMigrateStream s = FhCore.load().engine().migrateStream(FhCore.C_AUTO, opts)) {
                java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                s.hash(file);
                if (s.endHash()) {
                    s.write(file, 0, file.length, out::write);
                }
                FhCore.Result r = s.finish();
                out.write(r.data());
                reference = r.json();
                referenceOut = out.toByteArray();
            }
            for (String from : new String[] {"new", "hash"}) {
                long fits = Long.MAX_VALUE;
                int range = 0;
                // 256 KiB steps to 6 MiB (the old trap was at 2 to 3 MiB), then 1 MiB steps up to the
                // first result (the engine's own room to check the 19,000-item record puts it near
                // 25 MiB) and 1 MiB past it.
                for (long free = 0; free <= (fits == Long.MAX_VALUE ? 64L << 20 : Math.max(fits + (1 << 20), 6L << 20));
                        free += free < (6L << 20) ? 1 << 18 : 1 << 20) {
                    FhCore core = RoomOracle.sweepCore();
                    FhEngine engine = core.engine();
                    FhMigrateStream s = engine.migrateStream(FhCore.C_AUTO, opts);
                    if (from.equals("hash")) {
                        s.hash(file);
                    }
                    List<long[]> held = leaveOnly(core, file.length + free);
                    String where = what + ", held after " + from + ", " + free + " bytes free";
                    boolean result = false;
                    try {
                        java.io.ByteArrayOutputStream out = new java.io.ByteArrayOutputStream();
                        if (from.equals("new")) {
                            s.hash(file);
                        }
                        if (s.endHash()) {
                            s.write(file, 0, file.length, out::write);
                        }
                        FhCore.Result r = s.finish();
                        out.write(r.data());
                        assertEquals(reference, r.json(), where);
                        assertArrayEquals(referenceOut, out.toByteArray(), where);
                        result = true;
                    } catch (FhException e) {
                        assertEquals(4, e.code(), where + ": " + e.getMessage());
                    }
                    assertFalse(core.poisoned(), where);
                    for (long[] h : held) {
                        core.call("fh_free", h[0], h[1]);
                    }
                    s.close();
                    assertEquals("valid", readJson(engine.verify(file)).get("outcome").asText(), where);
                    if (result) {
                        fits = Math.min(fits, free);
                    } else {
                        assertTrue(fits == Long.MAX_VALUE || free <= fits + BAND, where + ": FH_E_RANGE past " + fits);
                        range++;
                    }
                }
                assertTrue(fits != Long.MAX_VALUE && range > 0, what + ", " + from + ": fits " + fits + ", range " + range);
                System.out.println(what + ", held after " + from + ": first result with " + fits
                        + " bytes free beside the chunk (" + range + " range steps)");
            }
        }
    }

    /** The oracle sees an infallible block outside its room, and the probe traps there. */
    @Test
    void theRoomOracleReportsAnOverrunAndItsProbeTrapsThere() throws Exception {
        Assumptions.assumeTrue(RoomOracle.ON, "set -Dfhcore.oracleModule");
        FhCore core = RoomOracle.core();
        core.raw("fh_test_room_overrun", 1000);
        assertEquals(List.of(), RoomOracle.violations(core));
        core.raw("fh_test_room_overrun", 100_000);
        List<JsonNode> found = RoomOracle.violations(core);
        assertEquals(1, found.size());
        assertEquals("fh_test_room_overrun", found.get(0).get("export").asText());
        RoomOracle.probe(core, 0);
        FhException e = assertThrows(FhException.class, () -> core.raw("fh_test_room_overrun", 200_000));
        assertTrue(core.poisoned(), e.getMessage());
        assertArrayEquals(new String[] {"fh_test_room_overrun", "begin the call"}, RoomOracle.refusedIn(e.getMessage()));
    }

    /**
     * A call that finds memory full is refused before it touches anything (specs/021 T088, T042):
     * {@code FH_E_RANGE}, its handle usable, and the same call gives its result once memory is free. Every export is covered
     * under Node; here, those whose arguments need no copy into the full memory.
     */
    @Test
    void aCallWithMemoryFullIsRefusedAndWorksLater() throws Exception {
        Assumptions.assumeTrue(RoomOracle.ON, "set -Dfhcore.oracleModule");
        byte[] file = corpus("valid/fasta-lf.fhr.fasta");
        byte[] none = {};
        String[] exports = {"fh_engine_info", "fh_stream_new", "fh_stream_finish", "fh_vital_stats_stream_new",
            "fh_migrate_stream_hash_end"};
        for (String export : exports) {
            FhCore core = RoomOracle.sweepCore();
            int engine = core.raw("fh_engine_new", (Object) "{}".getBytes(StandardCharsets.UTF_8)).handle();
            Object[] args = {engine};
            if (export.equals("fh_stream_new")) {
                args = new Object[] {engine, FhCore.OP_VERIFY, FhCore.C_FASTA};
            } else if (export.equals("fh_stream_finish")) {
                int stream = core.raw("fh_stream_new", engine, FhCore.OP_VERIFY, FhCore.C_FASTA).handle();
                assertEquals(0, core.raw("fh_stream_feed", stream, file).rc());
                args = new Object[] {stream};
            } else if (export.equals("fh_migrate_stream_hash_end")) {
                int stream = core.raw("fh_migrate_stream_new", engine, FhCore.C_FASTA, none).handle();
                assertEquals(0, core.raw("fh_migrate_stream_hash", stream, file).rc());
                args = new Object[] {stream};
            }
            RoomOracle.violations(core);
            List<long[]> held = leaveOnly(core, 0);
            FhCore.Result refused = core.raw(export, args);
            assertEquals(4, refused.rc(), export + ": " + refused.json());
            assertTrue(refused.json().contains("memory ran out before the call began"), refused.json());
            assertFalse(core.poisoned(), export);
            for (long[] h : held) {
                core.call("fh_free", h[0], h[1]);
            }
            FhCore.Result later = core.raw(export, args);
            assertEquals(0, later.rc(), export + ": " + later.json());
        }
    }
}
