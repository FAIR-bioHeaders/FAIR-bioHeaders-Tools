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
follow the PyO3 dictionaries. **Wasm interface 0.12**, which is separate from the
C ABI version. The packages are npm `@fair-bioheaders/core` and Maven
`io.github.fair-bioheaders:fair-bioheaders-core-wasm` (names decided on
Tools#249, 2026-12-07). `release.yml` builds, checks and attests them with each
engine release; publishing them to npm and Maven Central is a maintainer step
(see Packaging).

## Exports (0.12)

0.12 adds migrate to v1.0.0 (specs/020 contracts/migrate.md): on whole
inputs (`fh_migrate_bytes`), chunked (`fh_migrate_stream_new/hash/hash_end/
write/finish`) and the ledger merge (`fh_migrate_ledger_merge`); a failed
migrate call's failure JSON carries the M9.2 error document (`"document"`).

0.11 adds flag 4 for D4 FHGM evidence. The JS fhgmCheckModels method requests
it with enabled checks and accepts only enabled and contract. Inspect rules.B1
before model. A blocked model is not-run. K6 pass reasons distinguish no claims
from all claims resolved. The raw call without flag 4 retains Python parity.

0.10 adds a chunked convert (`fh_convert_stream_new/feed/finish`) to 0.9's
exports, and bounds the verify stream's memory; 0.9 added a chunked combine
(`fh_combine_stream_new/hash/hash_end/write/finish`); 0.8 added a chunked vitalStats
(`fh_vital_stats_stream_new/feed/finish`); 0.7 added the FHGM model check on bytes
(`fh_fhgm_check_models`); 0.6 added parent links on bytes (`fh_verify_parent_links`); 0.5
moved the SeqCol collection onto its own engine limit,
`seqcol_memory_bytes` (below).

- Verify and validate: on whole inputs (`fh_verify_bytes`) or chunked
  (`fh_stream_new/feed/finish`). The stream holds the header block, never
  the body, and reserves room for each read and for the record's checks;
  running out of memory is `FH_E_RANGE` (since 0.10; it could trap before)
  and finishes only that stream. `fh_verify_bytes` is that stream fed the
  whole input.
- The FHGFF3 header report (`fh_gff3_header_report`).
- Strip: on whole inputs (`fh_strip_bytes`) or chunked
  (`fh_strip_stream_new/feed/finish`, new in 0.2). Each feed returns the
  payload it released and how much input it consumed: a feed stops once it
  has released about 1 MiB (less than 2.1 MiB in all, whatever the
  compression ratio), and the host feeds the rest of the chunk again.
  Running out of memory in a feed or the finish is `FH_E_RANGE` (since
  0.9; it could trap before) and finishes only that stream.
- SeqCol (new in 0.3): the GA4GH sequence collection of a FASTA, on whole
  inputs (`fh_seqcol_bytes`) or chunked (`fh_seqcol_stream_new/feed/finish`;
  each feed consumes its whole chunk synchronously, handing the digester
  less than 2.1 MiB of payload at a time, so feed modest chunks). The
  collection (names, identifiers, lengths) and the result document are
  bounded by the engine's `seqcol_memory_bytes` limit (since 0.5; default 2 GiB,
  2^31 bytes, about 8.3 million records with 1-character names and about 7
  million with 16-25-byte names; 256 bytes per record plus twice its
  name), no longer by `in_memory_decompressed_bytes`, which still bounds
  the FHR header lines held before the collection starts: over it, the
  result is `rejected` with `LIMIT.seqcol-memory-bytes`, reported by the
  finishing call once the whole input was read (feeds answer `need-more`
  until then).
  The module's memory for a SeqCol grows to about the limit, plus up to
  about 20% for the allocator's fragmentation, plus the input in a
  whole-input call. If memory runs out first, the call fails with
  `FH_E_RANGE` (a condition of the host, not a verdict about the file;
  the message suggests more memory, or reading the input in chunks if it
  was passed whole) and the instance stays
  usable: the collection's allocations are fallible and the collection is
  dropped before any error is built; a call in which the allocator's
  emergency block was released, with memory then too full to take it back
  (64 KiB in one piece), stops the same way (Tools#320). A later call that
  finds memory still that full is refused before it starts (under Limits).
  wasm32 memory is at most 4 GiB
  (Node) and under 2 GiB on Chicory, so a collection near the 2 GiB
  default can run out of memory first, which is the clean `FH_E_RANGE`
  above; on Chicory read large FASTAs in chunks, and lower the limit
  (`{"limits": {"seqcol_memory_bytes": n}}`, at most about 1.5 GiB) to get a
  `rejected` result rather than `FH_E_RANGE`. The result document is at
  most about half what the collection is charged, so a collection charged
  at most 1 GiB always has a document within the hosts' result bound
  (2^29 - 24 bytes). A collection with more than about 512 MiB of names,
  which the native bindings compute at the 2 GiB default, is always
  `FH_E_RANGE` on both hosts, after the module has done the work; lower
  `seqcol_memory_bytes` to 1 GiB (2^30) for a `rejected` result instead. JS
  `engine.seqcol`, `engine.seqcolChunks`; Java `FhEngine.seqcol(byte[])`,
  `FhEngine.seqcol(InputStream, chunkSize)`.
- vitalStats (new in 0.3) on whole inputs (`fh_vital_stats_bytes`) or,
  since 0.8, chunked (`fh_vital_stats_stream_new/feed/finish`, freed by
  `fh_stream_free`): the result is the whole input's, however the input is
  split, and a file of any size works (memory is about 8 MiB of linear
  memory plus the contig and scaffold length lists, 8 bytes a length, up to
  about 16 after a list doubles and about 24 while it moves; 4.5 GiB, plain or gzip, streamed under Node in about 15 to
  18 seconds). A feed answers `need-more`, or `complete` once the verdict
  is known (a rejection, a reference raise or no statistics; later feeds
  read nothing). Running out of memory is `FH_E_RANGE` (never a trap)
  and finishes only that stream (unless the call was refused before it
  began, under Limits): later feeds and the finish are `FH_E_STATE`,
  and the free still works. JS `engine.vitalStats`,
  `engine.vitalStatsStream()`, `engine.vitalStatsChunks(chunks)` (an
  iterable or async iterable of bytes; it stops reading at the verdict);
  Java `FhEngine.vitalStats(byte[])`, `FhEngine.vitalStatsStream()`,
  `FhEngine.vitalStats(InputStream, chunkSize)`.
- Combine and convert (new in 0.4), on whole inputs, with the C ABI's
  arguments and the PyO3 dicts' shapes; the output is the result's binary
  data. `fh_combine_bytes` adds or replaces the FHR header of a sequence
  file (FASTA, FHP-FASTA, GFA, GFF3; gzip/BGZF allowed, the output plain)
  from metadata (YAML, JSON, or another file's header) and stamps its
  checksum; restamping is the file as both inputs. `fh_convert_bytes`
  writes metadata as YAML, JSON or a FASTA/FHP-FASTA/GFA/GFF3 header. A
  rejection (the metadata does not read, its family does not fit, the
  sequence's framing fails, the record is invalid) is `status: rejected`
  with no output. The module holds both inputs and one output buffer (the
  stripped sequence with room for the header; for a gzip sequence, sized by
  a dry run of the strip first), allocated fallibly with working
  room for the rest of the call: memory that runs out is `FH_E_RANGE` (the
  host's condition, not a verdict) and the instance stays usable (see
  *Memory* for what can still trap). A sequence the strip rejects is that
  rejection, not `FH_E_RANGE`, when what does not fit is its output
  (T087): a gzip/BGZF sequence's dry run finds it before anything its
  size is reserved, and stops there, and a plain sequence whose buffer
  does not fit is dry-run before the error. The same buffer passed as both inputs
  (a restamp) is copied in once. JS `engine.combine(metadata, sequence, { metadataContainer,
  container })` and `engine.convert(data, { from, to })`, each result with
  `output` (null when rejected); Java `FhEngine.combine(metadataContainer,
  metadata, container, sequence)` and `FhEngine.convert(from, data, to)`,
  returning an `FhCore.Result` whose `data` is the output.
- Convert in chunks (new in 0.10; `fh_convert_stream_new/feed/finish`,
  freed by `fh_stream_free`; JS `engine.convertStream({ from, to })` and
  `engine.convertChunks(chunks, { from, to })`, Java
  `FhEngine.convertStream(from, to)` and `FhEngine.convert(from,
  InputStream, to, chunkSize)`): the verify stream's read of the file with
  convert's writer at the finish, so a sequence file of any size converts
  in bounded memory: about 0.5 MiB plus the record's evaluation room (12
  bytes a byte of the header block, 512 a YAML node) and its check room,
  so more for large headers (about 23.5 MiB for 5,000 short lines). Its JSON and
  output are `fh_convert_bytes`' on the whole input however it is split;
  a feed answers "complete" once the read has its verdict, and running
  out of memory is `FH_E_RANGE`. `fh_convert_bytes` is that stream fed the
  whole input.
- Combine in chunks (new in 0.9; `fh_combine_stream_new/hash/hash_end/write/finish`,
  freed by `fh_stream_free`): the metadata is given whole, the sequence is
  fed twice, as the engine's `combine_path` reads its file twice: pass 1
  (`hash`, the whole chunk consumed; then `hash_end`, which stamps the
  checksum and validates the header) and pass 2 (`write`, which releases
  the output in pieces below 2.1 MiB plus the header, and answers how much
  of the chunk it consumed; then `finish`, the rest and the result). The
  output and result are the native `combine_path`'s on a file of the
  sequence however either pass is split (and `fh_combine_bytes`'s on the
  whole sequence, but for inputs with two faults, where whole-input and
  file calls already differ: see the contract). For GFF3 the first piece
  carries the version line (up to `header_bytes` + 16 bytes) before the
  header. A sequence of any size works (a 4.5 GiB FASTA in
  6.7 MiB of linear memory under Node, both passes in about 45 seconds).
  Nothing is released before the header is valid; pass 2 must feed the
  same bytes, or `finish` fails with `FH_E_INVALID_ARGUMENT` and the
  reason `sequence-changed` (JS `FhError.reason`, Java
  `FhException.reason()`; a pass 2 that frames differently ends `rejected`)
  after output went out. Output is provisional until `finish` says
  `written`: write to a temporary file and rename it only then. The passes
  are compared by a SipHash keyed from WASI `random_get`, which the host
  must back with a CSPRNG (both hosts do: JS `crypto.getRandomValues`,
  Java `SecureRandom`).
  Running out of memory is `FH_E_RANGE` and finishes only that stream;
  calls out of order are `FH_E_STATE`. JS `engine.combineStream(metadata,
  { metadataContainer, container })` (`hash`, `endHash`, `pieces`/`write`,
  `finish`, `free`) and `engine.combineChunks(metadata, () => chunks,
  onOutput, opts)` (the function is called once a pass); Java
  `FhEngine.combineStream(metadataContainer, metadata, container)` and
  `FhEngine.combine(metadataContainer, metadata, container, () -> in, out,
  chunkSize)`.
- Parent links (new in 0.6) on whole inputs (`fh_verify_parent_links`):
  the target's `derivedFrom` claims checked against candidate parents, as
  `fh_engine_verify_parent_links` in C and `verify_parent_links` in PyO3.
  The host passes the target (its container, or auto) and a table of
  parents, each a label (UTF-8, display only), a container (auto sniffs
  content, never the label) and its bytes (gzip/BGZF allowed); a parent is
  identified by its index. The document: `status` (`pass`, `fail`,
  `not-run`), `require_all`, the claims with their verdicts and parent
  indices, a row per parent with its disposition, its own report and the
  reference reader's view (`reference`, with `exact`), the target's report,
  diagnostics and notices. More parents than `parent_link_parents`, or a
  label over `parent_link_label_bytes` (4096 each, raisable), is
  `FH_E_INVALID_ARGUMENT`. In the module the check reserves working room
  before each step that grows with the inputs, and writes the document
  into one fallibly allocated buffer: running out of memory is
  `FH_E_RANGE`, never a verdict, and the instance stays usable (swept in
  both hosts; the contract lists the shapes and the least memory each
  needs: about 1.6 MiB free for a small check, tens of MiB for thousands
  of claims or very large headers, and 4 KiB more a node of the fields
  its schema describes for a record that fails its schema, about 119 MiB
  at the 20,000-node limit). JS
  `engine.verifyParentLinks(target, [{ label, data, container }], {
  requireAll, targetContainer })`; Java `FhEngine.verifyParentLinks(
  targetContainer, target, List.of(FhParent.of(label, container, bytes)),
  requireAll)`, returning the JSON. One buffer may back several parents
  (copied in once).
- The FHGM model check (new in 0.7) on bytes (`fh_fhgm_check_models`): the
  selected model contract's rules (B1, K1 to K6) over one carrier, with
  prior snapshots as the only history a revision pointer resolves against,
  as `fh_engine_fhgm_check_models` in C, `fhgm_check_models` in PyO3 and
  Tools-Python's `bioheaders.fhgm.check_models(data, predecessors)`. The
  host passes the carrier (already decompressed, as the reference's
  library receives it), a table of predecessors (each its bytes), the
  contract (native 0.1 or the historical draft) and the flags (enabled:
  the module reads no environment, so the lane is closed unless the host
  opens it). The document is the PyO3 dict: `status` (`report`, `lane`,
  `raised`, `limit`), the layered report (model, header, feature and
  checksum verdicts, the rule and reason, K1 to K6, pointers, snapshots,
  warnings, the report's lines; `contract` is an object where PyO3 has
  its JSON text), `inexact`, `divergences`, and the lane message, the
  raise or the limit diagnostic. In the module the check reserves working
  room before each step that grows with the inputs and writes the
  document into one fallibly allocated buffer: running out of memory is
  `FH_E_RANGE`, never a verdict, and the instance stays usable (swept in
  both hosts; about 1 MiB free in all, the inputs included, for a small
  revision, tens of MiB for
  records that fail their schema item by item, about 113 MiB for one at
  the 20,000-node limit). JS `engine.fhgmCheckModels(data, predecessors,
  { enabled, contract })`; Java `FhEngine.fhgmCheckModels(data,
  predecessors, enabled, contract)`, returning the JSON. One buffer may
  back several predecessors and the carrier (copied in once).
  The C ABI's `fh_fhgm_bundle` and PyO3's `PY_UNICODE_VERSION` are not
  exported: they serve a caller with its own registry copy or Python's
  `unicodedata` to compare against, which a JS or Java host lacks; such a
  host trusts a report only when `inexact` and `divergences` are empty.
- Migrate (new in 0.12) to FAIR-bioHeaders v1.0.0, as
  `fh_engine_migrate_bytes`/`fh_engine_migrate_stream_*` in C and
  `migrate_bytes`/`MigrateStream` in PyO3. The options document (M2:
  `operations`, `edits`, `ledger`, `check_only`, `label`) goes in as JSON;
  the result is the M9 document (`snake_case`, `Migration::to_json`'s
  bytes: the C ABI's with its keys converted) and, for `migrated` without
  `check_only`, the output (plain bytes) as the result's data. A usage
  error (M6.5) is `FH_E_INVALID_ARGUMENT` with `reason` its code and
  `document` the M9.2 error document (JS `FhError.document`, Java
  `FhException.document()`; it may be null when memory runs out, even for
  a usage error built with memory nearly full: `reason` is authoritative);
  memory that runs out is `FH_E_RANGE`, never a trap, also for a large
  options document, ledger or entry (room in proportion to them is
  reserved before they are read, and each document is written into one
  buffer of its exact size). The chunked form takes the input twice, as `migrate_path` reads
  its file twice: pass 1 (`hash`, then `hash_end`: `write` with the
  output's size, or `done` with the document for every other status and
  for a check) and pass 2 (`write`, pieces of about 1 MiB, then `finish`).
  Output is provisional until `finish` says `migrated`: a pass 2 that
  differs from pass 1 ends `refused` with `MIGRATE.input-changed` after
  output went out. Each `hash` and `write` reserves 256 KiB of working
  room first; a 2 MiB FASTA migrates in 64 KiB chunks from about 1.2 MiB
  free beside the engine, its gzip (two decoders and the restamp live in
  pass 1) from about 2.7 MiB. The ledger merge returns the M8 ledger with
  one entry merged (data), `bad-ledger` for a ledger this engine cannot
  write back without dropping data. The module has no file system: the
  hosts check named paths (`same-file`; an existing path as given, a new
  one by its system-resolved parent, never `..` collapsed as text) and
  write outputs through a temporary file, created only when there is
  output, and a rename (M10.6). A check takes a null output (a check with
  an output, or a null output for an input that migrates, is
  `bad-options`). JS `engine.migrate(data, {
  container, operations, edits, ledger, check, label })`,
  `engine.migrateStream(opts)` (`hash`, `endHash`, `pieces`/`write`,
  `finish`, `free`), `engine.migrateChunks(() => chunks, onOutput, opts)`,
  `engine.ledgerMerge(ledger, entry)` and, on Node, `engine.migrateFile(
  input, output, opts)`, `checkPaths` and `AtomicOutput` (paths are strings,
  `Buffer`s or `file:` URLs); Java
  `FhEngine.migrate(container, data, optionsJson)`,
  `FhEngine.migrateStream(container, optionsJson)` (`FhMigrateStream`),
  `FhEngine.migrate(container, () -> in, out, optionsJson, chunkSize)`,
  `FhEngine.ledgerMerge(ledger, entry)`, `FhEngine.migrateFile(input,
  output, container, optionsJson, chunkSize)`, `FhMigratePaths.check` and
  `FhAtomicOutput`.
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
REPO=$(git rev-parse --show-toplevel)
CARGO_TARGET_DIR=$REPO/target \
RUSTFLAGS="--remap-path-prefix=$REPO=/fair-bioheaders-tools --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo" \
  cargo build --locked --target wasm32-wasip1 --release
# -> target/wasm32-wasip1/release/fhcore_wasm.wasm at the repository root (where java/pom.xml looks)
```

- **Paths and reproducibility.** The two `--remap-path-prefix` flags keep the
  checkout and the cargo registry paths out of the module (panic locations
  name `/fair-bioheaders-tools/...` and `/cargo/...`); CI checks that no
  absolute path is left. The bytes are reproducible for the same toolchain
  and the same checkout path (two target directories give identical modules),
  but not yet across checkout paths: cargo hashes the absolute path of the
  engine, a path dependency outside this workspace, into symbol
  disambiguators, which changes function order. Cargo's `trim-paths` would
  fix that and is unstable on Rust 1.100. Until then, a byte-for-byte
  reproduction builds at CI's checkout path,
  `/home/runner/work/FAIR-bioHeaders-Tools/FAIR-bioHeaders-Tools` (for
  example by bind-mounting the checkout there in a container).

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
  JVM bytecode: about 72 MiB/s, against 7.6 MiB/s without them (research R6,
  which states how each figure was measured).

## Calling convention

- Pointers, lengths and handles are **unsigned** 32-bit values. JavaScript
  sees a Wasm `i32` as signed, so the host converts every one it reads
  (`>>> 0`); without that, results above 2 GiB of linear memory come back
  corrupted.
- `fh_alloc(n)` returns 0 for `n = 0`, and also when it cannot allocate:
  `n` above `isize::MAX` (2^31 - 1) or no linear memory left. Both hosts
  report that as `FH_E_RANGE` and the instance stays usable.
- Handles are never reused. An instance has 2^32 - 2 of them (every engine,
  stream and result takes one); past that the module traps rather than reuse
  one, so a host that makes billions of calls should load a fresh instance
  now and then. Streams spend them fastest with tiny chunks: every feed is
  at least one call (a strip stream makes one per MiB of payload, too), so
  a 3 GB file fed in 1-byte chunks would use most of an instance's
  handles. Feed chunks of 64 KiB or more.
- Sentinels: `genome_c = -2` is "no genome" for the header report;
  `fh_container_for_name` returns -1 for a name the reference does not read
  and -3 for a name that is not UTF-8.

## Limits

A header block over both `header_bytes` and `in_memory_decompressed_bytes`
reports the limit crossed first in byte order, in every call and stream
however it is fed (`header_bytes` H at header byte H + 1, the in-memory
limit M, three copies a byte, at header byte floor(M / 3) + 1,
`LIMIT.header-bytes` when one byte crosses both; a metadata input likewise
for `metadata_bytes`; Tools#319, the contract's Conventions).

One call takes one input held whole in the module's linear memory. Measured
on the 0.1 module (a synthetic FASTA, `verify_bytes` and `strip_bytes`):

| Host | Linear memory | verify / validate | strip | header report |
| --- | --- | --- | --- | --- |
| Node 20+ | 4 GiB | ~2.1 GB (one input below 2^31 bytes) | ~2.1 GB (input + payload) | GFF3 + genome below ~4 GB together |
| Chicory 1.7 | 32,767 pages (just under 2 GiB) | ~2.0 GB | ~1.05 GB (input + payload) | GFF3 + genome below ~2 GB together |

Combine (0.4) holds what strip does, the input and its output, plus the
metadata: measured on a fresh instance, a 256 MiB plain FASTA grows linear
memory by the input plus 1.002 times the output under Node (160 MiB under
Chicory, 1.004), and its gzip (about 290:1) by 1.005 times the output
under Node since T087 (1.017 before, Chicory 1.025: most of that excess
was the working room's charge for a gzip sequence's header, now measured
by the dry run).
A whole-input strip (`fh_strip_bytes`) holds the input and one payload
buffer, sized exactly. A dry run of the strip into a counting sink comes
first. It gives a rejection or a call failure exactly as before, before
anything input-sized is reserved, and otherwise the payload's size
(decompressed, for gzip/BGZF). The buffer is reserved once at that size,
with room reserved and released beside it: 512 KiB for a gzip input,
which also reserves 512 KiB before the dry run for its inflater; for a
plain input 16 KiB, plus the input up to 64 KiB when its container is
sniffed. The framer's buffers grow fallibly. A payload, room or header block that does not fit is
`FH_E_RANGE` ("memory ran out holding the stripped payload in memory (n
bytes or more); use a host with more memory, or strip in chunks or file to
file where the binding can"), not a trap (task T013g). Measured under Node,
a 2 MiB plain FASTA strips from about 4.5 MiB free and its gzip from about
2.5 MiB. Whenever memory suffices, the payload, document and diagnostics
are 0.5's `fh_strip_bytes`'s.
The dry run costs time. Measured under Node, a realistic gzip strip takes
about 1.65 times as long (128 MiB of ACGT: 0.84 s before, 1.39 s now) and a
plain one 15-30% longer (1 GiB: 2.70 s before, 3.55 s now). The native
bindings and the chunked strip (`fh_strip_stream_*`, `stripChunks`,
`FhEngine.stripStream`) are unaffected: for large inputs, strip in chunks,
which is also bounded in memory.
So about the strip column's sizes for a plain sequence; for a gzip
sequence, the compressed input plus the decompressed output. A restamp
(the same buffer as both inputs) holds the file once, plus its output.
In the module a combine reserves working room for the rest of the call
and releases it at once (memory only grows, so it stays free): before
reading the metadata, 512 KiB plus 12 times the metadata read (a gzip
metadata file measured decompressed, by an inflating pass that keeps
nothing; one past `metadata_bytes` only the reader's buffer at the limit)
plus 512 bytes per YAML node (estimated from its delimiters, up to
`yaml_nodes`) plus 3 bytes per digit a number's exponent expands to
(`1.5e300` is checked as 300 digits; only number tokens where a value
starts count, not text in quotes or comments, each its exponent plus its
mantissa digits up to 1,000, at most 1,000 digits per node, about 57 MiB
at the default `yaml_nodes`; a gzip sequence file whose header phase
holds over 64 MiB of comment or stray lines is charged the header limits
and that most, about 85 MiB); before writing the
header, 512 KiB plus 6 times its size (counted first, without keeping
it); with the output buffer, 512 KiB plus 16 times the header (at most
`header_bytes`) plus 128 bytes per header line plus 512 bytes per node plus the framer's room (three
times the sequence's header block, and twice a GFF3's line 1, up to
`header_bytes`; a gzip sequence is measured by a dry run of its strip,
three times its line 1, since T087; before, it was charged
`header_bytes`). The header is
written only as far as the header limits (past them the call is rejected
with the limit's diagnostic), so its memory is bounded by them. So near
the point where its result fits, every combine swept was `FH_E_RANGE`,
not a trap (the contract lists the swept shapes, at the default header
limits and at raised ones; the room is measured, not a bound). The room raises the least memory a
combine needs: about 0.5 MiB more for small metadata (a gzip sequence
the same as a plain one since T087; before, about 3.4 MiB more, and 5 MiB
charged for a gzip GFF3), and for large
metadata up to 12 times its text, decompressed (comments included), plus up to 10 MiB for
20,000 nodes. A plain restamp is charged for its header block, not the
file. Natively no room is
reserved (a freed block goes back to the system, so it would prove
nothing). Combine with large metadata needs about 8 to 14 times the
metadata. Convert reads metadata, whose size
the engine's limits bound (`metadata_bytes`, 64 MiB by default; a
sequence file's header, `header_bytes`), not the file's: about 8 times
the metadata, so about 0.5 GiB at the default limit.

- The module's allocator holds back a 64 KiB emergency block, released
  when an allocation of at most 4 KiB fails (review of #315; 4 KiB since
  0.9, so a fallible 64 KiB buffer cannot spend it, review of #318): a call that runs out of
  memory with almost nothing left beside its inputs builds its
  `FH_E_RANGE` failure from it instead of trapping. A call that spends it
  leaves none until it can be taken back. The host's buffers never use it.
- A call is refused before it begins when a little over 4 KiB cannot be had
  beside its inputs, or when that block is spent and cannot be taken back:
  `FH_E_RANGE`, "memory ran out before the call began". It touched nothing:
  its streams and handles stay usable, and the same call works once memory is
  free. After any other `FH_E_RANGE` a stream is finished. A host method that
  makes several module calls for one chunk (the strip, combine and migrate
  streams' `pieces`, `write` and `feed`) can be refused after part of the chunk
  was read: do not give it that chunk again; start the stream again.
- Making a gzip/BGZF decoder that does not fit is `FH_E_RANGE`, in every
  call and stream (T088, Tools#310; before, the calls that reserve no
  working room trapped there: the chunked SeqCol's first gzip feed with
  under about 110 KiB free, and the FHGFF3 header report of a gzip target
  or genome). zlib-rs asserts that its
  inflater's allocation succeeds (it has no fallible constructor), so the
  engine reserves a block of that allocation's exact layout and frees it
  just before, and the module's allocator hands that block to the
  inflater; the decoder's 64 KiB buffer is reserved fallibly. A zlib-rs
  update that changes the layout fails the tests (`fh_test_inflater`) and
  would leave the reservation a probe. A fallible constructor upstream
  (`zlib_rs::Inflate::try_new`, `flate2::Decompress::try_new`) would make
  the hand-off unnecessary.
- Checking a record (its schema, its family's checks) can need far more
  than reading it: a record that fails its schema item by item has several
  errors a node, all built at once. Combine and the parent-link call
  reserve room for each record's checks, counted from the record, before
  they run (see the contract), so such a record is `FH_E_RANGE` there, not
  a trap; so do verify, validate and convert (since 0.10).
- Reading YAML, an outermost flow collection (`[...]`, `{...}`) is checked
  against PyYAML's reading whole before its first node is read, so that
  check holds a token table that grows with every item, past `yaml_nodes`
  too (events it keeps only for the nodes the limit lets through, and
  scalar text only for as many scalar tokens, building none past them). In
  the calls that reserve room for their record checks (combine, verify,
  validate, convert, whole and chunked, the FHGFF3 header report, the
  parent-link call and FHGM)
  everything the check allocates (its tables, each scalar's text, the
  events' copies) grows fallibly: a growth that does not fit is
  `FH_E_RANGE`, not a trap (T090, Tools#336). A collection that may itself
  be a key (at a line's start, after `- `, or inside another) is also queued
  whole by the parser before its first event, up to about 80 bytes a token
  and 160 a scalar: those calls count its tokens and reserve that first (the
  engine's `yaml_queue`).
- An input the module cannot allocate fails with `FH_E_RANGE` before the
  call and leaves the instance usable. So does a parent-link check whose
  working room or document does not fit (swept likewise), and a combine
  whose output, or
  the working room reserved beside it, does not fit (swept across that
  point in 64 KiB steps in both hosts for the shapes the contract lists:
  `FH_E_RANGE` or written at every step), a whole-input strip whose payload
  or working room does not fit (likewise swept: `FH_E_RANGE` or its result,
  plain, gzip, BGZF, sniffed, gzip GFF3 shapes including a line 1 split
  across members, at the default and a raised header limit, a rejection),
  a SeqCol whose collection does not, and a verify or convert (whole or
  chunked) whose header block, record checks or document does not (since
  0.10, swept likewise). Running out of memory
  elsewhere *inside* a call traps: `FH_E_INTERNAL`, and the instance is
  poisoned. That is: a combine whose metadata needs more than
  the measured room (metadata of an unusual shape); and any small
  allocation of another call that meets full memory.
- Both hosts bound a result's binary output, as they bound its document
  (`MAX_RESULT_JSON_BYTES`): `MAX_RESULT_DATA_BYTES` (JS 2^32, more than
  any module buffer, which is at most 2^31 - 1 bytes; Java `Integer.MAX_VALUE - 8`, the longest array),
  lowerable for tests (`maxResultDataBytes`). An output over it, or (JS) one
  whose copy the JavaScript heap cannot allocate, is `FH_E_RANGE`, freed in
  the module, and the instance stays usable; on the JVM a heap too small for
  the copy throws `OutOfMemoryError`, which does not poison the instance
  either.
- Larger files: verify and validate stream (`fh_stream_*`, `verifyChunks`,
  `FhEngine.verify(InputStream, ...)`) in constant memory, and so does strip
  (`fh_strip_stream_*`, `stripStream`/`stripChunks`, `FhEngine.stripStream`
  and `FhEngine.strip(InputStream, OutputStream, ...)`), whatever the
  compression ratio: each feed stops after about 1 MiB of payload. The API
  tests strip, with at most 32 MiB of linear memory, a 3.2 GB FASTA and a
  3 GB gzip of N lines (about 290:1, its 11 MB fed as one chunk) under Node,
  and a 2.5 GB FASTA and a 2.6 GB such gzip under Chicory.
- **A streamed strip can be rejected after payload went out.** Any
  rejection can follow released payload: a late header line found while
  feeding, and a truncated or corrupt gzip member (a bad CRC or length),
  which only the end of the input reveals, after its whole payload was
  released. The finish document's `written_bytes` counts what went out (it
  depends on the chunk boundaries). `stripChunks` and
  `FhEngine.strip(InputStream, OutputStream, ...)` throw on a rejection
  (`FhStripRejected`, `FhStripRejectedException`, both carrying
  `written_bytes`), so write to a temporary file and rename it only on
  success (the examples below). `fh_strip_bytes` is all-or-nothing: a
  rejection has no payload.
- On the JVM the heap holds the input, the module's memory (up to 2 GiB) and
  the result, so large inputs need a matching `-Xmx`.
- **Stack.** Under the default limits (`yaml_depth` 64) no input needs much
  stack: 256 KiB of JVM stack suffices. With depth limits raised, the engine
  recurses as deep as the input nests until a stack gives out, which traps
  (`FH_E_INTERNAL`, poisoned). The JVM host runs every call on its own thread
  with a 16 MiB stack (`FhCore.DEFAULT_STACK_BYTES`, or the
  `FhCore(module, compiled, stackBytes)` constructor), deep enough that the
  module's own 1 MiB stack is what runs out (around 5,000 levels of JSON
  nesting). Node's default stack runs out first (around 3,000 levels);
  `node --stack-size` raises it.

## JavaScript (`js/`)

`index.js` is a plain ES module with no dependencies; `index.d.ts` holds the
types.

```js
import { FhCore } from "@fair-bioheaders/core";  // or "./index.js" in this directory
const core = await FhCore.load();           // the package's fhcore.wasm; or FhCore.load(moduleOrBytes)
const engine = core.engine();               // or core.engine({ profile, limits, raise_limits, draft_lanes })
// The default profile is "family-1": raw-main reads as Specification v1.0.0 and an
// earlier-major record reads as v0.8.0 with a V8 warning; { profile: "python" } keeps v0.8.0.
const report = engine.verify(bytes);        // { outcome, checksum, metadata, ... }; report.json is the exact text
const streamed = await engine.verifyChunks(fs.createReadStream(path));
const hr = engine.headerReport("input.gff3", gff, { label: "genome.fa", bytes: genome });
const combined = engine.combine(yaml, fasta, { metadataContainer: "metadata-yaml", container: "fasta" });
// combined.status === "written": combined.output (a Uint8Array), combined.checksum, combined.warnings
const json = engine.convert(fasta, { from: "fasta", to: "metadata-json" }).output;
const links = engine.verifyParentLinks(derived, [{ label: "parent.fa", data: parent }]);
// links.status: "pass" | "fail" | "not-run"; links.claims, links.parents[i].reference
const stats = await engine.vitalStatsChunks(fs.createReadStream(path));  // any size; = engine.vitalStats(whole)
const migrated = engine.migrate(old, { edits: [{ op: "set", path: "/genome", value: "GRCh38" }] });
// migrated.status: "migrated" | "unchanged" | "needs-input" | "refused"; migrated.output, migrated.ledger_entry
const result = await engine.migrateFile("old.fa", "new.fa");  // Node: checked paths, written atomically
if (result.status === "migrated") ledgerText = engine.ledgerMerge(ledgerText, result.ledger_entry);
```

Stripping a file of any size, all-or-nothing, with backpressure (`onPayload`
is awaited before the next piece, so wait for `"drain"` when `write` returns
false):

```js
import fs from "node:fs";
import { once } from "node:events";
import { FhStripRejected } from "./index.js";

const tmp = `${dest}.partial`;
const out = fs.createWriteStream(tmp);
try {
  const result = await engine.stripChunks(fs.createReadStream(path, { highWaterMark: 1 << 20 }), async (piece) => {
    if (!out.write(piece)) await once(out, "drain");
  });
  out.end();
  await once(out, "finish");
  fs.renameSync(tmp, dest);                     // result.status === "stripped"
} catch (e) {
  out.destroy();
  fs.rmSync(tmp, { force: true });              // e instanceof FhStripRejected: e.written_bytes had gone to tmp
  throw e;
}
```

A trap (an engine panic), or any other exception escaping the module while a
call runs (a JavaScript stack overflow), raises `FhError` with code 9 and the
message. After that the instance is `poisoned`, so load a new one. The host's
own argument errors (a wrong type, an unknown container, an input over
`MAX_INPUT_BYTES`) are thrown before the module is entered and do not poison
it.

The parsed results are `JSON.parse` of the module's JSON, which is lossy in two
ways: numbers past 2^53 and decimals become doubles, and integer-like object
keys (`"1"`, `"10"`) move ahead of the other keys, so metadata may lose its
source order. Every parsed result keeps the exact text as `.json`; parse that
with a lossless JSON reader when either matters.

## JVM (`java/`)

A Maven project for Java 17+, with Chicory 1.7.5 (runtime and compiler). The
jar carries the module as a resource, and the same module already translated
to JVM bytecode by Chicory's build-time compiler (its Maven plugin: the
`FhcoreModule*` classes and `FhcoreModule.meta`).

```java
FhCore core = FhCore.load();                  // the jar's translated module: compiled mode
try (FhEngine engine = core.engine()) {
    String report = engine.verify(bytes);     // JSON
    String streamed = engine.verify(inputStream, FhCore.OP_VERIFY, FhCore.C_AUTO, 1 << 20);
    FhCore.Result combined = engine.combine(FhCore.C_METADATA_YAML, yaml, FhCore.C_FASTA, fasta);
    // combined.json(): {"status": "written", "checksum": ..., ...}; combined.data(): the output
    byte[] json = engine.convert(FhCore.C_FASTA, fasta, FhCore.C_METADATA_JSON).data();
    String links = engine.verifyParentLinks(derived, List.of(FhParent.of("parent.fa", parent)));
    // {"status": "pass", "require_all": false, "claims": [...], "parents": [...], ...}
    String stats = engine.vitalStats(inputStream, 1 << 20);  // any size; = engine.vitalStats(whole)
    FhCore.Result migrated = engine.migrate(FhCore.C_AUTO, old, null);
    // migrated.json(): {"status": "migrated", "changes": [...], "ledger_entry": {...}, ...}; data(): the output
    String result = engine.migrateFile(Path.of("old.fa"), Path.of("new.fa"), FhCore.C_AUTO, null, 1 << 20);
}
```

Stripping a file of any size, all-or-nothing:

```java
Path tmp = dest.resolveSibling(dest.getFileName() + ".partial");
try (FhEngine engine = core.engine();
        InputStream in = Files.newInputStream(path);
        OutputStream out = new BufferedOutputStream(Files.newOutputStream(tmp))) {
    engine.strip(in, out, FhCore.C_AUTO, 1 << 20);  // the stripped result (JSON)
} catch (FhStripRejectedException e) {             // e.writtenBytes() had gone to tmp
    Files.deleteIfExists(tmp);
    throw e;
}
Files.move(tmp, dest, StandardCopyOption.REPLACE_EXISTING);
```

Three ways to run the module (research R10: one workstation, a 253 MiB
FASTA, Java 17 and 21 alike):

| | Start (first instance in a JVM) | Warm verify |
| --- | --- | --- |
| `FhCore.load()`: translated at build time (the default) | about 1.3-1.8 s | 50-74 MiB/s |
| `new FhCore(module, true)`: translated at run time | about 3-7 s (later parses of the same bytes: well under 1 s) | the same |
| `FhCore.loadInterpreted()`: Chicory's interpreter | about 4.5 s | about 1 MiB/s |

`new FhCore(module, true)` caches the translated classes' bytes by the
module's digest (the SHA-256 of its bytes, custom sections included), softly
held: about 2 MB for the bundled module, released under memory pressure. Each
module object loads its own copy of the classes from them (Chicory's machine
factory accepts only the module object it was made for), so each live module
object costs its own class metadata; the classes are shared by its instances
and collected with the last one. `FhCore.bundledModule()`'s are kept for the
life of the JVM, so `new FhCore(FhCore.bundledModule(), true)` translates
once, as before. A module without a digest is translated for every instance.
Concurrent first instances of the same bytes translate them once; other
modules do not wait. A module that fails to translate or instantiate raises
Chicory's runtime exception (as before), not `FhException`.

Use `load()` for production-sized files. The interpreter is there for small
checks and compatibility testing; it is no faster to start. Java 17 and 21
behave alike. `Throughput` (in the test sources) measures a file:

```bash
mvn -q test-compile dependency:build-classpath -Dmdep.outputFile=target/cp.txt
java -cp target/classes:target/test-classes:$(cat target/cp.txt) \
  io.github.fairbioheaders.core.Throughput FILE [precompiled|compiled|interpreted] [RUNS] [BYTES]
```

Results are JSON text with exact numbers. Jackson's default
`StreamReadConstraints` refuse a number of more than 1,000 digits, which a
report can carry (metadata keeps a number's digits; a parent-link result
holds every parent's report): read results with a raised cap, for example
`new ObjectMapper(JsonFactory.builder().streamReadConstraints(
StreamReadConstraints.builder().maxNumberLength(Integer.MAX_VALUE).build())
.build())`.

An instance is single-threaded, so use one per thread. Module calls run on a
thread the instance owns, with a fixed 16 MiB stack, so results do not depend
on the calling thread or on `-Xss` (see Limits); the caller waits, and the
thread exits after a few idle seconds.

## Packaging

`packaging/build.sh MODULE OUTDIR [--release]` builds, from one release build
of the module:

| File | What |
| --- | --- |
| `fhcore-X.Y.Z.wasm` | the module |
| `fair-bioheaders-core-X.Y.Z.tgz` | npm `@fair-bioheaders/core`: `index.js`, `index.d.ts`, `fhcore.wasm`, a README and the licence files |
| `fair-bioheaders-core-wasm-V.jar`, `-sources.jar`, `-javadoc.jar`, `.pom` | Maven `io.github.fair-bioheaders:fair-bioheaders-core-wasm` (JPMS name `io.github.fairbioheaders.core`); the `.pom` is the consumer pom from flatten-maven-plugin, without the build section or test dependencies |

`V` is `X.Y.Z-SNAPSHOT` between releases and `X.Y.Z` with `--release`. Both
packages carry the licence files: the repository's MPL-2.0 `LICENSE`, this
workspace's `THIRD-PARTY-LICENSES.yaml` (the Rust crates compiled into the
module; regenerated and compared by CI, see release/ENGINE-RELEASE.md), the
licence-text supplement it was generated with and the CPython licence of the
HTML entity table. The jar has them in `META-INF/`. `release/engine_release.py
check-wasm` checks the set (exact files, the same module in both packages, the
jar's Chicory classes translated from that module (`FhcoreModule.wasm.sha256`,
recorded by the build), the versions, the npm exports, the jar's
`Automatic-Module-Name`, a consumer pom, the licence files, no `NOT FOUND`
text). `engine_release.py preflight` refuses a tag when the Wasm crate,
`js/package.json` or `java/pom.xml` is at another version.

In CI (`wasm.yml`, job `packages`) the artifacts are built and checked, the npm
tarball is installed in an empty project and run (`packaging/smoke.mjs`) and
dry-run published, and the jar is run on Java 17 and 21
(`packaging/Smoke.java`). `release.yml` calls `wasm.yml` for a `core-v*` tag
and attaches the artifacts to the GitHub Release under its SHA256SUMS,
attestations and an SBOM of this workspace. Publishing to npm and Maven
Central is done by a maintainer from those attested files
(release/ENGINE-RELEASE.md); nothing here publishes. `js/package.json` stays
`"private"` so the development directory cannot be published by mistake; the
packed `package.json` drops it.

The vendored bytecount is Apache-2.0/MIT; its changed files carry a change
notice (`vendor/README.md`).

## Tests

1. `cargo test --release` (native) runs:
   - `tests/parity_cases.rs`. It needs `FH_SPEC_V060` and `FH_SPEC_34BBE21A`,
     as the engine's tests do. Every vector of every manifest runs (a missing
     file fails), each corpus's input count is pinned, and the total is pinned
     at 44,607 cases (the `limit-order/` ones check the limit order of
     Tools#319 too). With `FH_WASM_CASES=<file>` it writes the cases with their
     native results, and the receipt goes to `target/receipts/wasm-native-cases.json`.
   - `tests/shapes.rs`: the key set of every JSON object against the PyO3
     dicts and the C accessor fields, so `api.rs` cannot drift from the other
     bindings unnoticed (the parity cases compare Wasm with a native build of
     the same `api.rs`, so they cannot catch that); and the migrate documents,
     outputs and ledgers of the M14.4 parity set against the engine's, with
     the PyO3 and C ABI sources checked to build theirs from the same values.
   - `tests/lockfile.rs`: the shared lockfile versions, and the crate,
     `js/package.json` and `java/pom.xml` versions.
2. **Node.** In `js/`, run `FH_WASM_MODULE=... FH_WASM_CASES=... node --test test/*.test.js test/*.test.mjs`.
   - `FH_WASM_FAULT_MODULE` points at a `--features fault-injection` build, for
     the trap test; `FH_WASM_NATIVE_RECEIPT` makes the per-call counts match
     the native receipt.
   - `test/file-safety.test.mjs`: the Node host against the engine's shared
     file-safety cases (specs/021 contracts/host-file-safety.md);
     `FileSafetyTest.java` is the JVM's;
   - `test/migrate-atomic.test.mjs`: the host's own same-file checks and
     atomic write (M10.6: a read-only directory, a failure before the
     rename, no stray temporary file); `MigrateAtomicTest.java` is the JVM's.
   - `test/limit-order.test.js` feeds every stream pieces of every size, from
     1 byte to the whole input, plain and gzip, and requires the limit
     crossed first (Tools#319).
3. **Chicory.** In `java/`, run `mvn verify -Dfhcore.wasm=... -Dfhcore.cases=...`.
   - `-Dfhcore.faultModule` enables the trap test; `-Dfhcore.nativeReceipt`
     compares the per-call counts.
   - `-Dfhcore.mode=precompiled|compiled|interpreted` picks how the parity
     replay runs the module (default `precompiled`, as `FhCore.load()`); an
     API test checks that the three agree.

Without those inputs a harness skips. CI sets `FH_WASM_REQUIRE=1` and
`-Dfhcore.require=true`, so a missing input fails there. Each harness replays
every case and requires the identical `rc`, JSON bytes and binary output,
then writes a receipt. CI is `.github/workflows/wasm.yml`.
