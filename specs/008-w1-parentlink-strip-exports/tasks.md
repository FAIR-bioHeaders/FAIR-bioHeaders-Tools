# Tasks: W1 parent-link and strip exports

**Input**: `specs/008-w1-parentlink-strip-exports/` (spec, plan, research, data-model, contracts)

**Tests**: required (regression vectors, ABI tests, PyO3 tests, parity).

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup

- [x] T001 Check claims on #214/#205/#207, open PRs and branches; post the claim on #214 (7289991536).
- [x] T002 Spec Kit artifacts in `specs/008-w1-parentlink-strip-exports/`.

## Phase 2: US1, parent-link engine corrections (slice A, PR 1)

- [x] T003 [US1] `engine.rs`: append `LimitKind::ParentLinkParents` and `ParentLinkLabelBytes` (default 4096) to `ALL`.
- [x] T004 [US1] `parentlink.rs`: `ParentInput.container`, `ParentLinkOptions.target_container`; limit checks giving `InvalidArgument` before any read.
- [x] T005 [US1] `parentlink.rs`: P2 (digest required to be compared; `NoReadableParentOfType` when same-type parents lack digests).
- [x] T006 [US1] `parentlink.rs`: P3 `ComparedNoMatch`, with precedence RecordedMatch > ComparedNoMatch > NotRecorded.
- [x] T007 [US1] `parentlink.rs`: index identity in verdicts; `ParentRow { label, disposition, report }`; `diagnostic_parents`.
- [x] T008 [US1] `parentlink.rs`: `escape_label` for message text; unit tests for controls, DEL, C1 and bidi.
- [x] T009 [US1] `tests/fht_lane.rs`: adapt to the new shape; add P2/P3 and duplicate-label vectors, limits, container and escaping tests, with the reference derivation cited.
- [x] T010 [US1] `crates/CHANGELOG.md` Unreleased; lib.rs re-exports; docs.

## Phase 3: US2, strip export (slice B, PR 2)

- [ ] T011 [US2] `ABI_VERSION` 0.2; cbindgen header text; README ABI line.
- [ ] T012 [US2] capi: `fh_strip` handle, `fh_engine_strip_bytes`, `fh_engine_strip_file`, accessors, free; regenerate `fhcore.h`.
- [ ] T013 [US2] capi tests `tests/strip_abi.rs`: NULL and zero-length, metadata container, rejection diagnostic, gzip, file variant (including a late rejection's written bytes), manifest parity.
- [ ] T014 [US2] PyO3 `NativeEngine.strip_bytes`/`strip_path`/`strip_stream`, plus the `Engine.strip` shim and `StripResult`.
- [ ] T015 [US2] pytest `tests/test_strip.py`, including manifest parity.
- [ ] T016 [US2] CHANGELOG; PyO3 README/API docs.

## Phase 4: US3, parent-link export (slice C, PR 3)

- [ ] T017 [US3] capi: `fh_parent_set` builder, `fh_engine_verify_parent_links`, `fh_parentlinks_*` and the constants; `FH_DIAG_PARENT_INDEX` in `fh_diag_int`; regenerate `fhcore.h`.
- [ ] T018 [US3] capi tests `tests/parentlink_abi.rs`: NULL/zero-length, invalid UTF-8, limits (and raising them), gzip parent, lifetimes after builder free, parity with the Rust API on the C3 vectors.
- [ ] T019 [US3] PyO3 `verify_parent_links` (buffer borrowing, detached), shim dataclasses.
- [ ] T020 [US3] pytest `tests/test_parentlinks.py`: parity with the C-FHT C3 vectors, limits, escaping, duplicate labels.
- [ ] T021 [US3] CHANGELOG; docs.

## Phase 5: US4, Tools-Python routing (slice D, draft PR 4; after B and C merge)

- [ ] T022 [US4] `_engine.py`: `REQUIRED_ABI` 0.2; `strip` and `verify_links` adapters with replay-on-failure; engine pin to the Tools `main` merge commit.
- [ ] T023 [US4] `cli.py` routing under engine mode; the genomeReference and `/fhr.json` cases stay on Python.
- [ ] T024 [US4] Both-modes suite, with an empty divergence trace.

## Phase 6: Polish

- [ ] T025 Per PR: local fmt/clippy/tests; `cargo clean`; push; CI green; receipt block; request an independent review from a different model.

## Dependencies

A (T003–T010) → C. B (T011–T016) → C. B and C merged → D.
