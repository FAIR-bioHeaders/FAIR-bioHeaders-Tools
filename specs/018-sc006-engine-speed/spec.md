# Feature Specification: engine-mode verify and validate-only speed (SC-006)

**Feature Branch**: `perf/sc006-validate-fast` (Tools and Tools-Python)
**Created**: 2026-12-06
**Status**: Draft
**Input**: Tools#212 G1 item SC-006 (specs/006, amended by G1-D3). Measured on
x86_64 at 0.5.0 / ABI 0.6 with toolkit 0.14.0, engine mode is slower than the
Python reader on every validate-only row: 1.8–4.3 times warm, about 1.8 times
cold. Plain-FASTA and GFA verify are 1.13–1.15, inside the 1.20 bound but with
little margin. Gzip and BGZF verify pass. The traces (Tools#212 comments
7440980195 and 7441545366, Specification#296) show the toolkit's read hook
runs a full engine Verify to get whole-input framing, then discards the
checksum. Adam Wright took the work (Tools#212 comment 7451745626).

## Clarifications

### Session 2026-12-06

- Q: Where does the time go? → A: Two places (research R1).
  1. Validate-only: `_engine.input_header` streams the input through the
     engine with operation `verify`. That pays for a SHA-512/256 digest of
     every byte, which it then ignores. The digest is about 95% of the
     engine's time. Framing runs at about 4.7 GB/s.
  2. Verify on plain FASTA and GFA: there is one pass and no copy. It is
     digest-bound, and sha2 0.10's x86_64 backend runs at about 80% of
     OpenSSL's SHA-512 (what Python's `hashlib` uses).
- Q: Can validate-only use the engine's header-only Validate? → A: No. The
  toolkit keeps the Python reader's behaviour. Its read hooks frame the whole
  input, reject a late FHR line (R10), and see the transport's end-of-input
  failures (specs/006 clarification of 2026-11-28). The fix is a Validate that
  frames and decodes the whole input as Verify does, without the digest
  (**validate-whole**).
- Q: Do the verdicts change? → A: No. Every checksum diagnostic (R2, R3, R5) is
  in the checksum layer, and the toolkit's read hook uses only framing- and
  YAML-layer errors and the metadata. Those come from the same framer, scan and
  evaluation in both modes. Tests compare validate-whole with Verify on every
  framing, transport and YAML input, across splits.
- Q: Does this change the ABI? → A: No. `ABI_VERSION` is the C ABI, and the C
  ABI and the Wasm module are unchanged. The Python binding gains the
  `"validate-whole"` operation name and an `OPERATIONS` constant. The toolkit
  detects them (`has_feature`), as it does the ABI 0.5 follow-up features
  (`fhgm_bundle`, `ParentRow.reference`). An engine without them keeps
  today's route.
- Q: Faster hashing for verify? → A: Not in this feature. The faster `sha2`
  is 0.11.1 or later, at about 625–666 MiB/s against 0.10.9's 460–565.
  0.11.0 is no faster (specs/006 research R6), and 0.11.1+ declares Rust
  1.88. MSRV 1.85 is set by the Tools#210 §1 decision and specs/006 FR-080,
  because of Debian 13, Ubuntu 24.04's `rustc-1.85`, CRAN's age guidance and
  Tools-R's declared `rustc >= 1.85`. The engine therefore keeps `sha2` 0.10
  (research R2). Plain-FASTA and GFA verify keep their thin margin, about
  1.13–1.15 against 1.20 at the baseline. The `sha2` 0.11.1+ speedup waits
  for a reviewed MSRV raise.
- Q: Does the toolkit's verify route change? → A: No. A regular file is
  already read once, by path, in the engine, with no copy or second pass.
- Q: Transport for validate-only? → A: Unchanged. The toolkit still hands the
  engine its own decompressing stream (`open_input`). Its gzip/BGZF outcomes
  are therefore still the Python reader's: CRC, truncation, trailing garbage,
  NUL padding and FHCRC. The replay tee, fallbacks and trace events are
  unchanged too.

## User Scenarios & Testing

### User Story 1: engine-mode validate-only is as fast as the Python reader (P1)

A pipeline runs `fhr-validate --from fasta|gfa FILE` under
`BIOHEADERS_ENGINE=rust` on multi-GiB FASTA (plain, gzip, BGZF) and GFA. It
gets the same verdict and output as before, in at most 1.20 times the Python
reader's time.

**Acceptance**:
- A late FHR line in the body is rejected (R10). A damaged gzip or BGZF
  stream is rejected as the Python reader rejects it.
- A tampered payload with a valid header is still valid. Validate-only does
  not check the checksum, so its payload behaviour stays separate from
  verify's.
- No trace event is added.

### User Story 2: engine-mode verify is unchanged and within bounds (P1)

`fhr-fasta-validate` and `fhr-gfa-validate` stay within 1.20 times the Python
reader on 2 GiB plain FASTA and 1 GiB GFA, with the thin margin recorded.
Gzip and BGZF verify stay ahead of the Python reader. Payload tampering is
still detected (R3).

### User Story 3: a wrapper asks for a whole-input Validate (P2)

A Rust or Python caller asks the engine for validate-whole over bytes, a path
or a push stream. The report is Validate-shaped, with the checksum layer
`not_run(not-requested)`. Its framing and YAML outcomes are the ones Verify
gives on the same bytes, however the input is split.

### Edge cases

- A late FHR line in the first chunk, at a chunk boundary, and after a CR.
- gzip: a CRC mismatch, a truncated member, trailing garbage, NUL padding,
  FHCRC, and damage after the header block.
- An input that ends before container sniffing decides.
- A header-only file and a body-only file (no header).
- A stream over `REPLAY_LIMIT`, so the replay keeps only the header block.
- An engine built before this feature (the toolkit keeps `verify`).

## Requirements

- **FR-001**: Rust: `Engine::validate_whole_stream(container)` returns a
  push stream, `Engine::validate_whole(container, InputSource)` reads a
  buffer or a regular file, and `Engine::validate_whole_reader` and
  `Engine::validate_whole_path` read a reader or any path as
  `verify_reader` and `verify_path` do (the binding's path entry point
  uses the latter, so the three operations treat a path alike). All give a Validate report from framing and
  decoding the whole input: R10 and the transport's end-of-input checks.
  They return `Progress::Complete` only after a failure.
- **FR-002**: Framing- and YAML-layer diagnostics and metadata of
  validate-whole equal Verify's for the same bytes and every split. The
  checksum layer is `not_run(not-requested)`, and no digest is computed.
- **FR-003**: Header-only Validate is unchanged in its verdicts, and its scan
  no longer hashes header lines that nothing reads.
- **FR-004**: Python binding: the operation `"validate-whole"` works for
  `stream`, `verify_bytes` and `verify_path`.
  `fair_bioheaders_tools.OPERATIONS` lists the operation names. The C ABI,
  `ABI_VERSION` and the Wasm module are unchanged.
- **FR-005**: There are no dependency changes. `sha2` stays on 0.10 and MSRV
  stays 1.85 (Tools#210 §1, specs/006 FR-080). `Cargo.lock`, the notices and
  the Wasm module are unchanged.
- **FR-006** (Tools-Python): `_engine.input_header` uses `"validate-whole"`
  when `has_feature("validate_whole")`, and otherwise `"verify"` as today.
  It keeps the same stream, tee, replay, fallbacks and trace events.
- **FR-007**: The existing conformance, parity, differential, split
  (#289/#291), strip, SeqCol, FHGM and Wasm suites pass unchanged, and so do
  the Tools-Python suite in both modes and `check_engine_trace.py`.

## Success Criteria

- **SC-001**: All eight SC-006 rows meet ratio ≤ 1.20: plain, gzip and BGZF
  FASTA at 2 GiB and GFA at 1 GiB, each × {verify, validate-only}, warm and
  cold. Each row is the median of 5 alternating runs on the G1 x86_64 host,
  recording wall time, user+sys CPU and peak RSS before and after.
- **SC-002**: Peak RSS stays within SC-007 (< 256 MiB) on every row.
- **SC-003**: Validate-whole matches Verify's framing, YAML and metadata
  outcome on every test input and split. Late-header, transport and tamper
  controls give the same results as before in both modes.
- **SC-004**: CI is green on both PRs.

## Assumptions

- G1's runs at 47ff739 are the before-fix baseline (Tools#212 comment
  7451745626). After-fix numbers come from the same host and method
  (`g1ev/scripts/bench.py` and `gen.py sc006`).
- The Tools-Python PR pins the engine at the Tools PR's merge commit once it
  is on main. Until then its engine-mode CI builds the old pin and takes the
  fallback route.
