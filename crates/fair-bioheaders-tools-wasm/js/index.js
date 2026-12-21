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
//
// Pointers and lengths crossing the boundary are unsigned 32-bit values,
// but JavaScript sees a Wasm i32 as signed: every one read from the module
// (an export's result or an import's argument) goes through `u32()`, or an
// address past 2 GiB would turn negative.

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

/** `FH_PL_*` flags of a parent-link call. */
export const PARENT_LINKS = Object.freeze({ REQUIRE_ALL: 1 });

// Bytes per parent in `fh_verify_parent_links`'s descriptor table.
const PARENT_DESCRIPTOR = 20;

/**
 * `FH_FHGM_*` codes of an FHGM call: the `ENABLED` and `EVIDENCE` flags (the reference's
 * `BIOHEADERS_EXPERIMENTAL_FHGM`) and the contracts `NATIVE` (the published
 * 0.1) and `DRAFT` (the historical V7 replay).
 */
export const FHGM = Object.freeze({ ENABLED: 1, EVIDENCE: 4, NATIVE: 0, DRAFT: 1 });

// Bytes per predecessor in `fh_fhgm_check_models`'s descriptor table.
const PREDECESSOR_DESCRIPTOR = 8;

// `genome_c` for a header report without a genome.
const NO_GENOME = -2;
// `fh_container_for_name` for a name that is not UTF-8.
const INVALID_NAME = -3;

// The largest input one call takes: `fh_alloc` refuses more than
// `isize::MAX` on wasm32 (2^31 - 1 bytes).
export const MAX_INPUT_BYTES = 0x7fffffff;

// The largest result document this host decodes: V8's longest string
// (2^29 - 24 UTF-16 units; one UTF-8 byte gives at most one unit, so a
// document of at most this many bytes always fits). A larger one is a
// range error (FH_E_RANGE), freed in the module, and the instance stays
// usable. A SeqCol collection charged at most 1 GiB against
// seqcol_memory_bytes always has a document within this bound (its names
// and records are counted at least twice their share of the document). The
// default seqcol_memory_bytes is 2 GiB, so a collection with more than about
// 512 MiB of names, which the native bindings compute at the default, is
// always FH_E_RANGE here, after the module has done the work; lowering
// seqcol_memory_bytes to 1 GiB (2^30) gives a `rejected` result instead.
export const MAX_RESULT_JSON_BYTES = 536870888;

// The largest binary output (a strip payload, a combine or convert output)
// this host copies out of the module: 2^32 bytes, more than any output
// can be (one module buffer is at most 2^31 - 1 bytes, wasm32's isize::MAX;
// a larger payload is FH_E_RANGE in the module), so by default only a lowered
// bound (`maxResultDataBytes`) refuses one. A larger one is a range error
// (FH_E_RANGE), freed in the module, and the instance stays usable; so is
// an output the JavaScript heap cannot allocate a copy of.
export const MAX_RESULT_DATA_BYTES = 2 ** 32;

const u32 = (x) => x >>> 0;
// Exports whose i32 result is signed (codes); every other number an export
// returns is a pointer, a length, a handle or a version (unsigned).
const SIGNED_RESULTS = new Set(["fh_result_rc", "fh_container_for_name"]);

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
export const WASM_INTERFACE = Object.freeze({ major: 0, minor: 11 });

/** A call failure: `code` is an `FH_E_*` code, `error` its name. */
// A call's options: omitted, or an object (null or a number is an argument
// error, as the other argument checks, not a bare TypeError).
function options(value, what) {
  if (value === undefined) return {};
  if (value === null || typeof value !== "object") throw new FhError(3, `${what}: options must be an object, not ${value === null ? "null" : typeof value}`);
  return value;
}

export class FhError extends Error {
  constructor(code, message, reason = null) {
    super(message);
    this.name = "FhError";
    this.code = code;
    this.error = ERROR_NAMES[code] ?? "unknown";
    // A machine-readable reason for a few failures (interface 0.9:
    // "sequence-changed", a combine stream's second pass that differs from
    // its first), null otherwise.
    this.reason = reason;
  }
}

/**
 * A strip that was rejected (a late header line, a truncated or corrupt
 * gzip member, ...), thrown by `Engine.stripChunks`. Payload may already
 * have gone to the sink: `written_bytes` says how much (it depends on the
 * chunk boundaries), so discard the output. `result` is the full strip
 * result, `diagnostic` its diagnostic.
 */
