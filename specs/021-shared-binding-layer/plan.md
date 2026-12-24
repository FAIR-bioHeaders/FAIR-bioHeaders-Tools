# Implementation Plan: Shared binding layer and host file-safety specification

**Branch**: `021-shared-binding-layer` | **Date**: 2026-12-23 | **Spec**: [spec.md](spec.md) |
**Research**: [research.md](research.md) | **Data model**: [data-model.md](data-model.md) |
**Contracts**: [binding-layer.md](contracts/binding-layer.md),
[host-file-safety.md](contracts/host-file-safety.md),
[file-safety-cases.schema.json](contracts/file-safety-cases.schema.json) |
**Quickstart**: [quickstart.md](quickstart.md)

**Base**: `main` after specs/020 P12 (`v1-p12-wasm`, Wasm interface 0.12) merges. Every Wasm
reference in this plan is to P12's code (`p12:`); nothing here touches the P12 Wasm code before
P12 merges. P12 itself fixes the JS host's `0o7777` mode copy (F1 for `js/index.js`); this phase
covers F1 for strip, combine and the Python wrapper.

## Summary

Move options reading, document writing, error mapping and memory sizing out of the three bindings
into one engine module, `fair_bioheaders_tools::binding` (research R-02). Documents are walked once
into sinks: a counting pass sizes the exact buffer, a text pass writes it in `snake_case` or
`camelCase`, and PyO3 builds Python objects from the same walk (R-03). Readers reserve room bounded
per byte (R-04); stream later calls are sized from parsed values. A room oracle inside the Wasm
allocator, landed first with a shrinking baseline, proves every reservation against the real
peak (R-01). In parallel in scope (serially in time), one written file-safety contract with a
shared JSON case set binds the engine, JS, Java and the Python wrapper (R-09, R-11), the engine
gets Windows file identity through the `same-file` crate and a Windows CI lane (R-07, R-08), and
the decided fixes and every finding F1 to F13 land as tasks.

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
(44,607 cases at the P12 head); `#![forbid(unsafe_code)]` in the engine; lands before P13.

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
├── file_safety.rs      # Rust runner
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
| F1 mode bits copied with set-user-ID | `strip.rs:1178`, `combine.rs:1853`, `__init__.py:963` (JS: P12) | PR-16 (engine), PR-20 (Python) |
| F2 quadratic duplicate-key check | `json.rs:343` | PR-04 |
| F3 Wasm engine options via `serde_json` | `p12: wasm/src/api.rs:236` | PR-09 |
| F4 engine Windows identity, no handle recheck | `p12: migrate/paths.rs:92-133` | PR-17 |
| F5 Java commit check skipped on Windows | `p12: FhEngine.java:655` | PR-19 |
| F6 lexical `..` for missing parents in hosts | `p12: index.js:2000, 2007`; `p12: FhMigratePaths.java:123, 130` | PR-18, PR-19 |
| F7 temporary-name alphabets differ | engine `random_suffix`, JS, Java, `temporary_beside` | PR-16, PR-18, PR-19, PR-20 |
| F8 `_descriptor_number` on `bytes` paths | `__init__.py:894-897`, reached from `:1156` | PR-20 |
| F9 Unicode versions differ across hosts | name folding in engine, Node, JDK | PR-14 (tagged cases), PR-18, PR-19 |
| F10 strip/combine Windows same-file heuristic | `strip.rs:1318-1330` | PR-17 |
| F11 engine opens a FIFO input before checking kind | `p12: migrate/file.rs:1666` | PR-15 |
| F12 replaced-input class differs (engine `same-file`, hosts `bad-options`) | `p12: migrate/file.rs:1679-1687`; `p12: index.js:1367-1369`; `p12: FhEngine.java:697-699` | PR-18, PR-19 (hosts follow FS-7) |
| F13 migrate temporary name can exceed `NAME_MAX` | `p12: migrate/paths.rs:410-415` | PR-15 |

## PR breakdown

