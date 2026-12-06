# Implementation Plan: engine-mode verify and validate-only speed (SC-006)

**Branch**: `perf/sc006-validate-fast` | **Date**: 2026-12-06 | **Spec**: [spec.md](spec.md)

## Summary

Two PRs, with no C ABI change:

1. **Tools: validate-whole.**
   - In Rust, add `Engine::validate_whole_stream` and `Engine::validate_whole`.
     They make a Validate that frames and decodes the whole input and computes
     no digest.
   - Validate scans stop hashing.
   - In the PyO3 binding, add the operation `"validate-whole"` and
     `OPERATIONS`.
   - Add tests, the CHANGELOG entry and README lines.
2. **Tools-Python: route the read hook.**
   - `input_header` uses `"validate-whole"` when
     `has_feature("validate_whole")`, and `"verify"` otherwise.
   - Add tests in both modes.
   - Move the engine pin to PR 1's merge commit once PR 1 is on main.

Verify needs no change. It is already a single engine pass, and its digest
speedup waits for the MSRV raise (research R2).

## Design

See research R3. The Rust changes are confined to these places:

- `engine.rs` `Verifier`: a `whole_input` flag and `header_only()`, plus the
  two `Engine` constructors.
- `checksum.rs`: `Scan::with_digest`. `Scan::new` keeps hashing, for the other
  callers.
- PyO3 `src/lib.rs`: `ReadOp` and `read_op`, used by `verify_bytes`,
  `verify_path` and `stream`. `verify_path` uses `Engine::validate_whole_path`
  for validate-whole, so a path is opened and read as for the other
  operations.
- Python wrapper: `OPERATIONS`, `Engine.validate_whole`, and `_run` (a
  file object is read to the end, or to validate-whole's first failure).

## Technical Context

**Language/Version**: Rust 2024 (MSRV 1.85), PyO3 abi3-py39, Python 3.9+.

**Dependencies**: none new, and `Cargo.lock` is unchanged.

**Testing**:

- `cargo fmt --check`, then `cargo clippy --workspace --exclude
  fair-bioheaders-tools-python --all-targets -D warnings`, then `cargo test
  --workspace --exclude fair-bioheaders-tools-python` with the pinned corpora
  (`FH_REQUIRE_CORPUS=1`), then the fault-injection test.
- New `tests/validate_whole.rs`, which compares validate-whole with Verify
  outside the checksum layer for every input, entry point and split.
- `pytest crates/fair-bioheaders-tools-python/tests`.
- The Tools-Python suite in both modes, plus `check_engine_trace.py`.
- SC-006: `g1ev/scripts/bench.py` on `gen.py sc006` inputs, median of 5,
  alternating, warm and cold, recording wall time, user+sys and RSS, before
  (0.5.0 / 47ff739 engine with toolkit a61e185) and after.

## Constitution Check

- No verdict changes. Validate-whole is Verify's framing without the digest,
  and the toolkit's outcomes are the Python reader's (tests in both modes).
  **Pass.**
- One reading: metadata comes from the same header lines as before. **Pass.**
- Bounded resources: no new buffering, and RSS stays under SC-007. **Pass.**
- No new dependencies. **Pass.**
- The agent never merges, tags or releases, and opens draft PRs only.
  **Pass.**

## Project Structure

```text
crates/fair-bioheaders-tools/src/{engine.rs,checksum.rs}
crates/fair-bioheaders-tools/tests/validate_whole.rs
crates/fair-bioheaders-tools-python/{src/lib.rs,python/fair_bioheaders_tools/__init__.py,README.md,tests/test_api.py}
crates/CHANGELOG.md
specs/018-sc006-engine-speed/
Tools-Python: bioheaders/_engine.py, tests/engine_backend_test.py, CHANGELOG.md
```
