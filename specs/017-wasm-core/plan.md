# Implementation Plan: WebAssembly build of the core (first slice)

**Branch**: `p14-wasm` | **Date**: 2026-12-04 | **Spec**: [spec.md](spec.md) | **Research**: [research.md](research.md) | **Contract**: [contracts/wasm-interface.md](contracts/wasm-interface.md)

## Summary

One Tools PR. It adds a new crate, `crates/fair-bioheaders-tools-wasm`, which
is its own Cargo workspace:

- `src/api.rs`: safe projections of the engine results to JSON, compiled
  natively too;
- `src/abi.rs`: the wasm32 exports: memory, handles and results;
- `js/`: the JavaScript host;
- `java/`: the Chicory host;
- `tests/parity_cases.rs`: the native case generator;
- `tests/lockfile.rs`: the version-drift guard;
- `vendor/bytecount`: the SIMD gate;
- `.github/workflows/wasm.yml`: CI.

The engine, the C ABI and PyO3 are untouched. The main workspace gains one
`exclude` line.

Later work, each its own PR:

- **Slice 1b (Tools, PR 2):** the chunked strip: the engine's additive
  `Engine::stripper` (push form of `strip_reader`), Wasm interface 0.2
  `fh_strip_stream_*`, both hosts, parity at many chunk sizes and a
  bounded-memory test past each runtime's single-call limit (research R9).
- **Slice 2 (Tools):** SeqCol, vitalStats, combine/convert,
  parent links on bytes, and FHGM, all through the same parity pattern.
  Done: 2a SeqCol and vitalStats (0.3), 2b combine and convert (0.4),
  2c parent links on bytes (0.6, `fh_verify_parent_links`), FHGM on
  bytes (0.7, `fh_fhgm_check_models`, T013d), and a chunked vitalStats
  (0.8, `fh_vital_stats_stream_*`, T013e: the engine's windowed reader as
  a push state machine), and a chunked combine (0.9,
  `fh_combine_stream_*`, T013f: both passes of `combine_path` as push
  state machines, the host feeding the sequence twice), and a chunked
  convert (0.10, `fh_convert_stream_*`, T013h: the verify stream, its
  memory now bounded and reserved, with convert's writer at its finish).
- **Release (Tools, T014):** notices for the Wasm workspace; the module, the
  npm package and the Maven jars built by `packaging/build.sh`, checked
  (`engine_release.py check-wasm`) and run installed in `wasm.yml`, and
  attached and attested by `release.yml`; `FhCore.load()` on the module
  translated at build time (research R10). Publishing to npm and Maven
  Central stays with the maintainers.
- **Tools-Java and Tools-JavaScript:** depend on the packages and replace their
  rule implementations, keeping their CLIs and conformance suites.

## Design

- **Handles.** A thread-local `BTreeMap<u32, Object>` holds engines, streams,
  finished streams and results. Ids increase and are never reused. Every
  export checks the kind of the object.
- **One way to finish a call.** `emit` turns a `Result<(json, data, handle),
  Failure>` into a result object, so every fallible export finishes the same
  way.
- **The same code natively and in Wasm.** `api.rs` holds all the semantics,
  and `abi.rs` only moves bytes. The native generator calls `api.rs`
  directly, so a Wasm/native difference can only come from code generation,
  the boundary or the host. Those are exactly what the replay tests.
- **Field-complete projections.** Engine structs are destructured without
  `..`, so a new field fails to compile until it is projected.
- **Hosts.** Each host carries its own preview1 shims and stderr capture, and
  maps a trap to `FH_E_INTERNAL` and a poisoned instance. The Java host caches
  the Chicory-compiled machine factory per module.

## Technical Context

**Language/Version**: Rust 2024 (MSRV 1.85; builds use the pinned 1.100.0), JavaScript (ES2022, Node 20+), Java 17+.
**Dependencies**:
- No new Rust crates. Patched: bytecount 0.6.9 (vendored). Feature: sha2 `force-soft-compact` (Wasm workspace only).
- Java: Chicory 1.7.5 (runtime and compiler; Apache-2.0). Test scope: JUnit 5 and Jackson.
- JavaScript: none.

**Testing**:
- `cargo test --release` in the crate: the native cases and the lockfile guard.
- `node --test js/test/*.test.js`: parity and API.
- `mvn verify` in `java/` on Java 17 and 21: parity and API.
- `wasm-tools validate` with the default features only, plus an import allowlist.
- `cargo deny`.

**Performance**: about 288 MiB/s under Node and 72 MiB/s under Chicory, against 515 MiB/s native (330 MiB/s natively with the same build profile); research R6 says how each was measured.

## Constitution Check

- **The specification is the contract.** No behaviour is new; every result is
  the engine's own, compared byte for byte. **Pass.**
- **Exact bytes.** The checksum and metadata numbers are exact. **Pass.**
- **Fail closed.** The module has no file, network or environment access, and
  bad handles and arguments are codes. **Pass.**
- **Small and tested.** There are no new runtime crates; the patch is three
  `cfg`s. 28,542 parity cases (after slice 2c) run in three runtimes. **Pass.**
- **The agent never merges, tags, releases or publishes.** **Pass.**

## Project Structure

```text
Cargo.toml                                      (exclude)
.github/workflows/wasm.yml
crates/CHANGELOG.md
release/ENGINE-RELEASE.md                       (version note)
crates/fair-bioheaders-tools-wasm/
  Cargo.toml  Cargo.lock  README.md
  src/{lib.rs,api.rs,abi.rs}
  tests/{parity_cases.rs,lockfile.rs}
  vendor/bytecount/                             (0.6.9 + simd128 gate)
  js/{index.js,index.d.ts,package.json,test/{parity,api}.test.js}
  java/{pom.xml,src/main/java/.../{FhCore,FhEngine,FhStream,FhException}.java,
        src/test/java/.../{ParityTest,FhCoreTest}.java}
specs/017-wasm-core/
```
