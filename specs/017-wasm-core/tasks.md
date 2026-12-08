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

## Phase 4: PR 4, slice 2a: SeqCol and vitalStats (T013a)

- [x] T031 `src/api.rs`: `seqcol_bytes` and `vital_stats_bytes` in the PyO3 dicts' shapes (exhaustive destructuring); `SeqColStream` (the strip pump feeding `SeqColDigester`, framing errors winning, bounded memory per feed).
- [x] T032 `src/abi.rs`: `fh_seqcol_bytes`, `fh_seqcol_stream_new/feed/finish` (freed by `fh_stream_free`), `fh_vital_stats_bytes`; interface 0.3 (hosts refuse 0.2).
- [x] T033 Parity: every distinct input of `seqcol-parity.json` and `vitalstats-parity.json` through `seqcol`, `vital_stats` and `seqcol_stream` (21,210 cases in all; 61 bytes, 64 KiB and 1 byte under 2 KiB, each checked natively against `seqcol_bytes`), empty inputs, a late header after non-UTF-8 data at three chunk sizes, an 8 MiB gzip of N lines as one chunk, splits at seeded random offsets, feeding on after a rejection, and a 64 KiB `in_memory_decompressed_bytes` engine (a gzip of one huge name, many records, header lines over the framer limit; verify, stream and SeqCol); `tests/shapes.rs` against PyO3 `seqcol_to_py` and `stats_to_py`.
- [x] T034 Hosts: JS `engine.seqcol`, `seqcolStream`, `seqcolChunks`, `vitalStats`, `SeqColStream` and types; Java `FhEngine.seqcol(byte[])`, `seqcol(InputStream, int)`, `seqcolStream`, `vitalStats`, `FhSeqColStream`; API tests; both parity replays.
- [x] T035 Docs: contract 0.3, spec, research R3, README, CHANGELOG.
- [x] T036 Review of #299: the SeqCol digester holds no whitespace run (hashed as read) and its collection is bounded by `in_memory_decompressed_bytes` (128 bytes per record plus the name as JSON; over it a `rejected` result with `LIMIT.in-memory-decompressed-bytes` in every binding, not a trap); the Wasm SeqCol document is written without a JSON tree; the JS host refuses a result document over V8's longest string with `FH_E_RANGE`; the framer's retained-header message names the limit, not the bytes counted when the input was split; engine tests in `seqcol.rs` and `tests/seqcol_parity.rs`, host tests in `api.test.js` and `FhCoreTest`.
- [x] T037 Re-review of #299: names shrink to fit when their record ends and are charged twice (collection and result), each record 256 bytes; `SeqCol::level1` streams canonical JSON into SHA-512 (600,000 random collections and the parity corpus give the same digests as before: the canonical functions of 559c3ae, unchanged since 7088e75, are the oracle in `tests/seqcol_level1_stream.rs`, and the parity corpus was generated at 7088e75); the Wasm document is written at its exact size; near-limit many-long-names tests measuring peak memory (2^16, 2^16 + 1, 2^20, 2^20 + 1 bytes) in `tests/seqcol_memory.rs`, `api.test.js` and `FhCoreTest`; the JVM host bounds the result document (`MAX_RESULT_JSON_BYTES`, `FH_E_RANGE`); the limit message gives the record reached and the remedy; docs give the thresholds, the override per binding and when the rejection is reported.
- [x] T038 Review of #301: the digester's name buffer and arrays and the Wasm document are allocated fallibly (memory that runs out below the limit is not a trap); `seqcol::DOCUMENT_BYTES` (1024) is charged first, so a collection within the default limit has a document within the hosts' result bound; a limit stop drops the collection; the #274 tests in `tests/seqcol_level1.rs` restored (the differential moved to `tests/seqcol_level1_stream.rs`); the memory tests run at the largest count the limit accepts (and one more), with mixed name lengths and chunked reads, and measure the real bound (about the limit plus fragmentation plus a whole call's input); JS `maxResultJsonBytes` can only be lowered; docs state the bound, the Chicory guidance (chunks, at most about 1.5 GiB) and the result bound above about 1 GiB.
- [x] T039 Second review of #301: running out of memory is a call failure, not a verdict (`SeqColError::OutOfMemory`; `FH_E_RANGE` in C and Wasm, `MemoryError` in Python), and the collection is dropped before the error is built; a sequence run is upper-cased on the stack and a Wasm SeqCol stream reuses one feed buffer reserved fallibly at `fh_seqcol_stream_new`; out-of-memory tests with many small records in `api.test.js` and `FhCoreTest` (and long names in Node), whole and streamed; the fuzz target compiles again.
- [x] T040 Review of #302: the PyO3 SeqCol conversion is fallible (`PyList_New`/`PyList_SetItem`, `PyString::from_bytes`, `PyLong_FromUnsignedLongLong`, interned keys; the Rust arrays dropped as converted), so memory that runs out there raises `MemoryError`; the out-of-memory message is neutral ("use a host with more memory, or read the input in chunks if it was passed whole"); a Python test under `RLIMIT_AS` (Linux) and a C fault-injection test (`seqcol::fault::fail_allocation_at_record`) of the `FH_E_RANGE` arm.
- [x] T041 Nits of the #302 review: the Python docs say a `MemoryError` raised while the Python objects are built can have an empty message; `seqcol::fault` is `#[doc(hidden)]`; the capi fault test says the hook is process-wide; the SeqCol statuses `rejected` and `not-utf8` are interned at module init too.

## Later (not in this PR)

- [x] T013a Slice 2a (Phase 4): SeqCol (whole and chunked) and vitalStats.
- [ ] T013b Combine/convert on bytes.
- [ ] T013c Parent links on bytes.
- [ ] T013d FHGM.
- [ ] T013e A chunked vitalStats (needs a push form of the engine's windowed reader).
- [x] T014 Release (names decided on Tools#249, 2026-12-07; Phase 3): build and attest the module in `release.yml` (with the path remapping), generate third-party notices for the Wasm workspace and ship them and `LICENSE` in the npm package and the jar (publication gate, review finding 11).
- [ ] T014b Publish to npm and Maven Central from the attested release files (maintainers; the Central namespace verification first; release/ENGINE-RELEASE.md).
- [ ] T017 Byte-reproducible builds across checkout paths once cargo `trim-paths` is stable (the engine path dependency's absolute path reaches symbol hashes today).
- [ ] T015 Tools-Java and Tools-JavaScript: route their rules through the packages.
- [ ] T016 Drop `vendor/bytecount` once upstream gates its wasm SIMD.
