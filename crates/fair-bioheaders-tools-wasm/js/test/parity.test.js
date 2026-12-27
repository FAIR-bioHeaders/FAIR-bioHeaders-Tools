// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Wasm == native parity under Node (specs/017-wasm-core, FR-008): replay
// every line of the native case file (tests/parity_cases.rs) through the
// module and require the identical rc, JSON bytes and binary output.
//
//   FH_WASM_MODULE=.../fhcore_wasm.wasm FH_WASM_CASES=.../cases.jsonl node --test test/*.test.js
//
// FH_WASM_NATIVE_RECEIPT (the native receipt): the per-call counts must
// match it. FH_WASM_REQUIRE=1 (CI): a missing input fails instead of skipping.

import { test } from "node:test";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFileSync, writeFileSync, mkdirSync } from "node:fs";
import { dirname } from "node:path";
import { FhCore, FhError } from "../index.js";
import { ORACLE, check as oracleCheck, checkProbe, crossings, oracleCore, probeCrossings, setProbe, shouldProbe, violations } from "./room-oracle.js";

// The most one strip stream feed may release: 1 MiB budget + one input step (Stripper::MAX_STEP_OUTPUT).
const FEED_BOUND = 2 ** 20 + 1032 * 1024 + 64 * 1024;

const MODULE = process.env.FH_WASM_MODULE;
const CASES = process.env.FH_WASM_CASES;
const NATIVE = process.env.FH_WASM_NATIVE_RECEIPT;
const REQUIRE = process.env.FH_WASM_REQUIRE === "1";

test("required parity inputs are present (FH_WASM_REQUIRE)", { skip: !REQUIRE }, () => {
  for (const [name, value] of Object.entries({ FH_WASM_MODULE: MODULE, FH_WASM_CASES: CASES, FH_WASM_NATIVE_RECEIPT: NATIVE })) {
    assert.ok(value, `${name} is not set`);
  }
});

function input(spec) {
  if (spec.path !== undefined) return new Uint8Array(readFileSync(spec.path));
  return new Uint8Array(Buffer.from(spec.b64, "base64"));
}

const sha256 = (b) => createHash("sha256").update(b).digest("hex");
const utf8 = (s) => new TextEncoder().encode(s);

