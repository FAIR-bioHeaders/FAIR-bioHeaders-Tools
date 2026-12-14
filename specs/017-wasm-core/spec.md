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
  header report takes whole inputs. Strip takes a whole input
  (`fh_strip_bytes`) or a stream of chunks (`fh_strip_stream_*`, slice 1b).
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

### Session 2026-12-05 (slice 1b: the chunked strip)

- Q: Does the chunked strip need a C ABI or PyO3 change? → A: No. Both
  already stream a strip (`fh_engine_strip_file`, `strip_path`,
  `strip_stream`) through the engine's pull-mode `strip_reader`. Wasm
  needs the push form (the host owns the loop), so the engine gains an
  additive `Engine::stripper` over the same pump (research R9). The C ABI
  (0.6) and PyO3 are unchanged.
- Q: What does a rejection look like? → A: As on every streaming path:
  the payload released before the rejection has already gone to the
  host, and `written_bytes` counts exactly those bytes. A late header line
  is found while feeding: the feed that hits it returns `progress:
  "rejected"` (with whatever it released), later feeds consume nothing. A
  truncated or corrupt gzip member is found only at `finish`, after its
  whole payload went out. `finish` returns the rejected strip document.
  How much payload precedes a rejection depends on the chunk boundaries,
  as for `strip_reader`. The hosts' convenience wrappers (`stripChunks`,
  `FhEngine.strip(InputStream, OutputStream, ...)`) throw a typed error
  carrying `written_bytes`, so a rejection is never silent.
- Q: How is memory bounded for highly compressible gzip? → A: Each feed
  stops once it has released 1 MiB of payload (input steps of 1 KiB
  compressed, 64 KiB plain, so one feed releases under 2.1 MiB) and
  reports `consumed`; the host feeds the rest again (review of #290,
  finding 1: one feed used to decode its whole chunk, about 290 MiB for
  1 MiB of gzipped N lines).
- Q: Interface version? → A: 0.2: new exports only, but the hosts refuse
  another minor while the major is 0.

### Session 2026-12-07 (release packaging, T014; David's decisions on Tools#249)

- Q: Package names? → A: Keep the manifests' names: npm
  `@fair-bioheaders/core` and Maven
  `io.github.fair-bioheaders:fair-bioheaders-core-wasm` are the Rust-backed
  Wasm packages. Tools-JavaScript keeps its own package identity, and
  FAIR-bioHeaders-Tools-Java stays archived.
- Q: JVM performance? → A: Chicory's compiled mode for production-sized
  files, with an initial target of at least 50 MiB/s warm verify on the
  research R6 fixture and host (72 MiB/s compiled and 1.1 MiB/s interpreted
  were measured there). Cold start is recorded separately, on Java 17 and 21.
  The interpreter stays available for small checks and compatibility tests.
  The jar ships the module translated at build time, so `FhCore.load()` does
  not spend seconds translating it (research R10).
- Q: Publishing? → A: Not from this work, and no tags: Adam and David
  release. The packages are made buildable, checked and release-ready: CI
  builds them, checks their contents, runs each installed and dry-runs
  `npm publish`; `release.yml` attaches and attests them with each
  `core-v*` release, from which a maintainer publishes.

### Session 2026-12-07 (slice 2a: SeqCol and vitalStats, T013)

- Q: What does slice 2a export? → A: SeqCol and vitalStats on bytes, in the
  PyO3 dicts' shapes (`seqcol_bytes`, `vital_stats_bytes`), and a chunked
  SeqCol, so a genome past a runtime's single-call limit gets its
  collection. Interface 0.3 (new exports only; the hosts refuse 0.2).
- Q: Does the chunked SeqCol need an engine change? → A: No. It is the
  strip stream's pump (`Engine::stripper`, FASTA) feeding the public
  `SeqColDigester`, exactly what `Engine::seqcol_reader` does in pull
  form, including "framing errors win over data errors". The native case
  generator checks it equals `seqcol_bytes` at every chunk size it uses.
