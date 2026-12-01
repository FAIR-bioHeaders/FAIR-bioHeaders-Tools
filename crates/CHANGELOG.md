# FAIR-bioHeaders-Tools core changelog

The Rust engine (`crates/`) and its Python distribution `fair-bioheaders-tools`
are released together from `core-vX.Y.Z` tags; see
[release/ENGINE-RELEASE.md](../release/ENGINE-RELEASE.md). The toolkit
(`fair-bioheaders`, `fhr`) has its own history in Tools-Python.

## Unreleased

- **C ABI 0.2 (additive): the strip export** (Tools#214, W1 slice B). Adds
  `fh_engine_strip_bytes` (all-or-nothing, in memory) and
  `fh_engine_strip_file` (streaming, path to path, plain output,
  all-or-nothing through a temporary file beside the output; an output that
  is the input itself and a directory input are refused). A symbolic-link
  output, even a dangling one, is followed and its target written. The output
  keeps its permissions but not its owner. Other hard links to it keep the
  old content, and writing needs write access to the output's directory.
  Written in place, so not all-or-nothing: non-regular outputs (devices; a
  FIFO blocks until it has a reader) and an existing output whose directory
  is not writable. A non-regular output is opened through the path as
  given, without resolving links, so `/dev/stdout`, `/dev/fd/N` and
  `/proc/self/fd/N` work when they point at pipes. Then come the
  `fh_strip` result (`fh_strip_status`, `_payload`, `_count`, `_diag_text`,
  `_diag_int`, `_free`) and the `FH_STRIP_*` constants. A framing rejection
  is a verdict (`FH_OK`, `FH_STRIP_REJECTED`, one diagnostic); a metadata
  container is `FH_E_INVALID_ARGUMENT`. Every 0.1 symbol is unchanged, but
  `fh_abi_minor()` is now 2, and development ABIs match exactly.
- **Python: `Engine.strip(source, *, container="auto", output=None)`**
  returns a `StripResult`. Output paths are all-or-nothing for every source
  kind. Paths stream in Rust without the GIL. File objects stream through
  Python, holding the GIL. `ABI_VERSION` is `"0.2"`.
- **Engine: `Engine::strip_path(container, input, output)`**, the
  all-or-nothing path-to-path strip that both bindings use.
- **Upgrading needs a coordinated pin move.** Development ABIs match exactly
  (decision 14), so a toolkit that pins `REQUIRED_ABI = "0.1"`
  (Tools-Python `bioheaders/_engine.py`) refuses an ABI 0.2 engine in
  `BIOHEADERS_ENGINE=rust` mode. Upgrade the engine wheel and move the
  toolkit's pin in the same step. The `engine-python.yml` step that rewrites
  the in-repo toolkit copy's pin for CI runs is interim: it goes away once
  Tools-Python moves its own pin to 0.2.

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