function run(core, engines, c) {
  const engine = () => {
    if (!engines.has(c.engine)) {
      const r = core.raw("fh_engine_new", utf8(c.engine));
      assert.equal(r.rc, 0, r.json);
      engines.set(c.engine, r.handle);
    }
    return engines.get(c.engine);
  };
  switch (c.call) {
    case "verify":
      return core.raw("fh_verify_bytes", engine(), c.op, c.container, input(c.data));
    case "stream": {
      const s = core.raw("fh_stream_new", engine(), c.op, c.container);
      if (s.rc !== 0) return s;
      try {
        const data = input(c.data);
        for (let i = 0; i < data.length; i += c.chunk) {
          const f = core.raw("fh_stream_feed", s.handle, data.subarray(i, i + c.chunk));
          if (f.rc !== 0) return f;
          if (c.op === 0 && JSON.parse(f.json).progress === "complete") break;
        }
        return core.raw("fh_stream_finish", s.handle);
      } finally {
        if (!core.poisoned) core.rawVoid("fh_stream_free", s.handle);
      }
    }
    case "header_report":
      return core.raw(
        "fh_gff3_header_report",
        engine(),
        utf8(c.label),
        input(c.data),
        c.genome_c,
        utf8(c.genome_label ?? ""),
        c.genome ? input(c.genome) : new Uint8Array(0),
      );
    case "strip":
      return core.raw("fh_strip_bytes", engine(), c.container, input(c.data));
    case "strip_stream": {
      // Feed each chunk (its unconsumed rest again, until it is consumed)
      // until the end or a rejection, then finish; the data is every payload
      // byte released, concatenated. No feed releases 2.1 MiB or more.
      const s = core.raw("fh_strip_stream_new", engine(), c.container);
      if (s.rc !== 0) return s;
      try {
        const data = input(c.data);
        const pieces = [];
        chunks: for (let i = 0; i < data.length; i += c.chunk) {
          let rest = data.subarray(i, i + c.chunk);
          while (rest.length > 0) {
            const f = core.raw("fh_strip_stream_feed", s.handle, rest);
            if (f.rc !== 0) return f;
            if (f.data.length >= FEED_BOUND) throw new Error(`${c.id}: one feed released ${f.data.length} bytes`);
            pieces.push(f.data);
            const progress = JSON.parse(f.json);
            if (progress.progress === "rejected") break chunks;
            if (!(progress.consumed > 0)) throw new Error(`${c.id}: no progress`);
            rest = rest.subarray(progress.consumed);
          }
        }
        const fin = core.raw("fh_strip_stream_finish", s.handle);
        pieces.push(fin.data);
        return { ...fin, data: Buffer.concat(pieces) };
      } finally {
        if (!core.poisoned) core.rawVoid("fh_stream_free", s.handle);
      }
    }
    case "seqcol":
      return core.raw("fh_seqcol_bytes", engine(), input(c.data));
    case "vital_stats":
      return core.raw("fh_vital_stats_bytes", engine(), input(c.data));
    case "seqcol_stream": {
      const s = core.raw("fh_seqcol_stream_new", engine());
      if (s.rc !== 0) return s;
      try {
        const data = input(c.data);
        // Pieces of `chunk` bytes, or of the listed sizes (`chunks`); with
        // `after_rejected`, feeding goes on after a rejection, and every
        // later feed must answer "rejected" too.
        const sizes = c.chunks ?? [];
        let rejected = false;
        for (let i = 0, k = 0; i < data.length; k++) {
          const n = c.chunks ? sizes[k] ?? data.length - i : c.chunk;
          const f = core.raw("fh_seqcol_stream_feed", s.handle, data.subarray(i, i + n));
          i += n;
          if (f.rc !== 0) return f;
          const progress = JSON.parse(f.json).progress;
          if (rejected && progress !== "rejected") {
            return { rc: -1, json: `a feed after the rejection answered ${progress}`, data: new Uint8Array(0) };
          }
          if (progress === "rejected") {
            rejected = true;
            if (!c.after_rejected) break;
          }
        }
        return core.raw("fh_seqcol_stream_finish", s.handle);
      } finally {
        if (!core.poisoned) core.rawVoid("fh_stream_free", s.handle);
      }
    }
    case "vital_stats_stream": {
      const s = core.raw("fh_vital_stats_stream_new", engine());
      if (s.rc !== 0) return s;
      try {
        const data = input(c.data);
        // Pieces of `chunk` bytes, or exactly the listed sizes (`chunks`,
        // empty ones fed too); with `after_complete`, feeding goes on after
        // the verdict, and every later feed must answer "complete" too.
        const sizes = c.chunks ?? [];
        let complete = false;
        for (let i = 0, k = 0; c.chunks ? k < sizes.length : i < data.length; k++) {
          const n = c.chunks ? sizes[k] : c.chunk;
          const f = core.raw("fh_vital_stats_stream_feed", s.handle, data.subarray(i, i + n));
          i += n;
          if (f.rc !== 0) return f;
          const progress = JSON.parse(f.json).progress;
          if (complete && progress !== "complete") {
            return { rc: -1, json: `a feed after the verdict answered ${progress}`, data: new Uint8Array(0) };
          }
          if (progress === "complete") {
            complete = true;
            if (!c.after_complete) break;
          }
        }
        return core.raw("fh_vital_stats_stream_finish", s.handle);
      } finally {
        if (!core.poisoned) core.rawVoid("fh_stream_free", s.handle);
      }
    }
    case "combine":
      return core.raw("fh_combine_bytes", engine(), c.meta_c, input(c.metadata), c.seq_c, input(c.sequence));
    case "combine_stream": {
      // New; pass 1 (the sequence in `hash_chunk` pieces or the listed
      // `hash_chunks`, until the end or "rejected"); its end; pass 2 (the
      // `second` input or the sequence again, each piece fed again from
      // what it consumed, until the end or "rejected"); finish. The data is
      // every output byte released, concatenated.
      const s = core.raw("fh_combine_stream_new", engine(), c.meta_c, input(c.metadata), c.seq_c);
      if (s.rc !== 0) return s;
      try {
        const sizes = (pass, len) => {
          if (c[`${pass}_chunks`]) return c[`${pass}_chunks`];
          const out = [];
          for (let i = 0; i < len; i += c[`${pass}_chunk`]) out.push(Math.min(c[`${pass}_chunk`], len - i));
          return out;
        };
        const data = input(c.sequence);
        let rejected = JSON.parse(s.json).progress === "rejected";
        let at = 0;
        for (const n of sizes("hash", data.length)) {
          if (rejected) break;
          const f = core.raw("fh_combine_stream_hash", s.handle, data.subarray(at, at + n));
          at += n;
          if (f.rc !== 0) return f;
          rejected = JSON.parse(f.json).progress === "rejected";
        }
        const end = core.raw("fh_combine_stream_hash_end", s.handle);
        if (end.rc !== 0) return end;
        const pieces = [];
        if (JSON.parse(end.json).progress === "write") {
          const again = c.second ? input(c.second) : data;
          let at = 0;
          pieces: for (const n of sizes("write", again.length)) {
            let rest = again.subarray(at, at + n);
            at += n;
            for (;;) {
              const f = core.raw("fh_combine_stream_write", s.handle, rest);
              if (f.rc !== 0) return f;
              if (f.data.length >= 2 ** 21 + 1032 * 1024 + 64 * 1024) throw new Error(`${c.id}: one write released ${f.data.length} bytes`);
              pieces.push(f.data);
              const progress = JSON.parse(f.json);
              if (progress.progress === "rejected") break pieces;
              if (rest.length > 0 && !(progress.consumed > 0)) throw new Error(`${c.id}: no progress`);
              rest = rest.subarray(progress.consumed);
              if (rest.length === 0) break;
            }
          }
        }
        const fin = core.raw("fh_combine_stream_finish", s.handle);
        if (fin.rc !== 0) return fin;
        pieces.push(fin.data);
        return { ...fin, data: Buffer.concat(pieces) };
      } finally {
        if (!core.poisoned) core.rawVoid("fh_stream_free", s.handle);
      }
    }
    case "convert":
      return core.raw("fh_convert_bytes", engine(), c.from_c, input(c.data), c.to_c);
    case "convert_stream": {
      // Interface 0.10. Pieces of `chunk` bytes, or exactly the listed sizes
      // (`chunks`, empty ones fed too), until the end or "complete"; with
      // `after_complete`, feeding goes on after it, and every later feed
      // must answer "complete" too. The data is the finish's output.
      const s = core.raw("fh_convert_stream_new", engine(), c.from_c, c.to_c);
      if (s.rc !== 0) return s;
      try {
        const data = input(c.data);
        const sizes = c.chunks ?? [];
        let complete = false;
        for (let i = 0, k = 0; c.chunks ? k < sizes.length : i < data.length; k++) {
          const n = c.chunks ? sizes[k] : c.chunk;
          const f = core.raw("fh_convert_stream_feed", s.handle, data.subarray(i, i + n));
          i += n;
          if (f.rc !== 0) return f;
          const progress = JSON.parse(f.json).progress;
          if (complete && progress !== "complete") {
            return { rc: -1, json: `a feed after the verdict answered ${progress}`, data: new Uint8Array(0) };
          }
          if (progress === "complete") {
            complete = true;
            if (!c.after_complete) break;
          }
        }
        return core.raw("fh_convert_stream_finish", s.handle);
      } finally {
        if (!core.poisoned) core.rawVoid("fh_stream_free", s.handle);
      }
    }
    case "migrate":
      // Interface 0.12.
      return core.raw("fh_migrate_bytes", engine(), c.container, input(c.data), utf8(c.migrate_options));
    case "migrate_stream": {
      // Interface 0.12. New; pass 1 (the input in `hash_chunk` pieces or the
      // listed `hash_chunks`); its end; when it says "write", pass 2 (the
      // `second` input or the input again, each piece fed again from what it
      // consumed); finish. The data is every output byte released,
      // concatenated.
      const s = core.raw("fh_migrate_stream_new", engine(), c.container, utf8(c.migrate_options));
      if (s.rc !== 0) return s;
      try {
        const sizes = (pass, len) => {
          if (c[`${pass}_chunks`]) return c[`${pass}_chunks`];
          const out = [];
          for (let i = 0; i < len; i += c[`${pass}_chunk`]) out.push(Math.min(c[`${pass}_chunk`], len - i));
          return out;
        };
        const data = input(c.data);
        let at = 0;
        for (const n of sizes("hash", data.length)) {
          const f = core.raw("fh_migrate_stream_hash", s.handle, data.subarray(at, at + n));
          at += n;
          if (f.rc !== 0) return f;
        }
        const end = core.raw("fh_migrate_stream_hash_end", s.handle);
        if (end.rc !== 0) return end;
        const pieces = [];
        if (JSON.parse(end.json).progress === "write") {
          const again = c.second ? input(c.second) : data;
          let at = 0;
          for (const n of sizes("write", again.length)) {
            let rest = again.subarray(at, at + n);
            at += n;
            for (;;) {
              const f = core.raw("fh_migrate_stream_write", s.handle, rest);
              if (f.rc !== 0) return f;
              if (f.data.length >= 2 ** 21 + 1032 * 1024 + 64 * 1024) throw new Error(`${c.id}: one write released ${f.data.length} bytes`);
              pieces.push(f.data);
              const progress = JSON.parse(f.json);
              if (rest.length > 0 && !(progress.consumed > 0)) throw new Error(`${c.id}: no progress`);
              rest = rest.subarray(progress.consumed);
              if (rest.length === 0) break;
            }
          }
        }
        const fin = core.raw("fh_migrate_stream_finish", s.handle);
        if (fin.rc !== 0) return fin;
        pieces.push(fin.data);
        return { ...fin, data: Buffer.concat(pieces) };
      } finally {
        if (!core.poisoned) core.rawVoid("fh_stream_free", s.handle);
      }
    }
    case "ledger_merge":
      return core.raw("fh_migrate_ledger_merge", engine(), input(c.ledger), input(c.entry));
    case "parent_links": {
      // A file named by several parents is read and copied in once.
      const files = new Map();
      const data = (spec) => {
        const key = spec.path ?? spec.b64;
        if (!files.has(key)) files.set(key, input(spec));
        return files.get(key);
      };
      const parents = c.parents.map((p) => ({
        label: new Uint8Array(Buffer.from(p.label_b64, "base64")),
        container: p.container,
        data: data(p.data),
      }));
      return core.rawParentLinks(engine(), c.target_c, data(c.target), parents, c.flags);
    }
    case "fhgm": {
      // The same bytes named twice are read and copied in once.
      const files = new Map();
      const data = (spec) => {
        const key = spec.path ?? spec.b64;
        if (!files.has(key)) files.set(key, input(spec));
        return files.get(key);
      };
      return core.rawFhgm(engine(), data(c.data), c.predecessors.map(data), c.contract, c.flags);
    }
    case "engine_new": {
      const r = core.raw("fh_engine_new", utf8(c.options));
      if (r.rc !== 0) return r;
      const info = core.raw("fh_engine_info", r.handle);
      core.rawVoid("fh_engine_free", r.handle);
      return info;
    }
    case "container_for_name":
      return { rc: 0, json: String(core.containerForName(c.name)), data: new Uint8Array(0) };
    default:
      throw new Error(`unknown call ${c.call}`);
  }
}

