// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import com.dylibso.chicory.compiler.Cache;
import com.dylibso.chicory.compiler.MachineFactoryCompiler;
import com.dylibso.chicory.runtime.ExportFunction;
import com.dylibso.chicory.runtime.HostFunction;
import com.dylibso.chicory.runtime.ImportValues;
import com.dylibso.chicory.runtime.Instance;
import com.dylibso.chicory.runtime.Machine;
import com.dylibso.chicory.runtime.Memory;
import com.dylibso.chicory.wasm.ChicoryException;
import com.dylibso.chicory.wasm.Parser;
import com.dylibso.chicory.wasm.WasmModule;
import com.dylibso.chicory.wasm.types.FunctionType;
import com.dylibso.chicory.wasm.types.ValType;
import java.io.IOException;
import java.io.InputStream;
import java.io.UncheckedIOException;
import java.lang.ref.SoftReference;
import java.lang.ref.WeakReference;
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.IdentityHashMap;
import java.util.List;
import java.util.Objects;
import java.util.concurrent.Callable;
import java.util.concurrent.ConcurrentHashMap;
import java.util.concurrent.ExecutionException;
import java.util.concurrent.Future;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.ThreadPoolExecutor;
import java.util.concurrent.TimeUnit;
import java.util.concurrent.atomic.AtomicInteger;
import java.util.concurrent.locks.ReentrantLock;
import java.util.function.Consumer;
import java.util.function.Function;

/**
 * One instance of the FAIR-bioHeaders Wasm module on Chicory (specs/017-wasm-core).
 *
 * <p>Bytes in, JSON out: every call returns a {@link Result} whose {@code json} is the result
 * document (parse it with any JSON library; numbers in metadata are exact). A call failure is
 * an {@link FhException} carrying the {@code FH_E_*} code. Calls are synchronous and an
 * instance is not thread-safe: use one per thread. A trap (an engine panic, a stack overflow,
 * running out of memory inside a call) raises {@code FhException} with code 9 ({@code
 * internal}) and leaves the instance unusable.
 *
 * <p>The module runs on a thread this instance owns, with a fixed stack ({@link
 * #DEFAULT_STACK_BYTES} unless given): Chicory compiles Wasm calls to JVM calls, so how deep
 * the engine can recurse depends on the thread's stack, and running every call on a thread
 * of known size makes results independent of the caller's thread and of {@code -Xss}. The
 * calling thread waits; the thread exits after a few idle seconds and is recreated on demand.
 *
 * <p>Pointers are below 2 GiB here: Chicory's linear memory is at most 32,767 pages, so the
 * largest input one call takes is a little under 2 GiB less what the engine itself needs (see
 * the crate README for measured limits).
 *
 * <p>The module is {@code wasm32-wasip1}, but no WASI runtime is used: this class supplies
 * its 15 preview1 imports. No files, no preopened directories, no environment; only
 * randomness (hash seeds), the clock and standard error (captured for panic messages) do
 * anything.
 */
