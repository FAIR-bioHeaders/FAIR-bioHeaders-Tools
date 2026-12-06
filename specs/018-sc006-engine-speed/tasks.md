# Tasks: engine-mode verify and validate-only speed (SC-006)

## Phase 1: PR 1, Tools

- [x] T001 Profile on small inputs and confirm the root cause (research R1).
- [x] T002 Rust: `Verifier.whole_input` and `header_only()`; `Engine::validate_whole_stream` and `Engine::validate_whole`; `Scan::with_digest`, with Validate scans computing no digest.
- [x] T003 Rust tests (`tests/validate_whole.rs`):
  - validate-whole matches Verify outside the checksum layer, for every input, entry point and split;
  - only body findings are added to header-only Validate;
  - a tampered payload is valid;
  - limits;
  - non-regular and missing paths.
- [x] T004 PyO3: `"validate-whole"` on `stream`, `verify_bytes` and `verify_path`, plus `OPERATIONS`. Python wrapper: `OPERATIONS` and `Engine.validate_whole`.
- [ ] T005 Python binding tests: operation names, entry points, R10 and gzip outcomes, and equality with verify outside the checksum layer.
- [ ] T006 CHANGELOG and binding README.
- [ ] T007 Full local gates: fmt, clippy, workspace tests with the corpora, fault injection, and the binding tests.
- [ ] T008 SC-006 before/after measurement once G1's runs end. Generate the inputs once and delete them afterwards.
- [ ] T009 Draft PR with the numbers and the preserved-behaviour evidence; get CI green.

## Phase 2: PR 2, Tools-Python

- [x] T010 `has_feature("validate_whole")`; `input_header` uses `"validate-whole"` when it is available.
- [x] T011 Test: which operation is used, and outcomes equal to the Python reader's for valid, tampered, late and every gzip control, with and without the feature.
- [ ] T012 CHANGELOG; the suite in both modes; `check_engine_trace.py`.
- [ ] T013 Draft PR, paired with PR 1. Move the pin to PR 1's merge commit once it is on main.
