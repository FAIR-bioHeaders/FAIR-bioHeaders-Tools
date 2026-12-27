// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The JavaScript host's API (specs/017-wasm-core): calls, handles, failures
// and traps. FH_WASM_MODULE (required), FH_SPEC_34BBE21A (a corpus checkout)
// and FH_WASM_FAULT_MODULE (a build with the fault-injection feature). With
// FH_WASM_REQUIRE=1 (CI) a missing input fails instead of skipping.

import { afterEach, test as nodeTest } from "node:test";
import assert from "node:assert/strict";
import { copyFileSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { pathToFileURL } from "node:url";
import { createHash } from "node:crypto";
import { basename, join } from "node:path";
import { gzipSync } from "node:zlib";
import {
  FhCore,
  FhError,
  FhStripRejected,
  CONTAINER,
  FHGM,
  MAX_INPUT_BYTES,
  MAX_RESULT_DATA_BYTES,
  MAX_RESULT_JSON_BYTES,
  PARENT_LINKS,
  WASM_INTERFACE,
} from "../index.js";
import { ORACLE, check as oracleCheck, checkProbe, checkSpentBlock, checkStep, crossings, oracleCore, oracleModule, probeCrossings, refusedIn, setProbe, track, violations } from "./room-oracle.js";

const MODULE = process.env.FH_WASM_MODULE;
const SPEC = process.env.FH_SPEC_34BBE21A;
const FAULT = process.env.FH_WASM_FAULT_MODULE;
const REQUIRE = process.env.FH_WASM_REQUIRE === "1";
const skip = !MODULE || !SPEC;

// The memory sweeps are slow, so they are registered by their own files
// (api-memory-N.test.js, which import this one), which `node --test` runs
// in parallel; this file, run as itself, registers the rest. The part is
// the entry file's name.
const PART = /^api-(memory-\d+)\.test\.js$/.exec(basename(process.argv[1] ?? ""))?.[1] ?? "api";
const test = (...args) => (PART === "api" ? nodeTest(...args) : undefined);
const sweep = (part) => (...args) => (PART === part ? nodeTest(...args) : undefined);

test("required inputs are present (FH_WASM_REQUIRE)", { skip: !REQUIRE }, () => {
  for (const [name, value] of Object.entries({ FH_WASM_MODULE: MODULE, FH_SPEC_34BBE21A: SPEC, FH_WASM_FAULT_MODULE: FAULT })) {
    assert.ok(value, `${name} is not set`);
  }
});

test("a host input-copy failure frees the allocation and leaves the instance usable", () => {
  const memory = new WebAssembly.Memory({ initial: 1 });
  const end = memory.buffer.byteLength;
  const freed = [];
  let calls = 0;
  const core = new FhCore({ exports: {
    memory,
    _initialize() {},
    fh_wasm_interface_major: () => 0,
    fh_wasm_interface_minor: () => WASM_INTERFACE.minor,
    fh_alloc: () => end,
    fh_free: (ptr, len) => freed.push([ptr, len]),
    fh_container_for_name: () => ++calls,
  } }, { stderr: "" });

  assert.throws(() => core.raw("fh_container_for_name", Uint8Array.of(1)), RangeError);
  assert.deepEqual(freed, [[end, 1]]);
  assert.equal(calls, 0);
  assert.equal(core.poisoned, false);
  assert.equal(core.rawNumber("fh_wasm_interface_major"), 0);
});

test("a module of another minor (while the major is 0) or another major is refused", () => {
  const mock = (major, minor) => ({
    exports: {
      memory: new WebAssembly.Memory({ initial: 1 }),
      _initialize() {},
      fh_wasm_interface_major: () => major,
      fh_wasm_interface_minor: () => minor,
    },
  });
  const { major, minor } = WASM_INTERFACE;
  assert.equal(new FhCore(mock(major, minor), { stderr: "" }).poisoned, false);
  for (const [a, b] of [[major, minor - 1], [major, minor + 1], [major + 1, minor]]) {
    assert.throws(() => new FhCore(mock(a, b), { stderr: "" }), (e) => e instanceof FhError && e.code === 8 && e.message.includes(`${a}.${b}`));
  }
});

const load = () => FhCore.fromModule(new WebAssembly.Module(readFileSync(MODULE)));

// The memory sweeps' module: with FH_WASM_ORACLE_MODULE, the room-oracle
// build (specs/021 R-01), whose every step is also checked for room
// overruns outside the baseline (`room-oracle.js`): after each step of
// `sweepFree`, before each new instance and at the end of each test.
const sweepModule = () => (ORACLE ? oracleModule() : new WebAssembly.Module(readFileSync(MODULE)));
let made = 0;
function sweepCore(module_) {
  checkStep("the step before");
  made += 1;
  return track(FhCore.fromModule(module_), `step ${made}`);
}
afterEach(() => checkStep("the end of the test"));
const corpus = (rel) => new Uint8Array(readFileSync(join(SPEC, "conformance", rel)));

test("the module imports only the documented WASI functions", { skip: !MODULE }, () => {
  const imports = WebAssembly.Module.imports(new WebAssembly.Module(readFileSync(MODULE)));
  const names = imports.map((i) => `${i.module}.${i.name}`).sort();
  const allowed = [
    "clock_time_get", "environ_get", "environ_sizes_get", "fd_close", "fd_fdstat_get", "fd_filestat_get",
    "fd_prestat_dir_name", "fd_prestat_get", "fd_read", "fd_write", "path_filestat_get", "path_open",
    "proc_exit", "random_get", "sched_yield",
  ].map((n) => `wasi_snapshot_preview1.${n}`);
  for (const n of names) assert.ok(allowed.includes(n), `unexpected import ${n}`);
});

test("load() with no argument reads the fhcore.wasm beside index.js (the package layout)", { skip: !MODULE }, async () => {
  const dir = mkdtempSync(join(tmpdir(), "fhcore-pkg-"));
  try {
    copyFileSync(new URL("../index.js", import.meta.url), join(dir, "index.js"));
    const host = await import(pathToFileURL(join(dir, "index.js")).href);
    // No module there yet: an io error, not a crash.
    await assert.rejects(host.FhCore.load(), (e) => e instanceof host.FhError && e.code === 6 && /fhcore\.wasm/.test(e.message));
    copyFileSync(MODULE, join(dir, "fhcore.wasm"));
    const core = await host.FhCore.load();
    assert.equal(core.engine().info().wasm_interface, `${WASM_INTERFACE.major}.${WASM_INTERFACE.minor}`);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("info, verify, validate and a stream", { skip }, async () => {
  const core = load();
  const engine = core.engine();
  const info = engine.info();
  assert.equal(info.wasm_interface, `${WASM_INTERFACE.major}.${WASM_INTERFACE.minor}`);
  assert.equal(info.abi_version, info.provenance.abi_version);
  // The default profile is family-1 (specs/020); python stays selectable.
  assert.equal(info.provenance.profile_id, "family-1");
  const python = core.engine({ profile: "python" });
  assert.equal(python.info().provenance.profile_id, "python");
  python.free();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const report = engine.verify(file);
  assert.equal(report.outcome, "valid");
  assert.equal(report.checksum.matches, true);
  assert.equal(typeof report.json, "string");
  assert.equal(engine.validate(file).checksum?.computed ?? null, null);
  const chunks = [];
  for (let i = 0; i < file.length; i += 5) chunks.push(file.subarray(i, i + 5));
  const streamed = await engine.verifyChunks(chunks, { container: "fasta" });
  assert.equal(streamed.json, engine.verify(file, { container: "fasta" }).json);
  engine.free();
  engine.free(); // a dead handle is ignored
});

test("header report and strip", { skip }, () => {
  const engine = load().engine();
  const gff = corpus("valid/fhgff3-crlf.fhgff3.gff3");
  const hr = engine.headerReport("input.gff3", gff);
  assert.equal(hr.status, "report");
  assert.equal(hr.report.present, true);
  const fasta = corpus("valid/fasta-lf.fhr.fasta");
  const stripped = engine.strip(fasta, { container: "fasta" });
  assert.equal(stripped.status, "stripped");
  assert.equal(stripped.payload.length, stripped.payload_bytes);
  assert.ok(!new TextDecoder().decode(stripped.payload).includes(";~"));
});

sweep("memory-4")("SeqCol bombs stop at the seqcol_memory_bytes limit; whitespace runs are not held", { skip }, async () => {
  const core = await FhCore.load(readFileSync(MODULE));
  const base = core.memoryBytes;
  // A 1 MiB seqcol_memory_bytes: a small gzip of one 64 MiB name, or of 20,000
  // records, is a limit rejection, not a trap, whole or chunked.
  const engine = core.engine({ limits: { seqcol_memory_bytes: 2 ** 20 } });
  const name = Buffer.alloc(64 * 2 ** 20, 0x61);
  name[0] = 0x3e; // ">"
  const bombs = [gzipSync(Buffer.concat([name, Buffer.from("\nACGT\n")])), gzipSync(Buffer.from(">r\nA\n".repeat(20000)))];
  for (const bomb of bombs) {
    assert.ok(bomb.length < 2 ** 20, `${bomb.length} compressed bytes`);
    const pieces = [];
    for (let i = 0; i < bomb.length; i += 4096) pieces.push(bomb.subarray(i, i + 4096));
    for (const r of [engine.seqcol(bomb), await engine.seqcolChunks(pieces)]) {
      assert.equal(r.status, "rejected");
      assert.equal(r.diagnostic.code, "LIMIT.seqcol-memory-bytes");
      assert.match(r.diagnostic.message, /seqcol_memory_bytes limit of 1048576 bytes/);
    }
  }
  // A 1 MiB in_memory_decompressed_bytes no longer bounds a collection
  // (interface 0.5): the 20,000 records are computed.
  const memory = core.engine({ limits: { in_memory_decompressed_bytes: 2 ** 20 } });
  const records = memory.seqcol(bombs[1]);
  assert.equal(records.status, "computed");
  assert.equal(records.names.length, 20000);
  memory.free();
  assert.ok(core.memoryBytes - base <= 16 * 2 ** 20, `linear memory grew ${core.memoryBytes - base} bytes`);
  // 256 MiB of spaces inside a sequence line (a 256 KiB gzip), default
  // limits: computed, and the run is hashed as it is read, not held.
  const spaces = Buffer.alloc(256 * 2 ** 20, 0x20);
  const seq = gzipSync(Buffer.concat([Buffer.from(">r\nA"), spaces, Buffer.from("C\n")]));
  const before = core.memoryBytes;
  const r = core.engine().seqcol(seq);
  assert.equal(r.status, "computed");
  assert.deepEqual(r.lengths, [spaces.length + 2]);
  assert.ok(core.memoryBytes - before <= 16 * 2 ** 20, `linear memory grew ${core.memoryBytes - before} bytes`);
  // The instance is still usable.
  assert.equal(engine.seqcol(new TextEncoder().encode(">s\nACGT\n")).status, "computed");
});

// What the digester counts against seqcol_memory_bytes (seqcol.rs):
// the document's fixed part, then per record RECORD_BYTES and twice each
// (ASCII) name byte, and at each step of a name's buffer (0 to 8 bytes, then
// doubling) the old and the new buffer too. Whether `max` accepts records
// with these name lengths, and the largest count cycling through `cycle`.
const DOCUMENT_BYTES = 1024;
const RECORD_BYTES = 256;
function accepted(max, lengths) {
  let held = DOCUMENT_BYTES;
  for (const len of lengths) {
    held += RECORD_BYTES;
    if (held > max) return false;
    let capacity = 0;
    while (capacity < len) {
      const at = capacity + 1;
      const target = Math.max(2 * capacity, 8, at);
      if (held + 2 * at + capacity + target > max) return false;
      capacity = target;
    }
    held += 2 * len;
    if (held > max) return false;
  }
  return true;
}
const cycled = (cycle, n) => Array.from({ length: n }, (_, i) => cycle[i % cycle.length]);
function largest(max, cycle) {
  let lo = 0;
  let hi = 1;
  while (accepted(max, cycled(cycle, hi))) [lo, hi] = [hi, hi * 2];
  while (hi - lo > 1) {
    const mid = Math.floor((lo + hi) / 2);
    if (accepted(max, cycled(cycle, mid))) lo = mid;
    else hi = mid;
  }
  return lo;
}
function seqcolGzip(lengths) {
  const members = new Map();
  return Buffer.concat(
    lengths.map((n) => {
      if (!members.has(n)) {
        const record = Buffer.alloc(1 + n + 6, 0x61);
        record[0] = 0x3e;
        record.write("\nACGT\n", 1 + n);
        members.set(n, gzipSync(record, { level: 9 }));
      }
      return members.get(n);
    }),
  );
}

sweep("memory-4")("SeqCol at the seqcol_memory_bytes limit: the largest accepted count, measured", { skip }, async () => {
  // A 64 MiB seqcol_memory_bytes; short names, names of 2^16 and
  // 2^16 + 1, 2^20 and 2^20 + 1 bytes (a buffer that doubled as the name
  // grew) and mixed lengths, whole and chunked. The largest count the limit
  // accepts is computed and one more record is rejected. The module's memory
  // (collection, result document, strip buffers) grows to about the limit:
  // the allocator's fragmentation comes on top, and a whole call holds its
  // input too.
  const LIMIT = 64 * 2 ** 20;
  const SLACK = 4 * 2 ** 20;
  const bytes = readFileSync(MODULE);
  const cases = [
    [[20], false],
    [[2 ** 16], false],
    [[2 ** 16 + 1], false],
    [[2 ** 20], false],
    [[2 ** 20 + 1], false],
    [[1, 2 ** 12 + 1, 300, 2 ** 16 + 1, 17, 2 ** 14], false],
    [[2 ** 16 + 1], true],
    [[1, 2 ** 12 + 1, 300, 2 ** 16 + 1, 17, 2 ** 14], true],
  ];
  for (const [cycle, chunked] of cases) {
    const fits = largest(LIMIT, cycle);
    for (const [count, status] of [[fits, "computed"], [fits + 1, "rejected"]]) {
      const input = seqcolGzip(cycled(cycle, count));
      const core = await FhCore.load(bytes);
      const engine = core.engine({ limits: { seqcol_memory_bytes: LIMIT } });
      const base = core.memoryBytes;
      const chunks = [];
      for (let i = 0; i < input.length; i += 64 * 2 ** 10) chunks.push(input.subarray(i, i + 64 * 2 ** 10));
      const r = chunked ? await engine.seqcolChunks(chunks) : engine.seqcol(input);
      const what = `${cycle} x ${count}${chunked ? " (chunked)" : ""}`;
      assert.equal(r.status, status, what);
      if (status === "computed") assert.equal(r.names.length, count);
      else assert.match(r.diagnostic.message, /raise the seqcol_memory_bytes limit/);
      const grew = core.memoryBytes - base;
      const bound = 1.25 * LIMIT + SLACK + (chunked ? 0 : input.length);
      console.log(`SeqCol ${what} ${status}: linear memory grew ${grew} bytes (${(grew / LIMIT).toFixed(3)} of the limit)`);
      assert.ok(grew <= bound, `${what}: linear memory grew ${grew} > ${bound}`);
    }
  }
});

sweep("memory-4")("SeqCol when the module's memory runs out below the limit is FH_E_RANGE, not a trap", { skip }, () => {
  // Hold all but about 256 MiB of the module's 4 GiB, so that memory runs
  // out below the limit, both the default seqcol_memory_bytes (2 GiB) and one
  // raised to 3 GiB, and compute a collection that cannot be allocated: 300
  // names of 2^20 bytes (a name's buffer runs out), and 3 million records
  // with 20-byte names (the arrays and the small per-record strings run
  // out). Running out of memory is the host's condition, not the file's: a
  // call failure, FH_E_RANGE, naming the remedy; the instance stays usable.
  const record = Buffer.from(">aaaaaaaaaaaaaaaaaaaa\nACGT\n");
  const block = gzipSync(Buffer.concat(Array(100_000).fill(record)), { level: 9 });
  for (const [what, input, count, options] of [
    ["long names", seqcolGzip(Array(300).fill(2 ** 20)), 300, { raise_limits: { seqcol_memory_bytes: 3 * 2 ** 30 } }],
    ["many records", Buffer.concat(Array(30).fill(block)), 3_000_000, { raise_limits: { seqcol_memory_bytes: 3 * 2 ** 30 } }],
    ["long names, default limit", seqcolGzip(Array(300).fill(2 ** 20)), 300, undefined],
    ["many records, default limit", Buffer.concat(Array(30).fill(block)), 3_000_000, undefined],
  ]) {
    const core = load();
    const engine = core.engine(options);
    const HOLD = 2 ** 31 - 2 ** 17;
    const a = core.rawNumber("fh_alloc", HOLD);
    const b = core.rawNumber("fh_alloc", HOLD - 2 ** 28);
    assert.ok(a > 0 && b > 0, "could not hold the memory");
    assert.throws(
      () => engine.seqcol(input),
      (e) =>
        e instanceof FhError &&
        e.code === 4 &&
        /memory ran out computing the sequence collection at record \d+, below the seqcol_memory_bytes limit of (2147483648|3221225472) bytes.*use a host with more memory, or read the input in chunks if it was passed whole|memory ran out reserving room to write the SeqCol document/.test(e.message),
      what,
    );
    // The stream reports it from finish.
    const s = engine.seqcolStream();
    for (let i = 0; i < input.length; i += 2 ** 20) assert.equal(s.feed(input.subarray(i, i + 2 ** 20)), "need-more");
    assert.throws(() => s.finish(), (e) => e instanceof FhError && e.code === 4, `${what} (stream)`);
    s.free();
    assert.equal(core.poisoned, false, what);
    core.rawVoid("fh_free", b, HOLD - 2 ** 28);
    core.rawVoid("fh_free", a, HOLD);
    const r = engine.seqcol(input);
    assert.equal(r.status, "computed", what);
    assert.equal(r.names.length, count);
  }
});

test("maxResultJsonBytes can only be lowered", { skip }, () => {
  const core = load();
  for (const bad of [MAX_RESULT_JSON_BYTES + 1, NaN, -1, 1.5, Infinity]) {
    assert.throws(() => {
      core.maxResultJsonBytes = bad;
    }, RangeError);
  }
  assert.equal(core.maxResultJsonBytes, MAX_RESULT_JSON_BYTES);
});

test("a result document over the host's bound is FH_E_RANGE and does not poison", { skip }, async () => {
  const core = await FhCore.load(readFileSync(MODULE));
  const engine = core.engine();
  const file = new TextEncoder().encode(">a\nACGT\n>b\nACGT\n");
  const whole = engine.seqcol(file);
  core.maxResultJsonBytes = whole.json.length - 1;
  assert.throws(() => engine.seqcol(file), (e) => e instanceof FhError && e.code === 4 && /lowered result bound/.test(e.message));
  assert.equal(core.poisoned, false);
  core.maxResultJsonBytes = MAX_RESULT_JSON_BYTES;
  assert.equal(engine.seqcol(file).json, whole.json);
});

test("SeqCol (whole and chunked) and vitalStats", { skip }, async () => {
  const core = await FhCore.load(readFileSync(MODULE));
  const engine = core.engine();
  const file = readFileSync(join(SPEC, "conformance/valid/fasta-lf.fhr.fasta"));
  const whole = engine.seqcol(file);
  assert.equal(whole.status, "computed");
  assert.match(whole.digest, /^[A-Za-z0-9_-]{32}$/);
  assert.equal(whole.names.length, whole.lengths.length);
  assert.ok(whole.sequences.every((s) => s.startsWith("SQ.")));
  const pieces = [];
  for (let i = 0; i < file.length; i += 7) pieces.push(file.subarray(i, i + 7));
  assert.equal((await engine.seqcolChunks(pieces)).json, whole.json);
  const gz = engine.seqcol(gzipSync(file));
  assert.equal(gz.digest, whole.digest);
  const late = engine.seqcol(new TextEncoder().encode(";~a: b\n>s\nA\n;~late: x\n"));
  assert.equal(late.status, "rejected");
  assert.ok(late.diagnostic.code);
  const s = engine.seqcolStream();
  assert.equal(s.feed(new TextEncoder().encode(";~a: b\n>s\nA\n;~late: x\n")), "rejected");
  assert.equal(s.finish().json, late.json);
  assert.throws(() => s.finish(), (e) => e instanceof FhError && e.code === 5);
  s.free();
  const stats = engine.vitalStats(file);
  assert.equal(stats.status, "computed");
  assert.equal(stats.total_base_pairs, whole.lengths.reduce((a, b) => a + b, 0));
  assert.equal(stats.scaffold_nx.length, 4);
  assert.equal(engine.vitalStats(new TextEncoder().encode(">s\n")).status, "no-stats");
});

test("seqcol_memory_bytes: its own limit, 2 GiB by default (interface 0.5)", { skip }, () => {
  const core = load();
  const applied = core.engine().info().provenance.limits_applied;
  assert.deepEqual(applied.seqcol_memory_bytes, { value: 2 ** 31, raised: false });
  assert.deepEqual(applied.in_memory_decompressed_bytes, { value: 2 ** 30, raised: false });
  assert.equal(Object.keys(applied).at(-1), "seqcol_memory_bytes");
  assert.throws(
    () => core.engine({ limits: { seqcol_memory_bytes: 2 ** 31 + 1 } }),
    (e) => e instanceof FhError && e.code === 3 && /seqcol_memory_bytes/.test(e.message),
  );
  const raised = core.engine({ raise_limits: { seqcol_memory_bytes: 3 * 2 ** 30 } });
  assert.deepEqual(raised.info().provenance.limits_applied.seqcol_memory_bytes, { value: 3 * 2 ** 30, raised: true });
  // The boundary: 1,000 one-byte names fit in exactly 1,024 + 1,000 x 258 + 8 bytes.
  const records = new TextEncoder().encode(">r\nA\n".repeat(1000));
  const fits = 1024 + 1000 * 258 + 8;
  const at = core.engine({ limits: { seqcol_memory_bytes: fits } }).seqcol(records);
  assert.equal(at.status, "computed");
  assert.equal(at.names.length, 1000);
  const below = core.engine({ limits: { seqcol_memory_bytes: fits - 1 } }).seqcol(records);
  assert.equal(below.status, "rejected");
  assert.equal(below.diagnostic.code, "LIMIT.seqcol-memory-bytes");
  assert.match(below.diagnostic.message, new RegExp(`seqcol_memory_bytes limit of ${fits - 1} bytes at record 1000`));
  // The FHR header lines the strip stage holds are still bounded by
  // in_memory_decompressed_bytes.
  const header = Array.from({ length: 600 }, (_, i) => `;~key${i}: ${"v".repeat(40)}\n`).join("") + ">s\nACGT\n";
  const small = core.engine({ limits: { in_memory_decompressed_bytes: 64 * 2 ** 10 } }).seqcol(new TextEncoder().encode(header));
  assert.equal(small.status, "rejected");
  assert.equal(small.diagnostic.code, "LIMIT.in-memory-decompressed-bytes");
});

test("SeqCol at the real 2 GiB default: the largest accepted count of one-byte names, and one more", { skip }, () => {
  // The default seqcol_memory_bytes itself (no option), whole calls: about
  // 8.32 million records computed (a document of about 370 MB, within the
  // result bound), one more rejected. Slow (about 30 s on Node 20, one
  // instance of about 2.3 GiB) but run in CI's node jobs: it is the only
  // check of the default's boundary.
  // n one-byte names are charged DOCUMENT_BYTES + n * (RECORD_BYTES + 2)
  // plus the last name's 8-byte buffer (seqcol.rs), so the largest count is
  // floor((2^31 - 1032) / 258) = 8,323,576.
  const LIMIT = 2 ** 31;
  const fits = Math.floor((LIMIT - DOCUMENT_BYTES - 8) / (RECORD_BYTES + 2));
  assert.equal(fits, 8_323_576);
  // The rejection first: the computed result's arrays (8.3 million strings
  // each) fill most of the JavaScript heap, and a second large call after
  // them spends minutes in garbage collection.
  for (const [count, status] of [[fits + 1, "rejected"], [fits, "computed"]]) {
    const started = performance.now();
    const core = load();
    const engine = core.engine();
    const r = engine.seqcol(Buffer.from(">r\nA\n".repeat(count)));
    console.log(`SeqCol at the default, ${count} records ${status}: ${((performance.now() - started) / 1000).toFixed(1)} s`);
    assert.equal(r.status, status, `${count}`);
    if (status === "computed") assert.equal(r.names.length, count);
    else {
      assert.equal(r.diagnostic.code, "LIMIT.seqcol-memory-bytes");
      assert.match(r.diagnostic.message, new RegExp(`seqcol_memory_bytes limit of ${LIMIT} bytes at record ${count}`));
    }
    assert.equal(core.poisoned, false);
    engine.free();
  }
});

test("a SeqCol document of 2^32 bytes or more is FH_E_RANGE, not a trap (review of #309, P1)", { skip }, async () => {
  // 720 names of 2^20 bytes of U+0001, each written as six bytes of JSON
  // (\u0001): a document of about 4.5 GB under a raised limit. The count of
  // its bytes once wrapped at 2^32 on wasm32 and reserving the wrapped size
  // panicked (FH_E_INTERNAL, instance poisoned); now it is FH_E_RANGE.
  const record = Buffer.alloc(1 + 2 ** 20 + 6, 0x01);
  record[0] = 0x3e;
  record.write("\nACGT\n", 1 + 2 ** 20);
  const member = gzipSync(record, { level: 9 });
  const core = load();
  const engine = core.engine({ raise_limits: { seqcol_memory_bytes: 2 ** 40 } });
  const chunks = Array(720).fill(member);
  await assert.rejects(
    () => engine.seqcolChunks(chunks),
    (e) => e instanceof FhError && e.code === 4 && /reserving room to write the SeqCol document/.test(e.message),
  );
  assert.equal(core.poisoned, false);
  assert.equal(engine.seqcol(new TextEncoder().encode(">s\nACGT\n")).status, "computed");
});

test("call failures are FhError with the C ABI codes", { skip }, () => {
  const core = load();
  assert.throws(() => core.engine({ profile: "no-such-profile" }), (e) => e instanceof FhError && e.code === 8);
  assert.throws(() => core.engine({ limits: { nope: 1 } }), (e) => e.code === 3 && e.error === "invalid-argument");
  const engine = core.engine();
  assert.throws(() => engine.verify("x", { container: "nope" }), (e) => e.code === 3);
  assert.throws(() => engine.strip("x", { container: CONTAINER.METADATA_JSON }), (e) => e.code === 3);
  const s = engine.stream();
  s.feed(">a\nACGT\n");
  s.finish();
  assert.throws(() => s.finish(), (e) => e.code === 5);
  assert.throws(() => s.feed("x"), (e) => e.code === 5);
  s.free();
  assert.equal(core.raw("fh_engine_info", 987654).rc, 2);
  assert.equal(core.raw("fh_stream_finish", engine.handle).rc, 2); // wrong kind
  assert.equal(core.containerForName("a.fna.gz"), CONTAINER.FASTA);
  assert.equal(core.containerForName("a.txt"), CONTAINER.UNSUPPORTED);
  // A name that is not UTF-8 is -3 at the boundary, never -2 ("no genome").
  assert.throws(() => core.containerForName(new Uint8Array([0x61, 0xff, 0x2e, 0x66, 0x61])), (e) => e.code === 3);
  assert.equal(core.raw("fh_gff3_header_report", engine.handle, utf8("x.gff3"), utf8("##gff-version 3\n"), -3, utf8("g.fa"), utf8(">a\nA\n")).rc, 3);
  // A host argument error does not poison the instance.
  assert.throws(() => core.raw("fh_no_such_export"), (e) => e.code === 3);
  assert.equal(core.poisoned, false);
});

const utf8 = (s) => new TextEncoder().encode(s);

// A FASTA body (no header) of `size` bytes: one record of 80-column lines.
function fastaBody(size) {
  const body = new Uint8Array(size).fill(0x41);
  body.set(utf8(">s\n"));
  for (let i = 3 + 80; i < size; i += 81) body[i] = 0x0a;
  body[size - 1] = 0x0a;
  return body;
}

test("combine and convert", { skip }, () => {
  const core = load();
  const engine = core.engine();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const body = file.subarray(file.indexOf(">".charCodeAt(0)));
  const opts = { metadataContainer: "fasta", container: "fasta" };
  const c = engine.combine(file, body, opts);
  assert.equal(c.status, "written");
  assert.equal(c.header_type, "FHR");
  assert.equal(c.diagnostic, null);
  assert.ok(c.output instanceof Uint8Array);
  assert.equal(c.output.length, c.output_bytes);
  assert.deepEqual(c.output.subarray(c.output.length - body.length), body);
  const v = engine.verify(c.output);
  assert.equal(v.outcome, "valid");
  assert.equal(v.checksum.matches, true);
  assert.equal(v.checksum.computed, c.checksum);
  // Restamping (the file as both inputs) and a gzip or BGZF-like sequence
  // give the same plain output; numeric container codes work too.
  assert.deepEqual(engine.combine(c.output, c.output, opts).output, c.output);
  assert.deepEqual(engine.combine(file, gzipSync(body), { metadataContainer: CONTAINER.FASTA, container: CONTAINER.FASTA }).output, c.output);
  // A rejection is a verdict: no output.
  const late = engine.combine(file, utf8(">s\nA\n;~late: x\n"), opts);
  assert.equal(late.status, "rejected");
  assert.equal(late.output, null);
  assert.equal(late.output_bytes, 0);
  assert.ok(late.diagnostic.code);
  // The containers are required and checked before anything is read.
  for (const bad of [{}, { metadataContainer: "fasta" }, { metadataContainer: "fasta", container: "metadata-yaml" }, { metadataContainer: "auto", container: "fasta" }]) {
    assert.throws(() => engine.combine(file, body, bad), (e) => e instanceof FhError && e.code === 3, JSON.stringify(bad));
  }
  const y = engine.convert(file, { from: "fasta", to: "metadata-yaml" });
  assert.equal(y.status, "written");
  assert.equal(y.checksum, null);
  assert.equal(y.header_type, "FHR");
  assert.equal(y.output.length, y.output_bytes);
  const j = engine.convert(y.output, { from: "metadata-yaml", to: "metadata-json" });
  assert.equal(typeof JSON.parse(new TextDecoder().decode(j.output)), "object");
  const header = engine.convert(j.output, { from: "metadata-json", to: "fasta" });
  assert.ok(new TextDecoder().decode(header.output).startsWith(";~"));
  assert.deepEqual(engine.convert(header.output, { from: "fasta", to: "metadata-yaml" }).output, y.output);
  const list = engine.convert(utf8("- a\n"), { from: "metadata-yaml", to: "metadata-json" });
  assert.equal(list.status, "rejected");
  assert.equal(list.output, null);
  assert.throws(() => engine.convert(file, { from: "fasta" }), (e) => e instanceof FhError && e.code === 3);
  assert.equal(core.poisoned, false);
});

test("numbers with exponents at the i64 limits are results, not a trap (Tools#334)", { skip }, () => {
  const core = load();
  const engine = core.engine();
  const record = (n) =>
    utf8(
      '{"schema":"https://w3id.org/fair-bioheaders/fhr/v0.6.0","schemaVersion":"2.1","genome":"G",' +
        '"taxon":{"name":"Homo sapiens","uri":"https://identifiers.org/taxonomy:9606"},"version":"0.0.1",' +
        '"metadataAuthor":[{"name":"A","uri":"https://orcid.org/0000-0002-5719-4024"}],' +
        '"assemblyAuthor":[{"name":"D","uri":"https://orcid.org/0000-0003-3192-6538"}],' +
        `"dateCreated":"2022-03-21","masking":"soft-masked","x-n":${n},"x-m":[${n}]}`,
    );
  const opts = { metadataContainer: "metadata-json", container: "fasta" };
  const sequence = utf8(">s\nACGT\n");
  // Below binary64: read as any number that underflows, `0.1e-400` (before,
  // an exponent of i64::MIN overflowed the canonical text: a trap,
  // FH_E_INTERNAL). The record has no checksum, so validate finds only that;
  // the report's metadata has the exact value (the canonical text).
  const control = engine.validate(record("0.1e-400"), { container: "metadata-json" });
  for (const [n, exact] of [
    ["0.1e-9223372036854775807", "1e-9223372036854775808"],
    ["-12.34e-9223372036854775806", "-1234e-9223372036854775808"],
    ["5e-9223372036854775807", "5e-9223372036854775807"],
    ["1e-9223372036854775808", "1e-9223372036854775808"],
  ]) {
    const r = engine.validate(record(n), { container: "metadata-json" });
    assert.equal(r.outcome, control.outcome, n);
    assert.deepEqual(r.diagnostics, control.diagnostics, n);
    assert.ok(r.json.includes(`"x-n":${exact},"x-m":[${exact}]`), n);
    // The report's metadata, as written, reads back as the same record.
    const metadata = (report) => report.json.slice(report.json.indexOf('"metadata":') + 11, report.json.indexOf(',"provenance":'));
    const again = engine.validate(utf8(metadata(r)), { container: "metadata-json" });
    assert.deepEqual(again.diagnostics, control.diagnostics, n);
    assert.equal(metadata(again), metadata(r), n);
    const c = engine.combine(record(n), sequence, opts);
    assert.equal(c.status, "written", n);
    assert.equal(engine.verify(c.output).outcome, "valid", n);
    // Written as Python's float writes it (a zero), as `0.1e-400` is.
    const sign = n.startsWith("-") ? "-" : "";
    assert.deepEqual(c.output, engine.combine(record(`${sign}0.1e-400`), sequence, opts).output, n);
    assert.ok(new TextDecoder().decode(c.output).includes(`;~x-n: ${sign}0.0\n`), n);
  }
  // An exponent past i64 (written, or less the digits after the point)
  // is not a number the reader reads.
  for (const n of ["0.1e-9223372036854775808", "1e-9223372036854775809"]) {
    const r = engine.validate(record(n), { container: "metadata-json" });
    assert.equal(r.outcome, "invalid", n);
    assert.deepEqual(r.diagnostics.map((d) => d.code), ["JSON.syntax"], n);
  }
  // Past binary64: R13.
  for (const n of ["1e9223372036854775807", "-1.5e9223372036854775807"]) {
    const r = engine.validate(record(n), { container: "metadata-json" });
    assert.equal(r.outcome, "invalid", n);
    assert.ok(r.diagnostics.some((d) => d.rule === "R13"), n);
    assert.equal(engine.combine(record(n), utf8(">s\nACGT\n"), opts).status, "rejected", n);
  }
  assert.equal(core.poisoned, false);
});

test("combine holds about its inputs and its output, measured", { skip }, () => {
  // A 256 MiB FASTA, plain and gzip (about 290:1): the module holds the
  // input and one output buffer (the stripped sequence with room for the
  // header; for gzip, sized by counting the decompressed bytes first).
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const big = fastaBody(256 * 2 ** 20);
  const opts = { metadataContainer: "fasta", container: "fasta" };
  for (const [what, seq] of [["plain", big], ["gzip", gzipSync(big, { level: 9 })]]) {
    const core = load();
    const engine = core.engine();
    const base = core.memoryBytes;
    const r = engine.combine(file, seq, opts);
    assert.equal(r.status, "written", what);
    assert.equal(r.output.length, r.output_bytes);
    assert.deepEqual(r.output.subarray(r.output.length - 1000), big.subarray(big.length - 1000));
    const grew = core.memoryBytes - base;
    const bound = seq.length + r.output_bytes + 16 * 2 ** 20;
    console.log(`combine ${what} (${seq.length} bytes in, ${r.output_bytes} out): linear memory grew ${grew} bytes (${(grew / r.output_bytes).toFixed(3)} of the output)`);
    assert.ok(grew <= bound, `${what}: linear memory grew ${grew} > ${bound}`);
  }
});

// The extension-fields vector's record with `keys` more extension keys of
// `width` bytes each: valid metadata of about keys * (width + 10) bytes.
function extensionMetadata(keys, width) {
  const head = Buffer.from(corpus("valid/fasta-extension-fields.fhr.fasta"))
    .toString("latin1")
    .split("\n")
    .filter((l) => l.startsWith(";~") && !l.startsWith(";~checksum"))
    .map((l) => l.slice(2));
  for (let i = 0; i < keys; i++) head.push(`x-k${i}: ${"v".repeat(width)}`);
  return utf8(head.join("\n") + "\n");
}

// Free memory swept across the point where a call first gives its result:
// `attempt(free)` runs the call with `free` bytes left and returns "result"
// or "range" (asserting anything else). `coarse` steps (1 MiB) up to the
// first result, then `fine` steps (64 KiB) from 8 MiB below it to 2 MiB past
// the first result (review of #315: records failing their schema need tens
// of MiB, so a 64 KiB sweep from the inputs up took most of an hour; the
// largest take coarser steps, or the node job runs out of time). Every step
// is FH_E_RANGE or the result, and once the result fits it always fits.
function sweepFree(what, start, attempt, { coarse: up = 2 ** 20, fine = 2 ** 16, band = 0 } = {}) {
  // `band`: for a call that checks a record (BAND), no exact edge is
  // asserted (decided 2026-12-13): its lazily compiled schema validator
  // follows the CSPRNG-seeded hashing, so within `band` above its first
  // result it may still run out by chance (review of #322), never past
  // it, and never traps. Calls that check no record keep an exact edge
  // (band 0). The fine pass starts 8 MiB below the coarse fit, well below
  // any band.
  const step = (free) => {
    const got = attempt(free);
    checkStep(`${what}, ${free} bytes free`);
    return got;
  };
  let coarse = Infinity;
  for (let free = start; coarse === Infinity; free += up) {
    if (step(free) === "result") coarse = free;
  }
  let fits = Infinity;
  let range = 0;
  for (let free = Math.max(start, coarse - 2 ** 23); free <= Math.min(fits, coarse) + 2 ** 21; free += fine) {
    if (step(free) === "result") {
      fits = Math.min(fits, free);
    } else {
      assert.ok(fits === Infinity || free <= fits + band, `${what}: FH_E_RANGE with ${free} bytes free, its result from ${fits}`);
      range += 1;
    }
  }
  assert.ok(fits <= coarse + band, what);
  return { fits, range };
}

// Review of #315: an FHR record whose `relatedLink` list fails the schema
// item by item (two diagnostics each, a schema error and a link warning),
// 4,000 items by default: as metadata (`yaml`) or a FASTA header (`fasta`).
const GFF3_V = "##gff-version 3";
const GFF3_ROW = "chr1\ts\tgene\t1\t2\t.\t+\t.\tID=g1\n";

// Tools#336: the extension-fields vector's record with `x-m:` a one-line
// flow collection of 150,001 items (`[1, 1, …]` and the like), as metadata
// (`yaml`) or a FASTA header (`fasta`). Past `yaml_nodes` (20,000), so the
// read is rejected at the node limit; but the YAML reader checks an
// outermost flow collection against PyYAML's reading whole, before its
// first node is read, so that check's tables grow with every item.
const FLOW_ITEMS = 150_001;
const flowShapes = {
  "a flow list of 150,001 integers": `[${Array(FLOW_ITEMS).fill("1").join(", ")}]`,
  "a flow list of 150,001 decimals": `[${Array(FLOW_ITEMS).fill("1.5").join(", ")}]`,
  "a flow list of 150,001 quoted strings": `[${Array(FLOW_ITEMS).fill('"a"').join(", ")}]`,
  "a flow mapping of 150,001 keys": `{${Array.from({ length: FLOW_ITEMS }, (_, i) => `k${i}: 1`).join(", ")}}`,
  "a flow list of 150,001 one-item lists": `[${Array(FLOW_ITEMS).fill("[1]").join(", ")}]`,
  "a flow list of 150,001 single-pair mappings": `[${Array(FLOW_ITEMS).fill("a: 1").join(", ")}]`,
  // Review of #339: scalars over the emergency block's 4 KiB after (and
  // before) items enough to take most of memory in the check's tokens. Past
  // the budget, a scalar's text is not built; within it, built fallibly.
  "long strings after 177,000 empty lists": `[${"[],".repeat(177_000)}${Array(4).fill(`"${"a".repeat(100_000)}"`).join(",")}]`,
  "long strings before 177,000 empty lists": `[${Array(4).fill(`"${"a".repeat(100_000)}"`).join(",")},${"[],".repeat(177_000)}[]]`,
};
function flowRecord(what, as = "yaml") {
  const text = Buffer.from(extensionMetadata(0, 0)).toString("latin1") + `x-m: ${flowShapes[what]}\n`;
  if (as === "yaml") return utf8(text);
  return utf8(text.split("\n").filter(Boolean).map((l) => `;~${l}\n`).join("") + ">s\nACGT\n");
}

function failingList(as, items = 4000, item = "v") {
  const lines = ["schema: https://w3id.org/fair-bioheaders/fhr/v0.5.0", "schemaVersion: '2.1'", "genome: g", `relatedLink: [${`${item}, `.repeat(items)}${item}]`];
  return as === "yaml" ? utf8(lines.join("\n") + "\n") : utf8(lines.map((l) => `;~${l}\n`).join("") + ">s\nACGT\n");
}

sweep("memory-1")("combine across the point where memory runs out: FH_E_RANGE or its result, never a trap", { skip }, () => {
  // Review of #305 (M1): free memory swept from where the inputs just fit
  // to 2 MiB past where the combine first gives its result (written, or its
  // rejection; `sweepFree`: 64 KiB steps from 8 MiB below it, 1 MiB steps
  // before that). Every step is FH_E_RANGE (the host's
  // condition, naming the remedy) or that result, and the instance stays
  // usable: the output buffer and the working room for the rest of the call
  // are reserved fallibly. The cases are the reviews' shapes: plain, gzip,
  // large metadata, dense metadata (many small nodes), restamp, a GFF3 that
  // is one line (its line 1 is held up to the header limit), plain and gzip,
  // and the third review's metadata.
  const module_ = sweepModule();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const gff3Meta = corpus("valid/fhgff3-crlf.fhgff3.gff3");
  const body = fastaBody(2 * 2 ** 20);
  const restamp = new Uint8Array(file.length + body.length);
  restamp.set(file);
  restamp.set(body, file.length);
  const oneLine = new Uint8Array(2 * 2 ** 20).fill(0x41);
  oneLine.set(utf8("##gff-version 3"));
  const dense = utf8(`{"schema":"https://w3id.org/fair-bioheaders/fhr/v0.4.0","schemaVersion":"2.0","x":[${'{"a":1},'.repeat(6500)}1]}`);
  // Third review of #305: metadata whose room was misjudged (gzip charged by
  // its compressed bytes, a header that expands when written or read, a
  // FASTA header after a stray first line), each with a tiny sequence.
  const tiny = fastaBody(1024);
  const B = "schema: https://w3id.org/fair-bioheaders/fhr/v0.4.0\nschemaVersion: '2.0'\n";
  const J = '"schema":"https://w3id.org/fair-bioheaders/fhr/v0.4.0","schemaVersion":"2.0"';
  const lineBreaks = utf8(B + 'x: "' + "a\\n".repeat(60000) + '"\n');
  const floats = utf8(`{${J},"x":[${"1.5e300,".repeat(19000)}1]}`);
  const dotExp = utf8(B + "x: [" + "1.e+300,".repeat(19000) + "1]\n");
  const gfaVt = utf8("\x0b\n#~" + B.replace(/\n/g, "\n#~") + "x:\n" + "#~- a\n".repeat(9000) + "S\t1\tACGT\n");
  const longNumber = (value) => utf8(Buffer.from(extensionMetadata(0, 0)).toString("latin1") + `x-n: ${value}\n`);
  const strayLine = utf8("ACGT junk first line\n;~" + B.replace(/\n/g, "\n;~") + "x:\n" + ";~- a\n".repeat(9000) + ">s\nACGT\n");
  const flowFasta = flowRecord("a flow list of 150,001 integers", "fasta");
  const longFasta = flowRecord("long strings after 177,000 empty lists", "fasta");
  const cases = [
    ["plain", file, "fasta", body, "fasta"],
    ["gzip", file, "fasta", gzipSync(body, { level: 9 }), "fasta"],
    ["large metadata", extensionMetadata(2000, 100), "metadata-yaml", body, "fasta"],
    ["dense metadata", dense, "metadata-json", body, "fasta"],
    ["restamp", restamp, "fasta", restamp, "fasta"],
    ["gff3 one line", gff3Meta, "gff3", oneLine, "gff3"],
    ["gff3 one line gzip", gff3Meta, "gff3", gzipSync(oneLine, { level: 9 }), "gff3"],
    ["gzip dense metadata", gzipSync(dense, { level: 9 }), "metadata-json", tiny, "fasta"],
    ["a scalar of line breaks", lineBreaks, "metadata-yaml", tiny, "fasta"],
    ["many large floats", floats, "metadata-json", tiny, "fasta"],
    ["a FASTA header after a stray line", strayLine, "fasta", tiny, "fasta"],
    // Review of #308: `1.e+300` is a number too; a GFA whose first line is a
    // vertical tab (blank to the framer) keeps its header phase open.
    ["exponents after a bare point", dotExp, "metadata-yaml", tiny, "fasta"],
    ["a GFA header after a blank line of a vertical tab", gfaVt, "gfa", tiny, "fasta"],
    // Review of #308: raised header limits let a header of 120,000 short
    // lines through; room for writing it and for its lines is reserved.
    ["raised header limits, many lines", utf8(B + 'x: "' + "\\n".repeat(60000) + '"\n'), "metadata-yaml", tiny, "fasta", { raise_limits: { header_bytes: 2 ** 26, header_lines: 10000000 } }],
    // Re-review of #308: `10000e-1004` is held as 1e-1000 and expanded.
    ["normalized exponents", utf8(`{${J},"x":[${"10000e-1004,".repeat(19000)}1]}`), "metadata-json", tiny, "fasta"],
    // Review of #315: a record that fails its schema item by item (several
    // errors a node, all built at once), as metadata and restamped; each
    // step is slow, so the fine steps are 256 KiB.
    ["metadata failing its schema item by item", failingList("yaml"), "metadata-yaml", tiny, "fasta", undefined, { fine: 2 ** 18 }],
    ["restamp failing its schema item by item", failingList("fasta"), "fasta", failingList("fasta"), "fasta", undefined, { fine: 2 ** 18 }],
    // Review of #318 (P2-1): a long GFF3 version line, copied for the
    // verifier and the check.
    ["gff3, a version line padded to 600 KB", gff3Meta, "gff3", utf8(GFF3_V + " ".repeat(600_000) + "\r\n" + GFF3_ROW.repeat(1000)), "gff3"],
    ["gff3, a version line of 3 MB, header_bytes raised", gff3Meta, "gff3", utf8(GFF3_V + " ".repeat(3_000_000) + "\n" + GFF3_ROW.repeat(10)), "gff3", { raise_limits: { header_bytes: 8 << 20 } }],
    // Spec 017 T087 (Tools#314): a gzip/BGZF sequence is measured by a dry
    // run of the strip, which returns its rejection before anything its
    // size is reserved and sizes the framer's room by what it holds (before,
    // a gzip sequence was charged the header limit: under a raised limit it
    // never fitted). A plain sequence whose buffer does not fit is measured
    // before the error.
    ["a BOM, gzip (rejected)", file, "fasta", gzipSync(Buffer.concat([utf8("\xef\xbb\xbf"), body])), "fasta"],
    ["a late header line, BGZF (rejected)", file, "fasta", gzipMembers(Buffer.concat([utf8(">s\nACGT\n;~late: 1\n"), body]), 65280), "fasta"],
    ["a BOM, plain (rejected)", file, "fasta", Buffer.concat([utf8("\xef\xbb\xbf"), body]), "fasta"],
    ["gff3 without a version line, gzip (rejected)", gff3Meta, "gff3", gzipSync(utf8(GFF3_ROW.repeat(60000))), "gff3"],
    ["gff3 line 1 split across gzip members, header_bytes raised", gff3Meta, "gff3", Buffer.concat([gzipSync(utf8("##gff")), gzipSync(utf8("-version 3\n#~schema: x\n" + GFF3_ROW.repeat(60000)))]), "gff3", { raise_limits: { header_bytes: 2 ** 30 } }],
    ["gzip, header_bytes raised", file, "fasta", gzipSync(body, { level: 9 }), "fasta", { raise_limits: { header_bytes: 2 ** 30 } }],
    // Spec 017 T089 (Tools#307): a long decimal-literal number is kept as
    // its literal's digits and written from them; a hex literal stays
    // binary and num-bigint prints it in decimal each time a text needs it.
    // Valid records, so the header is written.
    ["a 900,000-digit integer", longNumber("7" + "3".repeat(899_999)), "metadata-yaml", tiny, "fasta"],
    ["a 250,000-digit hex integer", longNumber("0x" + "f".repeat(250_000)), "metadata-yaml", tiny, "fasta"],
    ["a 500,000-digit decimal", longNumber("-1." + "3".repeat(500_000)), "metadata-yaml", tiny, "fasta"],
    // Tools#336: a one-line flow collection of 150,001 items (rejected at
    // the node limit). The YAML reader's check of it against PyYAML's
    // reading holds tables that grow with every item (tokens, events, the
    // scalars' text, the text as chars), past what the read's room charges
    // by nodes; in Wasm they grow fallibly. Main trapped from about 16 MiB
    // free to the first result (the windows several MiB wide): 256 KiB steps.
    // With them, long strings beside 177,000 empty lists (review of #339:
    // a scalar's text past the emergency block's 4 KiB).
    ...Object.keys(flowShapes).map((what) => [`${what} (rejected)`, flowRecord(what), "metadata-yaml", tiny, "fasta", undefined, { fine: 2 ** 18 }]),
    ["restamp, a flow list of 150,001 integers in the header (rejected)", flowFasta, "fasta", flowFasta, "fasta", undefined, { fine: 2 ** 18 }],
    ["restamp, long strings after 177,000 empty lists in the header (rejected)", longFasta, "fasta", longFasta, "fasta", undefined, { fine: 2 ** 18 }],
  ];
  const MAX = 2 ** 32;
  const STEP = 2 ** 16;
  const outcome = (r) => (r.status === "written" ? "written" : `${r.status}:${r.diagnostic.code}`);
  for (const [what, metadata, metadataContainer, seq, container, engineOptions, steps] of cases) {
    const opts = { metadataContainer, container };
    const reference = load().engine(engineOptions).combine(metadata, seq, opts);
    const attempt = (free) => {
      const core = sweepCore(module_);
      const engine = core.engine(engineOptions);
      let toHold = MAX - core.memoryBytes - free;
      const held = [];
      while (toHold > STEP) {
        const before = core.memoryBytes;
        const n = Math.min(2 ** 31 - 2 ** 17, toHold - 32);
        const p = core.rawNumber("fh_alloc", n);
        assert.ok(p > 0, what);
        held.push([p, n]);
        toHold -= core.memoryBytes - before;
      }
      let r;
      try {
        r = engine.combine(metadata, seq, opts);
      } catch (e) {
        assert.ok(e instanceof FhError && e.code === 4, `${what}, ${free} bytes free: ${e.code} ${e.message}`);
        assert.match(e.message, /memory ran out|cannot allocate/, what);
      }
      assert.equal(core.poisoned, false, `${what}, ${free} bytes free`);
      // Usable: with the held memory released, the instance verifies.
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      assert.equal(engine.verify(file).outcome, "valid", what);
      if (r === undefined) return "range";
      assert.equal(outcome(r), outcome(reference), `${what}, ${free} bytes free`);
      assert.deepEqual(r.output, reference.output, what);
      return "result";
    };
    // Combine checks the record on a fresh engine: BAND.
    const { fits, range } = sweepFree(what, metadata === seq ? seq.length : seq.length + metadata.length, attempt, { ...steps, band: BAND });
    console.log(`combine ${what}: first result with ${fits} bytes free (${range} range steps)`);
    // A rejection found early needs no output-sized memory, so it may be
    // the result from the first step.
    assert.ok(range > 0 || reference.status === "rejected", `${what}: no FH_E_RANGE step`);
  }
});

sweep("memory-2")("strip across the point where memory runs out: FH_E_RANGE or its result, never a trap", { skip }, () => {
  // Spec 017 T013g: the whole-input strip's payload buffer is allocated
  // fallibly and exactly (a gzip/BGZF input's decompressed size counted
  // first, so it never grows by doubling), with the strip's working room
  // reserved beside it. Free memory swept in 64 KiB steps from where the
  // input just fits to 2 MiB past where the strip first gives its result:
  // every step is FH_E_RANGE or that result (payload byte-identical), and
  // the instance stays usable. Before, the buffer was allocated infallibly
  // and grew by doubling for gzip: running out trapped.
  const module_ = sweepModule();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const body = fastaBody(2 * 2 ** 20);
  const withHeader = new Uint8Array(file.length + body.length);
  withHeader.set(file);
  withHeader.set(body, file.length);
  const bgzf = (data) => {
    const members = [];
    for (let i = 0; i < data.length; i += 65280) members.push(gzipSync(data.subarray(i, i + 65280)));
    members.push(gzipSync(new Uint8Array(0)));
    return Buffer.concat(members);
  };
  const oneLine = new Uint8Array(2 * 2 ** 20).fill(0x41);
  oneLine.set(utf8("##gff-version 3"));
  const late = utf8(">s\nACGT\n;~schema: late\n" + "A".repeat(2 ** 20) + "\n");
  // Review of #313 (F1): GFF3's line 1 split across gzip members (its
  // buffer grew straight to the header limit), with and without a raised
  // limit and sniffed; a line 1 led by 100,000 blanks.
  const gffLines = "chr1\t.\tgene\t1\t2\t.\t+\t.\tID=x\n".repeat(60000);
  const splitLine1 = Buffer.concat([gzipSync(utf8("##gff")), gzipSync(utf8("-version 3\n#~schema: x\n" + gffLines))]);
  const split17 = Buffer.concat([gzipSync(utf8("##gff-version 3.1")), gzipSync(utf8(".26\n#~schema: x\n" + gffLines))]);
  const blankLed = gzipSync(utf8(" ".repeat(100000) + "##gff-version 3\n" + gffLines));
  const raised = { raise_limits: { header_bytes: 2 ** 30 } };
  const cases = [
    ["plain", withHeader, "fasta"],
    ["plain, sniffed", withHeader, "auto"],
    ["gzip", gzipSync(withHeader, { level: 9 }), "fasta"],
    ["gzip, sniffed", gzipSync(withHeader, { level: 9 }), "auto"],
    ["bgzf", bgzf(withHeader), "fasta"],
    ["gff3 one line gzip", gzipSync(oneLine, { level: 9 }), "gff3"],
    ["a late header line (rejected)", late, "fasta"],
    ["raised header limit gzip", gzipSync(withHeader, { level: 9 }), "fasta", raised],
    ["gff3 line 1 split across gzip members", splitLine1, "gff3"],
    ["gff3 line 1 split, raised header limit", splitLine1, "gff3", raised],
    ["gff3 line 1 split at 17 bytes, sniffed, raised", split17, "auto", raised],
    ["gff3 one line gzip, raised header limit", gzipSync(oneLine, { level: 9 }), "gff3", raised],
    ["gff3 line 1 led by blanks, gzip", blankLed, "gff3"],
    ["gff3 line 1 led by blanks, gzip, raised", blankLed, "gff3", raised],
  ];
  const MAX = 2 ** 32;
  const STEP = 2 ** 16;
  const outcome = (r) => (r.status === "stripped" ? "stripped" : `${r.status}:${r.diagnostic.code}`);
  for (const [what, input, container, engineOptions] of cases) {
    const seen = { range: 0, result: 0 };
    let fits = Infinity;
    const reference = load().engine(engineOptions).strip(input, { container });
    for (let free = input.length; free <= fits + 2 ** 21; free += STEP) {
      const core = sweepCore(module_);
      const engine = core.engine(engineOptions);
      let toHold = MAX - core.memoryBytes - free;
      const held = [];
      while (toHold > STEP) {
        const before = core.memoryBytes;
        const n = Math.min(2 ** 31 - 2 ** 17, toHold - 32);
        const p = core.rawNumber("fh_alloc", n);
        assert.ok(p > 0, what);
        held.push([p, n]);
        toHold -= core.memoryBytes - before;
      }
      let r;
      try {
        r = engine.strip(input, { container });
      } catch (e) {
        assert.ok(e instanceof FhError && e.code === 4, `${what}, ${free} bytes free: ${e.code} ${e.message}`);
        assert.match(e.message, /memory ran out|cannot allocate/, what);
        seen.range += 1;
      }
      assert.equal(core.poisoned, false, `${what}, ${free} bytes free`);
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      assert.equal(engine.verify(file).outcome, "valid", what);
      if (r !== undefined) {
        assert.equal(outcome(r), outcome(reference), `${what}, ${free} bytes free`);
        assert.deepEqual(r.payload, reference.payload, what);
        seen.result += 1;
        fits = Math.min(fits, free);
      } else {
        assert.equal(fits, Infinity, `${what}: FH_E_RANGE with ${free} bytes free, its result with ${fits}`);
      }
    }
    // A rejection found early needs no input-sized memory (the dry run
    // finds it first), so it may be the result at every step.
    assert.ok(seen.result > 0 && (seen.range > 0 || reference.status === "rejected"), `${what}: ${JSON.stringify(seen)}`);
    console.log(`strip ${what} (${input.length} bytes in, ${reference.payload.length} out): its result from ${fits} bytes free`);
  }
});

test("a strip's rejection comes before its payload is reserved (review of #313)", { skip }, () => {
  // A 64 MiB gzip payload with 8 MiB free: the rejection (or the call
  // failure) main gave, found by the dry run before anything input-sized is
  // reserved, not FH_E_RANGE.
  const big = new Uint8Array(64 * 2 ** 20).fill(0x41);
  const join = (head) => gzipSync(Buffer.concat([Buffer.from(head, "latin1"), big]));
  const cases = [
    ["a BOM", join("\xef\xbb\xbf>s\n"), "fasta", "rejected:R7.byte-order-mark"],
    ["a late header line", join(">s\nACGT\n;~late: 1\n"), "fasta", "rejected:R10.late-header"],
    ["a GFF3 header before its version line", join("#~a: 1\n"), "gff3", "rejected:G1.header-before-version-line"],
    ["a header over its limit", join(";~a: " + "x".repeat(1100000) + "\n>s\n"), "fasta", "rejected:LIMIT.header-bytes"],
    ["a sniffed metadata document", join("schema: x\n"), "auto", "error:3"],
  ];
  const module_ = sweepModule();
  for (const [what, input, container, expected] of cases) {
    const core = sweepCore(module_);
    const engine = core.engine();
    let toHold = 2 ** 32 - core.memoryBytes - 8 * 2 ** 20;
    while (toHold > 2 ** 16) {
      const before = core.memoryBytes;
      const n = Math.min(2 ** 31 - 2 ** 17, toHold - 32);
      assert.ok(core.rawNumber("fh_alloc", n) > 0, what);
      toHold -= core.memoryBytes - before;
    }
    let got;
    try {
      const r = engine.strip(input, { container });
      got = `${r.status}:${r.diagnostic?.code}`;
    } catch (e) {
      got = `error:${e.code}`;
    }
    assert.equal(got, expected, what);
    assert.equal(core.poisoned, false, what);
  }
});

test("a combine's rejection comes before its output is reserved (Tools#314)", { skip }, () => {
  // Spec 017 T087: a 64 MiB payload with 8 MiB free beside the inputs gives
  // the rejection memory enough gives, plain, gzip and BGZF, not FH_E_RANGE:
  // a gzip/BGZF sequence is measured by a dry run of the strip before
  // anything its size is reserved (and the dry run stops at the rejected
  // byte), and a plain one whose buffer does not fit is measured before the
  // error. A clean sequence is FH_E_RANGE. Before, the buffer was reserved
  // first (for gzip after inflating the whole sequence).
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const gff3Meta = corpus("valid/fhgff3-crlf.fhgff3.gff3");
  const big = fastaBody(64 * 2 ** 20).subarray(3);
  const cases = [
    ["a BOM", file, "fasta", "\xef\xbb\xbf>s\n", "rejected:R7.byte-order-mark"],
    ["a late header line", file, "fasta", ">s\nACGT\n;~late: 1\n", "rejected:R10.late-header"],
    ["a GFF3 header before its version line", gff3Meta, "gff3", "#~a: 1\n", "rejected:G1.header-before-version-line"],
    ["a header over its limit", file, "fasta", ";~a: " + "x".repeat(1100000) + "\n>s\n", "rejected:LIMIT.header-bytes"],
    ["a GFF3 line 1 that is no version line", gff3Meta, "gff3", "chr1\t.\tgene\n", "rejected:G1.bad-version-line"],
    ["a clean sequence", file, "fasta", ">s\n", "error:4"],
  ];
  const module_ = sweepModule();
  for (const [what, metadata, container, head, expected] of cases) {
    const plain = Buffer.concat([Buffer.from(head, "latin1"), big]);
    for (const [variant, seq] of [["plain", plain], ["gzip", gzipSync(plain)], ["bgzf", gzipMembers(plain, 65280)]]) {
      const core = sweepCore(module_);
      const engine = core.engine();
      let toHold = 2 ** 32 - core.memoryBytes - 8 * 2 ** 20 - seq.length - metadata.length;
      while (toHold > 2 ** 16) {
        const before = core.memoryBytes;
        const n = Math.min(2 ** 31 - 2 ** 17, toHold - 32);
        assert.ok(core.rawNumber("fh_alloc", n) > 0, what);
        toHold -= core.memoryBytes - before;
      }
      let got;
      try {
        const r = engine.combine(metadata, seq, { metadataContainer: container, container });
        got = r.status === "written" ? "written" : `${r.status}:${r.diagnostic.code}`;
      } catch (e) {
        got = `error:${e.code}`;
        assert.match(e.message, /memory ran out holding the combined output in memory/, `${what} ${variant}`);
      }
      assert.equal(got, expected, `${what} ${variant}`);
      assert.equal(core.poisoned, false, `${what} ${variant}`);
    }
  }
});

test("a small plain strip needs only a little room (review of #313)", { skip }, () => {
  // A plain input builds no inflater, so its strip reserves 16 KiB beside
  // the payload (plus the input, under 64 KiB, when sniffed), not 512 KiB:
  // with 192 KiB free a small FASTA strips, explicit and sniffed.
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const module_ = sweepModule();
  const reference = load().engine().strip(file, { container: "fasta" });
  for (const container of ["fasta", "auto"]) {
    const core = sweepCore(module_);
    const engine = core.engine();
    let toHold = 2 ** 32 - core.memoryBytes - 192 * 2 ** 10;
    while (toHold > 2 ** 16) {
      const before = core.memoryBytes;
      const n = Math.min(2 ** 31 - 2 ** 17, toHold - 32);
      assert.ok(core.rawNumber("fh_alloc", n) > 0, container);
      toHold -= core.memoryBytes - before;
    }
    const r = engine.strip(file, { container });
    assert.equal(r.status, "stripped", container);
    assert.deepEqual(r.payload, reference.payload, container);
  }
});

test("text that only looks like exponents, and comments in a header phase, are not charged room (review of #308)", { skip }, () => {
  // A record whose author's name, a comment or hex digests look like
  // exponent numbers gives its result with 32 MiB free: only number tokens where a
  // value starts are charged for their expansion. So does a restamp of a
  // file with megabytes of comment, pragma or stray lines in its header
  // phase (re-review of #308: they cost nothing in a plain file).
  const module_ = sweepModule();
  const BV = "schema: https://w3id.org/fair-bioheaders/fhr/v0.4.0\nschemaVersion: '2.0'\ngenome: Synthetic\ntaxon:\n  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606\nversion: 1.0.0\nassemblyAuthor:\n- name: A\ndateCreated: '2026-10-08'\nmasking: not-masked\n";
  const hex = Array.from({ length: 4500 }, (_, i) => `- name: ${createHash("sha256").update(String(i)).digest("hex")}\n`).join("");
  const yaml = (text) => [utf8(text), "metadata-yaml", fastaBody(1024), "fasta"];
  const latin1 = (bytes) => Buffer.from(bytes).toString("latin1");
  // A file with `count` lines after its last header line (or before its
  // first `>`), restamped.
  const padded = (bytes, container, line, count, at) => {
    const text = latin1(bytes);
    const eol = text.includes("\r\n") ? "\r\n" : "\n";
    const j = at === ">" ? text.indexOf(">") : text.indexOf("\n", text.lastIndexOf("\n#~") + 1) + 1;
    const file = new Uint8Array(Buffer.from(text.slice(0, j) + (line + eol).repeat(count) + text.slice(j), "latin1"));
    return [file, container, file, container];
  };
  const cases = [
    ["a quoted name", ...yaml(BV + 'metadataAuthor:\n- name: "' + "1e999x".repeat(100000) + '"\n')],
    ["a comment", ...yaml(BV + "metadataAuthor:\n- name: B\n# " + "1e999 ".repeat(100000) + "\n")],
    ["hex names", ...yaml(BV + "metadataAuthor:\n" + hex)],
    ["GFF3 pragmas", ...padded(readFileSync(new URL("../../../../examples/fhgff3/annotation.fhgff3.gff3", import.meta.url)), "gff3", "##sequence-region scaffold_000001 1 1234567", 60000)],
    ["FASTA stray lines", ...padded(corpus("valid/fasta-lf.fhr.fasta"), "fasta", "ACGT".repeat(16), 50000, ">")],
    ["GFA comments", ...padded(corpus("valid/gfa-checksum-first.fhr.gfa"), "gfa", "# a comment line of about sixty-four bytes " + ".".repeat(20), 50000)],
  ];
  const free = 32 * 2 ** 20;
  const STEP = 2 ** 16;
  for (const [what, metadata, metadataContainer, seq, container] of cases) {
    const opts = { metadataContainer, container };
    const reference = load().engine().combine(metadata, seq, opts);
    if (metadataContainer !== "metadata-yaml") assert.equal(reference.status, "written", what);
    const core = sweepCore(module_);
    let toHold = 2 ** 32 - core.memoryBytes - free;
    while (toHold > STEP) {
      const before = core.memoryBytes;
      assert.ok(core.rawNumber("fh_alloc", Math.min(2 ** 31 - 2 ** 17, toHold - 32)) > 0, what);
      toHold -= core.memoryBytes - before;
    }
    const r = core.engine().combine(metadata, seq, opts);
    assert.equal(r.status, reference.status, what);
    assert.equal(r.diagnostic?.code, reference.diagnostic?.code, what);
    assert.deepEqual(r.output, reference.output, what);
  }
});

test("maxResultDataBytes can only be lowered; an output over it is FH_E_RANGE and does not poison", { skip }, () => {
  const core = load();
  for (const bad of [MAX_RESULT_DATA_BYTES + 1, NaN, -1, 1.5, Infinity]) {
    assert.throws(() => {
      core.maxResultDataBytes = bad;
    }, RangeError);
  }
  assert.equal(core.maxResultDataBytes, MAX_RESULT_DATA_BYTES);
  const engine = core.engine();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const whole = engine.convert(file, { from: "fasta", to: "metadata-json" });
  core.maxResultDataBytes = whole.output.length - 1;
  assert.throws(() => engine.convert(file, { from: "fasta", to: "metadata-json" }), (e) => e instanceof FhError && e.code === 4 && /output is \d+ bytes, over/.test(e.message));
  const stripped = engine.strip(file, { container: "fasta" });
  core.maxResultDataBytes = stripped.payload.length - 1;
  assert.throws(() => engine.strip(file, { container: "fasta" }), (e) => e instanceof FhError && e.code === 4);
  assert.equal(core.poisoned, false);
  core.maxResultDataBytes = MAX_RESULT_DATA_BYTES;
  assert.deepEqual(engine.convert(file, { from: "fasta", to: "metadata-json" }).output, whole.output);
});

test("pointers and lengths past 2 GiB are unsigned (the heap above 2^31)", { skip }, () => {
  // An 8 MiB FASTA: too big for the free space below the held block, so its
  // copy and the strip payload land above 2^31.
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const start = file.indexOf(">".charCodeAt(0));
  const big = new Uint8Array(8 * 2 ** 20).fill(0x41);
  big.set(file.subarray(0, start));
  big.set(utf8(">s\n"), start);
  for (let i = start + 3 + 80; i < big.length; i += 81) big[i] = 0x0a;
  big[big.length - 1] = 0x0a;
  const low = load().engine();
  const want = { verify: low.verify(big).json, strip: low.strip(big, { container: "fasta" }) };

  const core = load();
  const engine = core.engine();
  const HOLD = 2 ** 31 - 2 ** 17; // about the largest block the allocator gives
  const hold = core.rawNumber("fh_alloc", HOLD);
  assert.ok(hold > 0, "could not hold 2 GiB");
  const probe = core.rawNumber("fh_alloc", big.length);
  assert.ok(probe > 2 ** 31, `an 8 MiB allocation at ${probe} is not above 2 GiB`);
  core.rawVoid("fh_free", probe, big.length);
  assert.equal(engine.verify(big).json, want.verify);
  const stripped = engine.strip(big, { container: "fasta" });
  assert.equal(stripped.json, want.strip.json);
  assert.equal(stripped.status, "stripped");
  assert.deepEqual(stripped.payload, big.subarray(start));
  const s = engine.stream();
  for (let i = 0; i < big.length; i += 2 ** 20) s.feed(big.subarray(i, i + 2 ** 20));
  assert.equal(s.finish().json, want.verify);
  s.free();
  assert.equal(engine.verify(file).checksum.matches, true);
  assert.equal(core.poisoned, false);
  core.rawVoid("fh_free", hold, HOLD);
});

test("an input the module cannot hold is FH_E_RANGE and does not poison", { skip }, () => {
  const core = load();
  const engine = core.engine();
  assert.equal(core.rawNumber("fh_alloc", MAX_INPUT_BYTES + 1), 0); // over isize::MAX
  const a = core.rawNumber("fh_alloc", 2.1e9);
  const b = core.rawNumber("fh_alloc", 2.1e9);
  assert.ok(a > 0 && b > 0, "could not fill linear memory");
  // Linear memory is now nearly 4 GiB: the next input cannot be allocated.
  assert.throws(() => engine.verify(new Uint8Array(400 * 2 ** 20)), (e) => e instanceof FhError && e.code === 4);
  assert.equal(core.poisoned, false);
  core.rawVoid("fh_free", a, 2.1e9);
  core.rawVoid("fh_free", b, 2.1e9);
  assert.equal(engine.verify(corpus("valid/fasta-lf.fhr.fasta")).outcome, "valid");
});

test("a stack overflow escaping the module poisons the instance (FH_E_INTERNAL)", { skip }, () => {
  const core = load();
  // Depth limits raised far past the defaults: the engine recurses until a stack gives out.
  const engine = core.engine({ raise_limits: { yaml_depth: 10000000, yaml_nodes: 100000000 } });
  const n = 200000;
  const doc = '{"a":' + "[".repeat(n) + "]".repeat(n) + "}";
  assert.throws(() => engine.verify(doc, { container: "metadata-json" }), (e) => e instanceof FhError && e.code === 9);
  assert.equal(core.poisoned, true);
  assert.throws(() => engine.info(), (e) => e.code === 5);
});

test("a trap is FH_E_INTERNAL with the panic message and poisons the instance", { skip: !FAULT }, () => {
  const core = FhCore.fromModule(new WebAssembly.Module(readFileSync(FAULT)));
  const engine = core.engine();
  assert.throws(
    () => core.raw("fh_test_panic", engine.handle),
    (e) => e instanceof FhError && e.code === 9 && /fault-injection: deliberate engine panic/.test(e.message),
  );
  assert.equal(core.poisoned, true);
  assert.throws(() => engine.info(), (e) => e.code === 5);
});

test("a chunked strip: payload pieces, the result, and a rejection", { skip }, async () => {
  const core = load();
  const engine = core.engine();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const whole = engine.strip(file, { container: "fasta" });
  for (const size of [1, 3, 64, file.length]) {
    const s = engine.stripStream({ container: "fasta" });
    const pieces = [];
    for (let i = 0; i < file.length; i += size) pieces.push(s.feed(file.subarray(i, i + size)));
    const result = s.finish();
    pieces.push(result.payload);
    s.free();
    assert.equal(result.json, whole.json);
    assert.deepEqual(new Uint8Array(Buffer.concat(pieces)), whole.payload);
  }
  // stripChunks hands every piece to the callback, awaiting each.
  const got = [];
  const result = await engine.stripChunks([file.subarray(0, 100), file.subarray(100)], async (p) => {
    await new Promise((resolve) => setImmediate(resolve));
    got.push(p);
  });
  assert.equal(result.status, "stripped");
  assert.equal(result.payload, undefined);
  assert.deepEqual(new Uint8Array(Buffer.concat(got)), whole.payload);
  // stripChunks throws on a rejection, after the payload it already handed
  // over: a late header line while feeding, a truncated or corrupt gzip
  // member only at the end (its whole payload went out first).
  const plain = utf8(";~a: b\n>s\n" + "ACGT\n".repeat(20000));
  const gz = gzipSync(plain);
  const badCrc = Buffer.from(gz);
  badCrc.fill(0, gz.length - 8, gz.length - 4);
  for (const [data, code, all] of [
    [utf8(";~a: b\n>s\nACGT\n;~late: x\n"), "R10.late-header", false],
    [gz.subarray(0, gz.length - 4), "R1.gzip-truncated", true],
    [badCrc, "R1.gzip-crc-mismatch", true],
  ]) {
    let delivered = 0;
    await assert.rejects(
      engine.stripChunks([data.subarray(0, 100), data.subarray(100)], (p) => {
        delivered += p.length;
      }),
      (e) => {
        assert.ok(e instanceof FhStripRejected, String(e));
        assert.equal(e.diagnostic.code, code);
        assert.equal(e.written_bytes, delivered);
        assert.equal(e.result.status, "rejected");
        if (all) assert.equal(delivered, plain.length - 7);
        return true;
      },
    );
    // The whole-input strip is all-or-nothing: an empty payload.
    const atomic = engine.strip(data);
    assert.equal(atomic.status, "rejected");
    assert.equal(atomic.written_bytes, 0);
    assert.deepEqual(atomic.payload, new Uint8Array(0));
  }
  // A late header line: rejected, later feeds release nothing, finish reports what was released.
  const s = engine.stripStream({ container: "fasta" });
  const first = s.feed(utf8(";~a: b\n>s\nACGT\n"));
  assert.equal(s.rejected, false);
  assert.equal(new TextDecoder().decode(first), ">s\nACGT\n");
  assert.equal(s.feed(utf8(">t\nA\n;~late: x\n")).length, 0);
  assert.equal(s.rejected, true);
  assert.equal(s.feed(utf8(">u\nC\n")).length, 0);
  const rejected = s.finish();
  assert.equal(rejected.status, "rejected");
  assert.equal(rejected.written_bytes, first.length);
  assert.equal(rejected.diagnostic.code, "R10.late-header");
  assert.throws(() => s.finish(), (e) => e.code === 5);
  assert.throws(() => s.feed("x"), (e) => e.code === 5);
  s.free();
  // A metadata container is an invalid argument, as for strip().
  assert.throws(() => engine.stripStream({ container: "metadata-yaml" }), (e) => e.code === 3);
  // A strip stream is not a verify stream.
  const v = engine.stream();
  assert.equal(core.raw("fh_strip_stream_feed", v.handle, utf8("x")).rc, 2);
  v.free();
  assert.equal(core.poisoned, false);
});

sweep("memory-2")("a 3.2 GB FASTA strips in bounded memory", { skip }, () => {
  // A human-genome-sized input, generated chunk by chunk and never held:
  // the header block of a corpus file, then 1 MiB chunks of 80-column
  // sequence. Linear memory must stay under a fixed bound however much
  // goes through, and the payload must be exact.
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const header = file.subarray(0, file.indexOf(">".charCodeAt(0)));
  const CHUNK = 2 ** 20;
  const body = new Uint8Array(CHUNK).fill(0x41);
  body.set(utf8(">chr\n"));
  for (let i = 5 + 80; i < CHUNK; i += 81) body[i] = 0x0a;
  body[CHUNK - 1] = 0x0a;
  const chunks = 3052; // 3.2 GB of body
  const core = load();
  const engine = core.engine();
  const s = engine.stripStream({ container: "fasta" });
  const want = createHash("sha256");
  const got = createHash("sha256");
  let released = 0;
  got.update(s.feed(header));
  const base = core.memoryBytes;
  for (let i = 0; i < chunks; i++) {
    want.update(body);
    const piece = s.feed(body);
    released += piece.length;
    got.update(piece);
  }
  const result = s.finish();
  got.update(result.payload);
  released += result.payload.length;
  s.free();
  assert.equal(result.status, "stripped");
  assert.equal(result.payload_bytes, chunks * CHUNK);
  assert.equal(released, chunks * CHUNK);
  assert.equal(got.digest("hex"), want.digest("hex"));
  const BOUND = 32 * 2 ** 20;
  assert.ok(core.memoryBytes <= BOUND, `linear memory ${core.memoryBytes} > ${BOUND}`);
  assert.ok(core.memoryBytes - base <= 8 * 2 ** 20, `linear memory grew ${core.memoryBytes - base} bytes`);
  console.log(`3.2 GB strip: linear memory ${core.memoryBytes} bytes (after the header ${base})`);
});

sweep("memory-2")("a 3 GB gzip of N lines (about 290:1) strips in bounded memory", { skip }, async () => {
  // Gzip members of 1 MiB of N lines each (about 3.6 KiB compressed), 3,000
  // of them: 11 MB compressed fed as ONE chunk, 3 GB of payload. A feed stops
  // once it has released its budget, so linear memory stays small however
  // compressible the input is.
  const LINE = 81;
  const block = new Uint8Array(LINE * 12945).fill(0x4e);
  for (let i = 80; i < block.length; i += LINE) block[i] = 0x0a;
  const MEMBERS = 3000;
  const head = gzipSync(utf8(";~a: b\n>chr\n"), { level: 9 });
  const member = gzipSync(block, { level: 9 });
  const gz = new Uint8Array(head.length + MEMBERS * member.length);
  gz.set(head);
  for (let i = 0; i < MEMBERS; i++) gz.set(member, head.length + i * member.length);
  const want = createHash("sha256").update(utf8(">chr\n"));
  for (let i = 0; i < MEMBERS; i++) want.update(block);
  const core = load();
  const engine = core.engine();
  const got = createHash("sha256");
  let released = 0;
  let largest = 0;
  const result = await engine.stripChunks([gz], (piece) => {
    largest = Math.max(largest, piece.length);
    released += piece.length;
    got.update(piece);
  });
  const payload = 5 + MEMBERS * block.length;
  assert.equal(result.status, "stripped");
  assert.equal(result.payload_bytes, payload);
  assert.equal(released, payload);
  assert.equal(got.digest("hex"), want.digest("hex"));
  assert.ok(largest < 2.1 * 2 ** 20, `a piece of ${largest} bytes`);
  const BOUND = 32 * 2 ** 20;
  assert.ok(core.memoryBytes <= BOUND, `linear memory ${core.memoryBytes} > ${BOUND}`);
  console.log(`3 GB gzip strip (${gz.length} compressed bytes, one chunk): linear memory ${core.memoryBytes} bytes, largest piece ${largest}`);
});

// ---------------------------------------------------------------- parent links (interface 0.6)

const fht = (rel) => corpus(`fht-v0.7.0/${rel}`);
const devParent = (name) => new Uint8Array(readFileSync(join(SPEC, "drafts/fht/upstream/conformance/parents", name)));
const example = (rel) => new Uint8Array(readFileSync(new URL(`../../../../examples/${rel}`, import.meta.url)));
const latin1 = (b) => Buffer.from(b).toString("latin1");
const fromLatin1 = (t) => new Uint8Array(Buffer.from(t, "latin1"));

// A target whose one claim names `parent`'s recomputed digest: the
// mismatched vector with its claimed checksum replaced, restamped.
function passingTarget(engine, parent) {
  const target = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
  const claimed = engine.verifyParentLinks(target, []).claims[0].checksum;
  const digest = engine.verify(parent).checksum.computed;
  const edited = fromLatin1(latin1(target).replace(claimed, digest));
  const restamped = engine.combine(edited, edited, { metadataContainer: "fasta", container: "fasta" });
  return restamped.status === "written" ? restamped.output : edited;
}

test("parent links: verdicts, shapes, reference views, gzip parents, a buffer given twice", { skip }, () => {
  const core = load();
  const engine = core.engine();
  const parent = devParent("parent-genome.fhr.fasta");
  const mismatched = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");

  const r = engine.verifyParentLinks(mismatched, [{ label: "parents/parent-genome.fhr.fasta", data: parent }]);
  assert.deepEqual(Object.keys(r), ["status", "require_all", "claims", "parents", "target", "diagnostics", "notices"]);
  assert.equal(r.status, "fail");
  assert.equal(r.require_all, false);
  assert.deepEqual(Object.keys(r.claims[0]), ["index", "header_type", "checksum", "relationship", "verdict", "reason", "parents"]);
  assert.equal(r.claims[0].verdict, "checked-fail");
  assert.deepEqual(r.claims[0].parents, [0]);
  assert.deepEqual(Object.keys(r.parents[0]), ["label", "disposition", "code", "message", "report", "reference"]);
  assert.equal(r.parents[0].disposition, "compared-no-match");
  assert.equal(r.parents[0].report.outcome, "invalid");
  assert.deepEqual(Object.keys(r.parents[0].reference), ["status", "checksum", "header_type", "metadata", "reason", "type", "message", "exact", "diagnostic"]);
  assert.equal(r.parents[0].reference.status, "read");
  assert.equal(r.parents[0].reference.checksum, r.parents[0].report.checksum.computed);
  assert.equal(r.parents[0].reference.exact, null);
  assert.equal(r.target.outcome, "valid");
  assert.equal(r.diagnostics[0].code, "C3.link-checksum-mismatch");
  assert.equal(r.diagnostics[0].parent, null);
  assert.equal(r.diagnostics[1].parent, 0);
  assert.equal(r.notices.length, 1);
  assert.equal(typeof r.json, "string");

  // Without parents nothing is checked: not-run, never pass; require_all
  // makes it a failure.
  assert.equal(engine.verifyParentLinks(mismatched, []).status, "not-run");
  const strict = engine.verifyParentLinks(mismatched, [], { requireAll: true });
  assert.equal(strict.status, "fail");
  assert.equal(strict.require_all, true);
  assert.equal(strict.diagnostics.at(-1).code, "C3.strict-unchecked-required");

  // A claim that matches: pass, recorded-match.
  const passing = passingTarget(engine, parent);
  const ok = engine.verifyParentLinks(passing, [{ label: "p", data: parent, container: "fasta" }], { targetContainer: "fasta" });
  assert.equal(ok.status, "pass");
  assert.equal(ok.claims[0].verdict, "checked-pass");
  assert.equal(ok.parents[0].disposition, "recorded-match");

  // gzip and BGZF-like (multi-member) parents and target give the same document.
  const members = new Uint8Array([...gzipSync(parent.subarray(0, 100)), ...gzipSync(parent.subarray(100))]);
  for (const [what, data] of [["gzip", gzipSync(parent)], ["members", members]]) {
    const g = engine.verifyParentLinks(passing, [{ label: "p", data, container: "fasta" }], { targetContainer: "fasta" });
    assert.equal(g.json, ok.json, what);
    assert.equal(engine.verifyParentLinks(gzipSync(passing), [{ label: "p", data }]).json, engine.verifyParentLinks(passing, [{ label: "p", data: parent }]).json, `${what} target`);
  }

  // The reference view: an unread reason and its exact flag; an unsupported
  // container; a raise (a YAML syntax error: its message is not PyYAML's own
  // text, so not exact, as natively).
  const head = latin1(parent);
  const views = engine.verifyParentLinks(parent, [
    { label: "inf.fa", data: fromLatin1(";~x-junk: .inf\n" + head), container: "fasta" },
    { label: "twice.fa", data: fromLatin1(`;~x-junk: [${"9".repeat(4301)}, ${"9".repeat(4302)}]\n` + head), container: "fasta" },
    { label: "meta.yaml", data: parent, container: "metadata-yaml" },
    { label: "yaml.fa", data: fromLatin1(";~a: b: c\n" + head), container: "fasta" },
  ]);
  const ref = views.parents.map((p) => p.reference);
  assert.deepEqual(ref.map((v) => [v.status, v.exact]), [["unread", true], ["unread", false], ["unread", true], ["raised", false]]);
  assert.equal(ref[0].reason, "FHR: x-junk is not a finite number (FORMAT.md R13)");
  assert.equal(ref[2].reason, "unsupported file type");
  assert.equal(ref[3].type, "YAMLError");

  // Labels are verbatim in the rows and escaped in messages; the same
  // buffer given as two parents (and as the target) is copied in once and
  // gives what two copies give.
  const labels = [{ label: "a\nb‮", data: parent }, { label: "a\nb‮", data: parent.slice() }];
  const twice = engine.verifyParentLinks(mismatched, labels);
  assert.equal(twice.parents[0].label, "a\nb‮");
  assert.ok(twice.diagnostics[0].message.includes("a\\x0ab\\u202e"), twice.diagnostics[0].message);
  assert.equal(engine.verifyParentLinks(mismatched, [labels[0], { ...labels[1], data: parent }]).json, twice.json);
  assert.equal(engine.verifyParentLinks(parent, [{ label: "self", data: parent }]).parents[0].report.outcome, "invalid");
  assert.equal(core.poisoned, false);
});

test("parent links: argument checks and limits", { skip }, () => {
  const core = load();
  const engine = core.engine();
  const parent = devParent("parent-genome.fhr.fasta");
  const target = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
  const one = [{ label: "p", data: parent }];
  const code = (f) => {
    try {
      f();
    } catch (e) {
      assert.ok(e instanceof FhError, String(e));
      return [e.code, e.message];
    }
    return [0, ""];
  };
  // Container names are checked by the host, codes by the module.
  assert.equal(code(() => engine.verifyParentLinks(target, [{ label: "p", data: parent, container: "nope" }]))[0], 3);
  assert.deepEqual(code(() => engine.verifyParentLinks(target, one, { targetContainer: 7 })), [3, "unknown target container"]);
  assert.deepEqual(code(() => engine.verifyParentLinks(target, [{ label: "p", data: parent, container: -2 }])), [3, "parent 0: unknown container"]);
  assert.deepEqual(code(() => engine.verifyParentLinks(target, [one[0], { label: new Uint8Array([0xff]), data: parent }])), [3, "parent 1: label is not UTF-8"]);
  assert.throws(() => engine.verifyParentLinks(target, "nope"), TypeError);
  // Options that are not an object are an argument error, in every call
  // that takes them (review of #315), not a bare TypeError.
  const file = corpus("valid/fasta-lf.fhr.fasta");
  for (const bad of [null, 7, "fasta"]) {
    const calls = {
      verifyParentLinks: () => engine.verifyParentLinks(target, one, bad),
      verify: () => engine.verify(file, bad),
      validate: () => engine.validate(file, bad),
      stream: () => engine.stream(bad),
      stripStream: () => engine.stripStream(bad),
      strip: () => engine.strip(file, bad),
      combine: () => engine.combine(file, file, bad),
      convert: () => engine.convert(file, bad),
    };
    for (const [name, call] of Object.entries(calls)) {
      const [rc, message] = code(call);
      assert.equal(rc, 3, `${name}(${bad})`);
      assert.match(message, new RegExp(`^${name}: options must be an object`), name);
    }
  }
  assert.equal(engine.verify(file).outcome, "valid");
  const raw = (flags) => core.rawParentLinks(engine.handle, 0, target, one, flags);
  assert.equal(raw(PARENT_LINKS.REQUIRE_ALL).rc, 0);
  assert.equal(raw(2).rc, 3);
  assert.equal(JSON.parse(raw(0x80000001).json).message, "unknown flags 0x80000001");
  assert.equal(core.rawParentLinks(987654, 0, target, one, 0).rc, 2);
  // The descriptor table: not a multiple of 20 bytes, and NULL pointers
  // with nonzero lengths.
  assert.equal(core.raw("fh_verify_parent_links", engine.handle, 0, target, new Uint8Array(19), 0).rc, 3);
  const table = (words) => {
    const t = new Uint8Array(20);
    const v = new DataView(t.buffer);
    words.forEach((w, i) => v.setUint32(4 * i, w, true));
    return t;
  };
  const nullLabel = core.raw("fh_verify_parent_links", engine.handle, 0, target, table([0, 5, 0, 0, 0]), 0);
  assert.deepEqual([nullLabel.rc, JSON.parse(nullLabel.json).message], [1, "parent 0: label is NULL with nonzero length"]);
  assert.equal(core.raw("fh_verify_parent_links", engine.handle, 0, target, table([0, 0, 0, 0, 7]), 0).rc, 1);
  // An empty table and an empty target are fine.
  assert.equal(core.raw("fh_verify_parent_links", engine.handle, 0, target, table([0, 0, 0, 0, 0]), 0).rc, 0);
  assert.equal(engine.verifyParentLinks(new Uint8Array(0), []).status, "not-run");

  // Limits: the engine's, checked after the arguments and before anything
  // is read; raisable.
  const narrow = core.engine({ limits: { parent_link_parents: 1, parent_link_label_bytes: 4 } });
  assert.deepEqual(code(() => narrow.verifyParentLinks(target, [one[0], one[0]])), [3, "invalid argument: 2 parents supplied; the parent_link_parents limit is 1"]);
  assert.deepEqual(code(() => narrow.verifyParentLinks(target, [{ label: "12345", data: parent }])), [3, "invalid argument: parent 0: label is 5 bytes; the parent_link_label_bytes limit is 4"]);
  assert.equal(narrow.verifyParentLinks(target, [{ label: "1234", data: parent }]).status, "fail");
  assert.equal(code(() => narrow.verifyParentLinks(target, [one[0], { label: new Uint8Array([0xff]), data: parent }]))[0], 3);
  const tiny = utf8(">s\nA\n");
  const many = Array.from({ length: 4097 }, (_, i) => ({ label: `p${i}`, data: tiny }));
  assert.equal(code(() => engine.verifyParentLinks(target, many))[0], 3);
  assert.equal(code(() => engine.verifyParentLinks(target, [{ label: "x".repeat(4097), data: tiny }]))[0], 3);
  const raised = core.engine({ raise_limits: { parent_link_parents: 5000 } });
  const r = raised.verifyParentLinks(target, many);
  assert.equal(r.parents.length, 4097);
  assert.equal(r.parents[4096].label, "p4096");
  assert.equal(r.claims[0].reason, "no-readable-parent-of-type");
  assert.equal(core.poisoned, false);
});

// Parents with header blocks of `keys` extension keys of `width` bytes and
// a FASTA body of `body` bytes.
function parentWithHeader(keys, width, body) {
  const header = latin1(extensionMetadata(keys, width))
    .split("\n")
    .filter((l) => l.length > 0)
    .map((l) => `;~${l}\n`)
    .join("");
  const b = fastaBody(body);
  const out = new Uint8Array(header.length + b.length);
  out.set(fromLatin1(header));
  out.set(b, header.length);
  return out;
}

sweep("memory-3")("parent links across the point where memory runs out: FH_E_RANGE or its result, never a trap", { skip }, () => {
  // Spec 017 T013c: free memory swept from where the inputs just fit to
  // 2 MiB past where the call first gives its result (`sweepFree`: 64 KiB
  // steps from 8 MiB below it, 1 MiB steps before that). Every step
  // is FH_E_RANGE (the host's condition) or that result, byte for byte, and
  // the instance stays usable: working room is reserved fallibly for the
  // call's tables, before each input is read, for the verdicts and for the
  // document, which is written into one buffer of its exact size.
  const module_ = sweepModule();
  const target = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
  const parent = devParent("parent-genome.fhr.fasta");
  const big = parentWithHeader(10, 20, 2 * 2 ** 20);
  const header = (i) => parentWithHeader(2000 + i, 100, 4096);
  const dense = fromLatin1(`;~x: [${"{a: 1}, ".repeat(6500)}1]\n` + latin1(parent));
  const tiny = utf8(">s\nA\n");
  // The slowest shapes (each step reads thousands of failing nodes).
  const SLOW = { coarse: 2 ** 22, fine: 2 ** 18 };
  const claimLines = Array.from({ length: 2000 }, (_, i) => `;~- headerType: FHR\n;~  checksum: c${i}\n`).join("");
  const manyClaims = fromLatin1(`;~schema: https://w3id.org/fair-bioheaders/fht/v0.7.0\n;~derivedFrom:\n${claimLines}>s\nACGT\n`);
  const cases = [
    ["golden", target, [{ label: "parents/parent-genome.fhr.fasta", data: parent }]],
    ["a 2 MiB parent", target, [{ label: "big", data: big }]],
    ["gzip parents", target, [0, 1, 2].map((i) => ({ label: `g${i}`, data: gzipSync(parentWithHeader(10, 20, 2 ** 20 + i), { level: 9 }) }))],
    ["gzip parent, sniffed", target, [{ label: "g", data: gzipSync(parent) }]],
    ["large headers", target, [0, 1, 2].map((i) => ({ label: `h${i}`, data: header(i), container: "fasta" }))],
    ["large header, gzip", target, [{ label: "hz", data: gzipSync(header(0)) }]],
    // Its unknown field fails the schema, so its 20,000 nodes are charged
    // as if each failed (review of #315).
    ["a dense header", target, [{ label: "d", data: dense, container: "fasta" }]],
    ["large metadata", target, [{ label: "m.yaml", data: extensionMetadata(2000, 100), container: "metadata-yaml" }]],
    ["many parents", target, Array.from({ length: 1000 }, (_, i) => ({ label: `${"l".repeat(100)}${i}`, data: i % 2 ? parent : tiny }))],
    ["many claims", manyClaims, Array.from({ length: 100 }, (_, i) => ({ label: `p${i}`, data: i % 2 ? parent : tiny }))],
    ["a large target", parentWithHeader(2000, 100, 2 ** 20), [{ label: "p", data: parent }]],
    // Review of #315: records that fail their schema item by item, or keep a
    // warning a node, as the target, as a parent and as metadata.
    ["a target failing its schema item by item", failingList("fasta"), []],
    ["an FHT target of empty claims", fromLatin1(`;~schema: https://w3id.org/fair-bioheaders/fht/v0.7.0\n;~derivedFrom: [${"{}, ".repeat(4000)}{}]\n>s\nACGT\n`), [], undefined, SLOW],
    ["a parent failing its schema item by item", tiny, [{ label: "p", data: failingList("fasta") }]],
    ["a metadata target failing its schema item by item", failingList("yaml"), [], "metadata-yaml"],
    ["a link warning a node", failingList("fasta", 13000, "mailto:a"), [], undefined, SLOW],
    // A `*` in prose is not an alias: it no longer charges the node limit.
    ["a star in a parent's text", target, [{ label: "s", data: fromLatin1(";~x-note: grown in *E. coli* & *B. subtilis*\n" + latin1(parent)) }]],
    // The largest: a list at the node limit (about 20,000 nodes).
    ["a target failing its schema at the node limit", failingList("fasta", 19900), [], undefined, { coarse: 2 ** 23, fine: 2 ** 18 }],
    // Tools#336 (review of #339): a parent's flow collection past the node
    // limit, read for its verdict and again for its reference view, both
    // under the call's room: running out in either is FH_E_RANGE.
    ["a parent with a flow list of 150,001 one-item lists", tiny, [{ label: "p", data: flowRecord("a flow list of 150,001 one-item lists", "fasta") }]],
  ];
  const MAX = 2 ** 32;
  const STEP = 2 ** 16;
  const verifyFile = corpus("valid/fasta-lf.fhr.fasta");
  for (const [what, t, parents, targetContainer, steps] of cases) {
    const call = (engine) => engine.verifyParentLinks(t, parents, { targetContainer });
    const reference = call(load().engine());
    const inputs = new Set([t, ...parents.map((p) => p.data)]);
    const start = [...inputs].reduce((n, b) => n + b.length, 0);
    const attempt = (free) => {
      const core = sweepCore(module_);
      const engine = core.engine();
      let toHold = MAX - core.memoryBytes - free;
      const held = [];
      while (toHold > STEP) {
        const before = core.memoryBytes;
        const n = Math.min(2 ** 31 - 2 ** 17, toHold - 32);
        const p = core.rawNumber("fh_alloc", n);
        assert.ok(p > 0, what);
        held.push([p, n]);
        toHold -= core.memoryBytes - before;
      }
      let r;
      try {
        r = call(engine);
      } catch (e) {
        assert.ok(e instanceof FhError && e.code === 4, `${what}, ${free} bytes free: ${e.code} ${e.message}`);
        assert.match(e.message, /memory ran out|cannot allocate|does not fit/, what);
      }
      assert.equal(core.poisoned, false, `${what}, ${free} bytes free`);
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      assert.equal(engine.verify(verifyFile).outcome, "valid", what);
      if (r === undefined) return "range";
      assert.equal(r.json, reference.json, `${what}, ${free} bytes free`);
      return "result";
    };
    // The call checks records on a fresh engine: BAND.
    const { fits, range } = sweepFree(what, start, attempt, { ...steps, band: BAND });
    console.log(`parent links ${what}: inputs ${start} bytes, first result with ${fits} bytes free (${range} range steps)`);
    assert.ok(range > 0, `${what}: no FH_E_RANGE step`);
  }
});

// ---------------------------------------------------------------- FHGM (interface 0.7)

// A synthetic FHGFF3 carrier of `models` model records and gene rows,
// `rows` more mRNA rows, each record a revision of `previous`'s when given;
// `extra` header fields, `record(i)` appended to record i, `edit` applied to
// the text before its checksum is computed (unless `checksum` is given).
const FHGM_GENOME = '{"accession":"SYNTHETIC_ASSEMBLY.1","seqcol_id":"J3Hvvqu0USaOuxA-3wRFyZ3YPdnSEDCp"}';
function fhgmCarrier(engine, { models = 1, rows = 0, previous = null, extra = [], record = () => "", schema = "https://w3id.org/fair-bioheaders/fhgff3/v0.5.0", checksum = null, edit = (t) => t, tail = null } = {}) {
  const prev = previous ? latin1(previous).split("\n").find((l) => l.startsWith("#~checksum: ")).slice(12) : null;
  const version = prev ? 2 : 1;
  const recs = [];
  for (let i = 0; i < models; i++) {
    const pred = prev ? `,"predecessor":{"annotationChecksum":"${prev}","modelId":"m${i}","modelVersion":"1"}` : "";
    recs.push(`{"featureId":"g${i}","modelId":"m${i}","modelVersion":"${version}"${pred},"reference":{"genomeReference":${FHGM_GENOME}}${record(i)}}`);
  }
  const lines = [
    "##gff-version 3",
    `#~schema: ${JSON.stringify(schema)}`,
    '#~schemaVersion: "1.1"',
    '#~annotation: "Synthetic"',
    '#~taxon: {"name":"Synthetic example"}',
    '#~metadataAuthor: [{"name":"Example curator"}]',
    '#~dateCreated: "2026-11-10"',
    `#~genomeReference: ${FHGM_GENOME}`,
    `#~version: "${version}"`,
    ...extra.map((l) => `#~${l}`),
    `#~x-fhgm-models: [${recs.join(",")}]`,
    `#~checksum: ${checksum ?? "CHECKSUM"}`,
  ];
  const body = [];
  for (let i = 0; i < models; i++) body.push(`chr1\tsynthetic\tgene\t${10 * i + 1}\t${10 * i + 9}\t.\t+\t.\tID=g${i}`);
  for (let i = 0; i < rows; i++) body.push(`chr1\tsynthetic\tmRNA\t${i + 1}\t${i + 5}\t.\t+\t.\tID=r${i};Parent=g${i % Math.max(models, 1)}`);
  const text = utf8(edit(lines.join("\n") + "\n" + body.join("\n") + (body.length ? "\n" : "")));
  // `tail`: raw bytes after the rows (not necessarily UTF-8).
  let all = text;
  if (tail !== null) {
    all = new Uint8Array(text.length + tail.length);
    all.set(text);
    all.set(tail, text.length);
  }
  if (checksum !== null) return all;
  const sum = utf8(engine.verify(all, { container: "gff3" }).checksum.computed);
  const at = Buffer.from(all).indexOf("CHECKSUM");
  const out = new Uint8Array(all.length - 8 + sum.length);
  out.set(all.subarray(0, at));
  out.set(sum, at);
  out.set(all.subarray(at + 8), at + sum.length);
  return out;
}
// A gene row whose ID is `n` bytes of `byte` and a truncated escape (`%`):
// its refusal shows the ID backslash-replaced and repr'd, up to nine bytes
// a byte (review of #316, P1).
const fhgmBadIdRow = (n, byte = 0xff) => new Uint8Array([...utf8("chr1\ts\tgene\t1\t2\t.\t+\t.\tID="), ...new Uint8Array(n).fill(byte), ...utf8("%\n")]);
const fhgmItems = (n, item) => `[${Array(n).fill(item).join(",")}]`;

test("FHGM: verdicts, shapes, the closed lane, the draft lane, a raise, a limit, a buffer given twice", { skip }, () => {
  const core = load();
  const engine = core.engine();
  const on = { enabled: true };
  const c1 = fhgmCarrier(engine);
  const c2 = fhgmCarrier(engine, { previous: c1 });

  const r = engine.fhgmCheckModels(c2, [c1], on);
  assert.deepEqual(Object.keys(r), ["status", "report", "inexact", "divergences", "message", "raised", "diagnostic"]);
  assert.equal(r.status, "report");
  assert.deepEqual(Object.keys(r.report), ["label", "contract", "model", "header", "checksum", "feature", "feature_reason", "rule", "reason", "base", "base_sha256", "records", "pointers", "history", "disclosure", "rules", "snapshots", "warnings", "lines"]);
  assert.equal(r.report.label, "FHGM model 0.1");
  assert.equal(r.report.contract.status, "released");
  assert.equal(r.report.contract.modelContractVersion, "0.1");
  assert.deepEqual([r.report.model, r.report.header, r.report.checksum, r.report.feature], ["pass", "pass", "verify", "not-run"]);
  assert.deepEqual(r.report.pointers, [{ modelId: "m0", verdict: "resolvable", detail: r.report.pointers[0].detail }]);
  assert.equal(r.report.history, 1);
  assert.equal(r.report.rules.B1.status, "pass");
  assert.equal(r.report.snapshots[0].rules.B1.status, "pass");
  assert.equal(r.report.rules.K6.reason, "all predecessor claims resolved");
  assert.equal(engine.fhgmCheckModels(c1, [], on).report.rules.K6.reason, "no predecessor claims");
  for (const key of ["features", "geneIds", "enabld", Symbol("unknown")]) {
    assert.throws(() => engine.fhgmCheckModels(null, [], { [key]: [] }), /unknown option/);
  }
  assert.deepEqual(Object.keys(r.report.rules), ["B1", "K1", "K2", "K3", "K4", "K5", "K6"]);
  assert.deepEqual(Object.keys(r.report.rules.K1), ["status", "reason"]);
  assert.deepEqual(Object.keys(r.report.snapshots[0]), ["subject", "rules"]);
  assert.equal(r.report.snapshots[0].rules.K6.status, "not-run");
  assert.deepEqual([r.inexact, r.divergences, r.message, r.raised, r.diagnostic], [[], [], null, null, null]);

  // Without its predecessor the revision pointer is unresolvable (K6).
  const k6 = engine.fhgmCheckModels(c2, [], on);
  assert.deepEqual([k6.report.model, k6.report.rule, k6.report.pointers[0].verdict], ["reject", "K6", "unresolvable"]);
  assert.equal(k6.report.history, 0);

  // The lane is closed by default (the engine reads no environment), with
  // the reference's text; the draft lane is its own label and contract.
  for (const [opts, text] of [[undefined, "model 0.1"], [{}, "model 0.1"], [{ contract: "draft" }, "draft lane"]]) {
    const closed = engine.fhgmCheckModels(c2, [c1], opts);
    assert.equal(closed.status, "lane");
    assert.equal(closed.report, null);
    assert.equal(closed.message, `the FHGM ${text} is closed: set BIOHEADERS_EXPERIMENTAL_FHGM=1 to run model checks (default behaviour is unchanged without it)`);
  }
  const draft = engine.fhgmCheckModels(c2, [c1], { enabled: true, contract: "draft" });
  assert.equal(draft.report.label, "FHGM draft lane");
  assert.equal(draft.report.contract.status, "draft");
  assert.equal(draft.report.contract.modelContractVersion, null);
  assert.equal(draft.report.warnings.length, 1);
  assert.equal(draft.report.model, "pass");

  // B1, and a reason that is not PyYAML's own text (inexact).
  const b1 = engine.fhgmCheckModels(utf8("##gff-version 3\n#~a: b: c\n"), [], on);
  assert.deepEqual([b1.report.model, b1.report.rules.B1.status], ["not-run", "reject"]);
  assert.deepEqual([b1.report.rule, b1.report.records, b1.inexact], ["B1", null, ["reason"]]);
  // A raise reading the carrier: `raised` is `{ type, message, exact }`.
  const raising = new Uint8Array([...utf8("##gff-version 3\n#~y: "), 0xff, 10]);
  const raised = engine.fhgmCheckModels(raising, [], on);
  assert.equal(raised.status, "raised");
  assert.deepEqual(Object.keys(raised.raised), ["type", "message", "exact"]);
  // An engine limit: a `limit` with its diagnostic.
  const narrow = core.engine({ limits: { header_lines: 3 } });
  const limited = narrow.fhgmCheckModels(c2, [c1], on);
  assert.equal(limited.status, "limit");
  assert.equal(limited.diagnostic.code, "LIMIT.header-lines");

  // gzip carriers are not decompressed (the reference reads bytes); a
  // buffer given as the carrier and as predecessors, several times, is
  // copied in once and gives what separate copies give.
  assert.equal(engine.fhgmCheckModels(gzipSync(c2), [c1], on).report.model, "not-run");
  const separate = engine.fhgmCheckModels(c2, [c1.slice(), c2.slice(), c1.slice()], on);
  assert.equal(engine.fhgmCheckModels(c2, [c1, c2, c1], on).json, separate.json);
  assert.equal(engine.fhgmCheckModels(c1, [c1, c1], on).json, engine.fhgmCheckModels(c1, [c1.slice(), c1.slice()], on).json);
  // Strings are UTF-8 bytes.
  assert.equal(engine.fhgmCheckModels(latin1(c2), [latin1(c1)], on).json, r.json);
  assert.equal(engine.fhgmCheckModels(new Uint8Array(0), [], on).report.rule, "B1");
  assert.equal(core.poisoned, false);
});

test("FHGM: D4 separates the base, independent rules and blocked history", { skip }, () => {
  const core = load();
  const engine = core.engine();
  const check = (data, history = []) => engine.fhgmCheckModels(data, history, { enabled: true }).report;
  const carrier = fhgmCarrier(engine);
  const unknown = fhgmCarrier(engine, { schema: "https://w3id.org/fair-bioheaders/fhgff3/v0.4.0" });
  const stale = new Uint8Array([...carrier, 10]);
  for (const input of [unknown, stale]) {
    const r = check(input);
    assert.deepEqual([r.model, r.rule, r.rules.B1.status, r.rules.K1.status], ["not-run", "B1", "reject", "not-run"]);
    const blocked = check(carrier, [input]);
    assert.deepEqual([blocked.model, blocked.rules.B1.status, blocked.snapshots[0].rules.B1.status, blocked.rules.K6.status],
      ["not-run", "pass", "reject", "not-run"]);
  }
  // A stale checksum takes precedence even when K1 would reject the overlay.
  const broken = fhgmCarrier(engine, { edit: (t) => t.replace("x-fhgm-models:", "x-no-models:") });
  assert.equal(check(broken).rule, "K1");
  const mixed = new Uint8Array([...broken, 10]);
  for (const prior of [stale, mixed]) {
    const blocked = check(carrier, [prior]);
    assert.equal(blocked.rule, "B1");
    assert.equal(blocked.snapshots[0].rules.K1.status, "not-run");
  }
  const noModel = check(fhgmCarrier(engine, { edit: (t) => t.replace('"modelId":"m0",', "") }));
  assert.deepEqual([noModel.rules.K2.status, noModel.rules.K3.status, noModel.rules.K4.status],
    ["reject", "not-run", "pass"]);
  const noTarget = check(fhgmCarrier(engine, { edit: (t) => t.replace('"featureId":"g0",', "") }));
  assert.deepEqual([noTarget.rules.K2.status, noTarget.rules.K3.status, noTarget.rules.K4.status],
    ["reject", "pass", "not-run"]);

  // An unavailable inventory must not mask an independent K5 rejection.
  const badRows = (t) => t.replace("ID=g0", "ID=g0;ID=duplicate");
  const unavailable = check(fhgmCarrier(engine, { edit: badRows }));
  assert.deepEqual([unavailable.model, unavailable.rule], ["not-run", "K4"]);
  const conflict = check(fhgmCarrier(engine, {
    edit: (t) => badRows(t).replace("SYNTHETIC_ASSEMBLY.1", "SYNTHETIC_ASSEMBLY.2"),
  }));
  assert.deepEqual([conflict.model, conflict.rule, conflict.rules.K4.status, conflict.rules.K5.status],
    ["reject", "K5", "not-run", "reject"]);
  assert.equal(conflict.reason, conflict.rules.K5.reason);
  const missing = fhgmCarrier(engine, { edit: (text) => text.replace(`,"reference":{"genomeReference":${FHGM_GENOME}}`, "") });
  const r = check(missing);
  assert.deepEqual([r.rule, r.rules.K3.status, r.rules.K4.status, r.rules.K5.status, r.rules.K6.status],
    ["K2", "pass", "pass", "reject", "not-run"]);
  engine.free();
});

test("FHGM: argument checks come first, in the documented order", { skip }, () => {
  const core = load();
  const engine = core.engine();
  const c1 = fhgmCarrier(engine);
  const code = (f) => {
    try {
      f();
    } catch (e) {
      assert.ok(e instanceof FhError, String(e));
      return [e.code, e.message];
    }
    return [0, ""];
  };
  // The host's own checks.
  for (const bad of [null, 7, "x"]) assert.equal(code(() => engine.fhgmCheckModels(c1, [], bad))[0], 3, String(bad));
  assert.match(code(() => engine.fhgmCheckModels(c1, [], null))[1], /^fhgmCheckModels: options must be an object/);
  for (const enabled of [1, "true", null]) assert.equal(code(() => engine.fhgmCheckModels(c1, [], { enabled }))[0], 3, String(enabled));
  for (const contract of ["Native", "toString", "__proto__", 0, null]) assert.equal(code(() => engine.fhgmCheckModels(c1, [], { contract }))[0], 3, String(contract));
  for (const preds of ["x", c1, null, { length: 0 }]) assert.equal(code(() => engine.fhgmCheckModels(c1, preds))[0], 3, String(preds));
  assert.deepEqual(code(() => engine.fhgmCheckModels(c1, [c1, null])), [3, "predecessor 1 is null"]);
  // A hole in a sparse array is undefined, not an empty predecessor; values
  // that are not bytes are argument errors (review of #316).
  assert.deepEqual(code(() => engine.fhgmCheckModels(c1, [c1, , c1])), [3, "predecessor 1 is undefined"]);
  for (const bad of [[7], [{}], [true]]) assert.equal(code(() => engine.fhgmCheckModels(c1, bad))[0], 3, String(bad));
  for (const bad of [null, undefined, 7, {}]) assert.equal(code(() => engine.fhgmCheckModels(bad, []))[0], 3, String(bad));
  for (const v of [1.5, -1, 2 ** 32, NaN, "0", null]) assert.equal(code(() => core.rawFhgm(engine.handle, c1, [], 0, v))[0], 3, `flags ${v}`);
  for (const v of [1.5, 2 ** 31, NaN, "0"]) assert.equal(code(() => core.rawFhgm(engine.handle, c1, [], v, 0))[0], 3, `contract ${v}`);

  // The module's: flags, then the contract, then the table, then each
  // predecessor, all before anything is read.
  const raw = (...args) => core.raw("fh_fhgm_check_models", engine.handle, ...args);
  const message = (out) => [out.rc, JSON.parse(out.json).message];
  assert.equal(FHGM.EVIDENCE, 4);
  for (const flags of [6, 8]) {
    assert.deepEqual(message(core.rawFhgm(engine.handle, c1, [], FHGM.NATIVE, flags)),
      [3, `unknown flags 0x${flags.toString(16)}`]);
  }
  const closed = core.rawFhgm(engine.handle, c1, [], FHGM.NATIVE, FHGM.EVIDENCE);
  assert.equal(closed.rc, 0);
  assert.equal(JSON.parse(closed.json).status, "lane");
  assert.deepEqual(message(core.rawFhgm(engine.handle, c1, [], FHGM.NATIVE, 2)), [3, "unknown flags 0x2"]);
  assert.deepEqual(message(core.rawFhgm(engine.handle, c1, [], 2, FHGM.ENABLED)), [3, "contract must be FH_FHGM_NATIVE or FH_FHGM_DRAFT"]);
  assert.equal(core.rawFhgm(engine.handle, c1, [], -1, 0).rc, 3);
  assert.deepEqual(message(core.rawFhgm(engine.handle, c1, [], 2, 2)), [3, "unknown flags 0x2"]);
  assert.equal(core.rawFhgm(engine.handle, c1, [], FHGM.DRAFT, 0).rc, 0);
  assert.deepEqual(message(raw(c1, new Uint8Array(7), 0, 1)), [3, "the predecessor table is 7 bytes, not a multiple of 8"]);
  assert.deepEqual(message(raw(c1, new Uint8Array(7), 0, 2)), [3, "unknown flags 0x2"]);
  assert.deepEqual(message(raw(c1, new Uint8Array(7), 5, 1)), [3, "contract must be FH_FHGM_NATIVE or FH_FHGM_DRAFT"]);
  const table = (...words) => {
    const t = new Uint8Array(4 * words.length);
    const v = new DataView(t.buffer);
    words.forEach((w, i) => v.setUint32(4 * i, w, true));
    return t;
  };
  assert.deepEqual(message(raw(c1, table(0, 0, 0, 9), 0, 1)), [1, "predecessor 1 is NULL with nonzero length"]);
  assert.equal(raw(c1, table(0, 0, 0, 0), 0, 1).rc, 0);
  assert.equal(core.rawFhgm(987654, c1, [], 0, 0).rc, 2);
  // NULL data and a NULL table with nonzero lengths (numbers pass through
  // the raw call as they are); the engine handle is checked first.
  assert.deepEqual(message(core.raw("fh_fhgm_check_models", engine.handle, 0, 5, 0, 0, 0, 1)), [1, "data is NULL with nonzero length"]);
  assert.deepEqual(message(core.raw("fh_fhgm_check_models", engine.handle, 0, 0, 0, 8, 0, 1)), [1, "the predecessor table is NULL with nonzero length"]);
  assert.equal(core.raw("fh_fhgm_check_models", 987654, 0, 5, 0, 0, 0, 1).rc, 2);
  assert.equal(engine.fhgmCheckModels(c1, [], { enabled: true }).report.model, "pass");
  assert.equal(core.poisoned, false);
});

test("FHGM: a closed lane needs no contracts' room, before or after an open run (review of #316)", { skip }, () => {
  // The contracts are compiled on the first open run; a closed lane reads
  // only the registry (parsed once), so with 512 KiB free it is its
  // result on a fresh instance, after closed runs and after an open one.
  const module_ = sweepModule();
  const c1 = fhgmCarrier(load().engine());
  for (const [what, warm] of [
    ["fresh", () => {}],
    ["after closed runs", (e) => e.fhgmCheckModels(c1, [])],
    ["after an open run", (e) => e.fhgmCheckModels(c1, [], { enabled: true })],
  ]) {
    const core = sweepCore(module_);
    const engine = core.engine();
    warm(engine);
    let toHold = 2 ** 32 - core.memoryBytes - 2 ** 19;
    while (toHold > 2 ** 16) {
      const before = core.memoryBytes;
      assert.ok(core.rawNumber("fh_alloc", Math.min(2 ** 31 - 2 ** 17, toHold - 32)) > 0);
      toHold -= core.memoryBytes - before;
    }
    for (let i = 0; i < 3; i++) assert.equal(engine.fhgmCheckModels(c1, []).status, "lane", `${what}, call ${i}`);
    assert.equal(core.poisoned, false);
  }
});

sweep("memory-4")("FHGM across the point where memory runs out: FH_E_RANGE or its result, never a trap", { skip }, () => {
  // Spec 017 T013d: as the parent-link sweep (`sweepFree`). Room is
  // reserved fallibly before each step that grows with the inputs: the
  // carrier's and each predecessor's header, the schema checks (with the
  // failing-node room when a check fails), the K3 identities, the K4/K5 row
  // inventory (its rows, IDs and widest line), the kept snapshots, the
  // pointers, and the document, written into one buffer of its exact size.
  const module_ = sweepModule();
  const base = load().engine();
  const c1 = fhgmCarrier(base);
  const c2 = fhgmCarrier(base, { previous: c1 });
  const rows = fhgmCarrier(base, { models: 5, rows: 20000 });
  const many1 = fhgmCarrier(base, { models: 500 });
  const many2 = fhgmCarrier(base, { models: 500, previous: many1 });
  const SLOW = { coarse: 2 ** 22, fine: 2 ** 18 };
  const badPredecessor = fhgmCarrier(base, { tail: fhgmBadIdRow(110000) });
  const missingTaxon = (t) => t.replace('#~taxon: {"name":"Synthetic example"}\n', "");
  // Exercise flag 1 directly as Java does. The JS wrapper adds flag 4.
  const legacy = (engine, data, predecessors) => {
    const out = engine.core.rawFhgm(engine.handle, data, predecessors, FHGM.NATIVE, FHGM.ENABLED);
    if (out.rc !== 0) throw new FhError(out.rc, JSON.parse(out.json).message);
    return out;
  };
  const cases = [
    ["golden", c2, [c1]],
    ["legacy revision", c2, [c1], legacy],
    ["legacy large inventory", rows, [], legacy],
    ["legacy unresolved pointers", many2, [], legacy],
    ["the lane closed", c2, [c1], { enabled: false }],
    ["the draft lane", c2, [c1], { enabled: true, contract: "draft" }],
    ["gzip", gzipSync(c2), [c1]],
    ["stale", fromLatin1(latin1(c1).replace(/#~checksum: .*/, "#~checksum: stale")), []],
    ["20,000 rows", rows, []],
    ["400 models and rows", fhgmCarrier(base, { models: 400, rows: 400 }), []],
    ["a revision of 500 records", many2, [many1]],
    ["500 unresolved pointers", many2, []],
    ["300 predecessors", c2, Array(300).fill(c1)],
    ["a large predecessor", fhgmCarrier(base, { models: 5, rows: 20000, previous: rows }), [rows]],
    ["header items failing their schema", fhgmCarrier(base, { extra: [`contributors: ${fhgmItems(4000, "{}")}`] }), []],
    ["transport items failing their schema", fhgmCarrier(base, { models: 0, edit: (t) => t.replace("#~x-fhgm-models: []", `#~x-fhgm-models: ${fhgmItems(4000, "{}")}`) }), []],
    ["record items failing their schema", fhgmCarrier(base, { record: () => `,"contributors":${fhgmItems(4000, "{}")}` }), []],
    ["a record failing its schema at the node limit", fhgmCarrier(base, { record: () => `,"contributors":${fhgmItems(19900, "1")}` }), [], undefined, { coarse: 2 ** 23, fine: 2 ** 18 }],
    ["a record failing with control text", fhgmCarrier(base, { record: () => `,"contributors":[{"name":"${"\\x01".repeat(150000)}","role":1}]` }), []],
    ["a header failing with control text", fhgmCarrier(base, { extra: [`x-pad: "${"\\x01".repeat(250000)}"`], edit: missingTaxon }), []],
    ["a header failing with many control strings", fhgmCarrier(base, { extra: [`x-pad: ${fhgmItems(15000, '"\\x01\\x01\\x01\\x01\\x01\\x01\\x01\\x01"')}`], edit: missingTaxon }), [], undefined, SLOW],
    ["a long schema", fhgmCarrier(base, { schema: "x".repeat(500000) }), []],
    ["an extension at the node limit", fhgmCarrier(base, { extra: [`x-big: ${fhgmItems(19000, "1")}`] }), []],
    // Tools#336: past the node limit, a one-line flow list of 150,001
    // items, which the YAML reader's flow check holds whole (it trapped).
    ["an extension past the node limit: a flow list of 150,001 integers", fhgmCarrier(base, { extra: [`x-m: ${flowShapes["a flow list of 150,001 integers"]}`] }), [], undefined, { fine: 2 ** 18 }],
    ["a feature ID shown escaped", fhgmCarrier(base, { edit: (t) => t.replace('"featureId":"g0"', `"featureId":"${"\\u2028".repeat(60000)}"`) }), []],
    ["long model versions", fhgmCarrier(base, { models: 50, previous: fhgmCarrier(base, { models: 50 }), edit: (t) => t.replaceAll('"modelVersion":"1"', `"modelVersion":"${"v".repeat(20000)}"`) }), []],
    ["a row of 2,000,000 columns", fhgmCarrier(base, { edit: (t) => t + "a\t".repeat(2000000) + "\n" }), []],
    ["a long row ID", fhgmCarrier(base, { edit: (t) => t + `chr1\ts\tgene\t1\t2\t.\t+\t.\tID=${"%".repeat(500000)}\n` }), []],
    // Review of #316 (P1): a row ID that is not UTF-8, with a bad escape,
    // shown backslash-replaced (four bytes a byte) and repr'd (five): sizes
    // chosen so the five-fold text just passes a power of two, where a
    // buffer grown by doubling peaks; in a predecessor too.
    ["a row ID of 110,000 0xff and a bad escape", fhgmCarrier(base, { tail: fhgmBadIdRow(110000) }), []],
    ["a row ID of 420,000 0xff and a bad escape", fhgmCarrier(base, { tail: fhgmBadIdRow(420000) }), []],
    ["a row ID of 1,100,000 \\x01 and a bad escape", fhgmCarrier(base, { tail: fhgmBadIdRow(1100000, 1) }), []],
    ["a predecessor's row ID of 110,000 0xff and a bad escape", fhgmCarrier(base, { previous: badPredecessor }), [badPredecessor]],
    ["a raise", new Uint8Array([...utf8("##gff-version 3\n" + Array.from({ length: 3000 }, (_, i) => `#~x${i}: c\n`).join("") + "#~y: "), 0xff, 10]), []],
    ["a header over the limit", fhgmCarrier(base, { extra: [`x-pad: "${"a".repeat(1100000)}"`], checksum: "x" }), []],
  ];
  const MAX = 2 ** 32;
  const STEP = 2 ** 16;
  for (const [what, data, predecessors, opts = { enabled: true }, steps] of cases) {
    const run = (engine) => opts === legacy
      ? legacy(engine, data, predecessors)
      : engine.fhgmCheckModels(data, predecessors, opts);
    const reference = run(base);
    if (opts === legacy) assert.equal(JSON.parse(reference.json).report.rules.B1, undefined);
    const start = [...new Set([data, ...predecessors])].reduce((n, b) => n + b.length, 0);
    const attempt = (free) => {
      const core = sweepCore(module_);
      const engine = core.engine();
      let toHold = MAX - core.memoryBytes - free;
      const held = [];
      while (toHold > STEP) {
        const before = core.memoryBytes;
        const n = Math.min(2 ** 31 - 2 ** 17, toHold - 32);
        const p = core.rawNumber("fh_alloc", n);
        assert.ok(p > 0, what);
        held.push([p, n]);
        toHold -= core.memoryBytes - before;
      }
      let r;
      try {
        r = run(engine);
      } catch (e) {
        assert.ok(e instanceof FhError && e.code === 4, `${what}, ${free} bytes free: ${e.code} ${e.message}`);
        assert.match(e.message, /memory ran out|cannot allocate|does not fit/, what);
      }
      assert.equal(core.poisoned, false, `${what}, ${free} bytes free`);
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      assert.equal(engine.fhgmCheckModels(c1, [], { enabled: true }).report.model, "pass", what);
      if (r === undefined) return "range";
      assert.equal(r.json, reference.json, `${what}, ${free} bytes free`);
      return "result";
    };
    // The call checks records on a fresh engine: BAND.
    const { fits, range } = sweepFree(what, start, attempt, { ...steps, band: BAND });
    console.log(`FHGM ${what}: inputs ${start} bytes, first result with ${fits} bytes free (${(fits / 2 ** 20).toFixed(2)} MiB, ${range} range steps)`);
    assert.ok(range > 0, `${what}: no FH_E_RANGE step`);
  }
});

test("with almost nothing left after the inputs, a call is FH_E_RANGE, never a trap", { skip }, () => {
  // Review of #315 (P3): every byte of linear memory taken but one block of
  // the inputs' size plus `delta` bytes, for `delta` across the point where
  // the inputs just fit to past where the call's first room is refused. The
  // call's failure (its message, its JSON, the result's table entry) is
  // built from the module's emergency block, released when an allocation
  // fails, so it never meets full memory; the block is taken back after the
  // call once memory allows.
  const module_ = sweepModule();
  const parent = devParent("parent-genome.fhr.fasta");
  const target = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const label = "parents/parent-genome.fhr.fasta";
  const fhgmBase = load().engine();
  const fhgmSmall = fhgmCarrier(fhgmBase);
  const fhgmRevision = fhgmCarrier(fhgmBase, { previous: fhgmSmall });
  const calls = [
    ["parent links", target.length + parent.length + label.length + 20, (e) => e.verifyParentLinks(target, [{ label, data: parent }])],
    ["parent links, gzip", target.length + 1024, (e) => e.verifyParentLinks(target, [{ label: "g", data: gzipSync(parent) }])],
    ["fhgm", fhgmRevision.length + fhgmSmall.length + 8, (e) => e.fhgmCheckModels(fhgmRevision, [fhgmSmall], { enabled: true })],
    ["combine", 2 * file.length, (e) => e.combine(file, file.slice(), { metadataContainer: "fasta", container: "fasta" })],
    ["strip", file.length, (e) => e.strip(file)],
    ["seqcol", file.length, (e) => e.seqcol(file)],
    ["vitalStats", file.length, (e) => e.vitalStats(file)],
    // The stream's chunk is the only input; the stream is made before.
    [
      "vitalStats stream",
      file.length,
      (e) => {
        const s = e.vitalStatsStream();
        try {
          s.feed(file);
          return s.finish();
        } finally {
          s.free();
        }
      },
    ],
    // Interface 0.9: the metadata is the input of making the stream, each
    // chunk of the calls after it.
    [
      "combine stream",
      file.length,
      (e) => {
        const s = e.combineStream(file, COMBINE);
        try {
          s.hash(file);
          s.endHash();
          s.write(file);
          return s.finish();
        } finally {
          s.free();
        }
      },
    ],
  ];
  for (const [what, inputs, call] of calls) {
    const seen = {};
    for (let delta = -64; delta <= 1600; delta += 16) {
      const core = sweepCore(module_);
      const engine = core.engine();
      const budget = inputs + Math.max(delta, 1 - inputs);
      const block = core.rawNumber("fh_alloc", budget);
      assert.ok(block > 0, what);
      const held = [];
      for (const size of [2 ** 31 - 2 ** 17, 2 ** 26, 2 ** 22, 2 ** 18, 2 ** 14, 1024, 128, 32, 8, 1]) {
        for (;;) {
          const p = core.rawNumber("fh_alloc", size);
          if (p === 0) break;
          held.push([p, size]);
        }
      }
      core.rawVoid("fh_free", block, budget);
      let kind;
      try {
        call(engine);
        kind = "result";
      } catch (e) {
        assert.ok(e instanceof FhError && e.code === 4, `${what}, delta ${delta}: ${e.code} ${e.message}`);
        kind = "range";
      }
      assert.equal(core.poisoned, false, `${what}, delta ${delta}`);
      seen[kind] = (seen[kind] ?? 0) + 1;
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      assert.equal(engine.verify(file).outcome, "valid", `${what}, delta ${delta}`);
      call(engine);
    }
    assert.ok(seen.range > 0, `${what}: ${JSON.stringify(seen)}`);
  }
});

// ---------------------------------------------------------- chunked vitalStats (interface 0.8)

// A FASTA of `records` records of `bases` bases each (lines of 60, an N gap
// every `gap` bases, 0 for none), CRLF when asked, after a small header.
function vitalFasta({ records = 1, bases = 1000, gap = 0, crlf = false, header = ";~schema: x\n" } = {}) {
  const eol = crlf ? "\r\n" : "\n";
  const parts = [header];
  for (let r = 0; r < records; r++) {
    parts.push(`>r${r}${eol}`);
    let line = "";
    for (let i = 0; i < bases; i++) {
      line += gap > 0 && i % gap === gap - 1 ? "N" : "ACGT"[i % 4];
      if (line.length === 60) {
        parts.push(line + eol);
        line = "";
      }
    }
    if (line) parts.push(line + eol);
  }
  return utf8(parts.join(""));
}

// Feed `data` to a new stream in `size`-byte chunks and finish.
function vitalStreamed(engine, data, size) {
  const s = engine.vitalStatsStream();
  try {
    for (let i = 0; i < data.length; i += size) {
      if (s.feed(data.subarray(i, i + size)) === "complete") break;
    }
    return s.finish();
  } finally {
    s.free();
  }
}

test("a chunked vitalStats: the whole input's result however it is split, early verdicts", { skip }, async () => {
  const core = await FhCore.load(readFileSync(MODULE));
  const engine = core.engine();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const inputs = [
    file,
    gzipSync(file),
    vitalFasta({ records: 50, bases: 700, gap: 97, crlf: true }),
    utf8(";~a: b\n>s\nACGT\n;~late: x\n"),
    utf8(">s\nACGX\n"),
    utf8(">s\n"),
    utf8(""),
  ];
  for (const data of inputs) {
    const whole = engine.vitalStats(data);
    for (const size of [1, 2, 7, 61, 65536]) {
      assert.equal(vitalStreamed(engine, data, size).json, whole.json, `chunks of ${size}`);
    }
    // Empty chunks anywhere, and an async iterable.
    const pieces = [new Uint8Array(0)];
    for (let i = 0; i < data.length; i += 5) pieces.push(data.subarray(i, i + 5), new Uint8Array(0));
    assert.equal((await engine.vitalStatsChunks(pieces)).json, whole.json);
    async function* chunks() {
      for (const p of pieces) yield p;
    }
    assert.equal((await engine.vitalStatsChunks(chunks())).json, whole.json);
  }
  // A verdict found while feeding: "complete" once the 1 MiB window that
  // holds it is framed (the reference's read size), later feeds read
  // nothing.
  const s = engine.vitalStatsStream();
  const rest = new Uint8Array(2 ** 20).fill(0x41);
  assert.equal(s.feed(utf8(";~a: b\n>s\nA\n")), "need-more");
  assert.equal(s.feed(utf8(";~late: x\n>t\n")), "need-more");
  assert.equal(s.feed(rest), "complete");
  assert.equal(s.feed(utf8(">u\nACGT\n")), "complete");
  const late = s.finish();
  assert.equal(late.status, "rejected");
  assert.ok(late.diagnostic.code);
  assert.equal(late.json, engine.vitalStats(Buffer.concat([utf8(";~a: b\n>s\nA\n;~late: x\n>t\n"), rest, utf8(">u\nACGT\n")])).json);
  s.free();
  // vitalStatsChunks stops reading at the verdict.
  let read = 0;
  function* counted() {
    for (const p of [utf8(">s\nAXGT\n"), utf8(">t\nACGT\n"), utf8(">u\nACGT\n")]) {
      read += 1;
      yield p;
    }
  }
  // The data error is found when the stream's window is framed: at the end.
  assert.equal((await engine.vitalStatsChunks(counted())).status, "no-stats");
  assert.equal(read, 3);
  read = 0;
  const big = new Uint8Array(2 ** 20).fill(0x41);
  big.set(utf8(">s\nAX"));
  function* early() {
    for (const p of [big, big, big]) {
      read += 1;
      yield p;
    }
  }
  assert.equal((await engine.vitalStatsChunks(early())).status, "no-stats");
  assert.equal(read, 1, "a window holding the error ends the read");
  assert.equal(core.poisoned, false);
});

test("a chunked vitalStats: argument and handle checks never poison the instance", { skip }, async () => {
  const core = load();
  const engine = core.engine();
  const s = engine.vitalStatsStream();
  for (const bad of [null, undefined, 5, 1.5, {}, [1, 2], true, Symbol.iterator]) {
    assert.throws(() => s.feed(bad), (e) => e instanceof FhError && e.code === 3, String(bad?.toString?.() ?? bad));
  }
  // The stream is untouched by refused chunks.
  assert.equal(s.feed(utf8(">s\nAC")), "need-more");
  assert.equal(s.feed(utf8("GT\n")), "need-more");
  assert.equal(s.finish().total_base_pairs, 4);
  // Use after finish: FH_E_STATE; after free: FH_E_INVALID_HANDLE; free twice is harmless.
  assert.throws(() => s.feed(utf8("A")), (e) => e instanceof FhError && e.code === 5);
  assert.throws(() => s.finish(), (e) => e instanceof FhError && e.code === 5);
  s.free();
  s.free();
  assert.throws(() => s.feed(utf8("A")), (e) => e instanceof FhError && e.code === 2);
  assert.throws(() => s.finish(), (e) => e instanceof FhError && e.code === 2);
  // A handle of another kind, an engine freed after the stream was made.
  const strip = engine.stripStream();
  assert.equal(core.raw("fh_vital_stats_stream_feed", strip.handle, utf8("A")).rc, 2);
  assert.equal(core.raw("fh_vital_stats_stream_finish", strip.handle).rc, 2);
  strip.free();
  assert.equal(core.raw("fh_vital_stats_stream_new", 0).rc, 2);
  assert.equal(core.raw("fh_vital_stats_stream_new", 2 ** 31).rc, 2);
  const other = core.engine();
  const t = other.vitalStatsStream();
  other.free();
  assert.equal(t.feed(utf8(">s\nA\n")), "need-more");
  assert.equal(t.finish().status, "computed");
  t.free();
  // A NULL pointer with a nonzero length: FH_E_NULL_ARG, and the stream is finished.
  const u = engine.vitalStatsStream();
  const raw = core.rawNumber;
  assert.equal(core.raw("fh_vital_stats_stream_feed", u.handle, 0, 5).rc, 1);
  assert.throws(() => u.finish(), (e) => e instanceof FhError && e.code === 5);
  u.free();
  // vitalStatsChunks: not an iterable, or a chunk (or a hole) that is not bytes.
  for (const bad of [null, undefined, 5, {}, ">s\nACGT\n", new String(">s\nA\n")]) {
    await assert.rejects(engine.vitalStatsChunks(bad), (e) => e instanceof FhError && e.code === 3);
    await assert.rejects(engine.seqcolChunks(bad), (e) => e instanceof FhError && e.code === 3);
  }
  // A detached buffer (or a view on one) is refused, not read as empty;
  // the stream is untouched (review of #317).
  const detached = (view) => {
    const buffer = utf8(">s\nACGT\n").buffer;
    const out = view ? new view(buffer) : buffer;
    structuredClone(buffer, { transfer: [buffer] });
    return out;
  };
  for (const bad of [detached(), detached(Uint8Array), detached(DataView)]) {
    const v = engine.vitalStatsStream();
    assert.throws(() => v.feed(bad), (e) => e instanceof FhError && e.code === 3);
    assert.equal(v.feed(utf8(">s\nA\n")), "need-more");
    assert.equal(v.finish().total_base_pairs, 1);
    v.free();
    const c = engine.seqcolStream();
    assert.throws(() => c.feed(bad), (e) => e instanceof FhError && e.code === 3);
    c.free();
    await assert.rejects(engine.vitalStatsChunks([utf8(">s\n"), bad]), (e) => e instanceof FhError && e.code === 3);
    await assert.rejects(engine.seqcolChunks([utf8(">s\n"), bad]), (e) => e instanceof FhError && e.code === 3);
  }
  // A view on a SharedArrayBuffer is bytes.
  const shared = new Uint8Array(new SharedArrayBuffer(5));
  shared.set(utf8(">s\nA\n"));
  assert.equal((await engine.vitalStatsChunks([shared])).total_base_pairs, 1);
  // eslint-disable-next-line no-sparse-arrays
  for (const bad of [[utf8(">s\n"), , utf8("A\n")], [utf8(">s\n"), 7], [null]]) {
    await assert.rejects(engine.vitalStatsChunks(bad), (e) => e instanceof FhError && e.code === 3);
  }
  assert.equal(core.poisoned, false);
  assert.equal(typeof raw, "function");
  assert.equal(engine.vitalStats(utf8(">s\nA\n")).status, "computed");
});

// Hold all of the module's 4 GiB but about `free` bytes (in blocks of at
// most 2^31 - 2^17 bytes); returns the blocks to release.
function holdAllBut(core, free) {
  const MAX = 2 ** 32;
  let toHold = MAX - core.memoryBytes - free;
  const held = [];
  while (toHold > 2 ** 16) {
    const before = core.memoryBytes;
    const n = Math.min(2 ** 31 - 2 ** 17, toHold - 32);
    const p = core.rawNumber("fh_alloc", n);
    assert.ok(p > 0, "could not hold the memory");
    held.push([p, n]);
    toHold -= core.memoryBytes - before;
  }
  return held;
}

// Everything but one block of `n` bytes: take the block, take every other
// free byte (down to 16-byte blocks), give the block back. Returns what to
// release.
function leaveOnly(core, n) {
  const budget = n > 0 ? core.rawNumber("fh_alloc", n) : 0;
  const held = [];
  for (let size = 2 ** 31 - 2 ** 17; size >= 16; size = size > 256 ? size >>> 1 : size - 16) {
    for (let p; (p = core.rawNumber("fh_alloc", size)) !== 0; ) held.push([p, size]);
  }
  if (budget !== 0) core.rawVoid("fh_free", budget, n);
  return held;
}

sweep("memory-2")("a 64 KiB chunk with no memory left beside it: FH_E_RANGE from a combine or strip stream, never a trap", { skip }, () => {
  // Review of #318 (P2-2): a write's fallible 64 KiB output buffer took the
  // allocator's emergency block, and the failure that followed met full
  // memory and trapped. Now only allocations of at most 4 KiB take it.
  const module_ = sweepModule();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const line = "ACGTNacgtn".repeat(6) + "\n";
  const outcomes = new Set();
  for (const chunk of [65536, 65400]) {
    const seq = utf8((">s1\n" + line.repeat(20000)).slice(0, 8 * chunk));
    const part = (i) => seq.subarray(i * chunk, (i + 1) * chunk);
    // From none, where the call is refused before it begins, to where it
    // begins and runs out inside.
    for (const free of [0, 64, 192, 4096, 8192, 16384, 32768, 65536, 98304]) {
      for (const what of ["combine", "strip"]) {
        const core = sweepCore(module_);
        const engine = core.engine();
        let s;
        let call;
        if (what === "combine") {
          s = engine.combineStream(file, COMBINE);
          for (let i = 0; i < 8; i++) s.hash(part(i));
          s.endHash();
          s.write(part(0));
          call = () => s.write(part(1));
        } else {
          s = engine.stripStream({ container: "fasta" });
          s.feed(part(0));
          call = () => s.feed(part(1));
        }
        const held = leaveOnly(core, chunk + free); // the host's copy of the chunk takes it
        const label = `${what}, chunk ${chunk}, ${free} bytes free`;
        let ranOut = false;
        let refused = false;
        try {
          call();
        } catch (e) {
          assert.ok(e instanceof FhError && e.code === 4, `${label}: ${e.code} ${e.message}`);
          assert.equal(core.poisoned, false, label);
          ranOut = true;
          refused = /before the call began/.test(e.message);
          outcomes.add(refused ? "refused" : "ran out");
          // The module's failure finished the stream.
          if (!refused && /memory ran out/.test(e.message)) assert.throws(() => s.finish(), (x) => x instanceof FhError && x.code === 5, label);
        }
        if (free === 0) assert.ok(ranOut, `${label}: the call fit`);
        assert.equal(core.poisoned, false, label);
        for (const [p, n] of held) core.rawVoid("fh_free", p, n);
        // A call refused before it began took nothing: the same one goes on.
        if (refused) call();
        s.free();
        assert.equal(engine.verify(file).outcome, "valid", label);
      }
    }
  }
  assert.deepEqual([...outcomes].sort(), ["ran out", "refused"]);
});

// The `chunk`-byte pieces of `input`.
const piecesOf = (input, chunk) => Array.from({ length: Math.ceil(input.length / chunk) }, (_, i) => input.subarray(i * chunk, (i + 1) * chunk));

// One SeqCol stream fed `parts` (whose concatenation is `input`) on a fresh
// instance, with all but `free` bytes beside the host's copy of part `at`
// taken while that feed runs (and given back after it); `at` equal to the
// number of parts takes all but `free` bytes through finish. A feed that
// begins must answer "need-more" (a stream reports running out of memory
// from finish, never from a feed) and never trap; one refused before it
// began took nothing, and with the memory given back the same feed (or
// finish) goes on and the stream gives the reference. The outcome is "same"
// (finish gives the reference), "range" (finish is FH_E_RANGE) or "refused";
// afterwards the same instance gives the reference again, whole and chunked.
// `BEGIN`: a little more than the room every call begins with (4 KiB).
const BEGIN = 4096 + 32;
const REFUSED = /^memory ran out before the call began/;
function seqcolAtEdge(module_, parts, input, reference, at, free, label) {
  const core = sweepCore(module_);
  const engine = core.engine();
  const s = engine.seqcolStream();
  let refused = false;
  parts.forEach((part, i) => {
    const held = i === at ? leaveOnly(core, part.length + free) : [];
    try {
      assert.equal(s.feed(part), "need-more", label);
    } catch (e) {
      refused = i === at && e.code === 4 && REFUSED.test(e.message) && !core.poisoned;
      if (!refused) assert.fail(`${label}: feed ${i}: ${e.code} ${e.message} (poisoned: ${core.poisoned})`);
    } finally {
      if (!core.poisoned) for (const [p, n] of held) core.rawVoid("fh_free", p, n);
    }
    if (refused && i === at) assert.equal(s.feed(part), "need-more", label);
  });
  const held = at === parts.length ? leaveOnly(core, free) : [];
  let outcome;
  try {
    assert.equal(s.finish().json, reference, label);
    outcome = "same";
  } catch (e) {
    assert.equal(core.poisoned, false, `${label}: ${e.message}`);
    assert.ok(e instanceof FhError && e.code === 4, `${label}: ${e.code} ${e.message}`);
    assert.match(e.message, /memory ran out (computing the sequence collection at record \d+|reserving room to|before the call began)|the SeqCol document of \d+ bytes does not fit/, label);
    outcome = "range";
    if (REFUSED.test(e.message)) refused = true;
  }
  if (!core.poisoned) for (const [p, n] of held) core.rawVoid("fh_free", p, n);
  if (refused) {
    if (outcome === "range") assert.equal(s.finish().json, reference, label);
    outcome = "refused";
  }
  s.free();
  assert.equal(engine.seqcol(input).json, reference, label);
  const again = engine.seqcolStream();
  for (const part of piecesOf(input, 65536)) again.feed(part);
  assert.equal(again.finish().json, reference, label);
  again.free();
  assert.equal(core.poisoned, false, label);
  return outcome;
}

sweep("memory-2")("a SeqCol stream fed a 64 KiB chunk of one long name with no memory left: FH_E_RANGE, never a trap (Tools#320)", { skip }, () => {
  // A small allocation that met full memory released the emergency block,
  // the name's buffer then grew (fallibly) into it, and the feed's result
  // (a 64-byte allocation) trapped. Now a step that leaves the block spent,
  // with memory too full to take it back, stops the reading as out of
  // memory.
  const module_ = sweepModule();
  for (const chunk of [65536, 65400]) {
    const input = utf8(">" + "n".repeat(4 * chunk) + "\nACGT\n");
    const reference = load().engine().seqcol(input).json;
    // Under the 4 KiB a call begins with, and just past them.
    for (let free = 0; free <= 64; free += 16) {
      for (const [bytes, outcome] of [[free, "refused"], [BEGIN + free, "range"]]) {
        const label = `chunk ${chunk}, ${bytes} bytes free`;
        assert.equal(seqcolAtEdge(module_, piecesOf(input, chunk), input, reference, 0, bytes, label), outcome, label);
      }
    }
  }
});

sweep("memory-2")("SeqCol streams of long names at every free-memory edge: FH_E_RANGE or the whole input's result, never a trap (Tools#320)", { skip }, () => {
  // Names of 64 KiB - 1, 256 KiB and 1 MiB + 1 bytes, in chunks of 64 KiB,
  // 65,400 bytes, 4 KiB and 1 MiB, with memory taken at the first, second,
  // middle and last feed: from 0 to 256 bytes free, below and past the room
  // a call begins with, in 16-byte steps, then
  // around the emergency block and the room, up to 4 MiB, where the result
  // fits. Every attempt is the reference result byte for byte, whatever the
  // chunking, or FH_E_RANGE; the instance stays usable.
  const module_ = sweepModule();
  const frees = [];
  for (let free = 0; free <= 256; free += 16) frees.push(BEGIN + free);
  frees.push(0, 256, 4096, 2 ** 16, 2 ** 18 - 64, 2 ** 18, 2 ** 18 + 2 ** 16, 2 ** 20, 2 ** 22);
  const tally = { same: 0, range: 0, refused: 0 };
  for (const nameLength of [2 ** 16 - 1, 2 ** 18, 2 ** 20 + 1]) {
    const input = utf8(">" + "n".repeat(nameLength) + " description\nACGT\n>b\nAC\n");
    const reference = load().engine().seqcol(input).json;
    for (const chunk of [65536, 65400, 4096, 2 ** 20]) {
      if (chunk === 4096 && nameLength > 2 ** 16) continue;
      const feeds = Math.ceil(input.length / chunk);
      const ats = [...new Set([0, 1, feeds >> 1, feeds - 1])].filter((at) => at < feeds);
      for (const at of ats) {
        for (const free of frees) {
          const label = `name ${nameLength}, chunk ${chunk}, feed ${at}, ${free} bytes free`;
          const outcome = seqcolAtEdge(module_, piecesOf(input, chunk), input, reference, at, free, label);
          tally[outcome] += 1;
          if (free === 2 ** 22) assert.equal(outcome, "same", label);
        }
      }
    }
  }
  assert.ok(tally.range > 0 && tally.same > 0, JSON.stringify(tally));
  console.log(`SeqCol long names at the free-memory edges: ${JSON.stringify(tally)}`);
});

sweep("memory-3")("a SeqCol stream of names of at most 4 KiB with little memory left: FH_E_RANGE, never a trap (review of #327)", { skip }, () => {
  // 130 tiny records (the arrays grow to 256 slots with memory free), then
  // one feed of 21 records with 3,000-byte names and 40 with 7-byte names
  // with all but ~1,200 bytes beside its copy taken: on main and at the
  // first fix (room after a name past 4 KiB or an array growth) the later
  // records spent the released emergency block and the feed's result
  // trapped (free 1,152 to 1,272 in 8-byte steps).
  const module_ = sweepModule();
  const first = utf8(">a\nA\n".repeat(130));
  const second = utf8((">" + "n".repeat(3000) + "\nA\n").repeat(21) + ">abcdefg\nA\n".repeat(40));
  const input = new Uint8Array([...first, ...second]);
  const reference = load().engine().seqcol(input).json;
  // The room a call begins with (4 KiB) was not there then: the same steps
  // past it, and a few below.
  const tally = { same: 0, range: 0, refused: 0 };
  for (const free of [0, 1200, 4000]) {
    assert.equal(seqcolAtEdge(module_, [first, second], input, reference, 1, free, `${free} bytes free`), "refused");
  }
  for (let free = 0; free <= 4000; free += 8) {
    tally[seqcolAtEdge(module_, [first, second], input, reference, 1, BEGIN + free, `${BEGIN + free} bytes free`)] += 1;
  }
  assert.equal(seqcolAtEdge(module_, [first, second], input, reference, 1, 2 ** 18, "256 KiB free"), "same");
  console.log(`SeqCol names of 3,000 and 7 bytes, 0 to 4,000 bytes free past a call's first room: ${JSON.stringify(tally)}`);
});

sweep("memory-3")("a SeqCol feed of sequence only, with little memory free during it alone, costs nothing (spec 021 PR-11)", { skip }, () => {
  const module_ = sweepModule();
  const parts = [">chr1\nACGT\n", "ACGTACGTAC\n".repeat(300), "ACGTACGTAC\n".repeat(300), "ACGT\n"].map(utf8);
  const input = new Uint8Array(Buffer.concat(parts));
  const reference = load().engine().seqcol(input).json;
  for (const free of [0, 2000, BEGIN, 4500, 6000, 8000, 8300, 12000]) {
    assert.equal(seqcolAtEdge(module_, parts, input, reference, 2, free, `${free} bytes free`), free < 4096 ? "refused" : "same");
  }
});

sweep("memory-3")("SeqCol streams of short names at every free-memory edge: FH_E_RANGE or the whole input's result, never a trap (review of #327)", { skip }, () => {
  // After 130 tiny records, a feed of names of 4,000, 2,000, 1,000 and 500
  // bytes (each growth at most 4 KiB, about 64 KB in all) and 40 of 7 bytes,
  // with memory taken beside it: 0 to 4,096 bytes free, in 8-byte steps from
  // 1,500 to 3,500 (main trapped from 1,992 to 2,112 for 4,000-byte names
  // and from 2,968 to 3,104 for 2,000-byte names), in 64-byte steps
  // elsewhere, then up to 1 MiB.
  const module_ = sweepModule();
  const frees = [];
  // Past the room a call begins with, which was not there then.
  for (let free = 0; free <= 4096; free += free >= 1500 && free < 3500 ? 8 : 64) frees.push(BEGIN + free);
  frees.push(0, 2048);
  for (let free = 16384; free <= 2 ** 20; free *= 2) frees.push(free);
  const tally = { same: 0, range: 0, refused: 0 };
  const first = utf8(">a\nA\n".repeat(130));
  for (const [length, count] of [[4000, 16], [2000, 32], [1000, 63], [500, 126]]) {
    const second = utf8((">" + "n".repeat(length) + "\nA\n").repeat(count) + ">abcdefg\nA\n".repeat(40));
    const input = new Uint8Array([...first, ...second]);
    const reference = load().engine().seqcol(input).json;
    for (const free of frees) {
      const label = `${count} names of ${length} bytes, ${free} bytes free`;
      const outcome = seqcolAtEdge(module_, [first, second], input, reference, 1, free, label);
      tally[outcome] += 1;
      if (free === 2 ** 20) assert.equal(outcome, "same", label);
    }
  }
  assert.ok(tally.range > 0 && tally.same > 0, JSON.stringify(tally));
  console.log(`SeqCol short names at the free-memory edges: ${JSON.stringify(tally)}`);
});

sweep("memory-3")("a SeqCol stream whose last records spend the emergency block before a byte that is not UTF-8: never a trap (review of #327)", { skip }, () => {
  // 3,000 tiny records with memory free, then one feed of 1,040 more and a
  // record with a byte that is not UTF-8, with little memory beside it: the
  // records spent the released emergency block within one step and the
  // not-UTF-8 error then met full memory (main trapped from 1,064 to 1,456
  // bytes free, the first fix from 1,064 to 1,184). Now the digester drops
  // the collection before building any error: finish gives the whole
  // input's not-UTF-8 document or FH_E_RANGE.
  const module_ = sweepModule();
  const latin1 = (text) => Uint8Array.from(Buffer.from(text, "latin1"));
  const first = latin1(">abcdefg\nA\n".repeat(3000));
  const second = latin1(">abcdefg\nA\n".repeat(1040) + ">x\nAC\xffGT\n");
  const input = new Uint8Array([...first, ...second]);
  const reference = load().engine().seqcol(input).json;
  assert.equal(JSON.parse(reference).status, "not-utf8");
  const tally = { same: 0, range: 0, refused: 0 };
  // Past the room a call begins with, which was not there then; and below.
  const frees = [0, 1200, 16384, 32768];
  for (let free = 0; free <= 2048; free += free >= 960 && free < 1600 ? 8 : 64) frees.push(BEGIN + free);
  for (const free of frees) {
    tally[seqcolAtEdge(module_, [first, second], input, reference, 1, free, `${free} bytes free`)] += 1;
  }
  assert.equal(seqcolAtEdge(module_, [first, second], input, reference, 1, 2 ** 16, "64 KiB free"), "same");
  assert.ok(tally.same > 0, JSON.stringify(tally));
  console.log(`SeqCol not-UTF-8 after many records, little memory free: ${JSON.stringify(tally)}`);
});

sweep("memory-3")("SeqCol's finish and whole-input call across the point where memory runs out: FH_E_RANGE or the result, never a trap (review of #327)", { skip }, () => {
  // Memory taken through a stream's finish (where the document is written
  // after the emergency-block check), or beside a whole-input call. The
  // point where the result starts to fit is found by bisection to 4 KiB,
  // then swept in 64-byte steps from 4 KiB below it to 512 bytes past it,
  // and in 8-byte steps over its last 512 bytes below. Shapes: records of
  // 7-byte names (100,000 through finish, so that the document is larger
  // than the stream's buffers it reuses; 40,000 whole), and the same ending
  // in a CR alone (the warning is allocated fallibly at finish). No trap
  // was found here on main either: this pins the paths.
  const module_ = sweepModule();
  for (const [mode, count] of [["finish", 100_000], ["whole", 40_000]]) {
    const records = ">abcdefg\nAC\n".repeat(count);
    for (const [what, input] of [[`${count} names of 7 bytes`, utf8(records)], [`${count} names of 7 bytes and a CR alone`, utf8(records + ">x\rA\n")]]) {
      const reference = load().engine().seqcol(input).json;
      const parts = piecesOf(input, 65536);
      const attempt = (free) => {
        const label = `${what}, ${mode}, ${free} bytes free`;
        if (mode === "finish") return seqcolAtEdge(module_, parts, input, reference, parts.length, free, label);
        const core = sweepCore(module_);
        const engine = core.engine();
        const held = leaveOnly(core, input.length + free);
        let outcome;
        try {
          assert.equal(engine.seqcol(input).json, reference, label);
          outcome = "same";
        } catch (e) {
          assert.equal(core.poisoned, false, `${label}: ${e.message}`);
          assert.ok(e instanceof FhError && e.code === 4, `${label}: ${e.code} ${e.message}`);
          outcome = "range";
        }
        for (const [p, n] of held) core.rawVoid("fh_free", p, n);
        assert.equal(engine.seqcol(input).json, reference, label);
        assert.equal(core.poisoned, false, label);
        return outcome;
      };
      let [lo, hi] = [0, 2 ** 26];
      assert.equal(attempt(hi), "same", `${what}, ${mode}`);
      while (hi - lo > 4096) {
        const mid = (lo + hi) >>> 1;
        if (attempt(mid) === "same") hi = mid;
        else lo = mid;
      }
      const tally = { same: 0, range: 0, refused: 0 };
      for (let free = Math.max(0, hi - 4096); free <= hi + 512; free += free >= hi - 512 && free < hi ? 8 : 64) tally[attempt(free)] += 1;
      console.log(`SeqCol ${what}, ${mode}: its result from about ${hi} bytes free; edge ${JSON.stringify(tally)}`);
    }
  }
});

sweep("memory-4")("a chunked vitalStats across the point where memory runs out: FH_E_RANGE or its result, never a trap", { skip }, () => {
  // Free memory swept upward in 1 MiB steps until the stream gives its
  // result, then in `fine` steps (16 KiB) from 1 MiB below that point to
  // 256 KiB past it: every step is FH_E_RANGE (from a feed or the finish)
  // or the whole input's result byte for byte, never a trap; once the
  // result fits it always fits. A feed that runs out finishes only that
  // stream (later calls FH_E_STATE, free works), a stream made before is
  // unharmed, and the instance stays usable.
  const module_ = sweepModule();
  const tiny = utf8(">s\nAN\n".repeat(400_000));
  const longHeader = utf8(`;~k: ${"v".repeat(900_000)}\n>s\nACGT\n`);
  const huge = new Uint8Array(12 * 2 ** 20).fill(0x47);
  huge.set(utf8(">one\n"));
  const raised = { raise_limits: { header_bytes: 2 ** 26 } };
  const shapes = [
    ["many tiny records", tiny, 65536],
    ["many tiny records, gzip", gzipSync(tiny), 65536],
    ["many tiny records, CRLF, one-byte chunks", utf8(">s\r\nAN\r\n".repeat(3000)), 1],
    ["one huge sequence", huge, 2 ** 20],
    ["one huge sequence, gzip, one chunk", gzipSync(huge), 2 ** 26],
    ["long header line", longHeader, 65536],
    ["8 MiB header line, raised limit, gzip", gzipSync(utf8(`;~k: ${"v".repeat(8 * 2 ** 20)}\n>s\nACGT\n`)), 65536, raised],
    ["N gaps every 7 bases, CRLF", vitalFasta({ records: 30, bases: 20000, gap: 7, crlf: true }), 65536],
    ["a late header after 3 MB (rejected)", utf8(">s\n" + "ACGT\n".repeat(600_000) + ";~late: x\n"), 65536],
  ];
  for (const [what, input, size, options] of shapes) {
    const reference = load().engine(options).vitalStats(input);
    const attempt = (free) => {
      const core = sweepCore(module_);
      const engine = core.engine(options);
      const before = engine.vitalStatsStream();
      const held = holdAllBut(core, free);
      const s = engine.vitalStatsStream === undefined ? null : (() => {
        try {
          return engine.vitalStatsStream();
        } catch (e) {
          assert.ok(e instanceof FhError && e.code === 4, `${what}, ${free} free (new): ${e.code} ${e.message}`);
          return null;
        }
      })();
      let r;
      let failed = s === null;
      if (s !== null) {
        try {
          for (let i = 0; i < input.length; i += size) {
            if (s.feed(input.subarray(i, i + size)) === "complete") break;
          }
          r = s.finish();
        } catch (e) {
          assert.ok(e instanceof FhError && e.code === 4, `${what}, ${free} free: ${e.code} ${e.message}`);
          assert.match(e.message, /memory ran out|cannot allocate|does not fit/, what);
          failed = true;
          if (!/cannot allocate/.test(e.message)) {
            // The module's failure finished the stream; a host copy that
            // failed did not reach it.
            assert.throws(() => s.feed(utf8("A")), (x) => x instanceof FhError && x.code === 5, what);
            assert.throws(() => s.finish(), (x) => x instanceof FhError && x.code === 5, what);
          }
        } finally {
          s.free();
        }
      }
      assert.equal(core.poisoned, false, `${what}, ${free} bytes free`);
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      // The stream made before, and the instance, still work.
      assert.equal(before.feed(utf8(">s\nACGT\n")), "need-more", what);
      assert.equal(before.finish().total_base_pairs, 4, what);
      before.free();
      assert.equal(engine.vitalStats(utf8(">s\nACGT\n")).status, "computed", what);
      if (failed) return "range";
      assert.equal(r.json, reference.json, `${what}, ${free} bytes free`);
      return "result";
    };
    let coarse = Infinity;
    for (let free = 0; coarse === Infinity; free += 2 ** 20) {
      if (attempt(free) === "result") coarse = free;
    }
    let fits = Infinity;
    let range = 0;
    for (let free = Math.max(0, coarse - 2 ** 20); free <= coarse + 2 ** 18; free += 2 ** 14) {
      if (attempt(free) === "result") {
        fits = Math.min(fits, free);
      } else {
        assert.equal(fits, Infinity, `${what}: FH_E_RANGE with ${free} bytes free, its result with ${fits}`);
        range += 1;
      }
    }
    assert.ok(fits <= coarse && (range > 0 || coarse === 0), `${what}: fits ${fits}, coarse ${coarse}, range ${range}`);
    console.log(`vitalStats stream ${what} (${input.length} bytes in ${size}-byte chunks): its result from ${fits} bytes free beside the engine`);
  }
});

sweep("memory-4")("whole-input vitalStats across the point where memory runs out: FH_E_RANGE or its result, never a trap", { skip }, () => {
  // Interface 0.8: the whole-input call is one update of the same stream,
  // so it is FH_E_RANGE too when the module runs out (the input is held).
  const module_ = sweepModule();
  const tiny = utf8(">s\nAN\n".repeat(400_000));
  for (const [what, input] of [
    ["many tiny records", tiny],
    ["many tiny records, gzip", gzipSync(tiny)],
  ]) {
    const reference = load().engine().vitalStats(input);
    let fits = Infinity;
    const seen = { range: 0, result: 0 };
    for (let free = input.length; free <= Math.min(fits, 64 * 2 ** 20) + 2 ** 20; free += 2 ** 18) {
      const core = sweepCore(module_);
      const engine = core.engine();
      const held = holdAllBut(core, free);
      let r;
      try {
        r = engine.vitalStats(input);
      } catch (e) {
        assert.ok(e instanceof FhError && e.code === 4, `${what}, ${free}: ${e.code} ${e.message}`);
      }
      assert.equal(core.poisoned, false, what);
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      assert.equal(engine.vitalStats(utf8(">s\nA\n")).status, "computed", what);
      if (r === undefined) {
        assert.equal(fits, Infinity, `${what}: FH_E_RANGE with ${free} bytes free, its result with ${fits}`);
        seen.range += 1;
      } else {
        assert.equal(r.json, reference.json, what);
        fits = Math.min(fits, free);
        seen.result += 1;
      }
    }
    assert.ok(seen.range > 0 && seen.result > 0, `${what}: ${JSON.stringify(seen)}`);
    console.log(`vitalStats ${what} (${input.length} bytes, whole): its result from ${fits} bytes free beside the engine`);
  }
});

test("a chunked vitalStats reads past the 4 GiB address space in bounded memory (FH_WASM_LONG=1)", { skip: skip || process.env.FH_WASM_LONG !== "1" }, () => {
  // Not run in CI (15 to 18 s each, plain and gzip): 4.5 GiB of FASTA,
  // generated chunk by chunk and never held, plain and gzip, against the
  // totals counted here. Linear memory stays under 16 MiB.
  const CHUNK = 2 ** 20;
  const body = new Uint8Array(CHUNK);
  const line = utf8("ACGTACGTTAacgtGGCCAATT".repeat(4).slice(0, 80) + "\n");
  for (let i = 0; i < CHUNK; i += 81) body.set(line.subarray(0, Math.min(81, CHUNK - i)), i);
  body.set(utf8("NNNN"), 4000);
  let bases = 0;
  let gc = 0;
  let acgt = 0;
  for (const b of body) {
    if (b === 10) continue;
    bases += 1;
    const u = b & 0xdf;
    if (u === 0x47 || u === 0x43) gc += 1;
    if (u !== 0x4e) acgt += 1;
  }
  const n = Math.round((4.5 * 2 ** 30) / CHUNK);
  for (const kind of ["plain", "gzip"]) {
    const core = load();
    const engine = core.engine();
    const chunk = kind === "gzip" ? gzipSync(body, { level: 1 }) : body;
    const header = utf8(";~schema: https://w3id.org/fair-bioheaders/fhr/v0.5.0\n>chr1 big\n");
    const started = Date.now();
    const s = engine.vitalStatsStream();
    s.feed(kind === "gzip" ? gzipSync(header) : header);
    for (let i = 0; i < n; i++) assert.equal(s.feed(chunk), "need-more");
    const r = s.finish();
    s.free();
    assert.equal(r.status, "computed");
    assert.equal(r.total_base_pairs, n * bases);
    assert.equal(r.number_scaffolds, 1);
    assert.equal(r.number_contigs, n + 1);
    assert.equal(r.gc_hundredths, Math.floor((20000 * gc + acgt) / (2 * acgt)));
    assert.ok(core.memoryBytes <= 16 * 2 ** 20, `linear memory ${core.memoryBytes}`);
    console.log(`4.5 GiB ${kind} vitalStats stream: ${(Date.now() - started) / 1000} s, linear memory ${core.memoryBytes} bytes`);
  }
});

// ---------------------------------------------------------- chunked combine (interface 0.9)

const COMBINE = { metadataContainer: "fasta", container: "fasta" };
// A write call releases at most about 2 MiB of body (1 MiB, then at most
// one more step of a gzip member or 64 KiB of plain input), the header
// beside it the first time.
const COMBINE_PIECE = 2 ** 21 + 1032 * 1024 + 65536;

// Combine `metadata` with `seq` through a chunked combine: pass 1 in
// `hashSize`-byte chunks, pass 2 in `writeSize`-byte chunks of `second`
// (the same bytes by default). Returns `combine`'s result, its output the
// pieces concatenated (null unless written), and the pieces' sizes.
function combineStreamed(engine, metadata, seq, opts, hashSize, writeSize, second = seq) {
  const s = engine.combineStream(metadata, opts);
  try {
    if (!s.rejected) {
      for (let i = 0; i < seq.length; i += hashSize) {
        if (s.hash(seq.subarray(i, i + hashSize)) === "rejected") break;
      }
    }
    const parts = [];
    if (s.endHash() === "write") {
      // At least one write, so an empty sequence gets its header.
      for (let i = 0; i === 0 || i < second.length; i += writeSize) {
        for (const piece of s.pieces(second.subarray(i, i + writeSize))) parts.push(piece);
        if (s.rejected) break;
      }
    }
    const r = s.finish();
    if (r.output !== null) parts.push(r.output);
    r.output = r.status === "written" ? new Uint8Array(Buffer.concat(parts)) : null;
    r.pieces = parts.map((p) => p.length);
    return r;
  } finally {
    s.free();
  }
}

// gzip members of `size` input bytes each, concatenated (BGZF's shape).
function gzipMembers(data, size) {
  const members = [];
  for (let i = 0; i < data.length; i += size) members.push(gzipSync(data.subarray(i, i + size)));
  return new Uint8Array(Buffer.concat(members));
}

const combineOutcome = (r) => (r.status === "written" ? "written" : `${r.status}:${r.diagnostic.code}`);

test("a chunked combine: combine's output however each pass is split", { skip }, async () => {
  const core = await FhCore.load(readFileSync(MODULE));
  const engine = core.engine();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const body = file.subarray(file.indexOf(">".charCodeAt(0)));
  const gff3Meta = corpus("valid/fhgff3-crlf.fhgff3.gff3");
  const crlf = vitalFasta({ records: 20, bases: 300, gap: 13, crlf: true, header: "" });
  const restamp = new Uint8Array(Buffer.concat([file, fastaBody(30000)]));
  const yaml = extensionMetadata(20, 10);
  const cases = [
    ["plain", file, "fasta", body, "fasta"],
    ["CRLF", file, "fasta", crlf, "fasta"],
    ["gzip", file, "fasta", gzipSync(crlf), "fasta"],
    ["gzip members (BGZF's shape)", file, "fasta", gzipMembers(fastaBody(40000), 7000), "fasta"],
    ["restamp", restamp, "fasta", restamp, "fasta"],
    ["metadata YAML", yaml, "metadata-yaml", crlf, "fasta"],
    ["empty sequence", file, "fasta", new Uint8Array(0), "fasta"],
    ["gff3", gff3Meta, "gff3", gff3Meta, "gff3"],
    ["late header (rejected)", file, "fasta", utf8(">s\nACGT\n;~late: x\n>t\nA\n"), "fasta"],
    ["truncated gzip (rejected)", file, "fasta", gzipSync(fastaBody(5000)).subarray(0, 900), "fasta"],
    ["metadata failing its schema (rejected)", failingList("yaml", 30), "metadata-yaml", body, "fasta"],
  ];
  const sizes = [1, 2, 7, 61, 4096, 65536, 2 ** 26];
  let runs = 0;
  for (const [what, metadata, metadataContainer, seq, container] of cases) {
    const opts = { metadataContainer, container };
    const whole = engine.combine(metadata, seq, opts);
    for (const [i, hashSize] of sizes.entries()) {
      // Pass 2 split differently from pass 1.
      for (const writeSize of [sizes[(i + 3) % sizes.length], hashSize]) {
        if (seq.length > 50000 && (hashSize < 61 || writeSize < 61)) continue;
        const r = combineStreamed(engine, metadata, seq, opts, hashSize, writeSize);
        const tag = `${what}, pass 1 in ${hashSize}, pass 2 in ${writeSize}`;
        assert.equal(combineOutcome(r), combineOutcome(whole), tag);
        assert.deepEqual(r.output, whole.output, tag);
        for (const k of ["status", "header_type", "checksum", "output_bytes", "warnings", "diagnostic"]) assert.deepEqual(r[k], whole[k], `${tag}: ${k}`);
        runs += 1;
      }
    }
  }
  // A 3 MiB chunk in pass 2: its output comes in bounded pieces.
  const big = fastaBody(3 * 2 ** 20);
  for (const seq of [big, gzipSync(big, { level: 9 })]) {
    const r = combineStreamed(engine, file, seq, COMBINE, 2 ** 26, 2 ** 26);
    assert.deepEqual(r.output, engine.combine(file, seq, COMBINE).output);
    assert.ok(r.pieces.length > 1 && r.pieces.every((n) => n <= COMBINE_PIECE), `pieces ${r.pieces}`);
  }
  // combineChunks: `sequence()` once per pass, empty chunks anywhere, an
  // async generator; the output through `onOutput`.
  const seq = gzipMembers(crlf, 3000);
  const whole = engine.combine(file, seq, COMBINE);
  const pieces = [new Uint8Array(0)];
  for (let i = 0; i < seq.length; i += 777) pieces.push(seq.subarray(i, i + 777), new Uint8Array(0));
  let passes = 0;
  for (const sequence of [
    () => {
      passes += 1;
      return pieces;
    },
    () => {
      passes += 1;
      return (async function* () {
        for (const p of pieces) yield p;
      })();
    },
  ]) {
    const out = [];
    const r = await engine.combineChunks(file, sequence, async (p) => out.push(p.slice()), COMBINE);
    assert.equal(r.output, undefined);
    assert.equal(r.status, "written");
    assert.equal(r.checksum, whole.checksum);
    assert.deepEqual(new Uint8Array(Buffer.concat(out)), whole.output);
  }
  assert.equal(passes, 4);
  // A rejection in pass 1 ends the read there: no second pass, no output.
  let read = 0;
  const lateBig = new Uint8Array(2 ** 20).fill(0x41);
  lateBig.set(utf8(">s\nA\n;~late: x\n"));
  const late = await engine.combineChunks(
    file,
    () => {
      passes += 1;
      return (function* () {
        for (const p of [lateBig, lateBig, lateBig]) {
          read += 1;
          yield p;
        }
      })();
    },
    () => assert.fail("no output for a rejection in pass 1"),
    COMBINE,
  );
  assert.equal(late.status, "rejected");
  assert.ok(late.diagnostic.code);
  assert.equal(read, 1);
  assert.equal(passes, 5);
  // Metadata that is not a record is rejected when the stream is made:
  // `rejected` from the start, the sequence never read. (A record failing
  // its schema is rejected at the end of pass 1, with the stamped header.)
  const notRecord = utf8("- a\n");
  const yamlOpts = { metadataContainer: "metadata-yaml", container: "fasta" };
  assert.equal(engine.combine(notRecord, body, yamlOpts).status, "rejected");
  const s = engine.combineStream(notRecord, yamlOpts);
  assert.equal(s.rejected, true);
  assert.equal(s.hash(body), "rejected");
  assert.equal(s.endHash(), "rejected");
  assert.equal(s.write(body).length, 0);
  assert.equal(s.finish().status, "rejected");
  s.free();
  const never = await engine.combineChunks(notRecord, () => assert.fail("not read"), () => assert.fail("no output"), yamlOpts);
  const { output: _, ...rejectedWhole } = engine.combine(notRecord, body, yamlOpts);
  assert.deepEqual(never, rejectedWhole);
  // A second pass that differs from the first: FhError 3 at finish, the
  // stream finished. One that frames differently: rejected while writing.
  for (const second of [utf8(body.toString().replace("A", "C")), body.subarray(0, body.length - 1), new Uint8Array(Buffer.concat([body, body]))]) {
    const t = engine.combineStream(file, COMBINE);
    t.hash(body);
    assert.equal(t.endHash(), "write");
    t.write(second);
    assert.throws(() => t.finish(), (e) => e instanceof FhError && e.code === 3 && /changed/.test(e.message) && e.reason === "sequence-changed");
    assert.throws(() => t.finish(), (e) => e instanceof FhError && e.code === 5 && e.reason === null);
    t.free();
  }
  const flipped = new Uint8Array(body);
  flipped[flipped.length - 3] ^= 0x01;
  assert.throws(() => combineStreamed(engine, file, body, COMBINE, 64, 64, flipped), (e) => e instanceof FhError && e.code === 3 && e.reason === "sequence-changed");
  const reframed = combineStreamed(engine, file, body, COMBINE, 64, 64, utf8(">s\nACGT\n;~late: x\n"));
  assert.equal(reframed.status, "rejected");
  assert.equal(reframed.diagnostic.code, "R10.late-header");
  assert.equal(core.poisoned, false);
  console.log(`chunked combine: ${runs} split pairs equal to combine`);
});

test("a chunked combine: argument, order and handle checks never poison the instance", { skip }, async () => {
  const core = load();
  const engine = core.engine();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const body = file.subarray(file.indexOf(">".charCodeAt(0)));
  const expected = engine.combine(file, body, COMBINE);
  const code = (c) => (e) => e instanceof FhError && e.code === c;
  const detached = (view) => {
    const buffer = utf8(">s\nACGT\n").buffer;
    const out = view ? new view(buffer) : buffer;
    structuredClone(buffer, { transfer: [buffer] });
    return out;
  };
  // Making the stream: options, containers and metadata, checked by the host.
  for (const opts of [null, 5, "fasta", true]) assert.throws(() => engine.combineStream(file, opts), code(3), String(opts));
  for (const opts of [{}, { metadataContainer: "fasta" }, { metadataContainer: "auto", container: "fasta" }, { metadataContainer: "fasta", container: "metadata-yaml" }, { metadataContainer: 1.5, container: "fasta" }, { metadataContainer: "fasta", container: NaN }, { metadataContainer: "fasta", container: 2 ** 32 + 1 }]) {
    assert.throws(() => engine.combineStream(file, opts), code(3), JSON.stringify(opts));
  }
  const label = (v) => (typeof v === "symbol" ? "a symbol" : Object.prototype.toString.call(v));
  for (const bad of [null, undefined, 5, {}, true, detached(), detached(Uint8Array)]) assert.throws(() => engine.combineStream(bad, COMBINE), code(3), label(bad));
  // Chunks that are not bytes: refused before the module is entered, the
  // stream untouched.
  const badChunks = [null, undefined, 5, 1.5, {}, [1, 2], true, Symbol.iterator, ">s\nA\n", new String(">s\nA\n"), detached(), detached(Uint8Array), detached(DataView)];
  const s = engine.combineStream(file, COMBINE);
  for (const bad of badChunks) assert.throws(() => s.hash(bad), code(3), label(bad));
  assert.equal(s.hash(body.subarray(0, 10)), "need-more");
  assert.equal(s.hash(body.subarray(10)), "need-more");
  assert.equal(s.endHash(), "write");
  for (const bad of badChunks) assert.throws(() => s.write(bad), code(3), label(bad));
  const first = s.write(new Uint8Array(0));
  const rest = s.write(body);
  const done = s.finish();
  assert.equal(done.checksum, expected.checksum);
  assert.deepEqual(new Uint8Array(Buffer.concat([first, rest, done.output])), expected.output);
  // After finish: FH_E_STATE; after free: FH_E_INVALID_HANDLE; free twice is harmless.
  for (const call of [() => s.hash(body), () => s.endHash(), () => s.write(body), () => s.finish()]) assert.throws(call, code(5));
  s.free();
  s.free();
  for (const call of [() => s.hash(body), () => s.endHash(), () => s.write(body), () => s.finish()]) assert.throws(call, code(2));
  // Calls out of order: FH_E_STATE, and the stream is finished.
  const outOfOrder = [
    ["write before the end of pass 1", (t) => t.write(body)],
    ["finish before the end of pass 1", (t) => t.finish()],
    ["hash after the end of pass 1", (t) => (t.endHash(), t.hash(body))],
    ["end of pass 1 twice", (t) => (t.endHash(), t.endHash())],
  ];
  for (const [what, call] of outOfOrder) {
    const t = engine.combineStream(file, COMBINE);
    t.hash(body);
    assert.throws(() => call(t), (e) => code(5)(e) && /first pass/.test(e.message), what);
    assert.throws(() => t.finish(), (e) => code(5)(e) && /finished/.test(e.message), what);
    t.free();
  }
  // The order check comes before the arguments: a NULL pointer with a
  // length in the wrong pass is FH_E_STATE; in the right one FH_E_NULL_ARG,
  // which finishes the stream.
  for (const [fn, before] of [["fh_combine_stream_write", () => {}], ["fh_combine_stream_hash", (t) => t.endHash()]]) {
    const t = engine.combineStream(file, COMBINE);
    before(t);
    assert.equal(core.raw(fn, t.handle, 0, 5).rc, 5, fn);
    t.free();
  }
  for (const [fn, before] of [["fh_combine_stream_hash", () => {}], ["fh_combine_stream_write", (t) => t.endHash()]]) {
    const t = engine.combineStream(file, COMBINE);
    before(t);
    assert.equal(core.raw(fn, t.handle, 0, 5).rc, 1, fn);
    assert.throws(() => t.finish(), code(5), fn);
    t.free();
  }
  // A handle of another kind, an unknown handle, a freed engine.
  const strip = engine.stripStream();
  const vital = engine.vitalStatsStream();
  for (const h of [strip.handle, vital.handle, engine.handle, 0, 2 ** 31]) {
    assert.equal(core.raw("fh_combine_stream_hash", h, 0, 0).rc, 2, String(h));
    assert.equal(core.raw("fh_combine_stream_hash_end", h).rc, 2, String(h));
    assert.equal(core.raw("fh_combine_stream_write", h, 0, 0).rc, 2, String(h));
    assert.equal(core.raw("fh_combine_stream_finish", h).rc, 2, String(h));
  }
  const c = engine.combineStream(file, COMBINE);
  assert.equal(core.raw("fh_stream_feed", c.handle, 0, 0).rc, 2);
  assert.equal(core.raw("fh_strip_stream_feed", c.handle, 0, 0).rc, 2);
  assert.equal(core.raw("fh_vital_stats_stream_feed", c.handle, 0, 0).rc, 2);
  assert.equal(c.hash(body), "need-more", "untouched by calls of other kinds");
  c.free();
  strip.free();
  vital.free();
  assert.equal(core.raw("fh_combine_stream_new", 0, 1, 0, 0, 1).rc, 2);
  const other = core.engine();
  const o = other.combineStream(file, COMBINE);
  other.free();
  assert.equal(combineOutcome((o.hash(body), o.endHash(), o.write(body), o.finish())), "written");
  o.free();
  // combineChunks: `sequence` and `onOutput` must be functions; each pass
  // an iterable of bytes (a hole in an array is not bytes).
  for (const bad of [null, [body], body]) await assert.rejects(engine.combineChunks(file, bad, () => {}, COMBINE), code(3));
  await assert.rejects(engine.combineChunks(file, () => [body], null, COMBINE), code(3));
  // eslint-disable-next-line no-sparse-arrays
  for (const pass of [null, 5, "ACGT", [body, , body], [body, "A"], [body, 7], [detached(Uint8Array)]]) {
    await assert.rejects(engine.combineChunks(file, () => pass, () => {}, COMBINE), code(3), label(pass));
  }
  assert.equal(core.poisoned, false);
  assert.equal(engine.combine(file, body, COMBINE).checksum, expected.checksum);
});

// The chunks of `data`: `sizes` in turn, the last repeated.
function* cutInto(data, sizes) {
  const list = typeof sizes === "number" ? [sizes] : sizes;
  for (let i = 0, k = 0; i < data.length; k += 1) {
    const n = list[Math.min(k, list.length - 1)];
    yield data.subarray(i, i + n);
    i += n;
  }
}

sweep("memory-1")("a chunked combine across the point where memory runs out: FH_E_RANGE or its result, never a trap", { skip }, () => {
  // Free memory beside the engine (and a combine stream made before)
  // swept upward in `coarse` steps (1 MiB) until the chunked combine gives
  // its result, then in `fine` steps (16 KiB) from one coarse step below
  // that point to 256 KiB past it: every step is FH_E_RANGE (from
  // whichever call ran out: making the stream, pass 1, its end, pass 2 or
  // the finish) or `combine`'s result byte for byte, never a trap; past
  // the first result plus BAND, always the result. A call that runs out
  // finishes only its stream (later calls FH_E_STATE, free works), the
  // stream made before is unharmed, and the instance stays usable. The
  // free memory counts the chunk the host copies in, not the sequence,
  // which is never held: a 16 MiB sequence needs no more than a 2 MiB one.
  //
  // No exact edge (Tools#371; an exact one was kept in the re-review of
  // #322, on the premise that the stream made before leaves the engine's
  // heap the same in every instance). It does not: making that stream
  // checks a record, and the heap it leaves follows the CSPRNG-seeded
  // hashing (two layouts at #369, four at #371, by where a probe's
  // allocations land). "Free" here is the memory left to grow into, not
  // the holes inside the heap, and whether the buffers pass 1 makes at its
  // first chunk find a hole or come out of that memory is the layout's to
  // say (the largest free block after that call: unchanged, or about
  // 130 KB less): the plain case gives its result from 573,440 bytes free
  // in one layout and from 655,360 in another. At #369 every instance happened to get the
  // first (16 bytes held between making the engine and the stream gave the
  // second, every time); at #371, whose check allocates a little
  // differently, an instance gets either.
  const module_ = sweepModule();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const gff3Meta = corpus("valid/fhgff3-crlf.fhgff3.gff3");
  const body = fastaBody(2 * 2 ** 20);
  const tiny = utf8(">s\nAN\n".repeat(400_000));
  const oneLine = new Uint8Array(2 ** 20).fill(0x41);
  oneLine.set(utf8("##gff-version 3"));
  // Pass 2 in small chunks, then large ones: the later calls need more.
  const growing = [...Array(16).fill(4096), 2 ** 20];
  const cases = [
    ["plain", file, "fasta", body, "fasta", 65536, 65536],
    ["one huge sequence", file, "fasta", fastaBody(16 * 2 ** 20), "fasta", 65536, 65536],
    ["many tiny records, CRLF", file, "fasta", utf8(">s\r\nAN\r\n".repeat(300_000)), "fasta", 65536, 4096],
    ["many tiny records, gzip, whole chunks", file, "fasta", gzipSync(tiny, { level: 9 }), "fasta", 2 ** 26, 2 ** 26],
    ["gzip members (BGZF's shape), pass 2 growing", file, "fasta", gzipMembers(tiny, 65280), "fasta", 2 ** 20, [1, 1, 1, ...growing]],
    ["plain, pass 2 growing", file, "fasta", body, "fasta", 65536, growing],
    ["large metadata", extensionMetadata(2000, 100), "metadata-yaml", body, "fasta", 65536, 65536, { fine: 2 ** 16 }],
    ["a sequence with a 900 KB header line (dropped)", file, "fasta", utf8(`;~k: ${"v".repeat(900_000)}\n>s\nACGT\n`), "fasta", 4096, 65536],
    ["gff3, a line 1 of 1 MiB (rejected)", gff3Meta, "gff3", oneLine, "gff3", 4096, 4096],
    // Review of #318 (P2-1): a long GFF3 version line is held as the lead,
    // and copied for the verifier and the check: room reserved, not a trap.
    ["gff3, a version line padded to 600 KB", gff3Meta, "gff3", utf8(GFF3_V + " ".repeat(600_000) + "\r\n" + GFF3_ROW.repeat(1000)), "gff3", 4096, 4096],
    ["gff3, a version line of 3 MB, header_bytes raised", gff3Meta, "gff3", utf8(GFF3_V + " ".repeat(3_000_000) + "\n" + GFF3_ROW.repeat(10)), "gff3", 65536, 65536, { engine: { raise_limits: { header_bytes: 8 << 20 } } }],
    // Review of #315's record failing its schema item by item (4,000 items,
    // at the end of pass 1; the node-limit shape of 19,988 items took 35 s
    // of CI for the same path, review of #318): fine steps of 256 KiB.
    ["metadata failing its schema item by item (rejected)", failingList("yaml"), "metadata-yaml", body, "fasta", 65536, 65536, { fine: 2 ** 18 }],
    // Tools#336: making the stream reads the metadata as combine does.
    ["a flow list of 150,001 integers (rejected)", flowRecord("a flow list of 150,001 integers"), "metadata-yaml", body, "fasta", 65536, 65536, { fine: 2 ** 18 }],
    ["a late header after 3 MB (rejected in pass 1)", file, "fasta", utf8(">s\n" + "ACGT\n".repeat(600_000) + ";~late: x\n"), "fasta", 65536, 65536],
  ];
  const minimums = {};
  for (const [what, metadata, metadataContainer, seq, container, hashSizes, writeSizes, { coarse: up = 2 ** 20, fine = 2 ** 14, past = 2 ** 18, engine: engineOptions } = {}] of cases) {
    const opts = { metadataContainer, container };
    const reference = load().engine(engineOptions).combine(metadata, seq, opts);
    if (what.includes("item by item")) assert.equal(reference.diagnostic.code, "SCHEMA.fhr");
    const ranOut = new Set();
    const started = Date.now();
    let attempts = 0;
    const attempt = (free) => {
      attempts += 1;
      const core = sweepCore(module_);
      const engine = core.engine(engineOptions);
      const before = engine.combineStream(file, COMBINE);
      const held = holdAllBut(core, free);
      let phase = "new";
      let calls = 0;
      const enter = (p) => {
        calls = p === phase ? calls + 1 : 0;
        phase = p;
      };
      let s = null;
      let r;
      const parts = [];
      try {
        s = engine.combineStream(metadata, opts);
        if (!s.rejected) {
          for (const chunk of cutInto(seq, hashSizes)) {
            enter("hash");
            if (s.hash(chunk) === "rejected") break;
          }
        }
        enter("endHash");
        if (s.endHash() === "write") {
          for (const chunk of cutInto(seq, writeSizes)) {
            enter("write");
            for (const piece of s.pieces(chunk)) parts.push(piece);
          }
        }
        enter("finish");
        r = s.finish();
        if (r.output !== null) parts.push(r.output);
      } catch (e) {
        assert.ok(e instanceof FhError && e.code === 4, `${what}, ${free} free (${phase}): ${e.code} ${e.message}`);
        assert.match(e.message, /memory ran out|cannot allocate|does not fit/, what);
        if (/cannot allocate/.test(e.message)) {
          ranOut.add(`${phase} (the host's copy)`);
        } else {
          // The module's failure finished the stream; a host copy that
          // failed did not reach it, nor did a call refused before it began.
          const refused = /before the call began/.test(e.message);
          ranOut.add(refused ? `${phase} (refused)` : calls > 0 ? `${phase} after ${phase}` : phase);
          if (s !== null && !refused) {
            assert.throws(() => s.finish(), (x) => x instanceof FhError && x.code === 5, what);
            assert.throws(() => s.write(utf8("A")), (x) => x instanceof FhError && x.code === 5, what);
          }
        }
      } finally {
        s?.free();
      }
      assert.equal(core.poisoned, false, `${what}, ${free} bytes free`);
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      // The stream made before, and the instance, still work.
      const small = utf8(">s\nACGT\n");
      assert.equal(before.hash(small), "need-more", what);
      assert.equal(before.endHash(), "write", what);
      before.write(small);
      assert.equal(before.finish().status, "written", what);
      before.free();
      assert.equal(engine.verify(file).outcome, "valid", what);
      if (r === undefined) return "range";
      assert.equal(combineOutcome(r), combineOutcome(reference), `${what}, ${free} bytes free`);
      if (r.status === "written") assert.deepEqual(new Uint8Array(Buffer.concat(parts)), reference.output, `${what}, ${free} bytes free`);
      return "result";
    };
    let coarse = Infinity;
    for (let free = 0; coarse === Infinity; free += up) {
      if (attempt(free) === "result") coarse = free;
    }
    let fits = Infinity;
    let range = 0;
    // From one coarse step and BAND below the coarse fit: a chance
    // FH_E_RANGE at the coarse step just above the true fit puts the coarse
    // fit a step too high (as in `boundedSweep`).
    for (let free = Math.max(0, coarse - up - BAND); free <= coarse + past; free += fine) {
      if (attempt(free) === "result") {
        fits = Math.min(fits, free);
      } else {
        assert.ok(fits === Infinity || free <= fits + BAND, `${what}: FH_E_RANGE with ${free} bytes free, its result from ${fits}`);
        range += 1;
      }
    }
    assert.ok(fits <= coarse + BAND && range > 0, `${what}: fits ${fits}, coarse ${coarse}, range ${range}`);
    minimums[what] = { fits, ranOut };
    console.log(`combine stream ${what} (${metadata.length} bytes of metadata, ${seq.length} of sequence): its result from ${fits} bytes free beside the engine; ran out in ${[...ranOut].join(", ")} (${attempts} steps, ${(Date.now() - started) / 1000} s)`);
  }
  // Bounded independent of the sequence's size; failures in the middle of
  // each pass, after calls of that pass that succeeded.
  // (Each first result varies within BAND.)
  assert.ok(Math.abs(minimums["one huge sequence"].fits - minimums.plain.fits) <= 2 ** 16 + BAND, "the huge sequence needs more");
  for (const [what, phase] of [
    ["plain, pass 2 growing", "write after write"],
    ["gzip members (BGZF's shape), pass 2 growing", "write after write"],
    ["a sequence with a 900 KB header line (dropped)", "hash after hash"],
    ["gff3, a line 1 of 1 MiB (rejected)", "hash after hash"],
    ["metadata failing its schema item by item (rejected)", "endHash"],
  ]) {
    assert.ok(minimums[what].ranOut.has(phase), `${what}: ${[...minimums[what].ranOut]}`);
  }
});

test("a chunked combine of a sequence past the 4 GiB address space, in bounded memory (FH_WASM_LONG=1)", { skip: skip || process.env.FH_WASM_LONG !== "1" }, () => {
  // Not run in CI (about 45 s): 4.5 GiB of FASTA, generated
  // 1 MiB at a time and never held, fed twice; the output, never held
  // either, goes to a verify stream in another instance, which finds the
  // stamped checksum valid. Linear memory stays under 16 MiB.
  const CHUNK = 2 ** 20;
  const body = new Uint8Array(CHUNK);
  const line = utf8("ACGTACGTTAacgtGGCCAATT".repeat(4).slice(0, 80) + "\n");
  for (let i = 0; i < CHUNK; i += 81) body.set(line.subarray(0, Math.min(81, CHUNK - i)), i);
  const first = utf8(">chr1 big\n");
  const n = Math.round((4.5 * 2 ** 30) / CHUNK);
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const core = load();
  const engine = core.engine();
  const checker = load().engine().stream({ op: "verify", container: "fasta" });
  const started = Date.now();
  const s = engine.combineStream(file, COMBINE);
  assert.equal(s.hash(first), "need-more");
  for (let i = 0; i < n; i++) assert.equal(s.hash(body), "need-more");
  assert.equal(s.endHash(), "write");
  const hashed = Date.now();
  let written = 0;
  let largest = 0;
  const out = (piece) => {
    written += piece.length;
    largest = Math.max(largest, piece.length);
    checker.feed(piece);
  };
  for (const piece of s.pieces(first)) out(piece);
  for (let i = 0; i < n; i++) for (const piece of s.pieces(body)) out(piece);
  const r = s.finish();
  out(r.output);
  s.free();
  const seconds = (Date.now() - started) / 1000;
  assert.equal(r.status, "written");
  assert.equal(r.output_bytes, written);
  assert.ok(written > first.length + n * CHUNK && written < first.length + n * CHUNK + 4096, `${written}`);
  assert.ok(largest <= COMBINE_PIECE, `a piece of ${largest} bytes`);
  const report = checker.finish();
  assert.equal(report.outcome, "valid");
  assert.equal(report.checksum.matches, true);
  assert.equal(report.checksum.computed, r.checksum);
  assert.ok(core.memoryBytes <= 16 * 2 ** 20, `linear memory ${core.memoryBytes}`);
  console.log(`4.5 GiB chunked combine (${written} bytes out): ${seconds} s (pass 1 ${(hashed - started) / 1000} s, pass 2 with the verify stream ${(Date.now() - hashed) / 1000} s), linear memory ${core.memoryBytes} bytes, largest piece ${largest} bytes`);
});

// ---------------------------------------------------------- chunked convert (interface 0.10)

// The host's chunked convert: `size`-byte pieces (or the listed sizes),
// until the end or "complete", then the finish.
function convertStreamed(engine, data, sizes, opts) {
  const s = engine.convertStream(opts);
  try {
    for (const chunk of cutInto(data, sizes)) {
      if (s.feed(chunk) === "complete") break;
    }
    return s.finish();
  } finally {
    s.free();
  }
}

// The host's chunked verify, as `convertStreamed`.
function verifyStreamed(engine, data, sizes, opts) {
  const s = engine.stream(opts);
  try {
    for (const chunk of cutInto(data, sizes)) {
      if (s.feed(chunk) === "complete" && opts?.op === "validate") break;
    }
    return s.finish();
  } finally {
    s.free();
  }
}

const sameWritten = (a, b, what) => {
  assert.equal(a.json, b.json, what);
  assert.deepEqual(a.output, b.output, what);
};

test("a chunked convert: convert's result however it is split, early verdicts", { skip }, async () => {
  const core = await FhCore.load(readFileSync(MODULE));
  const engine = core.engine();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const yaml = engine.convert(file, { from: "fasta", to: "metadata-yaml" }).output;
  const json = engine.convert(file, { from: "fasta", to: "metadata-json" }).output;
  const big = Buffer.concat([file, fastaBody(3 * 2 ** 20)]);
  const gff3 = corpus("valid/fhgff3-crlf.fhgff3.gff3");
  const inputs = [
    ["fasta", file, "fasta"],
    ["fasta, gzip", gzipSync(file), "fasta"],
    ["fasta, gzip members", gzipMembers(file, 97), "fasta"],
    ["fasta and 3 MiB of body", big, "fasta"],
    ["gff3", gff3, "gff3"],
    ["yaml", yaml, "metadata-yaml"],
    ["json, gzip", gzipSync(json), "metadata-json"],
    ["a late header line", utf8(";~a: b\n>s\nACGT\n;~late: x\n"), "fasta"],
    ["no header", utf8(">s\nACGT\n"), "fasta"],
    ["empty", utf8(""), "fasta"],
    ["empty yaml", utf8(""), "metadata-yaml"],
  ];
  for (const [what, data, from] of inputs) {
    for (const to of ["metadata-yaml", "metadata-json", "fasta", "gff3", "gfa", "fhp-fasta"]) {
      const opts = { from, to };
      const whole = engine.convert(data, opts);
      for (const size of data.length > 4096 ? [61, 65536, 2 ** 20] : [1, 2, 7, 61, 65536]) {
        sameWritten(convertStreamed(engine, data, size, opts), whole, `${what} -> ${to}, chunks of ${size}`);
      }
      // Empty chunks anywhere, and an async iterable.
      const pieces = [new Uint8Array(0)];
      for (let i = 0; i < data.length; i += 4099) pieces.push(data.subarray(i, i + 4099), new Uint8Array(0));
      sameWritten(await engine.convertChunks(pieces, opts), whole, `${what} -> ${to}, empty chunks`);
      async function* chunks() {
        for (const p of pieces) yield p;
      }
      sameWritten(await engine.convertChunks(chunks(), opts), whole, `${what} -> ${to}, async`);
    }
  }
  // The verify stream gives verify's report however the input is split
  // (the module frames a chunk in place; a one-byte first chunk is held).
  for (const [what, data] of [["fasta", file], ["gzip", gzipSync(file)], ["blank-led json", utf8(" ".repeat(70_000) + "{}")]]) {
    for (const op of ["verify", "validate"]) {
      const whole = engine.verify(data, { op });
      for (const sizes of [[1, 1, 65536], [2, 65536], 7, 65536]) {
        assert.equal(verifyStreamed(engine, data, sizes, { op }).json, whole.json, `${what} ${op} ${sizes}`);
      }
    }
  }
  // A failed read: "complete" from the feed that meets it, later feeds read
  // nothing, and the finish rejects as convert does.
  const s = engine.convertStream({ from: "fasta", to: "metadata-yaml" });
  assert.equal(s.feed(utf8(";~a: b\n>s\nACGT\n")), "need-more");
  assert.equal(s.feed(utf8(";~late: x\n")), "complete");
  assert.equal(s.feed(utf8(">t\nACGT\n")), "complete");
  const late = s.finish();
  s.free();
  assert.equal(late.status, "rejected");
  assert.equal(late.output, null);
  assert.ok(late.diagnostic.code);
  assert.equal(late.json, engine.convert(utf8(";~a: b\n>s\nACGT\n;~late: x\n>t\nACGT\n"), { from: "fasta", to: "metadata-yaml" }).json);
  // convertChunks stops reading at the failure.
  let read = 0;
  function* counted() {
    for (const p of [utf8(";~a: b\n>s\n"), utf8(";~late: x\n"), utf8(">u\nACGT\n")]) {
      read += 1;
      yield p;
    }
  }
  assert.equal((await engine.convertChunks(counted(), { from: "fasta", to: "metadata-json" })).status, "rejected");
  assert.equal(read, 2);
  assert.equal(core.poisoned, false);
});

test("a chunked convert: argument and handle checks never poison the instance", { skip }, async () => {
  const core = load();
  const engine = core.engine();
  const opts = { from: "fasta", to: "metadata-yaml" };
  const file = corpus("valid/fasta-lf.fhr.fasta");
  // The containers are required and checked when the stream is made.
  for (const bad of [{}, { from: "fasta" }, { to: "fasta" }, { from: "auto", to: "fasta" }, { from: "fasta", to: "auto" }, { from: 42, to: 5 }, { from: 5, to: -1 }]) {
    assert.throws(() => engine.convertStream(bad), (e) => e instanceof FhError && e.code === 3, JSON.stringify(bad));
  }
  for (const [from, to] of [[0, 6], [5, 0], [42, 6], [-1, 6], [5, -1]]) {
    assert.equal(core.raw("fh_convert_stream_new", engine.handle, from, to).rc, 3, `${from} ${to}`);
  }
  const s = engine.convertStream(opts);
  const detached = (() => {
    const buffer = utf8(";~a: b\n").buffer;
    structuredClone(buffer, { transfer: [buffer] });
    return buffer;
  })();
  for (const bad of [null, undefined, 5, 1.5, {}, [1, 2], true, ";~a: b\n", new String("x"), detached]) {
    assert.throws(() => s.feed(bad), (e) => e instanceof FhError && e.code === 3, String(bad?.toString?.() ?? bad));
  }
  // The stream is untouched by refused chunks.
  for (const chunk of cutInto(file, 50)) assert.equal(s.feed(chunk), "need-more");
  sameWritten(s.finish(), engine.convert(file, opts), "after refused chunks");
  // Use after finish: FH_E_STATE; after free: FH_E_INVALID_HANDLE; free twice is harmless.
  assert.throws(() => s.feed(utf8("A")), (e) => e instanceof FhError && e.code === 5);
  assert.throws(() => s.finish(), (e) => e instanceof FhError && e.code === 5);
  s.free();
  s.free();
  assert.throws(() => s.feed(utf8("A")), (e) => e instanceof FhError && e.code === 2);
  assert.throws(() => s.finish(), (e) => e instanceof FhError && e.code === 2);
  // Handles of another kind, either way.
  const verify = engine.stream();
  assert.equal(core.raw("fh_convert_stream_feed", verify.handle, utf8("A")).rc, 2);
  assert.equal(core.raw("fh_convert_stream_finish", verify.handle).rc, 2);
  verify.free();
  const t = engine.convertStream(opts);
  assert.equal(core.raw("fh_stream_feed", t.handle, utf8("A")).rc, 2);
  assert.equal(core.raw("fh_vital_stats_stream_finish", t.handle).rc, 2);
  assert.equal(core.raw("fh_combine_stream_finish", t.handle).rc, 2);
  assert.equal(core.raw("fh_convert_stream_new", 0, 1, 5).rc, 2);
  t.free();
  // An engine freed after the stream was made.
  const other = core.engine();
  const u = other.convertStream(opts);
  other.free();
  assert.equal(u.feed(file), "need-more");
  assert.equal(u.finish().status, "written");
  u.free();
  // A NULL pointer with a nonzero length: FH_E_NULL_ARG, and the stream is finished.
  const v = engine.convertStream(opts);
  assert.equal(core.raw("fh_convert_stream_feed", v.handle, 0, 5).rc, 1);
  assert.throws(() => v.finish(), (e) => e instanceof FhError && e.code === 5);
  v.free();
  // convertChunks: not an iterable, or a chunk (or a hole) that is not bytes.
  for (const bad of [null, undefined, 5, {}, ";~a: b\n", new String(";~a: b\n")]) {
    await assert.rejects(engine.convertChunks(bad, opts), (e) => e instanceof FhError && e.code === 3);
  }
  // eslint-disable-next-line no-sparse-arrays
  for (const bad of [[utf8(";~a: b\n"), , utf8(">s\n")], [utf8(";~a: b\n"), 7], [null]]) {
    await assert.rejects(engine.convertChunks(bad, opts), (e) => e instanceof FhError && e.code === 3);
  }
  assert.equal(core.poisoned, false);
  assert.equal(engine.convert(file, opts).status, "written");
});

// ------------------------------------- bounded verify and convert sweeps (0.10)

// The width above a call's first result within which it may still run out
// at random: a fresh engine's lazily compiled schema validator follows the
// module's CSPRNG-seeded hashing, so near its least memory a call fits or
// not by chance (review of #322; about 80 KB measured). A stream made
// first does not settle it: the heap it leaves follows the hashing too
// (Tools#371, the combine stream's sweep). No sweep of a call that checks
// a record asserts an exact out-of-memory edge (decided 2026-12-13): every
// step must be FH_E_RANGE or the result, never a trap, and past the band
// the result.
const BAND = 2 ** 18;

// GFF3 with four 64 KiB compared native directive lines (`byte` values),
// an FHGFF3 record whose directive warnings quote them, and one row
// (review of #322: the directives were decoded and quoted infallibly).
function directiveGff3(byte = 0xff) {
  const parts = [utf8("##gff-version 3\n")];
  for (const name of ["##species", "##genome-build", "#!genome-build-accession", "#!genome-build"]) {
    const line = new Uint8Array(65536).fill(byte);
    line.set(utf8(name + " "));
    line[65535] = 0x0a;
    parts.push(line);
  }
  parts.push(utf8("#~schema: https://w3id.org/fair-bioheaders/fhgff3/v0.4.0\n#~schemaVersion: '1.0'\n#~taxon:\n#~  uri: https://identifiers.org/taxonomy:9606\n#~genomeReference:\n#~  accession: GCA_1\nctg1\ts\tgene\t1\t2\t.\t+\t.\tID=g1\n"));
  return new Uint8Array(Buffer.concat(parts));
}

// Sweep free memory beside the engine (and a stream made before) for each
// shape: [label, data, opts, size, { kind, coarse, fine, past, repeat }].
// `kind` is "convert" (opts { from, to }), "verify" (opts { op, container },
// a stream) or "whole" (opts { call }: a whole-input call of the engine).
// Upward in `coarse` steps (1 MiB) until the call gives its result, then in
// `fine` steps (16 KiB) from 0 when that is within 4 MiB (else from one
// coarse step below) to `past` (256 KiB) beyond it, each step `repeat`
// times (fresh instances): every attempt is FH_E_RANGE (from whichever call
// ran out) or the reference result byte for byte, never a trap; past the
// first result plus BAND, always the result. A stream that ran out is
// finished (later calls FH_E_STATE, free works), the stream made before is
// unharmed and the instance stays usable.
function boundedSweep(shapes) {
  const module_ = sweepModule();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const minimums = {};
  for (const [label, data, opts, size, { kind, coarse: up = 2 ** 20, fine = 2 ** 14, past = 2 ** 18, repeat = 1 } = {}] of shapes) {
    const run = (engine) => {
      if (kind === "whole") return opts.call(engine, data);
      const s = kind === "convert" ? engine.convertStream(opts) : engine.stream(opts);
      let phase = "feed";
      try {
        for (const chunk of cutInto(data, size)) {
          if (s.feed(chunk) === "complete" && kind === "convert") break;
        }
        phase = "finish";
        return s.finish();
      } catch (e) {
        e.phase = phase;
        if (e instanceof FhError && e.code === 4 && !/cannot allocate/.test(e.message)) {
          assert.throws(() => s.feed(utf8("A")), (x) => x instanceof FhError && x.code === 5, label);
          assert.throws(() => s.finish(), (x) => x instanceof FhError && x.code === 5, label);
        }
        throw e;
      } finally {
        s.free();
      }
    };
    const same = (r, reference, where) => {
      assert.equal(r.json, reference.json, where);
      if (reference.output !== undefined) assert.deepEqual(r.output, reference.output, where);
    };
    const reference = run(load().engine());
    const ranOut = new Set();
    const started = Date.now();
    let attempts = 0;
    const attempt = (free) => {
      const outcomes = new Set();
      for (let k = 0; k < repeat; k++) {
        attempts += 1;
        const core = sweepCore(module_);
        const engine = core.engine();
        const before = engine.convertStream({ from: "fasta", to: "metadata-yaml" });
        const held = holdAllBut(core, free);
        let r;
        try {
          r = run(engine);
        } catch (e) {
          assert.ok(e instanceof FhError && e.code === 4, `${label}, ${free} free (${e.phase ?? "call"}): ${e.code} ${e.message}`);
          assert.match(e.message, /memory ran out|cannot allocate|does not fit/, label);
          ranOut.add(/cannot allocate/.test(e.message) ? `${e.phase ?? "call"} (the host's copy)` : (e.phase ?? "call"));
        }
        assert.equal(core.poisoned, false, `${label}, ${free} bytes free`);
        for (const [p, n] of held) core.rawVoid("fh_free", p, n);
        assert.equal(before.feed(file), "need-more", label);
        assert.equal(before.finish().status, "written", label);
        before.free();
        assert.equal(engine.verify(file).outcome, "valid", label);
        if (r === undefined) {
          outcomes.add("range");
        } else {
          same(r, reference, `${label}, ${free} bytes free`);
          outcomes.add("result");
        }
      }
      return outcomes;
    };
    let coarse = Infinity;
    for (let free = 0; coarse === Infinity; free += up) {
      if (attempt(free).has("result")) coarse = free;
    }
    let fits = Infinity;
    let range = 0;
    // From 0 for a fit within 4 MiB; else from one coarse step and BAND
    // below it, since a chance FH_E_RANGE at the coarse step just above the
    // true fit puts the coarse fit a step too high (review of #322).
    const from = coarse <= 2 ** 22 ? 0 : Math.max(0, coarse - up - BAND);
    for (let free = from; free <= coarse + past; free += fine) {
      const outcomes = attempt(free);
      if (outcomes.has("result")) fits = Math.min(fits, free);
      if (outcomes.has("range")) {
        assert.ok(fits === Infinity || free <= fits + BAND, `${label}: FH_E_RANGE with ${free} bytes free, its result from ${fits}`);
        range += 1;
      }
    }
    assert.ok(fits <= coarse + BAND && range > 0, `${label}: fits ${fits}, coarse ${coarse}, range ${range}`);
    minimums[label] = fits;
    console.log(`${label} (${data.length} bytes${kind === "whole" ? ", whole" : ` in ${size}-byte chunks`}): its result from ${fits} bytes free beside the engine; ran out in ${[...ranOut].join(", ")} (${attempts} attempts, ${(Date.now() - started) / 1000} s)`);
  }
  return minimums;
}

sweep("memory-6")("an empty feed reserves nothing: with 8 KiB left a verify or convert stream takes it, and a chunk is FH_E_RANGE", { skip }, () => {
  // Review of #322 (L5): an empty feed, or one after the read's verdict,
  // reads nothing, so it does not reserve the 256 KiB a read takes.
  const core = load();
  const engine = core.engine();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const verify = engine.stream({ op: "verify", container: "fasta" });
  const convert = engine.convertStream({ from: "fasta", to: "metadata-yaml" });
  const late = engine.convertStream({ from: "fasta", to: "metadata-yaml" });
  assert.equal(late.feed(utf8(";~a: b\n>s\nACGT\n;~late: x\n")), "complete");
  const held = leaveOnly(core, 8192);
  try {
    for (const s of [verify, convert]) {
      assert.equal(s.feed(new Uint8Array(0)), "need-more");
      assert.equal(s.feed(new Uint8Array(0)), "need-more");
    }
    // After the verdict a chunk reads nothing either.
    assert.equal(late.feed(file), "complete");
    assert.throws(() => verify.feed(file.subarray(0, 64)), (e) => e instanceof FhError && e.code === 4 && /memory ran out/.test(e.message));
  } finally {
    for (const [p, n] of held) core.rawVoid("fh_free", p, n);
  }
  assert.equal(core.poisoned, false);
  assert.throws(() => verify.finish(), (e) => e instanceof FhError && e.code === 5);
  for (const chunk of cutInto(file, 100)) assert.equal(convert.feed(chunk), "need-more");
  assert.equal(convert.finish().json, engine.convert(file, { from: "fasta", to: "metadata-yaml" }).json);
  assert.equal(late.finish().status, "rejected");
  for (const s of [verify, convert, late]) s.free();
});

sweep("memory-5")("a chunked convert and the verify stream across the point where memory runs out: FH_E_RANGE or the result, never a trap", { skip }, () => {
  // Interface 0.10 (boundedSweep). The free memory counts the chunk the
  // host copies in, not the input, which the module never holds: a 16 MiB
  // FASTA needs no more than a 2 MiB one.
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const plain = Buffer.concat([file, fastaBody(2 * 2 ** 20)]);
  const lines = utf8(Array.from({ length: 5000 }, (_, i) => `;~x-k${i}: v\n`).join("") + ">s\nACGT\n");
  const shapes = [
    ["plain", plain, "fasta", "metadata-yaml", 65536],
    ["one huge sequence", Buffer.concat([file, fastaBody(16 * 2 ** 20)]), "fasta", "metadata-yaml", 65536],
    ["gzip, one chunk", gzipSync(plain), "fasta", "metadata-json", 2 ** 26],
    ["gzip members, 1 MiB chunks", gzipMembers(plain, 65280), "fasta", "fasta", 2 ** 20],
    ["one-byte chunks", file, "fasta", "gff3", 1],
    ["a 900 KB header line", utf8(`;~x-k: ${"v".repeat(900_000)}\n>s\nACGT\n`), "fasta", "metadata-yaml", 65536],
    ["5,000 header lines", lines, "fasta", "metadata-json", 4096],
    ["large metadata", extensionMetadata(2000, 100), "metadata-yaml", "fasta", 65536],
    ["metadata failing its schema item by item (rejected)", failingList("yaml"), "metadata-yaml", "metadata-json", 65536, { fine: 2 ** 18, repeat: 3 }],
    ["a late header after 3 MB (rejected)", utf8(">s\n" + "ACGT\n".repeat(600_000) + ";~late: x\n"), "fasta", "metadata-yaml", 65536],
  ];
  const all = [];
  for (const [what, data, from, to, size, steps = {}] of shapes) {
    all.push([`convert stream, ${what}`, data, { from, to }, size, { kind: "convert", ...steps }]);
    all.push([`verify stream, ${what}`, data, { op: "verify", container: from }, size, { kind: "verify", ...steps }]);
  }
  const minimums = boundedSweep(all);
  // Bounded independent of the input's size.
  for (const kind of ["convert", "verify"]) {
    assert.ok(Math.abs(minimums[`${kind} stream, one huge sequence`] - minimums[`${kind} stream, plain`]) <= 2 ** 16, `${kind}: the huge sequence needs more`);
  }
});

sweep("memory-6")("GFF3 directives, GFA, auto and validate streams, and whole-input verify and convert, across the point where memory runs out: FH_E_RANGE or the result, never a trap", { skip }, () => {
  // Interface 0.10 (boundedSweep). Review of #322: GFF3 native directives
  // of invalid UTF-8 (decoded at 3 bytes a byte) and ASCII, quoted in
  // warnings, which trapped from about 0.2 to 1 MiB free; GFA, sniffed
  // (`auto`) and validate streams; and fh_verify_bytes and
  // fh_convert_bytes, the bounded streams fed the input held whole in
  // 64 KiB pieces.
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const plain = Buffer.concat([file, fastaBody(2 * 2 ** 20)]);
  const gfa = corpus("valid/gfa-lf.fhr.gfa");
  const gff3 = directiveGff3();
  const gff3Ascii = directiveGff3(0x61);
  const failing = failingList("fasta");
  const verify = (op, container) => (e, d) => e.verify(d, { op, container });
  const convert = (from, to) => (e, d) => e.convert(d, { from, to });
  boundedSweep([
    ["verify stream, GFF3 directives of 0xFF, one chunk", gff3, { op: "verify", container: "gff3" }, 2 ** 26, { kind: "verify" }],
    ["verify stream, GFF3 directives of ASCII, 61-byte chunks", gff3Ascii, { op: "verify", container: "gff3" }, 61, { kind: "verify" }],
    ["convert stream, GFF3 directives of 0xFF, one chunk", gff3, { from: "gff3", to: "metadata-yaml" }, 2 ** 26, { kind: "convert" }],
    ["verify, GFF3 directives of 0xFF, gzip", gzipSync(gff3), { call: verify("verify", "gff3") }, 0, { kind: "whole" }],
    ["verify stream, GFA", gfa, { op: "verify", container: "gfa" }, 7, { kind: "verify" }],
    ["convert stream, GFA", gfa, { from: "gfa", to: "fasta" }, 65536, { kind: "convert" }],
    ["verify stream, auto, plain", plain, { op: "verify", container: "auto" }, 65536, { kind: "verify" }],
    ["verify stream, auto, GFF3 gzip", gzipSync(gff3Ascii), { op: "verify", container: "auto" }, 5, { kind: "verify" }],
    ["validate stream, plain", plain, { op: "validate", container: "fasta" }, 65536, { kind: "verify" }],
    ["validate stream, a record failing its schema item by item", failing, { op: "validate", container: "fasta" }, 4096, { kind: "verify", fine: 2 ** 18, repeat: 3 }],
    ["verify, plain", plain, { call: verify("verify", "fasta") }, 0, { kind: "whole" }],
    ["verify, gzip", gzipSync(plain), { call: verify("verify", "fasta") }, 0, { kind: "whole" }],
    ["validate, a 900 KB header line", utf8(`;~x-k: ${"v".repeat(900_000)}\n>s\nACGT\n`), { call: verify("validate", "fasta") }, 0, { kind: "whole" }],
    ["convert, plain", plain, { call: convert("fasta", "metadata-json") }, 0, { kind: "whole" }],
    ["convert, large metadata", extensionMetadata(2000, 100), { call: convert("metadata-yaml", "gff3") }, 0, { kind: "whole" }],
    ["convert, a record failing its schema item by item, to GFF3", failing, { call: convert("fasta", "gff3") }, 0, { kind: "whole", fine: 2 ** 18, repeat: 3 }],
  ]);
});

sweep("memory-9")("a YAML flow collection of 150,001 items read whole and in chunks: FH_E_RANGE or the result, never a trap (Tools#336)", { skip }, () => {
  // Interface 0.10 (boundedSweep). The YAML reader checks an outermost
  // flow collection against PyYAML's reading whole before its first node
  // is read: tokens, events, the scalars' text and the text as chars, all
  // growing with every item, past `yaml_nodes` (these records are rejected
  // at the node limit) and past the read's room, which is charged by nodes
  // up to that limit. In Wasm those tables now grow fallibly (running out
  // is the call's FH_E_RANGE). Main trapped with "memory allocation of
  // 4194304 bytes failed" (and 2, 8 and 16 MiB) from about 16 MiB free:
  // validate, verify, convert and the streams (combine: memory-1).
  const verify = (op, container) => (e, d) => e.verify(d, { op, container });
  const convert = (from, to) => (e, d) => e.convert(d, { from, to });
  const steps = { fine: 2 ** 16 };
  const integers = flowRecord("a flow list of 150,001 integers");
  boundedSweep([
    ["validate, a flow list of 150,001 integers", integers, { call: verify("validate", "metadata-yaml") }, 0, { kind: "whole", ...steps }],
    ["validate, a flow list of 150,001 decimals", flowRecord("a flow list of 150,001 decimals"), { call: verify("validate", "metadata-yaml") }, 0, { kind: "whole", ...steps }],
    ["verify, a FASTA header of a flow list of 150,001 integers", flowRecord("a flow list of 150,001 integers", "fasta"), { call: verify("verify", "fasta") }, 0, { kind: "whole", ...steps }],
    ["convert, a flow list of 150,001 integers, to FASTA", integers, { call: convert("metadata-yaml", "fasta") }, 0, { kind: "whole", ...steps }],
    ["convert, a flow list of 150,001 one-item lists, to GFF3", flowRecord("a flow list of 150,001 one-item lists"), { call: convert("metadata-yaml", "gff3") }, 0, { kind: "whole", ...steps }],
    ["validate stream, a flow mapping of 150,001 keys", flowRecord("a flow mapping of 150,001 keys"), { op: "validate", container: "metadata-yaml" }, 65536, { kind: "verify", ...steps }],
    ["verify stream, a FASTA header of a flow list of 150,001 quoted strings", flowRecord("a flow list of 150,001 quoted strings", "fasta"), { op: "verify", container: "fasta" }, 65536, { kind: "verify", ...steps }],
    ["convert stream, a flow list of 150,001 single-pair mappings", flowRecord("a flow list of 150,001 single-pair mappings"), { from: "metadata-yaml", to: "metadata-json" }, 65536, { kind: "convert", ...steps }],
    // Review of #339: scalars over 4 KiB beside items enough to take most
    // of memory (their text built fallibly within the budget, not at all
    // past it).
    ["validate, long strings before 177,000 empty lists", flowRecord("long strings before 177,000 empty lists"), { call: verify("validate", "metadata-yaml") }, 0, { kind: "whole", ...steps }],
    ["verify stream, a FASTA header of long strings after 177,000 empty lists", flowRecord("long strings after 177,000 empty lists", "fasta"), { op: "verify", container: "fasta" }, 65536, { kind: "verify", ...steps }],
  ]);
});

test("a chunked convert of a sequence past the 4 GiB address space, in bounded memory (FH_WASM_LONG=1)", { skip: skip || process.env.FH_WASM_LONG !== "1" }, () => {
  // Not run in CI: 4.5 GiB of FASTA after a header, generated 1 MiB at a
  // time and never held, converted to YAML (and its report by a verify
  // stream, plain and gzip): linear memory stays under 16 MiB.
  const CHUNK = 2 ** 20;
  const body = new Uint8Array(CHUNK);
  const line = utf8("ACGTACGTTAacgtGGCCAATT".repeat(4).slice(0, 80) + "\n");
  for (let i = 0; i < CHUNK; i += 81) body.set(line.subarray(0, Math.min(81, CHUNK - i)), i);
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const head = file.subarray(0, file.indexOf(">".charCodeAt(0)));
  const first = Buffer.concat([head, utf8(">chr1 big\n")]);
  const n = Math.round((4.5 * 2 ** 30) / CHUNK);
  const want = load().engine().convert(file, { from: "fasta", to: "metadata-yaml" });
  for (const gz of [false, true]) {
    const core = load();
    const engine = core.engine();
    const started = Date.now();
    const s = engine.convertStream({ from: "fasta", to: "metadata-yaml" });
    const v = engine.stream({ op: "verify", container: "fasta" });
    const feed = (b) => {
      assert.equal(s.feed(b), "need-more");
      assert.equal(v.feed(b), "need-more");
    };
    if (gz) {
      // One gzip member per MiB (the body compresses well).
      const zfirst = gzipSync(first);
      const zbody = gzipSync(body);
      feed(zfirst);
      for (let i = 0; i < n; i++) feed(zbody);
    } else {
      feed(first);
      for (let i = 0; i < n; i++) feed(body);
    }
    const r = s.finish();
    const report = v.finish();
    s.free();
    v.free();
    const seconds = (Date.now() - started) / 1000;
    assert.equal(r.status, "written");
    assert.deepEqual(r.output, want.output);
    assert.equal(report.outcome, "invalid", "the body changed, so the checksum is stale");
    assert.ok(core.memoryBytes <= 16 * 2 ** 20, `linear memory ${core.memoryBytes}`);
    console.log(`4.5 GiB chunked convert and verify${gz ? " (gzip)" : ""}: ${seconds} s, linear memory ${core.memoryBytes} bytes`);
  }
});

// ------------------------------------------------- the gzip decoder's memory (Tools#310)

// Every call and stream that decodes gzip, on a small gzip FASTA (`fht`
// target and parent for the parent links). `inputs`: what the host holds in
// the module for the call (its copies of the inputs); `make` runs before
// memory is taken (a stream's creation); `call` returns what to compare.
function gzipDecoderCalls() {
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const gz = new Uint8Array(gzipSync(file));
  const parent = new Uint8Array(gzipSync(devParent("parent-genome.fhr.fasta")));
  const target = fht("invalid/fht-v070-fasta-parent-mismatched.fht.fasta");
  const fed = (feed, finish) => (s) => [feed(s), finish(s)];
  const stream = fed((s) => s.feed(gz), (s) => s.finish());
  // The FHGFF3 header report (review of #329: it reserves no working room,
  // and a gzip target trapped at its decoder on main): a gzip target whose
  // header is misplaced (its read, then the check for a later gzip fault),
  // and a plain target with a gzip genome whose framing fails (the genome's
  // read, then the same check over it).
  const annotation = example("fhgff3/annotation.fhgff3.gff3");
  const misplaced = new Uint8Array(gzipSync(Buffer.concat([annotation, Buffer.from("#~funding: added after the features\n")])));
  const badGenome = new Uint8Array(gzipSync(Buffer.concat([example("fhgff3/genome.fhr.fasta"), Buffer.from(";~funding: added after the sequence data\n")])));
  const genome = { label: "genome.fhr.fasta.gz", bytes: badGenome, container: "fasta" };
  return [
    ["strip", gz.length, null, (e) => e.strip(gz)],
    ["verify", gz.length, null, (e) => e.verify(gz)],
    ["validate", gz.length, null, (e) => e.validate(gz)],
    ["seqcol", gz.length, null, (e) => e.seqcol(gz)],
    ["vitalStats", gz.length, null, (e) => e.vitalStats(gz)],
    ["combine", file.length + gz.length, null, (e) => e.combine(file, gz, COMBINE)],
    ["convert", gz.length, null, (e) => e.convert(gz, { from: "fasta", to: "metadata-yaml" })],
    ["parent links", target.length + parent.length + 16, null, (e) => e.verifyParentLinks(target, [{ label: "g", data: parent }])],
    ["verify stream", gz.length, (e) => e.stream(), stream],
    ["validate stream", gz.length, (e) => e.stream({ op: "validate" }), stream],
    ["strip stream", gz.length, (e) => e.stripStream(), stream],
    ["seqcol stream", gz.length, (e) => e.seqcolStream(), stream],
    ["vitalStats stream", gz.length, (e) => e.vitalStatsStream(), stream],
    ["convert stream", gz.length, (e) => e.convertStream({ from: "fasta", to: "metadata-yaml" }), stream],
    ["combine stream", gz.length, (e) => e.combineStream(file, COMBINE), fed((s) => [s.hash(gz), s.endHash(), s.write(gz)], (s) => s.finish())],
    ["header report", 16 + misplaced.length, null, (e) => e.headerReport("a.gff3.gz", misplaced)],
    ["header report genome", 16 + annotation.length + 32 + badGenome.length, null, (e) => e.headerReport("a.gff3", annotation, genome)],
  ].map(([what, inputs, make, call]) => ({ what, inputs, make: make ?? (() => null), call: (e, s) => call(s ?? e, e) }));
}

// A result as text, its binary parts by digest.
function canon(value) {
  return JSON.stringify(value, (_, v) => (v instanceof Uint8Array ? createHash("sha256").update(v).digest("hex") : v));
}

// One run of `c` with all of the module's memory taken but its inputs and
// `free` bytes: "result" (asserted equal to `want`) or "range"; never a
// trap, and the instance stays usable. A range failure's message is counted
// in `messages` when given.
function gzipDecoderRun(module_, c, free, want, messages) {
  const core = sweepCore(module_);
  const engine = core.engine();
  const state = c.make(engine);
  const held = leaveOnly(core, c.inputs + free);
  let kind;
  try {
    const got = canon(c.call(engine, state));
    assert.equal(got, want, `${c.what}, ${free} bytes free: the result differs`);
    kind = "result";
  } catch (e) {
    assert.equal(core.poisoned, false, `${c.what}, ${free} bytes free: trapped (${e.message})`);
    assert.ok(e instanceof FhError && e.code === 4, `${c.what}, ${free} bytes free: ${e.code} ${e.message}`);
    if (messages) messages.set(e.message, (messages.get(e.message) ?? 0) + 1);
    kind = "range";
  }
  for (const [p, n] of held) core.rawVoid("fh_free", p, n);
  assert.equal(canon(c.call(engine, c.make(engine))), want, `${c.what}, ${free} bytes free: unusable after`);
  return kind;
}

// Tools#310: zlib-rs's inflater constructor asserts that its allocation
// succeeds, so making a gzip decoder with memory nearly full trapped
// (`FH_E_INTERNAL`, the instance poisoned): measured, the chunked SeqCol's
// first gzip feed trapped with 0 to 110 KiB free. The decoder's buffer is
// now fallible and the inflater's block is reserved, then handed to it by
// the module's allocator. Every call and stream that decodes gzip, with all
// but its inputs and `free` bytes of memory taken: 0 to 256 KiB in 1 KiB
// steps, 256-byte steps across the call's own edge (the least free memory
// that gives its result), and for the chunked SeqCol (no working room
// before the decoder) 64-byte steps from 40 to 120 KiB: FH_E_RANGE or the
// result, never a trap, and the instance usable after.
function gzipDecoderSweep(which) {
  const module_ = sweepModule();
  const calls = gzipDecoderCalls().filter((_, i) => i % 2 === which);
  for (const c of calls) {
    const want = (() => {
      const core = sweepCore(module_);
      const engine = core.engine();
      return canon(c.call(engine, c.make(engine)));
    })();
    const seen = { result: 0, range: 0 };
    const messages = new Map();
    const run = (free) => {
      seen[gzipDecoderRun(module_, c, free, want, messages)] += 1;
    };
    for (let free = 0; free <= 256 << 10; free += 1024) run(free);
    // The edge: the least free memory (to 1 KiB) that gives the result.
    let lo = 0;
    let hi = 16 << 20;
    assert.equal(gzipDecoderRun(module_, c, hi, want), "result", `${c.what}: 16 MiB free`);
    while (hi - lo > 1024) {
      const mid = Math.floor((lo + hi) / 2048) * 1024;
      if (gzipDecoderRun(module_, c, mid, want) === "result") hi = mid;
      else lo = mid;
    }
    for (let free = Math.max(0, hi - (8 << 10)); free <= hi + (4 << 10); free += 256) run(free);
    if (c.what === "seqcol stream") {
      for (let free = 40 << 10; free <= 120 << 10; free += 64) run(free);
      // Review of #329: the chunked SeqCol names what ran out; below its
      // edge that is the gzip decoder. (Just past it the strip stage's
      // buffers may lack their small room: "(the strip stage's buffers)".)
      const decoder = "memory ran out reading the input in chunks (the gzip decoder); use a host with more memory";
      assert.ok(messages.get(decoder) > 0, `seqcol stream: ${JSON.stringify([...messages])}`);
    }
    assert.ok(seen.range > 0 && seen.result > 0, `${c.what}: ${JSON.stringify(seen)}`);
    console.log(`gzip decoder sweep, ${c.what}: edge ${hi} bytes free, ${JSON.stringify(seen)}`);
  }
}

sweep("memory-7")("a gzip decoder made with memory nearly full is FH_E_RANGE, never a trap (Tools#310), part 1", { skip }, () => gzipDecoderSweep(0));
sweep("memory-8")("a gzip decoder made with memory nearly full is FH_E_RANGE, never a trap (Tools#310), part 2", { skip }, () => gzipDecoderSweep(1));

test("the inflater's allocation is the block the engine reserved (Tools#310)", { skip: !FAULT }, () => {
  // The fault-injection build's `fh_test_inflater`: 1 when the layout
  // zlib-rs asks for is `gzip::INFLATER_BYTES`/`INFLATER_ALIGN`, so the
  // allocator hands the reserved block over and the request cannot fail.
  const core = FhCore.fromModule(new WebAssembly.Module(readFileSync(FAULT)));
  assert.equal(core.rawNumber("fh_test_inflater"), 1);
  assert.equal(core.poisoned, false);
});

// ------------------------------------------------------- migrate (0.12)

// A migratable FHR FASTA of about `size` bytes: the corpus record combined
// with a one-record body of pseudo-random bases (so that its gzip is about
// a quarter of its size, and a pass over it takes many calls), its
// checksum stamped by combine.
function migratable(engine, size) {
  const body = fastaBody(size);
  let x = 12345;
  for (let i = 3; i < size - 1; i++) {
    if (body[i] === 0x0a) continue;
    x = (Math.imul(x, 1103515245) + 12345) >>> 0;
    body[i] = 0x41 + [0, 2, 6, 19][x >>> 30];
  }
  return engine.combine(corpus("valid/fasta-lf.fhr.fasta"), body, COMBINE).output;
}

// Migrate `data` through a migrate stream, pass 1 in `hashSizes` chunks,
// pass 2 in `writeSizes` (the same bytes unless `second`): the document
// and every output byte, concatenated.
function migrateChunked(engine, data, opts, hashSizes, writeSizes, second = data) {
  const s = engine.migrateStream(opts);
  try {
    for (const chunk of cutInto(data, hashSizes)) assert.equal(s.hash(chunk), "need-more");
    const parts = [];
    if (s.endHash() === "write") {
      for (const chunk of cutInto(second, writeSizes)) parts.push(...s.pieces(chunk));
    }
    const r = s.finish();
    if (r.output !== null) parts.push(r.output);
    return { r, output: new Uint8Array(Buffer.concat(parts)) };
  } finally {
    s.free();
  }
}

test("migrate: the whole input, a check, needs-input, a usage error with its document (interface 0.12)", { skip }, () => {
  const core = load();
  const engine = core.engine();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const r = engine.migrate(file, { container: "fasta" });
  assert.equal(r.status, "migrated");
  assert.equal(r.target.release, "v1.0.0");
  assert.equal(typeof r.json, "string");
  assert.equal(r.output_bytes, r.output.length);
  // The output migrates no further, and verifies.
  const again = engine.migrate(r.output);
  assert.equal(again.status, "unchanged");
  assert.equal(again.output, null);
  // A check decides the same status, without output.
  const check = engine.migrate(file, { check: true });
  assert.equal(check.status, "migrated");
  assert.equal(check.output, null);
  // Options as values and as JSON text give the same document.
  const edits = [{ op: "set", path: "/genome", value: "Edited" }];
  assert.equal(engine.migrate(file, { edits }).json, engine.migrate(file, { edits: JSON.stringify(edits) }).json);
  assert.equal(engine.migrate(file, { label: "g.fhr.fa" }).ledger_entry.file, "g.fhr.fa");
  const needs = engine.migrate(file, { edits: [{ op: "remove", path: "/taxon/uri" }] });
  assert.equal(needs.status, "needs-input");
  assert.equal(needs.output, null);
  assert.ok(needs.needs.length > 0);
  // A usage error: FhError 3, its code the reason, the M9.2 document.
  assert.throws(
    () => engine.migrate(file, { edits: [{ op: "remove", path: "/nope" }] }),
    (e) => e instanceof FhError && e.code === 3 && e.reason === "pointer-not-found" && e.document.status === "usage-error" && e.document.error.code === "pointer-not-found",
  );
  for (const opts of [{ nope: 1 }, { check: "yes" }, { label: 5 }, { operations: "{" }, { operations: "[] , 1" }, null, 5]) {
    assert.throws(() => engine.migrate(file, opts), (e) => e instanceof FhError && e.code === 3, JSON.stringify(opts));
  }
  assert.throws(() => engine.migrate(file, { container: 42 }), (e) => e instanceof FhError && e.code === 3 && e.reason === "bad-options");
  assert.equal(core.poisoned, false);
  engine.free();
});

test("migrateStream and migrateChunks give migrate's document and output however the passes are split (interface 0.12)", { skip }, async () => {
  const core = load();
  const engine = core.engine();
  const file = migratable(engine, 3 * 2 ** 20);
  const reference = engine.migrate(file);
  assert.equal(reference.status, "migrated");
  for (const data of [file, gzipSync(file), gzipMembers(file, 65280)]) {
    const whole = engine.migrate(data);
    assert.equal(whole.status, "migrated");
    assert.deepEqual(whole.output, reference.output);
    for (const [hashSizes, writeSizes] of [[1 << 20, 1 << 20], [4093, 65536], [65536, [1, 1, 7, 2 ** 22]]]) {
      const { r, output } = migrateChunked(engine, data, {}, hashSizes, writeSizes);
      assert.equal(r.json, whole.json);
      assert.deepEqual(output, reference.output);
    }
    const pieces = [];
    const viaChunks = await engine.migrateChunks(() => cutInto(data, 65536), (piece) => pieces.push(piece));
    assert.equal(viaChunks.json, whole.json);
    assert.equal(viaChunks.output, undefined);
    assert.deepEqual(new Uint8Array(Buffer.concat(pieces)), reference.output);
  }
  // A status decided in pass 1 ends it: "done", finish returns the document.
  const s = engine.migrateStream({ check: true });
  s.hash(file);
  assert.equal(s.endHash(), "done");
  assert.equal(s.done, true);
  assert.equal(s.finish().json, engine.migrate(file, { check: true }).json);
  s.free();
  s.free();
  // A call out of order finishes the stream, as any call failure does.
  const u = engine.migrateStream({ check: true });
  u.hash(file);
  u.endHash();
  assert.throws(() => u.write(file), (e) => e instanceof FhError && e.code === 5 && /no second pass/.test(e.message));
  assert.throws(() => u.finish(), (e) => e instanceof FhError && e.code === 5);
  u.free();
  // A second pass that differs is refused (MIGRATE.input-changed).
  const changed = file.slice();
  changed[changed.length - 2] = changed[changed.length - 2] === 0x41 ? 0x43 : 0x41;
  const { r } = migrateChunked(engine, file, {}, 65536, 65536, changed);
  assert.equal(r.status, "refused");
  assert.equal(r.output, null);
  assert.ok(r.json.includes("MIGRATE.input-changed"), r.json);
  // Calls out of order are FhError 5; a chunk that is not bytes FhError 3.
  const t = engine.migrateStream();
  assert.throws(() => t.hash("ACGT"), (e) => e instanceof FhError && e.code === 3);
  t.hash(file);
  assert.equal(t.endHash(), "write");
  assert.equal(t.outputBytes, reference.output_bytes);
  assert.throws(() => t.hash(file), (e) => e instanceof FhError && e.code === 5 && /first pass is over/.test(e.message));
  assert.throws(() => t.write(file), (e) => e instanceof FhError && e.code === 5 && /finished/.test(e.message));
  t.free();
  const w = engine.migrateStream();
  assert.throws(() => w.write(file), (e) => e instanceof FhError && e.code === 5 && /first pass is not over/.test(e.message));
  w.free();
  assert.throws(() => t.finish(), (e) => e instanceof FhError && e.code === 2);
  await assert.rejects(engine.migrateChunks(() => "ACGT", () => {}), (e) => e instanceof FhError && e.code === 3);
  assert.equal(core.poisoned, false);
  engine.free();
});

test("ledgerMerge: an entry into a ledger, conflicts and bad ledgers (interface 0.12)", { skip }, () => {
  const engine = load().engine();
  const r = engine.migrate(corpus("valid/fasta-lf.fhr.fasta"), { label: "genome.fhr.fa" });
  const ledger = engine.ledgerMerge(null, r.ledger_entry);
  const doc = JSON.parse(ledger);
  assert.equal(doc.ledger_version, "1.0");
  assert.deepEqual(doc.entries, [r.ledger_entry]);
  // The same entry again is no change; as JSON text, the same.
  assert.equal(engine.ledgerMerge(ledger, r.ledger_entry), ledger);
  assert.equal(engine.ledgerMerge(utf8(ledger), JSON.stringify(r.ledger_entry)), ledger);
  assert.equal(engine.ledgerMerge(ledger, null), ledger);
  const conflict = { ...r.ledger_entry, new: `${"B".repeat(42)}A=` };
  assert.throws(() => engine.ledgerMerge(ledger, conflict), (e) => e instanceof FhError && e.code === 3 && e.reason === "ledger-conflict" && e.document !== null);
  assert.throws(() => engine.ledgerMerge("{", null), (e) => e instanceof FhError && e.code === 3 && e.reason === "bad-ledger");
  // Unknown, missing and (read by the engine's bounded reader) duplicate
  // keys, and an entry that is not an object, are bad-options.
  const text = JSON.stringify(r.ledger_entry);
  const duplicate = `${text.slice(0, -1)},"old":${JSON.stringify(r.ledger_entry.old)}}`;
  // A number that is not finite was once read as null (spec 021 PR-08).
  const notFinite = ["NaN", "Infinity", "-Infinity", "1e999"].map((n) => `{"file":${n},"header_type":"FHR","old":${JSON.stringify(r.ledger_entry.old)},"new":${JSON.stringify(r.ledger_entry.new)}}`);
  for (const entry of [{ ...r.ledger_entry, extra: 1 }, { file: "x" }, "[]", duplicate, ...notFinite]) {
    assert.throws(() => engine.ledgerMerge(ledger, entry), (e) => e instanceof FhError && e.code === 3 && e.reason === "bad-options", JSON.stringify(entry));
  }
  // A value that is not bytes, text or an object is the host's type error.
  assert.throws(() => engine.ledgerMerge(ledger, 5), (e) => e instanceof FhError && e.code === 3);
});

sweep("memory-10")("a chunked migrate across the point where memory runs out: FH_E_RANGE or its result, never a trap", { skip }, () => {
  // As the chunked combine's sweep: free memory beside the engine (and a
  // migrate stream made before) swept upward in `coarse` steps (1 MiB)
  // until the chunked migrate gives its result, then in `fine` steps
  // (16 KiB) from one coarse step and BAND below that point to 256 KiB past
  // it: every step is FH_E_RANGE (from whichever call ran out: making the
  // stream, pass 1, its end, pass 2 or the finish) or `migrate`'s document
  // and output byte for byte, never a trap; past the first result plus
  // BAND, always the result. Each hash and write call reserves its working
  // room (STREAM_ROOM) first; pass 1 of a gzip input holds two decoders and
  // the restamp at once. A call that runs out finishes only its stream, the
  // stream made before is unharmed and the instance stays usable. No exact
  // edge: making the stream reads no record, but pass 1 does, and the heap
  // it leaves follows the CSPRNG-seeded hashing (Tools#371).
  const module_ = sweepModule();
  const small = corpus("valid/fasta-lf.fhr.fasta");
  const file = migratable(load().engine(), 2 * 2 ** 20);
  const cases = [
    ["plain", file, 65536, 65536],
    ["gzip (two decoders and the restamp in pass 1)", gzipSync(file, { level: 9 }), 65536, 65536],
    ["gzip members, pass 2 growing", gzipMembers(file, 65280), 4096, [...Array(16).fill(4096), 2 ** 20]],
  ];
  const ranOut = new Set();
  // Where the module itself ran out in pass 1 (not the host's copy): the
  // free memory of each such step.
  const hashEdges = [];
  for (const [what, data, hashSizes, writeSizes, { coarse: up = 2 ** 20, fine = 2 ** 14, past = 2 ** 18 } = {}] of cases) {
    const reference = load().engine().migrate(data);
    assert.equal(reference.status, "migrated", what);
    const started = Date.now();
    let attempts = 0;
    const attempt = (free) => {
      attempts += 1;
      const core = sweepCore(module_);
      const engine = core.engine();
      const before = engine.migrateStream();
      const held = holdAllBut(core, free);
      let phase = "new";
      let calls = 0;
      const enter = (p) => {
        calls = p === phase ? calls + 1 : 0;
        phase = p;
      };
      let s = null;
      let r;
      const parts = [];
      try {
        s = engine.migrateStream();
        for (const chunk of cutInto(data, hashSizes)) {
          enter("hash");
          s.hash(chunk);
        }
        enter("endHash");
        if (s.endHash() === "write") {
          for (const chunk of cutInto(data, writeSizes)) {
            enter("write");
            for (const piece of s.pieces(chunk)) parts.push(piece);
          }
        }
        enter("finish");
        r = s.finish();
        if (r.output !== null) parts.push(r.output);
      } catch (e) {
        assert.ok(e instanceof FhError && e.code === 4, `${what}, ${free} free (${phase}): ${e.code} ${e.message}`);
        assert.match(e.message, /memory ran out|cannot allocate|does not fit/, what);
        if (/cannot allocate/.test(e.message)) {
          ranOut.add(`${phase} (the host's copy)`);
        } else {
          ranOut.add(calls > 0 ? `${phase} after ${phase}` : phase);
          if (phase === "hash") hashEdges.push(free);
          if (s !== null) {
            assert.throws(() => s.finish(), (x) => x instanceof FhError && x.code === 5, what);
            assert.throws(() => s.write(utf8("A")), (x) => x instanceof FhError && x.code === 5, what);
          }
        }
      } finally {
        s?.free();
      }
      assert.equal(core.poisoned, false, `${what}, ${free} bytes free`);
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      // The stream made before, and the instance, still work.
      before.hash(small);
      assert.equal(before.endHash(), "write", what);
      before.write(small);
      assert.equal(before.finish().status, "migrated", what);
      before.free();
      assert.equal(engine.verify(small).outcome, "valid", what);
      if (r === undefined) return "range";
      assert.equal(r.json, reference.json, `${what}, ${free} bytes free`);
      assert.deepEqual(new Uint8Array(Buffer.concat(parts)), reference.output, `${what}, ${free} bytes free`);
      return "result";
    };
    let coarse = Infinity;
    for (let free = 0; coarse === Infinity; free += up) {
      if (attempt(free) === "result") coarse = free;
    }
    let fits = Infinity;
    let range = 0;
    // From 0 for a fit within 4 MiB (as `boundedSweep`): the first gzip
    // `hash`, with two decoders and the restamp, runs out between about 32
    // and 350 KiB free (review of P12, M3), far below the first result.
    const from = coarse <= 2 ** 22 ? 0 : Math.max(0, coarse - up - BAND);
    for (let free = from; free <= coarse + past; free += fine) {
      if (attempt(free) === "result") {
        fits = Math.min(fits, free);
      } else {
        assert.ok(fits === Infinity || free <= fits + BAND, `${what}: FH_E_RANGE with ${free} bytes free, its result from ${fits}`);
        range += 1;
      }
    }
    assert.ok(fits <= coarse + BAND && range > 0, `${what}: fits ${fits}, coarse ${coarse}, range ${range}`);
    console.log(`migrate stream ${what} (${data.length} bytes): its result from ${fits} bytes free beside the engine; ran out in ${[...ranOut].join(", ")} (${attempts} steps, ${(Date.now() - started) / 1000} s)`);
  }
  // The module itself ran out in both passes (not only the host's copy of
  // a chunk), each call's working room reserved before it starts.
  assert.ok([...ranOut].some((p) => /^hash( after hash)?$/.test(p)), [...ranOut].join(", "));
  // ... genuinely: inside the first hash call, with memory to spare beyond
  // the coarse step at 0.
  assert.ok(hashEdges.some((free) => free > 0), `ran out in hash at ${hashEdges.join(", ")} bytes free`);
  assert.ok([...ranOut].some((p) => /^write( after write)?$/.test(p)), [...ranOut].join(", "));
});

// The inputs of the migrate calls that the caller controls (M12, review
// of P12, H1): a label, operations, a ledger option, a pointer, a ledger
// and an entry of MiBs. Each is read, held and copied only after room
// for it is reserved, so every step of free memory, from 0 up to past the
// first result, is FH_E_RANGE or that result byte for byte (or the same
// usage error), never a trap. Coarse steps of `up` from 0 to the first
// result (so no trap hides below it), then `fine` steps from one coarse
// step and BAND below it to `past` beyond it; past the first result plus
// BAND, always the result.
sweep("memory-11")("migrate's options, ledgers and entries across the point where memory runs out: FH_E_RANGE or the result, never a trap", { skip }, () => {
  const module_ = sweepModule();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const MiB = 2 ** 20;
  const b64 = (s) => createHash("sha256").update(s).digest("base64");
  const ledgerOf = (n, tag = "") => {
    const entries = [];
    for (let i = 0; i < n; i++) entries.push({ file: `f${i}.fa`, header_type: "FHR", old: b64(`o${tag}${i}`), new: b64(`n${tag}${i}`) });
    return JSON.stringify({ ledger_version: "1.0", entries });
  };
  // Review of P12, round 2 (M1): a ledger's source name is held once per
  // ledger, not once per entry (it trapped: entries × name length).
  const manyLedgers = Array.from({ length: 40 }, (_, k) => ({ source: `${"s".repeat(20000)}${k}.json`, document: ledgerOf(200, `L${k}-`) }));
  const streamed = (opts) => (e) => {
    const s = e.migrateStream(opts);
    try {
      s.hash(file);
      const parts = [];
      if (s.endHash() === "write") parts.push(s.write(file));
      const r = s.finish();
      if (r.output !== null) parts.push(r.output);
      return { json: r.json, output: Buffer.concat(parts) };
    } finally {
      s.free();
    }
  };
  const whole = (opts) => (e) => {
    const r = e.migrate(file, opts);
    return { json: r.json, output: r.output };
  };
  const cases = [
    ["fh_migrate_bytes, a 1 MiB label", whole({ label: "x".repeat(MiB) })],
    ["fh_migrate_bytes, an operation adding 1 MiB", whole({ operations: [{ op: "add", path: "/x", value: "a".repeat(MiB - 100) }] })],
    ["fh_migrate_bytes, an operation adding 15,000 items", whole({ operations: [{ op: "add", path: "/x", value: Array(15000).fill(0) }] })],
    ["fh_migrate_bytes, a usage error at a 1 MiB pointer", whole({ edits: [{ op: "remove", path: `/${"a".repeat(MiB)}` }] })],
    ["fh_migrate_stream_new, a 1 MiB label", streamed({ label: "x".repeat(MiB) })],
    ["fh_migrate_stream_new, a ledger option of 7,000 entries", streamed({ ledger: [{ source: "l.json", document: ledgerOf(7000) }] })],
    ["fh_migrate_bytes, a ledger of 3,000 entries named by 4,000 bytes", whole({ ledger: [{ source: "s".repeat(4000), document: ledgerOf(3000) }] }), { fine: 2 ** 18, from: 0 }],
    ["fh_migrate_stream_new, 40 ledgers of 200 entries, each named by 20,000 bytes", streamed({ ledger: manyLedgers }), { fine: 2 ** 18 }],
    ["fh_migrate_ledger_merge, a ledger of 7,000 entries", (e) => ({ json: e.ledgerMerge(ledgerOf(7000), null) })],
    ["fh_migrate_ledger_merge, an entry with a 2 MiB file", (e) => ({ json: e.ledgerMerge(null, { file: "f".repeat(2 * MiB), header_type: "FHR", old: b64("a"), new: b64("b") }) })],
    // Spec 021 PR-08: a pointer of many short tokens takes many times its
    // text (a token's slot is 12 bytes in a growing vector); its room once
    // counted the text alone.
    ["fh_migrate_bytes, an operation's path of 200,000 slashes", whole({ operations: [{ op: "remove", path: "/".repeat(200000) }] }), { fine: 2 ** 18 }],
    ["fh_migrate_stream_new, an edit's path of 500,000 /a", streamed({ edits: [{ op: "remove", path: "/a".repeat(500000) }] }), { fine: 2 ** 19 }],
    ["fh_migrate_ledger_merge, 2 MiB of [0,0,...] as the entry", (e) => ({ json: e.ledgerMerge(null, `[${"0,".repeat(MiB - 1)}0]`) })],
  ];
  for (const [what, call, { up = 2 ** 20, fine = 2 ** 16, past = 2 ** 20, from: start } = {}] of cases) {
    const outcome = (e) => {
      try {
        return call(e);
      } catch (x) {
        if (x instanceof FhError && x.code !== 4 && x.code !== 9) return { error: x.code, reason: x.reason };
        throw x;
      }
    };
    const reference = outcome(load().engine());
    const started = Date.now();
    let attempts = 0;
    const attempt = (free) => {
      attempts += 1;
      const core = sweepCore(module_);
      const engine = core.engine();
      const held = holdAllBut(core, free);
      let r;
      try {
        r = outcome(engine);
      } catch (x) {
        assert.ok(x instanceof FhError && x.code === 4, `${what}, ${free} free: ${x.code} ${x.message.slice(0, 200)}`);
        // Running out is FH_E_RANGE with no reason (a usage error keeps its
        // reason, and its code 3, even when its document does not fit:
        // `outcome` compares those with the reference).
        assert.equal(x.reason, null, what);
      }
      assert.equal(core.poisoned, false, `${what}, ${free} bytes free`);
      for (const [p, n] of held) core.rawVoid("fh_free", p, n);
      assert.equal(engine.verify(file).outcome, "valid", what);
      if (r === undefined) return "range";
      assert.deepEqual(r, reference, `${what}, ${free} bytes free`);
      return "result";
    };
    let coarse = Infinity;
    for (let free = 0; coarse === Infinity; free += up) {
      if (attempt(free) === "result") coarse = free;
    }
    let fits = Infinity;
    let range = 0;
    // The fine pass: from 0 when the fit is within 4 MiB (review of P12,
    // round 2: every edge below the first result is visited, as the M3
    // pattern), or from a case's own `from`; else from one coarse step and
    // BAND below the coarse fit.
    const from = start ?? (coarse <= 2 ** 22 ? 0 : Math.max(0, coarse - up - BAND));
    for (let free = from; free <= coarse + past; free += fine) {
      if (attempt(free) === "result") {
        fits = Math.min(fits, free);
      } else {
        assert.ok(fits === Infinity || free <= fits + BAND, `${what}: FH_E_RANGE with ${free} bytes free, its result from ${fits}`);
        range += 1;
      }
    }
    assert.ok(fits <= coarse + BAND && range > 0, `${what}: fits ${fits}, coarse ${coarse}, range ${range}`);
    console.log(`${what}: its result from ${fits} bytes free beside the engine (${attempts} steps, ${(Date.now() - started) / 1000} s)`);
  }
});

// Review of P12, round 3: a migrate stream's later calls (`hash`,
// `endHash`, `write`, `finish`) copy the operations, edits and label and
// reserve room for them first, sized from the parsed options. A ledger
// document whose delimiters are written `\u002c` (`\u003a`, `\u007b`,
// `\u005b`) in the options text once cancelled that room (the room was
// the text's delimiters less the documents'), and `hash` trapped at 2.03
// to 3.11 MiB free. Memory is taken AFTER the stream is made (and, in the
// second phase, after pass 1's `hash`) with `leaveOnly`, which leaves
// exactly `free` bytes beside the chunk the host copies in (`holdAllBut`
// counts only memory not yet grown, so after the stream is made it would
// leave the heap's free blocks and test nothing). Every step is FH_E_RANGE
// or the reference, never a trap, and the instance stays usable.
sweep("memory-11")("a migrate stream's later calls across the point where memory runs out, held after the stream is made: FH_E_RANGE or the result, never a trap", { skip }, () => {
  const module_ = sweepModule();
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const b64 = (s) => createHash("sha256").update(s).digest("base64");
  // A ledger option as JSON text whose document has every delimiter escaped.
  const escapedLedger = (commas) => {
    const document = JSON.stringify({ ledger_version: "1.0", entries: [{ file: ",".repeat(commas), header_type: "FHR", old: b64("a"), new: b64("b") }] });
    const escaped = JSON.stringify(document).replace(/[,:{[]/g, (c) => `\\u00${c.charCodeAt(0).toString(16)}`);
    return `[{"source":"l.json","document":${escaped}}]`;
  };
  const object = Object.fromEntries(Array.from({ length: 9000 }, (_, i) => [`k${i}`, 0]));
  const cases = [
    ["19,000 items added, a ledger of 19,010 escaped commas", { operations: [{ op: "add", path: "/x", value: Array(19000).fill(0) }], ledger: escapedLedger(19010) }],
    ["a 9,000-key object added, a ledger of 18,010 escaped commas", { operations: [{ op: "add", path: "/x", value: object }], ledger: escapedLedger(18010) }],
    ["a 1 MiB label", { label: "x".repeat(2 ** 20) }],
    // Review of P12, round 4: a number keeps its source text, which a copy
    // of the value keeps too (`1.` and 900,000 zeros is 900 KB, its
    // canonical text `1.0`); the room once counted the canonical text and
    // `hash` trapped at 1.13 to 1.78 MiB free. As JSON text, so the
    // number reaches the engine as written.
    ["an operation adding 1. and 900,000 zeros", { operations: `[{"op":"add","path":"/x","value":1.${"0".repeat(900000)}}]` }],
    ["an operation adding 1e, 900,000 zeros and 1", { operations: `[{"op":"add","path":"/x","value":1e${"0".repeat(900000)}1}]` }],
    ["an edit setting 1. and 900,000 zeros", { edits: `[{"op":"set","path":"/x","value":1.${"0".repeat(900000)}}]` }],
  ];
  const run = (s, from) => {
    const parts = [];
    if (from === "new") s.hash(file);
    if (s.endHash() === "write") parts.push(s.write(file));
    const r = s.finish();
    if (r.output !== null) parts.push(r.output);
    return { json: r.json, output: Buffer.concat(parts) };
  };
  for (const [what, opts] of cases) {
    const reference = (() => {
      const s = load().engine().migrateStream(opts);
      try {
        return run(s, "new");
      } finally {
        s.free();
      }
    })();
    for (const from of ["new", "hash"]) {
      const started = Date.now();
      let fits = Infinity;
      let range = 0;
      // 128 KiB steps from 0 to 6 MiB (where the old traps were), then
      // 1 MiB steps to 1 MiB past the first result.
      for (let free = 0; free <= Math.max(fits + 2 ** 20, 6 * 2 ** 20); free += free < 6 * 2 ** 20 ? 2 ** 17 : 2 ** 20) {
        const core = sweepCore(module_);
        const engine = core.engine();
        const s = engine.migrateStream(opts);
        if (from === "hash") s.hash(file);
        const held = leaveOnly(core, file.length + free);
        const where = `${what}, held after ${from}, ${free} bytes free`;
        let r;
        try {
          r = run(s, from);
        } catch (x) {
          assert.ok(x instanceof FhError && x.code === 4, `${where}: ${x.code} ${x.message.slice(0, 200)}`);
        }
        assert.equal(core.poisoned, false, where);
        for (const [p, n] of held) core.rawVoid("fh_free", p, n);
        s.free();
        assert.equal(engine.verify(file).outcome, "valid", where);
        if (r === undefined) {
          assert.ok(fits === Infinity || free <= fits + BAND, `${where}: FH_E_RANGE past the first result ${fits}`);
          range += 1;
        } else {
          assert.deepEqual(r, reference, where);
          fits = Math.min(fits, free);
        }
      }
      assert.ok(fits !== Infinity && range > 0, `${what}, held after ${from}: fits ${fits}, range ${range}`);
      console.log(`${what}, held after ${from}: its result from ${fits} bytes free beside the chunk (${range} range steps, ${(Date.now() - started) / 1000} s)`);
    }
  }
});

// Spec 021 T010 (SC-003): the P12 review cases as room-oracle cases. Each
// runs on the room-oracle build with memory to spare; every room it
// reserves must cover what the call allocates (no overrun outside the
// baseline's bounds), and every crossing past a room is probed: none may
// trap when memory ends there. Each case reported an overrun with its P12
// fix reverted (the PR records it).
// A stream's header block, one line longer than a piece the gzip decoder
// gives, grows past any room: fallibly in every kind of stream (SeqCol's
// stripper grew it infallibly, a trap found with a larger probe budget).
test("a long header line in every chunked read under the room oracle", { skip: skip || !ORACLE }, () => {
  const text = `;~a: ${Array.from({ length: 1500 }, (_, i) => createHash("sha256").update(String(i)).digest("base64")).join("")}\n>s\nACGT\n`;
  const input = new Uint8Array(gzipSync(text));
  const kinds = {
    verify: (e) => e.stream({ container: "fasta" }),
    strip: (e) => e.stripStream({ container: "fasta" }),
    seqcol: (e) => e.seqcolStream(),
    "vital stats": (e) => e.vitalStatsStream(),
  };
  for (const [what, open] of Object.entries(kinds)) {
    const { traps } = probedOnTheOracle(`a long header line, ${what} in chunks`, (core) => {
      const engine = core.engine();
      return () => {
        const s = open(engine);
        try {
          s.feed(input);
          s.finish();
        } finally {
          s.free();
        }
      };
    });
    assert.deepEqual(traps, [], `${what}: crossings that trap when memory ends there`);
  }
});

test("the P12 review cases under the room oracle (spec 021 T010)", { skip: skip || !ORACLE }, () => {
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const MiB = 2 ** 20;
  const b64 = (s) => createHash("sha256").update(s).digest("base64");
  const ledgerOf = (n, tag = "") => {
    const entries = [];
    for (let i = 0; i < n; i++) entries.push({ file: `f${i}.fa`, header_type: "FHR", old: b64(`o${tag}${i}`), new: b64(`n${tag}${i}`) });
    return JSON.stringify({ ledger_version: "1.0", entries });
  };
  const escapedLedger = (commas) => {
    const document = JSON.stringify({ ledger_version: "1.0", entries: [{ file: ",".repeat(commas), header_type: "FHR", old: b64("a"), new: b64("b") }] });
    const escaped = JSON.stringify(document).replace(/[,:{[]/g, (c) => `\\u00${c.charCodeAt(0).toString(16)}`);
    return `[{"source":"l.json","document":${escaped}}]`;
  };
  const engine = load().engine();
  const migrated = engine.migrate(file).ledger_entry;
  const inputs = { fasta: file, gfa: corpus("valid/gfa-crlf.fhr.gfa") };
  for (const to of ["metadata-yaml", "metadata-json"]) inputs[to] = engine.convert(file, { from: "fasta", to }).output;
  const streamed = (opts, input = file) => (e) => {
    const s = e.migrateStream(opts);
    try {
      s.hash(input);
      if (s.endHash() === "write") s.write(input);
      s.finish();
    } finally {
      s.free();
    }
  };
  /** `call`, which must be a usage error (its document is measured too). */
  const refused = (call) => (e) => {
    try {
      call(e);
    } catch (x) {
      if (x instanceof FhError && x.code === 3) return;
      throw x; // Out of memory, when a crossing is refused.
    }
    assert.fail("not a usage error");
  };
  // A record whose contract takes extension fields.
  const quoting = load().engine();
  const extended = new TextDecoder().decode(engine.convert(corpus("valid/fasta-extension-fields.fhr.fasta"), { from: "fasta", to: "metadata-json" }).output).trimEnd();
  engine.free();
  const many = (n, count) => `[{"op":"add","path":"/x","value":[${Array(count).fill(n).join(",")}]}]`;
  const cases = [
    // Round 1: the ledger option's and the entry's room.
    ["round 1: a ledger option of 7,000 entries, streamed", streamed({ ledger: [{ source: "l.json", document: ledgerOf(7000) }] })],
    ["round 1: a ledger of 7,000 entries merged", (e) => e.ledgerMerge(ledgerOf(7000), null)],
    ["round 1: an entry with a 2 MiB file merged", (e) => e.ledgerMerge(null, { file: "f".repeat(2 * MiB), header_type: "FHR", old: b64("a"), new: b64("b") })],
    // Round 2: a long ledger source name over many entries.
    ["round 2: 40 ledgers of 200 entries, each named by 20,000 bytes", streamed({ ledger: Array.from({ length: 40 }, (_, k) => ({ source: `${"s".repeat(20000)}${k}.json`, document: ledgerOf(200, `L${k}-`) })) })],
    ["round 2: a ledger of 3,000 entries named by 4,000 bytes", (e) => e.migrate(file, { ledger: [{ source: "s".repeat(4000), document: ledgerOf(3000) }] })],
    // Round 3: escaped delimiters and the later calls' room.
    ["round 3: 19,000 items added, a ledger of 19,010 escaped commas", streamed({ operations: [{ op: "add", path: "/x", value: Array(19000).fill(0) }], ledger: escapedLedger(19010) })],
    // Round 4: a number whose source text is far longer than its canonical text.
    ["round 4: an operation adding 1. and 900,000 zeros", streamed({ operations: `[{"op":"add","path":"/x","value":1.${"0".repeat(900000)}}]` })],
    ["round 4: an edit setting 1. and 900,000 zeros", streamed({ edits: `[{"op":"set","path":"/x","value":1.${"0".repeat(900000)}}]` })],
    // PR-08: pointers of many short tokens, and a path and labels that an
    // error quotes at six times their length.
    ...["/", "/a"].flatMap((token) => ["operations", "edits"].map((kind) => {
      const path = token.repeat(token === "/" ? 200000 : 500000);
      return [`PR-08: a path of many ${token} in ${kind}`, refused((e) => e.migrate(file, { [kind]: [{ op: "remove", path }] }))];
    })),
    ["PR-08: an edit's path of 200,000 DEL, streamed", refused(streamed({ edits: [{ op: "set", path: `/x/${"\u007f".repeat(200000)}`, value: 1 }] }))],
    ["PR-08: a conflict of two labels of 200,000 DEL", refused((e) => e.ledgerMerge(
      JSON.stringify({ ledger_version: "1.0", entries: [{ file: "\u007f".repeat(200000), header_type: "FHR", old: b64("a"), new: b64("b") }] }),
      { file: "\u007f".repeat(200000), header_type: "FHR", old: b64("a"), new: b64("c") },
    ))],
    // PR-08: a conflict only the returned entry has, found in a later call:
    // it names the ledger and quotes both labels.
    ...["x", "\u007f"].flatMap((c) => [["whole", (o) => (e) => e.migrate(file, o)], ["streamed", streamed]].map(([form, run]) => {
      const text = c.repeat(100000);
      const document = JSON.stringify({ ledger_version: "1.0", entries: [{ ...migrated, file: text, new: b64("other") }] });
      return [`PR-08: a conflict of the returned entry, texts of 100,000 ${JSON.stringify(c)}, ${form}`, refused(run({ label: text, ledger: [{ source: text, document }] }))];
    })),
    // PR-08: the edited record is written again: its values take their
    // room there, not only in the record (DEL is four bytes in YAML).
    ...["fasta", "gfa", "metadata-yaml", "metadata-json"].flatMap((container) => [["x", 900000], ["\u007f", 200000], ["\u2028", 200000], ["a ", 200000]].map(([c, n]) => {
      const input = inputs[container];
      return [`PR-08: /genome set to ${n} of ${JSON.stringify(c)} in ${container}`, streamed({ edits: [{ op: "set", path: "/genome", value: c.repeat(n) }] }, input)];
    })),
    // Values the schema refuses, quoted in the needs, elsewhere in the record.
    ...["/version", "/taxon/uri", "/metadataAuthor", "/documentation", "/masking", "/k"].flatMap((path) => ["\u2028", "\ue000", "1"].map((c) =>
      [`PR-08: ${path} set to 200,000 of ${JSON.stringify(c)}`, streamed({ edits: [{ op: "set", path, value: c.repeat(200000) }] })])),
    ["PR-08: 50 long keys, one in another, in metadata-yaml", streamed({ edits: `[{"op":"set","path":"/x","value":${`{"${"k".repeat(10000)}":`.repeat(50)}1.5${"}".repeat(50)}}]` }, inputs["metadata-yaml"])],
    // Round 5: the 1,000-digit edge numbers in the later calls.
    ...["9e999", "8e999", "9.99e997", "9e-1000"].map((n) => [`round 5: 2,000 of ${n} added`, streamed({ operations: many(n, 2000) })]),
    // T038: numbers in the records a combine reads, whole and streamed. The
    // record's contract takes `x-` fields, so the finite ones are written;
    // those over binary64 are refused by the read (R13) before their zeros
    // are counted: the count itself is held by the engine's unit test.
    ...[
      ["9e999", "R13.non-finite-number"], ["8e999", "R13.non-finite-number"], ["-9.9e998", "R13.non-finite-number"], ["9.99e997", "R13.non-finite-number"],
      ["9e-1000"], ["-9e-999"], [`0.${"7".repeat(900)}`], ["1.5e-7"], ["1e300"], [`${"7".repeat(400)}e-900`],
    ].flatMap(([n, code]) => {
      const metadata = extended.replace(/\}$/, `,"x-n":[${Array(2000).fill(n).join(",")}]}`);
      const as = (r) => assert.deepEqual([r.status, r.diagnostic?.code], code ? ["rejected", code] : ["written", undefined], n.slice(0, 12));
      return [
        [`round 5: a combine with 2,000 of ${n.slice(0, 12)}`, (e) => as(e.combine(metadata, file, { metadataContainer: "metadata-json", container: "fasta" }))],
        [`round 5: a streamed combine with 2,000 of ${n.slice(0, 12)}`, (e) => {
          let s;
          try {
            s = e.combineStream(metadata, { metadataContainer: "metadata-json", container: "fasta" });
            s.hash(file);
            if (s.endHash() === "write") s.write(file);
            as(s.finish());
          } finally {
            s?.free();
          }
        }],
      ];
    }),
    // PR-10 review: a flow collection that may itself be a key is queued by
    // the YAML parser to its end before its first event, past `yaml_nodes`.
    ...[
      ["a list of 400,000", `[${Array(400000).fill("a").join(",")}]`], ["a list of 40,000", `[${Array(40000).fill("a").join(",")}]`], ["a list of 5,000", `[${Array(5000).fill("a").join(",")}]`],
      ["a quoted list of 200,000", `[${Array(200000).fill('"a"').join(",")}]`], ["a mapping of 100,000", `{${Array(100000).fill("a: 1").join(", ")}}`],
      ["a list over 200,000 lines", `[${Array(200000).fill("a").join(",\n")}]`], ["200,000 lists in an item", `- [${Array(200000).fill("[]").join(",")}]`],
      ["a list in a field", `a: [${Array(200000).fill("a").join(",")}]`], ["a list in a list", `a: [[${Array(200000).fill("a").join(",")}]]`],
      ...["*a ", "&a ", "!a "].map((name) => [`100,000 of ${name}in a field`, `a: [${name.repeat(100000)}]`]),
      ...["b: ['x']\n", "b: [1 # c\n]\n", "[1] ", "*a ", "&a", "\ufeff", "- \ufeff"].map((first) => [`a list after ${JSON.stringify(first)}`, `${first}[${Array(100000).fill("a").join(",")}]`]),
      ["100,000 document markers in a list", `[${"\n---\n".repeat(100000)}`],
      ["a directive of 200,000 words", `%A${" b".repeat(200000)}\na: 1`],
      ["1,000,000 bytes of aliases", "*a ".repeat(333333)],
      ["a list of 524,283 after 12 aliases", `${"*a ".repeat(12)}[${Array(524283).fill("a").join(",")}]`],
      ["20,000 pairs in lists", `a: {b: [[${Array(20000).fill("a: b").join(",")}]]}`],
    ].flatMap(([what, yaml]) => [
      [`queued: verify, ${what}`, (e) => e.verify(new TextEncoder().encode(`${yaml.replace(/^/gm, ";~")}\n>s\nACGT\n`), { container: "fasta" })],
      [`queued: validate, ${what}`, (e) => e.validate(yaml, { container: "metadata-yaml" })],
      [`queued: a combine, ${what}`, (e) => e.combine(yaml, file, { metadataContainer: "metadata-yaml", container: "fasta" })],
    ]),
    // PR-10 review: a report that quotes a long text, escaped, in its
    // messages (four bytes a byte for DEL), in every call that checks a record.
    ...[["x", 300000], ["x", 1000000], ["\u007f", 50000], ["\u007f", 300000], ["\u0001", 200000], ["\u2028", 100000], ["\ue000", 100000], ["\\", 300000], ["\"", 300000]].flatMap(([c, n]) =>
      [["version", [c.repeat(n)]], ["schema", c.repeat(n)], ["taxon", { name: "a", uri: c.repeat(n) }], ["masking", c.repeat(n)], ["checksum", c.repeat(n)], [c.repeat(n), 1]].flatMap(([key, value]) => {
        const metadata = JSON.stringify({ ...JSON.parse(extended), [key]: value });
        const what = `${key.length > 20 ? "a key" : key} of ${n} ${JSON.stringify(c)}`;
        const options = { metadataContainer: "metadata-json", container: "fasta" };
        // The report does quote the text: some message is as long.
        const report = quoting.validate(metadata, { container: "metadata-json" });
        const longest = Math.max(0, ...report.diagnostics.map((d) => d.message.length));
        assert.ok(longest >= n || (key === "checksum" && report.outcome !== "valid"), `${what}: the longest message has ${longest} chars`);
        return [
          [`quoted: a combine, ${what}`, (e) => e.combine(metadata, file, options)],
          [`quoted: a combine stream, ${what}`, (e) => e.combineStream(metadata, options).free()],
          [`quoted: validate, ${what}`, (e) => e.validate(metadata, { container: "metadata-json" })],
          [`quoted: convert, ${what}`, (e) => e.convert(metadata, { from: "metadata-json", to: "metadata-yaml" })],
        ];
      })),
  ];
  for (const [what, call] of cases) {
    const { traps } = probedOnTheOracle(what, (core) => {
      // The engine first, outside the probe: fh_engine_new has its own test below.
      const engine = core.engine();
      return () => call(engine);
    });
    assert.deepEqual(traps, [], `${what}: crossings that trap when memory ends there`);
  }
});

/**
 * One call on the room-oracle build: `make(core)` prepares it on a fresh
 * instance, unmeasured, and returns the call. Its overruns must be in the
 * baseline, and each crossing is probed (`probeCrossings`). Returns the
 * overruns and the crossings that trapped.
 */
function probedOnTheOracle(what, make) {
  const replay = (k) => {
    const core = oracleCore();
    const call = make(core);
    violations(core);
    setProbe(core, k);
    try {
      call();
    } catch (x) {
      // An error the call reports, a host error after a refused block, or
      // the trap (core.poisoned).
      if (!(x instanceof FhError) || (k < 0 && (x.code === 9 || x.code === 4))) throw x;
      core.trapMessage = String(x?.message ?? x);
    }
    return core;
  };
  const found = oracleCheck(replay(-1), what);
  const result = probeCrossings(replay, what);
  checkProbe(found, result, what);
  return { found, ...result };
}

test("engine options: a key given twice and a text over the limits are refused (spec 021 F3)", { skip }, () => {
  const core = load();
  const made = (text) => {
    const r = core.raw("fh_engine_new", utf8(text));
    return [r.rc, r.rc === 0 ? "" : JSON.parse(r.json).message];
  };
  for (const text of [`{"limits":{"header_bytes":1000,"header_bytes":2000}}`, `{"profile":"python","profile":"family-1"}`]) {
    const [rc, message] = made(text);
    assert.equal(rc, 3, text);
    assert.match(message, /^options are not JSON: Duplicate JSON object key/, text);
  }
  // Past metadata_bytes (64 MiB) the text is not read; past yaml_nodes it stops there.
  const [big, why] = made(`{"profile":"family-1"${" ".repeat(2 ** 26)}}`);
  assert.deepEqual([big, /^options are over the metadata_bytes limit/.test(why)], [3, true], why);
  const [many, over] = made(`{"draft_lanes":[${Array(200000).fill('""').join(",")}]}`);
  assert.deepEqual([many, /^options are over a limit/.test(over)], [3, true], over);
  const [long, scalar] = made(`{"profile":"${"x".repeat(2 ** 20 + 1)}"}`);
  assert.deepEqual([long, /^options are over a limit/.test(scalar)], [3, true], scalar);
  const [deep, nested] = made(`{"profile":${"[".repeat(65)}${"]".repeat(65)}}`);
  assert.deepEqual([deep, /^options are over a limit/.test(nested)], [3, true], nested);
  assert.equal(made(` {"limits":{"header_bytes":1000}}\n`)[0], 0);
  assert.equal(core.poisoned, false);
});

// The oracle itself sees an infallible block outside its room, and the probe
// traps there: with an empty baseline no other test would notice that it had
// stopped looking (specs/021 R-01).
test("the room oracle reports an overrun and its probe traps there (spec 021 R-01)", { skip: skip || !ORACLE }, () => {
  const run = (n, k) => {
    const core = oracleCore();
    setProbe(core, k);
    let error;
    try {
      core.raw("fh_test_room_overrun", n);
    } catch (x) {
      error = x;
    }
    return { core, error };
  };
  // Within the room every call begins with: nothing.
  assert.deepEqual(violations(run(1000, -1).core), []);
  const { core, error } = run(100_000, -1);
  assert.equal(error, undefined);
  const [v, ...more] = violations(core);
  assert.deepEqual([v.export, v.what, more.length], ["fh_test_room_overrun", "begin the call", 0]);
  assert.ok(v.excess > 90_000 && v.excess < 100_100, JSON.stringify(v));
  const probe = run(100_000, 0);
  assert.equal(probe.core.poisoned, true);
  assert.deepEqual(refusedIn(probe.error.message), { export: "fh_test_room_overrun", what: "begin the call" });
});

// Spec 021 T039 (PR-10): the header report was built with no room reserved
// at all. Every step now reserves its own, from what the step before read;
// only the reader's fallible buffers grow past it (the baseline's entry).
test("the header report under the room oracle (spec 021 T039)", { skip: skip || !ORACLE }, () => {
  const valid = Buffer.from(corpus("valid/fhgff3-both-links.fhgff3.gff3")).toString("latin1");
  const bytes = (s) => new Uint8Array(Buffer.from(s, "utf8"));
  const header = (more) => bytes(valid.replace("#~checksum:", `${more}#~checksum:`));
  const lines = (n, f) => Array.from({ length: n }, (_, i) => `${f(i)}\n`).join("");
  const texts = [["x", 200000], ["\u007f", 200000], ["\u2028", 60000]];
  const genome = Buffer.from(corpus("valid/fasta-lf.fhr.fasta")).toString("utf8");
  // A target whose genome link passes, so the genome is read and compared.
  const linked = (() => {
    const e = load().engine();
    const stated = /;~checksum: (\S+)/.exec(genome)[1];
    const target = valid.replace("BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=", stated);
    const { computed } = e.verify(bytes(target), { container: "gff3" }).checksum;
    e.free();
    return bytes(target.replace(/#~checksum: .*/, `#~checksum: ${computed}`));
  })();
  // The same target alone gives a report, so another outcome is the genome's.
  assert.equal(load().engine().headerReport("a.gff3", linked).report.genome_link.ok, true);
  const READ = (r) => assert.ok(r.status !== "report" || r.report.genome_match !== null, "the genome was not read");
  // Outermost flow collections: PyYAML's reading is checked whole before the
  // first node, in tables that grow past the node limit (T090).
  const flows = [
    ["a list of 400,000", `[${Array(400000).fill("a").join(",")}]`],
    ["a list of 100,000 empty lists", `[${Array(100000).fill("[]").join(",")}]`],
    ["a mapping of 100,000 equal keys", `{${Array(100000).fill("a: 1").join(", ")}}`],
    ["60 lists around a list of 100,000", `${"[".repeat(60)}${Array(100000).fill("a").join(",")}${"]".repeat(60)}`],
  ];
  const genomeOf = (data, label = "genome.fa") => ({ label, bytes: data });
  const cases = [
    ["a valid header", bytes(valid)],
    ["no header", bytes("##gff-version 3\n")],
    ["an empty file", new Uint8Array(0)],
    ["20,000 regions", bytes(`##gff-version 3\n${lines(20000, (i) => `##sequence-region s${i} 1 9`)}`)],
    ["a header and 20,000 regions", bytes(valid + lines(20000, (i) => `##sequence-region s${i} 1 9`))],
    ["a species directive of 60,000 bytes", bytes(`${valid}##species ${"\u0001".repeat(60000)}\n`)],
    ["3,000 extension fields", header(lines(3000, (i) => `#~x-${i}: [1, 2.5, a]`))],
    ["3,000 unknown fields", header(lines(3000, (i) => `#~u${i}: 1`))],
    ["3,000 links of a wrong shape", bytes(valid.replace("#~derivedFrom:\n", `#~derivedFrom:\n${lines(3000, () => "#~- {}")}`))],
    ["2,000 numbers written out at 1,000 digits", header(`#~x-n: [${Array(2000).fill("9e-1000").join(", ")}]\n`)],
    ["YAML that ends early", header("#~x-a: [\n")],
    ["a header after a feature", bytes(`##gff-version 3\nc\ts\tgene\t1\t2\t.\t+\t.\tID=a\n#~a: 1\n`)],
    ["a cut gzip file", new Uint8Array(gzipSync(valid)).subarray(0, 200), undefined, "\u007f".repeat(4000)],
    ["a gzip file", new Uint8Array(gzipSync(valid))],
    ...flows.flatMap(([what, flow]) => [
      [`${what} in a field`, header(`#~x-a: ${flow}\n`)],
      [`${what} as the header`, bytes(`##gff-version 3\n#~${flow}\n`)],
      [`${what} in the genome's header`, linked, genomeOf(bytes(genome.replace(";~checksum:", `;~x-a: ${flow}\n;~checksum:`))), undefined, READ],
      [`${what} as the genome's header`, linked, genomeOf(bytes(`;~${flow}\n>s\nACGT\n`)), undefined, READ],
    ]),
    ["a genome", linked, genomeOf(bytes(genome)), undefined, READ],
    ["a gzip genome", linked, genomeOf(new Uint8Array(gzipSync(genome)), "genome.fa.gz"), undefined, READ],
    ["a genome with a header of 3,000 fields", linked, genomeOf(bytes(genome.replace(";~", `${lines(3000, (i) => `;~x-${i}: 1`)};~`))), undefined, READ],
    ["a genome with no header", linked, genomeOf(bytes(">s\nACGT\n"), `${"\u007f".repeat(100000)}.fa`), undefined, READ],
    ["a genome that does not decode", linked, genomeOf(new Uint8Array(gzipSync(genome)).subarray(0, 100), "genome.fa.gz"), undefined, READ],
    ...texts.flatMap(([c, n]) => [
      [`an extension of ${n} ${JSON.stringify(c)}`, header(`#~x-a: ${JSON.stringify(c.repeat(n)).replaceAll("\u007f", "\\x7f").replaceAll("\u2028", "\\u2028")}\n`)],
      [`a version of ${n} ${JSON.stringify(c)}`, bytes(valid.replace(/#~version: .*/, () => `#~version: [${JSON.stringify(c.repeat(n)).replaceAll("\u007f", "\\x7f").replaceAll("\u2028", "\\u2028")}]`))],
      [`a checksum of ${n} ${JSON.stringify(c)}`, bytes(valid.replace(/#~checksum: .*/, () => `#~checksum: ${JSON.stringify(c.repeat(n)).replaceAll("\u007f", "\\x7f").replaceAll("\u2028", "\\u2028")}`))],
    ]),
  ];
  const plain = load().engine();
  for (const [what, data, other, label = "a.gff3", check] of cases) {
    const expected = plain.headerReport(label, data, other);
    check?.(expected);
    let got;
    const { traps } = probedOnTheOracle(`a header report: ${what}`, (core) => {
      const engine = core.engine();
      return () => {
        got = undefined;
        got = engine.headerReport(label, data, other);
      };
    });
    assert.deepEqual(traps, [], `${what}: crossings that trap when memory ends there`);
    if (got) assert.deepEqual(got, expected, what);
  }
});

// Spec 021 F3 (PR-09): the engine's options are read in a room planned from
// their text and built in one planned from their values, an error and the
// engine's own tables included. No crossing traps when memory ends there.
test("engine options under the room oracle (spec 021 F3)", { skip: skip || !ORACLE }, () => {
  const long = (c, n) => JSON.stringify(c.repeat(n));
  const cases = [
    ["no options", "", 0],
    ["an empty object", "{}", 0],
    ["a lane and limits", `{"draft_lanes":["fht"],"limits":{"header_bytes":1000},"raise_limits":{"yaml_depth":256}}`, 0],
    ["100,000 numbers, over the node limit", `{"zzz":[${Array(100000).fill(0).join(",")}]}`, 3],
    ["20,000 keys, over the node limit", `{${Array.from({ length: 20000 }, (_, i) => `"k${i}":0`).join(",")}}`, 3],
    ["5,000 lanes", `{"draft_lanes":[${Array(5000).fill('"fht"').join(",")}]}`, 0],
    ["19,998 lanes, the most there can be", `{"draft_lanes":[${Array(19998).fill('"fht"').join(",")}]}`, 0],
    ["5,000 lanes and an unknown one", `{"draft_lanes":[${Array(5000).fill('"fht"').join(",")},"x"]}`, 8],
    ["a limit given twice", `{"limits":{"header_bytes":1000,"header_bytes":2000}}`, 3],
    ["an unknown profile at the scalar limit", `{"profile":${long("\u007f", 2 ** 20)}}`, 8],
    ["a profile over the scalar limit", `{"profile":${long("\u007f", 2 ** 20 + 1)}}`, 3],
    ...["x", "\u007f", "\u2028"].flatMap((c) => [
      [`an unknown profile of 200,000 ${JSON.stringify(c)}`, `{"profile":${long(c, 200000)}}`, 8],
      [`an unknown lane of 200,000 ${JSON.stringify(c)}`, `{"draft_lanes":[${long(c, 200000)}]}`, 8],
      [`an unknown key of 200,000 ${JSON.stringify(c)}`, `{${long(c, 200000)}:0}`, 3],
      [`a key of 200,000 ${JSON.stringify(c)} given twice`, `{${long(c, 200000)}:0,${long(c, 200000)}:0}`, 3],
    ]),
  ];
  for (const [what, text, code] of cases) {
    const options = new TextEncoder().encode(text);
    assert.equal(load().raw("fh_engine_new", options).rc, code, what);
    const { found, traps } = probedOnTheOracle(what, (core) => () => core.raw("fh_engine_new", options));
    assert.deepEqual([found, traps], [[], []], what);
  }
});

// Every call begins with a room of a little over 4 KiB (spec 021 T042), so
// with memory full it is refused at once, with a fixed failure that needs no
// memory, and the emergency block (64 KiB, for small blocks at full memory)
// is not spent. Before T088 an earlier call could spend it, and the next had
// nothing to fall back on (Tools#320). A single call's probes cannot show
// this state, so every result-returning export is called in it here. One that
// traps must be in the baseline's `spent_block` list, which is empty.
test("every export with memory full is refused before it begins (spec 021 R-01)", { skip: skip || !ORACLE }, () => {
  const file = corpus("valid/fasta-lf.fhr.fasta");
  const text = (s) => new TextEncoder().encode(s);
  const FASTA = CONTAINER.FASTA;
  const GFF3 = CONTAINER.GFF3;
  const yaml = oracleCore().engine().convert(file, { from: "fasta", to: "metadata-yaml" }).output;
  const engineOf = (core) => core.raw("fh_engine_new", text("{}")).handle;
  const none = [];
  // Per export: what is made before memory is full (its handle comes
  // first), and the arguments after the handle.
  const made = (name, ...args) => (core, e) => core.raw(name, e, ...args).handle;
  const fed = (make, ...calls) => (core, e) => {
    const s = make(core, e);
    for (const [name, ...args] of calls) assert.equal(core.raw(name, s, ...args).rc, 0, name);
    return s;
  };
  const same = (core, e) => e;
  const verify = made("fh_stream_new", 1, FASTA);
  const strip = made("fh_strip_stream_new", FASTA);
  const seqcol = made("fh_seqcol_stream_new");
  const stats = made("fh_vital_stats_stream_new");
  const combine = made("fh_combine_stream_new", CONTAINER.METADATA_YAML, yaml, FASTA);
  const convert = made("fh_convert_stream_new", FASTA, CONTAINER.METADATA_JSON);
  const migrate = made("fh_migrate_stream_new", FASTA, new Uint8Array(0));
  const hashed = ["fh_combine_stream_hash", file];
  const migrateHashed = ["fh_migrate_stream_hash", file];
  const calls = {
    fh_engine_new: [null, text("{}")],
    fh_engine_info: [same],
    fh_verify_bytes: [same, 1, FASTA, file],
    fh_stream_new: [same, 1, FASTA],
    fh_stream_feed: [verify, file],
    fh_stream_finish: [fed(verify, ["fh_stream_feed", file])],
    fh_gff3_header_report: [same, text("a.gff3"), text("##gff-version 3\n"), -2, none, none],
    fh_strip_bytes: [same, FASTA, file],
    fh_strip_stream_new: [same, FASTA],
    fh_strip_stream_feed: [strip, file],
    fh_strip_stream_finish: [fed(strip, ["fh_strip_stream_feed", file])],
    fh_seqcol_bytes: [same, file],
    fh_seqcol_stream_new: [same],
    fh_seqcol_stream_feed: [seqcol, file],
    fh_seqcol_stream_finish: [fed(seqcol, ["fh_seqcol_stream_feed", file])],
    fh_vital_stats_bytes: [same, file],
    fh_vital_stats_stream_new: [same],
    fh_vital_stats_stream_feed: [stats, file],
    fh_vital_stats_stream_finish: [fed(stats, ["fh_vital_stats_stream_feed", file])],
    fh_combine_bytes: [same, CONTAINER.METADATA_YAML, yaml, FASTA, file],
    fh_combine_stream_new: [same, CONTAINER.METADATA_YAML, yaml, FASTA],
    fh_combine_stream_hash: [combine, file],
    fh_combine_stream_hash_end: [fed(combine, hashed)],
    fh_combine_stream_write: [fed(combine, hashed, ["fh_combine_stream_hash_end"]), file],
    fh_combine_stream_finish: [fed(combine, hashed, ["fh_combine_stream_hash_end"], ["fh_combine_stream_write", file])],
    fh_convert_bytes: [same, FASTA, file, CONTAINER.METADATA_JSON],
    fh_convert_stream_new: [same, FASTA, CONTAINER.METADATA_JSON],
    fh_convert_stream_feed: [convert, file],
    fh_convert_stream_finish: [fed(convert, ["fh_convert_stream_feed", file])],
    fh_migrate_bytes: [same, FASTA, file, none],
    fh_migrate_stream_new: [same, FASTA, none],
    fh_migrate_stream_hash: [migrate, file],
    fh_migrate_stream_hash_end: [fed(migrate, migrateHashed)],
    fh_migrate_stream_write: [fed(migrate, migrateHashed, ["fh_migrate_stream_hash_end"]), file],
    fh_migrate_stream_finish: [fed(migrate, migrateHashed, ["fh_migrate_stream_hash_end"], ["fh_migrate_stream_write", file])],
    fh_migrate_ledger_merge: [same, none, none],
    fh_verify_parent_links: [same, GFF3, text("##gff-version 3\n"), none, 0],
    fh_fhgm_check_models: [same, text("##gff-version 3\n"), none, FHGM.DRAFT, FHGM.ENABLED],
  };
  // No export that returns a result may be missing here.
  const other = /^fh_(alloc|free|wasm_interface_.*|result_.*|(engine|stream)_free|container_for_name|test_.*)$/;
  const exported = WebAssembly.Module.exports(oracleModule()).filter((x) => x.kind === "function" && /^fh_/.test(x.name) && !other.test(x.name));
  assert.deepEqual(Object.keys(calls).sort(), exported.map((x) => x.name).sort(), "every result-returning export has a case");
  const chunk = (n) => Math.max(16, (n + 4 + 15) & ~15);
  const trapped = [];
  for (const [name, [make, ...args]] of Object.entries(calls)) {
    const flat = (first) => [...first, ...args].map((a) => (a === none ? new Uint8Array(0) : a));
    // With memory to spare the case is a result (not an argument error).
    const plain = oracleCore();
    const ok = plain.raw(name, ...flat(make === null ? [] : [make(plain, engineOf(plain))]));
    assert.equal(ok.rc, 0, `${name}: ${ok.json}`);
    const core = oracleCore();
    const engine = engineOf(core);
    const handle = make === null ? [] : [make(core, engine)];
    violations(core);
    // The host's buffers fill memory, but for this call's inputs.
    const inputs = args.filter((a) => a instanceof Uint8Array).reduce((n, a) => n + chunk(a.length), 0);
    const filled = leaveOnly(core, inputs > 0 ? inputs - 4 : 0);
    let error;
    try {
      const r = core.raw(name, ...flat(handle));
      assert.ok(r.rc === 0 || r.rc === 4, `${name}: ${r.rc} ${r.json}`);
      // Refused before it touched anything: with memory free again the same
      // call on the same handle gives its result.
      assert.equal(r.rc, 4, `${name}: ${r.json}`);
      assert.match(JSON.parse(r.json).message, /^memory ran out before the call began/, name);
      // The emergency block (64 KiB) is still held.
      assert.equal(core.rawNumber("fh_alloc", 32768), 0, name);
      for (const [p, size] of filled) core.rawVoid("fh_free", p, size);
      const again = core.raw(name, ...flat(handle));
      assert.deepEqual([again.rc, again.handle === 0], [0, ok.handle === 0], `${name}: ${again.json}`);
    } catch (x) {
      if (!(x instanceof FhError)) throw x;
      assert.equal(x.code, 9, `${name} was not entered: ${x.message}`);
      error = x.message;
      assert.match(error, /memory allocation of \d+ bytes failed/, name);
    }
    if (error !== undefined) trapped.push({ export: name, error });
  }
  checkSpentBlock(trapped);
});

test("a genome name's container with memory full: nothing is allocated (spec 021 PR-11)", { skip: skip || !ORACLE }, () => {
  for (const length of [100, 5000, 100_000]) {
    const core = oracleCore();
    const names = [`x.${"A".repeat(length)}`, `${"x".repeat(length)}.FNA.Gz`];
    const free = Math.max(...names.map((n) => n.length));
    leaveOnly(core, free);
    assert.deepEqual(names.map((n) => core.containerForName(n)), [CONTAINER.UNSUPPORTED, CONTAINER.FASTA]);
  }
});
