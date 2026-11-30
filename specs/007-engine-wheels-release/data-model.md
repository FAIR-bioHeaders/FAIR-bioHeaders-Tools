# Data model: Engine wheels and release path (specs/007)

No runtime data model changes; these are the release artifacts and records.

## Core tag

| Field | Rule |
| --- | --- |
| name | `core-vX.Y.Z`, `X.Y.Z` a final semver release (no pre/dev/local part) |
| kind | annotated, pushed by a repository admin (ruleset 28108285) |
| commit | an ancestor of `origin/main` |
| version link | `X.Y.Z` == `[workspace.package] version` == bundles dependency version == every artifact's `Version` |

## Release artifact set (exact, per version)

| File | Platform | Runtime evidence |
| --- | --- | --- |
| `fair_bioheaders_tools-X.Y.Z-cp39-abi3-manylinux_2_28_x86_64.whl` | linux x86_64 glibc | ubuntu-24.04 (3.9, 3.x); AlmaLinux 8 (3.9) |
| `fair_bioheaders_tools-X.Y.Z-cp39-abi3-manylinux_2_28_aarch64.whl` | linux aarch64 glibc | ubuntu-24.04-arm (3.9, 3.x); AlmaLinux 8 arm64 (3.9) |
| `fair_bioheaders_tools-X.Y.Z-cp39-abi3-musllinux_1_2_x86_64.whl` | linux x86_64 musl | Alpine x86_64 (distro python3) |
| `fair_bioheaders_tools-X.Y.Z-cp39-abi3-musllinux_1_2_aarch64.whl` | linux aarch64 musl | Alpine arm64 (distro python3) |
| `fair_bioheaders_tools-X.Y.Z-cp39-abi3-macosx_11_0_arm64.whl` | macOS arm64 | macos-15 (3.9, 3.x) |
| `fair_bioheaders_tools-X.Y.Z-cp39-abi3-macosx_10_12_x86_64.whl` | macOS x86_64 | macos-15-intel (3.9, 3.x) |
| `fair_bioheaders_tools-X.Y.Z-cp39-abi3-win_amd64.whl` | Windows x86_64 | windows-2025 (3.9, 3.x) |
| `fair_bioheaders_tools-X.Y.Z.tar.gz` | sdist | source build on Rust 1.85.0 + suite; no-Rust failure check |

Every wheel and the sdist contain `LICENSE`, `THIRD-PARTY-LICENSES.yaml` and
`THIRD-PARTY-LICENSES-SUPPLEMENT.json` (`License-File` metadata; Tools#237); every wheel contains maturin's CycloneDX SBOM.
Release wheels have `_native.FAULT_INJECTION == False`.

## GitHub Release (Tools, per core tag)

Assets: the eight files above, `SHA256SUMS`, `fair-bioheaders-tools-X.Y.Z.cdx.json`
(CycloneDX 1.5, all targets). Notes: `crates/CHANGELOG.md` `## X.Y.Z` entry.
Published (not draft), created only after every gate passes.

## Attestations

| Kind | Subject | Where |
| --- | --- | --- |
| Build provenance (SLSA, GitHub) | every file listed in `SHA256SUMS` | GitHub attestations API |
| SBOM attestation | the release SBOM, over the same subjects | GitHub attestations API |
| PEP 740 | each file uploaded to PyPI | PyPI (produced by trusted publishing) |

## Engine identity (installed package)

`fair_bioheaders_tools.__version__` (package), `ENGINE_VERSION`,
`ABI_VERSION` (`0.1` for 0.1.0), and each report's `provenance` (bundle id,
`bundle_manifest_sha256`, spec commit, profile id/digest) — separate fields
(existing API, unchanged).

## Engine pin (Tools-Python `.github/engine-pin.json`)

| Field | Example | Rule |
| --- | --- | --- |
| repository | `FAIR-bioHeaders/FAIR-bioHeaders-Tools` | fixed |
| commit | `4c38a0d6d91e83e243c297988c56b0a63287cd76` | 40-hex, reachable from Tools `main` or a `core-v*` tag |
| version | `0.1.0.dev0` | must equal installed `fair_bioheaders_tools.__version__` |
| abi | `0.1` | must equal installed `ABI_VERSION` and toolkit `REQUIRED_ABI` |
