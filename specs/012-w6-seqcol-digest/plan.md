# Implementation Plan: W6 slice A — SeqCol level-0 digest generation (engine)

**Branch**: `p14-w6-seqcol-digest` | **Date**: 2026-12-02 | **Spec**: [spec.md](spec.md)

## Summary

A new engine module `seqcol.rs`: a streaming `SeqColDigester` fed by the strip stage (FHR header removed, gzip/BGZF decoded) that reads records exactly as gtars 0.12.0 does and returns the `names`, `lengths` and `sequences` arrays; `SeqCol::level1()` and `digest()` give refget 0.14.0's level-1 and level-0 digests. Parity is a committed manifest generated from the ruling's reference chain, with pinned counts, a tamper guard and the four ruling vectors. Engine only.

## Technical Context

**Language/Version**: Rust 2024 edition, MSRV 1.85.
**Primary Dependencies**: existing only (`sha2`, `data-encoding`; `flate2` in tests).
**Testing**: `cargo test -p fair-bioheaders-tools` (unit tests in `seqcol.rs`; `tests/seqcol_parity.rs` with the corpora present, as in CI); `FH_SEQCOL_NCBI` for the NCBI files locally.
**Reference**: refget 0.14.0 + gtars 0.12.0 in a uv venv (Python 3.12), run out of the repository by `parity/generate_seqcol_parity.py`.
**Performance Goals**: streaming; sequence bytes are hashed once, with no per-line buffering.
**Constraints**: no C ABI or PyO3 change (ABI 0.4 is W3's); the engine reads no environment variables (the test does).

## Constitution Check

- I (spec is the contract): no schema or rule change; the algorithm is the ruling's pin. **Pass.**
- II (exact bytes): digests over exact decompressed sequence bytes, byte-pinned by the manifest. **Pass.**
- III (fail closed): FHR framing refusals stay; non-UTF-8 input is refused. **Pass.**
- V (compatible, tested): additive Rust API; manifest parity with pinned divergences. **Pass.**
- Decision boundaries: no merge, tag or release by the agent; D-2 proposed on #214. **Pass.**

## Project Structure

```text
crates/fair-bioheaders-tools/src/seqcol.rs                  # module, unit tests
crates/fair-bioheaders-tools/src/lib.rs                     # mod, re-exports, crate doc line
crates/fair-bioheaders-tools/tests/seqcol_parity.rs         # parity, tamper guard, ruling vectors
crates/fair-bioheaders-tools/tests/corpus/seqcol-parity.json  # generated manifest (data)
specs/012-w6-seqcol-digest/parity/generate_seqcol_parity.py # generator (not run in CI)
crates/CHANGELOG.md                                         # Unreleased entry
fuzz/fuzz_targets/seqcol.rs, fuzz/Cargo.toml                # chunked vs whole reads
.github/workflows/rust.yml                                  # the fuzz matrix gains seqcol
```
