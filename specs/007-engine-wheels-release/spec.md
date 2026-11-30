# Feature Specification: Engine wheels and release path for `fair-bioheaders-tools`

**Feature Branch**: `p14-engine-wheels` (spec directory `specs/007-engine-wheels-release`)

**Created**: 2026-11-29

**Status**: Draft

**Input**: User description: "Project 14, Adam's lane: deliver the Python engine
distribution `fair-bioheaders-tools` (Rust core via PyO3/maturin,
`crates/fair-bioheaders-tools-python` in FAIR-bioHeaders-Tools) as installable
wheels, with a release workflow, ready for a human-approved first PyPI upload.
Owning issues: Tools-Python #2 (wheels, source builds, installed compatibility
checks) and #4 (PyPI publication), plus Tools #210 (artifact/release design and
David's decisions). Tools' `release.yml` currently publishes
`fair-bioheaders`/`fhr` on `v*` tags; the engine release must trigger on
`core-v*` tags only and must not republish `fair-bioheaders`/`fhr` from Tools.
Also make Tools-Python CI able to run engine-mode tests against a pinned engine
build without depending on unpublished artifacts. Coordinate with
Tools-Python #1."

## Background and authority

This feature implements decisions that are already made; it does not reopen
them.

- **Tools#210 design record, addenda and maintainer decisions (2026-11-25)**,
  accepted by David: maturin/PyO3 `abi3-py39` wheels plus an sdist; Tier 1 =
  linux x86_64 and aarch64 glibc and macOS arm64; Tier 2 = macOS x86_64 (while
  native Intel runners exist, decision 20), Windows x86_64 and linux musl
  (Python only); `manylinux_2_28` floor **tested explicitly** in a glibc 2.28
  environment and the musl build **exercised on Alpine** (decision 17);
  free-threaded CPython not promised; `SHA256SUMS` and build-provenance
  attestations; PEP 740 attestations from trusted publishing; a CycloneDX SBOM;
  one third-party notice set from `Cargo.lock`; core tags `core-vX.Y.Z`;
  released artifacts never deleted or overwritten (yank and fix forward).
- **Decision 3 / Tools-Python#4**: the engine distribution name is
  `fair-bioheaders-tools`; `fair-bioheaders`, `bioheaders` and `fhr` keep their
  roles and stay pure Python; the toolkit pins the engine exactly (`==`).
- **PyPI pending publisher (Adam, 2026-11-25)** for `fair-bioheaders-tools`:
  repository `FAIR-bioHeaders/FAIR-bioHeaders-Tools`, workflow `release.yml`,
  environment `pypi`. A different workflow filename, repository or environment
  would make the first upload fail.
- **Decision 5 (applied 2026-11-25)**: the Tools `pypi` environment requires
  approval from Adam or David; tag ruleset "Release tags: maintainers only"
  (id 28108285) restricts `v*` and `core-v*` tags to admins. Rechecked
  2026-11-29: both still active; the `pypi` environment has no deployment-ref
  policy.