public final class FhCore {
    /** {@code FH_OP_VALIDATE}. */
    public static final int OP_VALIDATE = 0;
    /** {@code FH_OP_VERIFY}. */
    public static final int OP_VERIFY = 1;
    /** {@code FH_C_AUTO}. */
    public static final int C_AUTO = 0;
    /** {@code FH_C_FASTA}. */
    public static final int C_FASTA = 1;
    /** {@code FH_C_FHP_FASTA}. */
    public static final int C_FHP_FASTA = 2;
    /** {@code FH_C_GFA}. */
    public static final int C_GFA = 3;
    /** {@code FH_C_GFF3}. */
    public static final int C_GFF3 = 4;
    /** {@code FH_C_METADATA_YAML}. */
    public static final int C_METADATA_YAML = 5;
    /** {@code FH_C_METADATA_JSON}. */
    public static final int C_METADATA_JSON = 6;
    /** {@code FH_C_UNSUPPORTED}: a genome name the reference does not read. */
    public static final int C_UNSUPPORTED = -1;
    /** The header report's genome container for "no genome". */
    public static final int C_NO_GENOME = -2;
    /** {@code fh_container_for_name}'s result for a name that is not UTF-8. */
    public static final int C_INVALID_NAME = -3;
    /** {@code FH_PL_REQUIRE_ALL}: a parent-link call reports unchecked claims as failures. */
    public static final int PL_REQUIRE_ALL = 1;
    /** Bytes per parent in {@code fh_verify_parent_links}'s descriptor table. */
    private static final int PARENT_DESCRIPTOR = 20;
    /**
     * {@code FH_FHGM_ENABLED}: an FHGM call opens the lane (the reference's {@code
     * BIOHEADERS_EXPERIMENTAL_FHGM}).
     */
    public static final int FHGM_ENABLED = 1;
    /** {@code FH_FHGM_NATIVE}: the published native FHGM model contract 0.1. */
    public static final int FHGM_NATIVE = 0;
    /** {@code FH_FHGM_DRAFT}: the historical owning V7 snapshot (the reference's {@code draft}). */
    public static final int FHGM_DRAFT = 1;
    /** Bytes per predecessor in {@code fh_fhgm_check_models}'s descriptor table. */
    private static final int PREDECESSOR_DESCRIPTOR = 8;
    /**
     * The largest result document this host decodes into a {@code String} (as the JS host:
     * 536,870,888 bytes). A larger one is an {@link FhException} with code 4 (range), freed in the
     * module, and the instance stays usable. A SeqCol collection charged at most 1 GiB against
     * {@code seqcol_memory_bytes} always has a document within this bound (its names and records
     * are counted at least twice their share of the document). The default {@code
     * seqcol_memory_bytes} is 2 GiB, so a collection with more than about 512 MiB of names, which
     * the native bindings compute at the default, is always code 4 here, after the module has done
     * the work (on this host memory usually runs out first, also code 4); lowering {@code
     * seqcol_memory_bytes} to 1 GiB (2^30) gives a {@code rejected} result instead.
     *
     * <p>A document near this bound becomes a {@code String} of about as many UTF-16 characters
     * (with the decoding's own buffers, about 1.5 GiB of heap), so a JVM with a smaller heap can
     * still throw {@link OutOfMemoryError} under it. That error escapes the call but does not
     * poison the instance: the result is freed in the module first.
     */
    public static final int MAX_RESULT_JSON_BYTES = 536_870_888;

    /** {@link #MAX_RESULT_JSON_BYTES}, lowered by tests to exercise the refusal. */
    int maxResultJsonBytes = MAX_RESULT_JSON_BYTES;
    /**
     * The largest binary output (a strip payload, a combine or convert output) this host copies
     * into a {@code byte[]}: the longest array a JVM reliably allocates. Chicory's linear memory
     * is under 2 GiB, so the module cannot make a larger one; a larger one would be an {@link
     * FhException} with code 4 (range), freed in the module, and the instance stays usable. An
     * output near this size needs as much heap again for its copy: a JVM whose heap cannot hold it
     * throws {@link OutOfMemoryError}, which escapes the call but does not poison the instance
     * (the result is freed in the module first).
     */
    public static final int MAX_RESULT_DATA_BYTES = Integer.MAX_VALUE - 8;

    /** {@link #MAX_RESULT_DATA_BYTES}, lowered by tests to exercise the refusal. */
    int maxResultDataBytes = MAX_RESULT_DATA_BYTES;
    /**
     * The stack of the thread module calls run on: enough for every input under the default
     * limits, with a wide margin (see the crate README). Raising depth limits may need more.
     */
    public static final long DEFAULT_STACK_BYTES = 16L << 20;
    /** The Wasm interface major version this host speaks. */
    public static final int WASM_INTERFACE_MAJOR = 0;
    /** The Wasm interface minor version this host speaks (while the major is 0, it must match). */
    public static final int WASM_INTERFACE_MINOR = 12;

    private static final int ERRNO_SUCCESS = 0;
    private static final int ERRNO_BADF = 8;
    private static final int ERRNO_NOTCAPABLE = 76;
    private static final String WASI = "wasi_snapshot_preview1";

    /** A raw call result: the {@code FH_*} code, the JSON, binary data and a created handle. */
    public record Result(int rc, String json, byte[] data, int handle) {}

    /**
     * Whether a feed's progress document ({@code {"progress":"need-more"}} or
     * {@code {"progress":"complete"}}, as the module writes it) says complete. Any
     * other document is the module's error: {@link FhException} code 9 (internal).
     */
    static boolean progressComplete(String json) {
        switch (json) {
            case "{\"progress\":\"complete\"}":
                return true;
            case "{\"progress\":\"need-more\"}":
                return false;
            default:
                throw new FhException(9, "unexpected progress document: " + json);
        }
    }

    private final Instance instance;
    private final Memory memory;
    private final StringBuilder stderr = new StringBuilder();
    private final SecureRandom random = new SecureRandom();
    private boolean poisoned;

