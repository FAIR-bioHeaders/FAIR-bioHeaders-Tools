# Implementation Plan: Engine wheels and release path for `fair-bioheaders-tools`

**Branch**: `p14-engine-wheels` (spec `specs/007-engine-wheels-release`) | **Date**: 2026-11-29 | **Spec**: [spec.md](spec.md)

**Input**: Feature specification from `specs/007-engine-wheels-release/spec.md`

## Summary

Turn the Phase 1 PyO3 binding into a releasable `fair-bioheaders-tools`
distribution: seven abi3-py39 wheels plus an sdist, each tested from its
installed form on its runtime target, with licence files, third-party notices
and SBOMs; a reusable build/test workflow shared by PR CI and the release; and
Tools' `release.yml` rewritten as an engine-only `core-v*` release that gates
everything all-or-nothing, creates a GitHub Release with `SHA256SUMS`, SBOM and
attestations, then uploads to PyPI in the `pypi` environment after human
approval. Separately, Tools-Python CI builds the engine from a pinned Tools
commit and runs the toolkit's engine mode with a no-skip guard. Version 0.1.0,
ABI 0.1 as merged. No tag, release or upload is made by this work.

## Technical Context

**Language/Version**: Rust 2024 edition, MSRV 1.85, release toolchain 1.100.0; Python ≥3.9 (abi3); workflow YAML and POSIX shell; release checks in Python ≥3.11 stdlib.

**Primary Dependencies**: PyO3 0.30 (existing), maturin 1.16.0 (CI pin; `>=1.9,<2` for sdist builds), cargo-bundle-licenses 5.0.0, cargo-cyclonedx 0.5.10, actions/attest v4.2.2, pypa/gh-action-pypi-publish v1.14.2 (existing pin).

**Storage**: N/A (artifacts: GitHub Actions artifacts, GitHub Release assets, PyPI).

**Testing**: existing Python-native pytest suite in `crates/fair-bioheaders-tools-python/tests` from the installed wheel; new `tests/engine_release_test.py` (pytest) for the release checks; Tools-Python toolkit suite in engine mode.

**Target Platform**: manylinux_2_28 x86_64/aarch64, musllinux_1_2 x86_64/aarch64, macOS arm64 (11.0) and x86_64 (10.12), Windows x86_64; GitHub-hosted runners `ubuntu-24.04`, `ubuntu-24.04-arm`, `macos-15`, `macos-15-intel`, `windows-2025`.

**Project Type**: Rust library workspace with a Python extension distribution; CI/release workflows.

**Performance Goals**: release run completes within the per-job timeouts (build ≤40 min, installed ≤30 min); no engine performance change.

**Constraints**: publisher contract (`release.yml`, environment `pypi`, repo Tools); native builds only; no secrets beyond `GITHUB_TOKEN`/OIDC; all actions SHA-pinned; agents never tag/upload/merge; local disk ~18 GB (clean `target/`).

**Scale/Scope**: 8 artifacts per release; ~16 CI jobs per PR run; 2 PRs (Tools, Tools-Python).

## Constitution Check

*GATE: Must pass before Phase 0 research. Re-check after Phase 1 design.*

The constitution (draft 0.1.0) governs the Python toolkit; the applicable
principles here:

| Principle | Status |
| --- | --- |
| I. Specification is the contract | Pass — no schema/semantics change; corpora pins unchanged. |
| II. Exact bytes | Pass — corpora cloned with `core.autocrlf=false` on every platform (Windows included). |
| III. Fail closed | Pass — every gate fails the release; upload-set guard; tag/version preflight. |
| V. Compatible, small, tested | Pass — `fair-bioheaders`/`fhr`, `bioheaders` and CLI untouched; new checks have tests. |
| Verification gates | Pass — toolkit gates still run in `pytest.yaml`; this feature adds engine gates. |
| Decision boundaries | Pass — publication, tags and environment approval stay human (runbook). |

Post-design re-check: unchanged, pass. No complexity exceptions.

## Project Structure

### Documentation (this feature)

```text
specs/007-engine-wheels-release/
├── spec.md
├── plan.md
├── research.md
├── data-model.md
├── quickstart.md
├── contracts/
│   ├── release-workflow.md
│   ├── engine-release-cli.md
│   └── engine-pin.md
├── checklists/requirements.md
└── tasks.md            # /speckit-tasks
docs/ENGINE-RELEASE.md  # human release runbook
```

### Source Code

```text
# FAIR-bioHeaders-Tools (PR 1)
.github/workflows/engine-wheels.yml      # new: reusable build + installed + sdist jobs
.github/workflows/engine-python.yml      # calls engine-wheels.yml; toolkit-both-modes; notices; release-checks; supplemental-reproducibility
.github/workflows/release.yml            # rewritten: core-v* engine release + recovery
scripts/engine/build-wheel.sh            # new
scripts/engine/installed-suite.sh        # new
scripts/engine_release.py                # new
tests/engine_release_test.py             # new
crates/CHANGELOG.md                      # new (core/engine history)
crates/fair-bioheaders-tools-python/{pyproject.toml,README.md,LICENSE,THIRD-PARTY-LICENSES.yaml}
Cargo.toml, Cargo.lock                   # version 0.1.0
docs/ENGINE-RELEASE.md, CONTRIBUTING.md, README.md, CHANGELOG.md (Unreleased note)

# FAIR-bioHeaders-Tools-Python (PR 2)
.github/engine-pin.json                  # new
.github/workflows/engine.yml             # new: engine-mode job
tests/engine_backend_test.py             # FHR_REQUIRE_ENGINE guard
CHANGELOG.md                             # Unreleased note
```

**Structure Decision**: workflow-and-packaging changes in place; no new crates.

## Complexity Tracking

None.
