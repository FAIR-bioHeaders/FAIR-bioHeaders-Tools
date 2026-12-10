# Implementation Plan: SeqCol's own memory limit (ABI 0.7, Wasm interface 0.5)

**Branch**: `seqcol/separate-limit` | **Date**: 2026-12-09 | **Spec**: [spec.md](spec.md)

## Summary

Three PRs, following release/ENGINE-RELEASE.md "Changing the ABI":

1. **Tools: ABI 0.7 and Wasm interface 0.5.** `LimitKind::SeqColMemoryBytes`
   (`seqcol_memory_bytes`, 2 GiB) and `LIMIT.seqcol-memory-bytes`; the digester under it;
   `FH_LIMIT_SEQCOL_MEMORY_BYTES`; the Wasm hosts at 0.5; docs, CHANGELOG, tests;
   `TOOLKIT_ABI_TRANSITION: '0.7'`.
2. **Tools-Python: the pin.** `REQUIRED_ABI = "0.7"` and
   `.github/engine-pin.json` at PR 1's merge commit. No toolkit code
   changes (the toolkit computes no SeqCol through the engine).
3. **Tools follow-up.** Move `TOOLKIT_COMMIT` and clear the marker.

## Design

- The digester is unchanged but for the limit it reads and the code and
  messages of its two errors (`limit_error`, `allocation_error`).
- The strip stage's framer keeps `in_memory_decompressed_bytes` for the
  header lines it holds, on the SeqCol path as everywhere.
- `RECORD_BYTES` and `DOCUMENT_BYTES` are unchanged. With each name and
  record counted at least twice their share of the Wasm document, the
  document is at most about half the limit, so it is always within the
  hosts' result bound only up to a limit of 1 GiB; above it the host's
  `FH_E_RANGE` applies.

## Testing

- Rust: `seqcol.rs` unit tests (the default, each limit's own stage),
  `tests/seqcol_limit.rs` (default and provenance, lowering and raising,
  the boundary through `seqcol_bytes` and `seqcol_reader`, independence
  both ways), `seqcol_memory.rs` and `seqcol_parity.rs` under the new
  limit, the diagnostics snapshot.
- C: `abi_harness.rs` (kind 10 accepted, 11 refused), `w6_abi.rs`
  (`seqcol_memory_bytes_is_its_own_limit_kind`), `fault_injection.rs` (the out of
  memory message names `seqcol_memory_bytes`), the ABI version asserts.
- Python: `test_w6.py`, `test_api.py`.
- Wasm: parity cases under a 64 KiB `seqcol_memory_bytes` and a 64 KiB
  `in_memory_decompressed_bytes`; `api.test.js` and `FhCoreTest.java`
  (default, boundary, raise, independence, out of memory below the default
  limit).
