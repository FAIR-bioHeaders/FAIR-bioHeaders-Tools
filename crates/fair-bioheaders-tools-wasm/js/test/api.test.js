// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The JavaScript host's API (specs/017-wasm-core): calls, handles, failures
// and traps. FH_WASM_MODULE (required), FH_SPEC_34BBE21A (a corpus checkout)
// and FH_WASM_FAULT_MODULE (a build with the fault-injection feature). With
// FH_WASM_REQUIRE=1 (CI) a missing input fails instead of skipping.

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { FhCore, FhError, CONTAINER, MAX_INPUT_BYTES } from "../index.js";

const MODULE = process.env.FH_WASM_MODULE;
const SPEC = process.env.FH_SPEC_34BBE21A;
const FAULT = process.env.FH_WASM_FAULT_MODULE;
const REQUIRE = process.env.FH_WASM_REQUIRE === "1";
const skip = !MODULE || !SPEC;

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

const load = () => FhCore.fromModule(new WebAssembly.Module(readFileSync(MODULE)));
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

test("info, verify, validate and a stream", { skip }, async () => {
  const core = load();
  const engine = core.engine();
  const info = engine.info();
  assert.equal(info.wasm_interface, "0.1");
  assert.equal(info.abi_version, info.provenance.abi_version);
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
