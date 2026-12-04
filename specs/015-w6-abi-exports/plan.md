# Implementation Plan: W6 exports (ABI 0.5) and Tools-Python routing

**Branch**: `p14-w6-abi05` | **Date**: 2026-12-03 | **Spec**: [spec.md](spec.md)

## Summary

Three PRs, following release/ENGINE-RELEASE.md "Changing the ABI":

1. **Tools.** ABI 0.5:
   - the C exports and PyO3 for `seqcol`, `genome_reference_result` and `fhgm_check_models`;
   - `FhgmReport::divergences`;
   - `Engine::read_document_value`;
   - the parity tests;
   - `TOOLKIT_ABI_TRANSITION: '0.5'`.
2. **Tools-Python.** `REQUIRED_ABI` 0.5, the pin at PR 1's merge commit, and D-08 and FHGM routing with traced fallbacks.
3. **Tools follow-up.** Move `TOOLKIT_COMMIT` and clear the marker.

## Technical Context

**Language/Version**: Rust 2024 (MSRV 1.85), PyO3 abi3-py310, Python 3.10+.
**Dependencies**: no new ones.
**Testing**:
- `cargo test -p fair-bioheaders-tools-capi --test w6_abi`
- `cargo test -p fair-bioheaders-tools --test fhgm_parity`
- `pytest crates/fair-bioheaders-tools-python/tests/test_w6.py`
- the Tools-Python suite in both modes.

## Constitution Check

- Additive ABI, with the three-PR procedure. **Pass.**
- Fail closed: routing trusts only exact results. **Pass.**
- The agent never merges, tags or releases. **Pass.**

## Project Structure

```text
crates/fair-bioheaders-tools/src/{fhgm.rs,engine.rs}
crates/fair-bioheaders-tools/tests/fhgm_parity.rs
crates/fair-bioheaders-tools-capi/{src/lib.rs,include/fhcore.h,README.md,tests/w6_abi.rs}
crates/fair-bioheaders-tools-python/{src/lib.rs,python/fair_bioheaders_tools/__init__.py,README.md,tests/test_w6.py}
.github/workflows/engine-python.yml
crates/CHANGELOG.md
```