- Q: A chunked vitalStats? → A: Not in 0.3. The engine feeds its
  statistics in the reference's fixed windows inside
  `vital_stats_reader`; a push form needs an engine addition of its own.
- Q: Combine/convert, parent links on bytes and FHGM? → A: Later slices
  (T013b-d), each with its own parity corpus.
- Q: (Review of #299) What bounds the chunked SeqCol's memory? → A: The
  engine's `in_memory_decompressed_bytes`, in every binding: the digester
  hashes whitespace runs as it reads them and counts each record (256
  bytes plus twice its name as JSON, and a growing name's buffers); names
  keep no spare capacity, the level-1 digests are streamed into the hasher
  and the Wasm document is written at its exact size, so the module's
  memory grows to about the limit, plus up to about 20% for fragmentation,
  plus the input of a whole-input call. Over the limit the result is
  `rejected` with `LIMIT.in-memory-decompressed-bytes`, not a trap. Memory
  that runs out first is the host's condition, not the file's: the call
  fails with `FH_E_RANGE` (Python `MemoryError`), naming the remedies
  (more memory, or reading in chunks if the input was passed whole); only a small allocation outside the collection meeting full
  memory can still trap. Both are reported once the
  whole input was read (a later framing error wins; feeds answer
  need-more until then). The default holds about 4.16 million short-named
  records; `raise_limits` raises it, in a Wasm host only as far as its
  memory goes. This is the one engine change of the slice. (Superseded by
  specs/019, interface 0.5: the collection has its own limit,
  `seqcol_memory_bytes`, default 2 GiB, rejected with `LIMIT.seqcol-memory-bytes`.)

### Session 2026-12-08 (slice 2b: combine and convert, T013b)

- Q: What does slice 2b export? → A: Combine and convert on bytes, with the
  C ABI's arguments (`fh_engine_combine_bytes`: metadata container,
  metadata, sequence container, sequence; `fh_engine_convert_bytes`: from,
  data, to) and the PyO3 dicts' shapes (`combine_bytes`, `convert_bytes`),
  the output as the result's binary data, as strip's payload. Interface 0.4
  (new exports only; the hosts refuse 0.3).
- Q: A chunked combine or convert? → A: Not in 0.4. Combine reads the
  sequence twice, once to hash it with the placeholder header and again to
  write it after the stamped header (`combine_path` reopens the file); the
  engine has no push form of that, so a chunked combine needs an engine
  addition of its own (T013f: a two-pass push API, the host feeding the
  sequence twice). Convert reads metadata, whose size the limits bound, or
  a sequence file's header, which needs the whole file read for framing;
  a chunked convert from a sequence file would be the verify stream plus
  the writer, and is part of T013f if wanted. (T013f, 0.9: the chunked
  combine; the chunked convert is left for later, below. T013h, 0.10:
  the chunked convert, with the verify stream's memory bounded.)
- Q: What bounds combine's memory? → A: In every binding the in-memory
  combine now holds one output buffer, the stripped sequence with room for
  the header (the placeholder checksum fixes its length), with the header
  inserted in place; a gzip/BGZF sequence's buffer is sized by a first
  pass that counts the decompressed bytes. Measured in the module: input
  plus 1.002 times the output for a plain FASTA, 1.017 times the output
  for its gzip (before, a second copy of the output and, for gzip, a
  doubling buffer: up to about 3.5 times the output). The buffer is
  allocated fallibly: memory that runs out is a call failure
  (`CombineError::OutOfMemory`; `FH_E_RANGE` in C and Wasm, `MemoryError`
  in Python), not an abort or a verdict, and the instance stays usable.
  Review of #305: the work around that buffer (reading the metadata,
  writing and validating the header, inflating, hashing, the binding's
  result) does not allocate fallibly, so in the module the call reserves
  working room for it and releases it at once (linear memory only grows,
  so it stays free; natively nothing is reserved, since a freed block goes
  back to the system): before reading the metadata, 512 KiB plus 12 times
  the metadata read plus 512 bytes per YAML node (estimated from its
  delimiters, up to `yaml_nodes`); with the output buffer, 512 KiB plus 16
  times the header (at most `header_bytes`) plus 512 bytes per node of
  the record plus the framer's room (three times the sequence's header
  block, twice a GFF3's line 1, which is held up to `header_bytes` + 2
  bytes and grown once to that cap). Third review of #305: a gzip metadata
  file, and a gzip sequence file's header block, is measured decompressed
  (an inflating pass that keeps nothing), not by its compressed bytes; a
  number's exponent is charged for the digits it expands to (review of
  #308: only number tokens where a value starts, each its exponent plus
  its mantissa digits up to 1,000, nothing past that cutoff, at most
  1,000 digits per node); room for writing
  the header, by its size counted first, is reserved before it is written; metadata past `metadata_bytes` is charged
  only the reader's buffer at the limit; a FASTA's header block is scanned
  as the framer reads it (a stray first line does not end it); and the
  header is written only as far as the header limits, so a record that
  expands past them is rejected with the limit's diagnostic in memory the
  limits bound. A sweep of free memory in 64 KiB steps across the point
  where the result fits was `FH_E_RANGE` or the result at every step in
  both hosts, for the reviews' shapes (gzip, restamp, GFF3 one line, dense
  metadata, and the third review's metadata shapes, plain and gzip, among
  them): evidence for those shapes, not a guarantee. The room is
  measured, not a bound, and raises the least memory a combine needs
  (contract: about 0.5 MiB for small metadata, more for gzip and large
  metadata). A restamp's file passed as both inputs is
  copied in once. Convert's memory is bounded by the metadata limits, not
  by the input: about 8 times the metadata (about 0.5 GiB at the default
  64 MiB `metadata_bytes`); it is not reserved, and running out there
  traps.
