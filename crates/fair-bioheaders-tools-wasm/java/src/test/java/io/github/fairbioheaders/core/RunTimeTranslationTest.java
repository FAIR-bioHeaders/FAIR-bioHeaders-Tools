// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import static org.junit.jupiter.api.Assertions.assertEquals;
import static org.junit.jupiter.api.Assertions.assertFalse;
import static org.junit.jupiter.api.Assertions.assertNotEquals;
import static org.junit.jupiter.api.Assertions.assertNotNull;
import static org.junit.jupiter.api.Assertions.assertNotSame;
import static org.junit.jupiter.api.Assertions.assertNull;
import static org.junit.jupiter.api.Assertions.assertTrue;

import com.dylibso.chicory.wasm.Parser;
import com.dylibso.chicory.wasm.WasmModule;
import com.dylibso.chicory.wasm.types.CodeSection;
import com.dylibso.chicory.wasm.types.ExportSection;
import com.dylibso.chicory.wasm.types.FunctionSection;
import com.dylibso.chicory.wasm.types.MemorySection;
import com.dylibso.chicory.wasm.types.TypeSection;
import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.lang.ref.WeakReference;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;
import java.util.concurrent.Future;
import java.util.concurrent.TimeUnit;
import org.junit.jupiter.api.Assumptions;
import org.junit.jupiter.api.Test;

/**
 * {@code new FhCore(module, true)}: the module translated to JVM classes at run time (Tools#338).
 * Chicory's machine factory accepts only the module object it was compiled for, so a cache
 * keyed by module equality handed one parse's factory to another, equal parse, which failed.
 */
class RunTimeTranslationTest {
    private static final byte[] FASTA = ">s1 a sequence\nACGTACGTAC\nGT\n".getBytes(StandardCharsets.US_ASCII);

    private static byte[] bundledBytes() throws Exception {
        try (InputStream in = FhCore.class.getResourceAsStream("fhcore.wasm")) {
            FhCoreTest.need(in != null, "fhcore.wasm on the class path");
            return in.readAllBytes();
        }
    }

    // The interface-version module of FhCoreTest: every export the host looks up, nothing else.
    private static byte[] tiny() {
        return FhCoreTest.versionModule(FhCore.WASM_INTERFACE_MAJOR, FhCore.WASM_INTERFACE_MINOR);
    }

    private static byte[] withCustomSection(byte[] module, String name, String payload) {
        ByteArrayOutputStream body = new ByteArrayOutputStream();
        byte[] n = name.getBytes(StandardCharsets.UTF_8);
        body.write(n.length);
        body.writeBytes(n);
        body.writeBytes(payload.getBytes(StandardCharsets.UTF_8));
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        out.writeBytes(module);
        FhCoreTest.section(out, 0, body.toByteArray());
        return out.toByteArray();
    }

    private static WasmModule parse(byte[] bytes) {
        return Parser.parse(new ByteArrayInputStream(bytes));
    }

    @Test
    void twoParsesOfTheBundledBytesEachRunCompiled() throws Exception {
        byte[] bytes = bundledBytes();
        WasmModule first = parse(bytes);
        WasmModule second = parse(bytes);
        assertNotSame(first, second);
        assertEquals(first, second, "Chicory's modules compare by structure");
        String info;
        String verified;
        try (FhEngine engine = FhCore.load().engine()) {
            info = engine.info();
            verified = engine.verify(FASTA);
        }
        for (WasmModule m : List.of(first, second, first)) {
            FhCore core = new FhCore(m, true);
            try (FhEngine engine = core.engine()) {
                assertEquals(info, engine.info());
                assertEquals(verified, engine.verify(FASTA));
            }
            assertFalse(core.poisoned());
        }
    }

    @Test
    void theBundledModuleIsTranslatedOnceAndKept() throws Exception {
        FhCore first = new FhCore(FhCore.bundledModule(), true);
        assertFalse(first.poisoned());
        first = null;
        for (int i = 0; i < 3; i++) {
            System.gc();
        }
        int made = FhCore.TRANSLATIONS_MADE.get();
        FhCore second = new FhCore(FhCore.bundledModule(), true);
        assertFalse(second.poisoned());
        assertEquals(made, FhCore.TRANSLATIONS_MADE.get(), "bundledModule()'s classes were made again");
    }

    @Test
    void twoLiveParsesOfTheSameBytesEachKeepTheirClasses() {
        byte[] bytes = withCustomSection(tiny(), "fh-test", "alternate");
        WasmModule p1 = parse(bytes);
        WasmModule p2 = parse(bytes);
        int made = FhCore.TRANSLATIONS_MADE.get();
        List<FhCore> live = new ArrayList<>();
        for (WasmModule m : List.of(p1, p2, p1, p2, p1, p2)) {
            live.add(new FhCore(m, true));
        }
        live.forEach(core -> assertFalse(core.poisoned()));
        assertEquals(made + 2, FhCore.TRANSLATIONS_MADE.get(), "one set of classes per live module object");
    }

