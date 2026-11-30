# Research: Engine wheels and release path (specs/007)

Date: 2026-11-29. Base: Tools `main` `4c38a0d`. Local probes ran in
`~/.cache/p14impl/wheels` with maturin 1.16.0, Rust 1.100.0 (pinned release
toolchain) and Rust 1.85.0 (MSRV), on Linux x86_64. Each entry gives the
decision, why, and what else was considered.

## R1. Where the release workflow lives, and how much it reuses

**Decision.** Tools' `.github/workflows/release.yml` is rewritten as the engine
release workflow (`core-v*.*.*` tags plus a manual recovery dispatch). Build
and installed-suite jobs move into a new reusable workflow,
`.github/workflows/engine-wheels.yml` (`on: workflow_call`). Both
`engine-python.yml` (PRs and `main`) and `release.yml` call it, so the release
builds and tests exactly what PR CI builds and tests. The PyPI upload job stays
a plain job inside `release.yml`.

**Rationale.** The PyPI pending publisher names `release.yml`; the OIDC token
of a job defined in `release.yml` carries that workflow, which is what PyPI
checks. Putting the upload inside a reusable workflow would change the job's
workflow identity, so it stays in `release.yml`. Reusing the build definition
removes drift between CI and release. Spec "Release-workflow decision" gives
why the old `v*` jobs are removed rather than kept.

**Alternatives.** (a) Copy the build matrix into `release.yml`: two copies to
keep in step. (b) Keep `v*` jobs plus an engine job: leaves a live upload path
for `fair-bioheaders`/`fhr` from Tools. (c) A new `engine-release.yml`: the
pending publisher would reject it.

## R2. Build mechanics per target

**Decision.**

| Target | Runner | How built | Wheel platform tag |
| --- | --- | --- | --- |
| manylinux_2_28 x86_64 | `ubuntu-24.04` | `docker run quay.io/pypa/manylinux_2_28_x86_64` | `manylinux_2_28_x86_64` |
| manylinux_2_28 aarch64 | `ubuntu-24.04-arm` | `docker run quay.io/pypa/manylinux_2_28_aarch64` | `manylinux_2_28_aarch64` |
| musllinux_1_2 x86_64 | `ubuntu-24.04` | `docker run quay.io/pypa/musllinux_1_2_x86_64` | `musllinux_1_2_x86_64` |
| musllinux_1_2 aarch64 | `ubuntu-24.04-arm` | `docker run quay.io/pypa/musllinux_1_2_aarch64` | `musllinux_1_2_aarch64` |
| macOS arm64 | `macos-15` | host, `MACOSX_DEPLOYMENT_TARGET=11.0` | `macosx_11_0_arm64` |
| macOS x86_64 | `macos-15-intel` | host, `MACOSX_DEPLOYMENT_TARGET=10.12` | `macosx_10_12_x86_64` |
| Windows x86_64 | `windows-2025` | host (MSVC) | `win_amd64` |
| sdist | `ubuntu-24.04` | `maturin sdist` | n/a |

All builds: `maturin==1.16.0` (exact in CI; the sdist's build requirement
stays `maturin>=1.9,<2`), `--release --locked`, the pinned toolchain from
`rust-toolchain.toml`, default features only (no `fault-injection`),
`SOURCE_DATE_EPOCH` = tagged commit time. One script,
`release/build-wheel.sh`, runs on the host or inside the container.

**Rationale.** GitHub's `container:` jobs need the runner's Node to run
JavaScript actions inside the container, and that is not supported for Alpine
on arm64. Running Linux builds with `docker run` from the host (checkout and
artifact upload stay on the host) treats all four Linux targets the same and
still builds natively on each CPU. The existing `container:` jobs are replaced
for uniformity. Fixed deployment targets make the wheel file names exact,
which the upload-set guard (R7) needs; 11.0 is the arm64 minimum and 10.12 the
Rust x86_64 macOS minimum.

