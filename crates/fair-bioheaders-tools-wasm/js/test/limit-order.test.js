// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Tools#319 in the module: a header block over both header_bytes and
// in_memory_decompressed_bytes reports the limit crossed first in byte order
// (header byte H + 1 against floor(M / 3) + 1; header_bytes on a tie),
// however it is split. Every stream is fed pieces of every size from 1 byte
// to the whole input, plain and gzip, and every whole-input call is made, at
// limits where the header limit is crossed first, where the in-memory one
// is, and where one byte crosses both. FH_WASM_MODULE (required with
// FH_WASM_REQUIRE=1).

import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { FhCore } from "../index.js";

const MODULE = process.env.FH_WASM_MODULE;
const REQUIRE = process.env.FH_WASM_REQUIRE === "1";
const HEADER = "LIMIT.header-bytes";
const MEMORY = "LIMIT.in-memory-decompressed-bytes";
const utf8 = (s) => new TextEncoder().encode(s);

const FHR = utf8(
  "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\nschemaVersion: '2.1'\ngenome: G\ntaxon:\n" +
    "  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606\nversion: '1'\n" +
    "metadataAuthor:\n- name: A\nassemblyAuthor:\n- name: B\ndateCreated: '2022-03-21'\nmasking: soft-masked\n",
);

// A short header line, a 1,100-byte one of letters (not very compressible), a record.
function fasta() {
  let x = 7n;
  const letters = [];
  for (let i = 0; i < 1091; i++) {
    x = (x * 6364136223846793005n + 1442695040888963407n) & 0xffffffffffffffffn;
    letters.push(97 + Number((x >> 33n) % 26n));
  }
  return Buffer.concat([Buffer.from(";~short: x\n;~note: "), Buffer.from(letters), Buffer.from("\n>s\nACGT\n")]);
}

test("required inputs are present (FH_WASM_REQUIRE)", { skip: !REQUIRE }, () => {
  assert.ok(MODULE, "FH_WASM_MODULE is not set");
});

test("the first limit crossed, in byte order, however the input is split (Tools#319)", { skip: !MODULE }, () => {
  const core = FhCore.fromModule(new WebAssembly.Module(readFileSync(MODULE)));
  const ok = (r) => {
    assert.equal(r.rc, 0, r.json);
    return r;
  };
  const plain = fasta();
  for (const [header, memory, want] of [
    [300, 2700, HEADER], // header byte 301, in-memory byte 901
    [900, 900, MEMORY], // in-memory byte 301, header byte 901
    [300, 900, HEADER], // both at byte 301
    [300, 899, MEMORY], // in-memory byte 300
    [300, 903, HEADER], // in-memory byte 302
  ]) {
    const other = want === HEADER ? MEMORY : HEADER;
    const e = ok(core.raw("fh_engine_new", utf8(JSON.stringify({ limits: { header_bytes: header, in_memory_decompressed_bytes: memory } })))).handle;
    const check = (r, what) => {
      assert.equal(r.rc, 0, `${what}: ${r.json}`);
      assert.ok(r.json.includes(want) && !r.json.includes(other), `${what}: ${r.json}`);
    };
    // A stream: new, feed each piece until a verdict, finish.
    const stream = (what, n, data, open, feed, finish, stop) => {
      const s = ok(open());
      try {
        for (let i = 0; i < data.length; i += n) {
          const f = ok(feed(s.handle, data.subarray(i, i + n)));
          if (stop(JSON.parse(f.json))) break;
        }
        check(finish(s.handle), `${what}, pieces of ${n}`);
      } finally {
        core.rawVoid("fh_stream_free", s.handle);
      }
    };
    for (const [transport, data] of [["plain", plain], ["gzip", gzipSync(plain)]]) {
      const ctx = `${transport}, header_bytes ${header}, memory ${memory}`;
      for (const op of [0, 1]) check(core.raw("fh_verify_bytes", e, op, 1, data), `verify ${op} ${ctx}`);
      check(core.raw("fh_strip_bytes", e, 1, data), `strip ${ctx}`);
      check(core.raw("fh_seqcol_bytes", e, data), `seqcol ${ctx}`);
      check(core.raw("fh_vital_stats_bytes", e, data), `vitalStats ${ctx}`);
      check(core.raw("fh_combine_bytes", e, 5, FHR, 1, data), `combine ${ctx}`);
      check(core.raw("fh_convert_bytes", e, 1, data, 5), `convert ${ctx}`);
      for (let n = 1; n <= data.length; n++) {
        for (const op of [0, 1]) {
          stream(`stream ${op} ${ctx}`, n, data,
            () => core.raw("fh_stream_new", e, op, 1),
            (s, p) => core.raw("fh_stream_feed", s, p),
            (s) => core.raw("fh_stream_finish", s),
            (p) => p.progress === "complete");
        }
        // The strip stream: each piece's unconsumed rest is fed again.
        {
          const s = ok(core.raw("fh_strip_stream_new", e, 1));
          try {
            chunks: for (let i = 0; i < data.length; i += n) {
              let rest = data.subarray(i, i + n);
              while (rest.length > 0) {
                const p = JSON.parse(ok(core.raw("fh_strip_stream_feed", s.handle, rest)).json);
                if (p.progress === "rejected") break chunks;
                rest = rest.subarray(p.consumed);
              }
            }
            check(core.raw("fh_strip_stream_finish", s.handle), `strip stream ${ctx}, pieces of ${n}`);
          } finally {
            core.rawVoid("fh_stream_free", s.handle);
          }
        }
        stream(`seqcol stream ${ctx}`, n, data,
          () => core.raw("fh_seqcol_stream_new", e),
          (s, p) => core.raw("fh_seqcol_stream_feed", s, p),
          (s) => core.raw("fh_seqcol_stream_finish", s),
          (p) => p.progress === "rejected");
        stream(`vitalStats stream ${ctx}`, n, data,
          () => core.raw("fh_vital_stats_stream_new", e),
          (s, p) => core.raw("fh_vital_stats_stream_feed", s, p),
          (s) => core.raw("fh_vital_stats_stream_finish", s),
          (p) => p.progress === "complete");
        stream(`convert stream ${ctx}`, n, data,
          () => core.raw("fh_convert_stream_new", e, 1, 5),
          (s, p) => core.raw("fh_convert_stream_feed", s, p),
          (s) => core.raw("fh_convert_stream_finish", s),
          (p) => p.progress === "complete");
        // The combine stream rejects in its first pass, at a hash or its end.
        {
          const s = ok(core.raw("fh_combine_stream_new", e, 5, FHR, 1));
          try {
            for (let i = 0; i < data.length; i += n) {
              const p = JSON.parse(ok(core.raw("fh_combine_stream_hash", s.handle, data.subarray(i, i + n))).json);
              if (p.progress === "rejected") break;
            }
            ok(core.raw("fh_combine_stream_hash_end", s.handle));
            check(core.raw("fh_combine_stream_finish", s.handle), `combine stream ${ctx}, pieces of ${n}`);
          } finally {
            core.rawVoid("fh_stream_free", s.handle);
          }
        }
      }
    }
    core.rawVoid("fh_engine_free", e);
  }
});
