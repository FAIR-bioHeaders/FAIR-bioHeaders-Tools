# FAIR-bioHeaders-Tools core changelog

The Rust engine (`crates/`) and its Python distribution `fair-bioheaders-tools`
are released together from `core-vX.Y.Z` tags; see
[release/ENGINE-RELEASE.md](../release/ENGINE-RELEASE.md). The toolkit
(`fair-bioheaders`, `fhr`) has its own history in Tools-Python.

## Unreleased

- **Parent links (C3), corrected to match the reference** (Tools#214, findings
  P2 and P3 on #229). A parent counts as compared only when its digest could
  be recomputed. A same-type parent without a digest now leaves the claim
  `NotChecked` (`NoReadableParentOfType`) instead of failing it. A parent that
  a failing claim compared, and that no claim matched, now gets the new
  disposition `ComparedNoMatch` instead of `NotRecorded`. A parent that
  selection reads as FHR only through the V5 fallback (no FAIR-bioHeaders
  schema URL) is untyped for comparison, as in the reference.
- **Parent-link API reshaped to the ratified form** (#214 comment
  7263775462). This breaks Rust API callers; the API isn't in the C ABI or
  PyO3 yet. Verdicts name parents by 0-based call-order index.
  `ParentLinkReport.parents` is now `Vec<ParentRow>` (label, disposition and
  the parent's own `Verify` report). `diagnostic_parents` maps each diagnostic
  to its parent. `ParentInput` and `ParentLinkOptions` take containers. Labels
  are escaped in message text (`escape_label`).
- New limit kinds `parent_link_parents` and `parent_link_label_bytes` (4096
  each). Going over either is `InvalidArgument`. They are appended to
  `LimitKind::ALL`, so `provenance.limits_applied` lists two more entries.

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
