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
- [x] T005 Python binding tests: operation names, entry points, R10 and gzip outcomes, and equality with verify outside the checksum layer.
- [x] T006 CHANGELOG and binding README.
- [x] T007 Full local gates: fmt, clippy, workspace tests with the corpora, fault injection, and the binding tests.
- [x] T008 SC-006 before/after measurement once G1's runs end. Generate the inputs once and delete them afterwards.
- [x] T009 Draft PR with the numbers and the preserved-behaviour evidence; get CI green.

- [x] T014 Review fixes (#293 review F1, F3, F5–F7):
  - F1: `Engine::validate_whole_reader` and `Engine::validate_whole_path`; the binding reads a validate-whole path as Verify does (FIFO, `/dev/stdin`, directory error); tests for a directory, a missing path, `/dev/null` and a FIFO;
  - F3: odd chunk sizes (1, 7, 63, 4093, 65537) for every input, large ones included, and Progress compared with a Verify stream fed the same chunks (first Complete at the same chunk);
  - F5: `evidence/provenance.json`, `evidence/sha2-ab/`, measured noise, the compressibility caveat;
  - F6/F7: the report's shape documented; README, `Stream.feed` and `validate_whole` docs; the wrapper's file-object loop stops at a validate-whole failure.

## Phase 2: PR 2, Tools-Python

- [x] T010 `has_feature("validate_whole")`; `input_header` uses `"validate-whole"` when it is available.
- [x] T011 Test: which operation is used, and outcomes equal to the Python reader's for valid, tampered, late and every gzip control, with and without the feature.
- [x] T012 CHANGELOG; the suite in both modes; `check_engine_trace.py`.
- [ ] T013 Draft PR, paired with PR 1. Move the pin to PR 1's merge commit once it is on main.
