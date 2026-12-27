# Implementation Plan: Shared binding layer and host file-safety specification

**Branch**: `021-shared-binding-layer` | **Date**: 2026-12-23 | **Spec**: [spec.md](spec.md) |
**Research**: [research.md](research.md) | **Data model**: [data-model.md](data-model.md) |
**Contracts**: [binding-layer.md](contracts/binding-layer.md),
[host-file-safety.md](contracts/host-file-safety.md),
[file-safety-cases.schema.json](contracts/file-safety-cases.schema.json) |
**Quickstart**: [quickstart.md](quickstart.md)

**Base**: `main` at `9bb3d5b`, after specs/020 P12 (`v1-p12-wasm`, Wasm interface 0.12) merged as
Tools#389. Every code reference in this plan is `path:line` on that `main`; short engine names
(`strip.rs`, `combine.rs`, `json.rs`, `value.rs`) are under `crates/fair-bioheaders-tools/src/`, and
`__init__.py` is `crates/fair-bioheaders-tools-python/python/fair_bioheaders_tools/__init__.py`.
P12 fixed the JS host's `0o7777` mode copy in review round 4 (F1 for
`crates/fair-bioheaders-tools-wasm/js/index.js:2144`); this phase covers F1 for strip, combine and
the Python wrapper.

**Release timing**: the whole phase, PR-01 to PR-22, lands before the 0.11.0 engine release
(P13). Adam chose this on 2026-12-24 (decision A, over releasing part-way); FR-056 stands as
written.

## Summary

Move options reading, document writing, error mapping and memory sizing out of the three bindings
into one engine module, `fair_bioheaders_tools::binding` (research R-02). Documents are walked once
into sinks: a counting pass sizes the exact buffer, a text pass writes it in `snake_case` or
`camelCase`, and PyO3 builds Python objects from the same walk (R-03). Readers reserve room bounded
per byte (R-04); stream later calls are sized from parsed values. A room oracle inside the Wasm
allocator, landed first with a shrinking baseline, proves every reservation against the real
peak, counting the engine's own rooms and probing each allocation past the proven room to tell
a trap from `FH_E_RANGE` (R-01); the baseline has no entries at all by PR-11. In parallel in scope (serially in time), one written file-safety contract with a
shared JSON case set binds the engine, JS, Java and the Python wrapper (R-09, R-11), the engine
gets Windows file identity through the `same-file` crate and a Windows CI lane (R-07, R-08), and
the decided fixes and every finding F1 to F14 land as tasks.

## Technical Context

**Language/Version**: Rust 2024 edition, MSRV 1.85 (workspace `rust-version`), toolchain pinned
by `rust-toolchain.toml`; JavaScript (Node, `crates/fair-bioheaders-tools-wasm/js`); Java 17+
(Chicory, `crates/fair-bioheaders-tools-wasm/java`); Python 3.9+ (PyO3 wheel and wrapper).

**Primary Dependencies**: existing engine stack (`serde_json` with `arbitrary_precision` and
`preserve_order`, `jsonschema` 0.65, `regress` 0.10.4, `unicode-normalization`); new
`same-file` 1.x, `cfg(windows)` only (D1).

**Storage**: files only (the case set, the oracle baseline).

**Testing**: `cargo test` (engine, C ABI, Wasm native projection and parity case generation);
`node --test` (parity replay, eleven memory-sweep parts, new file-safety runner); `mvn verify`
(Chicory parity, migrate atomic tests, new file-safety runner); `pytest` (PyO3 and wrapper).

**Target Platform**: Linux x86_64 and arm64, macOS, Windows (engine, wheels, new lanes), Alpine
musl, `wasm32-wasip1` under Node and Chicory.

**Project Type**: library engine with a C ABI, a Python extension and a Wasm module with two
hosts.

**Performance Goals**: 45,000-key options in under 0.2 s (SC-008); no measurable regression in the
Chicory throughput check (`wasm.yml` bench step).

**Constraints**: no released (`core-v0.10.0`) behaviour change without a deprecation path except
listed fixes; C ABI 0.8, Wasm 0.12 (0.13 only if bytes must change); parity corpus Wasm == native
(44,607 cases on `main` after P12); `#![forbid(unsafe_code)]` in the engine; the whole phase
lands before P13 (FR-056, decision A).

**Scale/Scope**: about 3,000 lines of binding code move (Wasm `api.rs` room and document paths,
C ABI migrate glue, PyO3 `migrate.rs`), two host file-safety modules, three engine writers; ~22
small serial PRs.

## Constitution Check

*GATE: checked before research and again after design.*

The Tools constitution (draft 0.1.0) predates the Rust core; its principles apply as follows.

