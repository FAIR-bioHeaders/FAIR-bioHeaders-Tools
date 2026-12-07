# @fair-bioheaders/core

The FAIR-bioHeaders Rust engine as one WebAssembly module, for Node 20+ and
browsers: verify and validate FAIR-bioHeaders files (FHR, FHP, FHT, FHGFF3),
read the FHGFF3 header report and strip header blocks, with the same results as
the Rust engine, the C ABI and the Python bindings. No dependencies and no
native code.

```js
import { FhCore } from "@fair-bioheaders/core";

const core = await FhCore.load();           // the bundled fhcore.wasm
const engine = core.engine();
const report = engine.verify(bytes);        // { outcome, checksum, metadata, ... }
const streamed = await engine.verifyChunks(fs.createReadStream(path));
```

`FhCore.load()` reads `fhcore.wasm` from beside `index.js` (from disk under
Node, with `fetch` in a browser; bundlers copy it as an asset). Pass a
`WebAssembly.Module` or the module's bytes to load it from elsewhere.

The calling convention, limits, streaming and strip APIs are documented in the
crate README:
<https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/tree/main/crates/fair-bioheaders-tools-wasm>.

## Licence

MPL-2.0 (`LICENSE`). The module is compiled from the FAIR-bioHeaders engine
and the Rust crates listed, with their licence texts, in
`THIRD-PARTY-LICENSES.yaml` (texts the crates do not ship come from
`THIRD-PARTY-LICENSES-SUPPLEMENT.json`), and includes CPython's HTML entity
table (`CPYTHON-3.13.16-LICENSE.txt`).