    private final ExportFunction alloc;
    private final ExportFunction free;
    private final ExportFunction resultRc;
    private final ExportFunction resultJsonPtr;
    private final ExportFunction resultJsonLen;
    private final ExportFunction resultDataPtr;
    private final ExportFunction resultDataLen;
    private final ExportFunction resultHandle;
    private final ExportFunction resultFree;
    private final ThreadPoolExecutor worker;

    // The run-time translation of this instance's module (new FhCore(module, true)):
    // held here so that its classes live while an instance uses them (see translation()).
    // Null for load() and the interpreter.
    private final Translation translation;

    private static volatile WasmModule bundled;

    /**
     * A run-time translation of one module object to JVM classes, and the machine factory over
     * those classes. Chicory's factory accepts only instances of the very module object it was
     * compiled for (an identity check), so a translation is reused only for that object.
     */
    private record Translation(WasmModule module, Function<Instance, Machine> machines)
            implements Function<Instance, Machine> {
        @Override
        public Machine apply(Instance instance) {
            return machines.apply(instance);
        }
    }

    /**
     * Translated class bytes by module digest (Chicory's compile cache, Tools#338). Translating
     * the module takes seconds; loading its classes from these bytes takes a fraction of one.
     * The parser's digest is the SHA-256 of the module's whole bytes, custom sections included,
     * so modules that are equal but for their custom sections are translated apart. Each entry
     * (about 2 MB for the bundled module) is softly held: kept for later instances of the same
     * module bytes, and released under memory pressure, after which the next instance
     * translates the module again. Cleared entries are dropped when another is added.
     */
    private static final ConcurrentHashMap<String, SoftReference<byte[]>> CLASS_BYTES =
            new ConcurrentHashMap<>();

    private static final Cache CLASS_BYTES_CACHE = new Cache() {
        @Override
        public byte[] get(String digest) {
            SoftReference<byte[]> held = CLASS_BYTES.get(digest);
            return held == null ? null : held.get();
        }

        @Override
        public void putIfAbsent(String digest, byte[] data) {
            CLASS_BYTES.values().removeIf(held -> held.get() == null);
            CLASS_BYTES.compute(digest, (k, held) ->
                    held != null && held.get() != null ? held : new SoftReference<>(data));
        }
    };

    /**
     * The live translations of each digest's module objects, weakly held: the instances using a
     * translation hold it (and through it its module and classes), so it lives exactly as long
     * as they do. Each live module object keeps its own (Chicory's factory accepts only that
     * object); a module object with no live translation gets classes loaded from {@link
     * #CLASS_BYTES}, or translates the module if they are not cached.
     */
    private static final ConcurrentHashMap<String, Translations> TRANSLATIONS = new ConcurrentHashMap<>();

    /**
     * One digest's live translations; its lock serializes translating that digest. A sweep
     * retires an entry with no live translation (under its lock, without waiting for it), so a
     * caller that fetched the entry before it was retired starts again with the current one,
     * and a digest is translated once however the sweep interleaves. An entry whose
     * translations have all been collected stays in the map until a later sweep retires it.
     */
    private static final class Translations {
        private final ReentrantLock lock = new ReentrantLock();
        private final List<WeakReference<Translation>> live = new ArrayList<>();
        private boolean retired;

        /** The module's translation, made if it has none; null if this entry was retired. */
        Translation of(WasmModule module) {
            lock.lock();
            try {
                if (retired) {
                    return null;
                }
                live.removeIf(r -> r.get() == null);
                for (WeakReference<Translation> r : live) {
                    Translation t = r.get();
                    if (t != null && t.module() == module) {
                        return t;
                    }
                }
                Translation t = new Translation(module,
                        MachineFactoryCompiler.builder(module).withCache(CLASS_BYTES_CACHE).compile());
                TRANSLATIONS_MADE.incrementAndGet();
                live.add(new WeakReference<>(t));
                return t;
            } finally {
                lock.unlock();
            }
        }

        /** Retire this entry of {@code digest} if no translation is live; never waits. */
        void retireIfUnused(String digest) {
            if (!lock.tryLock()) {
                return; // a translation is being made or looked up: in use
            }
            try {
                live.removeIf(r -> r.get() == null);
                if (live.isEmpty()) {
                    retired = true;
                    TRANSLATIONS.remove(digest, this);
                }
            } finally {
                lock.unlock();
            }
        }
    }

    // Test seams (package-private; RunTimeTranslationTest). The number of Translations made
    // (a translation or a load from the cached class bytes), and a hook run between fetching a
    // digest's entry and locking it. Null in production.
    static final AtomicInteger TRANSLATIONS_MADE = new AtomicInteger();
    static volatile Consumer<String> beforeTranslationLock;