export class FhStripRejected extends Error {
  constructor(result) {
    super(`strip rejected (${result.diagnostic?.code}): ${result.diagnostic?.message}; ${result.written_bytes} payload bytes were already written`);
    this.name = "FhStripRejected";
    this.result = result;
    this.diagnostic = result.diagnostic;
    this.written_bytes = result.written_bytes;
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
      ptr = u32(ptr);
      randomFill(bytes().subarray(ptr, ptr + u32(len)));
      return ERRNO_SUCCESS;
    },
    environ_sizes_get(countPtr, sizePtr) {
      view().setUint32(u32(countPtr), 0, true);
      view().setUint32(u32(sizePtr), 0, true);
      return ERRNO_SUCCESS;
    },
    environ_get() {
      return ERRNO_SUCCESS;
    },
    clock_time_get(_id, _precision, timePtr) {
      const ns = BigInt(Math.round(performance.timeOrigin + performance.now())) * 1000000n;
      view().setBigUint64(u32(timePtr), ns, true);
      return ERRNO_SUCCESS;
    },
    fd_write(fd, iovs, iovsLen, nwrittenPtr) {
      if (fd !== 1 && fd !== 2) return ERRNO_BADF;
      const dv = view();
      iovs = u32(iovs);
      let written = 0;
      for (let i = 0; i < u32(iovsLen); i++) {
        const p = dv.getUint32(iovs + i * 8, true);
        const n = dv.getUint32(iovs + i * 8 + 4, true);
        state.stderr += decoder.decode(bytes().subarray(p, p + n));
        written += n;
      }
      dv.setUint32(u32(nwrittenPtr), written, true);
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

/**
 * The packaged module. The literal `new URL("./fhcore.wasm", import.meta.url)`
 * is the form bundlers recognise and copy as an asset.
 */
async function bundledModule() {
  const url = new URL("./fhcore.wasm", import.meta.url);
  if (url.protocol === "file:") {
    const { readFile } = await import("node:fs/promises");
    let bytes;
    try {
      bytes = await readFile(url);
    } catch (e) {
      throw new FhError(6, `cannot read the bundled module ${url.href}: ${e.message}`);
    }
    return WebAssembly.compile(bytes);
  }
  const response = await fetch(url);
  if (!response.ok) throw new FhError(6, `cannot fetch the bundled module ${url.href}: HTTP ${response.status}`);
  if (typeof WebAssembly.compileStreaming === "function") {
    // compileStreaming needs the application/wasm content type; fall back to
    // the bytes when the server sends another.
    try {
      return await WebAssembly.compileStreaming(response.clone());
    } catch {
      // fall through
    }
  }
  return WebAssembly.compile(await response.arrayBuffer());
}

function asBytes(data) {
  if (data instanceof Uint8Array) return data;
  if (typeof data === "string") return encoder.encode(data);
  if (data instanceof ArrayBuffer) return new Uint8Array(data);
  if (ArrayBuffer.isView(data)) return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  throw new TypeError("expected a Uint8Array, ArrayBuffer, typed array or string");
}

// True for an ArrayBuffer, or a view on one, that has been detached
// (transferred): its bytes are gone, and `asBytes` would read it as an
// empty chunk (review of #317). A SharedArrayBuffer cannot be detached.
function isDetached(data) {
  const buffer = data instanceof ArrayBuffer ? data : ArrayBuffer.isView(data) ? data.buffer : null;
  if (!(buffer instanceof ArrayBuffer)) return false;
  if (typeof buffer.detached === "boolean") return buffer.detached;
  try {
    buffer.slice(0, 0);
    return false;
  } catch {
    return true;
  }
}

// The argument of `seqcolChunks` and `vitalStatsChunks`: an iterable or an
// async iterable of chunks, not a string (whose iterator would feed its
// characters one by one) (review of #317).
function checkChunks(chunks, where) {
  if (
    chunks === null ||
    chunks === undefined ||
    typeof chunks === "string" ||
    chunks instanceof String ||
    (typeof chunks[Symbol.asyncIterator] !== "function" && typeof chunks[Symbol.iterator] !== "function")
  ) {
    throw new FhError(3, `${where}: chunks must be an iterable or async iterable of bytes (not a string)`);
  }
}

// A sequence chunk of the chunked combine: bytes (a Uint8Array, an
// ArrayBuffer or a typed array), not a string, null or a detached buffer
// (`FhError` 3, before the module is entered).
function chunkBytes(chunk, where) {
  if (chunk === null || chunk === undefined) throw new FhError(3, `${where}: a chunk is ${chunk}`);
  if (typeof chunk === "string" || chunk instanceof String) throw new FhError(3, `${where}: a chunk is a string, not bytes`);
  if (isDetached(chunk)) throw new FhError(3, `${where}: the chunk's buffer is detached`);
  try {
    return asBytes(chunk);
  } catch (e) {
    if (e instanceof TypeError) throw new FhError(3, `${where}: ${e.message}`);
    throw e;
  }
}

function containerCode(c) {
  if (c === undefined || c === null) return CONTAINER.AUTO;
  if (typeof c === "number") {
    // A code is an i32; anything else would be coerced silently (1.5 to 1,
    // NaN to 0, 2^32 + 1 to 1) (review of #315).
    if (!Number.isInteger(c) || c < -(2 ** 31) || c >= 2 ** 31) throw new FhError(3, `container code ${c} is not a 32-bit integer`);
    return c;
  }
  const code = CONTAINER_NAMES[c];
  if (code === undefined) throw new FhError(3, `unknown container ${JSON.stringify(c)}`);
  return code;
}

// A number passed to the module as an i32 (`signed`) or a u32: anything
// else would be coerced silently (1.5 to 1, NaN to 0, 2^32 + 1 to 1).
function int32(value, what, signed) {
  const [lo, hi] = signed ? [-(2 ** 31), 2 ** 31] : [0, 2 ** 32];
  if (typeof value !== "number" || !Number.isInteger(value) || value < lo || value >= hi) {
    throw new FhError(3, `${what} ${String(value)} is not a ${signed ? "32-bit" : "32-bit unsigned"} integer`);
  }
  return value;
}

function opCode(op) {
  if (op === undefined || op === "verify") return OP.VERIFY;
  if (op === "validate") return OP.VALIDATE;
  if (op === OP.VERIFY || op === OP.VALIDATE) return op;
  throw new FhError(3, `unknown operation ${JSON.stringify(op)}`);
}

/**
 * One instance of the module. Calls are synchronous. A trap (an engine
 * panic, running out of memory inside a call) or any other exception that
 * escapes the module while a call runs (a JavaScript stack overflow, which
 * Node reports as a `RangeError`) raises `FhError` with code 9 (`internal`)
 * and the message, and the instance is unusable afterwards (`poisoned`):
 * load a new one. The host's own argument checks (a wrong type, an unknown
 * container, an input over `MAX_INPUT_BYTES`) throw before the module is
 * entered and do not poison it.
 */
export class FhCore {
  /**
   * Instantiate from a `WebAssembly.Module` or the module's bytes; with no
   * argument, the `fhcore.wasm` beside this file (the npm package ships it):
   * read from disk under Node, fetched in a browser.
   */
  static async load(source) {
    let module;
    if (source === undefined) module = await bundledModule();
    else if (source instanceof WebAssembly.Module) module = source;
    else module = await WebAssembly.compile(asBytes(source));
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
    const major = this.#call(() => this.#x.fh_wasm_interface_major());
    const minor = this.#call(() => this.#x.fh_wasm_interface_minor());
    // While the major is 0 the minor is the compatibility unit
    // (contracts/wasm-interface.md, Versioning).
    if (major !== WASM_INTERFACE.major || (major === 0 && minor !== WASM_INTERFACE.minor)) {
      throw new FhError(
        8,
        `Wasm interface ${major}.${minor}; this host speaks ${WASM_INTERFACE.major}.${WASM_INTERFACE.minor}`,
      );
    }
  }

  /** The largest result document decoded: `MAX_RESULT_JSON_BYTES` unless lowered. */
  get maxResultJsonBytes() {
    return this.#maxResultJsonBytes;
  }

  /** Lower the result bound (tests do); it cannot be raised past `MAX_RESULT_JSON_BYTES`. */
  set maxResultJsonBytes(n) {
    if (!Number.isSafeInteger(n) || n < 0 || n > MAX_RESULT_JSON_BYTES) {
      throw new RangeError(`maxResultJsonBytes must be an integer from 0 to ${MAX_RESULT_JSON_BYTES}`);
    }
    this.#maxResultJsonBytes = n;
  }

  /** The largest binary output copied out: `MAX_RESULT_DATA_BYTES` unless lowered. */
  get maxResultDataBytes() {
    return this.#maxResultDataBytes;
  }

  /** Lower the output bound (tests do); it cannot be raised past `MAX_RESULT_DATA_BYTES`. */
  set maxResultDataBytes(n) {
    if (!Number.isSafeInteger(n) || n < 0 || n > MAX_RESULT_DATA_BYTES) {
      throw new RangeError(`maxResultDataBytes must be an integer from 0 to ${MAX_RESULT_DATA_BYTES}`);
    }
    this.#maxResultDataBytes = n;
  }

  /** The module's linear memory in bytes (it grows, and never shrinks). */
  get memoryBytes() {
    return this.#x.memory.buffer.byteLength;
  }

  #x;
  #state;
  #maxResultJsonBytes = MAX_RESULT_JSON_BYTES;
  #maxResultDataBytes = MAX_RESULT_DATA_BYTES;

  // Run `f`, which enters the module. Whatever escapes it poisons the
  // instance: the module may have been left mid-call. (`FhError`s thrown
  // inside `f` are the host's own and pass through.)
  #call(f) {
    if (this.poisoned) throw new FhError(5, "the instance trapped earlier and cannot be used");
    try {
      return f();
    } catch (e) {
      if (e instanceof FhError) throw e;
      this.poisoned = true;
      const message = this.#state.stderr.trim() || `${e?.name ?? "Error"}: ${e?.message ?? String(e)}`;
      this.#state.stderr = "";
      throw new FhError(9, `internal error: ${message}`);
    }
  }

  // Copy `data` into module memory, run `f(ptr, len)`, free the copy.
  #withBytes(data, f) {
    const b = asBytes(data);
    const p = this.#copyIn(b);
    try {
      return f(p, b.length);
    } finally {
      this.#release(p, b.length);
    }
  }