| Principle | How this plan meets it | Status |
| --- | --- | --- |
| I. The specification is the contract | No schema, rule or diagnostic changes; documents keep their bytes (FH_WASM_CASES diff per PR, R-12) | pass |
| II. Exact bytes and one reading | One walker per document replaces three builders; byte identity proven per PR | pass |
| III. Fail closed on untrusted input | Duplicate keys refused in Wasm engine options (F3); non-regular inputs refused before open (F11); room bounded for any input (R-04) | pass |
| IV. Preserve metadata and typed values | Number text carried exactly through the sinks (`number_text`) | pass |
| V. Compatible, small, tested | One new dependency, Windows-only, required by D1 and checked by `cargo-deny`/`cargo-vet`; every behaviour fix listed in CHANGELOG with regression tests; each PR reviewed | pass (dependency justified below) |
| Decision boundaries | No publishing, tagging or release in this plan; security-relevant fixes (F1 mode bits) handled as ordinary bug fixes after maintainer review, since the affected outputs need an attacker-controlled setuid target | pass |

Verification gates: the constitution's Python gates (`poetry run pytest`, `ruff`, `isort`,
`black`, `poetry build`) cover the root Python toolkit, whose paths this phase does not touch
(`.github/python-owned-paths.txt`); they keep running unchanged in CI. This phase's gates are the
quickstart steps: `cargo fmt`, `clippy -D warnings`, `cargo test --workspace`, the MSRV build,
`cargo deny`, the Wasm builds and parity cases, `node --test`, `mvn verify`, and `pytest` for the
PyO3 package.

Re-check after Phase 1 design: unchanged; the design adds no crate (R-02) and no public API beyond
`MigrateError::out_of_memory_message()` and the JS `Buffer`/`URL` path forms.

## Project Structure

### Documentation (this feature)

```text
specs/021-shared-binding-layer/
├── spec.md
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── binding-layer.md
│   ├── host-file-safety.md
│   └── file-safety-cases.schema.json
├── checklists/requirements.md
└── tasks.md
```

### Source Code (repository root)

```text
crates/fair-bioheaders-tools/src/
├── binding/            # new: options.rs, document.rs, failure.rs, room.rs (R-02..R-05)
├── fsafe.rs            # migrate/paths.rs generalised: profiles, identity, AtomicOutput (R-11)
├── json.rs             # duplicate-key index (R-06)
├── migrate/mod.rs      # out_of_memory_message (D4)
├── strip.rs, combine.rs  # write through fsafe; same_file via fsafe identity
crates/fair-bioheaders-tools/tests/
├── file_safety.rs      # Rust runner (race cases in src/migrate/file_tests.rs, R-09)
├── long_options.rs     # SC-008
└── data/file-safety/cases.json
crates/fair-bioheaders-tools-capi/src/lib.rs     # migrate glue onto binding
crates/fair-bioheaders-tools-python/src/{lib,migrate}.rs, python/fair_bioheaders_tools/__init__.py, tests/test_file_safety.py
crates/fair-bioheaders-tools-wasm/src/{abi,api}.rs, tests/data/room-oracle-baseline.json
crates/fair-bioheaders-tools-wasm/js/{index.js,index.d.ts,test/file-safety.test.mjs}
crates/fair-bioheaders-tools-wasm/java/src/{main,test}/java/io/github/fairbioheaders/core/
.github/workflows/{rust.yml,wasm.yml}
specs/020-spec-v1-support/{contracts/migrate.md,tasks.md}   # D2
```

**Structure Decision**: no new crate; the layer is an engine module (R-02). Host runners live
beside each host's existing tests.

## Findings to tasks