    /** Retire every digest's entry with no live translation but {@code keep}'s (null: none). */
    static void sweepTranslations(String keep) {
        TRANSLATIONS.forEach((k, v) -> {
            if (!k.equals(keep)) {
                v.retireIfUnused(k);
            }
        });
    }

    // bundledModule()'s translation, held for the life of the JVM (as the jar's module is), so
    // new FhCore(bundledModule(), true) translates once and then costs nothing more. Set once.
    private static volatile Translation bundledTranslation;

    private static Translation translation(WasmModule module) {
        String digest = module.digest();
        if (digest == null) {
            // No digest (-Dcom.dylibso.chicory.wasm.Parser.DIGEST_ALGORITHM=none, or a module
            // built with WasmModule.builder()): nothing to key a cache on; translate every time.
            return new Translation(module, MachineFactoryCompiler.compile(module));
        }
        Translation held = bundledTranslation;
        if (held != null && held.module() == module) {
            return held;
        }
        // Digests with no live translation are dropped, so the map tracks live modules only.
        sweepTranslations(digest);
        // The translation runs under this digest's lock only: callers of the same digest
        // translate once, and the others load the cached classes; other digests never wait.
        Translation t;
        do {
            Translations entry = TRANSLATIONS.computeIfAbsent(digest, k -> new Translations());
            Consumer<String> hook = beforeTranslationLock;
            if (hook != null) {
                hook.accept(digest);
            }
            t = entry.of(module);
        } while (t == null);
        if (module == bundled) {
            synchronized (FhCore.class) {
                if (bundledTranslation == null) {
                    bundledTranslation = t;
                }
                // Racing first instances got the same translation (one per module object).
                t = bundledTranslation.module() == module ? bundledTranslation : t;
            }
        }
        return t;
    }

    /** The module bundled in this jar, parsed once. */
    public static WasmModule bundledModule() {
        WasmModule m = bundled;
        if (m == null) {
            synchronized (FhCore.class) {
                m = bundled;
                if (m == null) {
                    try (InputStream in = FhCore.class.getResourceAsStream("fhcore.wasm")) {
                        if (in == null) {
                            throw new IllegalStateException("fhcore.wasm is not on the class path");
                        }
                        m = Parser.parse(in);
                    } catch (IOException e) {
                        throw new UncheckedIOException(e);
                    }
                    bundled = m;
                }
            }
        }
        return m;
    }

    /**
     * An instance of the bundled module, compiled to JVM bytecode: the mode for production-sized
     * inputs (research R6, R10). The jar carries the module already translated (Chicory's
     * build-time compiler, the {@code FhcoreModule} classes), so nothing is translated at run
     * time.
     */
    public static FhCore load() {
        return new FhCore(FhcoreModule.load(), FhcoreModule::create, DEFAULT_STACK_BYTES);
    }

    /**
     * An instance of the bundled module run by Chicory's interpreter. Checksums run at about 1
     * MiB/s, so it suits small inputs and compatibility tests; it is no faster to start than
     * {@link #load()}.
     */
    public static FhCore loadInterpreted() {
        return new FhCore(bundledModule(), false);
    }

    /**
     * An instance of {@code module}. {@code compiled}: translate the module to JVM bytecode at
     * run time (much faster for checksums) rather than interpreting it.
     *
     * <p>The first compiled instance of a module's bytes in a JVM takes a few seconds to
     * translate them. The translated class bytes are then cached by the module's digest (the
     * SHA-256 of its bytes, custom sections included; about 2 MB for the bundled module, softly
     * held, so the JVM may drop them under memory pressure), so another parse of the same bytes
     * loads its classes in a fraction of a second. Each module object gets its own classes
     * (their own metaspace), shared by its instances while any of them is alive and collected
     * with the last one; those of {@link #bundledModule()} are kept for the life of the JVM, so
     * {@code new FhCore(bundledModule(), true)} translates once. A module without a digest (parsed with {@code
     * -Dcom.dylibso.chicory.wasm.Parser.DIGEST_ALGORITHM=none} or built with {@code
     * WasmModule.builder()}) is translated for every instance. Safe to call from several
     * threads: concurrent first instances of the same bytes translate them once, and
     * translating one module never makes instances of another wait. A failure to translate or
     * instantiate the module is Chicory's runtime exception, not an {@link FhException}.
     */
    public FhCore(WasmModule module, boolean compiled) {
        this(module, compiled, DEFAULT_STACK_BYTES);
    }

    /**
     * An instance of {@code module} whose calls run on a thread with a {@code stackBytes}
     * stack (the JVM may round it).
     */
    public FhCore(WasmModule module, boolean compiled, long stackBytes) {
        this(module, compiled ? translation(module) : null, stackBytes);
    }

