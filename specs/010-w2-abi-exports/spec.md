# Feature Specification: W2 slice D — ABI 0.3 exports and Tools-Python routing for combine, convert and vitalStats

**Feature Branch**: `p14-w2-abi03` (Tools, PR 1); Tools-Python `p14-w2-routing` (PR 2); Tools `p14-w2-toolkit-pin` (PR 3)

**Created**: 2026-12-01

**Status**: Draft

**Input**: "W2 slice D (Tools#214): C ABI 0.3 (additive) and PyO3 exports for combine (bytes, and path to path with `combine_path`'s safety), convert (bytes, all JSON/YAML/FASTA/FHP-FASTA/GFA/GFF3 pairs) and vitalStats (bytes/file/reader), exhaustive C/PyO3 parity with the Rust API and the W2 parity manifests; fold combine's pass-2 re-hash into the write pass keeping input-changed detection; `TOOLKIT_ABI_TRANSITION` '0.3'. Then Tools-Python routing of combine/convert/`metadata --stats-from` under `BIOHEADERS_ENGINE=rust` with identical output and traced fallbacks, and a Tools follow-up moving `TOOLKIT_COMMIT`."

**Sources**: Tools #214 (W2 comments 7299911112, 7317229545; the ABI transition note 7318908337; the claim 7319538624); `specs/009-w2-writers/` (the engine writers, merged as #246–#248); the W1 export PRs #242/#243 and Tools-Python #20 (house style and their review lessons); `release/ENGINE-RELEASE.md` "Changing the ABI".

## Clarifications

### Session 2026-12-01

Answered from the tasking, the W1 precedent and the reference, without asking the user, as the tasking directs.

- Q: Which operations cross the ABI? → A: combine (in memory; path to path), convert (in memory, every pair of the six engine forms) and vitalStats (in memory; a file). Restamp is combine with the same input as metadata and sequence, so it needs no symbol of its own. The serializers are reached through convert (a metadata record in, a form out); no value-tree builder crosses the ABI.
- Q: How is a rejection reported? → A: As for strip: a verdict is `FH_OK` with a result whose status is "rejected" and which carries one diagnostic (combine, convert, a vitalStats framing rejection) or the reference's message (a vitalStats data error, which has no diagnostic code). Call failures (I/O, invalid arguments, "Output must differ from the input files", an input that changed while combining) are return codes, as they are `EngineError`s in Rust.
- Q: Where does the metadata come from in the path form? → A: From a path too, read streaming (a FASTA used as metadata is read to its end, as the reference reads it). The output is refused when it is the metadata file or the sequence, through any link.
- Q: The pass-2 re-hash: keep or drop? → A: Fold it. Pass 1 computes the
  checksum and, at the same time, a keyed 64-bit digest (SipHash-1-3, random
  key per call) and length of the stripped stream; pass 2 recomputes only that
  digest while writing and fails when either differs, leaving regular output
  files untouched. The SHA-512/256 pass and the second framing check of what is
  written go; the input-changed detection stays, including same-length changes.
- Q: PyO3 beyond C? → A: Also a writable file object as combine's output (for standard output in the toolkit) and a readable file object as vitalStats' input, as strip has. These are binding conveniences over the same Rust calls.
- Q: Which Tools-Python runs use the engine? → A: Under `BIOHEADERS_ENGINE=rust` only: `combine` with a regular-file sequence and a plain-path or standard-output result; `convert` between JSON, YAML, FASTA, GFA and GFF3 forms; `metadata --stats-from` from a regular file. Everything else falls back to Python with a `fallback` trace event: BGZF output, HTML/JSON-LD forms, standard input, inputs over the in-memory size limit, and anything the engine does not cover.
- Q: Error text? → A: The Python reader is replayed for the exact exception on any engine rejection, as in #20; where Python accepts what the engine rejects, the engine's message stands and a `python-accepted` event is traced.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Wrappers combine, convert and compute vitalStats through the C ABI (Priority: P1)

The Julia and Perl wrappers (and any C host) combine metadata with a sequence, convert metadata between forms and compute `vitalStats`, getting exactly what the Rust engine returns.

**Independent Test**: For every entry of the W2 combine, convert and vitalStats parity manifests, run the C symbols and compare every field with the Rust API's result and with the manifest's reference digest.

**Acceptance Scenarios**:

1. **Given** metadata and a sequence the reference combines, **When** combined through the C ABI in memory or path to path, **Then** the output bytes, the stamped checksum, the header type and the warnings equal the Rust API's, and the output digest equals the manifest's.
2. **Given** inputs the reference rejects, **When** combined, **Then** the result is a rejection with the Rust API's diagnostic (code, rule, layer, message, location) and no output; for the path form, an existing output is untouched and no temporary file is left.
3. **Given** an output that is the sequence or the metadata file, through any link, **When** combined path to path, **Then** the call fails with `FH_E_INVALID_ARGUMENT` before anything is created.
4. **Given** any pair of the six forms, **When** converted, **Then** output, header type and warnings, or the rejection, equal the Rust API's.
5. **Given** a FASTA, **When** its vitalStats are computed in memory or from a file, **Then** every statistic, the warnings, or the rejection (framing diagnostic or data message) equal the Rust API's.