| Finding | Where | Fixed in |
| --- | --- | --- |
| F1 mode bits copied with set-user-ID | `strip.rs:1178`, `combine.rs:1853`, `__init__.py:963` (JS fixed by P12) | PR-16 (engine), PR-20 (Python) |
| F2 quadratic duplicate-key check | `json.rs:343` | PR-04 |
| F3 Wasm engine options via `serde_json` | `crates/fair-bioheaders-tools-wasm/src/api.rs:236` | PR-09 |
| F4 engine Windows identity, no handle recheck | `crates/fair-bioheaders-tools/src/migrate/paths.rs:94-133` | PR-17 |
| F5 Java commit check skipped on Windows | `crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhEngine.java:655` | PR-19 |
| F6 lexical `..` for missing parents in hosts | `crates/fair-bioheaders-tools-wasm/js/index.js:2000, 2007`; `crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhMigratePaths.java:123, 130` | PR-18, PR-19 |
| F7 temporary-name alphabets differ | engine `random_suffix`, JS, Java, `temporary_beside` | PR-16, PR-18, PR-19, PR-20 |
| F8 `_descriptor_number` on `bytes` paths | `__init__.py:894-897`, reached from `:1156` | PR-20 |
| F9 Unicode versions differ across hosts | name folding in engine, Node, JDK | PR-14 (tagged cases), PR-18, PR-19 |
| F10 strip/combine Windows same-file heuristic | `strip.rs:1318-1330` | PR-17 |
| F11 engine opens a FIFO input before checking kind | `crates/fair-bioheaders-tools/src/migrate/file.rs:1666` | PR-15 |
| F12 replaced-input class differs (engine `same-file`, hosts `bad-options`) | `crates/fair-bioheaders-tools/src/migrate/file.rs:1678-1687`; `crates/fair-bioheaders-tools-wasm/js/index.js:1367-1369`; `crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhEngine.java:694-702` | PR-18, PR-19 (hosts follow FS-7) |
| F13 migrate temporary name can exceed `NAME_MAX` | `crates/fair-bioheaders-tools/src/migrate/paths.rs:411-415`; hosts `crates/fair-bioheaders-tools-wasm/js/index.js:2149-2159`, `FhAtomicOutput.java:71-82` | PR-15 (engine), PR-18, PR-19 (hosts) |
| F14 `expanded_digits` misses the 1,000-digit edge (`9e999`) in combine's room | `value.rs:772-806`; used at `combine.rs:615`, `combine.rs:643` | PR-10 |
| F15 a descriptor path passes `check_paths` when it is a pipe | `migrate/paths.rs`, `resolve_final` | PR-15 |
| F16 strip and combine refuse the 40th link | `strip.rs`, `resolve_symlinks` | PR-16 |
| F17 a commit after a failed write | `migrate/paths.rs`, `AtomicOutput::write_all` | PR-15 |

## Over-reservations P12 kept (targets for the layer)

P12's PR body (Tools#389) kept three Wasm charges that are safe but larger than the memory used,
because no smaller charge could be shown trap-safe without the oracle. They are not bugs (a call
that does not fit is `FH_E_RANGE`, never a trap); they are targets for PR-08, which replaces them
with room plans from parsed values and lowers each only as far as the oracle (R-01) proves safe:

| Charge | Where | Cost P12 recorded |
| --- | --- | --- |
| Each operation or edit of a migrate stream's later calls: 8 nodes at `JSON_PER_NODE` (256 B) plus 64 bytes of text at `JSON_PER_BYTE` (×12), about 2.8 KiB | `later_options_room`, `crates/fair-bioheaders-tools-wasm/src/api.rs:1925-1964` (constants at `api.rs:2034`, `api.rs:2037`) | 9,000 one-number additions refused below about 28 MiB free |
| Each zero an exponent expands to, at `JSON_PER_BYTE` (×12) on every later call, through `Number::text_bytes_bound` | `number_bytes` and `json_cost`, `api.rs:1971-1978` | 19,000 additions of `9e-1000` (about 133 KB of options) reserve about 228 MB for the zeros, about 290 MB in all, on each `hash`, `hash_end`, `write` and `finish` |
| A ledger document read for `fh_migrate_ledger_merge` at 256 bytes per node | `json_room`, `api.rs:2019-2037`, called by `ledger_merge` at `api.rs:2460` | a 1 MiB junk ledger of `[0,...]` gives `bad-ledger` only from about 141 MiB free (2 MiB from about 297 MB); below that it is `FH_E_RANGE` |

The oracle's report for these charges (reserved against peak) goes into PR-08's receipt; any
charge left above the measured peak by more than the per-node constant's margin is named there
with its reason.

## PR breakdown

One PR open at a time; the next is prepared locally and pushed after the previous merges. Each
move PR is a bug hunt (R-14): an independent review of that binding's error and memory paths
against the engine, every finding fixed in the PR (including low ones) or filed and named. Effort
is working time including one review round and CI, assuming no large surprise.