- Q: Result-size guards? → A: Both hosts bound a result's binary output
  (`MAX_RESULT_DATA_BYTES`, lowerable for tests) as they bound its
  document: over it, or (JS) a copy the heap cannot allocate, is
  `FH_E_RANGE` without poisoning the instance.

### Session 2026-12-11 (slice 2c: parent links on bytes, T013c)

- Q: What does slice 2c export? → A: Parent links on bytes,
  `fh_verify_parent_links`: the target's container and bytes, a table of
  parents (label, container, data; 20 bytes each) and the flags
  (`FH_PL_REQUIRE_ALL`), as `fh_engine_verify_parent_links` of the C ABI.
  No paths (the module reads no files). The document mirrors PyO3
  `verify_parent_links` and the C accessors: claims, parent rows with each
  parent's own report and the reference reader's view (with its `exact`
  flag), the target's report, diagnostics, notices. Interface 0.6 (one new
  export; the hosts refuse 0.5). The C ABI stays 0.7.
- Q: Limits? → A: The engine's, unchanged: `parent_link_parents` and
  `parent_link_label_bytes` (4096 each, raisable), checked with the C
  ABI's messages before anything sized by the parents is allocated; over
  them is `FH_E_INVALID_ARGUMENT`.
- Q: Memory? → A: The engine gains an additive `try_verify_parent_links`
  (`ParentLinkError::OutOfMemory`) that, in the module only, reserves and
  releases working room before each step that grows with the inputs (the
  tables, each input's read, the verdicts), as combine does; the document
  is counted and then written into one fallibly allocated buffer. Running
  out is `FH_E_RANGE` with the instance usable, never a verdict or a trap,
  in the swept shapes (contract); natively nothing is reserved and the
  results are unchanged.

### Session 2026-12-11 (FHGM on bytes, T013d)

- Q: What does T013d export? → A: The FHGM model check on bytes,
  `fh_fhgm_check_models`: the carrier's bytes, a table of predecessors (8
  bytes each: the data's pointer and length), the contract
  (`FH_FHGM_NATIVE`, `FH_FHGM_DRAFT`) and the flags (`FH_FHGM_ENABLED`), as
  `fh_engine_fhgm_check_models` of the C ABI, with its checks in its
  order. No paths and no environment: the host opens the lane. The
  document mirrors PyO3 `fhgm_check_models` (Tools-Python `FhgmResult`);
  the report's `contract` is an object whose text is PyO3's and the C
  ABI's compact JSON. Interface 0.7 (one new export; the hosts refuse
  0.6). The C ABI stays 0.7.
