# Tasks: W2 slice D

**Input**: `specs/010-w2-abi-exports/` (spec, plan, research, data-model, contracts)

## Phase 1: Setup

- [x] T001 Claim on #214 (7319538624); Spec Kit artifacts; export shape proposed on #214 (7319706508).

## Phase 2: PR 1, Tools ABI 0.3 (US1–US3)

- [x] T002 [US3] `combine.rs`: pass 1 adds a keyed digest and length; pass 2 drops the SHA stream and compares them; the input-changed unit test unchanged and passing. Timing recorded (4.8 → 3.2 s, 860 MB).
- [x] T003 [US1] `Engine::read_metadata_path`, `Engine::combine_path_writer`.
- [x] T004 [US1] `ABI_VERSION` 0.3; cbindgen header text and exports; README.
- [x] T005 [US1] capi: `fh_written`, `fh_stats`, `fh_engine_combine_bytes`, `fh_engine_combine_file`, `fh_engine_convert_bytes`, `fh_engine_vital_stats_bytes`, `fh_engine_vital_stats_file` and accessors; regenerate `fhcore.h`; C smoke test.
- [x] T006 [US1] `tests/writers_abi.rs`: manifest parity (Rust == C, bytes and file forms), the projection file, arguments and handles, file safety, every form pair.
- [x] T007 [US2] PyO3 methods and the `Engine.combine`/`convert`/`vital_stats` shim; `tests/test_writers.py` against the projection file in every form.
- [x] T008 `engine-python.yml`: `TOOLKIT_ABI_TRANSITION: '0.3'`; CHANGELOG.
- [ ] T009 PR, CI green, report.

## Phase 3: PR 2, Tools-Python routing (US4)

- [ ] T010 `REQUIRED_ABI` 0.3; `.github/engine-pin.json` to PR 1's Tools main merge commit.
- [ ] T011 `_engine.combine`/`convert`/`vital_stats` hooks with replay and `FALLBACK_REASONS` additions.
- [ ] T012 `cli.py` routing: combine (regular-file sequence; plain path or stdout output), convert (JSON/YAML/FASTA/GFA/GFF3), `metadata --stats-from` (regular file).
- [ ] T013 Both-backend test module: every case run twice, stdout/stderr/exit/files compared; trace assertions.
- [ ] T014 PR, CI green, report.

## Phase 4: PR 3, Tools follow-up

- [ ] T015 `TOOLKIT_COMMIT` to PR 2's merge commit, `TOOLKIT_ABI_TRANSITION: ''`; PR, CI green.