One PR open at a time; the next is prepared locally and pushed after the previous merges. Each
move PR is a bug hunt (R-14): an independent review of that binding's error and memory paths
against the engine, every finding fixed in the PR (including low ones) or filed and named. Effort
is working time including one review round and CI, assuming no large surprise.

| PR | Title | Depends on | Review | Effort |
| --- | --- | --- | --- | --- |
| PR-01 | specs/021 documents (docs only) | — | Sonnet | 1 h |
| PR-02 | Room oracle in the Wasm allocator, test exports, Node/Java gating, baseline | P12 merged, PR-01 | Fable | 1.5 d |
| PR-03 | Windows engine lane, non-gating, with triage list | PR-02 | Sonnet | 0.5 d (+ triage reading) |
| PR-04 | JSON reader: linear duplicate-key check; long-options test; FR-044 survey | PR-03 | Fable | 0.5 d |
| PR-05 | `MigrateError::out_of_memory_message()` and its use in the bindings' matches | PR-04 | Sonnet | 2 h |
| PR-06 | `binding` module foundation: sinks, key style, failure table, room plans (unused) | PR-05 | Fable | 1 d |
| PR-07 | Cross-binding options and failure table, with a shrinking known-difference list | PR-06 | Sonnet | 0.5 d |
| PR-08 | Wasm `migrate` onto the layer (options, ledger entry and merge, M9, M9.2, later room) | PR-07 | Fable (bug hunt) | 1.5 d |
| PR-09 | Wasm engine options onto the layer (F3) | PR-08 | Sonnet | 0.5 d |
| PR-10 | Wasm report, header report, combine/strip/convert documents onto the layer | PR-09 | Fable (bug hunt) | 1 d |
| PR-11 | Wasm parent links, FHGM, SeqCol, vital stats onto the layer; estimators deleted; oracle baseline empty | PR-10 | Fable (bug hunt) | 1 d |
| PR-12 | C ABI onto the layer | PR-11 | Fable (bug hunt) | 1.5 d |
| PR-13 | PyO3 onto the layer (`PyBuilder` sink) | PR-12 | Fable (bug hunt) | 1.5 d |
| PR-14 | Host file-safety contract, case set (≥ 40), schema check, Rust runner with expected-fail list | PR-13 | Sonnet | 1 d |
| PR-15 | Engine `replace-only` fixes: FIFO input (F11), name length (F13), 16 attempts | PR-14 | Fable | 0.5 d |
| PR-16 | Engine writers unified (`fsafe`, two profiles); strip/combine mode bits (F1), names (F7) | PR-15 | Fable (bug hunt) | 1.5 d |
| PR-17 | `same-file` on Windows (D1, F4, F10), `cfg(windows)` tests, deny/vet/notices, D2 text, lane gating | PR-16, PR-03 triage | Fable | 1.5 d (+ triage fixes) |
| PR-18 | JS host on the case set: F6, F7, F12, `Buffer`/`URL` paths (Q5) | PR-17 | Sonnet (bug hunt) | 1 d |
| PR-19 | Java host on the case set: F5, F6, F7, F12, Q5 | PR-18 | Sonnet (bug hunt) | 1 d |
| PR-20 | Python wrapper on the case set: F1, D5, F8, F7 | PR-19 | Sonnet (bug hunt) | 0.75 d |
| PR-21 | Windows host lane for the case set (Q2) | PR-20 | Sonnet | 0.5 d |
| PR-22 | Phase close: CHANGELOG, contract cross-links, receipts, baselines empty | PR-21 | Sonnet | 0.5 d |

Total: about 20 working days serially, before any Windows triage fixes (R-13), which are unknown
until PR-03 runs.

## Risks

1. **Phase length against P13.** ~20 serial working days delays 0.11.0 by about four weeks.
   FR-056 requires the whole phase before P13. The only fallback, which needs the maintainers to
   amend FR-056, is to ship 0.11.0 after PR-13 (US1 and US2 done) and carry PR-14 to PR-21 into
   the next phase with the hosts' known F5, F6 and F12 differences documented.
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
| `room-oracle` feature and test exports | SC-002 needs the real allocator's peak | sweeps alone missed three cases in P12 |