- Q: Are `fh_fhgm_bundle` and PyO3's `PY_UNICODE_VERSION` exported? → A:
  Not in this slice: they are not part of the check. A maintainer may ask
  for them as a later addition (a new export is a new minor).
- Q: Memory? → A: The engine gains an additive `try_fhgm_check_models`
  (`FhgmTryError::OutOfMemory`) that, in the module only, reserves and
  releases working room before each step that grows with the inputs (the
  first run's contracts, the report's tables, each header read, each
  schema check, the checksum, the identities, the row inventory, the
  kept snapshots, the refusals, the pointers); the document is counted
  and then written into one fallibly allocated buffer. Running out is
  `FH_E_RANGE` with the instance usable, never a verdict or a trap, in
  the swept shapes (contract); natively nothing is reserved and the
  results are unchanged.

### Session 2026-12-12 (a chunked convert, T013h)

- Q: What does T013h export? → A: A chunked convert,
  `fh_convert_stream_new(e, from_c, to_c)/feed/finish` (freed by
  `fh_stream_free`; interface 0.10, the hosts refuse 0.9): the verify
  stream's read (op `verify` for a sequence container, `validate` for
  metadata, as `convert_bytes` reads them) with convert's writer at the
  finish. Both containers are explicit. The result is `fh_convert_bytes`'
  on the whole input, byte for byte, however the input is split.
- Q: How is the verify stream's memory bounded? → A: As the other
  streams': each feed and the finish reserve and release 256 KiB
  (`VERIFY_ROOM`; not for an empty feed or one after the verdict); a
  chunk is framed in place except while the transport, the container or a
  header line is undecided; the header lines, the GFF3 directives
  compared, the metadata document and framer state are allocated
  fallibly; the finish reserves the evaluation room (counted from the held
  header block or metadata), arms the check room (`SchemaRoom`) and, in
  convert, reserves room to write the record; documents
  are exactly sized and fallible; the emergency block serves only
  allocations of at most 4 KiB. Running out is `FH_E_RANGE`, never a trap
  and never a verdict. `fh_verify_bytes` and `fh_convert_bytes` run the
  same bounded stream over the whole input.
- Q: Does a small verify need more memory now? → A: Yes, about 0.5 MiB
  (the fixed 512 KiB of the evaluation room) where a small plain file
  needed almost nothing; in exchange no input traps (0.9 trapped on any
  gzip input under about 57-120 KB free and on any file with a 1 MiB
  body). Decided 2026-12-13 (Adam): keep the floor in exchange for never
  trapping.