  // A copy of the bytes `b` in module memory (0 when empty); free it with
  // `#release`.
  #copyIn(b) {
    const len = b.length;
    if (len === 0) return 0;
    if (len > MAX_INPUT_BYTES) {
      throw new FhError(4, `an input of ${len} bytes is over the ${MAX_INPUT_BYTES}-byte limit of one call`);
    }
    const p = u32(this.#call(() => this.#x.fh_alloc(len)));
    if (p === 0) {
      throw new FhError(4, `the module cannot allocate ${len} bytes for an input (out of linear memory)`);
    }
    try {
      new Uint8Array(this.#x.memory.buffer, p, len).set(b);
    } catch (e) {
      this.#release(p, len);
      throw e;
    }
    return p;
  }

  #release(p, len) {
    if (p !== 0 && !this.poisoned) this.#call(() => this.#x.fh_free(p, len));
  }

  /** Read and free a result: `{ rc, json, data, handle }`. */
  #take(r) {
    const x = this.#x;
    return this.#call(() => {
      try {
        const rc = x.fh_result_rc(r);
        const mem = () => new Uint8Array(x.memory.buffer);
        const jp = u32(x.fh_result_json_ptr(r));
        const jn = u32(x.fh_result_json_len(r));
        if (jn > this.#maxResultJsonBytes) {
          const bound =
            this.#maxResultJsonBytes === MAX_RESULT_JSON_BYTES
              ? "the longest JavaScript string"
              : "this host's lowered result bound";
          throw new FhError(
            4,
            `the result document is ${jn} bytes, over the ${this.#maxResultJsonBytes}-byte limit of ${bound}`,
          );
        }
        let json;
        try {
          json = utf8.decode(mem().subarray(jp, jp + jn));
        } catch (e) {
          // The string could not be allocated: the host's condition, raised
          // after the module returned, so the instance is not mid-call.
          if (!(e instanceof RangeError)) throw e;
          throw new FhError(4, `the result document of ${jn} bytes cannot be decoded: ${e.message}`);
        }
        const dp = u32(x.fh_result_data_ptr(r));
        const dn = u32(x.fh_result_data_len(r));
        if (dn > this.#maxResultDataBytes) {
          throw new FhError(4, `the result's output is ${dn} bytes, over the ${this.#maxResultDataBytes}-byte limit of this host`);
        }
        let data;
        try {
          data = mem().slice(dp, dp + dn);
        } catch (e) {
          // The copy could not be allocated: the host's condition, raised
          // after the module returned, so the instance is not mid-call.
          if (!(e instanceof RangeError)) throw e;
          throw new FhError(4, `the result's output of ${dn} bytes cannot be copied out of the module: ${e.message}`);
        }
        return { rc, json, data, handle: u32(x.fh_result_handle(r)) };
      } finally {
        x.fh_result_free(r);
      }
    });
  }

  /** Run a result-returning call; throw `FhError` on a call failure. */
  #result(f) {
    const out = this.#take(this.#call(f));
    if (out.rc !== 0) {
      const failure = JSON.parse(out.json);
      throw new FhError(out.rc, failure.message, failure.reason ?? null);
    }
    return out;
  }

  /**
   * The raw call, for parity tests and low-level use: each Uint8Array
   * argument is copied in and passed as `(ptr, len)`, numbers pass through.
   * Returns `{ rc, json, data, handle }` and never throws on an rc.
   */
  raw(name, ...args) {
    this.#export(name);
    const go = (i, flat) => {
      if (i === args.length) return this.#take(this.#call(() => this.#x[name](...flat)));
      const a = args[i];
      if (typeof a === "number") return go(i + 1, [...flat, a]);
      return this.#withBytes(a, (p, n) => go(i + 1, [...flat, p, n]));
    };
    return go(0, []);
  }

  /**
   * Call an export that does not return a result handle (`fh_alloc`, the
   * `*_free` functions, ...) with numeric arguments; returns its value as
   * the module gave it (a pointer or length as an unsigned number).
   */
  rawNumber(name, ...args) {
    const f = this.#export(name);
    const v = this.#call(() => f(...args));
    return SIGNED_RESULTS.has(name) ? v : typeof v === "number" ? u32(v) : v;
  }

  /** `rawNumber` for the exports that return nothing. */
  rawVoid(name, ...args) {
    this.rawNumber(name, ...args);
  }

  #export(name) {
    const f = this.#x[name];
    if (typeof f !== "function") throw new FhError(3, `the module has no export ${JSON.stringify(name)}`);
    return f;
  }

  /**
   * The raw parent-link call (`fh_verify_parent_links`), for parity tests and
   * low-level use: `parents` is an array of `{ label, container, data }`
   * (`label` a string or bytes, `container` an `FH_C_*` code or name,
   * default auto). Each label and data buffer is copied in (the same data
   * object given more than once, or as the target too, is copied once) and
   * the descriptor table is built and copied in; all are freed when the call
   * returns. Returns `{ rc, json, data, handle }` and never throws on an rc.
   */
  rawParentLinks(engineHandle, targetContainer, target, parents, flags) {
    const f = this.#export("fh_verify_parent_links");
    if (!Array.isArray(parents)) throw new TypeError("parents must be an array");
    const tc = containerCode(targetContainer);
    const entries = parents.map((p, i) => {
      if (p === null || typeof p !== "object") throw new TypeError(`parent ${i} must be an object`);
      return { label: asBytes(p.label ?? ""), container: containerCode(p.container), data: p.data };
    });
    const held = [];
    const copied = new Map();
    const hold = (b) => {
      const p = this.#copyIn(b);
      held.push([p, b.length]);
      return p;
    };
    const holdData = (data) => {
      const b = asBytes(data);
      if (typeof data !== "object" || data === null) return [hold(b), b.length];
      let p = copied.get(data);
      if (p === undefined) {
        p = hold(b);
        copied.set(data, p);
      }
      return [p, b.length];
    };
    try {
      const [tp, tn] = holdData(target);
      const table = new Uint8Array(PARENT_DESCRIPTOR * entries.length);
      const view = new DataView(table.buffer);
      entries.forEach((e, i) => {
        const at = i * PARENT_DESCRIPTOR;
        const [dp, dn] = holdData(e.data);
        view.setUint32(at, hold(e.label), true);
        view.setUint32(at + 4, e.label.length, true);
        view.setInt32(at + 8, e.container, true);
        view.setUint32(at + 12, dp, true);
        view.setUint32(at + 16, dn, true);
      });
      const dp = hold(table);
      return this.#take(this.#call(() => f(engineHandle, tc, tp, tn, dp, table.length, flags)));
    } finally {
      for (const [p, n] of held) this.#release(p, n);
    }
  }

  /**
   * The raw FHGM call (`fh_fhgm_check_models`), for parity tests and
   * low-level use: `data` the carrier's bytes, `predecessors` an array of
   * the prior snapshots' bytes, `contract` an `FHGM` contract code and
   * `flags` combines `FHGM.ENABLED` and `FHGM.EVIDENCE` (both passed through, so the module judges
   * them; each must be a 32-bit integer). Each buffer is copied in once (the
   * same object given more than once, or as the carrier too, is copied
   * once) and the descriptor table is built and copied in; all are freed
   * when the call returns. Returns `{ rc, json, data, handle }` and never
   * throws on an rc.
   */
  rawFhgm(engineHandle, data, predecessors, contract, flags) {
    const f = this.#export("fh_fhgm_check_models");
    if (!Array.isArray(predecessors)) throw new FhError(3, "predecessors must be an array");
    int32(contract, "contract", true);
    int32(flags, "flags", false);
    // By index, so a hole in a sparse array is refused as undefined is
    // (`map` would skip it), and a value that is not bytes is an argument
    // error, not a TypeError.
    const bytesOf = (v, what) => {
      if (v === null || v === undefined) throw new FhError(3, `${what} is ${v}`);
      try {
        return asBytes(v);
      } catch (e) {
        if (e instanceof TypeError) throw new FhError(3, `${what}: ${e.message}`);
        throw e;
      }
    };
    const views = [];
    for (let i = 0; i < predecessors.length; i++) views.push(bytesOf(predecessors[i], `predecessor ${i}`));
    const carrier = bytesOf(data, "data");
    const held = [];
    const copied = new Map();
    const hold = (source, b) => {
      const keyed = source !== null && typeof source === "object";
      if (keyed && copied.has(source)) return copied.get(source);
      const p = this.#copyIn(b);
      held.push([p, b.length]);
      if (keyed) copied.set(source, p);
      return p;
    };
    try {
      const dp = hold(data, carrier);
      const table = new Uint8Array(PREDECESSOR_DESCRIPTOR * views.length);
      const view = new DataView(table.buffer);
      views.forEach((b, i) => {
        view.setUint32(i * PREDECESSOR_DESCRIPTOR, hold(predecessors[i], b), true);
        view.setUint32(i * PREDECESSOR_DESCRIPTOR + 4, b.length, true);
      });
      const tp = hold(null, table);
      return this.#take(this.#call(() => f(engineHandle, dp, carrier.length, tp, table.length, contract, flags)));
    } finally {
      for (const [p, n] of held) this.#release(p, n);
    }
  }

  /** `FH_C_*` of a genome path, as the reference reads it (-1 unsupported). */
  containerForName(name) {
    const c = this.#withBytes(name, (p, n) => this.#call(() => this.#x.fh_container_for_name(p, n)));
    if (c === INVALID_NAME) throw new FhError(3, "name is not UTF-8");
    return c;
  }

  /**
   * A new engine. `options`: `{ profile, limits, raise_limits, draft_lanes }`
   * (limit names as in `LimitKind`, e.g. `header_bytes`); the default profile is `family-1`.
   */
  engine(options) {
    const text = options === undefined ? "" : JSON.stringify(options);
    const out = this.#withBytes(text, (p, n) => this.#result(() => this.#x.fh_engine_new(p, n)));
    return new Engine(this, out.handle, {
      call: (f) => this.#call(f),
      poisoned: () => this.poisoned,
      result: (f) => this.#result(f),
      withBytes: (d, f) => this.#withBytes(d, f),
      copyIn: (b) => this.#copyIn(b),
      release: (p, n) => this.#release(p, n),
      x: this.#x,
    });
  }
}