test("Wasm == native over every parity case", { skip: !MODULE || !CASES }, () => {
  const t0 = performance.now();
  const core = FhCore.fromModule(new WebAssembly.Module(readFileSync(MODULE)));
  const engines = new Map();
  const lines = readFileSync(CASES, "utf8").split("\n").filter((l) => l.length > 0);
  const byCall = {};
  const failures = [];
  for (const line of lines) {
    const c = JSON.parse(line);
    const got = run(core, engines, c);
    byCall[c.call] = (byCall[c.call] ?? 0) + 1;
    const data = c.data_sha256 === null ? null : sha256(got.data);
    if (got.rc !== c.rc || got.json !== c.json || data !== c.data_sha256) {
      failures.push({ id: c.id, rc: [got.rc, c.rc], json: got.json === c.json, data: data === c.data_sha256 });
    }
  }
  const receipt = {
    harness: "node --test (js/test/parity.test.js)",
    node: process.version,
    cases: lines.length,
    byCall,
    equal: lines.length - failures.length,
    failures: failures.slice(0, 50),
    failureCount: failures.length,
    seconds: Number(((performance.now() - t0) / 1000).toFixed(1)),
    moduleSha256: sha256(readFileSync(MODULE)),
    ciRunId: process.env.GITHUB_RUN_ID ?? null,
  };
  if (process.env.FH_WASM_RECEIPT) {
    mkdirSync(dirname(process.env.FH_WASM_RECEIPT), { recursive: true });
    writeFileSync(process.env.FH_WASM_RECEIPT, JSON.stringify(receipt, null, 2) + "\n");
  }
  console.log(JSON.stringify(receipt, null, 2));
  assert.equal(failures.length, 0, `${failures.length} cases differ`);
  assert.ok(lines.length > 9000, `only ${lines.length} cases`);
  if (NATIVE) {
    const native = JSON.parse(readFileSync(NATIVE, "utf8"));
    assert.equal(lines.length, native.cases, "case count differs from the native receipt");
    assert.deepEqual(byCall, native.byCall, "per-call counts differ from the native receipt");
  }
});