**Alternatives.** `PyO3/maturin-action` (another third-party action and its
own Docker logic; not needed). Cross-compiling aarch64 or macOS x86_64 on
other hosts (Tier 3 by #210 definition, and not runtime evidence).

## R3. sdist contents and source builds (probed)

**Findings.** `maturin sdist -m crates/fair-bioheaders-tools-python/Cargo.toml`
produces a 183 KB sdist that rewrites the workspace to the three needed crates
(core, bundles, python), includes `Cargo.lock`, the bundle data and the Python
package, and excludes the toolkit, the C ABI crate and `rust-toolchain.toml`
(so a source build uses the user's toolchain, not 1.100.0). The workspace
version `0.1.0-dev` becomes `0.1.0.dev0`.

- `[tool.maturin] locked = true` makes a pip source build use `--locked`;
  `pip wheel` from the sdist built successfully in 67 s.
- The python crate compiles on Rust 1.85.0 with `--locked`
  (`cargo +1.85.0 check -p fair-bioheaders-tools-python`); the existing MSRV
  job excludes it, so the sdist MSRV build becomes its MSRV evidence.
- **With no Rust installed, maturin ≥1.9 downloads a Rust toolchain itself**
  and the build succeeds (probed with an empty `PATH`). With
  `MATURIN_NO_INSTALL_RUST=1` the build fails during metadata generation with
  "Cargo, the Rust package manager, is not installed or is not on PATH. This
  package requires Rust and Cargo…". The spec's FR-005 was corrected to test
  the failure with automatic download disabled and to document the default.

**Decision.** CI job `sdist-source`: build the wheel from the sdist with Rust
1.85.0 and run the installed suite; then, with an empty `PATH` and
`MATURIN_NO_INSTALL_RUST=1`, require the failure and the Rust message (checked
by a Python step).

## R4. Interpreters per runtime environment

**Decision.** Native hosts run CPython 3.9 and the newest stable CPython
(`actions/setup-python` `3.x`; the actual version is recorded in the receipt).
AlmaLinux 8 (glibc 2.28) runs `python39` on both CPU families. Alpine runs its
distribution `python3` on both CPU families.

**Rationale.** abi3-py39 means one file serves every CPython ≥3.9; testing the
floor and the newest release on native hosts brackets it. AlmaLinux 8 packages
3.9; Alpine packages only one Python 3. Building 3.9 for Alpine would test an
interpreter no Alpine user has. Free-threaded CPython cannot load abi3 wheels
and is not promised.

## R5. Installed-suite mechanics

**Decision.** One script, `release/installed-suite.sh`, runs on hosts or
in `docker run` (AlmaLinux 8, Alpine). It: clones the two pinned specification
corpora with `core.autocrlf=false`; creates a fresh venv outside the checkout;
upgrades pip (old pips do not know `manylinux_2_28`); installs `pytest` and the
wheel with `--no-index --find-links <dir> --only-binary :all:` so the sdist
can never be chosen; checks `_native.FAULT_INJECTION is False` and that the
package version equals the expected version; runs the existing Python-native
suite (`crates/fair-bioheaders-tools-python/tests`) from a temporary
directory; and prints the receipts. Inside containers it passes `CI` and the
`FH_*` variables so the conftest guards behave as on hosts. On Windows the
venv uses `Scripts/` and paths are converted with `cygpath -m`, and
`core.autocrlf` is set to false before checkout.

**Rationale.** The existing conftest already enforces installed-not-source,
corpus digests and counts, and fails on any skip or zero collection; reusing it
satisfies the native-language CI rule. `--only-binary` closes the gap where pip
could fall back to building.

## R6. Licence files, third-party notices and SBOM (probed)

**Decision.**

- Commit `crates/fair-bioheaders-tools-python/LICENSE` (a byte copy of the
  root `LICENSE`; a pytest asserts equality) and
  `crates/fair-bioheaders-tools-python/THIRD-PARTY-LICENSES.yaml` generated by
  `cargo-bundle-licenses 5.0.0 --format yaml` (110 crates; about 1.1 MB). The
  pyproject adds PEP 639 `license-files = ["LICENSE",
  "THIRD-PARTY-LICENSES.yaml"]`. Probed: both land in the sdist and in the
  wheel's `dist-info/licenses/`, with `License-File` metadata.
- CI job `notices` regenerates the file and fails if it differs
  (`--previous … --check-previous`), so a lockfile change without a notices
  update fails.
- maturin 1.16 already embeds a CycloneDX SBOM in every wheel
  (`dist-info/sboms/…cyclonedx.json`, PEP 770). The release additionally
  generates one source-level SBOM with `cargo-cyclonedx 0.5.10`
  (`--target all --spec-version 1.5`) over the python crate, attaches it to the
  GitHub Release and attests it.

**Rationale.** #210 §1 names `cargo-bundle-licenses` (Bioconda expects it) and
one notice set from `Cargo.lock`. The notice file covers all targets'
dependencies, a superset of each wheel. cargo-deny remains the licence gate.

## R7. Upload-set guard, version preflight and checksums

**Decision.** `release/engine_release.py` (stdlib only, Python 3.11+):

- `preflight --tag core-vX.Y.Z`: tag shape; `X.Y.Z` is a final release (no
  pre/dev/local parts); equals `[workspace.package] version` and the bundles
  dependency version in `Cargo.toml`; an entry `## X.Y.Z` exists in
  `crates/CHANGELOG.md` and its text is written to a notes file. The workflow
  separately checks the tagged commit is an ancestor of `origin/main`.
- `check-dist DIR --version X.Y.Z`: the directory holds exactly the seven
  expected wheel names (R2 tags, `cp39-abi3`) plus
  `fair_bioheaders_tools-X.Y.Z.tar.gz`, nothing else; each wheel's
  `METADATA` has `Name: fair-bioheaders-tools` and `Version: X.Y.Z`.
- `sums DIR`: writes `SHA256SUMS` (sorted, `sha256sum` format) and, with
  `--verify`, checks files against an existing one (recovery path).

Tests in `release/engine_release_test.py` cover good and bad tags, version
mismatch, a seeded `fair_bioheaders-…whl` / `fhr-…` file, a missing wheel, an
extra wheel, and SHA256SUMS round trips (SC-003). `engine-python.yml` also runs
`check-dist` on the real PR build with the PR's version, so the guard is
exercised on real artifacts every PR.

**Location.** The release tooling lives in `release/` (`engine_release.py`,
its tests, `build-wheel.sh`, `installed-suite.sh`, the runbook
`ENGINE-RELEASE.md`), not in `scripts/`, `tests/` or `docs/`: those are
Python-toolkit paths owned by Tools-Python, and the `python-owned-paths`
check fails PRs that add files there. Because `release/` is outside pytest's
`testpaths`, the `release-checks` job runs its tests explicitly.

## R8. Attestations and publication order

**Decision.** `release.yml` job order: `preflight` → `wheels` (reusable;
all-or-nothing, FR-014) → `assemble` (download all, `check-dist`, SBOM,
`SHA256SUMS`, `actions/attest@v4.2.2` build provenance over
`subject-checksums: SHA256SUMS`, and an SBOM attestation; permissions
`id-token: write`, `attestations: write`) → `github-release` (`gh release
create TAG files --verify-tag --notes-file`, not draft) → `pypi` (environment
`pypi`, `id-token: write` only, downloads the same artifact, re-runs
`check-dist`, `pypa/gh-action-pypi-publish` at the existing pinned v1.14.2 SHA,
which produces PEP 740 attestations by default under trusted publishing).

Recovery (`workflow_dispatch`, input `tag`): refuses non-`core-v*`, downloads
the Release's wheels, sdist and `SHA256SUMS`, verifies sums, runs `check-dist`,
publishes with `skip-existing: true` in environment `pypi`. No rebuild.

**Rationale.** Clarification Q2 (GitHub Release before PyPI; recovery reuses
its files). Attesting via the checksums file covers every release file in one
step.

**Review fix (Tools#233, round 1).** Release artifacts are staged in
`$RUNNER_TEMP/release-dist`, never in the tracked `release/` tooling directory
(staging there made `check-dist` see the tooling as unexpected files on a real
tag). `release/stage-release.sh` (check-dist, source SBOM, `SHA256SUMS`) is
shared by `release.yml` `assemble` and `engine-python.yml` `release-checks`, so
every PR runs the release layout; `engine_release.py` refuses any directory
holding git-tracked files.

## R9. Reproducibility comparison (report-only)

**Decision.** `engine-python.yml` job `supplemental-reproducibility` builds the
manylinux x86_64 wheel a second time in a separate job and compares file and
member SHA-256s against the first, writing the result to the job summary. It
never fails the workflow and is not called by `release.yml` (SC-007).

## R10. Tools-Python engine-mode CI (Clarification Q3)

**Decision.**

- Pin file `.github/engine-pin.json` in Tools-Python:
  `{"repository": "FAIR-bioHeaders/FAIR-bioHeaders-Tools", "commit":
  "<40-hex>", "version": "0.1.0.dev0", "abi": "0.1"}`. First pin: Tools
  `main` `4c38a0d6d91e83e243c297988c56b0a63287cd76` (ABI 0.1, as merged; the
  #214 parent-link ABI 0.2 is not included, #205 E-1).
- New workflow `.github/workflows/engine.yml`, job `engine-mode`: checks out
  Tools at the pinned commit (fails if it is not reachable from Tools `main`
  or a `core-v*` tag); builds the wheel with the pinned toolchain and maturin;
  installs the toolkit and the wheel outside the checkout; checks the
  installed engine's version and ABI against the pin and the toolkit's
  `REQUIRED_ABI`; runs the toolkit suite with `BIOHEADERS_ENGINE=rust`,
  `BIOHEADERS_ENGINE_TRACE` and a new `FHR_REQUIRE_ENGINE=1`.
- `tests/engine_backend_test.py`: `require_engine()` fails instead of skipping
  when `FHR_REQUIRE_ENGINE=1`, matching the existing `FHR_REQUIRE_*` pattern
  (Python-native missing-suite guard). The default job is unchanged.

**Rationale.** Building from a pinned public commit needs no token, no
cross-repository artifact access and nothing that expires; the pin is one
reviewable file. After the first upload the pin can move to `core-v0.1.0`.

**Alternatives.** Downloading Tools' workflow artifact (needs a cross-repo
token with `actions:read`; artifacts expire after 90 days). Installing from
PyPI (not published yet).

## R11. Version, changelog and documentation

**Decision.** Workspace version `0.1.0` (and the bundles dependency
`version`), `Cargo.lock` updated by `cargo update -w --offline`. A new
`crates/CHANGELOG.md` holds the core/engine history, separate from the
toolkit's `CHANGELOG.md`; its `## 0.1.0` entry is the GitHub Release notes. The
human runbook is `release/ENGINE-RELEASE.md`. The crate README gains supported
platforms, install paths, source-build prerequisites (and the automatic Rust
download), engine identity and rollback. `CONTRIBUTING.md` and `README.md`
release paragraphs that describe the old toolkit path are updated to point at
Tools-Python and the runbook. `container.yml` stays until the #206 cleanup;
nothing calls it from `release.yml` any more.

## R12. Pinned action and tool versions

| Item | Version | Pin |
| --- | --- | --- |
| actions/attest | v4.2.2 | `1e69f48acb82d1966a394da916b4c1698aa569d6` |
| pypa/gh-action-pypi-publish | v1.14.2 (existing) | `dc37677b2e1c63e2034f94d8a5b11f265b73ba33` |
| checkout / setup-python / upload / download | existing repo pins | unchanged |
| maturin | 1.16.0 | pip `==` |
| cargo-bundle-licenses | 5.0.0 | `cargo install --locked` |
| cargo-cyclonedx | 0.5.10 | `cargo install --locked` |