- Q: Does convert's limit order depend on chunking? → A: The convert
  stream matches verify. Of `header_bytes` and
  `in_memory_decompressed_bytes`, the first limit crossed, in byte order
  (decided 2026-12-13, revised; #319), is reported for every stream and
  whole-input call, regardless of chunking: `header_bytes` H is crossed at
  header byte H + 1, the in-memory limit M (three copies charged per header
  byte) at header byte floor(M / 3) + 1, and a byte that crosses both
  reports `LIMIT.header-bytes` (spec 006 FR-031). Fixed for all streams in
  the follow-up to #322.
- Q: May the convert stream read metadata containers? → A: Decided
  2026-12-13 (Adam): yes, like `fh_convert_bytes` (op `validate`).
- Q: Should the module's hashing be deterministic, so memory edges are?
  → A: Decided 2026-12-13 (Adam): no, keep CSPRNG-seeded hashing
  (hash-flooding protection). Near its least memory a call on a fresh
  engine may fit or not at random within a narrow band (the lazily
  compiled schema validator follows the seeds): `FH_E_RANGE` or the
  result, never a trap. Tests must not assert exact out-of-memory edges;
  a fixed seed only in test builds is allowed if it helps.

### Session 2026-12-11 (a chunked combine, T013f)

- Q: What does T013f export? → A: A chunked combine,
  `fh_combine_stream_new/hash/hash_end/write/finish` (freed by
  `fh_stream_free`): the metadata whole, the sequence fed twice, as
  `combine_path` reads its file twice. Pass 1 hashes (each chunk consumed
  whole); its end stamps the checksum and validates the header; pass 2
  releases the output in pieces of at most about 2 MiB (plus the header
  the first time), answering how much of the chunk it consumed, as the
  strip stream does; `finish` gives the rest and the written document.
  Output and document are the native `combine_path`'s on a file of the
  sequence however either pass is split (`fh_combine_bytes`'s on the whole
  sequence too, except for inputs with two faults, where whole-input and
  file calls already differ; review of #318). Interface 0.9 (new exports; the
  hosts refuse 0.8). The C ABI stays 0.7.
- Q: The engine change? → A: The two passes of `combine_path` become push
  state machines on the strip pump (`Engine::combine_stream`,
  `Engine::combine_stream_bytes`, `CombineStream`), and `combine_path`
  runs them over 64 KiB reads of the file. Native results are unchanged
  (main's PyO3 `combine_path` and the C ABI's `fh_engine_combine_file`
  against the new ones over 496 adversarial cases: identical outputs,
  documents and messages; the parity manifest; a differential of the
  stream against `combine_path`).
- Q: How is a second pass that differs found? → A: As natively: pass 1
  keeps a keyed digest and the length of the stripped stream, pass 2
  recomputes them, and `finish` compares (`FH_E_INVALID_ARGUMENT`, the
  message without a path). Output already released is then wrong, as it
  is when pass 2 frames differently (`rejected`): hosts that write files
  write a temporary one.
- Q: A chunked convert? → A: Not in 0.9. Converting from a sequence
  file's header needs the whole file framed, which is the verify stream,
  whose memory in Wasm is not yet bounded and reserved as the streams'
  here are; converting metadata is bounded by the metadata limits and
  stays whole. A follow-up.

### Session 2026-12-11 (a chunked vitalStats, T013e)

- Q: What does T013e export? → A: A chunked vitalStats,
  `fh_vital_stats_stream_new/feed/finish` (freed by `fh_stream_free`): the
  host pushes a FASTA of any size in chunks and `finish` gives what
  `fh_vital_stats_bytes` (and natively `vital_stats_reader`, the C ABI's
  `fh_engine_vital_stats_file`) gives for the whole file, however it is
  split. A feed answers `need-more`, or `complete` once the verdict is
  known (later feeds read nothing). Interface 0.8 (new exports; the hosts
  refuse 0.7). The C ABI stays 0.7.
- Q: The engine change? → A: The windowed reader becomes a push state
  machine, `Engine::vital_stats_stream` (`VitalStatsStream::update`,
  `finish`): the strip pump with the reference's 1 MiB windows of
  decompressed input feeding the statistics. `vital_stats_reader` (64 KiB
  reads) and `vital_stats_bytes` (one update) are built on it. A full
  window inside a chunk is framed where it lies, only a partial one is
  held, and the statistics copy no input (CR found in place, whitespace
  skipped in place, the length lists sorted in place), so memory is one
  window, its payload and the length lists, whatever the file's size.
  Native results are unchanged whenever memory suffices (the parity
  manifest, a differential against `FastaStats` as it was, and old-engine
  PyO3 against the new one, bytes and path, over 8,798 varied inputs);
  natively it is faster (2.5 to 2.8 times on line input, 1.6 to 1.8 on
  40 million tiny records).
- Q: Memory? → A: Every buffer that grows is grown fallibly, and in the
  module 256 KiB of working room is reserved and released before each
  feed, each window, the finish and after each growth of a length list, so
  running out is `FH_E_RANGE` (new `VitalStatsError::OutOfMemory`; C
  `FH_E_RANGE`, Python `MemoryError`, natively only when an allocation
  fails, which aborted before) and finishes only that stream (later calls
  `FH_E_STATE`); the instance stays usable. The whole-input call, one
  update of the same stream, is `FH_E_RANGE` too where it trapped.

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

### User Story 4: strip a genome larger than linear memory (P1)

A JavaScript or JVM program strips a multi-GB FASTA (a human genome) by
feeding chunks and writing each released piece out, in bounded memory,
whatever the compression ratio.

**Acceptance**: every `strip-parity.json` input streamed at several chunk
sizes (1 byte to 64 KiB, explicit and `auto`) gives, concatenated, the same
payload and document as the whole-input strip, byte-identical under Node and
Chicory; natively, every chunk size from 1 byte to the whole input equals
`strip_reader` and `strip_bytes`. A 3.2 GB FASTA and a 3 GB gzip of N lines
(about 290:1, fed as one 11 MB chunk) under Node, and a 2.5 GB FASTA and a
2.6 GB such gzip under Chicory (past its 2 GiB linear memory), finish with
linear memory at most 32 MiB and the payload's SHA-256 equal to the
input's.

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
  Larger inputs verify through the stream and strip through the strip
  stream, whose memory is bounded by the chunk size, about 2 MiB of
  released payload per call and the header block, whatever the
  compression ratio.
- A strip stream: a metadata container (`FH_E_INVALID_ARGUMENT`); feeding
  after a rejection (consumes nothing, `rejected`); a finished stream
  (`FH_E_STATE`); an empty input; a verify stream handle passed to a strip
  stream export and the reverse (`FH_E_INVALID_HANDLE`).

## Requirements

- **FR-001**: A crate `fair-bioheaders-tools-wasm` (its own workspace, excluded from the main one) builds one module, `fhcore_wasm.wasm`, for `wasm32-wasip1`.
- **FR-002**: The module imports only the 15 documented `wasi_snapshot_preview1` functions and validates without SIMD or any feature beyond rustc's defaults. CI checks both.
- **FR-003**: Exports (Wasm interface 0.9 since T013f, which added `fh_combine_stream_new/hash/hash_end/write/finish`; 0.8 since T013e, which added `fh_vital_stats_stream_new/feed/finish`; 0.7 since T013d, which added `fh_fhgm_check_models`; 0.6 since slice 2c, which added `fh_verify_parent_links`; 0.5 since specs/019; separate from the C ABI version): memory (`fh_alloc`, `fh_free`), results (`fh_result_*`), `fh_engine_new/free/info`, `fh_verify_bytes`, `fh_stream_new/feed/finish/free`, `fh_gff3_header_report`, `fh_strip_bytes`, `fh_strip_stream_new/feed/finish` (freed by `fh_stream_free`), `fh_seqcol_bytes`, `fh_seqcol_stream_new/feed/finish` (freed by `fh_stream_free`), `fh_vital_stats_bytes`, `fh_vital_stats_stream_new/feed/finish` (freed by `fh_stream_free`), `fh_combine_bytes`, `fh_combine_stream_new/hash/hash_end/write/finish` (freed by `fh_stream_free`), `fh_convert_bytes`, `fh_verify_parent_links`, `fh_fhgm_check_models`, `fh_container_for_name`, `fh_wasm_interface_major/minor` (contracts/wasm-interface.md).
- **FR-004**: Results project every field of the engine's result structs (compile-time exhaustive destructuring), with exact metadata numbers.
- **FR-005**: The C ABI's statuses, `FH_E_*` codes, options, limits and divergence markers.
- **FR-006**: A JavaScript host (`js/`, ES module, no dependencies) with TypeScript types, for Node 20+ and browsers.
- **FR-007**: A JVM host (`java/`, Maven, Java 17+, Chicory 1.7.5 runtime and compiler) with the module in the jar.
- **FR-008**: Parity: a native generator writes every case and its native result; Node and Chicory (Java 17 and 21) replay all of them and require identical bytes. Receipts record the counts.
- **FR-009**: The C ABI's symbols and the PyO3 API are unchanged; the main lockfile and notices are unchanged. The engine crate changes by the additive `Engine::stripper` (slice 1b), the bounded SeqCol (`SeqColError::Limit`, `SeqColError::OutOfMemory`; slice 2a), the in-memory combine's single, fallibly allocated buffer (`CombineError::OutOfMemory`; slice 2b) the whole-input strip's (`Engine::try_strip_bytes`, `StripBytesError::OutOfMemory`; T013g) and the parent-link check's working room (`Engine::try_verify_parent_links`, `ParentLinkError::OutOfMemory`, `Engine::check_parent_link_limits`; slice 2c; the C ABI and PyO3 keep the infallible call), which the C ABI reports as `FH_E_RANGE` and PyO3 as `MemoryError`.
- **FR-012**: A chunked strip (`fh_strip_stream_*`) whose concatenated output, when stripped, equals the whole-input strip; whose rejections carry the truthful `written_bytes`; whose feeds each release less than 2.1 MiB and report what they consumed, so memory grows with neither the input nor its compression ratio; and whose host wrappers throw on a rejection.
- **FR-010**: Binary size and checksum throughput (native, Node, Chicory) are measured and reported in the PR.
- **FR-011**: Nothing is published to npm or Maven Central by CI. The names are decided (Session 2026-12-07).
- **FR-013**: `packaging/build.sh` builds the module, the npm package and the Maven jar, sources jar, javadoc jar and pom from one module; both packages carry that module, `LICENSE`, the Wasm workspace's third-party notices (generated by cargo-bundle-licenses and kept current by CI), the supplement and the CPython licence; `engine_release.py check-wasm` checks the set; CI installs and runs each package; `release.yml` attaches and attests the set with each release.
- **FR-014**: `FhCore.load()` runs the module translated to JVM bytecode at build time; the run-time compiler and the interpreter stay available (`new FhCore(module, true)`, `FhCore.loadInterpreted()`), and the parity replay can run any of the three.
- **FR-015**: Combine and convert on whole inputs (`fh_combine_bytes`, `fh_convert_bytes`) with the C ABI's arguments and the PyO3 dicts' shapes; every entry of `combine-parity.json` and `convert-parity.json` gives the reference's output natively and byte-identical results in both hosts; memory that runs out holding the combined output, or the working room reserved for the rest of the call, is `FH_E_RANGE`, never a verdict, and the instance stays usable (the room is a measured allowance, so metadata of an unusual shape can still run out where a trap is possible; convert's memory is not reserved and can trap); both hosts bound a result's binary output.

## Success Criteria

- **SC-001**: 100% of the parity cases (28,542 after slice 2c, every corpus count pinned) are byte-identical under Node and under Chicory on Java 17 and 21.
- **SC-002**: CI builds the module and runs both harnesses on every PR.
- **SC-003**: The PR reports the module's size and throughput.
- **SC-004**: Warm verify under Chicory's compiled mode is at least 50 MiB/s on the research R6 fixture and host, on Java 17 and 21; cold start is reported separately (research R10).