    @Test
    void aSweepBetweenFetchAndLockStillTranslatesOnce() {
        // The race: this caller fetches the digest's (new, empty) entry; before it locks it, a
        // sweep retires the entry and another caller makes a new one and translates into it.
        WasmModule m = parse(withCustomSection(tiny(), "fh-test", "sweep-race"));
        List<FhCore> live = new ArrayList<>();
        boolean[] fired = {false};
        int made = FhCore.TRANSLATIONS_MADE.get();
        FhCore.beforeTranslationLock = digest -> {
            if (!fired[0] && digest.equals(m.digest())) {
                fired[0] = true;
                FhCore.sweepTranslations(null);
                live.add(new FhCore(m, true));
            }
        };
        try {
            live.add(new FhCore(m, true));
        } finally {
            FhCore.beforeTranslationLock = null;
        }
        assertTrue(fired[0]);
        live.forEach(core -> assertFalse(core.poisoned()));
        assertEquals(made + 1, FhCore.TRANSLATIONS_MADE.get(), "the module was translated twice");
    }

    @Test
    void modulesDifferingOnlyInCustomSectionsEachRunCompiled() {
        byte[] base = tiny();
        byte[] a = withCustomSection(base, "fh-test", "a");
        byte[] b = withCustomSection(base, "fh-test", "b");
        WasmModule ma = parse(a);
        WasmModule mb = parse(b);
        assertEquals(ma, mb, "custom sections do not take part in module equality");
        assertNotEquals(ma.digest(), mb.digest(), "the digest covers custom sections");
        for (WasmModule m : List.of(ma, mb, parse(base), ma, parse(b))) {
            assertFalse(new FhCore(m, true).poisoned());
        }
        // Two live module objects of the same bytes, alternating: each keeps its own classes.
        WasmModule p1 = parse(base);
        WasmModule p2 = parse(base);
        List<FhCore> live = new ArrayList<>();
        for (WasmModule m : List.of(p1, p2, p1, p2)) {
            live.add(new FhCore(m, true));
        }
        live.forEach(core -> assertFalse(core.poisoned()));
    }

    @Test
    void aModuleWithoutADigestRunsCompiled() {
        // WasmModule.builder() leaves the digest unset, as does the parser with
        // -Dcom.dylibso.chicory.wasm.Parser.DIGEST_ALGORITHM=none.
        WasmModule.Builder builder = WasmModule.builder();
        Parser.builder().build().parse(new ByteArrayInputStream(tiny()), s -> {
            if (s instanceof TypeSection t) {
                builder.setTypeSection(t);
            } else if (s instanceof FunctionSection f) {
                builder.setFunctionSection(f);
            } else if (s instanceof MemorySection m) {
                builder.setMemorySection(m);
            } else if (s instanceof ExportSection e) {
                builder.setExportSection(e);
            } else if (s instanceof CodeSection c) {
                builder.setCodeSection(c);
            }
        });
        WasmModule module = builder.build();
        assertNull(module.digest());
        assertFalse(new FhCore(module, true).poisoned());
        assertFalse(new FhCore(module, true).poisoned());
    }

    @Test
    void concurrentCompiledInstancesOfEqualModules() throws Exception {
        byte[] plain = tiny();
        byte[] marked = withCustomSection(plain, "fh-test", "concurrent");
        WasmModule shared = parse(plain);
        int threads = 8;
        ExecutorService pool = Executors.newFixedThreadPool(threads);
        try {
            CountDownLatch start = new CountDownLatch(1);
            List<Future<Boolean>> runs = new ArrayList<>();
            for (int i = 0; i < threads; i++) {
                int n = i;
                runs.add(pool.submit(() -> {
                    start.await();
                    boolean ok = true;
                    for (int round = 0; round < 4; round++) {
                        // A shared module object, own parses of the same bytes, and parses of
                        // bytes that differ only in a custom section.
                        WasmModule m = switch ((n + round) % 3) {
                            case 0 -> shared;
                            case 1 -> parse(plain);
                            default -> parse(marked);
                        };
                        ok &= !new FhCore(m, true).poisoned();
                    }
                    return ok;
                }));
            }
            start.countDown();
            for (Future<Boolean> run : runs) {
                assertTrue(run.get(2, TimeUnit.MINUTES));
            }
        } finally {
            pool.shutdownNow();
        }
    }

    @Test
    void aDroppedCompiledInstanceReleasesItsModule() throws Exception {
        WeakReference<?>[] refs = compileAndDrop();
        WeakReference<?> module = refs[0];
        WeakReference<?> control = refs[1];
        for (int i = 0; i < 40 && (module.get() != null || control.get() != null); i++) {
            System.gc();
            byte[][] pressure = new byte[16][];
            for (int k = 0; k < pressure.length; k++) {
                pressure[k] = new byte[1 << 20];
            }
            Thread.sleep(25);
        }
        // An unreferenced object that GC never cleared: the JVM did not collect; nothing to judge.
        Assumptions.assumeTrue(control.get() == null, "the JVM did not collect garbage on request");
        assertNull(module.get(), "a compiled FhCore's module stayed reachable after the instance was dropped");
        // The translation's bytes may still be cached; a new parse of the same bytes runs.
        assertFalse(new FhCore(parse(withCustomSection(tiny(), "fh-test", "leak")), true).poisoned());
    }

    private static WeakReference<?>[] compileAndDrop() {
        WasmModule m = parse(withCustomSection(tiny(), "fh-test", "leak"));
        FhCore core = new FhCore(m, true);
        assertNotNull(core);
        assertFalse(core.poisoned());
        return new WeakReference<?>[] {new WeakReference<>(m), new WeakReference<>(new Object())};
    }
}
