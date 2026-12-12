// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Part 2 of api.test.js's memory sweeps (strip, whole and chunked), in its own file so that
// `node --test` runs the sweeps in parallel; api.test.js holds them.

import "./api.test.js";
