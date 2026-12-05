// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// JavaScript host for the FAIR-bioHeaders Wasm module (specs/017-wasm-core).
// Plain ES module, no dependencies: Node 20+ and current browsers.
//
// The module is wasm32-wasip1 but needs no WASI runtime: `wasiImports`
// supplies its 15 preview1 imports. There are no files, no preopened
// directories and no environment; only randomness (hash seeds), the clock
// and standard output/error (captured, for panic messages) do anything.

/** `FH_OP_*`. */
export const OP = Object.freeze({ VALIDATE: 0, VERIFY: 1 });

/** `FH_C_*`. */
export const CONTAINER = Object.freeze({
  AUTO: 0,
  FASTA: 1,
  FHP_FASTA: 2,
  GFA: 3,
  GFF3: 4,
  METADATA_YAML: 5,
  METADATA_JSON: 6,
  UNSUPPORTED: -1,
});

const CONTAINER_NAMES = {
  auto: 0,
  fasta: 1,
  "fhp-fasta": 2,
  gfa: 3,
  gff3: 4,
  "metadata-yaml": 5,
  "metadata-json": 6,
};

// `genome_c` for a header report without a genome.
const NO_GENOME = -2;

/** `FH_E_*` names by code. */
export const ERROR_NAMES = Object.freeze([
  "ok",
  "null-arg",
  "invalid-handle",
  "invalid-argument",
  "range",
  "state",
  "io",
  "cancelled",
  "incompatible",
  "internal",
]);

/** The Wasm interface version this host speaks (major must match). */
export const WASM_INTERFACE = Object.freeze({ major: 0, minor: 1 });

/** A call failure: `code` is an `FH_E_*` code, `error` its name. */
export class FhError extends Error {
  constructor(code, message) {
    super(message);
    this.name = "FhError";
    this.code = code;
    this.error = ERROR_NAMES[code] ?? "unknown";
  }
}

const ERRNO_SUCCESS = 0;
const ERRNO_BADF = 8;
const ERRNO_NOTCAPABLE = 76;

class ProcExit extends Error {
  constructor(code) {
    super(`the module called proc_exit(${code})`);
    this.exitCode = code;
  }
}

function randomFill(view) {
  // crypto.getRandomValues fills at most 65,536 bytes per call.
  for (let i = 0; i < view.length; i += 65536) {
    globalThis.crypto.getRandomValues(view.subarray(i, Math.min(view.length, i + 65536)));
  }
}

/**
 * The preview1 imports the module uses. `state.memory` is set after
 * instantiation; `state.stderr` collects what the module writes to fds 1
 * and 2 (a panic's message).
 */
function wasiImports(state) {
  const view = () => new DataView(state.memory.buffer);
  const bytes = () => new Uint8Array(state.memory.buffer);
  const decoder = new TextDecoder("utf-8", { fatal: false });
  return {
    random_get(ptr, len) {
      randomFill(bytes().subarray(ptr, ptr + len));
      return ERRNO_SUCCESS;
    },
    environ_sizes_get(countPtr, sizePtr) {
      view().setUint32(countPtr, 0, true);
      view().setUint32(sizePtr, 0, true);
      return ERRNO_SUCCESS;
    },
    environ_get() {
      return ERRNO_SUCCESS;
    },
    clock_time_get(_id, _precision, timePtr) {
      const ns = BigInt(Math.round(performance.timeOrigin + performance.now())) * 1000000n;
      view().setBigUint64(timePtr, ns, true);
      return ERRNO_SUCCESS;
    },
    fd_write(fd, iovs, iovsLen, nwrittenPtr) {
      if (fd !== 1 && fd !== 2) return ERRNO_BADF;
      const dv = view();
      let written = 0;
      for (let i = 0; i < iovsLen; i++) {
        const p = dv.getUint32(iovs + i * 8, true);
        const n = dv.getUint32(iovs + i * 8 + 4, true);
        state.stderr += decoder.decode(bytes().subarray(p, p + n));
        written += n;
      }
      dv.setUint32(nwrittenPtr, written, true);
      return ERRNO_SUCCESS;
    },
    fd_read: () => ERRNO_BADF,
    fd_close: () => ERRNO_BADF,
    fd_fdstat_get: () => ERRNO_BADF,
    fd_filestat_get: () => ERRNO_BADF,
    fd_prestat_get: () => ERRNO_BADF, // no preopened directories
    fd_prestat_dir_name: () => ERRNO_BADF,
    path_open: () => ERRNO_NOTCAPABLE,
    path_filestat_get: () => ERRNO_NOTCAPABLE,
    sched_yield: () => ERRNO_SUCCESS,
    proc_exit(code) {
      throw new ProcExit(code);
    },
    // Anything else the module might import is refused at instantiation,
    // so the list above is exactly what it can call.
  };
}

const encoder = new TextEncoder();
const utf8 = new TextDecoder("utf-8", { fatal: true });