| PR | Title | Depends on | Review | Effort |
| --- | --- | --- | --- | --- |
| PR-01 | specs/021 documents (docs only) | — | Sonnet | 1 h |
| PR-02 | Room oracle in the Wasm allocator (engine rooms, probe), test exports, Node/Java gating, baseline, SC-003 rounds 1 to 4 | PR-01 | Fable | 1.5 d |
| PR-03 | Windows engine lane, non-gating, with triage list | PR-02 | Sonnet | 0.5 d (+ triage reading) |
| PR-04 | JSON reader: linear duplicate-key check; long-options test; FR-044 survey | PR-03 | Fable | 0.5 d |
| PR-05 | `MigrateError::out_of_memory_message()` and its use in Wasm; specs/020 migrate.md "Public items" | PR-04 | Sonnet | 2 h |
| PR-06 | `binding` module foundation: sinks, key style, failure table, room plans (unused) | PR-05 | Fable | 1 d |
| PR-07 | Cross-binding options and failure table, with a shrinking known-difference list | PR-06 | Sonnet | 0.5 d |
| PR-08 | Wasm `migrate` onto the layer (options, ledger entry and merge, M9, M9.2, later room) | PR-07 | Fable (bug hunt) | 1.5 d |
| PR-09 | Wasm engine options onto the layer (F3) | PR-08 | Fable | 0.5 d |
| PR-10 | Wasm report, header report, combine/strip/convert documents onto the layer; combine room counts expanded zeros exactly (F14) with SC-003's round-5 case | PR-09 | Fable (bug hunt) | 1.25 d |
| PR-11 | Wasm parent links, FHGM, SeqCol, vital stats onto the layer; estimators deleted; oracle baseline empty (no entries, fallible ones included) | PR-10 | Fable (bug hunt) | 1 d |
| PR-12 | C ABI onto the layer | PR-11 | Fable (bug hunt) | 1.5 d |
| PR-13 | PyO3 onto the layer (`PyBuilder` sink) | PR-12 | Fable (bug hunt) | 1.5 d |
| PR-14 | Host file-safety contract, case set (≥ 40), schema check, Rust runner (split by the `race` tag, new race hooks) with expected-fail list | PR-13 | Sonnet | 1.25 d |
| PR-15 | Engine `replace-only` fixes: FIFO input (F11), name length (F13), 16 attempts; specs/020 migrate.md `AtomicOutput` NAME cut | PR-14 | Fable | 0.5 d |
| PR-16 | Engine writers unified (`fsafe`, two profiles); strip/combine mode bits (F1), names (F7) | PR-15 | Fable (bug hunt) | 1.5 d |
| PR-17 | `same-file` on Windows (D1, F4, F10), `cfg(windows)` tests, deny/vet/notices, D2 text, lane gating | PR-16, PR-03 triage | Fable | 1.5 d (+ triage fixes) |
| PR-18 | JS host on the case set: F6, F7, F12, `Buffer`/`URL` paths (Q5) | PR-17 | Sonnet (bug hunt) | 1 d |
| PR-19 | Java host on the case set: F5, F6, F7, F12, Q5 | PR-18 | Sonnet (bug hunt) | 1 d |
| PR-20 | Python wrapper on the case set: F1, D5, F8, F7 | PR-19 | Sonnet (bug hunt) | 0.75 d |
| PR-21 | Windows host lane for the case set (Q2, FR-035) | PR-20 | Sonnet | 0.5 d |
| PR-22 | Phase close: CHANGELOG, contract cross-links, receipts, baselines empty | PR-21 | Sonnet | 0.5 d |

Total: about 20 working days serially, before any Windows triage fixes (R-13), which are unknown
until PR-03 runs.

## Risks

1. **Phase length against P13.** ~20 serial working days delay 0.11.0 by about four weeks.
   This is accepted: Adam decided on 2026-12-24 that the whole phase lands before 0.11.0
   (decision A), and FR-056 requires it. The plan has no early-release path. The only fallback,
   which needs the maintainers to amend FR-056 first, is to ship 0.11.0 after PR-13 (US1 and US2
   done) and carry PR-14 to PR-21 into the next phase. That would carry over the file-safety
   contract and cases, D1 and D3's gating (Windows identity, F4, F10), D5, and F1 (strip, combine,
   Python), F5 to F8, F11, F12 and F13, each documented as a known difference in the release.
2. **F3 changes released behaviour.** Wasm 0.10 accepted duplicate keys in engine options (last
   wins); PR-09 refuses them. Treated as a fail-closed fix (constitution III) with a CHANGELOG
   entry, no deprecation period.
3. **Windows unknowns.** The engine suite has never run on Windows (CRLF in fixtures, symbolic
   links, file locking). PR-03 runs it non-gating first; if triage exceeds about two days of
   fixes, PR-17 gates only the file-safety, `migrate` and strip/combine tests on Windows and files
   the rest.

## Complexity Tracking

| Addition | Why needed | Simpler alternative rejected because |
| --- | --- | --- |
| `same-file` dependency (Windows only) | D1: Windows file identity without `unsafe` in the engine | `windows-sys` directly needs `unsafe`; `std` has no stable Windows file identity |
| `room-oracle` feature and test exports | SC-002 needs the real allocator's peak | sweeps alone missed a case in each of five P12 review rounds |
