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
// keyed by export and `what`) or past its entry's `max_excess`. Every pair
// seen (and whether a probe of it trapped) is written, at exit, to
// FH_WASM_ORACLE_SEEN (a directory, empty at the start of a run; one file
// per test file) so that ci/room-oracle-check.mjs can fail on a baseline
// entry no run saw (stale) or a `"trap": true` entry that never trapped.
// FH_WASM_ORACLE_RECORD (a file): every violation is appended to it as a
// JSON line, with where it was seen, and none fails (for writing the
// baseline). FH_WASM_ORACLE_REQUIRE=1: fail when FH_WASM_ORACLE_MODULE is
// not set (CI's oracle lanes).

import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { appendFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, join } from "node:path";
import { fileURLToPath } from "node:url";
import { FhCore } from "../index.js";

export const ORACLE = process.env.FH_WASM_ORACLE_MODULE || undefined;
if (process.env.FH_WASM_ORACLE_REQUIRE === "1" && !ORACLE) {
  throw new Error("FH_WASM_ORACLE_REQUIRE=1 but FH_WASM_ORACLE_MODULE is not set: the room oracle would not run");
}
const SEEN = process.env.FH_WASM_ORACLE_SEEN;
const RECORD = process.env.FH_WASM_ORACLE_RECORD;

const BASELINE_PATH = fileURLToPath(new URL("../../tests/data/room-oracle-baseline.json", import.meta.url));
const key = (v) => `${v.export}\u0000${v.what}`;

/** The baseline's entries, by export and `what`. */
export function baseline() {
  const doc = JSON.parse(readFileSync(BASELINE_PATH, "utf8"));
  assert.equal(doc.version, 1, "room-oracle-baseline.json: version");
  // Empty since spec 021's PR-11 (SC-002), and it stays so: an overrun is a
  // bug to fix, never an entry to add.
  assert.deepEqual(doc.entries, [], "room-oracle-baseline.json: entries");
  const entries = new Map();
  for (const e of doc.entries) {
    assert.ok(typeof e.export === "string" && typeof e.what === "string", JSON.stringify(e));
    assert.deepEqual(Object.keys(e.max_excess).sort(), ["chicory", "node"], `max_excess: ${JSON.stringify(e)}`);
    for (const n of Object.values(e.max_excess)) assert.ok(Number.isSafeInteger(n) && n > 0, `max_excess (positive numbers of bytes): ${JSON.stringify(e)}`);
    assert.deepEqual(Object.keys(e).sort(), ["cause", "export", "fix_in", "max_excess", "trap", "what"], `fields: ${JSON.stringify(e)}`);
    assert.ok(typeof e.trap === "boolean" && typeof e.cause === "string" && typeof e.fix_in === "string", `trap, cause, fix_in: ${JSON.stringify(e)}`);
    assert.ok(!entries.has(key(e)), `room-oracle-baseline.json: ${e.export} / ${e.what} listed twice`);
    entries.set(key(e), e);
  }
  return entries;
}

let listed;
const seen = new Map();
let module_;
/** The SHA-256 of the loaded module, so the check can refuse files another build left. */
let digest;

/** The oracle module, compiled once. */
export function oracleModule() {
  if (module_ === undefined) {
    const bytes = readFileSync(ORACLE);
    module_ = new WebAssembly.Module(bytes);
    digest = createHash("sha256").update(bytes).digest("hex");
  }
  return module_;
}

/** A fresh instance of the oracle module. */
export const oracleCore = () => FhCore.fromModule(oracleModule());

/**
 * The exports the baseline lists as trapping when called with the emergency
 * block spent and memory full (`spent_block`) must be exactly `trapped`
 * (`{ export, error }`): one more is a new miss, one fewer is stale.
 */
