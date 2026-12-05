# fair-bioheaders-tools-wasm (`fhcore_wasm.wasm`)

The FAIR-bioHeaders engine as one WebAssembly module, for JavaScript (Node,
browsers) and the JVM (Chicory, pure Java: no native library). Tools#249,
[specs/017-wasm-core](../../specs/017-wasm-core/spec.md); the interface is
[contracts/wasm-interface.md](../../specs/017-wasm-core/contracts/wasm-interface.md).

Bytes in, JSON out. The module never touches a file: the host passes whole
inputs or feeds a stream in chunks. The semantics are the C ABI's: a verdict,
a reference raise or an engine limit is a successful call with a `status`, a
call failure carries an `FH_E_*` code, and the divergence markers
(`reference_raises`, `inexact`, `raised.exact`) are result fields. JSON names
follow the PyO3 dictionaries. **Wasm interface 0.1**, which is separate from the
C ABI version. Nothing is published yet; the npm and Maven names below are
provisional.

## Exports (0.1)

- Verify and validate: on whole inputs (`fh_verify_bytes`) or chunked
  (`fh_stream_new/feed/finish`).
- The FHGFF3 header report (`fh_gff3_header_report`).
- Strip (`fh_strip_bytes`).
- Engine options and info (`fh_engine_new/info`).
- `fh_container_for_name`.

## Building

This crate is its **own Cargo workspace**, excluded from the main one. Its
lockfile, release profile and the bytecount patch below never touch
`libfhcore`, the PyO3 wheels or their notices. `tests/lockfile.rs` keeps every
package the two lockfiles share at the same version.

```bash
rustup target add wasm32-wasip1
cd crates/fair-bioheaders-tools-wasm
CARGO_TARGET_DIR=$PWD/../../target cargo build --locked --target wasm32-wasip1 --release
# -> target/wasm32-wasip1/release/fhcore_wasm.wasm at the repository root (where java/pom.xml looks)
```

- **The target is `wasm32-wasip1`, but no WASI runtime is used.** Each host
  supplies the module's 15 preview1 imports itself: randomness for hash seeds,
  the clock, and `fd_write` to fds 1 and 2, captured as panic messages. Files,
  directories and the environment are refused, and there are no preopens.
  `wasm32-unknown-unknown` would import wasm-bindgen's JavaScript glue through
  getrandom (research R1).
- **No SIMD.** The module validates with exactly rustc's default Wasm features,
  which Chicory 1.7 supports on Java 17+ (research R7). bytecount 0.6.9
  compiles SIMD128 on every wasm32 build. `vendor/bytecount` is the published
  0.6.9 with its three wasm32 `cfg`s also requiring
  `target_feature = "simd128"` (and a lint table), applied with
  `[patch.crates-io]`. Drop it once upstream gates the path.
- **Size and speed.** sha2's `force-soft-compact` and `opt-level = "s"` keep the
  hot functions small enough for HotSpot to JIT once Chicory compiles them to
  JVM bytecode: 61 MiB/s, against 7.6 MiB/s without them (research R6).

## JavaScript (`js/`)

`index.js` is a plain ES module with no dependencies; `index.d.ts` holds the
types.

```js
import { FhCore } from "./index.js";
const core = await FhCore.load(await (await fetch("fhcore.wasm")).arrayBuffer());
const engine = core.engine();               // or core.engine({ profile, limits, raise_limits, draft_lanes })
const report = engine.verify(bytes);        // { outcome, checksum, metadata, ... }; report.json is the exact text
const streamed = await engine.verifyChunks(fs.createReadStream(path));
const hr = engine.headerReport("input.gff3", gff, { label: "genome.fa", bytes: genome });
```

A trap (an engine panic) raises `FhError` with code 9 and the panic message.
After that the instance is `poisoned`, so load a new one.

## JVM (`java/`)

A Maven project for Java 17+, with Chicory 1.7.5 (runtime and compiler). The
jar carries the module as a resource.

```java
FhCore core = FhCore.load();                  // the bundled module, compiled to JVM bytecode (cached per JVM)
try (FhEngine engine = core.engine()) {
    String report = engine.verify(bytes);     // JSON
    String streamed = engine.verify(inputStream, FhCore.OP_VERIFY, FhCore.C_AUTO, 1 << 20);
}
```

An instance is single-threaded, so use one per thread.

## Tests

1. `cargo test --release` (native) runs `tests/parity_cases.rs`. It needs
   `FH_SPEC_V060` and `FH_SPEC_34BBE21A`, as the engine's tests do. With
   `FH_WASM_CASES=<file>` it writes more than 9,000 cases with their native
   results.
2. **Node.** In `js/`, run `FH_WASM_MODULE=... FH_WASM_CASES=... node --test test/*.test.js`.
   - `FH_WASM_FAULT_MODULE` points at a `--features fault-injection` build, for
     the trap test.
3. **Chicory.** In `java/`, run `mvn test -Dfhcore.wasm=... -Dfhcore.cases=...`.
   - `-Dfhcore.faultModule` enables the trap test.

Each harness replays every case and requires the identical `rc`, JSON bytes
and binary output, then writes a receipt. CI is `.github/workflows/wasm.yml`.
