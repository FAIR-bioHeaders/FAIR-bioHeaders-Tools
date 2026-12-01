# Implementation Plan: W2 writers

**Branch**: see spec | **Date**: 2026-11-30 | **Spec**: [spec.md](spec.md)

## Summary

Separate focused PRs: **A** serializer core (YAML, header forms) plus combine and checksum stamp/restamp, engine-only, with the combine and serializer byte-parity manifests; **B** the convert serializers (JSON output, `convert` engine entry point for JSON/YAML/header forms); **C** metadata builder and `vitalStats`; **D** C ABI 0.3 and PyO3 exports for A–C, shape proposed on #214 first.

## Technical Context

**Language/Version**: Rust 2024, MSRV 1.85, toolchain 1.100.0
**Primary Dependencies**: existing only (`regress` for the resolver patterns, `num-bigint`). No new crates; notices unchanged.
**Testing**: `cargo test --workspace --exclude fair-bioheaders-tools-python --locked`; new lanes `tests/combine_parity.rs`, `tests/serializer_parity.rs`; manifests in `tests/corpus/`; generators in `specs/009-w2-writers/parity/` (not run in CI).
**Constraints**: engine reads no environment, no network; no ABI change in A–C.

## Constitution Check

- I (spec is the contract): no rule change; behaviour follows the reference. **Pass.**
- II (exact bytes): output digest-pinned against the reference; checksum computed by the verifier's own stream. **Pass.**
- III (fail closed, bounded): the written header is read back through the engine's limits and validation before output. **Pass.**
- V (tested): two parity lanes with mutation guards, unit tests. **Pass.**
- Decision boundaries: no merge, tag or release. **Pass.**

## Project Structure

```text
crates/fair-bioheaders-tools/src/serialize.rs   # PyYAML-compatible emitter, header framing, py float repr
crates/fair-bioheaders-tools/src/combine.rs     # read_metadata, combine_value/bytes/path, restamp_bytes
crates/fair-bioheaders-tools/tests/combine_parity.rs
crates/fair-bioheaders-tools/tests/serializer_parity.rs
crates/fair-bioheaders-tools/tests/corpus/{combine,serializer}-parity.json
specs/009-w2-writers/parity/generate_{combine,serializer}_parity.py
```