export function checkSpentBlock(trapped) {
  if (RECORD) {
    for (const t of trapped) appendFileSync(RECORD, JSON.stringify({ spent_block: true, ...t }) + "\n");
    return;
  }
  const { spent_block: want } = JSON.parse(readFileSync(BASELINE_PATH, "utf8"));
  for (const e of want) {
    assert.deepEqual(Object.keys(e).sort(), ["export", "fix_in"], `spent_block: ${JSON.stringify(e)}`);
    assert.ok(typeof e.export === "string" && typeof e.fix_in === "string", `spent_block: ${JSON.stringify(e)}`);
  }
  assert.deepEqual(
    trapped.map((t) => t.export).sort(),
    want.map((e) => e.export).sort(),
    `the exports that trap with the emergency block spent are not the baseline's spent_block list:\n${trapped.map((t) => `${t.export}: ${t.error}`).join("\n")}`,
  );
}

/**
 * The violations the instance recorded since the last read (then cleared).
 * Not for an instance whose probe fired: the report allocates, and memory
 * has ended there.
 */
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
  if (!RECORD) listed ??= baseline();
  const found = violations(core);
  const fresh = [];
  for (const v of found) {
    assert.equal(v.dropped, undefined, `${where}: the oracle's table overflowed`);
    const k = key(v);
    if (!seen.has(k)) seen.set(k, { export: v.export, what: v.what, trapped: false });
    if (RECORD) appendFileSync(RECORD, JSON.stringify({ ...v, where }) + "\n");
    else if (!listed.has(k)) fresh.push(v);
    // An entry covers overruns up to its `max_excess` on this host.
    else if (v.excess > listed.get(k).max_excess.node) fresh.push(v);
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

/** Most crossings probed for one call (each probe replays it), besides those around each violation. */
export const PROBE_LIMIT = Number(process.env.FH_WASM_ORACLE_PROBES ?? 48);

/**
 * The crossings to probe of a call with `n`: every one when `n` is at
 * most PROBE_LIMIT; else the first, the last and PROBE_LIMIT - 2 evenly
 * spaced between, plus, for each violation `found`, the crossing that
 * first passed its ceiling and the two before it (`at`: crossings
 * counted then). Ascending, no duplicates.
 */
export function probePoints(n, found = []) {
  const points = new Set();
  if (n <= PROBE_LIMIT) {
    for (let k = 0; k < n; k++) points.add(k);
  } else {
    for (let i = 0; i < PROBE_LIMIT; i++) points.add(Math.round((i * (n - 1)) / (PROBE_LIMIT - 1)));
    for (const v of found) {
      for (const k of [v.at - 3, v.at - 2, v.at - 1]) if (Number.isInteger(k) && k >= 0 && k < n) points.add(k);
    }
  }
  return [...points].sort((a, b) => a - b);
}

/**
 * Classify the crossings of a call that overran its room. `replay(k)`
 * replays it on a fresh instance with the probe refusing crossing `k`
 * (and every later block past where memory then ended; `k < 0`: no
 * probe) and returns that instance. The crossings are counted on a fresh
 * replay without the probe, then each chosen crossing (`probePoints`) is
 * replayed: a trap means a block was allocated infallibly, a real miss;
 * a replay that did not trap must have refused its crossing (else the
 * call is not deterministic and the probe proved nothing). Returns the
 * crossings that trapped, how many were probed, of how many, and the
 * fresh replay's violations.
 */
export function probeCrossings(replay, where) {
  const fresh = replay(-1);
  assert.equal(fresh.poisoned, false, `${where}: the replay without a probe trapped`);
  const { n } = crossings(fresh);
  const found = violations(fresh);
  const points = probePoints(n, found);
  if (points.length < n) {
    console.log(`# room oracle: ${where}: ${n} crossings, ${points.length} probed (first, last, evenly spaced, and around each violation)`);
  }
  const traps = [];
  const blamed = [];
  for (const k of points) {
    const core = replay(k);
    if (core.poisoned) {
      const who = refusedIn(core.trapMessage);
      assert.ok(who, `${where}: crossing ${k} of ${n} trapped, but its error names no refused block (was the trap's own error replaced?): ${core.trapMessage}`);
      traps.push(k);
      blamed.push({ ...who, error: String(core.trapMessage) });
      continue;
    }
    assert.ok(crossings(core).probed, `${where}: the probe of crossing ${k} of ${n} did not fire (the replay took another path)`);
  }
  return { traps, blamed, probed: points.length, of: n, found };
}

/**
 * The export and `what` of the last block the probe refused before a
 * trap: the oracle writes `room oracle refused: <export> / <what>` on
 * stderr at each refusal, and the trap's message carries it (a replay
 * stores the error it caught as `core.trapMessage`). Undefined when the
 * message has no such line.
 */
export function refusedIn(message) {
  const lines = String(message ?? "").match(/room oracle refused: [^\n]*/g);
  if (!lines) return undefined;
  const m = /^room oracle refused: (.*?) \/ (.*)$/.exec(lines[lines.length - 1].trim());
  return m ? { export: m[1], what: m[2] } : undefined;
}

/** Calls probed per export and `what` in one process, besides any with a new largest excess. */
export const PROBE_CASES = Number(process.env.FH_WASM_ORACLE_PROBE_CASES ?? 8);
const probedCases = new Map();

/**
 * Whether to probe a call whose violations are `found`: while some
 * export and `what` among them has been probed in fewer than PROBE_CASES
 * calls, or the call passed one's largest excess probed so far (each
 * probe replays the call, so probing every overrunning call of 44,607
 * parity cases would take hours). Counts the call as probed.
 */
export function shouldProbe(found) {
  let probe = false;
  for (const v of found) {
    const p = probedCases.get(key(v)) ?? { calls: 0, excess: -1 };
    if (p.calls < PROBE_CASES || v.excess > p.excess) probe = true;
  }
  if (probe) {
    for (const v of found) {
      const p = probedCases.get(key(v)) ?? { calls: 0, excess: -1 };
      probedCases.set(key(v), { calls: p.calls + 1, excess: Math.max(p.excess, v.excess) });
    }
  }
  return probe;
}

/** The baseline entry of `v` (or undefined). */
export function listedEntry(v) {
  listed ??= baseline();
  return listed.get(key(v));
}

/**
 * Record a probe's findings (FH_WASM_ORACLE_RECORD) and fail on a trap
 * whose export and `what` (the last refusal before it) the baseline does
 * not list as a trap.
 */
export function checkProbe(found, result, where) {
  const blame = new Map();
  result.traps.forEach((k, i) => {
    const b = result.blamed[i];
    const e = blame.get(key(b)) ?? { export: b.export, what: b.what, traps: [], error: b.error };
    e.traps.push(k);
    blame.set(key(b), e);
  });
  if (RECORD) {
    // A fresh instance's first call also pays for what a used one already
    // holds, so a case replayed alone can overrun by more.
    for (const v of result.found) appendFileSync(RECORD, JSON.stringify({ ...v, where: `${where} (a fresh instance)`, fresh: true }) + "\n");
    for (const v of found) appendFileSync(RECORD, JSON.stringify({ probe: true, export: v.export, what: v.what, traps: blame.get(key(v))?.traps ?? [], error: blame.get(key(v))?.error, probed: result.probed, of: result.of, where }) + "\n");
    for (const b of blame.values()) if (!found.some((v) => key(v) === key(b))) appendFileSync(RECORD, JSON.stringify({ probe: true, export: b.export, what: b.what, traps: b.traps, error: b.error, probed: result.probed, of: result.of, where, unreported: true }) + "\n");
    for (const b of blame.values()) seen.set(key(b), { export: b.export, what: b.what, trapped: true });
    return;
  }
  for (const b of blame.values()) {
    seen.set(key(b), { export: b.export, what: b.what, trapped: true });
    const e = listedEntry(b);
    assert.ok(e && e.trap === true, `${where}: ${b.export} / ${b.what} traps when memory ends there (crossings ${b.traps.join(", ")} of ${result.of}): a real miss not in the baseline as one; the first: ${b.error}`);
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
  if (!SEEN || !ORACLE || digest === undefined) return; // The oracle never ran.
  mkdirSync(SEEN, { recursive: true });
  const part = basename(process.argv[1] ?? "node").replace(/[^A-Za-z0-9.-]/g, "_");
  writeFileSync(join(SEEN, `node-${part}.json`), JSON.stringify({ module: digest, entries: [...seen.values()] }, null, 1) + "\n");
});
