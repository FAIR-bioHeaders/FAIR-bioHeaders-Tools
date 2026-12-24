# Contract: The shared binding layer

**Status**: Draft (specs/021) | **Module**: `crates/fair-bioheaders-tools/src/binding/`
(`fair_bioheaders_tools::binding`, `#[doc(hidden)]`, not part of the stable API) | **Callers**:
`crates/fair-bioheaders-tools-capi`, `crates/fair-bioheaders-tools-python`,
`crates/fair-bioheaders-tools-wasm`

This is an internal contract between the engine and its three bindings. It is not a public API:
it may change in any engine release. What it fixes is the division of labour: what each binding
may still do itself, and what only the layer does.

## BL-1 Responsibilities

Only the layer:

1. reads an in-scope operation's options (the `migrate` options document M2 and its PyO3 parts,
   the ledger entry, and the engine options `profile`, `limits`, `raise_limits`, `draft_lanes`)
   with the engine's JSON reader and limits;
2. walks every in-scope document (spec Clarifications, Q1) into a sink;
3. maps every engine failure to `Failure { code, reason, message, document }`;
4. computes every memory reservation (`RoomPlan`).

Each binding only: converts its transport into bytes and values (C pointers and lengths, Python
objects, Wasm memory), calls the layer, reserves the planned room (Wasm only), and hands the
result back in its transport (an `fh_rc` and out-pointers; a Python value or exception; the Wasm
result table). A binding MUST NOT parse options, build document trees, choose error codes or
compute room itself.

## BL-2 Options

- `binding::options::engine(json: &[u8]) -> Result<EngineBuilder, Failure>`: the Wasm engine
  options (today `engine_new`, `crates/fair-bioheaders-tools-wasm/src/api.rs:232-284`); duplicate keys refused (F3).
- `binding::options::migrate(engine, json) -> Result<(MigrateOptions, RoomPlan /* later calls */), Failure>`.
- `binding::options::migrate_part(engine, key, json)`: PyO3's per-argument parts
  (`MigrateOptions::from_part_json`).
- `binding::options::ledger_entry(engine, json) -> Result<Option<LedgerEntry>, Failure>` (today
  `ledger_entry`, `crates/fair-bioheaders-tools-wasm/src/api.rs:2369-2433`, Wasm only; PyO3 builds it from a dict).
- Every reader is preceded by `RoomPlan::read_json(len, node_limit)` (research R-04); text over
  `metadata_bytes` is refused before any room is planned.

## BL-3 Documents

- `binding::document::write(doc: &impl Walk, style: KeyStyle) -> Result<Vec<u8>, Failure>`: a
  `Count` pass, one fallible allocation of exactly that size, a `Text` pass; `FH_E_RANGE` when the
  allocation fails.
- `binding::document::count(doc, style) -> u64`, for limits checked before writing (FR-017).
- Each walker produces exactly the bytes the binding produced at the phase's start (checked by the
  `FH_WASM_CASES` diff, quickstart step 4, and by the C ABI and PyO3 suites), except for listed
  fixes.

## BL-4 Failures

| Engine error | `code` | `reason` | document |
| --- | --- | --- | --- |
| `MigrateError::Usage` | `FH_E_INVALID_ARGUMENT` | its M6.5 code | M9.2 |
| `MigrateError::OutOfMemory` | `FH_E_RANGE` | none | M9.2 when it fits |
| `MigrateError::Engine { error }` | `error`'s own code | none | M9.2 |
| `EngineError::*`, `VerifyError::*`, `CombineError::*` (non-migrate) | as each binding maps it today, unchanged | as today | as today |
| a binding argument that never reaches the engine (unknown container, bad path) | `FH_E_INVALID_ARGUMENT` | `bad-options` | M9.2 (migrate) |
| host misuse of a stream's state | `FH_E_STATE` | none | none |

When the document's room does not fit, the failure keeps code, reason and message; when the
message's room does not fit, the message is its first KiB plus `" [cut: memory ran out]"`.
`MigrateError::out_of_memory_message()` supplies the out-of-memory text (D4).

## BL-5 Room

- `RoomPlan { what, bytes, basis }`; `basis` is `Counted`, `PerByte` or `Values` (data-model.md).
- No plan is computed from raw text other than its length (FR-011).
- Each value copied per entry or per change is counted once per copy (FR-015).
- Constants are stated per target (`size_of` on wasm32) and checked by the room oracle (research
  R-01); the oracle's baseline must have no entries by PR-11, fallible ones included.

## BL-6 Versioning

The layer has no version of its own. The C ABI stays 0.8 and the Wasm interface 0.12 unless a
move PR must change bytes (research R-12).
