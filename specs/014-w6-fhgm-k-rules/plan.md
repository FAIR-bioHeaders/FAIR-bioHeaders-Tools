# Implementation Plan: W6 slice C — FHGM model checks (engine), part 1

**Branch**: `p14-w6c-fhgm` | **Date**: 2026-12-03 | **Spec**: [spec.md](spec.md)

## Summary

The new module `fhgm.rs` ports `bioheaders.fhgm.check_models` through K2, with K3–K6 marked unported. The bundles crate carries the pinned FHGM bytes and registry rows. `schema.rs` gains the reference's raw-message mode and its FHGM error ordering. Parity is a manifest generated from Tools-Python main.

## Technical Context

**Language/Version**: Rust 2024 edition, MSRV 1.85. **Dependencies**: existing only.
**Testing**: `tests/fhgm_parity.rs` (self-contained manifest) and `tests/fhgm_registry.rs` (rows and bytes against the in-repository toolkit bundle). The existing lanes are unchanged.
**Reference**: Tools-Python `3380f95` with the FHGM suite at `d9d131a`, run out of the repository by `parity/generate_fhgm_parity.py`.
**Constraints**: no C ABI, PyO3, `TOOLKIT_ABI_TRANSITION` or engine-python.yml change. `bundle.json` and the bundle id are unchanged.

## Parts

1. **This PR**: contracts, registry, selection, report, B1, K1 and K2.
2. K3 (NFC), K4 (inventory, strict percent-decoding, untrustworthy-inventory `not-run`) and K5. The unported count drops accordingly.
3. K6: predecessors through K1–K5, pointer resolution (D2/D3), per-snapshot evidence and pointer lines. The unported count reaches 0, and the predecessor divergence is retired.

## Constitution Check

- I (the spec is the contract): pinned bytes, digest-checked. Selection is outside header selection. **Pass.**
- III (fail closed): a closed gate and an unknown selection refuse. An unported rule is `not-run`, never `pass`. **Pass.**
- V (compatible, tested): an additive Rust API. Existing parity is unchanged, and the `json_path` quoting fix reaches no existing entry. **Pass.**
- Decision boundaries: the agent does not merge, tag or release. **Pass.**

## Project Structure

```text
crates/fair-bioheaders-tools-bundles/data/fhgm/          # registry.json + 3 pinned contract files
crates/fair-bioheaders-tools-bundles/src/lib.rs          # FHGM_REGISTRY, FHGM_FILES, fhgm_file
crates/fair-bioheaders-tools/src/fhgm.rs                 # the lane
crates/fair-bioheaders-tools/src/schema.rs               # raw messages, FHGM ordering, json_path quoting
crates/fair-bioheaders-tools/src/header_report.rs        # header_text, scan_checksum shared (pub(crate))
crates/fair-bioheaders-tools/src/lib.rs                  # module and re-exports
crates/fair-bioheaders-tools/tests/fhgm_parity.rs
crates/fair-bioheaders-tools/tests/fhgm_registry.rs
crates/fair-bioheaders-tools/tests/corpus/fhgm-parity.json
specs/014-w6-fhgm-k-rules/parity/generate_fhgm_parity.py
crates/CHANGELOG.md
```
