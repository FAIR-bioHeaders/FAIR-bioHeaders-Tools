---
description: "Dependency-ordered tasks for specs/021, one section per PR"
---

# Tasks: Shared binding layer and host file-safety specification

**Input**: [spec.md](spec.md), [plan.md](plan.md), [research.md](research.md),
[data-model.md](data-model.md), [contracts/](contracts/), [quickstart.md](quickstart.md)

**Prerequisites**: specs/020 P12 (`v1-p12-wasm`, Wasm 0.12), merged to `main` as Tools#389
(`9bb3d5b`). Every `path:line` below is on that `main`.

**Release timing**: all 22 PRs land before the 0.11.0 engine release (P13; FR-056, decision A
of 2026-12-24).

**Tests**: required. The spec's success criteria name test suites (SC-001 to SC-014), so each PR
carries its tests.

**Organization**: one section per PR, in merge order (plan.md "PR breakdown"); PRs are small,
serial and one at a time. Story labels map each task to the spec's user stories: US1 (no Wasm
trap), US2 (same documents and errors in every binding), US3 (file safety), US4 (Windows),
US5 (decided fixes), US6 (bug-hunt reviews). Setup and foundational sections carry no story label.

**Every PR**: fill in the review receipt (reviewer model per plan.md, findings and their
dispositions: US6, FR-055, SC-012); run quickstart steps 1 to 3 (and 4 for a move PR, 5 for a
PyO3 or wrapper PR); add a `crates/CHANGELOG.md` line for any behaviour fix; keep the MSRV
1.85 build, `clippy -D warnings` and `cargo deny` clean (FR-053, SC-013). A move PR that cannot
keep a document's bytes bumps the Wasm interface to 0.13 with the JS and Java hosts and
`specs/017-wasm-core/contracts/wasm-interface.md` in the same PR (FR-052), and lists the changed
lines in its description.

## Format: `[ID] [P?] [Story] Description`

- **[P]**: can run in parallel with other [P] tasks of the same PR (different files)

---

## Phase 1: Setup — PR-01 specs/021 documents

- [X] T001 Open PR-01 with `specs/021-shared-binding-layer/` (spec, plan, research, data model, contracts, quickstart, checklist, tasks); docs-only, so CI runs light

---

## Phase 2: Foundational — PR-02 room oracle (blocks every move PR)

**Purpose**: catch under-counts before any binding moves (research R-01).

