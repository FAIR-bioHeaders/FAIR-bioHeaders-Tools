// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Part 8 of api.test.js's memory sweeps (the gzip decoder's memory, Tools#310), in its own file so that
// `node --test` runs the sweeps in parallel; api.test.js holds them.

import "./api.test.js";
