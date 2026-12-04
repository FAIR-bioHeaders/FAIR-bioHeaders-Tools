# Tasks: W6 exports (ABI 0.5) and Tools-Python routing

**Input**: `specs/015-w6-abi-exports/` (spec, plan, research)

## Phase 1: Setup

- [x] T001 Claim on #214 (7398622332).
- [x] T002 Post the export shape on #214 (7398729540).

## Phase 2: PR 1, Tools ABI 0.5 (US1–US3)

- [x] T003 `FhgmReport::divergences`, with its detectors (research R3). `fhgm_parity.rs` checks that every pinned divergence is marked and counts the exact entries the conservative marks also catch (56).
- [x] T004 `Engine::read_document_value`. `ABI_VERSION` (0, 5).
- [x] T005 C ABI: `fh_seqcol_*`, `fh_genome_reference_*` and `fh_fhgm_*`. Header regenerated, README.
- [x] T006 `tests/w6_abi.rs`: Rust and C projections are equal for every entry of the three manifests, plus argument, NULL and handle cases.
- [x] T007 PyO3 and shim: `Engine.seqcol`, `Engine.genome_reference_result`, `Engine.fhgm_check_models` and their result classes. `tests/test_w6.py` is exhaustive over the manifests.
- [x] T008 Raise the old ABI assertions to 0.5, set `TOOLKIT_ABI_TRANSITION: '0.5'`, CHANGELOG. Then fmt, clippy, tests, the PR, green CI and a report.

## Phase 3: PR 2, Tools-Python (US4)

- [ ] T009 `REQUIRED_ABI` 0.5 and `engine-pin.json` at PR 1's merge.
- [ ] T010 verify-links D-08 through the engine (drops the `d08` fallback). Fallbacks: `python-raises`, `engine-limit` and `unrepresentable`.
- [ ] T011 `fhgm.check_models` through the engine. Fallbacks: `argument-type`, `python-raises`, `engine-limit`, `inexact-message`, `divergence` and `bundle-mismatch`.
- [ ] T012 Both-backend tests, docs, CHANGELOG. Then the PR, green CI and a report.

## Phase 4: PR 3, Tools follow-up

- [ ] T013 `TOOLKIT_COMMIT` at PR 2's merge, `TOOLKIT_ABI_TRANSITION: ''`.
