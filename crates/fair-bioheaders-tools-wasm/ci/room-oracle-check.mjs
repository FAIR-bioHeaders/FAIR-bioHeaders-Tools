// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// The room oracle's baseline may only shrink (specs/021 R-01, SC-002):
// after the Node oracle lane, every baseline entry must have been seen by
// some process of the run (js/test/room-oracle.js writes what each saw to
// FH_WASM_ORACLE_SEEN). An entry nothing saw is stale: delete it. An entry
// only the Chicory lane reaches says so (`"seen_by": "chicory"`) and is not
// checked here.
//
//   node ci/room-oracle-check.mjs <seen-dir> [baseline]

import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const [dir, path = fileURLToPath(new URL("../tests/data/room-oracle-baseline.json", import.meta.url))] = process.argv.slice(2);
if (!dir) {
  console.error("usage: node ci/room-oracle-check.mjs <seen-dir> [baseline]");
  process.exit(2);
}
const key = (e) => `${e.export}\u0000${e.what}`;
const files = readdirSync(dir).filter((f) => f.endsWith(".json"));
if (files.length === 0) {
  console.error(`${dir}: no oracle run wrote what it saw (was FH_WASM_ORACLE_MODULE set?)`);
  process.exit(1);
}
const seen = new Set();
for (const f of files) for (const e of JSON.parse(readFileSync(join(dir, f), "utf8"))) seen.add(key(e));
const baseline = JSON.parse(readFileSync(path, "utf8"));
const stale = baseline.entries.filter((e) => e.seen_by !== "chicory" && !seen.has(key(e)));
console.log(`room oracle: ${files.length} processes, ${seen.size} overrun entries seen, ${baseline.entries.length} in the baseline`);
for (const e of stale) console.error(`stale baseline entry (no overrun seen; delete it): ${e.export} / ${e.what}`);
process.exit(stale.length > 0 ? 1 : 0);
