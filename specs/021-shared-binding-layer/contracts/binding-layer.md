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
result table). PyO3's engine constructor has no JSON to read: its arguments are typed Python
values, which it hands to `EngineBuilder` as they are. A binding MUST NOT parse options, build document trees, choose error codes or
compute room itself.

## BL-2 Options

- `binding::options::engine(json, reserve) -> Result<EngineBuilder, Failure>`: the Wasm engine
  options (`engine_new`, since PR-09); duplicate keys refused (F3).
- `binding::options::migrate(engine, json, reserve) -> Result<Migrate { options, later }, Failure>`;
  `later` is the `RoomPlan` of each later call of a stream.
- `binding::options::migrate_part(engine, key, json, reserve)`: PyO3's per-argument parts
  (`MigrateOptions::from_part_json_in_steps`).
- `binding::options::ledger_entry(engine, json, reserve) -> Result<Option<LedgerEntry>, Failure>` (today
  `ledger_entry`, `crates/fair-bioheaders-tools-wasm/src/api.rs:2369-2433`, Wasm only; PyO3 builds it from a dict).
- `reserve` is a callback, `FnMut(&RoomPlan) -> Result<(), Failure>`: the Wasm module reserves the
  room, a native binding passes `binding::room::no_reserve`. Every reader calls it twice: with
  `RoomPlan::read_json(what, text, node_limit)` (research R-04) before it reads the text, and with a
  plan made from the parsed values before it builds the options from them. What it returns as an
  error is the call's failure. `engine` calls it a last time for the engine the binding then builds,
  also when the text is empty (then its only call). Text over `metadata_bytes` is refused before any room is planned.

## BL-3 Documents

- `binding::document::write(doc: &impl Walk, style: KeyStyle) -> Result<Vec<u8>, Failure>`: a
  counting pass, one fallible allocation of exactly that size, a writing pass; `FH_E_RANGE` when the
  allocation fails.
- `binding::document::count(doc, style) -> u64`, for limits checked before writing (FR-017).
- A document's own keys (`Sink::key`) take the binding's `KeyStyle`; keys of record content
  (`Sink::content_key`) are never re-cased.
- Each walker produces exactly the bytes the binding produced at the phase's start (checked by the
  `FH_WASM_CASES` diff, quickstart step 4, and by the C ABI and PyO3 suites), except for listed
  fixes.

- The derived JSON views (`binding::views`, since PR-12) are documents of their own: `Report::to_json`
  (`fh_result_json`), `fh_parentlinks_json` and the C ABI's applied limits were released in
  `core-v0.10.0` with fewer members than the documents above, and keep their bytes.

## BL-4 Failures

| Engine error | `code` | `reason` | document |
| --- | --- | --- | --- |
| `MigrateError::Usage` | `FH_E_INVALID_ARGUMENT` | its M6.5 code | M9.2 |
| `MigrateError::OutOfMemory` | `FH_E_RANGE` | none | M9.2 when it fits |
| `MigrateError::Engine { error }` | `error`'s own code | none | M9.2 |
| `EngineError::*`, `VerifyError::*`, `CombineError::*` (non-migrate) | as each binding maps it today, unchanged (PyO3's message names the kind since PR-13, as the others' do) | as today | as today |
| a binding argument that never reaches the engine (unknown container, bad path) | `FH_E_INVALID_ARGUMENT` | `bad-options` | M9.2 (migrate) |
| host misuse of a stream's state | `FH_E_STATE` | none | none |

When the document's room does not fit, the failure keeps code, reason and message; when the
message's room does not fit, the message is its first KiB plus `" [cut: memory ran out]"`.
`MigrateError::out_of_memory_message()` supplies the out-of-memory text (D4).

`Failure` keeps the `MigrateError` and builds the M9.2 document from it on request, so a native
binding that does not ask for the document does not pay for it. The text for a document that does not fit is the same for every
binding: "the document of N bytes does not fit in memory; use a host with more memory" (the Wasm
module's other documents say "the module's memory" until PR-10 and PR-11 move them).

`VerifyError` and `CombineError` stay mapped in each binding until T041 (PR-11), which moves the
Wasm module's; PR-10 moved the documents only.

One table checks this in every binding: `crates/fair-bioheaders-tools/tests/data/binding/cases.json`,
run by `tests/binding_table.rs` of the C ABI and Wasm crates and by `test_binding_table.py`; Node and
Java replay it through the module. PyO3 reads `operations`, `edits` and `ledger` each alone, which
stays (specs/020 T054a) and shows in the table:

- a message about a part's text names the part and counts from its start (`part_message`);
- `metadata_bytes`, the node limit and the depth limit apply to each part, and a part is one level
  less deep than in a whole document, so PyO3 can accept options near a limit that the C ABI and
  Wasm refuse, never the reverse (`part_expect`);
- when two parts are bad, PyO3 reports the first of `operations`, `edits`, `ledger`, and the others
  the first in the document (`part_expect`).

Nothing else differs since PR-13: `known-differences.json` is empty, and the runners require that.

## BL-5 Room

- `RoomPlan { what, bytes, basis }`; `basis` is `Counted`, `PerByte` or `Values` (data-model.md).
- A plan from raw text uses its length and the count of its `[`, `,` and `:` only, and only of the
  very text the reader is about to read (FR-011, research R-04 "Amended in PR-08").
- Each value copied per entry or per change is counted once per copy (FR-015).
- Constants are stated per target (`size_of` on wasm32) and checked by the room oracle (research
  R-01); the oracle's baseline has no entries since PR-11, and both harnesses require that.
- A buffer that grows with the input grows with `room_mark::TryGrow` and leaves a small room after
  it (`strip::grow_beside`, `small_room_beside`; R-01 "Amended in PR-11").

## BL-6 Versioning

The layer has no version of its own. The C ABI stays 0.8 and the Wasm interface 0.12 unless a
move PR must change bytes (research R-12).
