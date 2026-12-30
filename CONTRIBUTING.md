# Contributing

Start with an issue describing the use case or failure and a small reproducible
example. Submit a focused branch/PR with behavior, compatibility implications,
and relevant validation. Link related work in [FAIR-bioHeaders-Specification](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification)
and the release tracker when a change spans repositories. Do not include private
genome data, credentials, or unrelated formatting in fixtures.

## Setup and checks

This repository holds the Rust engine and its C, Python and WebAssembly
bindings. From this checkout:

```bash
cargo fmt --all --check
cargo clippy --workspace --exclude fair-bioheaders-tools-python --all-targets --locked -- -D warnings
cargo test --workspace --exclude fair-bioheaders-tools-python --locked
```

The Python toolkit (`fair-bioheaders`, the `bioheaders` command) is developed in
[FAIR-bioHeaders-Tools-Python](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python);
open toolkit changes there.

The tests read three Specification checkouts named by environment variables;
[AGENTS.md](AGENTS.md) lists them. A missing one is a failure.

Changes to metadata must coordinate `fhr.json`, the LinkML model, the engine's
schema bundle (`crates/fair-bioheaders-tools-bundles`), serializers, examples, and documentation. Add regression tests
for changed behavior, including minimal metadata and relevant invalid cases.
Document checksum semantics and migration rather than silently changing identity.
Keep required metadata and runtime dependencies small.

David and Adam are the maintainers and jointly hold schema and release authority
([GOVERNANCE](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/blob/main/GOVERNANCE.md)). The steering-group option described there is not active.
Follow CODE_OF_CONDUCT and use the SECURITY policy for sensitive findings. Private reporting addresses and independent conflict/appeal routing are documented there.

Release preparation does not authorize publishing packages, merging PRs, or
transferring repository ownership. Keep companion PRs linked for coordinated review.

## Coordinated documentation and citations

Guidance and README changes are tracked in [specification issue #23](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/23). Both private conduct/security contacts and the conflict/appeal routing are documented in the policies.

Use Chicago bibliography entries with DOI resolver links in human-readable citations. Keep the published paper, preprint, specification and converter distinct; preserve concept DOI meaning and existing BibTeX keys. CFF/BibTeX remain machine-readable metadata. The file audit and companion PRs are recorded in [FHR-Citation/AUDIT.md](https://github.com/FAIR-bioHeaders/FHR-Citation/blob/main/AUDIT.md), tracked by [issue #25](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/25).

## Releasing

**Engine (`fair-bioheaders-tools`).** This repository releases the Rust engine
and its Python distribution from human-pushed `core-vX.Y.Z` tags through
[`release.yml`](.github/workflows/release.yml): set the workspace version in
`Cargo.toml`, add a `## X.Y.Z` entry to [`crates/CHANGELOG.md`](crates/CHANGELOG.md),
merge, then follow [release/ENGINE-RELEASE.md](release/ENGINE-RELEASE.md). The
workflow builds and tests every wheel and the sdist, creates the GitHub Release
with `SHA256SUMS`, an SBOM and attestations, and uploads to PyPI only after a
maintainer approves the `pypi` environment.

**Toolkit (`fair-bioheaders`, `fhr`).** Since 0.14.0 these are released from
[FAIR-bioHeaders-Tools-Python](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python)
by its own release workflow. `release.yml` here no longer builds or publishes
them, and `v*` tags in this repository start no release. The old copy
of the toolkit was removed from this repository (Tools#266).

## License of contributions

New project contributions from March 2025 onward use [MPL-2.0](LICENSE). David Molik left USDA in February 2025. Historical USDA public-domain material remains public domain within the United States; its original notice is preserved in LICENSE. Previously granted permissions and third-party terms remain intact. The project includes both historical material and subsequent MPL-2.0 contributions; file notices and history identify provenance. New contributions must have the rights needed for their declared license; retain source notices.
