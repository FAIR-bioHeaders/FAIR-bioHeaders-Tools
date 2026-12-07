// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

import io.github.fairbioheaders.core.FhCore;
import io.github.fairbioheaders.core.FhEngine;
import java.nio.file.Files;
import java.nio.file.Path;

/**
 * Smoke test of the built jar (a single-file program, Java 17+):
 *
 * <pre>
 * java -cp fair-bioheaders-core-wasm-V.jar:CHICORY_CLASSPATH packaging/Smoke.java X.Y.Z valid.fhr.fasta
 * </pre>
 *
 * <p>Loads the jar's precompiled module ({@code FhCore.load()}) and the interpreter, checks the
 * engine version, verifies a valid checksum-stamped file with both, and checks the licence files.
 */
public final class Smoke {
    public static void main(String[] args) throws Exception {
        String version = args[0];
        byte[] file = Files.readAllBytes(Path.of(args[1]));
        String first = null;
        for (FhCore core : new FhCore[] {FhCore.load(), FhCore.loadInterpreted()}) {
            try (FhEngine engine = core.engine()) {
                String info = engine.info();
                check(info.contains("\"engine_version\":\"" + version + "\""), "engine version: " + info);
                String report = engine.verify(file);
                check(report.contains("\"outcome\":\"valid\"") && report.contains("\"matches\":true"), report);
                check(first == null || first.equals(report), "the interpreter disagrees");
                first = report;
            }
        }
        for (String name : new String[] {"LICENSE", "THIRD-PARTY-LICENSES.yaml",
                "THIRD-PARTY-LICENSES-SUPPLEMENT.json", "CPYTHON-3.13.16-LICENSE.txt"}) {
            check(FhCore.class.getClassLoader().getResource("META-INF/" + name) != null, "no META-INF/" + name);
        }
        System.out.println("fair-bioheaders-core-wasm: engine " + version + ", " + args[1] + " valid (precompiled and interpreted)");
    }

    private static void check(boolean ok, String message) {
        if (!ok) {
            throw new AssertionError(message);
        }
    }
}
