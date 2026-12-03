# Tasks: W3, the GFF3 header report

**Input**: `specs/011-w3-gff3-header-report/` (spec, plan, research)

## Phase 1: Setup

- [x] T001 Claim on #214 (7352643638), after checking that no claim exists. Spec Kit artifacts.
- [x] T002 Generator `parity/generate_header_report_parity.py`, run against Tools-Python `3380f95` (Python 3.13.14, PyYAML 6.0.4, jsonschema 4.26.0), the corpora `34bbe21` and `0ae18b0`, and gff3-validator `dbd98ea`. Manifest committed: 2170 entries.

## Phase 2: PR a, the engine port (US1)

- [x] T003 `Engine::scan_sequence` (crate-private): the framed scan or the first framing failure.
- [x] T004 `Schemas::python_errors`: Python order, `validation_message` and `_is_link_error`. `python_check_checksums` as the reference walks it.
- [x] T005 `header_report.rs`: placement, YAML (CPython UTF-8 texts), checksum, selection and schema, genome link and form, directive warnings, `_parent`, `_genome_match` and the one-parent D-08 comparison, `container_for_name`, `inexact`, `Raised`, `Limit`.
- [x] T006 gzip: zlib's text for a bad member start, with the code unchanged.
- [x] T007 `tests/header_report_parity.rs`: field-by-field lane, pinned counts (entries 2385; inexact YAML 20 and placement 2; limit 1, by name; reader divergences 9; raise divergences 4; exact totals of reports, raises, genome matches, schema failures and warnings), tamper guard.
- [x] T008a Review fixes (Claude Sonnet 5.5 via Adam): W0 reader refuses PyYAML's unprintable characters, a leading `...` and a block empty key; non-string directive values compared as Python does; gzip header judged with zlib's byte counts; two-fault gzip inexact; in-memory inputs fed in 64 KiB pieces; `container_for_name` normalises `.` segments; mutations for each; exact pins.
- [x] T008b Codex (GPT) re-review P2: Python decoded int/float equality in the genome-accession comparison; `-0.0` repr; 14 numeric boundary pairs in the manifest (2385 entries).
- [ ] T008 CHANGELOG. Full workspace tests, clippy and fmt. PR, CI green, report.

## Phase 3: Proposal (before PR b)

- [x] T009 Post the exposure proposal on #214 (research R7): PyO3 shape, ABI 0.4 through the three-PR procedure, the fallback rules for routing, and the reader-divergence decision (U+FEFF).

## Phase 4: Only if agreed

- [x] T010 PR b (Tools): C ABI 0.4 (`fh_engine_gff3_header_report`, `fh_header_report_*`, `fh_container_for_name`) and PyO3 (`Engine.gff3_header_report`, `HeaderReportResult`, `container_for_name`); `header_report_abi.rs` and `test_header_report.py` over the manifest; `TOOLKIT_ABI_TRANSITION: '0.4'`.
- [x] T010a PR b review fixes (Sonnet 5.5 via Adam): `reference_raises` marker (Rust, C, PyO3); undecodable/bytes/PathLike labels; every entry by path; key-order and JSON-type checks; precise PyYAML classes; C limit diagnostics projected in full; 2392 entries.
- [ ] T011 PR c (Tools-Python): `REQUIRED_ABI` 0.4, pin, `header_report` routing with traced fallbacks, both-backend tests.
- [ ] T012 Tools follow-up: `TOOLKIT_COMMIT`, marker cleared.
- [ ] T013 (d) gff3-validator consumer issue: the `fair-bioheaders >=0.7,<0.9` pin excludes the current toolkit (0.14), plus the optional engine path. Its dependency doesn't change without the issue.