// `JSON.parse` of the result, with the exact text as `.json`. The parsed
// value is a convenience view and is lossy in two ways: numbers past 2^53
// and decimals are rounded to doubles, and an object's integer-like keys
// ("1", "10") are moved ahead of its other keys (JavaScript property
// order). Metadata keeps its source order and exact numbers only in
// `.json`; parse that with a lossless JSON reader when either matters.
function parse(out) {
  const value = JSON.parse(out.json);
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
  verify(data, opts) {
    const { op, container } = options(opts, "verify");
    const o = opCode(op);
    const c = containerCode(container);
    return parse(
      this.#ops.withBytes(data, (p, n) => this.#ops.result(() => this.#ops.x.fh_verify_bytes(this.handle, o, c, p, n))),
    );
  }

  /** `verify(data, { op: "validate", ... })`. */
  validate(data, opts) {
    const { container } = options(opts, "validate");
    return this.verify(data, { op: "validate", container });
  }

  /**
   * A chunked read, for inputs not held whole. Its memory is bounded
   * (interface 0.10): the module holds the header block (or a metadata
   * file), never the sequence; memory that runs out is `FhError` 4 (range),
   * which finishes the stream, and the instance stays usable.
   */
  stream(opts) {
    const { op, container } = options(opts, "stream");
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
  async verifyChunks(chunks, opts) {
    const stream = this.stream(opts);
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
   * A chunked strip, in bounded memory: `pieces(chunk)` yields the payload
   * the chunk releases (at most about 2 MiB per piece, whatever the
   * compression ratio), `finish()` returns the strip result with the last
   * bytes as `payload`. See `StripStream`.
   */
  stripStream(opts) {
    const { container } = options(opts, "stripStream");
    const c = containerCode(container);
    const out = this.#ops.result(() => this.#ops.x.fh_strip_stream_new(this.handle, c));
    return new StripStream(out.handle, this.#ops);
  }

  /**
   * Strip an async (or sync) iterable of chunks, handing each released
   * payload piece (at most about 2 MiB) to `onPayload(piece)` as it comes.
   * `onPayload` is awaited before the next piece is made, so return a
   * promise that settles when the sink has taken the piece (for a Node
   * stream, when `write` returns true or after `"drain"`); a function that
   * returns at once lets a slow sink queue the whole payload.
   *
   * Returns the strip result (without `payload`: every byte went to
   * `onPayload`) when the status is `stripped`. A rejection (a late header
   * line, or a truncated or corrupt gzip member, which only the end of the
   * input reveals) throws `FhStripRejected` after payload may already have
   * gone to `onPayload` (its `written_bytes`): write to a temporary file and
   * rename it only on success.
   */
  async stripChunks(chunks, onPayload, opts) {
    const stream = this.stripStream(opts);
    let result;
    try {
      for await (const chunk of chunks) {
        for (const piece of stream.pieces(chunk)) await onPayload(piece);
        if (stream.rejected) break;
      }
      result = stream.finish();
      if (result.payload.length > 0) await onPayload(result.payload);
      delete result.payload;
    } finally {
      stream.free();
    }
    if (result.status !== "stripped") throw new FhStripRejected(result);
    return result;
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

  /**
   * Strip the header block of one input held whole: the JSON result plus
   * `payload`, a Uint8Array (empty when rejected: this strip is
   * all-or-nothing, and `written_bytes` is 0).
   */
  strip(data, opts) {
    const { container } = options(opts, "strip");
    const c = containerCode(container);
    const out = this.#ops.withBytes(data, (p, n) => this.#ops.result(() => this.#ops.x.fh_strip_bytes(this.handle, c, p, n)));
    const value = parse(out);
    value.payload = out.data;
    return value;
  }

  /**
   * The GA4GH sequence collection of a FASTA held whole (its FHR header
   * skipped, gzip/BGZF decoded): `{ status, digest, level1, names, lengths,
   * sequences, warnings, message, diagnostic }`. `status` is `computed`,
   * `rejected` (a framing `diagnostic`, or `LIMIT.seqcol-memory-bytes` when the
   * collection would hold more than the engine's `seqcol_memory_bytes` limit) or
   * `not-utf8` (`message`).
   */
  seqcol(data) {
    return parse(this.#ops.withBytes(data, (p, n) => this.#ops.result(() => this.#ops.x.fh_seqcol_bytes(this.handle, p, n))));
  }

  /**
   * A chunked SeqCol: `feed(chunk)` returns "need-more" or "rejected",
   * `finish()` the SeqCol result. Each feed runs synchronously until its
   * whole chunk is digested, which for a highly compressed chunk can take a
   * while: feed modest chunks (64 KiB to a few MiB).
   */
  seqcolStream() {
    const out = this.#ops.result(() => this.#ops.x.fh_seqcol_stream_new(this.handle));
    return new SeqColStream(out.handle, this.#ops);
  }

  /**
   * The SeqCol of an async (or sync) iterable of chunks: the same result as
   * `seqcol` on their concatenation, in memory bounded by the chunk size
   * and the collection's arrays. Each chunk is digested synchronously (see
   * `seqcolStream`): use modest chunks.
   */
  async seqcolChunks(chunks) {
    checkChunks(chunks, "seqcolChunks");
    const stream = this.seqcolStream();
    try {
      for await (const chunk of chunks) {
        if (stream.feed(chunk) === "rejected") break;
      }
      return stream.finish();
    } finally {
      stream.free();
    }
  }

  /**
   * `vitalStats` of a FASTA held whole: `{ status, total_base_pairs,
   * number_contigs, number_scaffolds, contig_nx, scaffold_nx,
   * gc_hundredths, warnings, message, diagnostic }`. `status` is `computed`,
   * `rejected` (a framing `diagnostic`) or `no-stats` (`message`).
   */
  vitalStats(data) {
    return parse(this.#ops.withBytes(data, (p, n) => this.#ops.result(() => this.#ops.x.fh_vital_stats_bytes(this.handle, p, n))));
  }

  /**
   * A chunked vitalStats (interface 0.8): `feed(chunk)` returns "need-more"
   * or "complete" (the verdict, a rejection or no statistics, is known:
   * later chunks are ignored), `finish()` the vitalStats result, as
   * `vitalStats` gives for the concatenated chunks however they are split.
   * The module holds one 1 MiB window of the decompressed input and the
   * contig and scaffold length lists (8 bytes a length, up to about 16
   * after a list doubles and about 24 while it moves), never the file, so a
   * file of any size (past 4 GiB too) can be read. Each feed runs
   * synchronously until its whole chunk is read: feed modest chunks (64 KiB
   * to a few MiB). Memory that runs out is `FhError` 4 (range): the stream
   * is then finished (later calls `FhError` 5) and the instance usable.
   */
  vitalStatsStream() {
    const out = this.#ops.result(() => this.#ops.x.fh_vital_stats_stream_new(this.handle));
    return new VitalStatsStream(out.handle, this.#ops);
  }

  /**
   * The vitalStats of an async (or sync) iterable of chunks (a Node
   * stream, a `ReadableStream`, an array): the same result as `vitalStats`
   * on their concatenation, in memory bounded by the chunk size, one 1 MiB
   * window and the length lists. Reading stops once the verdict is known.
   */
  async vitalStatsChunks(chunks) {
    checkChunks(chunks, "vitalStatsChunks");
    const stream = this.vitalStatsStream();
    try {
      for await (const chunk of chunks) {
        if (stream.feed(chunk) === "complete") break;
      }
      return stream.finish();
    } finally {
      stream.free();
    }
  }

  /**
   * Combine FHR metadata with a sequence file held whole (any existing
   * header is replaced and the checksum stamped), as the C ABI's
   * `fh_engine_combine_bytes` and PyO3 `combine_bytes`:
   * `combine(metadata, sequence, { metadataContainer, container })`.
   * `metadataContainer` is `metadata-yaml`, `metadata-json` or a sequence
   * container whose header is read; `container` is the sequence's (`fasta`,
   * `fhp-fasta`, `gfa` or `gff3`); neither may be `auto`. The sequence may
   * be gzip/BGZF; the output is plain. Restamping a file is this call with
   * the file as both inputs.
   *
   * Returns `{ status, header_type, checksum, output_bytes, warnings,
   * diagnostic }` plus `output`, a Uint8Array (null when rejected). `status`
   * is `written`, or `rejected` with one `diagnostic` (the metadata did not
   * read, its family does not fit the container, the sequence's framing
   * failed, or the stamped record is invalid). The module holds both inputs
   * and the output (about the stripped sequence) at once, one copy of an
   * input passed as both (restamping holds the file and its output).
   * The output buffer and working room for the rest of the call (reading
   * the metadata, the header, framing) are reserved first; memory that runs
   * out there is `FhError` 4 (range), and the instance stays usable. The
   * room is measured, not a bound: metadata of a shape it did not cover can
   * still run out where it traps (see the README's memory section).
   */
  combine(metadata, sequence, opts) {
    const { metadataContainer, container } = options(opts, "combine");
    const ops = this.#ops;
    const mc = containerCode(metadataContainer);
    const sc = containerCode(container);
    const m = metadata === sequence ? null : asBytes(metadata);
    const s = asBytes(sequence);
    const same =
      m === null || (m.buffer === s.buffer && m.byteOffset === s.byteOffset && m.byteLength === s.byteLength);
    const out = same
      ? ops.withBytes(s, (p, n) => ops.result(() => ops.x.fh_combine_bytes(this.handle, mc, p, n, sc, p, n)))
      : ops.withBytes(m, (mp, mn) =>
          ops.withBytes(s, (sp, sn) => ops.result(() => ops.x.fh_combine_bytes(this.handle, mc, mp, mn, sc, sp, sn))),
        );
    return written(out);
  }

  /**
   * A chunked combine (interface 0.9): the sequence is fed twice, once to
   * hash it (`hash(chunk)`, then `endHash()`) and once to write it
   * (`pieces(chunk)` or `write(chunk)`, then `finish()`), as the native
   * `combine_path` reads its file twice. The output is `combine`'s for the
   * same sequence however either pass is split (the passes may be split
   * differently): the header comes out with the first bytes of pass 2.
   * `metadata` (bytes or a string, held whole) and the options are
   * `combine`'s. The module never holds the sequence: memory is the record
   * and its headers, the header lines the framer holds, the gzip decoder
   * and one call's output (about 1 MiB, at most about 2 MiB, whatever the
   * compression ratio), so a sequence of any size (past 4 GiB too) can be
   * combined. See `CombineStream`.
   */
  combineStream(metadata, opts) {
    const { metadataContainer, container } = options(opts, "combineStream");
    const ops = this.#ops;
    const mc = containerCode(metadataContainer);
    const sc = containerCode(container);
    if (metadata === null || metadata === undefined) throw new FhError(3, `combineStream: metadata is ${metadata}`);
    if (isDetached(metadata)) throw new FhError(3, "combineStream: the metadata's buffer is detached");
    let m;
    try {
      m = asBytes(metadata);
    } catch (e) {
      if (e instanceof TypeError) throw new FhError(3, `combineStream: metadata: ${e.message}`);
      throw e;
    }
    const out = ops.withBytes(m, (p, n) => ops.result(() => ops.x.fh_combine_stream_new(this.handle, mc, p, n, sc)));
    return new CombineStream(out.handle, ops, JSON.parse(out.json).progress === "rejected");
  }

  /**
   * Combine metadata with a sequence read twice in chunks: `sequence()` is
   * called once per pass and returns an iterable or async iterable of
   * bytes (`() => fs.createReadStream(path)`, say); each output piece goes
   * to `onOutput(piece)`, awaited before the next is made (see
   * `stripChunks`). Returns `combine`'s result without `output`. Output
   * starts only once pass 1 has ended and the stamped header is valid; a
   * rejection in pass 1 (or of the metadata) writes nothing. A second pass
   * that differs from the first (the file changed between the reads)
   * throws `FhError` 3 at the end, and one that frames differently ends
   * `rejected`, both after output went to `onOutput`: write to a temporary
   * file and keep it only when the status is `written`.
   */
  async combineChunks(metadata, sequence, onOutput, opts) {
    if (typeof sequence !== "function") throw new FhError(3, "combineChunks: sequence must be a function returning the chunks of one pass");
    if (typeof onOutput !== "function") throw new FhError(3, "combineChunks: onOutput must be a function");
    const stream = this.combineStream(metadata, opts);
    try {
      if (!stream.rejected) {
        const chunks = sequence();
        checkChunks(chunks, "combineChunks: the first pass");
        for await (const chunk of chunks) {
          if (stream.hash(chunk) === "rejected") break;
        }
      }
      if (stream.endHash() === "write") {
        const chunks = sequence();
        checkChunks(chunks, "combineChunks: the second pass");
        for await (const chunk of chunks) {
          for (const piece of stream.pieces(chunk)) await onOutput(piece);
          if (stream.rejected) break;
        }
      }
      const result = stream.finish();
      if (result.output !== null && result.output.length > 0) await onOutput(result.output);
      delete result.output;
      return result;
    } finally {
      stream.free();
    }
  }

  /**
   * Convert FHR metadata held whole to another form, as the C ABI's
   * `fh_engine_convert_bytes` and PyO3 `convert_bytes`:
   * `convert(data, { from, to })`. `from` is any container but `auto` (a
   * sequence container reads that file's header); `to` is `metadata-yaml`,
   * `metadata-json`, `fasta`, `fhp-fasta`, `gfa` or `gff3` (a header block,
   * after `##gff-version 3` for GFF3). The record is validated, not
   * stamped. Returns the same shape as `combine` (`checksum` null).
   */
  convert(data, opts) {
    const { from, to } = options(opts, "convert");
    const ops = this.#ops;
    const fc = containerCode(from);
    const tc = containerCode(to);
    return written(ops.withBytes(data, (p, n) => ops.result(() => ops.x.fh_convert_bytes(this.handle, fc, p, n, tc))));
  }

  /**
   * A chunked convert (interface 0.10): `convert` of the concatenated
   * chunks, for a sequence file not held whole: `convertStream({ from, to
   * })` with `convert`'s options; `feed(chunk)` consumes the whole chunk
   * and answers "need-more", or "complete" once the read has failed (the
   * convert is rejected; later chunks are not read); `finish()` returns
   * `convert`'s result. The module holds the header block (or a metadata
   * file), never the sequence. See `ConvertStream`.
   */
  convertStream(opts) {
    const { from, to } = options(opts, "convertStream");
    const fc = containerCode(from);
    const tc = containerCode(to);
    const out = this.#ops.result(() => this.#ops.x.fh_convert_stream_new(this.handle, fc, tc));
    return new ConvertStream(out.handle, this.#ops);
  }

  /**
   * Convert an async (or sync) iterable of chunks (a Node stream, a
   * `ReadableStream`, an array): `convert` of their concatenation, in
   * memory bounded by the chunk size and the header block. Reading stops
   * once the read has failed.
   */
  async convertChunks(chunks, opts) {
    checkChunks(chunks, "convertChunks");
    const stream = this.convertStream(opts);
    try {
      for await (const chunk of chunks) {
        if (stream.feed(chunk) === "complete") break;
      }
      return stream.finish();
    } finally {
      stream.free();
    }
  }

  /**
   * Verify the target's `derivedFrom` parent claims (rule C3) against
   * candidate parent files held whole, as the C ABI's
   * `fh_engine_verify_parent_links` and PyO3 `verify_parent_links`:
   * `verifyParentLinks(target, [{ label, data, container }], { requireAll,
   * targetContainer })`. Each parent's identity in the result is its index
   * in `parents`; `label` (a string, display text only, need not be unique)
   * is echoed verbatim and escaped in messages. Containers default to
   * `auto` (sniffed from content, never from the label); parents and target
   * may be gzip/BGZF. `requireAll` reports unchecked claims as failures.
   *
   * Returns `{ status, require_all, claims, parents, target, diagnostics,
   * notices }`: `status` is `pass`, `fail` or `not-run` (never `pass`
   * unless every claim matched); each claim has its `verdict`, `reason` and
   * the parent indices it names; each parent its `disposition`, the first
   * error (`code`, `message`) of an unchecked one, its own verify `report`
   * and `reference`, the view of the reference reader (Tools-Python
   * `cli._parent`) with `status` (`read`, `unread`, `raised`, `limit`) and
   * `exact` (whether a reason or message is the reference's own text);
   * `target` is the target's report. A match confirms file identity only.
   *
   * More parents than the engine's `parent_link_parents` limit or a label
   * over `parent_link_label_bytes` (4096 each, raisable with
   * `raise_limits`) is `FhError` 3. The module holds the target and every
   * parent at once (one copy of a buffer passed twice), and reserves
   * working room before each input and for the result; memory that runs
   * out is `FhError` 4 (range), and the instance stays usable.
   */
  verifyParentLinks(target, parents, opts) {
    const { requireAll = false, targetContainer } = options(opts, "verifyParentLinks");
    const flags = requireAll ? PARENT_LINKS.REQUIRE_ALL : 0;
    const out = this.core.rawParentLinks(this.handle, targetContainer, target, parents, flags);
    if (out.rc !== 0) throw new FhError(out.rc, JSON.parse(out.json).message);
    return parse(out);
  }

  /**
   * Run the selected FHGM model checks over one carrier's exact bytes, as
   * Tools-Python `bioheaders.fhgm.check_models(data, predecessors)`, the
   * C ABI's `fh_engine_fhgm_check_models` and PyO3 `fhgm_check_models`:
   * `fhgmCheckModels(data, predecessors, { enabled, contract })`. `data` is
   * the carrier as the reference's library receives it (already
   * decompressed); `predecessors` (default none) are prior snapshots' bytes,
   * the only history a revision pointer resolves against. The engine reads
   * no environment: `enabled` (a boolean, default false) is the reference's
   * `BIOHEADERS_EXPERIMENTAL_FHGM`, and `contract` (`"native"`, the default,
   * the published 0.1, or `"draft"`, the historical V7 replay) its
   * `BIOHEADERS_FHGM_CONTRACT`. A closed lane is a `lane` result with the
   * reference's text.
   *
   * Returns `{ status, report, inexact, divergences, message, raised,
   * diagnostic }`: `status` is `report` (a layered report: `model`,
   * `header`, `feature` `pass`/`reject`/`not-run`, `checksum`
   * `verify`/`stale`/`not-run`, `rule`, `reason`, `rules` B1 and K1..K6,
   * `pointers`, `snapshots`, `lines` and the rest of Tools-Python
   * `FHGMReport`; a model-rule rejection is inside it), `lane` (`message`),
   * `raised` (the reference raises reading the carrier or a predecessor:
   * `raised` is `{ type, message, exact }`) or `limit` (an engine limit:
   * `diagnostic`). A caller that must behave as the reference trusts a
   * report only when `inexact` and `divergences` are empty, and a raise only
   * when `raised.exact` is true and `divergences` is empty.
   *
   * The module holds the carrier and every predecessor at once (one copy of
   * a buffer given twice) and reserves working room before each step that
   * grows with them; memory that runs out is `FhError` 4 (range), and the
   * instance stays usable.
   */
  fhgmCheckModels(data, predecessors = [], opts) {
    const settings = options(opts, "fhgmCheckModels");
    for (const key of Reflect.ownKeys(settings)) {
      if (key !== "enabled" && key !== "contract") {
        throw new FhError(3, `fhgmCheckModels: unknown option ${String(key)}`);
      }
    }
    const { enabled = false, contract = "native" } = settings;
    if (typeof enabled !== "boolean") throw new FhError(3, `fhgmCheckModels: enabled must be a boolean, not ${typeof enabled}`);
    const codes = { native: FHGM.NATIVE, draft: FHGM.DRAFT };
    if (typeof contract !== "string" || !Object.hasOwn(codes, contract)) {
      throw new FhError(3, `fhgmCheckModels: unknown contract ${JSON.stringify(contract)} (use "native" or "draft")`);
    }
    const out = this.core.rawFhgm(this.handle, data, predecessors, codes[contract], enabled ? FHGM.ENABLED | FHGM.EVIDENCE : 0);
    if (out.rc !== 0) throw new FhError(out.rc, JSON.parse(out.json).message);
    return parse(out);
  }

  /** Release the engine (streams made from it stay usable). */
  free() {
    if (!this.core.poisoned) this.#ops.call(() => this.#ops.x.fh_engine_free(this.handle));
  }
}

// A combine/convert result with its output (null when rejected), as the
// PyO3 dict's `output`.
function written(out) {
  const value = parse(out);
  value.output = value.status === "written" ? out.data : null;
  return value;
}

/** A chunked SeqCol. `feed()` consumes the whole chunk and returns "need-more" or "rejected". */
export class SeqColStream {
  constructor(handle, ops) {
    this.handle = handle;
    this.#ops = ops;
  }

  #ops;

  feed(chunk) {
    const ops = this.#ops;
    if (isDetached(chunk)) throw new FhError(3, "SeqColStream.feed: the chunk's buffer is detached");
    const out = ops.withBytes(chunk, (p, n) => ops.result(() => ops.x.fh_seqcol_stream_feed(this.handle, p, n)));
    return JSON.parse(out.json).progress;
  }

  finish() {
    return parse(this.#ops.result(() => this.#ops.x.fh_seqcol_stream_finish(this.handle)));
  }

  free() {
    // A poisoned instance has nothing left to free; any other failure is
    // the caller's to see.
    if (this.#ops.poisoned()) return;
    this.#ops.call(() => this.#ops.x.fh_stream_free(this.handle));
  }
}

/**
 * A chunked vitalStats (interface 0.8). `feed()` consumes the whole chunk
 * and returns "need-more" or "complete" (the verdict is known; later feeds
 * read nothing and answer "complete" again); `finish()` returns the
 * vitalStats result. A chunk that is not bytes (a Uint8Array, an
 * ArrayBuffer, a typed array or a string; not a detached buffer) is
 * `FhError` 3, before the module is entered. A call failure (`FhError` 4 when memory runs out) finishes
 * the stream: later calls are `FhError` 5 (state), after `free()` `FhError`
 * 2 (invalid handle); `free()` twice is harmless. A chunk that cannot be
 * copied into the module (`FhError` 4) leaves the stream as it was.
 */
export class VitalStatsStream {
  constructor(handle, ops) {
    this.handle = handle;
    this.#ops = ops;
  }

  #ops;

  feed(chunk) {
    const ops = this.#ops;
    let b;
    try {
      if (chunk === null || chunk === undefined) throw new TypeError(`a chunk is ${chunk}`);
      if (isDetached(chunk)) throw new TypeError("the chunk's buffer is detached");
      b = asBytes(chunk);
    } catch (e) {
      if (e instanceof TypeError) throw new FhError(3, `VitalStatsStream.feed: ${e.message}`);
      throw e;
    }
    const out = ops.withBytes(b, (p, n) => ops.result(() => ops.x.fh_vital_stats_stream_feed(this.handle, p, n)));
    return JSON.parse(out.json).progress;
  }

  finish() {
    return parse(this.#ops.result(() => this.#ops.x.fh_vital_stats_stream_finish(this.handle)));
  }

  free() {
    // A poisoned instance has nothing left to free; any other failure is
    // the caller's to see.
    if (this.#ops.poisoned()) return;
    this.#ops.call(() => this.#ops.x.fh_stream_free(this.handle));
  }
}

/**
 * A chunked combine (interface 0.9). Pass 1: `hash(chunk)` consumes the
 * whole chunk and returns "need-more" or "rejected"; `endHash()` computes
 * the checksum and validates the stamped header and returns "write" or
 * "rejected". Pass 2: `pieces(chunk)` (a generator, as `StripStream`'s)
 * copies the chunk in once and yields the output it releases, one module
 * call per piece of at most about 2 MiB (the header first); `write(chunk)`
 * is the same, concatenated. `finish()` returns `combine`'s result, its
 * `output` the last bytes (null when rejected).
 *
 * A rejection is a result: `rejected` turns true, later calls of the pass
 * answer "rejected", and `finish()` returns the `rejected` result. A second
 * pass that differs from the first is `FhError` 3 at `finish()` (discard
 * the output). Calls out of order (`write` before `endHash`, `hash` after
 * it) are `FhError` 5. A chunk that is not bytes (null, a string, a
 * number, a detached buffer) is `FhError` 3, before the module is entered.
 * A call failure (`FhError` 4 when memory runs out) finishes the stream:
 * later calls are `FhError` 5, after `free()` `FhError` 2; `free()` twice
 * is harmless. A chunk that cannot be copied into the module (`FhError` 4)
 * leaves the stream as it was.
 */
export class CombineStream {
  constructor(handle, ops, rejected) {
    this.handle = handle;
    this.rejected = rejected;
    this.#ops = ops;
  }

  #ops;

  /** Pass 1: hash `chunk` (all of it). */
  hash(chunk) {
    const ops = this.#ops;
    const b = chunkBytes(chunk, "CombineStream.hash");
    const out = ops.withBytes(b, (p, n) => ops.result(() => ops.x.fh_combine_stream_hash(this.handle, p, n)));
    const progress = JSON.parse(out.json).progress;
    if (progress === "rejected") this.rejected = true;
    return progress;
  }

  /** The end of pass 1: "write" or "rejected". */
  endHash() {
    const out = this.#ops.result(() => this.#ops.x.fh_combine_stream_hash_end(this.handle));
    const progress = JSON.parse(out.json).progress;
    if (progress === "rejected") this.rejected = true;
    return progress;
  }

  /**
   * Pass 2: feed `chunk`, yielding each output piece it releases. Run the
   * generator to its end (a `for...of` loop): the chunk is consumed only as
   * it runs, and its copy in the module is freed when it finishes or the
   * loop exits early.
   */
  *pieces(chunk) {
    const ops = this.#ops;
    const b = chunkBytes(chunk, "CombineStream.pieces");
    const n = b.length;
    const p = ops.copyIn(b);
    try {
      // At least one call, so a call out of order or on a finished stream
      // fails even for an empty chunk.
      let off = 0;
      do {
        const out = ops.result(() => ops.x.fh_combine_stream_write(this.handle, p + off, n - off));
        const progress = JSON.parse(out.json);
        if (progress.progress === "rejected") this.rejected = true;
        if (out.data.length > 0) yield out.data;
        if (this.rejected) return;
        // The module consumes something of a non-empty chunk unless it
        // rejects; a call that does not would make this loop spin.
        if (!(progress.consumed > 0) && off < n) throw new FhError(9, "fh_combine_stream_write: consumed nothing of a non-empty chunk");
        off += progress.consumed;
      } while (off < n);
    } finally {
      ops.release(p, n);
    }
  }

  /** Pass 2: feed `chunk`; every output byte it releases, concatenated. */
  write(chunk) {
    const parts = [...this.pieces(chunk)];
    if (parts.length === 1) return parts[0];
    const all = new Uint8Array(parts.reduce((k, part) => k + part.length, 0));
    let at = 0;
    for (const part of parts) {
      all.set(part, at);
      at += part.length;
    }
    return all;
  }

  /** The combine result, with the output bytes released at the end as `output` (null when rejected). */
  finish() {
    return written(this.#ops.result(() => this.#ops.x.fh_combine_stream_finish(this.handle)));
  }

  free() {
    // A poisoned instance has nothing left to free; any other failure is
    // the caller's to see.
    if (this.#ops.poisoned()) return;
    this.#ops.call(() => this.#ops.x.fh_stream_free(this.handle));
  }
}

/**
 * A chunked convert (interface 0.10). `feed()` consumes the whole chunk and
 * returns "need-more", or "complete" once the read has failed (the convert
 * is rejected: later feeds read nothing and answer "complete" again);
 * `finish()` returns `convert`'s result, its `output` the converted
 * document (null when rejected). A chunk that is not bytes (null, a string,
 * a number, a detached buffer) is `FhError` 3, before the module is
 * entered. A call failure (`FhError` 4 when memory runs out) finishes the
 * stream: later calls are `FhError` 5, after `free()` `FhError` 2;
 * `free()` twice is harmless. A chunk that cannot be copied into the module
 * (`FhError` 4) leaves the stream as it was.
 */
export class ConvertStream {
  constructor(handle, ops) {
    this.handle = handle;
    this.#ops = ops;
  }

  #ops;

  feed(chunk) {
    const ops = this.#ops;
    const b = chunkBytes(chunk, "ConvertStream.feed");
    const out = ops.withBytes(b, (p, n) => ops.result(() => ops.x.fh_convert_stream_feed(this.handle, p, n)));
    return JSON.parse(out.json).progress;
  }

  finish() {
    return written(this.#ops.result(() => this.#ops.x.fh_convert_stream_finish(this.handle)));
  }

  free() {
    // A poisoned instance has nothing left to free; any other failure is
    // the caller's to see.
    if (this.#ops.poisoned()) return;
    this.#ops.call(() => this.#ops.x.fh_stream_free(this.handle));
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
    // A poisoned instance has nothing left to free; any other failure is
    // the caller's to see.
    if (this.#ops.poisoned()) return;
    this.#ops.call(() => this.#ops.x.fh_stream_free(this.handle));
  }
}

/**
 * A chunked strip. `pieces(chunk)` copies the chunk into the module once and
 * yields the payload it releases, one module call per piece; each call
 * stops once it has released about 1 MiB (at most about 2 MiB, whatever the
 * compression ratio), so memory stays bounded even for highly compressible
 * gzip. The payload runs a little behind the input: the framer holds a
 * partial line and the header block until it can decide. `feed(chunk)` is
 * the same, concatenated (so it holds what the whole chunk releases).
 *
 * A rejection is a result, not an error: `rejected` turns true, later
 * chunks are ignored, and `finish()` returns the `rejected` result, whose
 * `written_bytes` counts the payload already released (the pieces and the
 * finish's `payload`). That count depends on where the chunks fall. A late
 * header line is found while feeding; a truncated or corrupt gzip member
 * only at `finish()`, after its whole payload went out. A caller that
 * needs all-or-nothing writes a temporary file and keeps it only when
 * `finish()` says `stripped`.
 */
export class StripStream {
  constructor(handle, ops) {
    this.handle = handle;
    this.rejected = false;
    this.#ops = ops;
  }

  #ops;

  /**
   * Feed `chunk`, yielding each payload piece it releases. Run the
   * generator to its end (a `for...of` loop): the chunk is consumed only as
   * it runs, and its copy in the module is freed when it finishes or the
   * loop exits early.
   */
  *pieces(chunk) {
    const ops = this.#ops;
    const b = asBytes(chunk);
    const n = b.length;
    const p = ops.copyIn(b);
    try {
      // At least one call, so a finished stream reports FH_E_STATE even for
      // an empty chunk.
      let off = 0;
      do {
        const out = ops.result(() => ops.x.fh_strip_stream_feed(this.handle, p + off, n - off));
        const progress = JSON.parse(out.json);
        if (progress.progress === "rejected") this.rejected = true;
        if (out.data.length > 0) yield out.data;
        if (this.rejected) return;
        // The module consumes something of a non-empty chunk unless it
        // rejects; a call that does not would make this loop spin.
        if (!(progress.consumed > 0) && off < n) throw new FhError(9, "fh_strip_stream_feed: consumed nothing of a non-empty chunk");
        off += progress.consumed;
      } while (off < n);
    } finally {
      ops.release(p, n);
    }
  }

  /** Feed `chunk`: every payload byte it releases, concatenated. */
  feed(chunk) {
    const parts = [...this.pieces(chunk)];
    if (parts.length === 1) return parts[0];
    const all = new Uint8Array(parts.reduce((n, part) => n + part.length, 0));
    let at = 0;
    for (const part of parts) {
      all.set(part, at);
      at += part.length;
    }
    return all;
  }

  /** The strip result, with the payload bytes released at the end as `payload` (possibly empty). */
  finish() {
    const out = this.#ops.result(() => this.#ops.x.fh_strip_stream_finish(this.handle));
    const value = parse(out);
    value.payload = out.data;
    return value;
  }

  free() {
    // A poisoned instance has nothing left to free; any other failure is
    // the caller's to see.
    if (this.#ops.poisoned()) return;
    this.#ops.call(() => this.#ops.x.fh_stream_free(this.handle));
  }
}