    /** {@code factory}: the machine (null: the interpreter). */
    private FhCore(WasmModule module, Function<Instance, Machine> factory, long stackBytes) {
        if (stackBytes <= 0) {
            throw new IllegalArgumentException("stackBytes must be positive");
        }
        translation = factory instanceof Translation t ? t : null;
        worker = new ThreadPoolExecutor(1, 1, 5, TimeUnit.SECONDS, new LinkedBlockingQueue<>(), r -> {
            Thread t = new Thread(null, r, "fhcore-wasm", stackBytes);
            t.setDaemon(true);
            return t;
        });
        worker.allowCoreThreadTimeOut(true);
        Instance.Builder builder =
                Instance.builder(module).withImportValues(wasiImports()).withStart(false);
        if (factory != null) {
            builder = builder.withMachineFactory(factory);
        }
        this.instance = builder.build();
        this.memory = instance.memory();
        alloc = instance.export("fh_alloc");
        free = instance.export("fh_free");
        resultRc = instance.export("fh_result_rc");
        resultJsonPtr = instance.export("fh_result_json_ptr");
        resultJsonLen = instance.export("fh_result_json_len");
        resultDataPtr = instance.export("fh_result_data_ptr");
        resultDataLen = instance.export("fh_result_data_len");
        resultHandle = instance.export("fh_result_handle");
        resultFree = instance.export("fh_result_free");
        call("_initialize");
        int major = (int) call("fh_wasm_interface_major")[0];
        int minor = (int) call("fh_wasm_interface_minor")[0];
        // While the major is 0 the minor is the compatibility unit (contracts/wasm-interface.md).
        if (major != WASM_INTERFACE_MAJOR || (major == 0 && minor != WASM_INTERFACE_MINOR)) {
            throw new FhException(8, "Wasm interface " + major + "." + minor + "; this host speaks "
                    + WASM_INTERFACE_MAJOR + "." + WASM_INTERFACE_MINOR);
        }
    }

    /** The module's linear memory in bytes (it grows, and never shrinks). */
    public long memoryBytes() {
        return onWorker(() -> (long) memory.pages() * 65536L);
    }

    /** Whether a trap made this instance unusable. */
    public boolean poisoned() {
        return poisoned;
    }

    private ImportValues wasiImports() {
        List<ValType> i32x1 = List.of(ValType.I32);
        List<ValType> none = List.of();
        List<HostFunction> f = new ArrayList<>();
        f.add(fn("random_get", List.of(ValType.I32, ValType.I32), (inst, a) -> {
            byte[] b = new byte[(int) a[1]];
            random.nextBytes(b);
            inst.memory().write((int) a[0], b);
            return ok();
        }));
        f.add(fn("environ_sizes_get", List.of(ValType.I32, ValType.I32), (inst, a) -> {
            inst.memory().writeI32((int) a[0], 0);
            inst.memory().writeI32((int) a[1], 0);
            return ok();
        }));
        f.add(fn("environ_get", List.of(ValType.I32, ValType.I32), (inst, a) -> ok()));
        f.add(fn("clock_time_get", List.of(ValType.I32, ValType.I64, ValType.I32), (inst, a) -> {
            inst.memory().writeLong((int) a[2], System.currentTimeMillis() * 1_000_000L);
            return ok();
        }));
        f.add(fn("fd_write", List.of(ValType.I32, ValType.I32, ValType.I32, ValType.I32), (inst, a) -> {
            int fd = (int) a[0];
            if (fd != 1 && fd != 2) {
                return new long[] {ERRNO_BADF};
            }
            Memory m = inst.memory();
            int written = 0;
            for (int i = 0; i < (int) a[2]; i++) {
                int p = m.readInt((int) a[1] + i * 8);
                int n = m.readInt((int) a[1] + i * 8 + 4);
                stderr.append(new String(m.readBytes(p, n), StandardCharsets.UTF_8));
                written += n;
            }
            m.writeI32((int) a[3], written);
            return ok();
        }));
        f.add(fn("fd_read", List.of(ValType.I32, ValType.I32, ValType.I32, ValType.I32), badf()));
        f.add(fn("fd_close", i32x1, badf()));
        f.add(fn("fd_fdstat_get", List.of(ValType.I32, ValType.I32), badf()));
        f.add(fn("fd_filestat_get", List.of(ValType.I32, ValType.I32), badf()));
        f.add(fn("fd_prestat_get", List.of(ValType.I32, ValType.I32), badf()));
        f.add(fn("fd_prestat_dir_name", List.of(ValType.I32, ValType.I32, ValType.I32), badf()));
        f.add(fn(
                "path_open",
                List.of(ValType.I32, ValType.I32, ValType.I32, ValType.I32, ValType.I32,
                        ValType.I64, ValType.I64, ValType.I32, ValType.I32),
                (inst, a) -> new long[] {ERRNO_NOTCAPABLE}));
        f.add(fn(
                "path_filestat_get",
                List.of(ValType.I32, ValType.I32, ValType.I32, ValType.I32, ValType.I32),
                (inst, a) -> new long[] {ERRNO_NOTCAPABLE}));
        f.add(fn("sched_yield", none, (inst, a) -> ok()));
        f.add(new HostFunction(WASI, "proc_exit", FunctionType.of(i32x1, none), (inst, a) -> {
            throw new ProcExit((int) a[0]);
        }));
        return ImportValues.builder().withFunctions(new ArrayList<>(f)).build();
    }

