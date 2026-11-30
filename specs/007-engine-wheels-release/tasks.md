# Tasks: Engine wheels and release path for `fair-bioheaders-tools`

**Input**: `specs/007-engine-wheels-release/` (spec, plan, research, data-model, contracts)

**Tests**: included where the spec requires guards (release checks, no-skip guard).

## Format: `[ID] [P?] [Story] Description`

## Phase 1: Setup

- [x] T001 Open draft PRs early: Tools `p14-engine-wheels` → `main`; Tools-Python `p14-engine-mode-ci` → `main`; fill receipt blocks; request `molikd` as reviewer.
- [x] T002 Bump `[workspace.package] version` and the bundles dependency `version` to `0.1.0` in `Cargo.toml`; update `Cargo.lock` (`cargo update -w --offline`); check nothing else asserts `0.1.0-dev`.

## Phase 2: Foundational

- [x] T003 [P] `release/engine_release.py` (`preflight`, `version`, `check-dist`, `sums`) per contracts/engine-release-cli.md.
- [x] T004 [P] `release/engine_release_test.py`: tag/version/changelog cases, seeded foreign file, missing/extra wheel, METADATA mismatch, SHA256SUMS round trip and tamper; crate `LICENSE` equals root `LICENSE`.
- [x] T005 [P] `crates/CHANGELOG.md` with the `## 0.1.0` entry (Phase 1 read/validate/verify, parent-link and strip Rust APIs, ABI 0.1, platforms).
- [x] T006 [P] `release/build-wheel.sh` (host or container; rustup bootstrap when absent; maturin 1.16.0; `--release --locked`; compatibility flag; `SOURCE_DATE_EPOCH`).
- [x] T007 [P] `release/installed-suite.sh` (corpora with `core.autocrlf=false`; fresh venv; `--no-index --only-binary :all:`; FAULT_INJECTION and version checks; run suite outside checkout; Windows `Scripts/` + `cygpath -m`).

## Phase 3: US1 — install without a compiler (P1)

- [x] T008 [US1] Crate packaging: `pyproject.toml` (`license-files`, `locked = true`, classifiers, URLs), committed `LICENSE` copy and regenerated `THIRD-PARTY-LICENSES.yaml` after T002.
- [x] T009 [US1] `.github/workflows/engine-wheels.yml` (reusable): `build` matrix of seven targets + sdist (docker for Linux, host for macOS/Windows; fixed `MACOSX_DEPLOYMENT_TARGET`); `installed` matrix per data-model runtime table (docker for AlmaLinux 8 and Alpine on both CPUs; 3.9 + 3.x on hosts); optional `version` input.
- [x] T010 [US1] `.github/workflows/engine-python.yml`: call engine-wheels.yml; keep `toolkit-both-modes` on the new artifact name; add `notices` (cargo-bundle-licenses check-previous) and `release-checks` (`engine_release.py check-dist` on the real build, plus seeded-foreign-file negative).

## Phase 4: US2 — release with one tag and one approval (P1)

- [x] T011 [US2] Rewrite `.github/workflows/release.yml` per contracts/release-workflow.md (preflight → wheels → assemble → github-release → pypi; dispatch recovery), with the decision comment.
- [x] T012 [US2] Docs: `release/ENGINE-RELEASE.md` (done in plan; re-check against final workflow), `CONTRIBUTING.md` and `README.md` release paragraphs, `CHANGELOG.md` Unreleased note.

## Phase 5: US3 — Tools-Python engine-mode CI (P2)

- [x] T013 [US3] Tools-Python `.github/engine-pin.json` (Tools `4c38a0d6…`, `0.1.0.dev0`, ABI `0.1`).
- [x] T014 [US3] Tools-Python `tests/engine_backend_test.py`: `FHR_REQUIRE_ENGINE=1` makes the engine-absent skip a failure; test of the guard itself.
- [x] T015 [US3] Tools-Python `.github/workflows/engine.yml` job `engine-mode` per contracts/engine-pin.md; `CHANGELOG.md` Unreleased note.

## Phase 6: US4 — source builds (P3)

- [x] T016 [US4] `sdist-source` job in engine-wheels.yml: wheel from sdist on Rust 1.85.0 + installed suite; empty-PATH + `MATURIN_NO_INSTALL_RUST=1` failure with the Rust message (Python-checked).
- [x] T017 [US4] Crate README: platforms, binary/source installs, automatic Rust download, minimum pip, engine identity, rollback.

## Phase 7: US5 — provenance (P3)

- [x] T018 [US5] In release.yml `assemble`: cargo-cyclonedx SBOM, `SHA256SUMS`, `actions/attest` provenance (subject-checksums) and SBOM attestation. (Same file as T011; do together.)
- [x] T019 [US5] `supplemental-reproducibility` job in engine-python.yml (report-only).

## Phase 8: Polish and evidence

- [x] T020 Local checks: `pytest release/engine_release_test.py`, `ruff`/`black`/`isort` on new Python, `actionlint` if available, local sdist + wheel build + installed suite on Linux x86_64; clean `target/`.
- [ ] T021 Push, collect CI evidence on both PRs, fix failures with new commits; update receipt blocks and PR bodies; request independent review by a different model.

## Dependencies

T002 → T008 → T009/T010 → T011/T018. T003/T004 before T010/T011. T006/T007 before T009. Tools-Python T013–T015 are independent of the Tools PR (pin is current `main`).
