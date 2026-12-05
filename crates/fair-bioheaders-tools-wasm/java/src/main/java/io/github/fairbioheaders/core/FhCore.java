// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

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
import java.nio.charset.StandardCharsets;
import java.security.SecureRandom;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Map;
import java.util.WeakHashMap;
import java.util.function.Function;

/**
 * One instance of the FAIR-bioHeaders Wasm module on Chicory (specs/017-wasm-core).
 *
 * <p>Bytes in, JSON out: every call returns a {@link Result} whose {@code json} is the result
 * document (parse it with any JSON library; numbers in metadata are exact). A call failure is
 * an {@link FhException} carrying the {@code FH_E_*} code. Calls are synchronous and an
 * instance is not thread-safe: use one per thread. A trap (an engine panic) raises {@code
 * FhException} with code 9 ({@code internal}) and leaves the instance unusable.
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
    /** The Wasm interface major version this host speaks. */
    public static final int WASM_INTERFACE_MAJOR = 0;

    private static final int ERRNO_SUCCESS = 0;
    private static final int ERRNO_BADF = 8;
    private static final int ERRNO_NOTCAPABLE = 76;
    private static final String WASI = "wasi_snapshot_preview1";

    /** A raw call result: the {@code FH_*} code, the JSON, binary data and a created handle. */
    public record Result(int rc, String json, byte[] data, int handle) {}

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

    private static volatile WasmModule bundled;
    private static final Map<WasmModule, Function<Instance, Machine>> FACTORIES =
            Collections.synchronizedMap(new WeakHashMap<>());

    // Translating the module to JVM bytecode takes seconds; do it once per module.
    private static Function<Instance, Machine> compiledFactory(WasmModule module) {
        return FACTORIES.computeIfAbsent(module, MachineFactoryCompiler::compile);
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

    /** An instance of the bundled module, compiled to JVM bytecode. */
    public static FhCore load() {
        return new FhCore(bundledModule(), true);
    }

    /**
     * An instance of {@code module}. {@code compiled}: translate the module to JVM bytecode
     * (much faster for checksums) rather than interpreting it.
     */
    public FhCore(WasmModule module, boolean compiled) {
        Instance.Builder builder =
                Instance.builder(module).withImportValues(wasiImports()).withStart(false);
        if (compiled) {
            builder = builder.withMachineFactory(compiledFactory(module));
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
        if (major != WASM_INTERFACE_MAJOR) {
            throw new FhException(
                    8, "Wasm interface " + major + ".x; this host speaks " + WASM_INTERFACE_MAJOR + ".x");
        }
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

    /** Call an export by name; a trap poisons the instance and raises {@code internal}. */
    long[] call(String name, long... args) {
        return call(instance.export(name), args);
    }

    private long[] call(ExportFunction f, long... args) {
        if (poisoned) {
            throw new FhException(5, "the instance trapped earlier and cannot be used");
        }
        try {
            return f.apply(args);
        } catch (ChicoryException | ProcExit e) {
            poisoned = true;
            String message = stderr.toString().trim();
            stderr.setLength(0);
            throw new FhException(9, "internal error: " + (message.isEmpty() ? e.getMessage() : message));
        } catch (StackOverflowError e) {
            poisoned = true;
            throw new FhException(9, "internal error: stack overflow in the module");
        }
    }

    /** A copy of {@code data} in module memory; free it with {@link #release}. */
    int copyIn(byte[] data) {
        if (data.length == 0) {
            return 0;
        }
        int p = (int) call(alloc, data.length)[0];
        memory.write(p, data);
        return p;
    }

    void release(int p, int n) {
        if (p != 0 && !poisoned) {
            call(free, p, n);
        }
    }

    /** Read and free a result handle. */
    Result take(long r) {
        try {
            int rc = (int) call(resultRc, r)[0];
            int jp = (int) call(resultJsonPtr, r)[0];
            int jn = (int) call(resultJsonLen, r)[0];
            String json = new String(memory.readBytes(jp, jn), StandardCharsets.UTF_8);
            int dp = (int) call(resultDataPtr, r)[0];
            int dn = (int) call(resultDataLen, r)[0];
            byte[] data = dn == 0 ? new byte[0] : memory.readBytes(dp, dn);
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
        List<long[]> copies = new ArrayList<>();
        List<Long> flat = new ArrayList<>();
        try {
            for (Object a : args) {
                if (a instanceof byte[] b) {
                    int p = copyIn(b);
                    copies.add(new long[] {p, b.length});
                    flat.add((long) p);
                    flat.add((long) b.length);
                } else {
                    flat.add(((Number) a).longValue());
                }
            }
            long[] argv = flat.stream().mapToLong(Long::longValue).toArray();
            return take(call(name, argv)[0]);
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

    /** {@code FH_C_*} of a genome path, as the reference reads it ({@link #C_UNSUPPORTED}). */
    public int containerForName(String name) {
        byte[] b = name.getBytes(StandardCharsets.UTF_8);
        int p = copyIn(b);
        try {
            return (int) call("fh_container_for_name", p, b.length)[0];
        } finally {
            release(p, b.length);
        }
    }

    /** A new engine with the default options. */
    public FhEngine engine() {
        return engine("");
    }

    /**
     * A new engine. {@code optionsJson}: {@code {"profile", "limits", "raise_limits",
     * "draft_lanes"}} (limit names as {@code LimitKind}, e.g. {@code header_bytes}); empty for
     * the defaults.
     */
    public FhEngine engine(String optionsJson) {
        Result r = checked("fh_engine_new", (Object) optionsJson.getBytes(StandardCharsets.UTF_8));
        return new FhEngine(this, r.handle());
    }
}
