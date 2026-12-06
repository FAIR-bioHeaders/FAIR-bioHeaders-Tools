# Research: engine-mode verify and validate-only speed (SC-006)

## R1. Where the time goes (2026-12-06)

perf_event_paranoid is 4 on the G1 host, so this uses component timers rather
than a sampling profiler: `crates/fair-bioheaders-tools/examples/throughput.rs`
and a Python harness. Each was run once on a 256 MiB `verify_bench.py` plain
FASTA, as profiling, not a benchmark.

| Component | Time | Note |
| --- | --- | --- |
| engine stream `verify` (toolkit `_run`, with tee) | 0.67 s | today's validate-only read hook |
| engine stream `verify` (no tee) | 0.64 s | |
| SHA-512/256 alone (`sha2` 0.10.9) | 0.61 s | about 420 MiB/s |
| engine framing alone | 0.05 s | about 4.7 GB/s |
| Python read loop (`read_chunks`) | 0.03 s | |
| Python `hashlib` SHA-512/256 (OpenSSL) | 0.45 s | about 580 MiB/s |
| Python `sequence_parts` (reference framing) | 0.14 s | the reference validate-only work |

Findings:

- **Validate-only.** `_engine.input_header` runs the engine's `verify` for
  whole-input framing and discards the checksum, so about 95% of its engine
  time is a digest nobody reads. The 64 MiB replay tee accounts for the RSS
  (110 MiB against 45 MiB), not for the time.
- **Verify.** A regular file is read once, by path, in the engine (no
  Python loop, copy or second pass). The engine's time is the digest plus
  framing. The remaining gap to the Python reader is the digest: `sha2`
  0.10.9's AVX2 SHA-512 is about 80% of OpenSSL's.
- **Gzip and BGZF verify** pass, because zlib-rs inflates faster than
  Python's `zlib` stream.

## R2. A faster SHA-512: deferred to the MSRV raise

**Decision**: keep `sha2` 0.10 and MSRV 1.85.

**Evidence**: same machine, best of 3, 512 MiB in memory:

| Implementation | Throughput |
| --- | --- |
| `sha2` 0.10.9 | 460–565 MiB/s |
| `sha2` 0.11.3 | 625–666 MiB/s |
| `ring` 0.17 | 534–674 MiB/s |
| `sha2-asm` (Nayuki x86-64) | 430–530 MiB/s |
| OpenSSL via `hashlib` | 580–590 MiB/s |

The AVX2 sources of 0.10.9 and 0.11.x differ only in pointer casts, so the
gain comes from code generation. specs/006 research R6 measured 0.11.0 at
about 0.10's speed, which puts the gain in 0.11.1 or later. 0.11.1+ declares
Rust 1.88.

MSRV 1.85 is a recorded decision: Tools#210 §1 (Debian 13 trixie, Ubuntu
24.04 `rustc-1.85`, CRAN's two-year guidance, "raise the MSRV only in a
reviewed minor release") and specs/006 FR-080. Tools-R's DESCRIPTION declares
`rustc >= 1.85` for the shared-engine lane. Pinning `=0.11.0` would not help,
and project policy does not pin old patches to stay under an MSRV
(maintainer direction, 2026-12-06).

**Consequence**: plain-FASTA and GFA verify keep the baseline's thin margin
(about 1.13–1.15 against 1.20; ±15% run-to-run noise). A reviewed MSRV raise
to 1.88+ brings the `sha2` 0.11.1+ speedup. With it, wasm32 needs
`--cfg sha2_backend_soft="compact"` (a rustc cfg, not a feature) to keep
specs/017's compact rounds.

**Alternatives**: overlap hashing with reading or framing on a second thread
(at most the framing share, about 8%; wasm32 has no threads); an in-house
SHA-512 (unreviewable risk for a few percent); `ring` or `aws-lc-rs` (C/asm
builds, a licence review, and `ring` has no SHA-512/256 API).

## R3. Validate-whole

**Decision**: add a Validate stream with whole-input framing, and route the
toolkit read hook through it.

- `Verifier` gains `whole_input`. `header_only()` is `op == Validate &&
  !whole_input`, and it replaces the checks that made Validate stop at the
  end of the header block: `Framer::header_only`, `Progress::Complete`, the
  skip in the transport and gzip sink, and the end-of-input checks in
  `finish`. Everything else is Validate's: the evaluation, the required
  layers, and checksum `not_run(not-requested)`.
- `Scan::with_digest(kind, op == Verify)`: only Verify computes the digest.
  Header lines, checksum candidates and GFF3 directives are scanned as
  before, so evaluation (R2–R5 run only for Verify) is unchanged.
- The framing- and YAML-layer outcome is Verify's by construction: the same
  framer, the same transport, the same scan of header lines. Every
  checksum-layer diagnostic code (R2, R3, R5) is in the checksum layer.
  `tests/validate_whole.rs` checks this end to end across entry points and
  splits.

**Why not reuse what exists**: header-only Validate misses R10 and body
transport damage, which the toolkit's read paths must keep (specs/006
clarification 2026-11-28). `strip` frames the whole input, but it writes the
payload and reports no metadata. A second engine call would also change how
the verdicts are routed.

**ABI**: `ABI_VERSION` is the C ABI, and the C ABI and Wasm are unchanged.
The PyO3 binding adds the operation name and `OPERATIONS`. The toolkit
detects them (`has_feature("validate_whole")`), as for the ABI 0.5
follow-ups. An older engine keeps the `verify` route, which is correct, just
slower.

**Toolkit transport**: the read hook still receives the toolkit's own
`open_input` stream. Gzip and BGZF are decoded by the Python reader's strict
`_GzipStream`, so transport outcomes and messages cannot change. Reading by
path in the engine was rejected: it would move validate-only's transport
verdicts to the engine decoder for a few tenths of a second.

## R4. Expected effect (to be measured)

On the 256 MiB input, validate-whole framing costs about 0.05 s plus the
Python read loop, against 0.14 s for the reference's framing. Engine-mode
validate-only should therefore fall well below the Python reader on plain
input. On gzip and BGZF both modes share the Python decompression cost.
Verify is unchanged (R2).
