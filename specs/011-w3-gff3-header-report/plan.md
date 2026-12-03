# Implementation Plan: W3, the GFF3 header report

**Branch**: `p14-w3-gff3-header-report` (Tools) | **Date**: 2026-12-02 | **Spec**: [spec.md](spec.md)

## Summary

PR a ports Tools-Python `bioheaders.gff3.header_report` to the engine as `Engine::gff3_header_report`, engine-only. Field-level parity is checked against a reference-generated manifest of 2385 entries. Exports (PR b, ABI 0.4), Tools-Python routing (PR c) and a gff3-validator issue (d) are proposed on #214 and wait for agreement.

## Technical Context

**Language/Version**: Rust 2024 edition, MSRV 1.85.
**Primary Dependencies**: existing only (`jsonschema` 0.63, `regress`, `serde_json` with `preserve_order`, `data-encoding`).
**Testing**: `cargo test -p fair-bioheaders-tools --test header_report_parity` (the corpora are present in CI as for the other lanes), with unit tests in `header_report.rs`.
**Constraints**: no ABI, PyO3, dependency or diagnostic-registry change. The engine reads no files, environment or network in this API.

## Constitution Check

- I (spec is the contract): no schema or rule change. **Pass.**
- II (exact bytes): the checksum is the engine's `Scan`, as verify computes it. **Pass.**
- III (fail closed): limits are errors, not reports. Divergences are pinned. **Pass.**
- V (compatible, tested): additive Rust API. **Pass.**
- Decision boundaries: no merge, tag or release by the agent. Exposure is proposed first. **Pass.**

## Project Structure

```text
crates/fair-bioheaders-tools/src/header_report.rs        # new: the report, _parent, _genome_match, D-08 (narrow)
crates/fair-bioheaders-tools/src/schema.rs               # python_errors (order, messages, links), python_check_checksums
crates/fair-bioheaders-tools/src/engine.rs               # scan_sequence, finish_scan, selector/schemas/yaml_limits accessors
crates/fair-bioheaders-tools/src/gzip.rs                 # "incorrect header check (not a gzip member)" between members
crates/fair-bioheaders-tools/src/lib.rs                  # module and re-exports
crates/fair-bioheaders-tools/tests/header_report_parity.rs
crates/fair-bioheaders-tools/tests/corpus/gff3-header-report-parity.json
specs/011-w3-gff3-header-report/parity/generate_header_report_parity.py
crates/CHANGELOG.md
```

## Phases

- Phase 0: [research.md](research.md). Phase 1: the data model is in spec.md ("Key Entities"). Phase 2: [tasks.md](tasks.md).