// The room oracle over every parity case (specs/021 R-01, SC-002): the
// cases replayed on the `room-oracle` build (FH_WASM_ORACLE_MODULE), the
// same bytes required, after each case no room overrun, and for some cases of
// each call every block past the proven room refused in turn: never a trap
// (`room-oracle.js`).
test("the room oracle over every parity case", { skip: !ORACLE || !CASES }, () => {
  const t0 = performance.now();
  const core = oracleCore();
  const engines = new Map();
  // FH_WASM_ORACLE_ONLY: a pattern of case ids to replay (a local bug hunt).
  const only = process.env.FH_WASM_ORACLE_ONLY ? new RegExp(process.env.FH_WASM_ORACLE_ONLY) : null;
  const lines = readFileSync(CASES, "utf8")
    .split("\n")
    .filter((l) => l.length > 0 && (only === null || only.test(JSON.parse(l).id)));
  let overruns = 0;
  let overran = 0;
  let probed = 0;
  const differ = [];
  for (const line of lines) {
    const c = JSON.parse(line);
    // The engine is made before the crossings count (as each probe does).
    if (c.engine !== undefined && c.call !== "engine_new" && !engines.has(c.engine)) {
      engines.set(c.engine, core.raw("fh_engine_new", new TextEncoder().encode(c.engine)).handle);
    }
    oracleCheck(core, `the engine of parity case ${c.id}`);
    setProbe(core, -1);
    const got = run(core, engines, c);
    const data = c.data_sha256 === null ? null : sha256(got.data);
    if (got.rc !== c.rc || got.json !== c.json || data !== c.data_sha256) differ.push(c.id);
    const found = oracleCheck(core, `parity case ${c.id}`);
    overruns += found.length;
    if (found.length > 0) overran += 1;
    if (shouldProbe(c.call, crossings(core).n)) {
      // Whether each block past the proven room can fail: replayed on a fresh instance
      // with memory ending there (the engine made first, outside the probe,
      // as in the run above).
      const result = probeCrossings((k) => {
        const probe = oracleCore();
        const own = new Map();
        if (c.engine !== undefined && c.call !== "engine_new") {
          const r = probe.raw("fh_engine_new", new TextEncoder().encode(c.engine));
          own.set(c.engine, r.handle);
          violations(probe);
        }
        setProbe(probe, k);
        try {
          run(probe, own, c);
        } catch (e) {
          // A host error after a refused block, or the trap (probe.poisoned).
          if (!(e instanceof FhError)) throw e;
          probe.trapMessage = String(e?.message ?? e);
        }
        return probe;
      }, `parity case ${c.id}`);
      probed += 1;
      checkProbe(found, result, `parity case ${c.id}`);
    }
  }
  console.log(`room oracle: ${lines.length} parity cases, ${overruns} baseline overruns in ${overran} cases ; ${probed} cases probed (the budget of room-oracle.js shouldProbe), ${((performance.now() - t0) / 1000).toFixed(1)} s`);
  assert.deepEqual(differ.slice(0, 50), [], `${differ.length} cases differ on the oracle build`);
  assert.ok(only !== null || probed > 100, `only ${probed} cases probed`);
});
