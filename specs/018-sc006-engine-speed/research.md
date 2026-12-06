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

**Evidence**: same machine, best of 3, 512 MiB in memory, while another job
was running:

| Implementation | Throughput |
| --- | --- |
| `sha2` 0.10.9 | 460–565 MiB/s |
| `sha2` 0.11.3 | 625–666 MiB/s |
| `ring` 0.17 | 534–674 MiB/s |
| `sha2-asm` (Nayuki x86-64) | 430–530 MiB/s |
| OpenSSL via `hashlib` | 580–590 MiB/s |

These first figures were taken while the host was loaded. See R4's A/B on a
quiet host for 0.10.9, 0.11.0 and 0.11.3 against OpenSSL.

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
(about 1.13–1.15 against 1.20). Run-to-run noise is small next to that
margin: the wall-time stdev is 0.15–1.9% of the median per cell (median
0.8%; research R4). A reviewed MSRV raise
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

## R4. SC-006 before and after (2026-12-06)

Host and method: the G1 x86_64 laptop (i7-1165G7, 32 GB, NVMe, `powersave`
governor) after G1's fuzz runs had ended.

- Inputs: `g1ev/scripts/gen.py sc006`, byte-identical to G1's (SHA-256
  checked against `results/counted/sc006-inputs.sha256`).
- Harness: `g1ev/scripts/bench.py`, 5 runs per backend and cell, in
  alternating order. Warm cells read the file first. Cold cells evict it with
  `posix_fadvise(DONTNEED)` before every run.
- Recorded per run: wall time, user+sys (`wait4`), peak RSS (`ru_maxrss`) and
  the 1-minute load.
- Load: every cell started below 2.0, so attempt 1 counted everywhere.

Pairs:

- **Before**: engine 47ff739 with toolkit a61e185.
- **After**: this branch with the paired toolkit change.

Each pair is installed in its own venv. Ratio = engine median wall /
Python median wall within the same pair. The Python column below is from the
"after" pair, whose Python path is unchanged; the "before" pair's Python
medians are within 2.1% of it. The raw runs are in `evidence/before.jsonl` and
`evidence/after.jsonl`; `evidence/provenance.json` records the engine and
toolkit commits and versions, the host, the harness and the inputs'
SHA-256. Each cell's wall-time stdev is 0.15–1.9% of its median (median
0.8%), so the differences discussed below are not noise.

Caveat: G1's generator makes repetitive synthetic sequence, so the gzip and
BGZF inputs compress about 293:1 and 213:1 (2.15 GB from 7.3 MB and
10.1 MB). Decompression is cheaper per decoded byte than for real genomes,
which compress about 3–4:1; the gzip and BGZF rows mostly time framing,
scanning and hashing, not inflate.

| Workload | Op | Cache | Python wall | Before engine wall (ratio) | After engine wall (ratio) | Python user+sys | Before engine user+sys | After engine user+sys | Peak RSS py / before / after (MiB) | max load |
|---|---|---|---|---|---|---|---|---|---|---|
| plain-fasta | verify | warm | 3.665 | 4.118 (1.15) | 4.176 (**1.14**) | 3.66 | 4.12 | 4.16 | 41 / 45 / 45 | 1.39 |
| plain-fasta | verify | cold | 5.865 | 6.318 (1.09) | 6.225 (**1.06**) | 3.99 | 4.52 | 4.35 | 35 / 45 / 45 | 1.27 |
| plain-fasta | validate-only | warm | 0.985 | 4.172 (4.22) | 0.551 (**0.56**) | 0.98 | 4.17 | 0.55 | 35 / 110 / 110 | 1.38 |
| plain-fasta | validate-only | cold | 3.549 | 6.333 (1.76) | 3.174 (**0.89**) | 1.75 | 4.47 | 1.38 | 35 / 110 / 110 | 1.85 |
| gzip-fasta | verify | warm | 4.725 | 4.217 (0.89) | 4.164 (**0.88**) | 4.72 | 4.21 | 4.16 | 38 / 44 / 44 | 1.78 |
| gzip-fasta | verify | cold | 4.705 | 4.276 (0.90) | 4.267 (**0.91**) | 4.70 | 4.21 | 4.20 | 39 / 44 / 44 | 1.37 |
| gzip-fasta | validate-only | warm | 2.124 | 5.296 (2.49) | 1.664 (**0.78**) | 2.12 | 5.29 | 1.66 | 38 / 113 / 113 | 1.23 |
| gzip-fasta | validate-only | cold | 2.153 | 5.323 (2.48) | 1.704 (**0.79**) | 2.15 | 5.31 | 1.70 | 38 / 113 / 113 | 1.17 |
| bgzf-fasta | verify | warm | 4.879 | 4.269 (0.87) | 4.229 (**0.87**) | 4.88 | 4.27 | 4.23 | 39 / 44 / 44 | 1.20 |
| bgzf-fasta | verify | cold | 4.882 | 4.368 (0.89) | 4.337 (**0.89**) | 4.88 | 4.28 | 4.25 | 39 / 44 / 44 | 1.22 |
| bgzf-fasta | validate-only | warm | 2.224 | 5.721 (2.59) | 2.078 (**0.93**) | 2.22 | 5.72 | 2.08 | 38 / 113 / 113 | 1.12 |
| bgzf-fasta | validate-only | cold | 2.250 | 5.740 (2.56) | 2.114 (**0.94**) | 2.25 | 5.73 | 2.11 | 38 / 113 / 113 | 1.09 |
| plain-gfa | verify | warm | 1.892 | 2.152 (1.14) | 2.137 (**1.13**) | 1.89 | 2.15 | 2.14 | 35 / 45 / 45 | 1.06 |
| plain-gfa | verify | cold | 2.776 | 2.997 (1.08) | 2.999 (**1.08**) | 2.02 | 2.24 | 2.24 | 35 / 45 / 45 | 1.25 |
| plain-gfa | validate-only | warm | 0.549 | 2.164 (3.95) | 0.352 (**0.64**) | 0.55 | 2.16 | 0.35 | 35 / 110 / 110 | 1.25 |
| plain-gfa | validate-only | cold | 1.585 | 3.036 (1.93) | 1.415 (**0.89**) | 0.87 | 2.28 | 0.71 | 35 / 110 / 110 | 1.40 |

All 16 cells (8 rows × warm/cold) are at or below 1.20 after the change.
Validate-only goes from 1.76–4.22 to 0.56–0.94. Verify is unchanged within
noise: plain FASTA 1.14/1.06 and GFA 1.13/1.08 (the thin margin, R2); gzip
and BGZF 0.87–0.91. RSS is unchanged: about 110 MiB for validate-only (the
toolkit's 64 MiB replay tee) and 45 MiB for verify, all under SC-007's
256 MiB.

### sha2 A/B (2026-12-06, quiet host)

Three binaries, identical except for the `sha2` pin. Each hashes 512 MiB in
memory, 1 MiB per update, and reports the median of 5. Three rounds were run
in rotation:

| Implementation | Rounds (MiB/s) |
| --- | --- |
| `sha2` 0.10.9 | 575, 586, 571 |
| `sha2` 0.11.0 | 571, 556, 559 |
| `sha2` 0.11.3 | 676, 672, 669 |
| OpenSSL 3.5.5 (`hashlib`) | 744, 743, 743 |

0.11.0 is no faster than 0.10.9. The gain (+17%) is in 0.11.1 or later,
which needs Rust 1.88. Even then the digest stays at about 90% of OpenSSL.
The source, the three manifests and locks, the OpenSSL script and the raw
output are in `evidence/sha2-ab/`.
