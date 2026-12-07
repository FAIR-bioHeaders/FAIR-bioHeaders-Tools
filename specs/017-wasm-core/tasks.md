# Tasks: WebAssembly build of the core (first slice)

## Phase 0: Claim and research

- [x] T001 Claim W-Wasm on #214 (7432243768) and link it from #249.
- [x] T002 Prototype: build the engine for wasm32, list imports and features, and measure size and throughput natively, under Node and under Chicory (research R1–R7).
- [x] T003 Post the proposed export surface on #214 before finalising it (7432725112).

## Phase 1: PR 1, Tools

- [x] T004 Crate `fair-bioheaders-tools-wasm` as its own workspace (`exclude` in the root); `[patch.crates-io]` vendored bytecount with the simd128 gate; profile (opt "s", fat LTO, abort, strip); sha2 `force-soft-compact`.
- [x] T005 `src/api.rs`: options, info, verify, stream, header report, strip and `container_for_name`, as field-complete JSON projections with C ABI codes.
- [x] T006 `src/abi.rs`: memory, the handle table, results, exports and `fault-injection` `fh_test_panic`.
- [x] T007 `tests/parity_cases.rs`: native cases over C-FROZEN, C-SOURCE, C-FHT, C-POLICY, header-report, strip, SeqCol and vitalStats inputs, options and bad arguments (9,761 cases after review: every input, pinned counts), with a receipt; `tests/lockfile.rs`.
- [x] T008 `js/`: host, types, `package.json`, the parity replay and API tests (handles, codes, trap).
- [x] T009 `java/`: Maven project with Chicory, `FhCore`/`FhEngine`/`FhStream`/`FhException`, the parity replay and API tests (trap included).
- [x] T010 `.github/workflows/wasm.yml`: lints, native cases, module and fault builds, feature validation, import allowlist, size; Node 20, 22 and 24; Chicory on Java 17 and 21; cargo-deny; receipts.
- [x] T011 README, CHANGELOG, the release runbook note; the bytecount upstream patch and issue/PR text drafted locally (not posted; follow-up).
- [x] T012 Open the PR with the receipt block, size and throughput.
- [x] T012a Independent review (11 findings), all addressed: unsigned pointers in the JS host and a 2 GiB test; `fh_alloc` returns 0 instead of trapping, hosts raise `FH_E_RANGE`; in-memory strip at input + payload memory (engine `strip.rs`, `framing.rs`); every escaping exception poisons the JS instance; the JVM host runs calls on its own 16 MiB-stack thread (no `-Xss`); hand-scanned failure messages; sentinel -3 for non-UTF-8 names; `--remap-path-prefix` and a path check; no silent skips (require flags, pinned counts, native per-call counts, every SeqCol/vitalStats input); `tests/shapes.rs` against PyO3 and C; docs (limits, lossy `JSON.parse`, versioning rule, handle exhaustion, vendor notice, version drift test, pinned Maven plugins, re-measured throughput).
- [x] T012b CI green on the review fixes; report (#287 merged at a805ae2, 57 checks green).

## Phase 2: PR 2, the chunked strip (slice 1b, review finding 2)

- [x] T018 Post the proposed strip-stream surface on #214 (7442048493).
- [x] T019 Engine: `Engine::stripper(container) -> Stripper` with `feed(chunk, out)` and `finish(out)`, the push form of `strip_reader` (same pump; additive; the C ABI and PyO3 already stream through `strip_reader` and are unchanged). `tests/strip_stream.rs`: every `strip-parity.json` input, explicit container and `auto`, at every chunk size from 1 byte to the whole input, equals `strip_reader` with the same chunks and `strip_bytes` (research R9).
- [x] T020 Wasm interface 0.2: `fh_strip_stream_new/feed/finish`, `fh_stream_free` for both stream kinds; `src/api.rs` `StripStream`; hosts refuse another minor.
- [x] T021 Parity: `strip_stream` cases for every strip input at chunks 1, 2, 3, 7, 61 and 64 KiB (explicit container) and 1 and 61 (`auto`), bad containers, empty input and a gzip late header; each checked natively against `strip_reader` and `strip_bytes` before it is written (14,391 cases with the review fixes).
- [x] T022 Hosts: JS `engine.stripStream`, `engine.stripChunks`, `StripStream`, `memoryBytes`; Java `FhEngine.stripStream`, `FhEngine.strip(InputStream, OutputStream, ...)`, `FhStripStream`, `FhCore.memoryBytes`. API tests, and a bounded-memory strip past each runtime's single-call limit (3.2 GB under Node, 2.5 GB under Chicory; linear memory at most 32 MiB).
- [x] T023 Docs: spec, contract, research R9, README, CHANGELOG.
- [x] T024 Open the PR with the receipt block (#290); CI green; independent review (7 findings).
- [x] T025 Review fixes: feeds stop after a 1 MiB output budget and report `consumed`, the hosts loop on one copy of the chunk (high-ratio gzip memory tests under Node and Chicory); backpressure in `stripChunks` and the README; typed rejection errors from the wrappers and the temp-file pattern; positive chunk sizes in Java; doc corrections (stripped-only equality, the 0.1 hosts' major-only check, `payload` always a Uint8Array); mock-module minor tests in JS and Java; pinned counts in `strip_stream.rs`; the handle budget note.

## Phase 3: PR 3, release packaging (T014) and the JVM's compiled mode

- [x] T026 Notices for the Wasm workspace: `THIRD-PARTY-LICENSES.yaml` from cargo-bundle-licenses 5.0.0 with the Python crate's supplement (the same 26 crates lack licence files); `engine_release.py notices --supplement-root`; `wasm.yml` job `notices` regenerates and compares it.
- [x] T027 `packaging/build.sh`: the module, the npm tarball (`private` dropped, every file listed, `LICENSE`, notices, supplement, CPython licence, README) and the Maven jar, sources jar, javadoc jar and pom (licence files in `META-INF/`, Central's required POM fields); `--release` builds the jar as the tagged version. JS `FhCore.load()` with no argument reads the packaged `fhcore.wasm` (Node) or fetches it (browsers).
- [x] T028 `engine_release.py check-wasm` and `check-dist --wasm` (exact files, the same module in both packages, versions, licence files, no `NOT FOUND`), with tests; `stage-release.sh --wasm` adds the Wasm SBOM.
- [x] T029 `wasm.yml` job `packages`: build, check, install and run the npm tarball (`packaging/smoke.mjs`) and dry-run `npm publish`; run the jar on Java 17 and 21 (`packaging/Smoke.java`); upload. `wasm.yml` is callable; `release.yml` calls it for the tag and attaches and attests the six artifacts and the Wasm SBOM.
- [x] T030 JVM compiled mode (David, 2026-12-07): the Chicory Maven plugin translates the module at build time and `FhCore.load()` uses it; `FhCore.loadInterpreted()`; the run-time compiler stays (`new FhCore(module, true)`); `-Dfhcore.mode` for the parity replay and an API test that the three agree; `Throughput` measures cold start and warm throughput; research R10 records Java 17 and 21 (SC-004); a report-only throughput step in the Chicory CI jobs.

## Later (not in this PR)

- [ ] T013 Slice 2 exports (the chunked strip is done: Phase 2): SeqCol, vitalStats, combine/convert, parent links on bytes, FHGM.
- [x] T014 Release (names decided on Tools#249, 2026-12-07; Phase 3): build and attest the module in `release.yml` (with the path remapping), generate third-party notices for the Wasm workspace and ship them and `LICENSE` in the npm package and the jar (publication gate, review finding 11).
- [ ] T014b Publish to npm and Maven Central from the attested release files (maintainers; the Central namespace verification first; release/ENGINE-RELEASE.md).
- [ ] T017 Byte-reproducible builds across checkout paths once cargo `trim-paths` is stable (the engine path dependency's absolute path reaches symbol hashes today).
- [ ] T015 Tools-Java and Tools-JavaScript: route their rules through the packages.
- [ ] T016 Drop `vendor/bytecount` once upstream gates its wasm SIMD.
