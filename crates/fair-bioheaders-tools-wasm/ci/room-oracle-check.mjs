// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The room oracle's baseline may only shrink (specs/021 R-01, SC-002).
// After the oracle lanes, every baseline entry must have been seen by some
// process of the run: the Node lane (js/test/room-oracle.js) and the
// Chicory lane (RoomOracle.java) each write what they saw to a directory,
// `node-*.json` and `java-*.json`. An entry neither saw is stale: delete
// it. An entry listed as trapping (`"trap": true`) must have trapped under
// the probe in some run, or it is no longer a trap. `--require node,java`
// fails when a lane wrote nothing (it did not run the oracle).
//
//   node ci/room-oracle-check.mjs <seen-dir> [--require node,java] [--baseline path]

import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const args = process.argv.slice(2);
let dir;
let require = [];
let path = fileURLToPath(new URL("../tests/data/room-oracle-baseline.json", import.meta.url));
for (let i = 0; i < args.length; i++) {
  if (args[i] === "--require") require = args[++i].split(",").filter((s) => s.length > 0);
  else if (args[i] === "--baseline") path = args[++i];
  else if (dir === undefined) dir = args[i];
  else {
    console.error(`unexpected argument ${args[i]}`);
    process.exit(2);
  }
}
if (!dir) {
  console.error("usage: node ci/room-oracle-check.mjs <seen-dir> [--require node,java] [--baseline path]");
  process.exit(2);
}
const key = (e) => `${e.export}\u0000${e.what}`;
let files = [];
try {
  files = readdirSync(dir).filter((f) => f.endsWith(".json"));
} catch {
  // No directory: no lane wrote anything.
}
let failed = false;
if (files.length === 0) {
  console.error(`${dir}: no oracle run wrote what it saw (was FH_WASM_ORACLE_MODULE / -Dfhcore.oracleModule set?)`);
  process.exit(1);
}
for (const lane of require) {
  if (!files.some((f) => f.startsWith(`${lane}-`))) {
    console.error(`${dir}: the ${lane} lane wrote nothing: it did not run the room oracle`);
    failed = true;
  }
}
const seen = new Map();
for (const f of files) {
  for (const e of JSON.parse(readFileSync(join(dir, f), "utf8"))) {
    const k = key(e);
    seen.set(k, { trapped: (seen.get(k)?.trapped ?? false) || e.trapped === true });
  }
}
const baseline = JSON.parse(readFileSync(path, "utf8"));
console.log(`room oracle: ${files.length} processes (${files.join(", ")}), ${seen.size} overrun entries seen, ${baseline.entries.length} in the baseline`);
for (const e of baseline.entries) {
  if (!seen.has(key(e))) {
    console.error(`stale baseline entry (no overrun seen; delete it): ${e.export} / ${e.what}`);
    failed = true;
  } else if (e.trap === true && !seen.get(key(e)).trapped) {
    console.error(`baseline entry listed as a trap never trapped under the probe (set "trap": false): ${e.export} / ${e.what}`);
    failed = true;
  }
}
process.exit(failed ? 1 : 0);
