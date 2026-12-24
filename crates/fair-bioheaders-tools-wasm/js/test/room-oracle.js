// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The room oracle's host side (specs/021 research R-01, FR-014, SC-002).
// FH_WASM_ORACLE_MODULE is a build with the `room-oracle` feature: its
// allocator records each reservation of room that the call then overran
// (live bytes above the bytes live at the reservation plus the room), and
// `fh_test_room_report` hands those over as JSON lines, then clears them.
//
// `check(core, where)` reads them after a parity case or a sweep step and
// fails on any not listed in the baseline (tests/data/room-oracle-baseline.json,
// keyed by export and `what`). Every pair seen is written, at exit, to
// FH_WASM_ORACLE_SEEN (a directory) so that ci/room-oracle-check.mjs can
// fail on a baseline entry no run saw (stale). FH_WASM_ORACLE_RECORD (a
// file): every violation is appended to it as a JSON line, with where it
// was seen, and none fails (for writing the baseline).

import assert from "node:assert/strict";
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";
import { FhCore } from "../index.js";

export const ORACLE = process.env.FH_WASM_ORACLE_MODULE;
const SEEN = process.env.FH_WASM_ORACLE_SEEN;
const RECORD = process.env.FH_WASM_ORACLE_RECORD;

const BASELINE_PATH = fileURLToPath(new URL("../../tests/data/room-oracle-baseline.json", import.meta.url));
const key = (v) => `${v.export}\u0000${v.what}`;

/** The baseline's entries, by export and `what`. */
export function baseline() {
  const doc = JSON.parse(readFileSync(BASELINE_PATH, "utf8"));
  assert.equal(doc.version, 1, "room-oracle-baseline.json: version");
  const entries = new Map();
  for (const e of doc.entries) {
    assert.ok(typeof e.export === "string" && typeof e.what === "string", JSON.stringify(e));
    assert.ok(e.max_excess === null || Number.isSafeInteger(e.max_excess), `max_excess: ${JSON.stringify(e)}`);
    assert.ok(typeof e.trap === "boolean" && typeof e.cause === "string" && typeof e.fix_in === "string", `trap, cause, fix_in: ${JSON.stringify(e)}`);
    assert.ok(!entries.has(key(e)), `room-oracle-baseline.json: ${e.export} / ${e.what} listed twice`);
    entries.set(key(e), e);
  }
  return entries;
}

let listed;
const seen = new Map();
let module_;

/** The oracle module, compiled once. */
export function oracleModule() {
  module_ ??= new WebAssembly.Module(readFileSync(ORACLE));
  return module_;
}

/** A fresh instance of the oracle module. */
export const oracleCore = () => FhCore.fromModule(oracleModule());

/** The violations the instance recorded since the last read (then cleared). */
export function violations(core) {
  // The count first: it allocates nothing, so a step that left memory full
  // is read safely when there is nothing to report.
  if (core.rawNumber("fh_test_room_violations") === 0) return [];
  const r = core.raw("fh_test_room_report");
  assert.equal(r.rc, 0, r.json);
  return r.json
    .split("\n")
    .filter((l) => l.length > 0)
    .map((l) => JSON.parse(l));
}

/**
 * Read the instance's violations and fail on any not in the baseline (a
 * poisoned instance is skipped: its trap fails its test already).
 * Returns the violations read.
 */
export function check(core, where) {
  if (core.poisoned) return [];
  listed ??= baseline();
  const found = violations(core);
  const fresh = [];
  for (const v of found) {
    assert.equal(v.dropped, undefined, `${where}: the oracle's table overflowed`);
    const k = key(v);
    seen.set(k, { export: v.export, what: v.what });
    if (RECORD) appendFileSync(RECORD, JSON.stringify({ ...v, where }) + "\n");
    else if (!listed.has(k)) fresh.push(v);
    // An entry covers overruns up to its `max_excess` (null: any).
    else if (listed.get(k).max_excess !== null && v.excess > listed.get(k).max_excess) fresh.push(v);
  }
  if (fresh.length > 0) {
    assert.fail(
      `${where}: room overrun not in the baseline, or past its entry's max_excess (tests/data/room-oracle-baseline.json):\n` +
        fresh.map((v) => JSON.stringify(v)).join("\n"),
    );
  }
  return found;
}

/** Set the probe (`k < 0`: off); the crossings count from 0 again. */
export const setProbe = (core, k) => core.rawVoid("fh_test_room_probe", k);

/** Crossings since the probe was set, and whether the probe refused one. */
export function crossings(core) {
  const v = core.rawNumber("fh_test_room_crossings");
  return { n: Math.floor(v / 2), probed: (v & 1) === 1 };
}

/** Most crossings probed for one case (each probe replays it). */
export const PROBE_LIMIT = Number(process.env.FH_WASM_ORACLE_PROBES ?? 48);

/**
 * Classify the crossings of a call that overran its room: `replay(k)`
 * replays it on a fresh instance with the probe refusing crossing `k` and
 * returns that instance. A trap means the block was allocated infallibly:
 * a real miss (it traps when memory ends there). Returns the crossings
 * that trapped and how many were probed.
 */
export function probeCrossings(n, replay) {
  const traps = [];
  const probed = Math.min(n, PROBE_LIMIT);
  for (let k = 0; k < probed; k++) {
    const core = replay(k);
    if (core.poisoned) traps.push(k);
  }
  return { traps, probed, of: n };
}

/** The baseline entry of `v` (or undefined). */
export function listedEntry(v) {
  listed ??= baseline();
  return listed.get(key(v));
}

/** Record a probe's findings (FH_WASM_ORACLE_RECORD) and fail on a trap in an entry not listed as one. */
export function checkProbe(found, result, where) {
  for (const v of found) {
    if (RECORD) appendFileSync(RECORD, JSON.stringify({ probe: true, export: v.export, what: v.what, ...result, where }) + "\n");
    else if (result.traps.length > 0) {
      const e = listedEntry(v);
      assert.ok(e && e.trap === true, `${where}: ${v.export} / ${v.what} traps when memory ends at its room (crossings ${result.traps.join(", ")} of ${result.of}): a real miss not in the baseline as one`);
    }
  }
}

// The sweeps' instances, checked one step at a time: a sweep makes a new
// instance per step (each may hold most of 4 GiB), so the instances of a
// step are checked and dropped when the next is made, or by `checkStep`.
const tracked = [];

/** Check and forget every instance `track` holds. */
export function checkStep(where) {
  while (tracked.length > 0) {
    const { core, made } = tracked.shift();
    check(core, `${where} (instance made at ${made})`);
  }
}

/** Track a sweep's instance for the oracle (a no-op without it). */
export function track(core, made) {
  if (ORACLE) tracked.push({ core, made });
  return core;
}

process.on("exit", () => {
  if (!SEEN || !ORACLE) return;
  mkdirSync(SEEN, { recursive: true });
  const part = basename(process.argv[1] ?? "node").replace(/[^A-Za-z0-9.-]/g, "_");
  writeFileSync(join(SEEN, `node-${part}-${process.pid}.json`), JSON.stringify([...seen.values()], null, 1) + "\n");
});