- [X] T002 Add the `room-oracle` feature to `crates/fair-bioheaders-tools-wasm/Cargo.toml` (test-only, never in release builds)
- [X] T003 Count live bytes in `Allocator` in `crates/fair-bioheaders-tools-wasm/src/abi.rs` at dlmalloc's real cost (`max(16, round_up(size + 4, 16))`, plus the alignment when over 16; a growing `realloc` counted as old plus new, a shrinking one in place), including the emergency block and the inflater hand-off; count the engine's own rooms, marked through `fair_bioheaders_tools::room_mark` (a test-only `room-oracle` engine feature), as raising the ceiling; open a 0-byte segment at each export call; record each excess when it happens (research R-01)
- [X] T004 Record a segment at every `reserve_room`, `reserve_migrate_room`, `reserve_document_room` and `reserve_fhgm_room` call and the strip-call room of `reserve_strip_call` in `crates/fair-bioheaders-tools-wasm/src/api.rs`, and at `start_room` in `crates/fair-bioheaders-tools-wasm/src/abi.rs` (`what`, reserved bytes, live bytes at start, peak until the next reservation or the end of the export) through `oracle::try_room`, whose recording is behind `cfg(feature = "room-oracle")`
- [X] T005 Add the test exports `fh_test_room_violations`, `fh_test_room_report`, `fh_test_room_probe` and `fh_test_room_crossings` in `crates/fair-bioheaders-tools-wasm/src/abi.rs`; check that the release module built with `-Zlocation-detail=none` is byte-identical to its base's (identical code section; panic line numbers may differ), once, by hand, recorded in the PR
- [X] T006 Extend the release-module check in `.github/workflows/wasm.yml` ("no fault-injection export") to refuse any `fh_test_room_*` export, and build the oracle module beside the fault module; clippy with `room-oracle`, alone and with `fault-injection`; run the Node 24 and Java 21 lanes on the oracle build (each required to run it), and a `room-oracle` job that merges what both saw and runs `ci/room-oracle-check.mjs --require node,java`
- [X] T007 Check the oracle after every case in `crates/fair-bioheaders-tools-wasm/js/test/parity.test.js` and after every step of `sweepFree` in `crates/fair-bioheaders-tools-wasm/js/test/api.test.js` (`FH_WASM_ORACLE_MODULE`)
- [X] T008 [P] Do the same in the Chicory parity test `crates/fair-bioheaders-tools-wasm/java/src/test/java/io/github/fairbioheaders/core/ParityTest.java` and in every memory test of `FhCoreTest.java` (each step of `sweepFree`, and an `@AfterEach` check of every instance a test made with `RoomOracle.sweepCore()`); write what it saw for the stale check
- [X] T009 Write `crates/fair-bioheaders-tools-wasm/tests/data/room-oracle-baseline.json` from the first full run (`{"version":1,"entries":[...],"spent_block":[...]}`, each entry with `trap`, `max_excess`, `cause` and `fix_in`, data-model.md): an unlisted violation, an excess past `max_excess` or a trap under the probe not listed as one fails; a stale entry, or a `"trap": true` entry that never traps, fails the CI check
- [X] T010 Add the P12 review cases (ledger option and entry room; a `metadata_bytes`-long ledger source name over many entries; `\u002c`/`\u005b`/`\u007b`/`\u003a`-escaped options with a migrate stream's later calls; a number whose source text is far longer than its canonical text, such as `1.` and 900,000 zeros, in later calls; and the round-5 edge numbers `9e999`, `8e999`, `9.99e997`, `9e-1000` in later calls, kept as cases although they do not guard round 5's fix, which migrate cannot reach: see T038) as oracle cases in `crates/fair-bioheaders-tools-wasm/js/test/api.test.js`, and record in the PR that each of rounds 1 to 4 reports a violation with its P12 fix reverted locally (SC-003)

**Checkpoint**: the oracle gates CI; the baseline lists what P12's estimates miss, if anything.

---

## Phase 3: Foundational — PR-03 Windows engine lane, non-gating (US4 groundwork)

- [X] T011 Add a `changes-engine` path filter and a `test-windows` job (`windows-2025`, `cargo test -p fair-bioheaders-tools --locked`, pinned corpora, `git config --global core.autocrlf false` and `core.symlinks true` before checkout) to `.github/workflows/rust.yml`, with `continue-on-error: true` and outside `rust-ok`
- [X] T012 Create `specs/021-shared-binding-layer/windows-triage.md` listing each failing test, its cause and the PR that fixes it (research R-13)

---

## Phase 4: User Story 5 (part) — PR-04 the 45,000-key slowdown (D6, F2)

- [X] T013 [US5] Add `crates/fair-bioheaders-tools/tests/long_options.rs`: 45,000 and 90,000 distinct keys through `json::load`, `MigrateOptions::from_json` and the Wasm native projection; the time limits of SC-008 asserted in `--release` only
- [X] T014 [US5] Replace the per-key scan in `Reader::object` (`crates/fair-bioheaders-tools/src/json.rs:343`) with a key index built once an object passes 16 members; keep the message `Duplicate JSON object key: <py_repr>`, the second occurrence and its line; extend `reads_exact_numbers_and_rejects_duplicates`
- [X] T015 [US5] Profile the remaining cost end to end and record each step over 10% in the PR description (FR-044); fix any other quadratic step on that path (member lookup in `crates/fair-bioheaders-tools/src/migrate/mod.rs` options and `migrate/ledger.rs` merge are the next suspects)

---

## Phase 5: User Story 5 (part) — PR-05 `out_of_memory_message()` (D4)

- [X] T016 [US5] Add `MigrateError::out_of_memory_message(&self) -> Option<&str>` in `crates/fair-bioheaders-tools/src/migrate/mod.rs` (the message without the `"out of memory: "` prefix; `None` for other variants), documented, with a unit test in `crates/fair-bioheaders-tools/src/migrate/tests.rs`; add it to the exhaustive "Public items" list of `specs/020-spec-v1-support/contracts/migrate.md` (the `MigrateError` item, line 1305)
- [X] T017 [US5] Use it instead of matching `OutOfMemory { message, .. }` in `crates/fair-bioheaders-tools-wasm/src/api.rs` (`migrate_failure`, line 1763: the only binding that reads the fields today; the C ABI at `crates/fair-bioheaders-tools-capi/src/lib.rs:5690` and PyO3 at `crates/fair-bioheaders-tools-python/src/migrate.rs:123` format the error with `Display` and take the accessor through `binding::failure` in PR-12 and PR-13) (FR-041); note it on Tools#383's follow-up for David