- **Relocation (Tools#206)**: `fair-bioheaders`/`fhr` 0.14.0 were released
  from Tools-Python on 2026-11-27 through Tools-Python's own `release.yml`.
  Tools' old publishers for those two projects are scheduled for removal by a
  human; until then they still accept uploads from Tools' `release.yml`.
- **Zenodo (Tools#206 step A, 2026-11-26)**: the Tools repository's Zenodo
  webhook is deleted, so a Tools GitHub Release no longer becomes a version of
  the old "FHR File Converter" concept. A core-specific Zenodo concept does not
  exist yet.
- **Existing Phase 1 state (specs/006, Tools `main` `4c38a0d`)**: the
  `engine-python.yml` workflow already builds abi3 wheels for
  `manylinux_2_28` x86_64/aarch64, `musllinux_1_2` x86_64 and macOS arm64 and
  runs the Python-native suite from the installed wheel (including AlmaLinux 8
  and Alpine). It publishes nothing. No sdist, Windows, macOS x86_64 or
  musllinux aarch64 artifact exists, and the workspace version is `0.1.0-dev`.
- **Tools-Python today**: the toolkit's opt-in engine adapter
  (`bioheaders/_engine.py`) and `tests/engine_backend_test.py` exist, but CI
  never installs an engine, so every engine-mode test is skipped as NOT_RUN.
- **Process (#296, decision 21)**: Spec Kit; development branch with PR to
  `main`; independent review by a different actual model; PR receipt block;
  agents never merge, tag, upload or change registry/account settings.

### Release-workflow decision (recorded reasoning)

Tools' `.github/workflows/release.yml` is **repurposed to be the engine release
workflow** rather than extended with an extra job or replaced by a new file:

1. The pending publisher binds the first `fair-bioheaders-tools` upload to the
   exact filename `release.yml` in Tools, so the engine must publish from that
   file; a new workflow file is not an option without a human changing the
   publisher.
2. Keeping the old `v*` jobs alongside an engine job would leave a live path
   that can build and upload `fair-bioheaders`/`fhr` from the old repository
   while Tools' old trusted publishers for those projects still exist. Those
   distributions are now released only from Tools-Python, so that path is
   obsolete and a hazard (Tools#210 addendum 2; Tools#206 D6).
3. A single trigger namespace (`core-v*` only) makes it impossible for one tag
   to start both paths, and the existing tag ruleset already restricts
   `core-v*` to admins.
4. GHCR publishing has moved to Tools-Python, so the `container` job in Tools'
   release path is removed with the `v*` path. Retiring `container.yml` and
   the rest of the Python toolkit from Tools stays with the Tools#206 cleanup
   and is not part of this feature.

## Clarifications

### Session 2026-11-29

Answers from Adam, relayed by the Project 14 coordinator; each chose the
recommended option.

- Q: What gates the PyPI upload across tiers? → A: All or nothing. Every
  Tier-1 and Tier-2 target must build and pass its installed suite before any
  upload (FR-014).
- Q: Where are release outputs published? → A: A published (not draft) GitHub
  Release in Tools for each `core-v*` tag, holding the wheels, sdist,
  `SHA256SUMS` and SBOM; recovery reuses those files (FR-016, FR-017). The
  Tools Zenodo webhook was removed on 2026-11-26, which is the separation #206
  decision 1 and the #205 S0 Zenodo precondition asked for.
- Q: How far does the toolkit's engine dependency go? → A: Pinned in
  Tools-Python CI only, built from a pinned Tools commit; no declared
  dependency or extra yet (FR-022).

Coordinator notes recorded with the session:

- The #205 S0 preconditions (comment 7263832917) for the first core tag are
  met by this feature for the release path: removing the old `v*`
  `fair-bioheaders`/`fhr` jobs from Tools' `release.yml` before any core tag is
  consistent with #206 D6 step 5, while the file itself must stay because the
  pending publisher names it. Deleting `container.yml` and the rest of the
  toolkit stays with the #206 cleanup, which is gated on 0.14.0 Bioconda/GHCR
  verification.
- The #214 parent-link C ABI export (ABI 0.2) is **not** in `core-v0.1.0`
  unless David decides otherwise (#205 E-1 is open). This feature targets the
  ABI as merged on `main`: `0.1`.

## User Scenarios & Testing *(mandatory)*

### User Story 1 - Install the engine without a compiler (Priority: P1)

A Python user on a supported platform runs a normal package install of
`fair-bioheaders-tools` and gets a prebuilt binary that loads and verifies
files, with no Rust or C toolchain present.

**Why this priority**: binary wheels are the product; without them no one can
use the engine from Python, and the toolkit cannot depend on it.

**Independent Test**: build the full wheel set from one commit, install each
wheel into a clean environment outside the checkout on its target platform,
and run the Python-native acceptance suite there.

**Acceptance Scenarios**:

1. **Given** a wheel built for a Tier-1 or Tier-2 target, **When** it is
   installed in a fresh environment on that platform with no compiler
   available, **Then** the Python-native acceptance suite (API, errors,
   streaming, frozen-suite receipt, bundle provenance, missing/zero/skipped
   guards) passes from the installed package.
2. **Given** the Linux glibc wheels, **When** they are installed in an
   environment whose C library is exactly glibc 2.28, **Then** the same suite
   passes, proving the declared floor.
3. **Given** the musl wheels, **When** they are installed in Alpine on x86_64
   and on arm64, **Then** the same suite passes.
4. **Given** the lowest supported CPython (3.9) and the newest stable CPython,
   **When** the same abi3 wheel is installed in each, **Then** the suite passes
   in both.
5. **Given** an unsupported interpreter or platform (for example free-threaded
   CPython, CPython 3.8, or Windows arm64), **When** a user installs,
   **Then** the installer either falls back to the source distribution or
   refuses with a clear "no compatible distribution" outcome; it never
   installs a wheel that then fails at import.

---

### User Story 2 - Maintainer releases the engine with one tag and one approval (Priority: P1)

A maintainer pushes an annotated `core-vX.Y.Z` tag on a reviewed, merged
commit. The release workflow builds every artifact, tests each from its
installed form, assembles checksums, provenance and SBOM, and then waits. After
a maintainer approves the `pypi` environment, exactly the engine's files are
uploaded to PyPI with attestations.

**Why this priority**: this is the deliverable that turns built wheels into a
first public release, and it must be safe on the first run because the
pending publisher is consumed by it.

**Independent Test**: run the release workflow's build-and-check stages on a
throwaway branch or tag-less dry run and confirm the upload stage receives only
`fair_bioheaders_tools-*` files, that all checks gate it, and that it requests
the `pypi` environment; no real tag or upload is made by agents.

**Acceptance Scenarios**:

1. **Given** a `core-vX.Y.Z` tag, **When** the workflow runs, **Then** it
   refuses to continue unless the tag version, the workspace version, every
   built artifact's version and the installed package's reported version all
   equal `X.Y.Z`.
2. **Given** any Tier-1 or Tier-2 build or installed-suite failure, **When**
   the workflow reaches publication, **Then** no GitHub Release is created and
   nothing is uploaded (FR-014).
3. **Given** a passing build, **When** the publication stage starts, **Then**
   it pauses for human approval in the `pypi` environment and uploads only
   after approval.
4. **Given** a `vX.Y.Z` tag (the toolkit's old namespace) or any other tag or
   branch push, **When** it reaches Tools, **Then** the release workflow does
   not run and nothing is uploaded.
5. **Given** the upload set, **When** it is inspected before upload, **Then**
   it contains only `fair-bioheaders-tools` wheels and its sdist, and the
   workflow fails if any `fair_bioheaders`, `fhr` or other distribution file is
   present.
6. **Given** a partial upload failure after approval, **When** a maintainer
   re-runs publication for the same tag, **Then** only the files PyPI is
   missing are uploaded, from the same artifacts that were tested, without
   rebuilding.

---

### User Story 3 - Toolkit CI runs engine mode against a pinned engine (Priority: P2)

A Tools-Python contributor opens a PR and CI runs the toolkit's engine-mode
tests (`BIOHEADERS_ENGINE=rust`) against an engine built from a pinned Tools
commit, so engine-mode coverage is real instead of NOT_RUN, without relying on
an unpublished or expiring artifact.

**Why this priority**: it makes Tools-Python#1's opt-in engine backend
verifiable continuously before and after the first upload, but the release
itself does not depend on it.

**Independent Test**: on a Tools-Python PR, CI builds or obtains the engine
from the recorded Tools commit, installs it with the toolkit outside the
checkout, and the engine-mode tests run and pass with a zero-skip guard.

**Acceptance Scenarios**:

1. **Given** the pinned Tools commit recorded in Tools-Python, **When** CI
   runs, **Then** it installs an engine whose reported version, ABI version and
   source commit match the pin, and fails if they do not.
2. **Given** the engine is installed, **When** the engine-mode tests run,
   **Then** none of them is skipped for "engine not installed", and a skipped
   or zero-test run fails the job.
3. **Given** the pin is changed in a PR, **When** CI runs, **Then** the new
   engine is used and the change is reviewable as a one-line diff.
4. **Given** `fair-bioheaders-tools` is later published, **When** the pin
   moves to that release, **Then** the same job can install the published
   version instead of building it; declaring the dependency stays out of this
   feature (FR-022).

---

### User Story 4 - Build from source where no wheel exists (Priority: P3)

A user on a platform without a wheel installs from the sdist with a Rust
toolchain at or above the declared minimum version and gets a working package;
without Rust they get a clear, documented failure.

**Why this priority**: required by Tools-Python#2 and by downstream
distributors (Bioconda), but used by few people directly.

**Independent Test**: install the sdist in a clean environment that has Rust
at the MSRV and run the acceptance suite; install it in one without Rust and
check the failure message.

**Acceptance Scenarios**:

1. **Given** the sdist and a Rust toolchain at the declared minimum version,
   **When** it is installed with locked dependencies, **Then** the build
   succeeds and the acceptance suite passes from the installed result.
2. **Given** the sdist, no Rust toolchain and the backend's automatic
   toolchain download disabled, **When** installation is attempted, **Then**
   it fails before compiling with a message naming the Rust requirement.
3. **Given** the sdist, **When** its contents are listed, **Then** it contains
   the engine sources, lockfile, licence and third-party notices needed for a
   locked build, and nothing from the Python toolkit.

---

### User Story 5 - Verify what was released (Priority: P3)

A downstream packager (Bioconda, GHCR image, Janeway) or security reviewer
checks that a released engine file is exactly what the workflow built and
tested, and from which source it came.

**Why this priority**: required by Tools#210 §4 and Tools-Python#2's handoff
criterion, but it builds on Stories 1 and 2.

**Independent Test**: from the release outputs alone, check a file against
`SHA256SUMS`, verify its build-provenance attestation and PEP 740 attestation,
and read its engine version, ABI version, bundle digest and source commit.

**Acceptance Scenarios**:

1. **Given** a released file, **When** its hash is compared with
   `SHA256SUMS`, **Then** it matches, and the attestation names the Tools
   commit and the release workflow.
2. **Given** the installed package, **When** a user asks it for its
   identity, **Then** it reports package version, engine version, ABI version
   and contract-bundle digest as separate fields.
3. **Given** the SBOM, **When** it is compared with the lockfile used for the
   build, **Then** every Rust dependency in the shipped binary appears with
   its version and licence.

### Edge Cases

- A `core-v*` tag pushed on a commit whose workspace version is still a
  development version (`0.1.0-dev`): the preflight fails before any build.
- A tag pushed that is not on `main`'s history: the workflow fails before
  publication.
- PyPI rejects the first upload (name taken after all, or publisher
  mismatch): nothing else is mutated; the failure and the artifacts remain for
  a human decision; no workaround uploads under another name.
- Old Tools trusted publishers for `fair-bioheaders`/`fhr` still exist: the
  upload-set guard (FR-012) makes them unusable from this workflow regardless.
- Some PyPI files of a version uploaded, others failed: recovery uploads only
  the missing files from the tested artifacts (FR-016); a bad file is yanked,
  never replaced.
- Native Intel macOS runners disappear: the macOS x86_64 target drops to
  Tier 3 per decision 20, and the release must not silently ship an untested
  x86_64 macOS wheel.
- GitHub-hosted JavaScript actions not running inside Alpine containers on
  arm64: musl aarch64 testing must still run natively on arm64 Alpine, not
  under emulation.
- Windows paths with non-ASCII characters and CRLF test fixtures: the
  installed suite must run with the corpus bytes unchanged (no line-ending
  conversion on checkout).
- A wheel built with debug or test-only features (the fault-injection entry
  point): release artifacts must be checked to exclude it.
- The Tools commit pinned by Tools-Python is force-pushed away or the branch
  deleted: the pin must refer to a commit reachable from Tools `main` or a
  `core-v*` tag.
- `pip` too old to recognize `manylinux_2_28`/`musllinux_1_2` tags: the
  documentation names the minimum installer version, and the floor test uses
  an upgraded installer the same way the existing CI does.

## Requirements *(mandatory)*

### Functional Requirements

**Artifacts and platforms**

- **FR-001**: Each release MUST produce one stable-ABI (CPython 3.9+) wheel per
  target: `manylinux_2_28` x86_64 and aarch64, `musllinux_1_2` x86_64 and
  aarch64, macOS arm64, macOS x86_64 and Windows x86_64, plus one sdist. No
  other targets are built for release.
- **FR-002**: Each wheel MUST be built natively on its target OS/CPU family
  (no emulation) from the tagged commit with the locked dependency set and the
  pinned release toolchain, with test-only features disabled.
- **FR-003**: Each wheel's Python-native acceptance suite MUST run from the
  installed wheel, outside the checkout, on its runtime target: Tier 1 on
  native hosts; glibc wheels additionally in a glibc 2.28 environment; musl
  wheels in Alpine on x86_64 and arm64; Tier 2 on native macOS x86_64 and
  Windows x86_64. Native hosts run the lowest supported CPython (3.9) and
  the newest stable CPython; the glibc 2.28 environment runs 3.9 (its
  distribution Python) and Alpine runs its distribution Python 3, since no
  other interpreter is packaged there (plan research R4).
- **FR-004**: The suite MUST keep its existing Python-native guards (frozen
  corpus digests, receipt counts, missing/zero/skipped failure) and MUST exceed
  an import-only smoke test; no Rust-only or foreign-language test may decide
  pass/fail (native-language CI rule).
- **FR-005**: The sdist MUST build with the locked dependency set on a Rust
  toolchain at the declared MSRV (1.85), MUST be installed and tested on at
  least one Linux target from source, and, when no Rust toolchain is present
  and the build backend's automatic toolchain download is disabled
  (`MATURIN_NO_INSTALL_RUST=1`, or offline), MUST fail before compiling with a
  message naming the Rust requirement. The backend's default download of a
  Rust toolchain when none is installed is documented (plan research R3).
- **FR-006**: Every wheel and the sdist MUST include the engine licence
  (MPL-2.0) and one third-party notice set generated from the committed
  lockfile, and MUST carry complete package metadata: name, version, Python
  floor, licence expression, project URLs, classifiers and a README that
  states supported platforms and source-build prerequisites.
- **FR-007**: Release artifacts MUST NOT contain the fault-injection entry
  point; a check MUST prove its absence in every release wheel.
- **FR-008**: The installed package MUST report package version, engine
  version, ABI version and contract-bundle digest as separate fields, and the
  package version MUST equal the core tag's version.

**Release workflow (Tools `.github/workflows/release.yml`)**

- **FR-010**: `release.yml` MUST become the engine release workflow, triggered
  only by `core-v*.*.*` tag pushes plus a manual recovery entry point; it MUST
  NOT trigger on `v*` tags or branches. The previous `fair-bioheaders`/`fhr`
  build, GitHub-release, container and PyPI jobs MUST be removed from it, with
  the reasoning in "Release-workflow decision" recorded in the file and the
  changelog.
- **FR-011**: A preflight MUST fail the run unless the tag is `core-vX.Y.Z`
  with `X.Y.Z` a final (non-development, non-pre-release unless explicitly
  allowed) version equal to the workspace version, and the tagged commit is
  reachable from `main`.
- **FR-012**: Before upload, the workflow MUST verify that the upload set is
  exactly the expected wheel set plus one sdist of `fair-bioheaders-tools` at
  version `X.Y.Z`, and MUST fail if any other distribution file is present.
- **FR-013**: The PyPI upload job MUST run in environment `pypi` (human
  approval required) with only the OIDC permission it needs, using trusted
  publishing (no stored token) so that PEP 740 attestations are produced.
- **FR-014**: Release gating MUST be all-or-nothing: every Tier-1 and
  Tier-2 target (FR-001) must build and pass its installed suite (FR-003), and
  the sdist must pass its source-build check (FR-005), before the GitHub
  Release is created or anything is uploaded. One failure stops the release.
- **FR-015**: The workflow MUST produce `SHA256SUMS` over every release file,
  GitHub build-provenance attestations for every release file, and a CycloneDX
  SBOM generated from the lockfile with its own attestation. Where these are
  published is governed by FR-017.
- **FR-016**: A manual recovery entry point MUST re-publish an existing core
  release's already-tested files to PyPI, uploading only missing files, still
  in environment `pypi`; it MUST NOT rebuild, and it MUST refuse non-`core-v*`
  tags.
- **FR-017**: For each `core-v*` tag the workflow MUST create a published
  (not draft) GitHub Release in Tools holding the wheels, the sdist,
  `SHA256SUMS` and the SBOM, with notes taken from the engine changelog entry.
  The GitHub Release is created only after all gates pass (FR-014) and before
  the PyPI job, and the recovery entry point (FR-016) re-publishes from that
  Release's files.
- **FR-018**: Every action used by the release workflow MUST be pinned to a
  full commit SHA, job permissions MUST be least-privilege, and no secrets
  other than the workflow token and OIDC are used.
- **FR-019**: No agent creates tags, approves the environment, uploads, or
  changes PyPI publishers, environments or rulesets; the first `core-v0.1.0`
  tag and environment approval are human actions, documented as a runbook.

**Tools-Python engine-mode CI (coordinated with Tools-Python#1)**

- **FR-020**: Tools-Python MUST record one pinned Tools engine source (a full
  commit SHA reachable from Tools `main`, or later a `core-v*` tag) in a single
  reviewable place.
- **FR-021**: Tools-Python CI MUST obtain the engine for that pin without any
  unpublished, expiring or cross-repository-credentialed artifact (by building
  the engine wheel from the pinned Tools source inside the job), install it
  with the toolkit outside the checkout, run the toolkit suite in engine mode,
  verify the engine's reported version/ABI against the pin and the toolkit's
  required ABI, and fail on any engine-mode skip or zero-test run.
- **FR-022**: In this feature the engine is pinned in Tools-Python CI only
  (built from the pinned Tools commit). The toolkit declares no dependency or
  extra on `fair-bioheaders-tools`; an exact-pin optional extra waits for a
  toolkit release after the engine is on PyPI (#205 S3a).
- **FR-023**: Engine-mode CI MUST be a separately named job; the existing
  pure-Python suite stays the default and unchanged.

**Documentation and handoff**

- **FR-030**: Installation documentation MUST cover compiler-free binary
  installs, source installs (Rust ≥ MSRV), the missing-wheel failure, minimum
  installer version, how to read the engine identity, and rollback (pin the
  previous version; bad releases are yanked, never replaced). Public reference
  documentation remains Tools-Python#3's.
- **FR-031**: The release runbook MUST give the exact human steps for the
  first release: merge, version check, push annotated `core-v0.1.0`, review
  run results, approve `pypi`, then verify the public PyPI files, hashes,
  attestations, metadata and a clean registry install; plus partial-upload
  recovery and yank procedure. Results are linked on Tools-Python#4, Tools#205
  and specification#296.
- **FR-032**: The release preparation MUST set the workspace version to the
  first release version and add an engine changelog entry, separate from the
  toolkit's `CHANGELOG.md` history.

### Key Entities

- **Core tag** (`core-vX.Y.Z`): human-created, admin-only annotated tag that
  names the engine source; the single trigger for an engine release.
- **Release artifact set**: seven wheels and one sdist of
  `fair-bioheaders-tools` at `X.Y.Z`, each with an installed-suite result, a
  SHA-256 and an attestation.
- **Engine identity**: package version, engine version, ABI version,
  contract-bundle digest and source commit, reported separately.
- **Provenance bundle**: `SHA256SUMS`, build-provenance attestations, SBOM
  with attestation, PEP 740 attestations on PyPI.
- **Engine pin (Tools-Python)**: the recorded Tools commit or tag that
  toolkit CI builds and tests against.

## Success Criteria *(mandatory)*

### Measurable Outcomes

- **SC-001**: On every promised target (7 wheel targets, plus the glibc 2.28
  and Alpine runtime environments), a clean install with no compiler passes the
  full Python-native acceptance suite on the interpreters FR-003 names: 100%
  of promised combinations pass, 0 skipped as missing.
- **SC-002**: A maintainer needs exactly two actions to publish a release
  after merge: push one tag and approve one environment.
- **SC-003**: 0 files other than `fair-bioheaders-tools` artifacts can reach
  PyPI from Tools; demonstrated by the upload-set guard rejecting a seeded
  foreign file in a test run, and by `v*` tags not starting the workflow.
- **SC-004**: 100% of released files can be matched to `SHA256SUMS` and to an
  attestation naming the Tools commit and workflow.
- **SC-005**: Tools-Python CI reports engine-mode tests as run and passed
  (0 NOT_RUN for "engine not installed") on every PR, against the pinned
  engine.
- **SC-006**: The sdist builds and passes the suite on a toolchain at MSRV,
  and fails with a Rust-requirement message within the first build step when
  no toolchain exists and automatic download is disabled.
- **SC-007**: Two independent builds of the Linux x86_64 wheel are compared
  and the result (identical or which members differ) is reported in the PR;
  reproducibility is reported, not claimed.

## Assumptions

- First release version is `0.1.0` (`core-v0.1.0`) with C ABI `0.1`, matching
  the workspace's `0.1.0-dev` line; engine semver is independent of the toolkit's 0.14.x line.
- Phase 1 engine scope (read/validate/verify, specs/006) is what ships; this
  feature adds no engine semantics.
- "Newest stable CPython" means the newest release supported by
  `actions/setup-python` (or the platform package) on the run date; the abi3
  wheel is the same file on both interpreters.
- musllinux aarch64 is included because Tools#210 §2 lists linux musl
  x86_64/aarch64 as Tier 2 for Python and decision 17 asks for Alpine on both
  runner architectures.
- The existing `engine-python.yml` remains the per-PR build-and-test lane; the
  release workflow reuses the same build and installed-suite definitions so
  that what is released is what CI tests.
- Bioconda, GHCR image and Janeway repins are downstream handoffs after the
  upload, not part of this feature; so are Pyodide (not planned, #210 §3.8),
  crates.io (deferred, decision 19) and free-threaded CPython.
- Removing Tools' old `fair-bioheaders`/`fhr` trusted publishers, and the rest
  of the Tools Python cleanup, are human/Tools#206 actions outside this
  feature; this feature does not depend on them because of FR-010 and FR-012.
- Work lands as one Tools PR (wheels, release workflow, docs) and one
  Tools-Python PR (pinned engine CI), each with independent review and a human
  merge.
- Disk is constrained locally (~18 GB free at start); local builds clean their
  `target/` directories, and full platform evidence comes from CI.
