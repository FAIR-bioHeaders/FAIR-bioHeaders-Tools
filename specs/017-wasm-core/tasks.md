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

## Phase 5: PR 5, slice 2b: combine and convert (T013b)

- [x] T042 Engine: the in-memory combine (`Engine::combine_value`, so `combine_bytes` in every binding) strips into one buffer with room for the header (the placeholder checksum fixes its length) and inserts the header in place, instead of copying the output; a gzip/BGZF sequence's buffer is sized by a first pass counting the decompressed bytes (`Engine::strip_bytes_reserving`). The buffer is allocated fallibly: new `CombineError::OutOfMemory` (`FH_E_RANGE` in C, `MemoryError` in Python, including a fallible `bytes` copy of the output); `combine::fault::fail_output_allocation` (fault injection) and a C test of the `FH_E_RANGE` arm; a Python test under `RLIMIT_AS` (engine and `bytes` arms).
- [x] T043 `src/api.rs`: `combine_bytes` and `convert_bytes` with the C ABI's container checks and the PyO3 dicts' shapes less `output` (exhaustive destructuring of `Combined`, `Converted`); `src/abi.rs`: `fh_combine_bytes`, `fh_convert_bytes` (the output as the result's data); interface 0.4 (hosts refuse 0.3).
- [x] T044 Parity: every `combine-parity.json` entry (1,057; each success checked natively against the reference's output SHA-256 and checksum, each error a rejection), its plain sequences again as gzip and BGZF (the same output) and its successes under narrow limits; every `convert-parity.json` entry (3,021; the same checks), its successes under narrow limits and its metadata files under a 512-byte `metadata_bytes`; bad containers, empty inputs, an 8 MiB high-ratio gzip, truncated, corrupt and late-header gzip sequences, metadata that is not UTF-8, not an object or not YAML, and a restamp of the module's own output (28,223 cases in all); `tests/shapes.rs` against PyO3 `written_to_py`/`rejected_to_py` and the C `FH_WRITTEN_*` fields.
- [x] T045 Hosts: JS `engine.combine`, `engine.convert` (`output`, null when rejected), Java `FhEngine.combine`, `FhEngine.convert`; both hosts bound a result's binary data (`MAX_RESULT_DATA_BYTES`, lowerable; JS also turns a copy the heap cannot allocate into `FH_E_RANGE`); API tests (shapes, restamp, gzip, rejection, argument checks, memory measured on a fresh instance, `FH_E_RANGE` with the instance usable when the output does not fit, the data bound) and both parity replays.
- [x] T046 Docs: contract 0.4, spec (session, FR-003, FR-009, FR-015, SC-001), plan, research R3, README, CHANGELOG, the C header's combine note, the Python `combine` docstring.
- [x] T047 Review of #305: combine reserves working room for its infallible work and releases it at once (`combine::working_room` with the output buffer, 512 KiB plus 16 times the header; `Engine::reserve_metadata_room` before reading the metadata, 512 KiB plus 12 times the metadata read), so near the fit point it is `FH_E_RANGE`, not a trap; sweeps of free memory in 64 KiB steps across that point in `api.test.js` and `FhCoreTest` (plain, gzip, large metadata, restamp) replace the single-point tests; the GFF3 framer keeps only the first `header_bytes + 2` bytes of line 1 (`framing.rs` test); the sequence's errors come before the header's again (`tests/combine.rs`); a restamp's buffer is copied in once in both hosts; docs state the room, what can still trap, convert's memory (about 8 times the metadata) and the gzip combine's cost; the export's out-of-memory message has no "metadata contract" label.
- [x] T048 Second review of #305: the room counts what was missing (the record's YAML nodes, exactly with the buffer and estimated from the metadata's delimiters before reading it; the framer's header line and GFF3 line 1, which grows once to its cap), caps the header term at `header_bytes`, charges a restamp for its header block (scanned without allocating) rather than the file, and is reserved only on wasm32 (natively a freed block goes back to the system); GFF3 one line (plain and gzip) and dense metadata join the host sweeps; docs give the least-memory cost and the host docs describe the reservation.
- [x] T049 Third review of #305 (follow-up PR): gzip metadata (and a gzip sequence file's header block) measured decompressed by a counting inflate (`combine::inflated_estimate`, `inflated_header_estimate`), not by its compressed bytes; numbers charged for the digits their exponents expand to; metadata past `metadata_bytes` charged only the reader's buffer at the limit; the FASTA header estimate scans as the framer does (a stray first line); the header writer stops at `header_bytes`/`header_lines` (`serialize::header_within`) and combine gives the whole header's limit diagnostic; the out-of-memory message reports the output's size and labels the room; engine tests and host sweep cases (gzip dense metadata, a scalar of line breaks, many large floats, a FASTA header after a stray line); docs no longer claim more than the sweeps show. The quadratic big-integer parse is Tools#307.
- [x] T050 Review of #308: the exponent charge counts only whole number tokens where a value starts (`1.e+300` included; not quoted text, comments, `1e999x` or hex digests), nothing past the 1,000-digit cutoff (`Number::expanded_digits` too), and at most 1,000 digits per estimated node; the header scan judges blank lines with the framer's `is_py_space` and stops after twice `header_bytes` plus 64 KiB (charging both limits); room for writing the header (6 times its size, counted first by `serialize::header_size_within`) is reserved before it is written, and the room with the output buffer adds 128 bytes per header line, so raised header limits are covered; the emitter's unbounded write keeps its fast path; engine tests and host cases (exponents after a bare point, a GFA header after a vertical-tab line, text that only looks like exponents).
- [x] T051 Re-review of #308: the exponent cutoff allows for normalization (a number is charged its exponent plus its mantissa digits, up to 1,000, and nothing only past 1,000 by more than those digits: `10000e-1004` is held as `1e-1000`); the header scan's bound applies only to the inflating pass over a gzip file and counts only lines that are not header lines (64 MiB), so comment, pragma and stray lines in a plain file cost nothing; engine tests and host cases (normalized exponents; GFF3 pragmas, FASTA stray lines and GFA comments in the header phase).
- [x] T052 specs/019: the SeqCol collection's own limit, `seqcol_memory_bytes` (2 GiB), in the engine options and `limits_applied`; `LIMIT.seqcol-memory-bytes`; Wasm interface 0.5 (both hosts), parity cases under a small `seqcol_memory_bytes`, host tests (default, boundary, raise, independence from `in_memory_decompressed_bytes`, out of memory below the default limit is `FH_E_RANGE`).

## Phase 6: PR 6, slice 2c: parent links on bytes (T013c)

Design: bytes only (the target and every parent are buffers; there are no
paths in Wasm), one call, the C ABI's arguments and checks, the PyO3 dict's
shape. Wasm interface 0.6 (one export added; the hosts refuse 0.5). The C
ABI stays 0.7: the engine gains an additive Rust API only.

- [x] T053 Engine (additive): `Engine::try_verify_parent_links(target,
  parents, opts) -> Result<ParentLinkReport, ParentLinkError>`, with
  `ParentLinkError::{Engine, OutOfMemory}`, and
  `Engine::check_parent_link_limits(count, label_bytes)` (the limit check
  `verify_parent_links` already made, now callable before a binding sizes
  anything by the parents; same messages). In Wasm (only where memory only
  grows, as combine's room) working room is reserved and released before
  each step whose memory scales with the inputs: the call's tables (per
  parent), each input's read (`Engine::metadata_room`, combine's estimate
  of a Verify read of that container, refactored out of
  `reserve_metadata_room` unchanged, once for the target and twice for a
  parent, whose reference view reads its header again; an `auto` input is
  sniffed first, a gzip one by inflating at most 64 KiB), and the verdicts
  (claims, kept indices, diagnostics and labels, counted exactly first). The
  limits come first; natively nothing is reserved and the report is
  `verify_parent_links`'s. The C ABI and PyO3 are unchanged.
- [x] T054 `src/api.rs`: `verify_parent_links(engine, target_c, target,
  parents, flags)` over a `Parents` table (the export's descriptors, or a
  slice natively). Checks in order: the target container ("unknown target
  container"), the flags (0 or 1, `FH_PL_REQUIRE_ALL`; "unknown flags 0x..")
  each parent's label (UTF-8) and container, then the engine's limits
  (`parent_link_parents`, `parent_link_label_bytes`, 4096 each), checked
  once by `Engine::try_verify_parent_links_with` before it allocates the
  parents' table fallibly. The document is the PyO3 dict
  (`status`, `require_all`, `claims`, `parents` with `report` and
  `reference`, `target`, `diagnostics` with `parent`, `notices`), the
  reference view with its `exact` flag, reports in this interface's shape;
  structs destructured without `..`. It is written piece by piece (count,
  then one fallibly reserved buffer of the exact size), with room for the
  largest piece's tree reserved before each pass in Wasm.
  `src/abi.rs`: `fh_verify_parent_links(e, target_c, t_p, t_n, d_p, d_n,
  flags)`; the descriptor table is 20 bytes per parent (label pointer and
  length, container, data pointer and length; little-endian u32), a size
  that is not a multiple of 20 is `FH_E_INVALID_ARGUMENT`, a NULL pointer
  with a nonzero length `FH_E_NULL_ARG`. Interface 0.6.
- [x] T055 Parity: every configuration of `c3-parentlink-golden.json` (44;
  each checked natively against the golden summary that the C ABI and PyO3
  suites pin), its parents and targets again as gzip and BGZF, a quarter
  under narrow header limits; every pooled read of
  `genome-reference-parity.json` (57) as a parent with its named container
  and with `auto`, and all at once in both strictness modes; the C ABI
  suite's ten reference views; labels (controls, format characters,
  non-ASCII, 300 characters, duplicates, empty); empty inputs and no
  parents; every container; limits (at, over, past the default 4,096,
  raised); argument failures, each before the limits (299 cases; 28,542 in
  all). `tests/shapes.rs` against PyO3 `parentlinks_to_py` and
  `reference_to_py`.
- [x] T056 Hosts: JS `engine.verifyParentLinks(target, [{label, data,
  container}], {requireAll, targetContainer})`, `core.rawParentLinks`,
  `PARENT_LINKS`, types; Java `FhEngine.verifyParentLinks`, `FhParent`,
  `FhCore.rawParentLinks`, `FhCore.PL_REQUIRE_ALL`. A data buffer given more
  than once (or as the target too) is copied in once. The JS host turns a
  result document whose string cannot be allocated into `FH_E_RANGE` too.
  API tests (verdicts, shapes, reference views and `exact`, gzip parents and
  target, labels, a buffer given twice, argument checks, the descriptor
  table, limits and a raised limit) and sweeps of free memory in 64 KiB
  steps across the fit point (`FH_E_RANGE` or the reference result, byte
  for byte, never a trap, the instance usable after) in both hosts; both
  parity replays.
- [x] T057 Docs: contract 0.6, spec, plan, research R3, README, CHANGELOG.
- [x] T058 Review of #315. P1: checking a record (its schema, its
  family's checks) is room the read's estimate did not cover: a record
  failing its schema item by item (13,000 items of `relatedLink: [v,
  ...]` or `derivedFrom: [{}, ...]`) trapped the parent-link call and
  the merged combine. Now a call with room armed
  (`combine::room::SchemaRoom`: combine and the parent-link call, Wasm
  only) reserves and releases room for each record's checks once it is
  read, counted from the record (1 KiB a node and twice its text; 4 KiB
  a node of the fields its schema describes and four times their text
  more when it fails its schema, measured natively at about 610 and
  4,070 bytes a node; an unknown field counts as its key; a record
  without a checksum, as combine's metadata, is judged with `checksum`
  not required); a check whose room does not fit is skipped and the call
  is `FH_E_RANGE`. The shapes are in both exports' sweeps in both hosts
  (a record failing 4,000 times needs about 23 MiB free, a failing list
  at the node limit about 119 MiB). P2: the Chicory sweeps are coarser
  and fewer (the JS host keeps the full ones but its five slowest, 256
  KiB steps), the jobs' timeouts are 45 minutes (Chicory) and 30 (node).
  P3: the module's allocator holds back a 64 KiB emergency block,
  released when an allocation of at most its size fails, so a call with
  almost nothing left beside its inputs builds its `FH_E_RANGE` failure
  instead of trapping (while it is held: once spent, it is taken back
  after a later call that returns a result, when memory allows; the
  host's buffers never use it); a whole-input SeqCol reserves 256 KiB
  first; tests in both hosts. Lows: the contract's argument order
  (per-parent NULL checks after the flags); an alias charges the node
  limit only with an anchor too, where tokens start; the verdicts'
  diagnostics are charged by their messages, counted, not 16 KiB each;
  Java documents Jackson's 1,000-digit number cap; JS rejects a
  container code that is not a 32-bit integer and options that are not
  an object (`FhError` 3), Java checks null arguments; the limits are
  checked once a call (`Engine::try_verify_parent_links_with`).

## Phase 7: PR 7, FHGM on bytes (T013d)

Design: bytes only (the carrier and every predecessor are buffers; no
paths, no environment), one call, the C ABI's arguments and checks in its
order, the PyO3 dict's shape. Wasm interface 0.7 (one export added; the
hosts refuse 0.6). The C ABI stays 0.7: the engine gains an additive Rust
API only.

- [x] T059 Engine (additive): `Engine::try_fhgm_check_models(data,
  predecessors, options) -> Result<FhgmReport, FhgmTryError>`, with
  `FhgmTryError::{Fhgm, OutOfMemory}`; `fhgm_check_models` shares its body
  (an internal `Halt` carries the out-of-memory stop, which natively never
  happens). In Wasm (only where memory only grows, as combine's room)
  working room is reserved and released before each step whose memory
  scales with the inputs: the first run's registry and compiled contracts
  (1 MiB; now module-level statics, so charged once per instance, and
  after the lane check nothing for a closed lane), the report's tables
  (per predecessor), each header read (`Engine::plain_header_room`:
  combine's estimate for a plain GFF3 header, its framer room split out
  as `plain_framer_room`), each schema check (`SchemaRoom`), the checksum,
  the K3 identities, the K4/K5 row inventory (`RowIndex::room`: rows with
  an `ID=`, their IDs' text, the widest row's column table), each kept
  snapshot, each refusal and the K6 pointers. Natively nothing is
  reserved and the report is `fhgm_check_models`'s. The C ABI and PyO3
  are unchanged.
- [x] T060 `src/api.rs`: `fhgm_check_models(engine, data, predecessors,
  contract, flags)` over a `Predecessors` table (the export's
  descriptors, or a slice natively). Checks in the C ABI's order: the
  flags ("unknown flags 0x.."), the contract ("contract must be
  FH_FHGM_NATIVE or FH_FHGM_DRAFT"), the table, each predecessor; then the
  views' table, allocated fallibly. The document is the PyO3 dict
  (`status`, `report`, `inexact`, `divergences`, `message`, `raised`,
  `diagnostic`), every key present, structs destructured without `..`;
  `contract` is an object whose text is PyO3's and the C ABI's compact
  JSON. It is counted, then written into one fallibly reserved buffer of
  the exact size, with room for the report's lines reserved first in
  Wasm. `src/abi.rs`: `fh_fhgm_check_models(e, p, n, d_p, d_n, contract,
  flags)`; the descriptor table is 8 bytes per predecessor (data pointer
  and length; little-endian u32), a size that is not a multiple of 8 is
  `FH_E_INVALID_ARGUMENT`, a NULL pointer with a nonzero length
  `FH_E_NULL_ARG`. Interface 0.7.
- [x] T061 Parity: every selectable entry of `fhgm-parity.json` (1,916 of
  1,921; each checked natively against the reference projection the C ABI
  and PyO3 suites pin), every fourth under narrow header limits, every
  tenth with the lane closed; carrier variants (empty, gzip, CRLF,
  truncated, no final newline, NUL, not UTF-8, BOM) with the lane open
  and closed; predecessor sets (none, empty, gzip, repeated, the carrier
  itself, every passing entry, 300) under both contracts; synthetic
  carriers (1 to 400 models, up to 20,000 rows) as plain, revision and
  unresolved; argument failures (2,633 cases; 31,175 in all).
  `tests/shapes.rs` against PyO3 `fhgm_to_py`, `rules_to_py` and
  `raised_to_py`, and every `FH_FHGM_*` constant of the C ABI. A
  differential of the module's documents against PyO3's dicts over 7,088
  inputs (the parity cases and seeded mutations of them): no difference.
- [x] T062 Hosts: JS `engine.fhgmCheckModels(data, predecessors, {enabled,
  contract})`, `core.rawFhgm`, `FHGM`, types; Java
  `FhEngine.fhgmCheckModels(data, predecessors, enabled, contract)`,
  `FhCore.rawFhgm`, `FhCore.FHGM_*`. A buffer given more than once (or as
  the carrier too) is copied in once. JS rejects options that are not an
  object, a non-boolean `enabled`, an unknown contract (own keys only),
  predecessors that are not an array or hold null, and raw codes that are
  not 32-bit integers, with `FhError` 3; Java checks null arguments. API
  tests (verdicts, shapes, the closed and draft lanes, a raise, a limit,
  a buffer given twice, the argument order, the descriptor table) and
  sweeps of free memory across the fit point (`FH_E_RANGE` or the
  reference result, byte for byte, never a trap, the instance usable
  after; Node 26 shapes, Chicory 5) and with almost nothing left beside
  the inputs, in both hosts; both parity replays.
- [x] T063 Docs: contract 0.7, spec, plan, research R3, README, CHANGELOG.
- [x] T064 Review of #316. P1: a feature row ID that is not UTF-8 and has
  a bad percent escape trapped: its refusal shows the ID backslash-replaced
  (four bytes a byte) and `repr`'d (five), each grown by doubling, about
  twenty times the ID at the peak against the ten charged. Both are now
  built at their exact size (`yaml::py_repr_len`/`push_py_repr`, a counted
  `backslash_replace`; output unchanged), so the ten bytes a byte of the
  longest ID cover them; sweeps in both hosts (110,000 and 420,000 bytes
  of 0xff, 1,100,000 of `\x01`, in the carrier and in a predecessor). No
  other message expands row data. P3: a closed lane is charged only the
  registry's room (once per instance), the contracts' only on the first
  open run; tests in both hosts (closed calls with 512 KiB free). Lows:
  the contract's check room (four times the text), the minimum figures
  relabelled as total free memory with the inputs, the 2.2 MB shape
  described as a 1.1 MB predecessor and carrier; JS refuses a hole in a
  sparse predecessor array and a carrier or predecessor that is not bytes
  (`FhError` 3); a record check formats its step name only with room
  armed, and in Wasm a record that passes is validated once; the contract
  notes the five `fh_engine_new` parity cases that show 0.7, and why
  `fh_fhgm_bundle` and `PY_UNICODE_VERSION` are not exported.

## Phase 8: PR 8, a chunked vitalStats (T013e)

Design: the engine's windowed vitalStats reader becomes a push state
machine (`Engine::vital_stats_stream`), and `vital_stats_reader` and
`vital_stats_bytes` are built on it. Wasm interface 0.8 (three exports
added; the hosts refuse 0.7). The C ABI stays 0.7.

- [x] T065 Engine: `VitalStatsStream` (`update(chunk)`, `finish()`), the
  strip pump (FASTA, the framer's buffers fallible) in windowed mode
  (`StripPump::windowed`, the reference's 1 MiB windows) with a sink
  feeding `FastaStats` at each window that framed cleanly. A full window
  inside a pushed piece is framed in place, only a partial one is held
  (grown fallibly to at most 1 MiB); the sink's buffer grows fallibly; a
  one-byte first chunk does not make the next one copied into the
  transport's sniff buffer. `FastaStats` copies no input (CR ends a line
  in place, whitespace is skipped in place, a byte-class table) and sorts
  its length lists in place; the lists grow fallibly. A failed update
  leaves the stream failed (every later update and the finish return the
  same error). In Wasm 256 KiB of room (`vitalstats::ROOM`) is reserved and
  released before each update, each window, the finish and after each
  growth of a length list. `VitalStatsError::OutOfMemory` (C `FH_E_RANGE`,
  Python `MemoryError`). `vital_stats_reader` (64 KiB reads) and
  `vital_stats_bytes` (one update) are built on the stream;
  `strip_reader_windows` is folded into `strip_reader`.
- [x] T066 Equivalence: `tests/vitalstats_stream.rs` (every distinct
  parity input, the plain ones again as gzip and BGZF, under the default
  and narrow header and in-memory limits, and inputs across the windows
  (a late header and a bad base on either side of a boundary, LF, CRLF,
  CR; a late line split across windows; many tiny records; one long line),
  each at 1-byte chunks up to 64 KiB, seeded random splits with empty
  chunks, between every CR and LF, inside header lines, at every gzip
  member and BGZF block boundary and every window boundary and one byte
  either side: 22,179 comparisons against the whole input; the window
  outcomes; a failed stream stays failed); a unit differential of
  `FastaStats` against its previous code over 20,000 shaped inputs at
  random splits; old-engine PyO3 (origin/main) against the new one, bytes
  and path, over 8,798 generated inputs (identical) and the module, whole
  and at 35,062 chunkings, against the old PyO3 (identical); the
  vitalStats parity manifest and the C ABI and PyO3 suites unchanged.
- [x] T067 `src/api.rs`: `VitalStatsStream`,
  `vital_stats_stream_new/feed/finish` (`{"progress": "need-more" |
  "complete"}`); the vitalStats document counted and written into one
  fallibly reserved buffer of its exact size (whole and chunked);
  `src/abi.rs`: `fh_vital_stats_stream_new/feed/finish`, freed by
  `fh_stream_free`; a failed feed finishes the stream (`FH_E_STATE`).
  Interface 0.8.
- [x] T068 Parity: the chunked vitalStats over every distinct SeqCol and
  vitalStats parity input at 61 bytes and 64 KiB (and byte by byte under
  2 KiB), a quarter at seeded splits with empty chunks, header-bearing ones
  under narrow header and in-memory limits; inputs across the windows as
  gzip (64 KiB chunks, seeded splits, BGZF cut at every block boundary);
  CR/LF and header-line splits, gzip members cut at their boundaries,
  feeding on after the verdict, a truncated member, empty input and empty
  chunks (5,159 cases; 36,334 in all; every 0.7 case byte-identical but
  the five `fh_engine_new` ones). `tests/shapes.rs`: the stream's
  documents and progress against PyO3 `stats_to_py`.
- [x] T069 Hosts: JS `engine.vitalStatsStream`, `engine.vitalStatsChunks`
  (stops reading at the verdict), `VitalStatsStream`, types; Java
  `FhEngine.vitalStatsStream`, `FhEngine.vitalStats(InputStream, int)`,
  `FhVitalStatsStream`. JS refuses a chunk that is not bytes (null, a
  number, an object, a hole in a sparse array) and chunks that are not an
  iterable with `FhError` 3; Java checks null arguments. API tests
  (splits, empty chunks, early verdicts, use after finish and after free,
  free twice, a handle of another kind, NULL with a length, the argument
  checks) and sweeps of free memory across the fit point (Node: nine
  shapes in 16 KiB steps near it; Chicory: three in 256 KiB) and with
  almost nothing left beside the input, whole and chunked: `FH_E_RANGE`
  or the whole input's result, byte for byte, never a trap; a stream that
  ran out is finished, one made before is unharmed, the instance usable.
  A 4.5 GiB stream (plain and gzip) under Node (`FH_WASM_LONG=1`, not in
  CI). Both parity replays.
- [x] T070 Docs: contract 0.8, spec, plan, research R3, README, CHANGELOG.

## Phase 9: PR 9, a chunked combine (T013f)

Design: both passes of `combine_path` become push state machines on the
strip pump (`Engine::combine_stream`, `CombineStream`), and
`combine_path` runs them over 64 KiB reads of the file. The host feeds the
sequence twice: pass 1 hashes (each chunk consumed whole, nothing
released), its end stamps and validates the header, pass 2 releases the
output in bounded pieces (`consumed`, as the strip stream), `finish` the
rest and the document. Wasm interface 0.9 (five exports added; the hosts
refuse 0.8). The C ABI stays 0.7. A chunked convert is left for later
(T013h).

- [x] T071 Engine: `Pass<W>` (the lead, capped at `header_bytes` + 16
  and grown fallibly; the placeholder or final header; the keyed digest
  and length of the stripped stream), `HashPass` and `WritePass<W>` on
  `StripPump`, `FirstPass`; `combine_path`'s two passes rebuilt on them
  over 64 KiB reads, outputs and messages unchanged. `CombineStream`
  (`hash`, `end_hash`, `write`, `finish`, `phase`, `checksum`,
  `with_output_budget`), `Engine::combine_stream(record, container)` and
  `Engine::combine_stream_bytes(metadata, metadata_container, container)`
  (the rooms of `combine_bytes` before the metadata is read and checked).
  In Wasm: the header's room before the lead is known, then 256 KiB
  (`combine::STREAM_ROOM`) each call; the header's and the check's room at
  `end_hash`; each write's output buffer sized before the call (the
  header, then the chunk or 1 MiB + 64 KiB plain, 1 MiB + 1,096 KiB gzip,
  decided from the chunk while the transport is sniffed) and then the
  room; the buffer grows fallibly past it and that is
  `CombineError::OutOfMemory`, not an I/O error. Any error finishes the
  stream.
- [x] T072 Equivalence: `tests/combine_stream.rs`, the stream against
  `combine_path` (outputs written to files): every distinct combine parity
  input (a third again as gzip and BGZF) and 186 synthetic sequences (FASTA
  shapes, CR-only, blank or long line 1, GFF3 version lines cut anywhere
  and lead-only, existing headers, truncated gzip, GFA) under default and
  narrow limits, at 1-byte to 64 KiB splits, seeded random splits with
  empty chunks, every gzip member and BGZF block boundary, passes split
  differently, output budgets of 1 MiB, 4 KiB and 1 byte (1,082
  comparisons, the bound per write checked); a second pass that differs
  (`InvalidArgument`); calls out of order (`State`); 64 MiB plain and gzip
  in bounded calls. Main's PyO3 (`combine_path` to a file and in memory)
  and C ABI (`fh_engine_combine_file`) against the new ones over 248
  adversarial cases under default and narrow engines (496 rows: 330
  written, 166 rejected): identical outputs, documents and messages.
- [x] T073 `src/api.rs`: `CombineStream`, `combine_stream_new/hash/
  hash_end/write/finish` (progress documents; the written document with
  every released byte counted); `src/abi.rs`: the five exports, freed by
  `fh_stream_free`; the order check (pass 1, pass 2) after the handle and
  before the arguments; a call failure finishes the stream. Interface 0.9.
- [x] T074 Parity: every combine parity case replayed as a stream (pass 1
  and 2 split differently, BGZF cut at its blocks), and stream cases:
  argument and container failures, empty sequences and chunks, restamps,
  metadata rejections, a high-ratio gzip, gzip faults and members, GFF3
  version lines (default and narrow limits, plain and gzip), second passes
  that differ or frame differently (1,776 cases; 38,110 in all; every 0.8
  case byte-identical but the five `fh_engine_new` ones).
- [x] T075 Hosts: JS `engine.combineStream`, `engine.combineChunks` (the
  sequence a function called once a pass; stops at a rejection in pass 1),
  `CombineStream` (`hash`, `endHash`, `pieces`, `write`, `finish`, `free`),
  types; Java `FhEngine.combineStream`, `FhEngine.combine(..., SequenceSource,
  OutputStream, int)`, `FhCombineStream`. JS refuses chunks that are not
  bytes (strings too, detached buffers, holes) with `FhError` 3, options
  and container codes as `combine`; Java checks null arguments. API tests
  (splits, BGZF, restamps, rejections, bounded pieces, changed and
  reframed second passes, the order, handle and argument checks) and
  sweeps of free memory across the fit point (Node: eleven shapes, 16 KiB
  steps near it, coarser for the largest; Chicory: four in 256 KiB),
  failing at every call including mid-pass 1 and mid-pass 2, and with
  almost nothing left beside the input: `FH_E_RANGE` or combine's result,
  byte for byte, never a trap; a stream that ran out is finished, one made
  before is unharmed, the instance usable. A 4.5 GiB combine under Node
  (`FH_WASM_LONG=1`, not in CI). Both parity replays.
- [x] T076 Docs: contract 0.9, spec, plan, research R3, README, CHANGELOG.
- [x] T077 Review of #318: a long GFF3 version line's copies (the
  verifier's, the check's) reserved as room, 3 bytes a lead byte, in the
  stream and `fh_combine_bytes` (it trapped between about 2.9 and 4.2 MB
  free); the emergency block only for allocations of at most 4 KiB, and
  the strip stream's payload reserved fallibly with room (a 64 KiB write
  or feed with nothing left beside it trapped); the framer's GFF3 line 1
  judged the same when a chunk ends at a held CR just past the cap; a
  gzip presize no larger than the default budget's; `"reason":
  "sequence-changed"` on a changed second pass (JS `FhError.reason`,
  Java `FhException.reason()`); host loops that throw rather than spin on
  a call consuming nothing; the stray Python receipts removed; docs (the
  stream equals `combine_path`; output provisional until `finish`; a
  CSPRNG for `random_get`; the GFF3 lead in the first piece; the
  chunk-dependent limit order of the framer, which predates the PR);
  CI timeouts raised (node 45, build 55 minutes) and the node-limit
  sweep shape trimmed to 4,000 items.

## Phase 10: PR 10, a chunked convert (T013h)

Design: the verify stream's memory in Wasm is bounded and reserved as the
strip, SeqCol, vitalStats and combine streams' is (`Verifier::bounded`,
`try_feed`, `try_finish`); a chunked convert is that stream with convert's
writer at its finish (`Engine::convert_stream`, `ConvertStream`), and the
whole-input verify and convert run it over the input. Wasm interface 0.10
(three exports added; the hosts refuse 0.9). The C ABI stays 0.7.

- [x] T078 Engine: `Scan` and the framer allocate fallibly when bounded;
  a bounded verifier frames a chunk in place (the sniffing transport and
  an undecided body no longer copy it; an unbounded one allocates as
  before, since framing in place there made a combine sweep's edge depend
  on the hash seeds, review of #322); `Verifier::bounded`, `try_feed`
  (256 KiB `VERIFY_ROOM` reserved and released first), `try_finish` (the
  record's evaluation room from the held header block or metadata, then
  the check room, `SchemaRoom`), `VerifyError`, `Engine::try_verify_bytes`;
  `ConvertStream` (`feed`, `finish`: the write room, then `SchemaRoom`),
  `Engine::convert_stream`, `Engine::try_convert_bytes`.
- [x] T079 Equivalence: `tests/convert_stream.rs`, bounded against
  unbounded verify and the stream against `convert_bytes` and
  `read_metadata_path` + `convert_value`, every convert parity input (a
  third again as gzip and BGZF) and the combine parity sequences, under
  default and narrow limits, at whole, 1-byte, 61-byte, 64 KiB, seeded
  and member-boundary splits; a failed read is "complete".
- [x] T080 `src/api.rs`, `src/abi.rs`: `fh_convert_stream_new/feed/finish`
  (freed by `fh_stream_free`); the verify stream, `fh_verify_bytes` and
  `fh_convert_bytes` bounded, their report or document exactly sized and
  fallible. Interface 0.10.
- [x] T081 Parity: every convert parity case replayed as a stream (61 or
  64 KiB chunks, a quarter also gzip and BGZF, an eighth narrow), and
  stream cases: argument failures, empty inputs, stamped files to five
  containers, late headers, gzip faults, BGZF, a split magic, a
  high-ratio member, metadata, a big header under small and narrow limits
  (4,895 cases; 43,005 in all; every 0.9 case byte-identical but the five
  `fh_engine_new` ones).
- [x] T082 Hosts: JS `engine.convertStream`, `engine.convertChunks`,
  `ConvertStream`, types; Java `FhEngine.convertStream`,
  `FhEngine.convert(from, InputStream, to, chunkSize)`, `FhConvertStream`.
  API tests (splits, gzip members, metadata, late headers, empty chunks,
  async iterables, handle and argument checks) and sweeps of free memory
  across the fit point (Node: ten shapes for both the convert and the
  verify stream in 16 KiB steps, and five whole-input calls; Chicory:
  three shapes for both in 256 KiB steps), and with almost nothing left
  beside the input (verify stream, gzip verify, convert, convert stream):
  `FH_E_RANGE` or the result, byte for byte, never a trap. A 4.5 GiB
  chunked convert and verify under Node (`FH_WASM_LONG=1`, not in CI).
- [x] T083 Docs: contract 0.10, spec, plan, research R3, README, CHANGELOG.
- [x] T084 Review of #322:
  - The unbounded verifier allocates as in 0.9: framing in place there had put combine's metadata read in a hash-seed band, about 360 KB wide, on node 22.
  - GFF3 native directives in a bounded scan are decoded fallibly (up to 3 bytes a byte of a 64 KiB line) and charged 4 bytes a byte in the evaluation room. Four such lines of invalid UTF-8, quoted in warnings, trapped from about 0.2 to 1 MiB free.
  - A bounded stream's plain `feed`/`finish`, and an unbounded one's `try_feed`/`try_finish`, are `EngineError::State`.
  - An empty feed, or one after the verdict, reserves nothing.
  - The rejection document of combine and convert is reserved and exactly sized.
  - `ConvertStream::feed` returns `VerifyError`, which has no rejection; its finish is guarded like `convert_bytes`.
  - JS stream `free()` swallows only a poisoned instance's failure; Java parses the progress documents of the verify, vitalStats and convert streams strictly.
  - Docs:
    - framing in place except while the transport, container or a header line is undecided;
    - the evaluation room, not `SchemaRoom`, holds the fixed 512 KiB;
    - large headers cost more;
    - the seed band of a fresh engine's lazily compiled validator.
  - Sweeps:
    - no exact edge is asserted for calls that check a record on a fresh engine (a 256 KiB band; strip, vitalStats and the combine stream keep theirs);
    - the fine pass starts a coarse step and the band below the coarse fit;
    - new Node shapes: GFF3 directives, GFA, `auto`, validate, whole-input verify and convert, fine from 0 under 4 MiB, repeats for schema-failing shapes (`api-memory-6`);
    - Chicory: the directive shape, chunked and whole;
    - a test that an empty feed reserves nothing.
  - Adam's decisions of 2026-12-13 are recorded in the spec. Decision 2 (limit order) now reads: first limit crossed, in byte order (decided 2026-12-13, revised; #319); see T085.
- [x] T085 Tools#319: of `header_bytes` and `in_memory_decompressed_bytes`, the first limit crossed, in byte order (decided 2026-12-13, revised; #319), for every stream and whole-input call. The framer counts header bytes from the start of the block: `header_bytes` H is crossed at header byte H + 1, the in-memory limit M (3 copies charged a byte) at floor(M / 3) + 1, a byte crossing both is `LIMIT.header-bytes`; a metadata input likewise for `metadata_bytes` and M (`LIMIT.metadata-bytes` on a tie). Rule in spec 006 FR-031 and the contract (Conventions). Tests: `tests/limit_order.rs` (every stream at every piece size, plain and gzip, whole-input bytes, reader and path calls, the issue's 2 MiB shape; a shape sweep over FASTA, GFA and GFF3, LF, CRLF and CR, crossings on prefix bytes, line breaks and line boundaries, `header_lines`, `auto`, negative controls, against an independent segment oracle; combine's generated header; FHGM), C ABI and PyO3 tests (header and metadata rules, FHGM in the C ABI), parity cases (`limit-order/*`, FHGM and metadata included) replayed by Node and Chicory, and a Node sweep of every piece size in the module. Review of #323: FHGM's carrier framing applies `in_memory_decompressed_bytes` too. Decided 2026-12-13 (Adam): the tie rules, the metadata extension, FHGM applying the limit, the 0.8.0 known issue marked fixed. Wasm interface stays 0.10 (first released in 0.9.0), C ABI 0.7.
- [x] T086 Tools#320: a SeqCol stream fed a 64 KiB chunk of one long name with almost no memory free trapped (poisoned the instance): a small allocation that met full memory released the allocator's emergency block, the name's buffer grew fallibly into it, and the feed's result (a 64-byte allocation) then met full memory with no block left. The shape of #318's P2-2. The first fix (256 KiB of room after each growth of the arrays or of a name past 4 KiB) left the same trap with names of at most 4 KiB (review of #327: 21 names of 3,000 bytes and 40 of 7 bytes after 130 tiny records, about 1.2 KB free) and charged every collection 256 KiB at each array growth. Final design: a collection may not grow into the emergency block. In Wasm the SeqCol stream checks after each strip step, and `seqcol_json` (every SeqCol call) before writing the document, that the block is held (`abi::emergency_block_held`, taking it back first if memory allows); when it is spent and cannot be taken back, `SeqColDigester::fail_out_of_memory` (new, additive) drops the collection and stops the reading as `SeqColError::OutOfMemory` (an earlier data error stays), so `finish` (or the whole-input call) is `FH_E_RANGE`, and the block is taken back from the freed memory. The check is an atomic load while the block is held, so timing is unchanged; no room is reserved. Second review of #327: within one strip step the records could still spend the released block, and the not-UTF-8 error's message then trapped (1,040 tiny records and a bad byte, about 1.1 KB free); the digester now drops the collection before building any error, and allocates the lone-CR warning at finish fallibly. Taking the block back needs 64 KiB in one piece, so the check also fails when the block was only released and partly used; the contract says what is guaranteed: a SeqCol call never ends holding a collection that grew into the block. Natively nothing changes; results are main's whenever memory suffices (the parity cases are unchanged); a call in which the block was released needs up to 64 KiB more free memory, in one piece, or is `FH_E_RANGE`. Contract (SeqCol), README and CHANGELOG updated. Tests: a native unit test of `fail_out_of_memory`; Node: the issue's regression (chunks of 64 KiB and 65,400 bytes, 0 to 64 bytes free: `FH_E_RANGE`, never a trap; fails on main), the review's regression (0 to 4,000 bytes free in 8-byte steps; traps on main at 1,152 to 1,272), a long-name sweep (names of 64 KiB - 1, 256 KiB and 1 MiB + 1 bytes; chunks of 64 KiB, 65,400 bytes, 4 KiB and 1 MiB; memory taken at the first, second, middle and last feed; 0 to 256 bytes free in 16-byte steps, then up to 4 MiB) and a short-name sweep (after tiny records, names of 4,000 to 500 bytes and 40 of 7 bytes, 0 to 4,096 bytes free, 8-byte steps from 1,500 to 3,500, then up to 1 MiB): every feed answers need-more, finish gives the whole input's result byte for byte or `FH_E_RANGE`, and the instance then gives the reference whole and chunked; Chicory: the long-name sweep (names of 64 KiB - 1 and 256 KiB + 1 bytes, chunks of 64 KiB and 65,400 bytes) and the review's regression. Second review: the short-name sweep now traps on main; a not-UTF-8 regression (Node and Chicory; traps on main and at the first redesign); and a sweep holding memory through finish and beside the whole-input call (it passes on main too: no trap was found there). Wasm interface stays 0.10, C ABI 0.7.
- [x] T087 Tools#314: the in-memory combine (`Engine::combine_value`, so `combine_bytes`/`restamp_bytes` in every binding and `fh_combine_bytes`) measures a gzip/BGZF sequence by a dry run of the strip (the strip's own pump, framer fallible, into a sink that keeps nothing), replacing the pass that inflated it whole to count it. The dry run returns, in the single pass's order, the strip's rejection or call failure, then a GFF3 line 1 that is not a version line (`split_lead`'s verdict, followed as the payload passes by a small state machine), then the placeholder header's error, then (review of #328) for a GFF3 payload that is one version line with no line end the rejection its stamped header gets (the sink keeps that line and the checksum step runs on it as in the single pass), before anything the sequence's size is reserved, and stops at the first rejected byte; otherwise it gives the payload's exact size (the buffer's bound), the header block's and the lead's. A plain sequence keeps one pass; when its buffer or room does not fit, the same dry run runs before `OutOfMemory`. In Wasm the framer's and lead's room for a gzip sequence come from the measurements (3x the header block, min(3x line 1, 2x cap)), not the `header_bytes` charge; a gzip sequence reserves 512 KiB for the dry run's inflater first. Results byte-identical whenever memory suffices; C ABI 0.7, Wasm interface 0.10.
  - Tests: engine `a_rejection_comes_before_the_output_is_reserved` (R7, R10, G1 both kinds, `LIMIT.header-bytes`, the header's `LIMIT.yaml-depth`; plain, gzip, BGZF at two block sizes; truncated and trailing-garbage gzip; the buffer's allocation failing), `the_dry_run_measures_what_the_strip_gives`, `the_lead_check_is_split_lead_s_verdict_however_split`; `combine_value` added to the combine-stream differential against `combine_path` (every parity input plain, gzip and BGZF; synthetic shapes, default and narrow limits); C fault injection (rejection, not `FH_E_RANGE`, plain/gzip/BGZF); PyO3 under `RLIMIT_AS` (512 MiB sequences, 200 MiB headroom: the rejection, not `MemoryError`); Node and Chicory rejection-first tests (64 / 32 MiB payloads, 8 / 4 MiB free) and new combine sweep shapes (gzip BOM, BGZF late header, plain BOM, gzip GFF3 without a version line, GFF3 line 1 split across members and gzip FASTA under a 1 GiB `header_bytes`).
  - Measured: a gzip BOM + 5 GiB, Node: 26.0 s and `FH_E_RANGE` before, 0.036 s and R7 after (natively 0.53 s before, under 1 ms after); written combines unchanged within noise. Least free memory for a 2 MiB gzip FASTA 5.5 → 2.5 MiB, gzip GFF3 10.1 → 2.1 MiB; a gzip combine under a 1 GiB `header_bytes` was `FH_E_RANGE` at any memory and fits from 2.5 MiB. Parity cases byte-identical to main af98c82 (43,683, modulo checkout path).
  - Remaining behind the output buffer, as on main: the rejections that come only once the header is stamped (a stamped record that fails validation; a generated header past `header_bytes` or `header_lines`).
  - Review of #328 (LOW): the unended GFF3 version line (`##gff-version 3`, `##gff-version 3.1.26`, `##gff-version 3 \t`, no line end) was `OutOfMemory` with the buffer failing where memory enough gives G1; now G1, the same diagnostic, plain, gzip, BGZF and 4-byte members (engine regression).
  - Docs: contract (combine memory, Versioning), Wasm README, CHANGELOG.
- [x] T088 Tools#310: making a gzip decoder with memory nearly full trapped in Wasm. `gzip::Decoder::new` builds flate2's `Decompress::new`, so zlib-rs's `Inflate::new`, which asserts that `inflate::init` succeeded (zlib-rs 0.6.9 and 0.6.10, and flate2 1.1.11, have no fallible constructor), so a failed allocation of its state was a panic, and its 64 KiB output buffer was infallible too: a trap (`FH_E_INTERNAL`, the instance poisoned). Measured on main 607c34e (Node, a gzip `fasta-lf.fhr.fasta`): the chunked SeqCol's first gzip feed trapped at every 256-byte step from 0 to 112,896 bytes free ("memory allocation of 65536 bytes failed", or zlib-rs's assertion, at 185 of them between 256 and 47,360), and gave its result from 113,152; every other call and stream in that sweep reserves working room first (256 or 512 KiB) and gave `FH_E_RANGE` there, never a trap, at 2 KiB steps to 1 MiB. Not in that sweep (review of #329): the FHGFF3 header report (`fh_gff3_header_report`) reserves no working room either, and trapped on main at its decoder for a gzip target or a gzip genome.
  - Allocation path (zlib-rs 0.6.9 with flate2's `rust-allocator` feature): `inflate::init` makes one allocation through the Rust global allocator, `Layout(INFLATER_BYTES, 64)`, the state and the 32 KiB window together (47,360 bytes on wasm32, 47,552 on x86_64, 47,488 on aarch64: zlib-rs's `State` has pointer-sized fields, and its `Crc32Fold` holds a 64-byte PCLMULQDQ accumulator only on x86_64), and returns `MemError` when it is null; `stable::Inflate::new` asserts `Ok`. zlib-rs's `zalloc`/`zfree` hooks would let a caller see the failure, but neither `zlib_rs::Inflate` nor flate2's `Decompress` exposes them or a fallible constructor (checked: zlib-rs 0.6.10, released 2026-12-15, and zlib-rs and flate2 main). Nothing else in the decoder allocates but its boxed member header (under 100 bytes) and the 64 KiB buffer; `reset` and `decompress` allocate nothing.
  - Fix, no dependency change: `gzip::Decoder::try_new` (`new` calls it): the output buffer is reserved fallibly (guaranteed), and in Wasm (`combine::room::RESERVED`) a block of the inflater's exact layout (`gzip::INFLATER_BYTES`, `INFLATER_ALIGN`) is reserved fallibly and freed immediately before `Decompress::new`, with no allocation between. The module's allocator hands that block over: a freed block of that layout is kept until the next allocator call, which gets it if it asks for that layout and otherwise first returns it to the system, so the system allocator sees the same requests in the same order as before (least memory unchanged) and the inflater's request cannot fail once the reservation succeeded. Allocations are made in `new`'s order. Every caller reports the failure as its out-of-memory error, never a verdict: the strip pump (`out_of_memory`, and `StripError::Engine` with the decoder's message), the verify read (a bounded stream is out of memory and poisoned), combine's and the parent-link call's counting passes (`metadata_room` fails), the parent-link sniff, the header report's gzip checks; `CombineError`, `VerifyError`, `SeqColError`, `VitalStatsError`, `ParentLinkError` and `StripBytesError` map it from `EngineError`, the chunked SeqCol (`seqcol_stream_feed`/`finish`) from the stripper's flag, and `Failure` (Wasm), `engine_error_code` (C) and PyO3 map what is left to `FH_E_RANGE`/`MemoryError` (`gzip::decoder_memory`).
  - Guaranteed vs heuristic, in Wasm: the decoder's construction is now guaranteed to be `FH_E_RANGE` or succeed (the buffer and the inflater's block are fallible reservations; the hand-off is the module's own allocator, pinned by the layout tests below), on every path. Its two small allocations (the member header, the boxed decoder, each under 4 KiB) are served by the emergency block when memory is full, as every small allocation is (the existing residual: a call that finds the emergency block already spent and under about 1 KiB free can still trap). What follows the construction on each path (the framer, the diagnostic, the result) is covered by that path's working room as before, a heuristic (256 KiB for the strip, verify, convert and vitalStats streams and the whole-input SeqCol; 512 KiB for the whole-input strip, combine and the parent-link call); the chunked SeqCol and the FHGFF3 header report have no room: the sweep below finds no trap after their decoders, but for the header report only the decoder's construction is guaranteed, and the rest of the call (its scan, its record, its report) can still trap with memory nearly full, as on main. Natively nothing is reserved (`try_new`'s buffer is fallible; a failed inflater allocation is zlib-rs's panic, contained as `FH_E_INTERNAL`): allocation failure stays not contained there (C ABI README).
  - Residual, upstream: a fallible constructor would make the hand-off unnecessary: in zlib-rs `stable.rs`, `impl Inflate { pub fn try_new(expect_header: bool, window_bits: u8) -> Result<Self, InflateError> }` (the body of `new` returning `Err` instead of asserting, `new` then `try_new(..).expect(..)`), and in flate2 a `Decompress::try_new(zlib_header: bool) -> Result<Decompress, DecompressError>` (its `InflateBackend::make` fallible for the zlib-rs backend). Until then the hand-off depends on the layout zlib-rs asks for: a zlib-rs update that changes it fails `tests/gzip_decoder_memory.rs` (x86_64 and aarch64, as CI runs it) and `fh_test_inflater` (wasm32, Node and Chicory), and without the fix the module degrades to the reservation as a probe, not to a trap-free guarantee.
  - Tests: engine `tests/gzip_decoder_memory.rs` (the inflater's layout; an allocator that refuses the decoder's buffer: `try_new` reports it, and every whole-input and stream entry point, strip, stripper, SeqCol, vitalStats, bounded and unbounded verify and validate, convert, combine with a gzip sequence and with gzip metadata, parent links with a gzip parent and a gzip target, gives its out-of-memory error, then its result with the buffer allowed; the header report with each of its decoders refused in turn: a gzip target's read, then for a misplaced header `gzip_fault`, and a gzip genome's read, then for a genome whose framing fails `source_gzip_fault`); the fault build's `fh_test_inflater` (Node, Chicory: the inflater's allocation was the reserved block); Node `api-memory-7`/`-8` and Chicory `aGzipDecoderMadeWithMemoryNearlyFullIsRangeNeverATrap`: every call and stream that decodes gzip (strip, verify, validate, SeqCol, vitalStats, combine, convert, parent links, the header report of a gzip target with a misplaced header and of a plain target with a gzip genome whose framing fails; the verify, validate, strip, SeqCol, vitalStats, convert and combine streams) with all memory taken but its inputs and `free` bytes, `free` 0 to 256 KiB (Node 1 KiB steps, Chicory 4 KiB), across the call's own edge (Node 256 B, Chicory 1 KiB) and for the chunked SeqCol 40 to 120 KiB (Node 64 B, Chicory 512 B): `FH_E_RANGE` or the result (equal to the result with memory to spare), never a trap, the instance usable after.
  - Measured after (Node), one set: the merged branch (with main cc9a86a, T086 and T087) against main cc9a86a, every gzip path above (17), all memory taken but the inputs and `free` bytes, `free` 0 to 1 MiB at 2 KiB steps. Main traps 56 times in the chunked SeqCol and the header report of a gzip target (0 to 112,640 bytes free) and 81 times in the header report with a gzip genome (0 to 163,840); the branch 0 times, `FH_E_RANGE` there. Each path's least memory is the same in both at this step: strip 526,336; verify, validate and their streams 724,992; SeqCol 264,192; vitalStats and its stream 376,832; combine 663,552; convert and its stream 761,856; the chunked SeqCol and the header report of a gzip target 114,688; the header report with a gzip genome 165,888; parent links, the strip stream and the combine stream need more than 1 MiB. Across builds the edges move with the module's layout by up to about 10 KiB (an earlier build: convert -9,472 bytes, the combine stream +768), not with the hand-off, so least memory is unchanged within that build-to-build variation. Results byte-identical whenever memory suffices (parity cases identical); C ABI 0.7, Wasm interface 0.10 (`fh_test_inflater` is in the fault-injection build only), Rust 1.85, dependencies and notices unchanged.
  - Docs: contract (Conventions, Versioning), Wasm README (Limits), C ABI README (not contained), CHANGELOG.
- [x] T089 Tools#307: reading a very long number took time quadratic in its digits (natively 2.9 s to validate and read 900,000 digits, 4.8 s to combine them; Node 20.7 s and 32.2 s). Cost, before (one machine, release, `x-n: 1000...0`): `Number::parse_int`/`parse_decimal` built a `BigInt` with `num-bigint`'s `parse_bytes`, which multiplies the whole value by 10^19 for every 19 digits (about 1 s for 900,000 digits, 14 s for 3,000,000); `canonical()` (so `json_text()`, `Value::to_json` for the schema check, `Display`, `PartialEq`) and the serializer's `str(int)` printed it back with `to_string` (by halves since num-bigint 0.4.8, about 0.2 s for 900,000 digits); a decimal's trailing zeros were divided out one at a time (quadratic: 44 s for 270,000 digits). A validate then `read_metadata` parsed twice and printed twice; a combine parsed 3 times and printed 7 times (the read, the writer's number check and emitter, the stamped record's validation). Design: `Number` keeps the mantissa as its decimal digits (sign, digits without leading zeros, empty for zero; the same mantissa and exponent as before, decimals normalized, integers not), as at most two ranges of the lexeme (a decimal's digits straddle its point); a `0x`/`0o` literal's value (and `from_bigint`'s) stays a `BigUint`, as before, written in decimal by num-bigint where a text needs it (keeping its decimal digits instead took 2.4 times the memory: a combine of 250,000 hex digits needed 0.56 MiB more free memory in Wasm, so that design was dropped). `canonical`, `json_text`, `scientific` (`to_f64`, R13), `int_text` (new, crate-private: the serializer's `str(int)` and `jsonschema`'s `repr`), `py_int_over_limit` (digit count), `as_i64` (decided by digit count past 19 digits), `same_value` and `expanded_digits` (bits counted on the stack for at most 1,000 digits, no allocation, as before) read the digits; `Debug` is written as the derive wrote it (formatter flags too). `to_bigint` builds the value by halves (`radix::parse_decimal`: O(M(n) log n) with num-bigint's Karatsuba/Toom-3; 0.09 s for 900,000 digits, 0.6 s for 3,000,000), used only where arithmetic needs it (Python dict keys, GFF3 header report comparisons, FHT C1, PyO3). No new dependency; no digit limit (W0); no new allocation in the room estimates. A Newton-reciprocal (Barrett) conversion to decimal was tried and dropped: with num-bigint's multiplication it was slower than its `to_string` (already by halves, with schoolbook division) up to 3,000,000 digits.
  - Measured (one machine, release; validate then read / combine; before → after): native 100,000 digits 0.047 → 0.008 s / 0.081 → 0.040 s; 300,000 0.35 → 0.024 s / 0.66 → 0.067 s; 900,000 2.88 → 0.14 s / 4.80 → 0.18 s; 3,000,000 (raised limits) 54.1 → 0.39 s / 66.0 → 0.61 s. Node (verify / combine): 300,000 1.03 → 0.048 s / 1.89 → 0.12 s; 900,000 20.7 → 0.082 s / 32.2 → 0.27 s; 3,000,000 0.28 s / 0.91 s after. Chicory (JDK 21; first call in a fresh JVM / second call; the machine loaded by test suites during the runs before): the jar's translated module (`FhCore.load()`), 300,000 verify 9.4/5.9 → 1.1/0.6 s, combine 19.1/13.7 → 2.6/0.6 s, 900,000 verify 48.2 → 1.5/1.1 s, combine 177.9 → 3.9/2.1 s; translated at run time, 900,000 verify 71.5 → 2.3/1.7 s, combine 164.4 → 7.8/3.0 s. Peak memory: native RSS 28.9 → 24.9 MB (read) and 32.3 → 27.7 MB (combine) at 900,000 digits, 65.9 → 50.7 and 76.1 → 62.9 MB at 3,000,000; Wasm linear memory after the call equal (verify) or smaller (combine 26.7 → 25.4 MB; Chicory 26.8 → 25.4 MB); the least free memory a Node combine needs (binary search, 64 KiB): 500,000-digit decimal 6.75 → 6.75 MiB, 250,000 hex digits 7.19 → 7.19 MiB, 900,000-digit integer 20.06 → 19.75 MiB. `0x` literals: time and memory as before (native read of 900,000 hex digits 0.32 s both; Node 900,000 read 5.5 → 4.7 s, combine 9.3 → 7.4 s). Every result digest equal before and after (native, Node, Chicory; every shape: YAML and JSON integers, negative, hex, decimals straddling the point).
  - Remaining: a long `0x`/`0o` literal still costs num-bigint's decimal printing at each step that writes it (O(n^2) asymptotically, by halves with schoolbook division), as before; faster needs division faster than num-bigint's, or keeping its decimal digits (more memory). Found, not changed (results must stay identical): Rust's `f64` parsing stops reading an exponent at 65,536, so the exact text of a decimal with 655,360 or more digits after its point (`1.000...01`) reads as infinity and is rejected as R13; `canonical()` and `expanded_digits()` overflow `i64` for exponents within about 1,000 of the limits, as before: called directly on such a number (`1e9223372036854775807`; also through `Display` and `==`) they panic in debug builds and, in release builds, wrap and ask for about 2^63 bytes, which aborts the process (the engine never calls them on one: R13 rejects it first; the differential test skips those calls near the limits in release builds); past 1,000 digits an integer's canonical and JSON text is `<digits>e0` (so `Value::to_json`, and JSON written from it, reads back as a decimal), as before.
  - Tests: a differential test against the previous implementation (`value_before_307.rs`, kept verbatim, test only) over generated literals (signs, leading and trailing zeros, `0x`/`0X`/`0o`, points, exponents to the `i64` limits, malformed text, lengths around 19, 309, 1,000, 1,024 and 4,300 digits and up to 6,000; 4,000 by default, 150,000 run in debug before and after the review fixes; `FH_NUMBER_ROUNDS`) and long literals to 41,000 digits in every form: kind, lexeme, `Debug` (with flags), canonical, JSON text, `to_bigint`, `as_i64`, `to_f64`, `as_f64`, the Python checks, R13, `expanded_digits`, `int_text`, `from_bigint` and `==` all equal (panics too); `radix` against `parse_bytes` around every split size; `expanded_digits`' stack bit count against `BigUint::bits`; the common calls (validate, read, combine; YAML and JSON metadata) convert no digits to binary (a counter); `tests/long_numbers.rs`: 900,000-digit integers (YAML, negative, JSON) and a 500,000-digit decimal read, validate and combine exactly (the diagnostics the same as a short value's, the header writing the digits), and reading and writing a number takes about 27 times as long for 27 times the digits (28 to 32 times, bound 100, each size the least of 7 runs timed in turn; fails on main: 228 times); the Node combine memory sweep (`api-memory-1`) gains a 900,000-digit integer, a 250,000-digit hex integer and a 500,000-digit decimal (FH_E_RANGE or the result at every step, never a trap). Parity cases byte-identical to main's (43,683, modulo checkout path).
  - Docs: CHANGELOG; research 006 R2 (how numbers are kept). The contract's text is unchanged (no interface change). C ABI 0.7, Wasm interface 0.10.
- [x] T090 Tools#336: in Wasm, combining YAML metadata with a one-line flow list of 150,001 items (`x-m: [1, 1, …]`, metadata-yaml → FASTA) trapped ("memory allocation of 4194304 bytes failed", FH_E_INTERNAL, the instance poisoned) from about 16.0 to 20.88 MiB free instead of returning FH_E_RANGE (first result at 20.94 MiB; `1.5` items 22.81 MiB). Cause: the YAML reader checks an outermost flow collection against PyYAML's reading (`yaml_flow::pyyaml_flow`, at the collection's start event) whole before its first node is read: the text as chars (`PyScan::chars`, 4 bytes a char of the whole text), every token (two or more an item, each with its scalar's `String`), and every event (each with a clone of that `String`), all infallible and growing with every item, past `yaml_nodes` (20,000; these records are rejected at the node limit once the check is done). The read's room (`metadata_room`: 512 KiB, 12 bytes a byte, 512 bytes a node with the nodes capped at `yaml_nodes`) does not cover them, so the 2 MiB chars, the 4, 8 and 16 MiB token and event growths met full memory. Same path, measured on main 8a0de8e (Node, 64 KiB steps from 12 to 48 MiB free): combine and validate of a flow list of integers (82 and 73 traps), decimals (combine 52), a flow mapping of 150,001 keys (combine 270 traps and no result by 48 MiB, validate 191), a flow list of one-item lists (combine 368, validate 200); at 512 KiB steps (combine, to 40 MiB) quoted strings, a multi-line flow list and a list of flow mappings (6 to 30 traps each), at 1 MiB steps verify of the list as a FASTA header, convert and restamp (4 to 7 each), and FHGM (its sweep below); not affected: block lists (the node limit stops them as their nodes are read), JSON metadata (no such check), strip (no YAML read).
  - Fix, no dependency change: (1) only the events of the nodes the loader can still read are ever compared (it fails the first node past `yaml_nodes` before comparing it), so the check keeps the scalars' values and the events for those nodes only: `pyyaml_flow` takes a budget (`yaml_nodes` less the nodes read before the collection, plus the collection's own), past which a scalar token keeps no value (every scalar event within the budget comes from one of the first `budget` scalar tokens) and the parser keeps no events (`FlowRead::truncated`: the first node past it and everything after; the Ends before it are kept), while the scan and parse still run to the collection's end, so every refusal is found as before; a `saphyr-parser` event past the kept ones is refused as before (an End where PyYAML has a node; a node fails the limit first), so `flow_events` is not cleared when truncated. Past the budget the check holds only its token table (16 bytes a token in Wasm) and the chars, and builds no scalar's text (review of #339: `Scanner::keep`; the pieces whose emptiness decides the scan, a plain scalar's folded spaces, are still built). Within the budget the allocations are exactly main's (the same values, clones and growths, in the same order: an event is made before its table grows, as `push(event())` makes it; growing first moved the FHGM sweep's "a large predecessor" edge from 8.21 to 9.78 MiB), so a read that fits does not move in memory (a first design that named the values by range in one buffer used less memory but moved later allocations: a combine of a flow list of 19,000 numbers needed 208 KiB more free memory, a restamp of a 4,000-item list 352 KiB; dropped). (2) While a call's record-check room is armed (`combine::room::SchemaRoom`, Wasm only: combine whole and chunked, the bounded verify/validate/convert reads whole and chunked, the parent-link call; `room::fallible_growth`) everything the check allocates grows fallibly: the chars as `collect` sizes them (`PyScan::try_chars`: an exact initial capacity from the iterator's lower bound, then the amortized growth `extend` makes, by `try_reserve`), the tokens and the events by `try_reserve` (the growth `push` and `insert` make), the possible-simple-key table by `try_reserve(1)` when it is full (the `reserve(1)` its `insert` makes; review of #339: past 112 and 224 keys its growths are over 4 KiB), each scalar's text and the pieces it is built from (`take`, the escapes, the folded spaces and breaks) by `try_reserve` (the growth `collect`, `push` and `push_str` make; review of #339: these were infallible, so a scalar over the emergency block's 4 KiB after the token table had taken nearly all memory trapped), and the events' copies of the kept values exactly sized (as `clone` makes them); a growth that fails stops the check (`FlowError::OutOfMemory`), the loader records it in the room (`room::growth_failed`, the room's `Faulted`, as for a check whose room does not fit) and returns a refusal (`YAML`, "memory ran out reading a flow collection", never a pass), and the call that armed the room returns its out-of-memory error (`FH_E_RANGE`, its message for a check whose room did not fit: "memory ran out reserving room to check the metadata (n bytes)" in combine, "the record" in verify and convert). FHGM arms the same room around its header reads while its own room is armed (`HeaderFailure::OutOfMemory` → `FhgmTryError::OutOfMemory`). After a failed growth the loader builds nothing more (`PyScan::out_of_memory`: its error path skips the tab check, whose char table may be what could not grow; review of #339), and the parent-link call checks the room after each parent's reference view, which re-reads the parent's header under the armed room, and before its report (review of #339: a failure in the last parent's re-read was a `raised` view). Natively nothing is armed and everything grows infallibly, as before. Guaranteed vs heuristic: in those calls nothing the check allocates can trap (every allocation in `yaml_flow` is fallible while armed, and so is the char table); what the loader builds after it from the kept events (`saphyr-parser`'s own buffers, the values, at most `yaml_nodes` nodes) is covered by the read's room as before, a heuristic (12 bytes a metadata byte, 512 bytes a node).
  - Results byte-identical whenever memory suffices: parity cases (43,683) identical to main 8a0de8e (sha256 935f021d73d32b167a933362afe43e1bd46ac06493656b5763501eb05e67d5a5); the check's acceptance and value tests unchanged and run both ways (fallible and not). C ABI 0.7, Wasm interface 0.10, Rust 1.85, dependencies unchanged.
  - Measured (Node; least free memory for the first result, 64 KiB steps; before → after; every step after FH_E_RANGE or the result): combine of a flow list of 150,001 integers 20.94 (82 traps) → 15.81 MiB (0 traps); validate 20.88 (73) → 16.31; decimals combine 22.81 (52) → 19.56, validate 21.06 (0) → 21.06; a flow mapping of 150,001 keys combine none by 48 MiB (270) → 31.19, validate 46.63 (191) → 34.69; one-item lists combine 42.56 (368) → 29.81, validate 33.56 (200) → 21.94. Every existing Node memory edge (api-memory-1 to 8, the bounded sweeps, FHGM, parent links) is identical to main's, among them a combine of a flow list of 19,000 numbers (44,826,624 bytes) and a restamp failing its schema item by item (18,743,296). Review of #339 (scalars over 4 KiB beside many items; free memory swept in Node from 18 MiB): a combine with four 100,000-char strings after 177,000 empty lists, main 136 traps at 32 KiB steps to 26 MiB and no result, the first fix (PR head b410cad) 9 traps at 16 KiB steps ("memory allocation of 100000 bytes failed" from 21.77 MiB), now 0 and the first result at 23.66 MiB; a restamp with them in its FASTA header, main 179 traps and no result by 30 MiB, the first fix 4 (from 24.44 MiB), now 0, first result 26.31; with the strings before the lists, combine main 258 traps (first result 37.94), now 0 (29.94), validate after them main 218 (36.94), now 0 (23.31). Every existing edge is again identical to main's (the full Node suite, compared line by line).
  - Tests: engine `yaml_flow` `events_stop_at_the_first_node_past_the_budget` (every budget: the kept events a prefix up to the first node past it; refusals past it still found), `a_table_that_cannot_grow_is_out_of_memory` (every fallible growth refused in turn, full and small budget, test-only `refuse` counter, over every form of scalar: `OutOfMemory`, then the reading unchanged), `a_scalar_past_the_budget_builds_no_text` (100,000-char plain and quoted scalars past the budget: no growth asks for 100,000 bytes; within it one does), `long_scalars_that_cannot_grow_are_out_of_memory` (long strings after and before 2,000 empty lists, each growth refused in turn), the acceptance and value tests run fallibly too; `yaml` `a_flow_check_that_runs_out_of_memory_faults_the_armed_room` (armed, each growth of the load refused in turn, the char table included: a refusal and the room's fault; armed with memory enough, and not armed: the load unchanged, nothing fallible natively; with a tab in the text, no char table is built after the failure: `PyScan::chars` asserts it, and the test fails without the early return). `parentlink` `a_parent_header_that_cannot_grow_is_out_of_memory` (review of #339: `room::armed_everywhere`, test-only, makes `SchemaRoom::arm` arm natively, and each of the 1,848 fallible growths of a parent's flow list of 301 items is refused in turn through `try_verify_parent_links`: every one is `OutOfMemory`, 924 in the parent's read, "check parent 0", and 924 in its reference view, "check the header of parent 0"; without the two new room checks, growth 925 returns a report). Node: `api-memory-1` combine gains a flow list of 150,001 integers, decimals, quoted strings, one-item lists, single-pair mappings, a flow mapping of 150,001 keys and a restamp with the list in its FASTA header (256 KiB steps), and (review of #339) long strings after and before 177,000 empty lists and a restamp with the first in its FASTA header, the chunked combine the list of integers; `api-memory-3` parent links a parent with a flow list of 150,001 one-item lists (no step ran out in the reference view's re-read itself; that fix is tested natively, below); `api-memory-4` FHGM an extension of the list; new `api-memory-9`: validate (integers, decimals), verify of the FASTA header, convert to FASTA and (one-item lists) to GFF3, the validate, verify and convert streams, validate of long strings before 177,000 empty lists and the verify stream of the FASTA header with them after (boundedSweep, 64 KiB steps). Each step is FH_E_RANGE or the result, never a trap; on main every one of these tests fails with a trap (combine: "memory allocation of 2097152 bytes failed" at 17.2 MiB free; the chunked combine at 16 MiB; FHGM 8 MiB at 18.3 MiB; validate 4 MiB at 17.8 MiB). Chicory: `aYamlFlowCollectionOf150001ItemsIsRangeOrTheResultNeverATrap` (combine of the list of integers; shapes that outgrow the read's room so that steps reach a failed fallible growth: combine of one-item lists and, review of #339, of long strings after empty lists, validate with them before; 4 MiB steps to the first result and 512 KiB steps around it, about 64 s locally: with ten shapes at 1 MiB and 256 KiB steps it took 286 s and the Java 21 job hit its 45-minute limit in CI, so the other shapes and calls are left to the Node sweeps; the job's limit is now 60 minutes, as it takes about 43 on main; fails on main: "memory allocation of 2097152 bytes failed" in the combine at 17,229,032 bytes free).
  - Docs: contract (combine memory), Wasm README (Limits), CHANGELOG.
  - Remaining: the FHGFF3 header report reserves no room for reading its records (as T088 says) and grows the check's tables infallibly, as before; the room for the rest of a read stays a measured allowance, not a bound.
- [x] T091 Tools#338: in the Chicory host, `new FhCore(module, true)` cached run-time-compiled machine factories in a `WeakHashMap` keyed by `WasmModule`, whose equality is structural (custom sections and the digest not compared). A second parse of the same bytes, or a module differing only in custom sections, got the first module's factory, and Chicory's `MachineFactory` (identity check) threw `IllegalArgumentException("Instance module does not match factory module")` from the constructor; and since the factory strongly references its module, no entry was ever evicted (the module, its classes and class loader lived as long as the JVM). `load()`, `loadInterpreted()` and `new FhCore(FhCore.bundledModule(), true)` (always the same object) were unaffected.
  - Fix, no dependency change (Chicory 1.7.5, its public `MachineFactoryCompiler.builder(module).withCache(cache).compile()` and `Cache`): (1) translated class bytes are cached by the module's digest (the parser's SHA-256 of the whole bytes, custom sections included) in softly held entries (about 2.0 MB for the bundled module; dropped under memory pressure, then translated again); a cache hit loads a fresh copy of the classes for the caller's module object, so the identity check holds by construction; (2) each digest keeps its live translations weakly, one per module object, and each compiled `FhCore` holds its own, so instances of one module object share one set of classes, collected with the last instance (module, classes and class loader no longer retained), and two live module objects of the same bytes each keep theirs; `bundledModule()`'s translation is held for the life of the JVM, so `new FhCore(FhCore.bundledModule(), true)` translates once, as before; (3) a per-digest lock, outside the map's own locking, makes concurrent first instances of one digest translate once while other digests never wait (the sweep of unused digests skips a locked entry and marks the entries it removes retired, so a caller holding a retired entry starts again with the current one); `bundledModule()`'s translation is set once; (4) a module without a digest (`DIGEST_ALGORITHM=none`, `WasmModule.builder()`) is translated for every instance, uncached. `load()` and `loadInterpreted()` unchanged; translation and instantiation failures stay Chicory's runtime exceptions (not `FhException`), as before.
  - Measured (JDK 21, the bundled 5.17 MB module, one machine): first translation 2.3-4.3 s; another parse of the same bytes loads its classes from the cache in 0.19-0.54 s (parsing itself about 1 s).
  - Tests: `RunTimeTranslationTest` (the bundled module translated once and kept across a GC; two live parses of the same bytes alternating, one set of classes each; a sweep forced between fetching a digest's entry and locking it, still one translation, through package-private seams `TRANSLATIONS_MADE` and `beforeTranslationLock`; two parses of the bundled bytes, each compiled, answering `info()` and a verify as `load()` does, and the first again; modules differing only in a custom section; a module without a digest; 8 threads constructing from a shared module, own parses and a custom-section variant; a dropped compiled instance releases its module, judged only when GC clears a control object). On origin/main, run as a class, 4 of 5 fail with the `IllegalArgumentException` (the release test among them, at its construction: an earlier test cached an equal module), and the release test run alone fails with "a compiled FhCore's module stayed reachable"; the module-without-a-digest test passes on main.
  - Docs: CHANGELOG, Wasm README (JVM), `FhCore` Javadoc. Wasm interface 0.10, C ABI 0.7.
- [x] T092 Tools#334: `Number::canonical()` (so `json_text`, `Display` and `==`) and `Number::expanded_digits()` overflowed `i64` for a nonzero number whose exponent is `i64::MIN` or more than `i64::MAX` less its digit count (the condition #332's differential test documented; the same on main before #332). A debug build panicked ("attempt to negate with overflow", `-i64::MIN`; "attempt to add with overflow", `length + exponent`); a release build wrapped, and `canonical` then asked for about 2^63 bytes (a "capacity overflow" panic, or an allocation failure, which aborts the process). The issue said R13 rejects such numbers first, which holds for the positive side only (they overflow binary64): an exponent of `i64::MIN` (`0.1e-9223372036854775807`, `-12.34e-9223372036854775806`, `5e-9223372036854775807`) underflows to zero, R13 passes it, and the schema check's `json_text` panicked, so reading, validating, combining or converting such a record, JSON or YAML (`x-n: 0.1e-9223372036854775807`), was natively `Internal` (debug "attempt to negate with overflow", release "capacity overflow") and in Wasm a trap, FH_E_INTERNAL, the instance poisoned (on wasm32 the wrapped size fits, and the garbled text then fails `Value::to_json`'s "canonical number text is valid JSON: EOF while parsing a value"; main 1f15c74, Node).
  - Fix, behaviour chosen: the calls are total and exact. Every such value's positional form is far past 1,000 digits, so its canonical text is the exponent form, `<digits>e<exponent>` with the exact exponent, already what `canonical` writes past 1,000 digits; no saturation, no error, no new type. `canonical_of` compares sizes in `i128` (the digit count and the exponent; no `i64` arithmetic on the exponent left), and zeros are reserved only after the 1,000-digit check (at most 1,000), so no allocation grows with the exponent; `expanded_digits` tests `exponent >= -1000` instead of `-exponent <= 1000`; `as_i64`'s digit-count test saturates. The other exponent arithmetic was already checked: `parse_decimal` (`checked_sub`, `checked_add`; an exponent past `i64` is a parse error), `to_bigint` and `as_i64` (exponent within 0..=4096 before any cast), `scientific` (writes the exponent), `same_value` (compares it), `int_text` (an integer's exponent is 0). `==` stays canonical-text equality, now total. A number whose exponent is `i64::MIN` has the canonical text `<digits>e-9223372036854775808` (in a report's metadata, for example); so that it reads back (review of #341), `parse_decimal` now reads a written exponent anywhere in `i64`, `-9223372036854775808` included (before, `-9223372036854775807` to `9223372036854775807`; as `u64`, then `i64::try_from` of the signed value): only wider, nothing read before is refused. Still refused, with the same `NumberError` (in JSON, JSON.syntax): a written exponent past `i64` (`1e-9223372036854775809`, `1e9223372036854775808`), and one that less the digits after the point goes below `i64::MIN` (`0.1e-9223372036854775808`, and `1.0e-9223372036854775808`, refused before its trailing zero is moved back, as `1.0e-9223372036854775807` was before). So every normalized exponent in `i64` has a canonical and JSON text that reads back as the same number. The writers write a number whose exponent is `i64::MIN` as Python's float does (`0.0`, `-0.0`), as they write `0.1e-400`, and never write a positive one (R13).
  - Results byte-identical for every number the old code read and did not overflow: the differential test against `value_before_307.rs` agrees outside the region, debug and release alike (a lexeme written with the exponent `-9223372036854775808`, which the old code refused, is compared with the old reading of the same lexeme at `-9223372036854775807`, one exponent lower, or refused when a digit follows the point); parity cases (43,683) identical to main 1f15c74 (sha256 a82e8fabb02ed8d9734ee4d5339b4acfd546c4bbe8b73bec75b78456f0497460).
  - Tests: engine `value` `exponents_at_the_i64_limits_are_exact` (1 to 50 digits, signs `-`/`+`/none, leading zeros, integer mantissas and decimals split after the first digit and in the middle; exponents `i64::MAX`, `i64::MAX - 1`, the last the old code did not overflow and the first it did, `i64::MIN`, `i64::MIN + 1`, `-i64::MAX + 50`; 4,788 numbers, 588 with exponent `i64::MIN`): canonical, JSON text, `Display` and `scientific` are the exponent form, `expanded_digits` 0, `==` against 400 others (same sign, digits and exponent only) and the negation, `to_bigint`, `as_i64`, `is_integral`, `differs_in_python`, `to_f64`/`as_f64` (an infinity or a zero of the lexeme's sign) and R13 (`overflows_binary64`); `exponents_at_the_i64_limits_through_the_engine` (JSON, and YAML for the decimals: validate, read, combine; R13 for a positive exponent, the number read for a negative one); the differential test (`numbers_match_the_implementation_before_tools_307`) no longer skips the region in release builds (`wraps_in_release` removed): there it compares with the exact expected texts, `expanded_digits` 0 and `==` as sign, digits and exponent; every number either test reads (4,000 generated lexemes, the long literals, the boundary numbers, lexemes written with `-9223372036854775808`) reads back: `parse_json(json_text())` and `parse_decimal(canonical())` give its exact value, and for a decimal an equal `Number` (an integer past 1,000 digits is written `<digits>e0`, which reads as a decimal); the refused edges above are refused. All run in debug and release. Node: `numbers with exponents at the i64 limits are results, not a trap (Tools#334)` (below binary64, `1e-9223372036854775808` too: validate's diagnostics those of `0.1e-400`, the report's metadata the exact canonical text and, validated again, the same metadata, combine written, verified and byte-identical to `0.1e-400`'s; past `i64`: JSON.syntax; above binary64: R13, combine rejected; the instance not poisoned; on main's module it fails, FH_E_INTERNAL).
  - Docs: CHANGELOG. C ABI 0.7, Wasm interface 0.10, Rust 1.85, dependencies unchanged.
- [x] T093 Tools#335: an integer of more than 1,000 digits had `<digits>e0` as its canonical text (`Number::canonical()`, so `json_text()`, `Display`), the form `canonical` uses for a decimal whose positional form is past 1,000 digits. JSON written from it (`Value::to_json`, which `serde_json` serialises as `<digits>e+0`) read back as a decimal: a record with a 50,000-digit integer, written to JSON and read again, failed R13 (the decimal overflows binary64), and smaller ones came back as floats.
  - Fix, behaviour chosen: an integer's canonical and JSON texts are its digits at any length (`-?[0-9]+`, the same as `int_text`, Python's `str(int)`); a decimal keeps the exponent form past 1,000 digits, unchanged. One condition in `canonical_of`: the exponent form applies to decimals only (an integer's exponent is 0, so its positional text is its digits and nothing grows with an exponent). `==` (same kind and value) and every other `Number` result are unchanged.
  - Consumers checked: combine/convert header lines, YAML/JSON emitters and export write integers with `serialize::number_text` (`int_text`), so emitted bytes, checksums and digests are unchanged (probe: combine output identical before and after for 1,001-digit integers in an extension, `vitalStats.N50`); export's lossless-number check compares canonical texts of the same kind both ways, unchanged; FHT C1 sums, `as_i64`, PyO3 integers (`to_bigint` bytes) and the HTML microdata writer (lexeme) do not use the text; the Rust engine has no JSON-LD writer (the spec's huge-integer value object, JSONLD.md J1, holds the integer's decimal digits, which this now matches); JSON Schema results are unchanged (`jsonschema` with `arbitrary-precision` reads `<digits>e0` and `<digits>` as the same integer for `type`, ranges, `enum`, `uniqueItems`).
  - Outputs that change, integers of more than 1,000 digits only: metadata JSON (Wasm read/report `metadata`, the C ABI parent-link reference metadata JSON, the schema check's instance) writes `<digits>` for `<digits>e+0`; `fh_value_number_text` and the Rust `canonical()`/`json_text()`/`Display` give `<digits>` for `<digits>e0`; schema messages (`<digits>e+0 is not of type 'string'`) and the YAML duplicate-key message (`found duplicate key <digits>e0`) show the digits, as Python's `jsonschema` and PyYAML show such an int (up to Python's 4,300-digit `str` limit). A Python host reading such JSON with `json.loads` now gets that limit's `ValueError` past 4,300 digits, where `<digits>e+0` loaded silently as `inf`. Parity cases: 13 of 43,683 change, only their `json` (`rc` unchanged): the `parent_links` cases whose parent metadata has such an integer (`parent-links/reads/{hex-3571,hex-3572,int-4300,int-4301,int-negative-4301}.fhr.fa/{named,auto}`, `reads/all/f0`, `reads/all/f1`, `views`), whose parent report metadata (and, where the reference view is `read`, `hex-3571` and `int-4300`, also the reference metadata JSON) writes `<digits>` for `<digits>e+0`; every other case byte-identical to main c67539e.
  - Tests: engine `value` `long_integers_round_trip_through_json_as_integers` (1,000, 1,001, signed, leading zeros, `10^1000`, a 50,000-digit negative power of ten, 50,000 sevens, a 4,000-digit `0x` literal: canonical = JSON = Display = `int_text`, read back by `parse_json` as the same integer; a 1,001-digit integral decimal and `1.0e+1000` keep the exponent form; through the engine, YAML with 50,000-digit integers read, written by `to_json`, read back as JSON: the same value, integers, the same findings, no R13); the read-back property (`reads_back`, used by the differential and `i64`-limit tests) now requires the JSON text to read back with the same kind as well as value, at any length, and an integer's canonical text to be its plain digits; the differential test against `value_before_307.rs` expects the digits for integers past 1,000 digits (and the old `<digits>e0`) and agrees everywhere else; `long_numbers` expects the digits.
  - Docs: CHANGELOG. C ABI 0.7, Wasm interface 0.10, Rust 1.85, dependencies unchanged.
- [x] T094 Tools#333: a finite decimal with 655,360 or more digits after its point (`1.000…01`) was read as infinite and refused by R13 ("a numeric metadata value must be a finite number"), while Python's `float()`, the reference reader's, reads it as `1.0`. Cause: `to_f64`, `overflows_binary64` (R13, the emitters' check) and `differs_in_python` parsed the exact text `<mantissa>e<exponent>` with `str::parse::<f64>`, which stops reading an exponent at 65,536 or more (`e-655360` is read as `e-65536`), so an exponent of -655,360 or below is read as one of -65,536 to -655,359 (a positive one, whose value overflows either way, is harmless) and a mantissa long enough that the misread magnitude does not underflow (from 65,213 digits with `e-655360`; more for exponents read nearer -655,359) is misread as a larger value: infinity (`1.` and 1,000,000 digits after the point as about 10^900000; long fractions of values near `f64::MAX`, `1.7976931348623157000…01e308`, and of tiny values, `0.000…0111…`, which underflows to 0) or a wrong finite nonzero value (`1` repeated 65,300 times then `e-655360`, which underflows to 0, as about 1.11e-237).
  - Fix, behaviour chosen: R13's question is answered from the digit count and the exponent: a value with `order` digits before its point (digits plus exponent, in `i128`) is finite up to 308 and overflows from 310; at 309 its digits decide, exactly: it overflows iff its magnitude is at least 2^1024 - 2^970 (halfway to 2^1024, a tie that rounds to even, up); a long fraction never makes a finite value infinite. The nearest binary64 (`nearest_f64`, used by `to_f64`, `as_f64`, `differs_in_python` and the order-309 case) of a mantissa of more than 800 digits whose exponent is 65,536 or more in size is parsed from its first 800 digits, then a `1` when any digit dropped is nonzero, with the exponent moved by the digits dropped: a binary64 value has at most 767 significant digits and every rounding boundary (halfway points, the overflow threshold) at most 768 (`(2^53 + 1) * 2^-1075`), so this rounds as the whole value does. Every other number is parsed from the same text as before, so its `to_f64`, `as_f64`, `differs_in_python` and `overflows_binary64` are unchanged (the differential test against `value_before_307.rs` still agrees for every generated lexeme, up to 6,000 digits). A `0x`/`0o` integer's overflow is decided from its bits (up to 1,023 bits finite, from 1,025 infinite; at 1,024 by its value, as before).
  - Outputs that change: only numbers the old parse misread (above: an exponent of -655,360 or below with a mantissa of about 65,213 digits or more): such a finite decimal is valid under R13 instead of refused, reads, combines and converts (written as Python's float: `1.0`), and its `to_f64` (Python binding, C ABI `fh_value_f64`, YAML float keys and messages) is the correctly rounded value instead of infinity or a larger finite value (where the value underflows, 0 instead of a nonzero value). Python agrees on every boundary case below (`float()` of the same literals, CPython 3.14: `1.0`, `-1.0`, `100000.0`, `1.7976931348623157e+308`, `inf`, `-inf`, `0.0`, `5e-324`, `1.0000000000000002`).
  - Tests: engine `value` `long_fractions_round_as_python_reads_them` (`1.000…01` with 65,535, 65,536, 65,537, 655,359, 655,360, 655,361 and 1,000,000 digits after the point, negative, with `e+5`; with 700,000-digit fractions: `f64::MAX` plus a tail, 2^1024 - 2^970 exactly (overflows), plus a tail (overflows, either sign) and less a tail (`f64::MAX`), an underflow to 0, the least subnormal plus a tail, the halfway points beside the least subnormal (2^-1075) and beside 1 (1 + 2^-53), exactly, plus and less a tail (a nonzero digit 700,000 places on decides the rounding): `to_f64` bit for bit, `overflows_binary64`, `as_f64`, `differs_in_python`; orders 308 (finite) and 310 (overflows) beside the decided 309; 65,300 ones `e-655360` (0, which the old parse read as 1.11e-237); the old implementation misread exactly the 14 expected, each as a larger magnitude, and agrees elsewhere; `0x`/`-0x`/`0o` integers of 1,023 and 1,024 bits and 2^1024, either side of 2^1024 - 2^970) and `long_fractions_through_the_engine` (JSON and YAML: `1.` with 655,361 fraction digits, `-2.5…e+3`, 2^1024 - 2^970 less a 655,360-digit tail are valid and written `1.0`, `-2500.0`, `1.7976931348623157e+308`; plus a tail is refused, R13); PyO3 `test_api.py::test_long_fractions_are_finite` (JSON and YAML, `exact_decimals` off and on: valid, read as Python's `float(text)` or the `Decimal` of the same sign, digits and exponent; past the range invalid) and `test_exact_decimals_are_the_canonical_text`, each under the interpreter's `decimal` and the pure-Python `_pydecimal`. Parity cases (43,683) identical to main c67539e.
  - Python binding (review of #344): `exact_decimals` built `Decimal(canonical text)`, which the pure-Python `_pydecimal` (the `decimal` of interpreters built without `_decimal`, such as the CPython 3.15 wheel-test runners) refuses past 4,300 digits (`Decimal(str)` converts the digits to an `int`): such a decimal raised `ValueError` on load, the same on main. It is now `Decimal((sign, digits, exponent))`, the sign, digits and exponent `Decimal(text)` parses from the same text, so the same value and representation under either implementation.
  - Not changed (found in review, the same on main, to be filed): `differs_in_python` compares the value with Rust's shortest `{:e}`, which can differ from Python's `repr` on ties (`2171989563243622.3`: Rust `…622.3`, Python `…622.2`); `serialize`'s `shortest_nearest` already writes Python's. Filed as Tools#348 and fixed in T095.
  - Docs: CHANGELOG. C ABI 0.7, Wasm interface 0.10, Rust 1.85, dependencies unchanged.
- [x] T095 Tools#348: `Number::differs_in_python` compared a decimal with Rust's shortest round-trip text `{:e}`. Among equally short round-trip texts Python's `repr` takes the correctly rounded one, ties to even, while `{:e}` rounds a tie up, so for a binary64 exactly halfway between two such texts the answer was wrong both ways: `2171989563243622.3` (Python prints `2171989563243622.2`) was not marked, and Python's own text `2171989563243622.2` was marked. That covers FHGM's `python-number` divergence and the header report's `schema` inexact mark (`Value::has_python_number_difference`).
  - Fix: compare with `serialize::shortest_nearest`, the serializer's Python `repr` text. Only exact ties change, in both directions: the Rust-rounded text is now marked, and Python's own text is no longer marked (fewer spurious marks for callers that fall back on the mark).
  - Tests: engine `value` `python_number_differences` (eleven ties with their CPython 3.15 `repr` pinned as literals: from the serializer manifest, signed and unsigned, and two in lower binades, `566891578549.6563` and `2.9802322387695313e-8`; each tie is marked, each Python text is not); `numbers_match_the_implementation_before_tools_307` exempts ties from the `differs_in_python` comparison (`tie_before_348`) and passes at 150,000 rounds; `fhgm_parity` `python_tie_to_even_is_marked`; `header_report` `python_tie_to_even_marks_the_schema_inexact`.
  - Docs: CHANGELOG; `specs/009-w2-writers/research.md` R1 corrected. C ABI 0.7, Wasm interface 0.10, Rust 1.85, dependencies unchanged.

## Later (not in this PR)

- [x] T013a Slice 2a (Phase 4): SeqCol (whole and chunked) and vitalStats.
- [x] T013b Combine/convert on bytes (Phase 5).
- [x] T013c Parent links on bytes (Phase 6).
- [x] T013d FHGM on bytes (Phase 7).
- [x] T013e A chunked vitalStats (Phase 8).
- [x] T013f A chunked combine (Phase 9).
- [x] T013h A chunked convert from a sequence file (the verify stream plus the writer), once the verify stream's memory in Wasm is bounded and reserved as the other streams' is. Done (Phase 10): `fh_convert_stream_new/feed/finish` (interface 0.10) over a verify stream whose memory is bounded: each feed and the finish reserve room, chunks are framed in place (except while the transport, container or a header line is undecided), the header block, GFF3 directives and documents are fallible and exactly sized, the record's evaluation room is reserved and its checks run under `SchemaRoom`. The verify stream, `fh_verify_bytes` and `fh_convert_bytes` run out as `FH_E_RANGE` where they trapped; a sequence of any size converts in about 0.5 MiB plus the record's evaluation room (12 B a byte of the header block, 512 B a node) and its check room, so more for large headers (about 23.5 MiB for 5,000 short lines). The C ABI stays 0.7; every 0.9 parity case is byte-identical but `fh_engine_new`'s. Limit order by chunking: unchanged here; fixed for all streams by T085 (first limit crossed, in byte order; decided 2026-12-13, revised; #319).
- [x] T013g The whole-input strip (`fh_strip_bytes`) with the combine's fallible, exactly sized buffer, so a payload that does not fit is `FH_E_RANGE` rather than a trap (today it is `Engine::strip_bytes`, which allocates infallibly and doubles for gzip). Done: `Engine::try_strip_bytes` (new `StripBytesError::OutOfMemory`). In Wasm it does a dry run of the strip into a counting sink: a rejection or call failure comes first, exactly as before; otherwise it gives the exact payload size, and the buffer is reserved once with 512 KiB of room beside it. The framer's buffers grow fallibly, GFF3's line 1 by doubling (review of #313), and a sniffed container buffers at most 64 KiB. The C ABI (`FH_E_RANGE`) and PyO3 (`MemoryError`, with a fallible `bytes` copy) `strip_bytes` use it too: natively one pass with `strip_bytes`'s allocations, each fallible. Wasm interface 0.5 and C ABI 0.7 are unchanged: results are main's whenever memory suffices. Tests: engine unit tests, a manifest differential, a C fault-injection test, a Python `RLIMIT_AS` test, Node and Chicory sweeps (0 traps, including the review's GFF3 shapes) and a rejection-first test; the parity cases are byte-identical to main. Combine's count-then-reserve: Tools#314.
- [x] T014 Release (names decided on Tools#249, 2026-12-07; Phase 3): build and attest the module in `release.yml` (with the path remapping), generate third-party notices for the Wasm workspace and ship them and `LICENSE` in the npm package and the jar (publication gate, review finding 11).
- [x] T014b Publish to npm and Maven Central from the attested release files (maintainers; the Central namespace verification first; release/ENGINE-RELEASE.md). 0.10.0 was published by hand on 2026-12-20 to npm and Maven Central from the attested release files; recorded on FAIR-bioHeaders/FAIR-bioHeaders-Tools#249.
- [ ] T014c `.github/workflows/maven-central.yml` and `release/verify-wasm-release.sh` (follow-up to T014b; 0.10.0 was published by hand): a manually triggered workflow in the protected `maven-central` environment that downloads an existing `core-vX.Y.Z` release's files (never a rebuild), checks `SHA256SUMS`, attestations from `release.yml` at that tag and `check-wasm`, refuses a version already on Central, signs the four Maven files with the release key, builds the bundle (`engine_release.py maven-bundle`, tested) and uploads it to the Central Portal as `USER_MANAGED`, polling until `VALIDATED`; a maintainer clicks Publish. Needs the environment and four secrets (release/ENGINE-RELEASE.md); the manual route stays the fallback.
- [ ] T017 Byte-reproducible builds across checkout paths once cargo `trim-paths` is stable (the engine path dependency's absolute path reaches symbol hashes today).
- [ ] T015 Tools-Java and Tools-JavaScript: route their rules through the packages.
  - Tools-JavaScript: landed in FAIR-bioHeaders-Tools-JavaScript PR #36 at `e5b52cb6`; async read, validate, verify and strip run in the published `@fair-bioheaders/core` 0.9.0 package (Wasm interface 0.10), while the rule-V7 draft lane, FHGM model checks and C3 parent-link check remain staged in JavaScript.
  - Tools-Java: acceptance remains outstanding; T015 stays open until both consumers are complete.
- [ ] T016 Drop `vendor/bytecount` once upstream gates its wasm SIMD.
