// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertThrows;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.dylibso.chicory.wasm.Parser;
import com.fasterxml.jackson.databind.JsonNode;
import com.fasterxml.jackson.databind.ObjectMapper;
import java.io.ByteArrayInputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.nio.file.Path;
import org.junit.jupiter.api.Assumptions;
import org.junit.jupiter.api.Test;

/** The JVM host's API (specs/017-wasm-core): calls, handles, failures and traps. */
class FhCoreTest {
    private static final ObjectMapper JSON = new ObjectMapper();

    private static byte[] corpus(String rel) throws Exception {
        String spec = System.getenv("FH_SPEC_34BBE21A");
        Assumptions.assumeTrue(spec != null, "set FH_SPEC_34BBE21A");
        return Files.readAllBytes(Path.of(spec, "conformance", rel));
    }

    @Test
    void infoVerifyValidateAndStream() throws Exception {
        FhCore core = FhCore.load();
        try (FhEngine engine = core.engine()) {
            JsonNode info = JSON.readTree(engine.info());
            assertEquals("0.1", info.get("wasm_interface").asText());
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
        engine.close();
        engine.close();
    }

    @Test
    void aTrapIsInternalAndPoisonsTheInstance() throws Exception {
        String fault = System.getProperty("fhcore.faultModule", "");
        Assumptions.assumeFalse(fault.isEmpty(), "set -Dfhcore.faultModule");
        FhCore core = new FhCore(Parser.parse(Path.of(fault)), true);
        FhEngine engine = core.engine();
        FhException e = assertThrows(FhException.class, () -> core.raw("fh_test_panic", engine.handle()));
        assertEquals(9, e.code());
        assertTrue(e.getMessage().contains("fault-injection: deliberate engine panic"), e.getMessage());
        assertTrue(core.poisoned());
        assertEquals(5, assertThrows(FhException.class, engine::info).code());
    }
}