function asBytes(data) {
  if (data instanceof Uint8Array) return data;
  if (typeof data === "string") return encoder.encode(data);
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  throw new TypeError("expected a Uint8Array, ArrayBuffer, typed array or string");
}

function containerCode(c) {
  if (c === undefined || c === null) return CONTAINER.AUTO;
  if (typeof c === "number") return c;
  const code = CONTAINER_NAMES[c];
  if (code === undefined) throw new FhError(3, `unknown container ${JSON.stringify(c)}`);
  return code;
}

function opCode(op) {
  if (op === undefined || op === "verify") return OP.VERIFY;
  if (op === "validate") return OP.VALIDATE;
  if (op === OP.VERIFY || op === OP.VALIDATE) return op;
  throw new FhError(3, `unknown operation ${JSON.stringify(op)}`);
}

/**
 * One instance of the module. Calls are synchronous. A trap (an engine
 * panic) raises `FhError` with code 9 (`internal`) and the panic message,
 * and the instance is unusable afterwards (`poisoned`): load a new one.
 */
export class FhCore {
  /** Instantiate from a `WebAssembly.Module`, or the module's bytes. */
  static async load(source) {
    const module = source instanceof WebAssembly.Module ? source : await WebAssembly.compile(asBytes(source));
    return FhCore.fromModule(module);
  }

  /** Instantiate synchronously from a compiled `WebAssembly.Module`. */
  static fromModule(module) {
    const state = { memory: null, stderr: "" };
    const instance = new WebAssembly.Instance(module, { wasi_snapshot_preview1: wasiImports(state) });
    return new FhCore(instance, state);
  }

  constructor(instance, state) {
    this.#x = instance.exports;
    this.#state = state;
    state.memory = this.#x.memory;
    this.poisoned = false;
    this.#call(() => this.#x._initialize());
    const major = this.#x.fh_wasm_interface_major();
    if (major !== WASM_INTERFACE.major) {
      throw new FhError(8, `Wasm interface ${major}.x; this host speaks ${WASM_INTERFACE.major}.x`);
    }
  }

  #x;
  #state;

  #call(f) {
    if (this.poisoned) throw new FhError(5, "the instance trapped earlier and cannot be used");
    try {
      return f();
    } catch (e) {
      if (e instanceof WebAssembly.RuntimeError || e instanceof ProcExit) {
        this.poisoned = true;
        const message = this.#state.stderr.trim() || String(e.message);
        this.#state.stderr = "";
        throw new FhError(9, `internal error: ${message}`);
      }
      throw e;
    }
  }

  // Copy `data` into module memory, run `f(ptr, len)`, free the copy.
  #withBytes(data, f) {
    const b = asBytes(data);
    if (b.length === 0) return f(0, 0);
    const p = this.#call(() => this.#x.fh_alloc(b.length));
    try {
      new Uint8Array(this.#x.memory.buffer, p, b.length).set(b);
      return f(p, b.length);
    } finally {
      if (!this.poisoned) this.#x.fh_free(p, b.length);
    }
  }

  /** Read and free a result: `{ rc, json, data, handle }`. */
  #take(r) {
    const x = this.#x;
    try {
      const rc = x.fh_result_rc(r);
      const mem = () => new Uint8Array(x.memory.buffer);
      const jp = x.fh_result_json_ptr(r);
      const json = utf8.decode(mem().slice(jp, jp + x.fh_result_json_len(r)));
      const dp = x.fh_result_data_ptr(r);
      const data = mem().slice(dp, dp + x.fh_result_data_len(r));
      return { rc, json, data, handle: x.fh_result_handle(r) };
    } finally {
      x.fh_result_free(r);
    }
  }

  /** Run a result-returning call; throw `FhError` on a call failure. */
  #result(f) {
    const out = this.#take(this.#call(f));
    if (out.rc !== 0) {
      const failure = JSON.parse(out.json);
      throw new FhError(out.rc, failure.message);
    }
    return out;
  }

  /**
   * The raw call, for parity tests and low-level use: each Uint8Array
   * argument is copied in and passed as `(ptr, len)`, numbers pass through.
   * Returns `{ rc, json, data, handle }` and never throws on an rc.
   */
  raw(name, ...args) {
    const go = (i, flat) => {
      if (i === args.length) return this.#take(this.#call(() => this.#x[name](...flat)));
      const a = args[i];
      if (typeof a === "number") return go(i + 1, [...flat, a]);
      return this.#withBytes(a, (p, n) => go(i + 1, [...flat, p, n]));
    };
    return go(0, []);
  }

  /** Call an export that returns nothing (the `*_free` functions). */
  rawVoid(name, ...args) {
    this.#call(() => this.#x[name](...args));
  }

  /** `FH_C_*` of a genome path, as the reference reads it (-1 unsupported). */
  containerForName(name) {
    const c = this.#withBytes(name, (p, n) => this.#call(() => this.#x.fh_container_for_name(p, n)));
    if (c === -2) throw new FhError(3, "name is not UTF-8");
    return c;
  }

  /**
   * A new engine. `options`: `{ profile, limits, raise_limits, draft_lanes }`
   * (limit names as in `LimitKind`, e.g. `header_bytes`).
   */
  engine(options) {
    const text = options === undefined ? "" : JSON.stringify(options);
    const out = this.#withBytes(text, (p, n) => this.#result(() => this.#x.fh_engine_new(p, n)));
    return new Engine(this, out.handle, {
      call: (f) => this.#call(f),
      result: (f) => this.#result(f),
      withBytes: (d, f) => this.#withBytes(d, f),
      x: this.#x,
    });
  }
}

