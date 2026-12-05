# Feature Specification: WebAssembly build of the core (W-Wasm, first slice)

**Feature Branch**: `p14-wasm`
**Created**: 2026-12-04
**Status**: Draft
**Input**: Tools#249 (proposal, agreed in principle 2026-12-01) and Adam and
David's decision of 2026-12-04: Java and JavaScript use a Wasm build of the
engine, not the native `libfhcore`. FAIR-bioHeaders-Tools-Java (unarchived;
0.1.0-SNAPSHOT, Maven, Java 17) and FAIR-bioHeaders-Tools-JavaScript keep their
packaging, CLI and conformance tests and later replace their own rule
implementations with calls into the module. This slice is the Tools side only.
Claim: Tools#214 comment 7432243768.

## Clarifications

### Session 2026-12-04

- Q: Which target? → A: `wasm32-wasip1`, with the host supplying the 15
  preview1 imports itself (no WASI runtime, no files, no environment).
  `wasm32-unknown-unknown` was the first choice, but on it the current
  dependency graph (jsonschema 0.63.2 and ahash 0.8.15 enable getrandom's
  `wasm_js` backend; getrandom 0.4.3 cannot select another backend then)
  forces wasm-bindgen's JavaScript glue into the module, which Chicory cannot
  satisfy. See research R1.
- Q: wasm-bindgen, the component model or a hand-written interface? → A:
  Hand-written C-style exports: buffers in linear memory, `u32` handles, JSON
  results. Chicory runs neither wasm-bindgen glue nor components (R2).
- Q: What crosses the boundary? → A: Bytes in, one JSON document out per
  call (plus raw bytes for the stripped payload). The module never touches a
  file; the host passes whole inputs or feeds chunks (R3).
- Q: Which semantics? → A: The C ABI's: verdicts, reference raises and engine
  limits are successful calls with a `status`; call failures carry `FH_E_*`
  codes; the same engine options and limits; the divergence markers
  (`reference_raises`, `inexact`, `raised.exact`) are result fields. JSON field
  names follow the PyO3 dictionaries (snake_case).
- Q: Streaming? → A: Yes for verify and validate (`fh_stream_new/feed/finish`,
  the engine's `Verifier`), so a multi-GB file never sits in Wasm memory. The
  header report and strip take whole inputs in this slice (as their engine
  APIs do; a chunked strip is a later export).
- Q: Panics? → A: Wasm aborts on panic, so a panic traps after writing its
  message to standard error. The host reports `FH_E_INTERNAL` with that
  message and discards the instance (the C ABI's contained panic becomes a
  poisoned instance).
- Q: SIMD? → A: None. The module validates with exactly the features rustc
  1.100 enables by default (bulk-memory, multivalue, mutable-globals,
  nontrapping-fptoint, reference-types, sign-ext); Chicory's compiler and
  Java 17/21 have no SIMD. bytecount 0.6.9 emits SIMD128 on every wasm32
  build, so the Wasm workspace patches it (R4).
- Q: Does this change the C ABI or PyO3? → A: No. The engine crate, the C
  ABI (0.6) and PyO3 are untouched; the Wasm crate is its own Cargo
  workspace with its own lockfile (R4).
- Q: Publishing? → A: None in this slice. The npm and Maven packaging is
  designed and buildable locally; names are provisional and go to David.

## User Scenarios & Testing

### User Story 1: a JavaScript program verifies a file (P1)

In Node or a browser, with no native library, a program loads the module,
verifies or validates a file (whole or as a stream of chunks) and gets the same
report as the Rust engine, including the SHA-512/256 checksum.

**Acceptance**: every verify, validate and streamed case generated from the
conformance corpora (C-FROZEN, C-SOURCE, C-FHT, C-POLICY) and the SeqCol and
vitalStats parity inputs gives byte-identical JSON under Node and natively.

### User Story 2: a JVM program does the same through Chicory (P1)

Java (and so Kotlin, Scala, Groovy and Nextflow) loads one jar with the module
inside and gets the same results, on Java 17 and 21, with no native library.

**Acceptance**: the same case file replayed under Chicory (compiler mode) is
byte-identical on Java 17 and 21.

### User Story 3: the GFF3 header report and strip (P2)

The FHGFF3 header report (with a genome) and strip give the native results.

**Acceptance**: every `gff3-header-report-parity.json` entry and every
`strip-parity.json` entry (explicit container and `auto`) is byte-identical
under Node and Chicory, divergence markers included.

### Edge cases

- Empty input; invalid operation, container or genome container codes;
  metadata containers for strip; a label that is not UTF-8.
- Unknown, freed or wrong-kind handles; a finished stream (`FH_E_STATE`).
- Invalid engine options (unknown profile, limit or lane; bad JSON).
- A trap: the instance is unusable afterwards and says so.
- Large inputs. One call holds its input whole: up to about 2.1 GB to verify
  or strip under Node (4 GiB of linear memory, one input below 2^31 bytes),
  about 2.0 GB to verify and 1.05 GB to strip under Chicory (linear memory
  just under 2 GiB). An input the module cannot allocate is `FH_E_RANGE` and
  the instance stays usable; running out of memory inside a call traps.
  Larger inputs verify through the stream; a chunked strip is a follow-up.

## Requirements

- **FR-001**: A crate `fair-bioheaders-tools-wasm` (its own workspace, excluded from the main one) builds one module, `fhcore_wasm.wasm`, for `wasm32-wasip1`.
- **FR-002**: The module imports only the 15 documented `wasi_snapshot_preview1` functions and validates without SIMD or any feature beyond rustc's defaults. CI checks both.
- **FR-003**: Exports (Wasm interface 0.1, separate from the C ABI version): memory (`fh_alloc`, `fh_free`), results (`fh_result_*`), `fh_engine_new/free/info`, `fh_verify_bytes`, `fh_stream_new/feed/finish/free`, `fh_gff3_header_report`, `fh_strip_bytes`, `fh_container_for_name`, `fh_wasm_interface_major/minor` (contracts/wasm-interface.md).
- **FR-004**: Results project every field of the engine's result structs (compile-time exhaustive destructuring), with exact metadata numbers.
- **FR-005**: The C ABI's statuses, `FH_E_*` codes, options, limits and divergence markers.
- **FR-006**: A JavaScript host (`js/`, ES module, no dependencies) with TypeScript types, for Node 20+ and browsers.
- **FR-007**: A JVM host (`java/`, Maven, Java 17+, Chicory 1.7.5 runtime and compiler) with the module in the jar.
- **FR-008**: Parity: a native generator writes every case and its native result; Node and Chicory (Java 17 and 21) replay all of them and require identical bytes. Receipts record the counts.
- **FR-009**: The engine crate, the C ABI and PyO3 are unchanged; the main lockfile and notices are unchanged.
- **FR-010**: Binary size and checksum throughput (native, Node, Chicory) are measured and reported in the PR.
- **FR-011**: Nothing is published; the packaging design and names go to David.

## Success Criteria

- **SC-001**: 100% of the parity cases (9,761, every corpus count pinned) are byte-identical under Node and under Chicory on Java 17 and 21.
- **SC-002**: CI builds the module and runs both harnesses on every PR.
- **SC-003**: The PR reports the module's size and throughput.
