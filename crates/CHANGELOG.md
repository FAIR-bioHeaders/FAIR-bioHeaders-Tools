# FAIR-bioHeaders-Tools core changelog

The Rust engine (`crates/`) and its Python distribution `fair-bioheaders-tools`
are released together from `core-vX.Y.Z` tags; see
[release/ENGINE-RELEASE.md](../release/ENGINE-RELEASE.md). The toolkit
(`fair-bioheaders`, `fhr`) has its own history in Tools-Python.

## Unreleased

- **C ABI 0.2 (additive): the strip export** (Tools#214, W1 slice B). Adds
  `fh_engine_strip_bytes` (all-or-nothing, in memory) and
  `fh_engine_strip_file` (streaming, path to path, plain output), the
  `fh_strip` result (`fh_strip_status`, `_payload`, `_count`, `_diag_text`,
  `_diag_int`, `_free`) and the `FH_STRIP_*` constants. A framing rejection
  is a verdict (`FH_OK`, `FH_STRIP_REJECTED`, one diagnostic); a metadata
  container is `FH_E_INVALID_ARGUMENT`. Every 0.1 symbol is unchanged, but
  `fh_abi_minor()` is now 2, and development ABIs match exactly.
- **Python: `Engine.strip(source, *, container="auto", output=None)`**
  returns a `StripResult`. Bytes-like input is all-or-nothing; paths and
  binary file objects stream to an output path or a writable binary file
  object. `ABI_VERSION` is `"0.2"`.

## 0.1.0

First release of the Rust engine and of the `fair-bioheaders-tools` Python
distribution (Project 14 Phase 1).

- Read, validate and verify for FASTA, GFA, FHP-FASTA and FHGFF3 files and
  YAML/JSON metadata: header framing, exact SHA-512/256 checksum coverage,
  portable YAML/JSON with exact numbers, strict gzip/BGZF input, record-aware
  schema selection over digest-pinned bundles and JSON Schema 2020-12
  validation (specs/006).
- Rust API for parent-link verification (C3 `derivedFrom` identity, Tools#214)
  and the byte-preserving strip writer. The C ABI is version **0.1**; the
  parent-link export (ABI 0.2) is not part of this release.
- Python wheels (`cp39-abi3`, CPython 3.9+) for `manylinux_2_28` x86_64 and
  aarch64, `musllinux_1_2` x86_64 and aarch64, macOS arm64 (11.0+) and x86_64
  (10.12+) and Windows x86_64, plus an sdist (Rust 1.85 or later). Each wheel
  ships `LICENSE`, third-party notices and a CycloneDX SBOM; the release adds
  `SHA256SUMS`, a source SBOM and build-provenance attestations.