    private static final class ProcExit extends RuntimeException {
        ProcExit(int code) {
            super("the module called proc_exit(" + code + ")");
        }
    }

    private static HostFunction fn(
            String name, List<ValType> params, com.dylibso.chicory.runtime.WasmFunctionHandle h) {
        return new HostFunction(WASI, name, FunctionType.of(params, List.of(ValType.I32)), h);
    }

    private static long[] ok() {
        return new long[] {ERRNO_SUCCESS};
    }

    private static com.dylibso.chicory.runtime.WasmFunctionHandle badf() {
        return (inst, a) -> new long[] {ERRNO_BADF};
    }

    /** Run {@code task} on the module's thread and wait for it (uninterruptibly). */
    private <T> T onWorker(Callable<T> task) {
        if (ON_WORKER.get() == this) {
            return callUnchecked(task); // already on this instance's thread
        }
        Future<T> future = worker.submit(() -> {
            ON_WORKER.set(this);
            try {
                return task.call();
            } finally {
                ON_WORKER.remove();
            }
        });
        boolean interrupted = false;
        try {
            while (true) {
                try {
                    return future.get();
                } catch (InterruptedException e) {
                    // The module is mid-call on the worker; the instance cannot be left
                    // half-way, so wait for it and restore the flag afterwards.
                    interrupted = true;
                } catch (ExecutionException e) {
                    Throwable cause = e.getCause();
                    if (cause instanceof RuntimeException r) {
                        throw r;
                    }
                    if (cause instanceof Error err) {
                        throw err;
                    }
                    throw new FhException(9, "internal error: " + cause);
                }
            }
        } finally {
            if (interrupted) {
                Thread.currentThread().interrupt();
            }
        }
    }

    private static final ThreadLocal<FhCore> ON_WORKER = new ThreadLocal<>();

    private static <T> T callUnchecked(Callable<T> task) {
        try {
            return task.call();
        } catch (RuntimeException e) {
            throw e;
        } catch (Exception e) {
            throw new FhException(9, "internal error: " + e);
        }
    }

    /** Call an export by name; a trap poisons the instance and raises {@code internal}. */
    long[] call(String name, long... args) {
        return onWorker(() -> call(instance.export(name), args));
    }

    // Must run on the worker. Whatever escapes the module poisons the instance: it may have
    // been left mid-call.
    private long[] call(ExportFunction f, long... args) {
        if (poisoned) {
            throw new FhException(5, "the instance trapped earlier and cannot be used");
        }
        try {
            return f.apply(args);
        } catch (FhException e) {
            throw e;
        } catch (StackOverflowError e) {
            poisoned = true;
            stderr.setLength(0);
            throw new FhException(9, "internal error: stack overflow in the module (the thread's stack is too small for this input)", e);
        } catch (RuntimeException | Error e) {
            poisoned = true;
            String message = stderr.toString().trim();
            stderr.setLength(0);
            throw new FhException(9, "internal error: " + (message.isEmpty() ? String.valueOf(e.getMessage()) : message), e);
        }
    }

    /**
     * A copy of {@code data} in module memory; free it with {@link #release}. An input the
     * module cannot allocate is {@code FH_E_RANGE}, and the instance stays usable.
     */
    int copyIn(byte[] data) {
        if (data.length == 0) {
            return 0;
        }
        int p = (int) call(alloc, data.length)[0];
        if (p == 0) {
            throw new FhException(4, "the module cannot allocate " + data.length + " bytes for an input (out of linear memory)");
        }
        memory.write(p, data);
        return p;
    }

    void release(int p, int n) {
        if (p != 0 && !poisoned) {
            call(free, p, n);
        }
    }

