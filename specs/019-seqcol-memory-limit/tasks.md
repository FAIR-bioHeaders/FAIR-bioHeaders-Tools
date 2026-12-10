# Tasks: SeqCol's own memory limit (ABI 0.7, Wasm interface 0.5)

## Phase 1: PR 1, Tools

- [x] T001 Engine: `LimitKind::SeqColMemoryBytes` (`seqcol_memory_bytes`, 2^31) appended to `ALL`; `LIMIT.seqcol-memory-bytes` appended to the registry and the snapshot; the digester (`SeqColDigester::new`, `Engine::seqcol_digester`) under it, its messages naming it; module docs.
- [x] T002 Rust tests: `seqcol.rs` units, `tests/seqcol_limit.rs`, `seqcol_memory.rs` and `seqcol_parity.rs` under `seqcol_memory_bytes`.
- [x] T003 C ABI 0.7: `FH_LIMIT_SEQCOL_MEMORY_BYTES` (10), `ABI_LIMIT_KINDS` 11, `fhcore.h` regenerated, README; the ABI version asserts; `w6_abi.rs`, `abi_harness.rs` and `fault_injection.rs` tests.
- [x] T004 PyO3: docs and README; `test_w6.py`, `test_api.py`, `test_strip.py`.
- [x] T005 Wasm interface 0.5: `WASM_INTERFACE`, both hosts, README, contract and spec 017; parity cases under a small `seqcol_memory_bytes`; `api.test.js` and `FhCoreTest.java`.
- [x] T006 `TOOLKIT_ABI_TRANSITION: '0.7'`; CHANGELOG; the draft PR and a report.
- [x] T006a Review of #309: rename `seqcol_bytes` to `seqcol_memory_bytes` (`FH_LIMIT_SEQCOL_MEMORY_BYTES`, `LIMIT.seqcol-memory-bytes`) before any release; docs state when a Wasm document is within the hosts' result bound (charged at most 1 GiB) and that more than about 512 MiB of names is always `FH_E_RANGE` in Wasm (lower the limit to 1 GiB for `rejected`); a Node test at the real default's boundary; the Wasm document's size counted in 64 bits (a document of 2^32 bytes or more wrapped on wasm32 and panicked) and refused with `FH_E_RANGE` over `isize::MAX`; the C result moves the collection fallibly (`FH_E_RANGE`); the gzip decoder's infallible construction is Tools#310.

## Phase 2: PR 2, Tools-Python

- [x] T007 `REQUIRED_ABI` 0.7 and the engine pin at PR 1's merge (Tools-Python #46, merged as 8d62a52).

## Phase 3: PR 3, Tools follow-up

- [x] T008 `TOOLKIT_COMMIT` at PR 2's merge, `TOOLKIT_ABI_TRANSITION: ''`.