---

## Phase 6: Foundational — PR-06 the `binding` module, unused

**Purpose**: the layer exists and is tested before any binding moves (contracts/binding-layer.md).

- [X] T018 Create `crates/fair-bioheaders-tools/src/binding/mod.rs` (`#[doc(hidden)]`, "not part of the stable API", no PyO3, C or Wasm types: FR-005) and export it from `crates/fair-bioheaders-tools/src/lib.rs`
- [X] T019 [P] Add `Sink`, `count`, `write` and `KeyStyle` in `crates/fair-bioheaders-tools/src/binding/document.rs`; move the `snake_case` to `camelCase` key map from `camel_document` (`crates/fair-bioheaders-tools-capi/src/lib.rs:5662`) into `KeyStyle::Camel`
- [X] T020 [P] Add `Failure` and the mapping table of contracts/binding-layer.md BL-4 in `crates/fair-bioheaders-tools/src/binding/failure.rs`, with the 1 KiB `Cut` writer moved from `crates/fair-bioheaders-tools-wasm/src/api.rs:1822-1842` (`VerifyError` and `CombineError` are mapped by the PRs that move their bindings)
- [X] T021 [P] Add `RoomPlan` and `read_json(len, node_limit)` in `crates/fair-bioheaders-tools/src/binding/room.rs`, with per-node and per-byte constants derived from `size_of` on `wasm32` (research R-04) and unit tests that a text of N bytes never plans fewer than the (N+1)/2 values it can hold, plus one, up to the limit
- [X] T022 [P] Add `options::engine`, `options::migrate`, `options::migrate_part` and `options::ledger_entry` in `crates/fair-bioheaders-tools/src/binding/options.rs`, reading with the engine's JSON reader and limits (BL-2)
- [X] T023 Add a test that walks a sample of every document through `count` and `write` and checks the counted length equals the written length, in `crates/fair-bioheaders-tools/src/binding/tests.rs`. (PR-06 samples the M9, M9.2, report and ledger documents through a walker over their trees; each document's own walker adds its sample in the PR that writes it)

---

## Phase 7: User Story 2 (part) — PR-07 cross-binding table

- [X] T024 [US2] Write `crates/fair-bioheaders-tools/tests/data/binding/cases.json`: options documents (valid, each usage error of M6.5, duplicate keys, over `metadata_bytes`, deep nesting, pointers and labels with quotes and control characters) and expected code, reason, pointer and quoted text (FR-003, FR-006)
- [X] T025 [P] [US2] Run it through the C ABI in `crates/fair-bioheaders-tools-capi/tests/binding_table.rs`
- [X] T026 [P] [US2] Run it through PyO3 in `crates/fair-bioheaders-tools-python/tests/test_binding_table.py`
- [X] T027 [P] [US2] Run it through the Wasm native projection in `crates/fair-bioheaders-tools-wasm/tests/binding_table.rs`, and add its options cases to the parity case generation in `crates/fair-bioheaders-tools-wasm/tests/parity_cases.rs` (raising the `CASES` pin at line 4367) so the Node and Java parity replay compares them with native
- [X] T028 [US2] Record the differences found today in `crates/fair-bioheaders-tools/tests/data/binding/known-differences.json` (may only shrink; empty at phase close)

---

## Phase 8: User Story 1 + 2 — PR-08 Wasm `migrate` onto the layer (bug hunt)

- [X] T088 [US1] First in PR-08: guard every result-returning export on entry in `crates/fair-bioheaders-tools-wasm/src/abi.rs`: when the emergency block is spent and cannot be taken back (`emergency_block_held`), return `FH_E_RANGE` through a result that needs no allocation (a reserved static result handle: `emit` inserts into a `BTreeMap`, which allocates), and leave streams and handles usable. A call that works in that state today keeps working: `fh_seqcol_stream_finish` returns its result there (the test requires it), so its check stays where it is, not on entry. (Amended in PR-11: every call, this one included, is now refused on entry when its first room cannot be had, and works once memory is free.) PR-02 found that 37 of the 38 exports trap in that state (the baseline's `spent_block` list; Tools#320 guarded only some calls): empty the list, set `trap` to false on the baseline's `fh_migrate_stream_hash` and `fh_vital_stats_stream_feed` entries (they trap only in that state; delete them if no excess remains), and add the same case to `FhCoreTest.java`
- [X] T029 [US1] Replace `migrate_options`, `options_room`, `later_options_room`, `json_cost`, `delimiters`, `json_room` and `JSON_*` constants in `crates/fair-bioheaders-tools-wasm/src/api.rs` with `binding::options::migrate` and `binding::room` plans. This fixes the pointer of many short tokens that outgrows its room today (research R-04 outcome): add it (`/` 200,000 times and `/a` 500,000 times, as an operation's and an edit's path) to the module's room tests, checking that a full memory gives `FH_E_RANGE` and not a trap
- [X] T030 [US1] Replace `ledger_entry` and the room of `ledger_merge` in `crates/fair-bioheaders-tools-wasm/src/api.rs` with `binding::options::ledger_entry` and plans that count the source name once per copy (FR-015). A `ledger_entry` whose `file` is `NaN` or `Infinity` is now `bad-options`, not null: add the case
- [X] T031 [US2] Add walkers for the M9 document, the M9.2 error document and the ledger-merge result in `crates/fair-bioheaders-tools/src/migrate/document.rs` (they read the migration's private fields; `binding::document` re-exports them); replace `migration_tree`, `migration_document` and `migrate_failure`'s sizing with `binding::document::write` and `binding::failure`
- [X] T032 [US1] Delete the oracle baseline entries for migrate exports in `crates/fair-bioheaders-tools-wasm/tests/data/room-oracle-baseline.json`, among them the real miss PR-02 found in `fh_migrate_stream_hash` (its error message allocated infallibly once an earlier call has spent the emergency block): every migrate export reserves a room, its error document included, before it allocates
- [X] T033 [US6] Bug-hunt review of the Wasm migrate paths against the engine; prove byte identity with quickstart step 4 and record both digests in the receipt

---

## Phase 9: User Story 2 (constitution III) — PR-09 Wasm engine options (F3)

- [X] T034 [US2] Replace `serde_json::from_slice` in `engine_new` (`crates/fair-bioheaders-tools-wasm/src/api.rs:236`) with `binding::options::engine`, its read room planned first; duplicate keys `FH_E_INVALID_ARGUMENT`; delete the `fh_engine_new` oracle baseline entry (a real miss, F3)
- [X] T035 [P] [US2] Add duplicate-key and oversize engine-options tests to `crates/fair-bioheaders-tools-wasm/js/test/api.test.js` and `crates/fair-bioheaders-tools-wasm/java/src/test/java/io/github/fairbioheaders/core/FhCoreTest.java`; note the change in `crates/CHANGELOG.md` and `crates/fair-bioheaders-tools-wasm/js/index.d.ts` docs

---

## Phase 10: User Story 1 + 2 — PR-10 Wasm report family onto the layer, combine's expanded zeros (bug hunt)

- [X] T036 [US1] Add walkers for the engine report, the header report and the combine/strip/convert written and rejection documents in `crates/fair-bioheaders-tools/src/binding/results.rs` (planned for `document.rs`)
- [X] T037 [US1] Replace `report_document`, `report_tree`, `diagnostic_tree`, `written_error` and the convert document's tree sizing in `crates/fair-bioheaders-tools-wasm/src/api.rs` with `binding::document::write` (`report_tree` and `diagnostic_tree` stay until T041: the parent-link document is their last user)
- [X] T038 [US1] Count expanded zeros in combine's room with `Number::canonical_zeros` instead of `Number::expanded_digits` (`crates/fair-bioheaders-tools/src/combine.rs:615` in `record_size`, `combine.rs:643` in `count_nodes`; `value.rs:772-806`; F14, FR-018, research R-16); compare the text estimate test at `combine.rs:3683-3687` with `canonical_zeros` and add the round-5 edge numbers (`9e999`, `8e999`, `-9.9e998`, `9e998`, `-8e999`, `9.99e997`, `9e-1000`, `-9e-999`); re-measure combine's reservation sweeps and update their pinned edges, listing old and new edges in the PR description; CHANGELOG line for F14 (SC-014); add the round-5 oracle case for combine (the edge numbers in a combine's records, in `crates/fair-bioheaders-tools-wasm/js/test/api.test.js` beside T010's cases) and record in the PR that it reports a violation with the round-5 rule reverted locally (`canonical_zeros` back to the pre-a786d8b digit estimate) (SC-003)
- [X] T039 [US6] Bug-hunt review; quickstart step 4 diff empty; delete the matching baseline entries, among them the real miss PR-02 found in `fh_gff3_header_report` (report and document built with no room reserved); every report-family export reserves a room, its error document included, before it allocates

---

## Phase 11: User Story 1 + 2 — PR-11 remaining Wasm documents (bug hunt)

- [X] T040 [US1] Add walkers for the parent-link, FHGM, SeqCol and vital-stats documents in `crates/fair-bioheaders-tools/src/binding/computed.rs`
- [X] T041 [US1] Replace `parentlinks_document`'s piece estimate, `largest_piece`, `reference_tree`, `value_tree`, `TREE_NODE`, `lines_room`, `reserve_fhgm_room`, the SeqCol and vital-stats document sizing, and every remaining per-export room constant (`STRIP_STREAM_ROOM` and `reserve_strip_call`, lines 704-708; `ERROR_FIXED_ROOM`, line 1846; `JSON_FIXED`, line 2030; `DOCUMENT_FIXED`, line 2619) in `crates/fair-bioheaders-tools-wasm/src/api.rs`, each replaced by a `binding::room` plan (SC-005)
- [X] T042 [US1] Empty `crates/fair-bioheaders-tools-wasm/tests/data/room-oracle-baseline.json` (no entries at all, fallible ones included: each removed by fixing the allocation or by a room that covers the buffer; among them the real miss PR-02 found in `fh_vital_stats_stream_feed`, its error message allocated infallibly once an earlier call has spent the emergency block) and assert in the Node harness that it is empty from now on (SC-002, SC-005)
- [X] T043 [US6] Bug-hunt review; quickstart step 4 diff empty

**Checkpoint**: US1 is complete: no Wasm estimator remains; the oracle gates with an empty baseline.

---

## Phase 12: User Story 2 — PR-12 C ABI onto the layer (bug hunt)

- [X] T044 [US2] Replace `migrate_failure`, `migrate_bad_options`, `migrate_options`, `migrated_result`'s document and `camel_document` in `crates/fair-bioheaders-tools-capi/src/lib.rs` with `binding::options`, `binding::failure` and `binding::document::write(.., KeyStyle::Camel)`
- [X] T045 [US2] Move the in-scope C ABI documents (report, header report, combine/strip/convert, parent links, FHGM, SeqCol, vital stats) onto the same walkers, with size limits checked by `binding::document::count` before writing (FR-017) (As done: the C ABI has JSON only for reports, parent links, a parent's metadata, the applied limits and migrate; the rest are typed accessors. It has no size limit of its own on a document, so `count` is used by the writer only.)
- [X] T046 [US2] Confirm `fhcore.h` is unchanged (the `header` job) and ABI stays 0.8; shrink `known-differences.json` (No declaration changes; two comments do, where they said what memory running out does. `capi` was already empty in `known-differences.json`.)
- [X] T047 [US6] Bug-hunt review of the C ABI's error and memory paths

---

## Phase 13: User Story 2 — PR-13 PyO3 onto the layer (bug hunt)

- [X] T048 [US2] Implement a `PyBuilder` sink in `crates/fair-bioheaders-tools-python/src/migrate.rs` and replace `json_to_py` over `serde_json::Value` (`migrate.rs:46`) for in-scope documents; where PyO3 applies a document size limit, check it with `binding::document::count` (FR-017) (As done: also the diagnostic, vital stats, header report and FHGM results. Reports, parent links, provenance and SeqCol keep their builders: the first three were released with tuples where the documents have objects, and SeqCol frees each array as it converts it. PyO3 has no document size limit.)
- [X] T049 [US2] Route `options`, `options_part`, `migrate_err` and `ledger_merge` in `crates/fair-bioheaders-tools-python/src/migrate.rs` and the matching paths in `crates/fair-bioheaders-tools-python/src/lib.rs` through `binding::options` and `binding::failure`
- [X] T050 [US2] Empty `crates/fair-bioheaders-tools/tests/data/binding/known-differences.json` (SC-006)
- [X] T051 [US6] Bug-hunt review of the PyO3 paths

**Checkpoint**: US2 is complete.

---

## Phase 14: User Story 3 — PR-14 contract, case set, Rust runner

- [X] T052 [US3] Copy `specs/021-shared-binding-layer/contracts/host-file-safety.md` rules into the case set `crates/fair-bioheaders-tools/tests/data/file-safety/cases.json` (≥ 40 cases covering FR-027, each with its `rule`; tagged per data-model.md, including `unicode-version-sensitive` cases for F9)
- [X] T053 [P] [US3] Validate the case file against `specs/021-shared-binding-layer/contracts/file-safety-cases.schema.json` in `crates/fair-bioheaders-tools/tests/file_safety.rs` (schema checked with the engine's own `jsonschema`)
- [X] T054 [US3] Implement the Rust runner in `crates/fair-bioheaders-tools/tests/file_safety.rs` over `check_paths`, `AtomicOutput`, `migrate_path` and strip and combine path outputs for every case without the `race` tag, and run the `race` cases in the in-crate `#[cfg(test)]` module `crates/fair-bioheaders-tools/src/migrate/file_tests.rs` through the existing `tests_hook` (`crates/fair-bioheaders-tools/src/migrate/file.rs:1789`), extended with the three FS-7 hooks (research R-09); each binary asserts that it ran every applicable case of its half (split by the `race` tag alone; the after-check and before-commit hooks are new, `tests_hook` has only the between-passes one)
- [X] T055 [US3] List the engine's current failures (expected F11, F13, F1 for strip/combine, F7) in `crates/fair-bioheaders-tools/tests/data/file-safety/expected-fail.json` (may only shrink)

---

## Phase 15: User Story 3 — PR-15 engine `replace-only` fixes (F11, F13)

- [X] T056 [US3] `stat` the input before opening it and refuse a non-regular input as `bad-options` in `crates/fair-bioheaders-tools/src/migrate/file.rs` (line 1666; F11), with a FIFO test that would block today
- [X] T057 [US3] Cut NAME to 64 characters and 128 bytes and cap attempts at 16 in `AtomicOutput::create_unguarded` (`crates/fair-bioheaders-tools/src/migrate/paths.rs:411-415`; F13), with a 250-byte target name test; state the cut in `specs/020-spec-v1-support/contracts/migrate.md` `AtomicOutput` (line 1258)
- [X] T057a [US3] Refuse a descriptor path as a written role in `check_paths` whatever it names (F15), and refuse a commit after a failed write in `AtomicOutput` (F17), each with a test
- [X] T058 [US3] Shrink `expected-fail.json`; CHANGELOG lines for F11, F13, F15 and F17

---

## Phase 16: User Story 3 — PR-16 one engine writer, two profiles (bug hunt)

- [X] T059 [US3] Move `crates/fair-bioheaders-tools/src/migrate/paths.rs` to `crates/fair-bioheaders-tools/src/fsafe.rs` with `Profile::{ReplaceOnly, ReplaceOrInPlace}`, keeping the `migrate` re-exports
- [X] T060 [US3] Route strip (`crates/fair-bioheaders-tools/src/strip.rs:1160-1197`) and combine (`crates/fair-bioheaders-tools/src/combine.rs:1833-1862`) through `fsafe` with `ReplaceOrInPlace`; delete `temporary_beside` (`strip.rs:1334`)
- [X] T061 [US3] Mask copied mode bits with `0o777` and never copy the Windows read-only attribute to the temporary file (F1 engine: `strip.rs:1178`, `combine.rs:1853`); temporary names `.NAME.fhstrip-XXXXXX` from `[a-z0-9]`, NAME cut to 64 characters and 128 bytes, at most 16 attempts (F7, FS-5)
- [X] T061a [US3] Resolve strip and combine's output links as `check_paths` does, up to 40 in a row (F16)
- [X] T062 [US3] Empty `expected-fail.json` for Unix; CHANGELOG line for F1 (strip, combine)
- [X] T063 [US6] Bug-hunt review against released strip/combine behaviour (FR-029): the existing `tests/combine.rs`, strip tests and the case set must pass unchanged

---

## Phase 17: User Story 4 — PR-17 Windows identity and gating (D1, D2, D3)

- [X] T064 [US4] Add `same-file = "1"` under `[target.'cfg(windows)'.dependencies]` in `crates/fair-bioheaders-tools/Cargo.toml`; update `Cargo.lock` and `crates/fair-bioheaders-tools-wasm/Cargo.lock` (`tests/lockfile.rs` must agree)
- [X] T065 [US4] Use `same_file::Handle` for Windows identity in `fsafe.rs` (`check_paths`, the opened-input recheck that `opened_identity` skips today) and in strip and combine's `same_file` (`strip.rs:1306-1331`; F4, F10)
- [X] T066 [P] [US4] Add `cfg(windows)` tests in `crates/fair-bioheaders-tools/src/fsafe.rs` tests: hard links refused, opened-input recheck, read-only target kept, case-variant new names, unpaired-surrogate name kept (FR-033)
- [X] T067 [P] [US4] Confirm `cargo deny check` passes (MIT and Apache-2.0 are already allowed in `deny.toml`; edit only if it fails); record the supplemental `cargo-vet` lane's output for the three crates in the PR (the lane is non-gating, with no `supply-chain/` store); list `same-file`, `winapi-util` and `windows-sys` in `crates/fair-bioheaders-tools-python/THIRD-PARTY-LICENSES.yaml` and the C ABI notices for Windows artifacts only; confirm `cargo tree --target x86_64-unknown-linux-gnu` has none of them (FR-031)
- [X] T068 [P] [US4] Rewrite the Windows identity text in `specs/020-spec-v1-support/contracts/migrate.md` (lines 1209-1215, 1241, 1409, 1734) to the D1 rule and mark the gap closed in the T054a item 8 notes of `specs/020-spec-v1-support/tasks.md` (lines 307-313, 365-368) (D2, SC-011)
- [X] T069 [US4] Fix the remaining items of `specs/021-shared-binding-layer/windows-triage.md` (or file them, per plan risk 3); make `test-windows` gating in `rust-ok` in `.github/workflows/rust.yml` (SC-010)

**Checkpoint**: US4 is complete for the engine.

---

## Phase 18: User Story 3 — PR-18 JS host on the case set (bug hunt)

- [X] T070 [US3] Add the Node runner `crates/fair-bioheaders-tools-wasm/js/test/file-safety.test.mjs` reading `crates/fair-bioheaders-tools/tests/data/file-safety/cases.json`, with `beforeOpen`/`betweenPasses`/`beforeCommit` test hooks; the `unicode-version-sensitive` cases record Node's outcome (F9)
- [X] T071 [US3] Compare missing-parent paths as written, never `path.resolve` (`crates/fair-bioheaders-tools-wasm/js/index.js:2000, 2007`; F6); temporary suffix from `[a-z0-9]`, 16 attempts, NAME cut to 64 characters and 128 bytes (`index.js:2149-2159`; F7, FS-5)
- [X] T072 [US3] Report an input replaced between check and open as `same-file` (`crates/fair-bioheaders-tools-wasm/js/index.js:1367-1369`; F12, FS-7)
- [X] T073 [US3] Accept `string | Buffer | URL` paths in `checkPaths`, `AtomicOutput.create` and `migrateFile`; fold only valid UTF-8 names; update `crates/fair-bioheaders-tools-wasm/js/index.d.ts` (Q5, FR-028)
- [X] T074 [US6] Bug-hunt review of `js/index.js` file paths against the contract

---

## Phase 19: User Story 3 — PR-19 Java host on the case set (bug hunt)

- [ ] T075 [US3] Add `crates/fair-bioheaders-tools-wasm/java/src/test/java/io/github/fairbioheaders/core/FileSafetyTest.java` reading the same case file, with the same three hooks; the `unicode-version-sensitive` cases record the JDK's outcome (F9)
- [ ] T076 [US3] Compare missing-parent paths as written, never `normalize()` (`crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhMigratePaths.java:123, 130`; F6); suffix from `[a-z0-9]`, 16 attempts, NAME cut to 64 characters and 128 bytes in `FhAtomicOutput.java:71-82` (F7, FS-5)
- [ ] T077 [US3] When `fileKey` is null (Windows), check at commit that the output is not the opened input with `Files.isSameFile` in `Input.notTheOutput` (`crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhEngine.java:655`; F5); report a replaced input as `same-file` (`FhEngine.java:694-702`; F12); compare a new path's parent by `Files.isSameFile`, not `toRealPath`, when there is no file key (`FhMigratePaths.java:100`; FS-10)
- [ ] T078 [US3] Refuse a name whose `toString()` does not round-trip before `fold` (`crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhMigratePaths.java:103`) as `bad-options` (Q5)
- [ ] T079 [US6] Bug-hunt review of the Java file paths against the contract

---

## Phase 20: User Story 3 + 5 — PR-20 Python wrapper on the case set (bug hunt)

- [ ] T080 [US3] Add `crates/fair-bioheaders-tools-python/tests/test_file_safety.py` running the `replace-or-in-place` cases through the wrapper
- [ ] T081 [US3] Mask with `0o777` instead of `stat.S_IMODE` (`crates/fair-bioheaders-tools-python/python/fair_bioheaders_tools/__init__.py:963`; F1) and name the temporary file `.NAME.fhstrip-XXXXXX` (F7)
- [ ] T082 [US5] Make `_descriptor_number` (`__init__.py:885-898`) agree with the engine: `None` past `u32::MAX`, for empty or non-ASCII digits, and for `bytes` paths without raising (D5, F8); add the ≥ 20-path table test of SC-009
- [ ] T083 [US6] Bug-hunt review of the wrapper's file paths

---

## Phase 21: User Story 4 — PR-21 Windows host lane (Q2)

- [ ] T084 [US4] Add `file-safety-windows` to `.github/workflows/wasm.yml` (`windows-2025`; Node runner and `FileSafetyTest` only), filtered on the hosts' file code, the case file and the runners, and gating in `wasm-ok` (FR-035)

---

## Phase 22: Polish — PR-22 phase close

- [ ] T085 Verify every success criterion SC-001 to SC-014 and attach the receipts (oracle report, quickstart step 4 digests, timing of SC-008, Windows runs) to the PR
- [ ] T086 [P] Cross-link `specs/021-shared-binding-layer/contracts/host-file-safety.md` from `specs/020-spec-v1-support/contracts/migrate.md` M13.1 and `specs/017-wasm-core/contracts/wasm-interface.md`
- [ ] T087 [P] Consolidate the CHANGELOG entries (F1, F3, F11, F13, F14, D5) in `crates/CHANGELOG.md` and set `spec.md` status to "Implemented"

---

## Dependencies and order

- P12 merged → PR-01 → PR-02 (oracle) → every later PR. Strictly serial: one PR open at a time.
- PR-06 (layer) blocks PR-07 to PR-13. PR-08 to PR-11 (Wasm) come before PR-12 (C ABI) and PR-13
  (PyO3) so the oracle proves the layer's sizing before the native bindings rely on it.
- PR-14 (cases) blocks PR-15 to PR-21. PR-16 (engine writers) blocks PR-17 (Windows identity in
  the unified module). PR-17 blocks the host PRs, whose Windows cases need the engine's reference.
- PR-03's triage feeds PR-17.
- Story completion: US1 at PR-11; US2 at PR-13; US3 at PR-20; US4 at PR-21; US5 across PR-04,
  PR-05, PR-20; US6 in every move PR.

## Parallel opportunities

Within a PR only (tasks marked [P]); PRs themselves are serial by the maintainers' rule. Examples:
T025 to T027 (three runners of one table); T066 to T068 (tests, supply chain, contract text).

## Implementation strategy

US1 (PR-02 to PR-11) comes first: from PR-11 on, no Wasm export can trap for memory, proven by
the oracle. US2 (PR-12, PR-13) then removes the native duplicates. US3 and US4 follow. None of
these milestones is a release point: the whole phase lands before P13 (FR-056; Adam's decision A,
2026-12-24). Stopping after PR-13 is possible only if the maintainers first amend FR-056 (plan
risk 1).
