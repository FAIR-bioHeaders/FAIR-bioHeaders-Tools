# Implementation Plan: streaming, path-based parent reads (ABI 0.6)

**Branch**: `p14-streaming-parent-paths` | **Date**: 2026-12-04 | **Spec**: [spec.md](spec.md)

## Summary

Three PRs, following release/ENGINE-RELEASE.md "Changing the ABI":

1. **Tools: ABI 0.6.** This PR covers:
   - the Rust `InputSource` API and the parent-link and D-08 `_sources` methods (the buffer methods delegate to them);
   - the C exports `fh_parent_set_add_file` and `fh_engine_verify_parent_links_file`, and file slots in every call that reads a parent set;
   - path inputs in PyO3;
   - path == buffer parity tests and a memory bound;
   - `TOOLKIT_ABI_TRANSITION: '0.6'`.
2. **Tools-Python: route by path.** `REQUIRED_ABI` 0.6 and the pin at PR 1's merge commit. `verify-links` passes paths, and its `size-limit` fallback goes.
3. **Tools follow-up.** Move `TOOLKIT_COMMIT` and clear the marker.

## Design

- `InputSource<'a>` is `Bytes(&'a [u8])` or `Path(&'a Path)`. A crate-private
  `feed_source` pushes it into a `Verifier` in `FEED_CHUNK`-sized pieces. A path
  is opened once and read with a 1 MiB buffer; `Interrupted` is retried, and any
  other error is `EngineError::Io` naming the path.
- `verify_bytes_keeping_scan` and `scan_sequence` gain `_source` twins. The
  buffer versions call them with `InputSource::Bytes`, so the evaluation code
  is shared and the results are identical by construction. The parity tests
  confirm it end to end.
- The C `ParentSlot` becomes an enum: borrowed buffer, or owned `PathBuf`.
- In PyO3, a `str`, or an `os.PathLike` (resolved through `os.fspath`), is a
  path. The engine reads it with the GIL released.

## Technical Context

**Language/Version**: Rust 2024 (MSRV 1.85), PyO3 abi3-py310, Python 3.10+.
**Dependencies**: no new ones.
**Testing**:
- `cargo test --workspace`; parity in `fair-bioheaders-tools/tests/parentlink_paths.rs` and `fair-bioheaders-tools-capi/tests/parentlink_abi.rs`;
- `pytest crates/fair-bioheaders-tools-python/tests`;
- the Tools-Python suite in both modes;
- a peak-RSS check.

## Constitution Check

- Additive ABI, with the three-PR procedure. **Pass.**
- No verdict changes: a source changes only where the bytes come from. **Pass.**
- The agent never merges, tags or releases. **Pass.**

## Project Structure

```text
crates/fair-bioheaders-tools/src/{engine.rs,parentlink.rs,header_report.rs,lib.rs}
crates/fair-bioheaders-tools/tests/parentlink_paths.rs
crates/fair-bioheaders-tools-capi/{src/lib.rs,include/fhcore.h,README.md,cbindgen.toml,tests/*}
crates/fair-bioheaders-tools-python/{src/lib.rs,python/fair_bioheaders_tools/__init__.py,README.md,tests/*}
.github/workflows/engine-python.yml
crates/CHANGELOG.md
```
