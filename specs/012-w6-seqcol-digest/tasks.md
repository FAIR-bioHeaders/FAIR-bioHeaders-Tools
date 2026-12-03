# Tasks: W6 slice A

**Input**: `specs/012-w6-seqcol-digest/` (spec, plan, research)

## Phase 1: Setup

- [x] T001 Claim W6 slices A–C and propose D-2 (Rust directly) on #214 (7363180464).
- [x] T002 Reference venv (refget 0.14.0, gtars 0.12.0); NCBI files for the ruling vectors, md5-checked; all four reproduce.
- [x] T003 Read gtars 0.12.0 `parse_fasta_file` and refget 0.14.0 `utils.py` (research R1, R2).

## Phase 2: Engine (US1)

- [x] T004 `seqcol.rs`: `SeqColDigester` (gtars line rules, streaming, UTF-8 validation), `SeqCol`, `SeqColLevel1`, `sha512t24u`, canonical JSON, `Engine::seqcol_reader`/`seqcol_bytes` through the strip stage; unit tests.
- [x] T005 Generator `parity/generate_seqcol_parity.py`; manifest `tests/corpus/seqcol-parity.json`.
- [x] T006 `tests/seqcol_parity.rs`: exact parity or pinned divergence for every entry, chunked reads, pinned counts.

## Phase 3: Gate (US2)

- [x] T007 Ruling vectors: committed level-1 data (CI) and the NCBI files under `FH_SEQCOL_NCBI` (local receipt).
- [x] T008 Tamper guard: changed digests, counts, arrays and errors are noticed.

## Phase 4: Delivery

- [x] T009 CHANGELOG; fmt, clippy, MSRV 1.85 build.
- [x] T010 PR #268, CI green.
- [x] T011 Review fixes (Claude Sonnet 5.5): divergent entries pinned by index and checked per entry; deterministic gzip headers and regeneration docs; `LONE_CR` warning and framing-first error precedence; `seqcol` fuzz target; regeneration hints in failure messages.
