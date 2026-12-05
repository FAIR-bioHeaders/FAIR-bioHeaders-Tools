// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The JavaScript host's API (specs/017-wasm-core): calls, handles, failures
// and traps. FH_WASM_MODULE (required), FH_SPEC_34BBE21A (a corpus checkout)
// and FH_WASM_FAULT_MODULE (a build with the fault-injection feature).

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { FhCore, FhError, CONTAINER } from "../index.js";

const MODULE = process.env.FH_WASM_MODULE;
const SPEC = process.env.FH_SPEC_34BBE21A;
const FAULT = process.env.FH_WASM_FAULT_MODULE;
const skip = !MODULE || !SPEC;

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
