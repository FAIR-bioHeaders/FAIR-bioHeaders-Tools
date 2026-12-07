// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Smoke test of the packed npm package, installed in an empty project:
//   npm install /path/fair-bioheaders-core-X.Y.Z.tgz
//   node smoke.mjs X.Y.Z valid.fhr.fasta
// Imports the package by name, loads the bundled module with no argument,
// and verifies a valid checksum-stamped file.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { FhCore } from "@fair-bioheaders/core";

const [version, file] = process.argv.slice(2);
const core = await FhCore.load();
const engine = core.engine();
const info = engine.info();
assert.equal(info.engine_version, version, "engine version");
const report = engine.verify(readFileSync(file));
assert.equal(report.outcome, "valid", report.json);
assert.equal(report.checksum.matches, true, report.json);
console.log(`@fair-bioheaders/core ${version}: engine ${info.engine_version}, Wasm interface ${info.wasm_interface}, ${file} valid`);
