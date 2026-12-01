# Tools #210 — crates.io release design and candidate-readiness assessment

**Status:** planning/design artifact (no publication, no tag, no registry upload, no account setting change).  
**Issue:** [FAIR-bioHeaders/FAIR-bioHeaders-Tools#210](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/210)  
**Coordination:** [Tools #205](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/205), [Specification #296](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/296)  
**Registry-routing direction:** maintainer direction 2026-12-01 (recorded in #210/#205 issue bodies) — crates.io is the primary package publication destination for reviewed public native Rust crates in FAIR-bioHeaders-Tools. This supersedes Tools #210 decision 19 / §3.7 deferring crates.io.  
**Evidence snapshot:** Tools `origin/main` / worktree head `13b9b34` (2026-12-01), local probes run 2026-12-01 in isolated `CARGO_HOME=/tmp/cargo-home-210`.

This document maps every #210 criterion to existing evidence, an actual gap, or a narrowly identified maintainer decision; inventories the current workspace crates; records isolated packaging probes; and defines a candidate-readiness checklist. It does **not** authorize implementation changes, workflows, account settings, tags, uploads, releases, or wrapper-registry publication.

## 1. Criterion-by-criterion acceptance matrix

Legend: **Evidence** = existing accepted artifact/observed fact; **Gap** = work not yet done; **Decision** = narrow maintainer decision required; **NOT_RUN** = not executed / not evidenced. No NOT_RUN/Gap is counted as a pass.

### 1.1 Original #210 acceptance criteria

| #210 criterion | Status | Evidence / gap / decision | Owner / next action |
|---|---|---|---|
| Design release/version identities for engine, ABI, package, supported contract bundle and artifacts; propose explicit pinned-engine packaging rather than loading arbitrary system libraries. | Partial (design evidence; crates.io identity gaps remain) | Evidence: Adam design record #210 [7172852786](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/210#issuecomment-7172852786) defines separate engine semver, ABI version/capability flags, contract-bundle digest, per-package semver, pinned `==`/vendored/exact-JLL compat, `core-vX.Y.Z` tag namespace. Maintainer decisions [7173761576](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/210#issuecomment-7173761576) accepted engine distribution `fair-bioheaders-tools` (PyPI), extendr for R, FFI::Platypus for Perl. Current workspace has `version = 0.2.0` (workspace.package), `rust-version = 1.85`, ABI 0.2 in capi README, releases `core-v0.1.0`/`core-v0.2.0`. Gap: no crates.io crate identity/publication plan was previously accepted (now superseded by Dec 1 direction); all crates `publish = false`; no documented Rust crate versioning policy for crates.io (workspace semver vs per-crate semver, pre-1.0 breaking policy, ABI/package/crate mapping). Decision: confirm public Rust crate names and whether the workspace version remains the crates.io release version for all public crates, or if crates version independently. | Tools #210 owner (this deliverable) proposes identities in §4/§6; maintainer confirms names/versioning. |
| Inventory target artifacts for Python wheels/sdist, R offline vendored builds, Julia JLL and CLI/container/Conda consumers; distinguish compiler-free binary installs from source builds requiring Rust. | Partial | Evidence: Adam design record §2/§3 inventories wheels/sdist (maturin/PyO3 abi3-py39), R vendored source+CRAN binaries, Julia JLL/Yggdrasil, Perl build-at-install CPAN, GHCR, Bioconda/BioContainers. Engine-wheels.yml builds manylinux/musllinux/macos/windows/sdist and tests installed artifacts on Tier 1/2 targets. Release.yml publishes PyPI wheels/sdist for `fair-bioheaders-tools` Python distribution. Gap: no Rust crates.io artifact inventory (crate tarballs, cargo install binary if any CLI crate exists). No Rust CLI crate currently exists in workspace; no `cargo install` target is evidenced. Decision: whether a Rust CLI crate is an offered public artifact; if not, record cargo install as N/A until separately decided. | Tools #210 proposes crate artifact inventory in §3/§4; Rust CLI decision narrow/explicit. |
| Record minimum Rust/toolchain policy, dependency/feature choices, offline reference resolution, license/notices, lock/vendor policy, provenance/SBOM/advisory review and security update responsibilities. | Partial (strong existing evidence; crates.io packaging specifics missing) | Evidence: `rust-version = 1.85`, release toolchain pinned in `rust-toolchain.toml` (1.100.0). `deny.toml` enforces advisories/licenses/bans/sources; license allowlist includes MIT/Apache-2.0/BSD/ISC/Zlib/Unicode-3.0/MPL-2.0 and scoped MIT-0 exception for borrow-or-share. Cargo.lock committed. `cargo-bundle-licenses`/THIRD-PARTY-LICENSES.yaml used for Python wheel notices; release attaches SBOM/attestations. Offline bundles in `fair-bioheaders-tools-bundles` data; jsonschema uses no remote resolution. Gap: crate-packaged README/LICENSE/notices per published crate; cargo-vet remains report-only/zero real audit coverage per existing policy (not a new gate). No crates.io-specific cargo package metadata completeness check in CI. | Tools #210 records policy in §5; crate metadata gaps in §5.2. |
| Plan tested build order, installed artifact checks outside source trees, hashes/attestations, reproducible source inputs and rollback; cross-compilation alone is not runtime support evidence. | Partial | Evidence: release.yml sequence preflight→wheels/installed matrix→assemble→GitHub Release→PyPI; engine-wheels.yml runs installed acceptance outside checkout. core-v* tags used; core-v0.2.0 release exists. Rollback/yank policy in design record §7. Gap: crates.io publication order and clean `cargo add`/consumer checks outside workspace not defined/tested. Cross-compilation not claimed as runtime evidence. | §7 checklist defines crates.io order/checks. |
| Account for existing PyPI trusted publishers, compatibility distribution, GitHub/Zenodo records, GHCR amd64/arm64 and Bioconda/BioContainers/depot availability without assuming names or registry artifacts exist. | Partial | Evidence: PyPI trusted publisher for `fair-bioheaders-tools` exists (Tools repo, release.yml, `pypi` environment) per #210 comments; core-v0.2.0 published on PyPI/GitHub Release. Legacy `fair-bioheaders`/`fhr` are historical Tools-Python responsibilities per Dec 1 direction. GHCR/Bioconda/containers exist for toolkit lines historically; Nextflow pins Bioconda. Zenodo concept 10.5281/zenodo.6762547 historically archived Tools releases (design record addendum 1 noted risk); core-v0.2.0 is a GitHub Release. Gap: explicit Zenodo split/auto-deposit check before any relevant GitHub Release remains required; crates.io identity separate from PyPI. | §6/§7 record separation and Zenodo gate. |
| Identify browser/Pyodide Emscripten delivery only where an actual consumer requires it; do not claim a generic wasm or desktop wheel satisfies that target. | Met (design decision recorded) | Evidence: Adam design record §3.8 "Browser/Pyodide: not planned. No supported browser consumer of the toolkit is identified (#295 §5). A desktop wheel or a generic wasm build would not count." No wasm/Emscripten artifact claimed. | No action unless an actual consumer is identified; would require separate decision/evidence. |
| State separate implementation, human merge, tag/release, registry publication and deployment gates. No tags, workflows or artifacts are created by this planning task. | Met for planning; operational gates remain | Evidence: design record §6 handoffs; Dec 1 direction states "No account changes, registry submissions/uploads, release, deployment or frozen-artifact work is authorized by this tracker update." This doc creates no tags/workflows/artifacts. | §7 checklist makes gates explicit. |

### 1.2 Perl/CPAN additions

| #210 criterion | Status | Evidence / gap / decision | Owner / next action |
|---|---|---|---|
| Add Perl/CPAN to the artifact and release plan. Perl#2 owns native-library packaging, Perl#3 owns POD and Perl#4 owns CPAN publication planning. Set supported Perl/OS/CPU/libc/thread/integer-width/core/ABI combinations and package-time/runtime compatibility checks without assuming CPAN names or PAUSE permissions exist. | Partial (design record exists; crates.io does not replace Perl planning) | Evidence: Adam design record §2/§3.4, addendum 2 (FFI::Platypus default, XS fallback, 64-bit-IV Tier 1, 32-bit-IV Tier 3, no default binary download, no Alien initially). Perl#1-#4 own detailed planning. Gap: CPAN publication remains planned, not executed; no PAUSE permission assumed. crates.io publication of Rust core does not imply Perl CPAN publication. | Coordinate with Perl#2/#4 after any authorized core crate publication; no CPAN action here. |
| Decide whether Perl installation receives prebuilt binaries or builds Rust, including explicit fallback/offline behavior, source/toolchain requirements, artifact hashes/provenance, library discovery, upgrade/rollback and missing/wrong-ABI diagnostics. Compiler-free binary installs and source-build prerequisites must be distinguished. | Partial | Evidence: design record proposes build-at-install offline, requiring cargo/rustc>=MSRV and C toolchain; no default binary download; source tarball+vendor from core tag with SHA-256; ABI handshake/mismatch error. Gap: Perl packaging implementation not done; exact Perl artifact provenance/checksum flow not evidenced. | Perl#2 implementation planning; Tools #210 records dependency. |
| Require clean installed Perl distribution/binding acceptance with Perl-native test, provenance and count/receipt guards; Rust/build infrastructure is allowed and foreign/reference differential jobs are supplemental only. Separate prepared CPAN archive, human upload, successful indexing/availability and supported release evidence; do not publish during planning. | Partial | Evidence: acceptance principle recorded in #210 body and #296/#208 policy. Gap: no Perl installed acceptance evidence; no CPAN archive/upload. | Perl#1/#2/#3/#4 own. |

### 1.3 Python/R/Julia publication-plan coordination

| #210 criterion | Status | Evidence / gap / decision | Owner / next action |
|---|---|---|---|
| Use the separate Python/PyPI, R/CRAN and Julia/General publication plans below, alongside Perl CPAN; keep wheel/source/JLL/native artifact building in existing packaging issues. Plan publisher/namespace/maintainer ownership, compatibility, docs readiness, native candidate acceptance and actual registry availability/install evidence as distinct gates. | Partial | Evidence: Python#4/PyPI, R#31/CRAN, Julia#23/General are separate plans per Dec 1 direction. `fair-bioheaders-tools` PyPI distribution exists and is published by core-v* release workflow. Gap: crates.io publication for Rust crates is now a separate gate; wrapper registries must repin to exact compatible core versions after separately authorized publication. | Coordinate after any crates.io candidate/publication decision; do not treat crates.io as wrapper publication. |

### 1.4 Dec 1 2026 crates.io handoff acceptance

| Handoff criterion | Status | Evidence / gap / decision | Owner / next action |
|---|---|---|---|
| Inventory reviewed public crate names/versions and internal publish=false crates, verify namespace availability and accepted owner/publisher responsibility; do not infer access from GitHub ownership. | Partial (inventory/probes done; owner/publisher not verified) | Evidence: §2 inventory; all 4 crates `publish = false`, version 0.2.0. crates.io API probe (2026-12-01, UA set) returned "does not exist" for `fair-bioheaders-tools`, `fair-bioheaders-tools-bundles`, `fair-bioheaders-tools-capi`, `fair-bioheaders-tools-python`, `fhcore`. Gap: namespace availability is not ownership/reservation; no crates.io owner/publisher permissions verified. Decision: maintainer assigns authorized crates.io owners/team and confirms public crate set/names before any publish. | Maintainer decision required. |
| Plan dependency-first publication, registry-resolvable packaged dependencies, Cargo metadata/readme/license/notices and package contents, declared MSRV/features/targets, checksums/provenance/SBOM and rollback/security responsibilities. | Gap (plan drafted here; implementation not done) | Evidence: probes show core cannot package because bundles not on crates.io; capi/python manifests missing version on internal path deps. §5 proposes dependency order and metadata requirements. Gap: manifests still have `publish = false`; missing README/LICENSE in core/bundles; capi/python need publish-ready dependency metadata; no crate-level include/exclude/package content policy finalized. | Implementation PR(s) after maintainer name/owner decisions. |
| Require cargo package / cargo publish --dry-run and clean consumers outside the workspace; dry-run evidence is candidate evidence, not a release. Preserve the existing supply-chain and independent semantic/native-wrapper acceptance policies. | Partial (probes run; not publish-ready) | Evidence: §3 probe results. `cargo package -p fair-bioheaders-tools-bundles --no-verify --allow-dirty` succeeded; packaged crate checked outside workspace with `cargo check` in `/tmp/fbh-pkg-test`. `cargo publish --dry-run -p fair-bioheaders-tools-bundles --allow-dirty` failed: publish=false. core/capi/python packaging blocked as recorded. Gap: publishable dry-run for intended public crates requires metadata/publish flag/dependency-order fixes and a separate authorized candidate pass. | Future candidate PR/run. |
| After a separately authorized publication, verify actual crates.io versions/checksums and clean exact-version Cargo consumers, plus cargo install only for an actually offered Rust CLI. Record GitHub/source tags and C ABI/native artifact identities separately. | Not started (post-publication gate) | Evidence: no crates.io publication. Gap: no crates.io versions/checksums, no clean cargo add/install evidence. Decision: whether any Rust CLI is offered. | Post-authorization only. |
| Coordinate wrapper registry plans and consumer repins with exact compatible core versions. Preserve the existing Zenodo split/auto-deposit checks before any relevant GitHub Release; a crates.io routing decision does not waive them. | Partial | Evidence: Dec 1 direction and #205/#296 cross-repo records; wrapper plans exist. core-v0.2.0 GitHub Release exists (observed 2026-12-01). Gap: explicit Zenodo auto-deposit/split check must be recorded before any relevant GitHub Release; wrapper repins not executed. | Tools #205/#211/#296 coordination; maintainers own Zenodo/release decisions. |

## 2. Workspace crate and publication inventory

Observed from `origin/main` @ `13b9b34` (2026-12-01). "Public" here means a candidate for crates.io publication; no crate is currently publish-enabled.

| Crate | Path | Version | publish | MSRV | License | README | LICENSE file | Deps (workspace/internal) | Intended role | crates.io name status (probe 2026-12-01) | Candidate publication class |
|---|---:|---:|---:|---:|---:|---:|---:|---|---|---|---|
| `fair-bioheaders-tools-bundles` | `crates/fair-bioheaders-tools-bundles` | 0.2.0 | false | 1.85 | MPL-2.0 | no | no | none | Digest-pinned schema bundles, selection tables, profiles | `does not exist` | **Candidate public** (dependency of core) if maintainers confirm name/ownership |
| `fair-bioheaders-tools` | `crates/fair-bioheaders-tools` | 0.2.0 | false | 1.85 | MPL-2.0 | no | no | `fair-bioheaders-tools-bundles` (path+version), json-ld/pins, saphyr/jsonschema/sha2/flate2/etc. | Core Rust engine/API | `does not exist` | **Candidate public** if maintainers confirm name/ownership |
| `fair-bioheaders-tools-capi` | `crates/fair-bioheaders-tools-capi` | 0.2.0 | false | 1.85 | MPL-2.0 | yes | no | `fair-bioheaders-tools` (path only, no version) | C ABI `libfhcore`/`fhcore.h` for Julia/Perl wrappers | `does not exist` | **Decision needed** - may be public for Rust consumers, or distributed as native artifact/JLL/build input; crate name stability matters for C ABI consumers |
| `fair-bioheaders-tools-python` | `crates/fair-bioheaders-tools-python` | 0.2.0 | false | 1.85 | MPL-2.0 | yes | yes | `fair-bioheaders-tools` (path only), pyo3 | PyO3 binding backing PyPI `fair-bioheaders-tools` distribution | `does not exist` | **Likely internal / not crates.io-published** - PyPI is the primary Python registry; publishing a Rust crate of the same name as a binding crate could confuse users. Maintainer decision required. |

Supporting facts:
- Workspace `default-members` excludes `fair-bioheaders-tools-python`.
- No Rust CLI crate exists in `crates/` (no `cargo install` target evidenced). `bioheaders` CLI is Python-facing.
- `crates/fair-bioheaders-tools-capi` builds `cdylib, staticlib, rlib` and generates `include/fhcore.h` via cbindgen.
- `crates/fair-bioheaders-tools-python` builds `cdylib` (`_native`) for maturin/PyPI.
- All workspace crates inherit `version = 0.2.0`, `edition = 2024`, `rust-version = 1.85`, `license = MPL-2.0`, `repository`.

## 3. Isolated packaging/dry-run probe results

Environment: local worktree, `CARGO_HOME=/tmp/cargo-home-210`, no uploads, no manifest edits in repo. Commands run 2026-12-01.

| Probe | Command | Result | Evidence | Interpretation |
|---|---|---|---|---|
| Bundles package | `cargo package -p fair-bioheaders-tools-bundles --no-verify --allow-dirty` | **PASS (packaged)** | `Packaged 20 files, 246.4KiB (22.2KiB compressed)` | Bundles can be packaged as a crate tarball in isolation. |
| Bundles dry-run publish | `cargo publish --dry-run -p fair-bioheaders-tools-bundles --allow-dirty` | **FAIL (expected)** | `fair-bioheaders-tools-bundles cannot be published. package.publish must be set to true or a non-empty list in Cargo.toml to publish.` | publish=false blocks publication; intentional current state. |
| Bundles packaged consumption outside workspace | Untar `target/package/fair-bioheaders-tools-bundles-0.2.0.crate` to `/tmp/fbh-pkg-test`; `cargo check --manifest-path .../Cargo.toml` | **PASS** | `Checking fair-bioheaders-tools-bundles v0.2.0 ... Finished dev profile` | Packaged crate is consumable outside the workspace (no internal path deps). |
| Core package | `cargo package -p fair-bioheaders-tools --no-verify --allow-dirty` | **FAIL** | `no matching package named fair-bioheaders-tools-bundles found; location searched: crates.io index; required by fair-bioheaders-tools v0.2.0` | Core cannot be packaged for upload until its path dependency is resolvable from crates.io (or otherwise publishable in order). |
| C API package | `cargo package -p fair-bioheaders-tools-capi --no-verify --allow-dirty` | **FAIL** | `all dependencies must have a version requirement specified when packaging. dependency fair-bioheaders-tools does not specify a version` | Internal dep uses path only; missing publish-ready version requirement. |
| Python binding package | `cargo package -p fair-bioheaders-tools-python --no-verify --allow-dirty` | **FAIL** | `all dependencies must have a version requirement specified when packaging. dependency fair-bioheaders-tools does not specify a version` | Internal dep uses path only; also likely not intended for crates.io. |
| crates.io namespace availability | `GET https://crates.io/api/v1/crates/<name>` with UA | **Not found** for all probed names | `fair-bioheaders-tools`, `fair-bioheaders-tools-bundles`, `fair-bioheaders-tools-capi`, `fair-bioheaders-tools-python`, `fhcore` all returned "does not exist" | Availability only; does not establish ownership, reservation, or permission. |

Packaged bundles tarball contents (observed): `.cargo_vcs_info.json`, `Cargo.lock`, `Cargo.toml`, `Cargo.toml.orig`, `data/bundle.json`, `data/profiles/*.json`, `data/schemas/*.json`, `src/lib.rs`, `tools/refresh_bundle.py`. **Missing:** `README.md`, `LICENSE`/`LICENSE.md` file. License is declared in Cargo.toml metadata but file is not included.

## 4. Proposed crate publication identities and dependency order

### 4.1 Identity separation (required)

| Identity | Current observed value | Must remain separate from | Notes |
|---|---|---|---|
| Source repo / git tag | `FAIR-bioHeaders/FAIR-bioHeaders-Tools`, `core-v0.2.0` | crates.io version, PyPI version, GHCR tag, Zenodo DOI | core-v* tags are engine release tags. |
| crates.io Rust crates | none published (`publish=false`) | PyPI `fair-bioheaders-tools` distribution, wrapper registries | Dec 1 direction makes crates.io primary for reviewed public Rust crates. |
| PyPI Python distribution | `fair-bioheaders-tools` (published; core-v0.2.0 workflow) | Rust crate names; do not rename/delete historical Python lineages | Python binding/toolkit registry remains PyPI (Tools-Python owns future PyPI plan per direction). |
| Rust CLI binary (`cargo install`) | none evidenced | crates.io library crates; Python CLI | Only claim if an actual CLI crate is offered and published. |
| C ABI / native artifact | `libfhcore` cdylib/staticlib, `fhcore.h`, ABI 0.2 | crates.io crate publication by itself | ABI version has its own compatibility contract. |
| Wrapper registries | PyPI (Python), CRAN (R), CPAN (Perl), Julia General (Julia) | crates.io core publication | Repin only to exact compatible core versions after separate authorization. |
| Zenodo DOI/archival record | historical concept 10.5281/zenodo.6762547 for Tools; release archives need explicit split/auto-deposit check | GitHub Release, crates.io, PyPI | A crates.io routing decision does not waive Zenodo checks. |

### 4.2 Proposed dependency-first publication order (candidate, after maintainer decisions)

1. **`fair-bioheaders-tools-bundles`** - no internal deps; already packages/checks outside workspace. Prereqs: publish=true, README/LICENSE included, package metadata complete, owner/team set.
2. **`fair-bioheaders-tools`** - depends on bundles; requires bundles version available on crates.io. Prereqs: versioned dependency on bundles, README/LICENSE, package content review, public API review, MSRV/features documented.
3. **`fair-bioheaders-tools-capi`** - depends on core; decision needed whether published on crates.io or delivered only as native/JLL/build artifact. If published: add versioned dep on core, include README/LICENSE/header generation policy, document cdylib/staticlib/rlib packaging expectations.
4. **`fair-bioheaders-tools-python`** - **likely not published to crates.io**. It is the PyO3 binding for PyPI `fair-bioheaders-tools`; keep publish=false unless maintainers explicitly decide otherwise. Publishing same-named Rust crate could confuse cargo users.

No crate may be published before its crates.io-resolvable dependencies are available. `cargo package`/`cargo publish --dry-run` must pass for each public crate in order.

## 5. Metadata, packaging, and supply-chain gaps

### 5.1 Manifest gaps observed

| Crate | Gap | Impact | Proposed fix (implementation PR, not done here) |
|---|---|---|---|
| All | `publish = false` | cargo publish/dry-run refused | Set `publish = true` only for maintainer-approved public crates; keep internal crates false. |
| `fair-bioheaders-tools` | depends on `fair-bioheaders-tools-bundles` by path+version (ok) but bundles not on crates.io | cannot package for publish | Publish bundles first; verify version requirement is crates.io-resolvable. |
| `fair-bioheaders-tools-capi` | `fair-bioheaders-tools = { path = "../fair-bioheaders-tools" }` missing version | cargo package rejects | Add `version = "0.2.0"` (or workspace-managed) for publish; keep path for workspace dev. |
| `fair-bioheaders-tools-python` | internal dep missing version; likely not crates.io target | package rejected; name confusion risk | Keep `publish = false` unless explicitly decided; if ever published, rename/clarify purpose. |
| `fair-bioheaders-tools`, `fair-bioheaders-tools-bundles` | no README.md in crate | poor crates.io page; crates.io recommends README | Add crate README with scope, MSRV, license, version/compatibility notes. |
| `fair-bioheaders-tools`, `fair-bioheaders-tools-bundles`, `fair-bioheaders-tools-capi` | no LICENSE file in crate dir | license declared in metadata but file not packaged | Set `package.license-file = "../../LICENSE"` (or copy the complete repository LICENSE into each crate); verify inclusion with `cargo package --list`, preserving the MPL-2.0 and historical notices. |
| All public candidates | no explicit `include`/`exclude`/package content policy | accidental inclusion/exclusion of fixtures/data/tools | Define package content; confirm schema/data files intended for crate are included and large/unneeded files excluded. |
| Workspace | `default-members` excludes python - fine; but no publish workflow for crates.io | no automated candidate validation | Future CI: cargo package --workspace/public crates, cargo publish --dry-run in order, outside-workspace consumer smoke. |

### 5.2 Supply-chain and provenance (existing policy, preserve)

- `deny.toml`: advisories/licenses/bans/sources required; MSRV-aware. `cargo deny` runs in CI.
- cargo-vet: report-only, zero real audit coverage - **existing accepted policy**; do not invent a new gate. Real audits/imports remain follow-up work, not a Phase-1 release gate.
- `Cargo.lock` committed; `--locked` required for release builds.
- SBOM/attestations attached to engine Python release artifacts today; crates.io publication should have equivalent provenance/checksum records (at minimum SHA256SUMS, release notes, tag provenance; SBOM/attestations as feasible).
- `rust-toolchain.toml` pins release toolchain (1.100.0); MSRV is 1.85.
- Third-party notices: Python wheel ships THIRD-PARTY-LICENSES.yaml; crates.io crates need license clarity and notice strategy appropriate to Rust crate distribution.

## 6. Candidate-readiness checklist (no publication)

Use this checklist before any human-authorized crates.io publication. Items marked **BLOCKER** must be resolved/evidenced; items marked **DECISION** require explicit maintainer decision.

### 6.1 Candidate preparation (can be done by implementation PRs)

- [ ] **DECISION** Confirm public crate set and names: at minimum `fair-bioheaders-tools-bundles`, `fair-bioheaders-tools`; decide `fair-bioheaders-tools-capi`; keep `fair-bioheaders-tools-python` publish=false unless explicitly decided.
- [ ] **DECISION** Confirm crates.io owners/team, publisher permissions, and 2FA/trusted publishing policy. Do not infer from GitHub ownership.
- [ ] **BLOCKER** Add README and LICENSE files to public crates; verify package includes intended data/schemas/notices.
- [ ] **BLOCKER** Add versioned internal dependencies for publishable path deps (capi/python if published).
- [ ] **BLOCKER** Set `publish = true` only for approved public crates.
- [ ] **BLOCKER** `cargo package -p fair-bioheaders-tools-bundles -p fair-bioheaders-tools` succeeds with the pinned release toolchain; add `-p fair-bioheaders-tools-capi` if approved. Select the dependency graph together so unpublished internal versions can be validated without uploading them.
- [ ] **BLOCKER** `cargo publish --dry-run` succeeds with the same multi-package selection (candidate evidence only; no upload).
- [ ] **BLOCKER** Packaged crate consumption smoke outside workspace: at least `cargo check` for library crates; for any CLI crate, `cargo install --path`/`cargo install --locked` from packaged source as appropriate (N/A if no CLI).
- [ ] **BLOCKER** Run `cargo deny check` / relevant CI on the exact candidate commit.
- [ ] **BLOCKER** Record exact crate versions, git commit/tag, Cargo.lock, MSRV, feature flags, and checksums.
- [ ] **DECISION** Confirm versioning policy: workspace-synchronized 0.x releases, SemVer bump rules, ABI/crate compatibility notes.
- [ ] **DECISION** Confirm whether a Rust CLI crate is offered. If not, explicitly mark cargo install as N/A.

### 6.2 Pre-publication human gates (separate authorization required)

- [ ] Maintainer confirms candidate is authorized for crates.io publication.
- [ ] Zenodo split/auto-deposit check completed for any relevant GitHub Release; crates.io routing does not waive.
- [ ] crates.io owner/publisher access verified by authorized human.
- [ ] Release/tag naming decided (`core-v*` existing convention vs crate-specific tags) and recorded.
- [ ] Rollback/yank owner and security contact confirmed.

### 6.3 Publication execution (human-authorized, not done now)

- [ ] Publish in dependency order: bundles -> core -> capi (if approved).
- [ ] Capture exact crates.io versions, timestamps, checksums, and owner-visible receipts.
- [ ] Verify clean consumer outside workspace: `cargo add`/`cargo check` with exact versions.
- [ ] If Rust CLI offered: verify `cargo install <crate>@<version>` on supported targets.
- [ ] Record GitHub/source tag, crates.io, PyPI, GHCR, and C ABI/native artifact identities separately.

### 6.4 Post-publication / rollback

- [ ] Yank bad crate version (cargo yank) only with recorded reason; follow with fixed version. Do not delete/overwrite released artifacts.
- [ ] Update wrapper repin plans with exact compatible core versions (Tools-Python/R/Julia/Perl/Nextflow/Janeway as applicable).
- [ ] Record security advisory/patch path and MSRV/dependency update policy.
- [ ] Verify docs/README links point to actual published versions only after publication is evidenced.

## 7. Candidate-readiness assessment (2026-12-01)

**Overall:** **Not publish-ready**. The release design direction is settled (crates.io primary for reviewed public Rust crates), and there is useful existing release/provenance infrastructure for Python engine artifacts. However, no Rust crate is publish-enabled or crates.io-dry-run clean.

| Area | Assessment | Evidence |
|---|---|---|
| Registry direction | **Settled** | Dec 1 2026 maintainer direction in #210/#205. |
| Crate namespace availability | **Available (not owned/reserved)** | crates.io API probes 2026-12-01 returned "does not exist" for probed names. |
| Publish flags/metadata | **BLOCKER** | All crates `publish = false`; internal path deps missing version in capi/python. |
| Package contents/docs | **BLOCKER** | core/bundles missing README/LICENSE; package include policy not reviewed. |
| Dependency publication order | **BLOCKER** | core cannot package because bundles not on crates.io; capi/python depend on core. |
| Dry-run outside workspace | **Partial** | bundles package+check pass outside workspace; others blocked. |
| Owner/publisher permissions | **UNKNOWN** | No crates.io owner/publisher evidence; must not infer from GitHub. |
| Rust CLI | **N/A / DECISION** | No CLI crate observed. |
| Supply-chain/provenance | **Partial** | deny/lockfile/SBOM/release process exist; cargo-vet real audit coverage remains zero (accepted report-only). |
| Zenodo/release split | **Needs explicit check** | core-v0.2.0 GitHub Release exists; Zenodo auto-deposit/split must be confirmed before relevant future releases. |

## 8. Remaining narrow maintainer decisions

1. **Public crate set and names:** publish `fair-bioheaders-tools-bundles` and `fair-bioheaders-tools`? publish `fair-bioheaders-tools-capi`? keep `fair-bioheaders-tools-python` publish=false?
2. **crates.io owners/team:** who is authorized to publish/yank/manage owners? (GitHub ownership does not imply crates.io ownership.)
3. **Versioning policy:** keep workspace-synchronized 0.x versions across public crates, or allow independent crate versions? What SemVer/ABI compatibility promise applies pre-1.0?
4. **Rust CLI:** is any `cargo install`able CLI crate in scope? If not, keep N/A.
5. **Zenodo/GitHub Release policy:** confirm current auto-deposit behavior for core-v* GitHub Releases and whether crates.io publication needs a separate Zenodo/archive record.
6. **Release tag/identity mapping:** continue `core-v*` for engine releases; how to record crates.io crate versions alongside PyPI `fair-bioheaders-tools` and C ABI/native artifact identities in release notes.

## 9. Evidence log

- #210 design record (Adam, 2026-11-25): https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/210#issuecomment-7172852786
- #210 addendum 1 (Zenodo/release location): https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/210#issuecomment-7172939674
- #210 addendum 2 (linkage/ABI/Windows tier): https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/210#issuecomment-7172981143
- #210 maintainer decisions: https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/210#issuecomment-7173761576
- Dec 1 2026 registry-routing direction: #210 issue body / https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/210#issuecomment-7314508736
- #205 registry-routing reconciliation: https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/205 (Dec 1 2026 comment)
- Workspace inspected: `FAIR-bioHeaders/FAIR-bioHeaders-Tools` @ `13b9b34` (`origin/main`, 2026-12-01)
- Local probes (2026-12-01, `CARGO_HOME=/tmp/cargo-home-210`, no uploads): see §3.

---
*Planning artifact prepared by Veronica (Iceman Contributor Free, opencode-go) | Family: Iceman. No publication, tag, workflow, account setting, or registry upload performed.*