function parse(out) {
  const value = JSON.parse(out.json);
  // The exact JSON, for callers that need numbers beyond 2^53 or exact
  // decimals in metadata (parse it with a lossless JSON reader).
  Object.defineProperty(value, "json", { value: out.json, enumerable: false });
  return value;
}

/** An engine in an instance. Free it with `free()` when done. */
export class Engine {
  constructor(core, handle, ops) {
    this.core = core;
    this.handle = handle;
    this.#ops = ops;
  }

  #ops;

  /** Versions, capabilities and provenance. */
  info() {
    return parse(this.#ops.result(() => this.#ops.x.fh_engine_info(this.handle)));
  }

  /**
   * Verify (default) or validate one input held whole:
   * `verify(bytes, { op: "verify" | "validate", container: "auto" | "fasta" | ... })`.
   */
  verify(data, { op, container } = {}) {
    const o = opCode(op);
    const c = containerCode(container);
    return parse(
      this.#ops.withBytes(data, (p, n) => this.#ops.result(() => this.#ops.x.fh_verify_bytes(this.handle, o, c, p, n))),
    );
  }

  /** `verify(data, { op: "validate", ... })`. */
  validate(data, { container } = {}) {
    return this.verify(data, { op: "validate", container });
  }

  /** A chunked read, for inputs not held whole. */
  stream({ op, container } = {}) {
    const o = opCode(op);
    const c = containerCode(container);
    const out = this.#ops.result(() => this.#ops.x.fh_stream_new(this.handle, o, c));
    return new Stream(out.handle, this.#ops, o);
  }

  /**
   * Verify an async iterable of chunks (a Node stream, a `ReadableStream`
   * reader loop, ...), stopping early for validate once the verdict is
   * decided, as `verify_reader` does.
   */
  async verifyChunks(chunks, options = {}) {
    const stream = this.stream(options);
    try {
      for await (const chunk of chunks) {
        if (stream.feed(chunk) === "complete" && stream.op === OP.VALIDATE) break;
      }
      return stream.finish();
    } finally {
      stream.free();
    }
  }

  /**
   * The FHGFF3 header report of GFF3 bytes, as Tools-Python
   * `bioheaders.gff3.header_report(path, genome)` returns it for the file
   * at `label`. `genome`: `{ label, bytes, container }` where `container`
   * defaults to `containerForName(label)`.
   */
  headerReport(label, data, genome) {
    const ops = this.#ops;
    return parse(
      ops.withBytes(label, (lp, ln) =>
        ops.withBytes(data, (dp, dn) => {
          if (!genome) {
            return ops.result(() => ops.x.fh_gff3_header_report(this.handle, lp, ln, dp, dn, NO_GENOME, 0, 0, 0, 0));
          }
          const gc = genome.container === undefined ? this.core.containerForName(genome.label) : containerCode(genome.container);
          return ops.withBytes(genome.label, (glp, gln) =>
            ops.withBytes(genome.bytes, (gp, gn) =>
              ops.result(() => ops.x.fh_gff3_header_report(this.handle, lp, ln, dp, dn, gc, glp, gln, gp, gn)),
            ),
          );
        }),
      ),
    );
  }

  /** Strip the header block: the JSON result plus `payload` (a Uint8Array, or null when rejected). */
  strip(data, { container } = {}) {
    const c = containerCode(container);
    const out = this.#ops.withBytes(data, (p, n) => this.#ops.result(() => this.#ops.x.fh_strip_bytes(this.handle, c, p, n)));
    const value = parse(out);
    value.payload = value.status === "stripped" ? out.data : null;
    return value;
  }

  /** Release the engine (streams made from it stay usable). */
  free() {
    if (!this.core.poisoned) this.#ops.x.fh_engine_free(this.handle);
  }
}

/** A chunked read. `feed()` returns "need-more" or "complete". */
export class Stream {
  constructor(handle, ops, op) {
    this.handle = handle;
    this.op = op;
    this.#ops = ops;
  }

  #ops;

  feed(chunk) {
    const ops = this.#ops;
    const out = ops.withBytes(chunk, (p, n) => ops.result(() => ops.x.fh_stream_feed(this.handle, p, n)));
    return JSON.parse(out.json).progress;
  }

  finish() {
    return parse(this.#ops.result(() => this.#ops.x.fh_stream_finish(this.handle)));
  }

  free() {
    try {
      this.#ops.call(() => this.#ops.x.fh_stream_free(this.handle));
    } catch {
      // a poisoned instance has nothing left to free
    }
  }
}