    /** {@link #copyIn} from any thread; free the copy with {@link #unhold}. */
    int hold(byte[] data) {
        return onWorker(() -> copyIn(data));
    }

    /** {@link #release} from any thread. */
    void unhold(int p, int n) {
        onWorker(() -> {
            release(p, n);
            return null;
        });
    }

    /** Call a result-returning export with numeric arguments; throws on a call failure. */
    Result checkedAt(String name, long... args) {
        Result r = onWorker(() -> take(call(instance.export(name), args)[0]));
        if (r.rc() != 0) {
            throw FhException.of(r);
        }
        return r;
    }

    /** Read and free a result handle. */
    Result take(long r) {
        try {
            int rc = (int) call(resultRc, r)[0];
            int jp = (int) call(resultJsonPtr, r)[0];
            long jn = call(resultJsonLen, r)[0] & 0xffffffffL;
            if (jn > maxResultJsonBytes) {
                throw new FhException(4, "the result document is " + jn + " bytes, over the "
                        + maxResultJsonBytes + "-byte limit of this host");
            }
            String json = new String(memory.readBytes(jp, (int) jn), StandardCharsets.UTF_8);
            int dp = (int) call(resultDataPtr, r)[0];
            long dn = call(resultDataLen, r)[0] & 0xffffffffL;
            if (dn > maxResultDataBytes) {
                throw new FhException(4, "the result's output is " + dn + " bytes, over the "
                        + maxResultDataBytes + "-byte limit of this host");
            }
            byte[] data = dn == 0 ? new byte[0] : memory.readBytes(dp, (int) dn);
            int handle = (int) call(resultHandle, r)[0];
            return new Result(rc, json, data, handle);
        } finally {
            if (!poisoned) {
                call(resultFree, r);
            }
        }
    }

    /**
     * Call an export that returns a result handle, with {@code buffers} copied in. Each
     * {@code byte[]} argument becomes two arguments, {@code (ptr, len)}; {@code Integer}
     * arguments pass through. Never throws on a non-zero rc (parity tests use this).
     */
    public Result raw(String name, Object... args) {
        return onWorker(() -> rawOnWorker(name, args));
    }

    private Result rawOnWorker(String name, Object... args) {
        List<long[]> copies = new ArrayList<>();
        // The same array passed twice (a restamp's file as both inputs) is
        // copied in once: the module reads it through both pointers.
        IdentityHashMap<byte[], Integer> copied = new IdentityHashMap<>();
        List<Long> flat = new ArrayList<>();
        try {
            for (Object a : args) {
                if (a instanceof byte[] b) {
                    Integer seen = copied.get(b);
                    int p;
                    if (seen != null) {
                        p = seen;
                    } else {
                        p = copyIn(b);
                        copies.add(new long[] {p, b.length});
                        copied.put(b, p);
                    }
                    flat.add((long) p);
                    flat.add((long) b.length);
                } else {
                    flat.add(((Number) a).longValue());
                }
            }
            long[] argv = flat.stream().mapToLong(Long::longValue).toArray();
            return take(call(instance.export(name), argv)[0]);
        } finally {
            for (long[] c : copies) {
                release((int) c[0], (int) c[1]);
            }
        }
    }

    /** {@link #raw}, throwing {@link FhException} on a call failure. */
    Result checked(String name, Object... args) {
        Result r = raw(name, args);
        if (r.rc() != 0) {
            throw FhException.of(r);
        }
        return r;
    }

    /**
     * The raw parent-link call ({@code fh_verify_parent_links}), for parity tests and low-level
     * use: the target and each parent's label and data are copied in (the same array given more
     * than once, or as the target too, is copied once), the descriptor table is built and copied
     * in, and all are freed when the call returns. Never throws on a non-zero rc.
     */
    public Result rawParentLinks(
            int engine, int targetContainer, byte[] target, List<FhParent> parents, int flags) {
        Objects.requireNonNull(target, "target");
        Objects.requireNonNull(parents, "parents");
        for (int i = 0; i < parents.size(); i++) {
            Objects.requireNonNull(parents.get(i), "parent " + i);
        }
        return onWorker(() -> {
            List<long[]> copies = new ArrayList<>();
            IdentityHashMap<byte[], Integer> copied = new IdentityHashMap<>();
            try {
                Function<byte[], Integer> hold = b -> {
                    int p = copyIn(b);
                    copies.add(new long[] {p, b.length});
                    return p;
                };
                Function<byte[], Integer> holdData = b -> {
                    Integer seen = copied.get(b);
                    if (seen != null) {
                        return seen;
                    }
                    int p = hold.apply(b);
                    copied.put(b, p);
                    return p;
                };
                int tp = holdData.apply(target);
                java.nio.ByteBuffer table = java.nio.ByteBuffer.allocate(PARENT_DESCRIPTOR * parents.size())
                        .order(java.nio.ByteOrder.LITTLE_ENDIAN);
                for (FhParent parent : parents) {
                    int dp = holdData.apply(parent.data());
                    table.putInt(hold.apply(parent.label()));
                    table.putInt(parent.label().length);
                    table.putInt(parent.container());
                    table.putInt(dp);
                    table.putInt(parent.data().length);
                }
                byte[] descriptors = table.array();
                int dp = hold.apply(descriptors);
                return take(call(instance.export("fh_verify_parent_links"),
                        engine, targetContainer, tp, target.length, dp, descriptors.length,
                        flags & 0xffffffffL)[0]);
            } finally {
                for (long[] c : copies) {
                    release((int) c[0], (int) c[1]);
                }
            }
        });
    }

