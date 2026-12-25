// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// ci/room-oracle-check.mjs, the stale check of the room oracle's baseline
// (specs/021 R-01), on made-up lane outputs.

import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const CHECK = fileURLToPath(new URL("../../ci/room-oracle-check.mjs", import.meta.url));
const entry = (name, trapped = false) => ({ export: name, what: "a room", trapped });

/** Run the check on `files` (name to content, a string as it is) against `entries` (name to trap). */
function check(files, entries, ...args) {
  const dir = mkdtempSync(join(tmpdir(), "room-oracle-check-"));
  const baseline = `${dir}-baseline`;
  try {
    for (const [name, content] of Object.entries(files)) writeFileSync(join(dir, name), typeof content === "string" ? content : JSON.stringify(content));
    writeFileSync(baseline, JSON.stringify({ version: 1, entries: Object.entries(entries).map(([name, trap]) => ({ export: name, what: "a room", trap })) }));
    const r = spawnSync(process.execPath, [CHECK, dir, "--baseline", baseline, ...args], { encoding: "utf8" });
    return { status: r.status, out: r.stdout + r.stderr };
  } finally {
    rmSync(dir, { recursive: true, force: true });
    rmSync(baseline, { force: true });
  }
}

const node = { module: "m1", entries: [entry("a")] };
const java = { module: "m1", entries: [entry("b", true)] };
const BOTH = ["--require", "node,java"];

test("both lanes: every entry seen by either passes", () => {
  const r = check({ "node-x.json": node, "java-x.json": java }, { a: false, b: true }, ...BOTH);
  assert.equal(r.status, 0, r.out);
});

test("both lanes: an entry neither saw is stale", () => {
  const r = check({ "node-x.json": node, "java-x.json": java }, { a: false, c: false }, ...BOTH);
  assert.equal(r.status, 1);
  assert.match(r.out, /stale baseline entry .*: c \/ a room/);
});

test("both lanes: a trap entry that never trapped fails", () => {
  const r = check({ "node-x.json": node, "java-x.json": java }, { a: true }, ...BOTH);
  assert.equal(r.status, 1);
  assert.match(r.out, /never trapped/);
});

test("one lane: no entry is called stale, and --require fails", () => {
  const alone = check({ "node-x.json": node }, { a: false, b: true });
  assert.equal(alone.status, 0, alone.out);
  assert.match(alone.out, /the java lane wrote nothing: stale entries and traps are not checked/);
  const required = check({ "node-x.json": node }, { a: false, b: true }, ...BOTH);
  assert.equal(required.status, 1);
  assert.match(required.out, /the java lane wrote nothing: it did not run/);
  assert.doesNotMatch(required.out, /delete it/);
});

test("files another build left are refused", () => {
  const old = { module: "m0", entries: [entry("c")] };
  const r = check({ "node-x.json": node, "node-old.json": old, "java-x.json": java }, { a: false, c: false }, ...BOTH);
  assert.equal(r.status, 1);
  assert.match(r.out, /2 different oracle modules/);
  const before = check({ "node-x.json": [entry("a")], "java-x.json": java }, { a: false }, ...BOTH);
  assert.equal(before.status, 1);
  assert.match(before.out, /not what an oracle lane writes/);
});

test("a file no lane writes is refused with advice, not a stack trace", () => {
  for (const bad of ['{"module": "m1", "entr', "null", '{"module": "m1", "entries": [null]}', '{"module": "m1", "entries": [{}]}']) {
    const r = check({ "node-x.json": bad, "java-x.json": java }, { b: true }, ...BOTH);
    assert.equal(r.status, 1, bad);
    assert.match(r.out, /not what an oracle lane writes .*empty the directory/, bad);
    assert.doesNotMatch(r.out, /Error:/, bad);
  }
});

test("an empty directory fails", () => {
  assert.equal(check({}, { a: false }).status, 1);
});
