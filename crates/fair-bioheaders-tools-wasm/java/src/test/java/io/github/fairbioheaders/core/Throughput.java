// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.nio.file.Files;
import java.nio.file.Path;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.Locale;

/**
 * Cold start and warm verify throughput of the JVM host (research R6, R10). Not a test: run it
 * in a fresh JVM so that "cold" means the first use of the module in the process.
 *
 * <pre>
 * java -cp target/classes:target/test-classes:$(cat target/cp.txt) \
 *     io.github.fairbioheaders.core.Throughput FILE [precompiled|compiled|interpreted] [RUNS] [BYTES]
 * </pre>
 *
 * <p>{@code FILE} is verified whole ({@code verify_bytes}, {@code FH_C_AUTO}) {@code RUNS} times
 * (default 5); {@code BYTES} limits it to its first bytes (the interpreter is slow). Prints one
 * JSON line: the Java version, the mode, the cold phases in milliseconds (parsing {@code
 * fhcore.wasm}, which {@code precompiled} does not need; building the instance, which for {@code
 * precompiled} loads the jar's translated classes and for {@code compiled} translates the module
 * to JVM bytecode; the engine; the first call on a small input), each run's MiB/s and the median
 * of the runs after the first (warm). {@code precompiled} is {@link FhCore#load()}.
 */
public final class Throughput {
    private Throughput() {}

    public static void main(String[] args) throws Exception {
        long start = System.nanoTime();
        if (args.length < 1) {
            System.err.println("usage: Throughput FILE [precompiled|compiled|interpreted] [RUNS] [BYTES]");
            System.exit(2);
        }
        Path file = Path.of(args[0]);
        String mode = args.length > 1 ? args[1] : "precompiled";
        int runs = args.length > 2 ? Integer.parseInt(args[2]) : 5;
        byte[] data = Files.readAllBytes(file);
        if (args.length > 3) {
            data = Arrays.copyOf(data, (int) Math.min(data.length, Long.parseLong(args[3])));
        }
        byte[] small = Arrays.copyOf(data, Math.min(data.length, 4096));

        long t0 = System.nanoTime();
        // precompiled reads the jar's translated module, the others parse fhcore.wasm.
        if (!mode.equals("precompiled")) {
            FhCore.bundledModule();
        }
        long t1 = System.nanoTime();
        FhCore core = switch (mode) {
            case "precompiled" -> FhCore.load();
            case "compiled" -> new FhCore(FhCore.bundledModule(), true);
            case "interpreted" -> FhCore.loadInterpreted();
            default -> throw new IllegalArgumentException("mode: precompiled, compiled or interpreted, not " + mode);
        };
        long t2 = System.nanoTime();
        List<Double> rates = new ArrayList<>();
        long t3;
        long t4;
        try (FhEngine engine = core.engine()) {
            t3 = System.nanoTime();
            engine.verify(small);
            t4 = System.nanoTime();
            for (int i = 0; i < runs; i++) {
                long a = System.nanoTime();
                String report = engine.verify(data);
                long b = System.nanoTime();
                if (!report.contains("\"checksum\":{")) {
                    throw new IllegalStateException("no checksum in the report: " + report.substring(0, Math.min(300, report.length())));
                }
                rates.add(data.length / 1048576.0 / ((b - a) / 1e9));
            }
        }
        double[] warm = rates.stream().skip(1).mapToDouble(Double::doubleValue).sorted().toArray();
        double median = warm.length == 0 ? Double.NaN
                : warm.length % 2 == 1 ? warm[warm.length / 2]
                : (warm[warm.length / 2 - 1] + warm[warm.length / 2]) / 2;
        StringBuilder r = new StringBuilder();
        for (int i = 0; i < rates.size(); i++) {
            r.append(i == 0 ? "" : ",").append(String.format(Locale.ROOT, "%.1f", rates.get(i)));
        }
        System.out.printf(Locale.ROOT,
                "{\"java\":\"%s\",\"vm\":\"%s\",\"mode\":\"%s\",\"bytes\":%d,"
                        + "\"cold_ms\":{\"jvm_to_main\":%d,\"read_file\":%.0f,\"parse\":%.0f,\"instance\":%.0f,\"engine\":%.0f,\"first_call\":%.0f,\"load_to_first_result\":%.0f},"
                        + "\"runs_mib_s\":[%s],\"warm_median_mib_s\":%.1f}%n",
                System.getProperty("java.version"), System.getProperty("java.vm.name"), mode, data.length,
                java.lang.management.ManagementFactory.getRuntimeMXBean().getUptime()
                        - (System.nanoTime() - start) / 1_000_000,
                (t0 - start) / 1e6, (t1 - t0) / 1e6, (t2 - t1) / 1e6, (t3 - t2) / 1e6, (t4 - t3) / 1e6,
                (t4 - t0) / 1e6, r, median);
    }
}