    /**
     * The raw FHGM call ({@code fh_fhgm_check_models}), for parity tests and low-level use: the
     * carrier and each predecessor are copied in (the same array given more than once, or as the
     * carrier too, is copied once), the descriptor table is built and copied in, and all are
     * freed when the call returns. {@code contract} and {@code flags} pass through, so the module
     * judges them. Never throws on a non-zero rc.
     *
     * @throws NullPointerException if {@code data}, {@code predecessors} or a predecessor is null
     */
    public Result rawFhgm(int engine, byte[] data, List<byte[]> predecessors, int contract, int flags) {
        Objects.requireNonNull(data, "data");
        Objects.requireNonNull(predecessors, "predecessors");
        for (int i = 0; i < predecessors.size(); i++) {
            Objects.requireNonNull(predecessors.get(i), "predecessor " + i);
        }
        return onWorker(() -> {
            List<long[]> copies = new ArrayList<>();
            IdentityHashMap<byte[], Integer> copied = new IdentityHashMap<>();
            try {
                Function<byte[], Integer> hold = b -> {
                    Integer seen = copied.get(b);
                    if (seen != null) {
                        return seen;
                    }
                    int p = copyIn(b);
                    copies.add(new long[] {p, b.length});
                    copied.put(b, p);
                    return p;
                };
                int dp = hold.apply(data);
                java.nio.ByteBuffer table = java.nio.ByteBuffer
                        .allocate(PREDECESSOR_DESCRIPTOR * predecessors.size())
                        .order(java.nio.ByteOrder.LITTLE_ENDIAN);
                for (byte[] predecessor : predecessors) {
                    table.putInt(hold.apply(predecessor));
                    table.putInt(predecessor.length);
                }
                byte[] descriptors = table.array();
                int tp = hold.apply(descriptors);
                return take(call(instance.export("fh_fhgm_check_models"),
                        engine, dp, data.length, tp, descriptors.length, contract,
                        flags & 0xffffffffL)[0]);
            } finally {
                for (long[] c : copies) {
                    release((int) c[0], (int) c[1]);
                }
            }
        });
    }

    /** {@code FH_C_*} of a genome path, as the reference reads it ({@link #C_UNSUPPORTED}). */
    public int containerForName(String name) {
        byte[] b = name.getBytes(StandardCharsets.UTF_8);
        int c = onWorker(() -> {
            int p = copyIn(b);
            try {
                return (int) call(instance.export("fh_container_for_name"), p, b.length)[0];
            } finally {
                release(p, b.length);
            }
        });
        if (c == C_INVALID_NAME) {
            throw new FhException(3, "name is not UTF-8");
        }
        return c;
    }

    /**
     * A new engine with the default options: the {@code family-1} profile (raw-main reads as
     * Specification v1.0.0, earlier-major records by rule V8 with a warning; select
     * {@code {"profile":"python"}} to keep v0.8.0).
     */
    public FhEngine engine() {
        return engine("");
    }

    /**
     * A new engine. {@code optionsJson}: {@code {"profile", "limits", "raise_limits",
     * "draft_lanes"}} (limit names as {@code LimitKind}, e.g. {@code header_bytes}); empty for
     * the defaults ({@code family-1}). A key given twice, or a text over the default
     * {@code metadata_bytes}, {@code yaml_nodes}, {@code yaml_depth} or
     * {@code scalar_bytes}, is an {@link FhException} with code 3.
     */
    public FhEngine engine(String optionsJson) {
        Result r = checked("fh_engine_new", (Object) optionsJson.getBytes(StandardCharsets.UTF_8));
        return new FhEngine(this, r.handle());
    }
}
