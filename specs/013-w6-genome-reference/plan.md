# Implementation Plan: W6 slice B — `genomeReference` D-08 check (engine)

**Branch**: `p14-w6-genome-reference` | **Date**: 2026-12-02 | **Spec**: [spec.md](spec.md)

## Summary

`header_report.rs` gains the shared core `genome_reference(reference, parents)` (a port of `cli.genome_reference_result`) and the public `Engine::genome_reference_result(reference, &[GenomeInput])`, which reads each parent with W3's `read_parent` (`cli._parent`). W3's `genome_match` calls the same core with one genome. Parity is a manifest generated from Tools-Python main.

## Technical Context

**Language/Version**: Rust 2024 edition, MSRV 1.85. **Dependencies**: existing only.
**Testing**: `tests/genome_reference_parity.rs` (corpora present, as in CI); `tests/header_report_parity.rs` unchanged.
**Reference**: Tools-Python `3380f95` with PyYAML 6.0.4 (Python 3.13), run out of the repository by `parity/generate_genome_reference_parity.py`.
**Constraints**: no C ABI or PyO3 change; `verify_parent_links` unchanged.

## Constitution Check

- I (spec is the contract): D-08 as specified; no digest computed. **Pass.**
- III (fail closed): unreadable parents raise as in the reference. **Pass.**
- V (compatible, tested): additive Rust API; W3 parity unchanged. **Pass.**
- Decision boundaries: no merge, tag or release by the agent. **Pass.**

## Project Structure

```text
crates/fair-bioheaders-tools/src/header_report.rs                   # core, entry point, W3 delegating
crates/fair-bioheaders-tools/src/lib.rs                             # re-export GenomeReferenceResult
crates/fair-bioheaders-tools/tests/genome_reference_parity.rs       # parity and tamper guard
crates/fair-bioheaders-tools/tests/corpus/genome-reference-parity.json
specs/013-w6-genome-reference/parity/generate_genome_reference_parity.py
crates/CHANGELOG.md
```