### User Story 2 - Python callers use the same exports (Priority: P1)

`fair_bioheaders_tools.Engine.combine`, `.convert` and `.vital_stats` return dataclasses with the same fields as the C results.

**Independent Test**: The same manifests through the installed wheel, compared with the C results field by field (the C side is reached through `ctypes` on the built `libfhcore`) and with the manifest digests.

### User Story 3 - Combine is not slowed by re-hashing (Priority: P2)

A large combine (about 850 MB) reads the sequence twice but hashes it with SHA-512/256 only once.

**Independent Test**: The unit test that changes the input between the passes (same length, longer, shorter, same bytes) still refuses every change; a timing run on an 860 MB FASTA is recorded in the PR.

### User Story 4 - The toolkit uses the engine for combine, convert and --stats-from (Priority: P1, PR 2)

With `BIOHEADERS_ENGINE=rust`, `bioheaders combine`, `convert` and `metadata --stats-from` produce the same stdout, stderr, exit code and files as with the Python backend.

**Independent Test**: A test module runs every case under both backends in subprocesses and compares stdout, stderr, exit status and output files; the trace shows engine use for covered cases and a `fallback` event for each uncovered one.

### Edge Cases

- A GFF3 sequence: the `##gff-version` lead stays first; a missing lead is a G1 rejection.
- gzip/BGZF sequence input: decoded; the output is plain (BGZF output is the toolkit's and falls back to Python).
- A non-regular output (a device or FIFO): written in place, as the reference does; a magic link (`/dev/stdout`, `/proc/self/fd/N`) is written through the original path.
- The input changes between the two reads: the call fails. A regular output is
  unchanged; an in-place output may retain bytes.
- Header limits exceeded when stamping: rejected (decision 2 of 7299911112, fail closed).
- Empty or all-`N` FASTA for vitalStats: the reference's data messages; absent contig statistics and GC are absent, not zero.
- Buffers other than `bytes` in Python (bytearray, memoryview, mmap, array): accepted, copied once; non-contiguous buffers refused.

## Requirements *(mandatory)*

### Functional Requirements

- **FR-001**: The ABI version becomes 0.3; every 0.2 symbol, constant and behaviour is unchanged.
- **FR-002**: Combine is exported in memory (metadata bytes and container,
  sequence bytes and container) and path to path (metadata path and container,
  sequence path and container, output path) with the safety of
  `Engine::combine_path`: temporary file and atomic replacement for regular
  outputs, followed symbolic-link outputs, non-regular outputs in place,
  outputs equal to an input refused, directory inputs refused.
- **FR-003**: Convert is exported in memory for every (from, to) pair of `metadata-yaml`, `metadata-json`, `fasta`, `fhp-fasta`, `gfa`, `gff3`.
- **FR-004**: vitalStats is exported in memory and from a file path (PyO3: also from a readable file object).
- **FR-005**: Every field of `Combined`, `CombineSummary`, `Converted`, `VitalStats` and their errors is reachable through both C and PyO3, and the tests check each against the Rust API over the full W2 manifests.
- **FR-006**: `combine_path` hashes the sequence with SHA-512/256 once; the
  second read is checked against a keyed digest of the first, and any
  difference fails the call. A regular output path is unchanged; a non-regular
  output path can retain bytes written before the failure.
- **FR-007**: `engine-python.yml` sets `TOOLKIT_ABI_TRANSITION: '0.3'` in the same PR (PR 1); PR 3 clears it.
- **FR-008** (PR 2): Tools-Python requires ABI 0.3, pins the engine to PR 1's Tools main merge commit, and routes the three commands under the engine backend with identical observable behaviour and traced fallbacks; Python stays the default.

### Key Entities

- **Written result** (`fh_written`): status (written/rejected), output bytes (in memory only), header type, stamped checksum (combine only), bytes written, diagnostics (warnings, or the single rejection).
- **Stats result** (`fh_stats`): status (computed/framing-rejected/no-statistics), twelve statistics (each possibly absent), warnings, the framing diagnostic or data message.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: 100% of the combine, convert and vitalStats manifest entries give identical results through Rust, C and Python.
- **SC-002**: A combine of an 860 MB FASTA path to path is at least a third faster than before the fold, with the input-changed test unchanged and passing.
- **SC-003**: Every toolkit test case gives identical stdout, stderr, exit code and files under both backends.
- **SC-004**: CI is green at each PR's head, with the engine-mode toolkit suite skipped only while the transition marker is set.

## Assumptions

- The combine-parity and convert-parity manifests' inputs are available in CI as they are for the engine lanes (the pinned spec corpora).
- BGZF output, HTML microdata and JSON-LD stay in Python in this slice.
- No `core-v*` release happens between PR 1 and PR 3 (`preflight` enforces it).
