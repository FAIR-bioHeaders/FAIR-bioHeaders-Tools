# Engine release runbook (`core-vX.Y.Z` → `fair-bioheaders-tools` on PyPI)

This is the human procedure for releasing the Rust engine and its Python
distribution, `fair-bioheaders-tools`, from this repository. Agents prepare
release PRs; **a human merges, pushes the tag and approves the `pypi`
environment.** Design: [specs/007](../specs/007-engine-wheels-release/spec.md),
Tools#210, Tools-Python#2 and #4.

The toolkit distributions `fair-bioheaders` and `fhr` are **not** released
from here any more; they are released from FAIR-bioHeaders-Tools-Python.
`release.yml` in this repository runs only for `core-v*` tags and refuses to
upload any other distribution.

## What one release produces

- A GitHub Release `core-vX.Y.Z` in this repository with seven wheels, one
  sdist, `SHA256SUMS` and a CycloneDX SBOM
  (`fair-bioheaders-tools-X.Y.Z.cdx.json`); notes come from
  [`crates/CHANGELOG.md`](../crates/CHANGELOG.md).
- GitHub build-provenance and SBOM attestations for every file.
- The wheels and sdist on PyPI as `fair-bioheaders-tools X.Y.Z`, with PEP 740
  attestations from trusted publishing.

Wheels: `manylinux_2_28` x86_64/aarch64, `musllinux_1_2` x86_64/aarch64,
macOS arm64 (11.0+), macOS x86_64 (10.12+), Windows x86_64; all
`cp39-abi3` (CPython 3.9+, not free-threaded).

## Preconditions (check every time)

1. The `pypi` environment requires approval from Adam or David
   (Settings → Environments → `pypi`).
2. Tag ruleset "Release tags: maintainers only" (id 28108285) is active and
   covers `core-v*`.
3. PyPI: for the **first** release, the pending publisher for
   `fair-bioheaders-tools` exists (repository
   `FAIR-bioHeaders/FAIR-bioHeaders-Tools`, workflow `release.yml`,
   environment `pypi`). After the first upload it becomes the project's
   trusted publisher.
4. The release PR is merged to `main`: `[workspace.package] version` in
   `Cargo.toml` is `X.Y.Z` (no `-dev`), `crates/CHANGELOG.md` has a
   `## X.Y.Z` entry, and CI on that `main` commit is green, including
   `Engine (Python)` and `Wasm`. The Wasm crate is its own workspace, so its
   `version` in `crates/fair-bioheaders-tools-wasm/Cargo.toml` is set to
   `X.Y.Z` by hand too, and so are the host packages: `"version"` in
   `crates/fair-bioheaders-tools-wasm/js/package.json` (`X.Y.Z`) and the
   project `<version>` in `crates/fair-bioheaders-tools-wasm/java/pom.xml`
   (`X.Y.Z-SNAPSHOT` until the Maven artifact is released). The Wasm crate's
   `tests/lockfile.rs` fails if any of the three drifts from the engine.
   `release.yml` builds the jar as `X.Y.Z` from the tag (the checkout keeps
   `X.Y.Z-SNAPSHOT`). The Wasm artifacts are built by `wasm.yml`, with the
   `--remap-path-prefix` flags (no absolute paths in the module), and
   checked, before they are attached (specs/017, T014).

   In the same release PR, set the root [CITATION.cff](../CITATION.cff)
   version to the full `core-vX.Y.Z` tag and `date-released` to the intended
   public release date (UTC), which is also the date of the `crates/CHANGELOG.md`
   heading. Recheck both before tagging: `preflight` refuses a tag whose
   citation names another version or date, and the release tests fail a pull
   request that raises the version without the citation.
   Keep the title `FAIR-bioHeaders Tools`, the [Tools concept DOI](https://doi.org/10.5281/zenodo.6762547)
   and historical identifiers. Confirm authors, ORCIDs and licence against
   the release inputs. Leave the version DOI out until Zenodo assigns it.
5. If the release changes the ABI (`ABI_VERSION` in
   `crates/fair-bioheaders-tools/src/engine.rs`, for example 0.1 → 0.2),
   the sequence in "Changing the ABI" below is complete: `TOOLKIT_ABI_TRANSITION`
   in `engine-python.yml` is empty again and `TOOLKIT_COMMIT` names a
   Tools-Python main commit whose `REQUIRED_ABI` is the new ABI.
   `preflight` (step 6, and `release.yml`) refuses the tag otherwise.
   Development ABIs match exactly (decision 14), so the released toolkit
   refuses the new engine in `BIOHEADERS_ENGINE=rust` mode until its pin
   moves.
5a. The compiled-in bundle holds no prepared Specification release
   (`"prepared"` in `crates/fair-bioheaders-tools-bundles/data/bundle.json`,
   specs/020): contract bytes read from an untagged Specification commit are
   refreshed from the release tag first, with
   `python3 crates/fair-bioheaders-tools-bundles/tools/refresh_bundle.py --spec <checkout> --release vX.Y.Z`.
   `preflight` refuses the tag otherwise, and also when any bundled file is
   still labelled `prepared`. A hotfix release that cannot wait for the
   Specification tag is cut from a release branch started before the merge
   that bundled the prepared release (for v1.0.0, the parent of the specs/020
   P1 merge), with the fix cherry-picked onto it.
6. Locally, from a clean checkout of that commit:

   ```bash
   git fetch origin && git checkout --detach origin/main
   python3 release/engine_release.py preflight --tag core-vX.Y.Z
   ```

   It must print `version=X.Y.Z`.

## Changing the ABI

`engine-python.yml`'s `toolkit (python)` and `toolkit (rust)` jobs run the
Tools-Python toolkit at `TOOLKIT_COMMIT` against the engine built from the
commit under test, and fail when the toolkit's `REQUIRED_ABI` differs from the
engine's `ABI_VERSION`. Tools-Python can only require a new ABI once an engine
with it exists on Tools `main` (its `.github/engine-pin.json` must name a Tools
`main` commit or a `core-v*` tag), so an ABI change takes three PRs, in order:

1. **Tools: the ABI change.** The PR that changes `ABI_VERSION` also sets
   `TOOLKIT_ABI_TRANSITION: 'X.Y'` (the new ABI) in `engine-python.yml`, in
   the same diff, so review sees it. While it is set and the engine's ABI is
   `X.Y`, the jobs warn (a `Toolkit ABI transition` annotation and a step
   summary), skip the engine-mode toolkit suite, and run the Python-mode suite
   with the engine uninstalled. Any other mismatch still fails.
2. **Tools-Python: the pin.** After step 1 merges, a Tools-Python PR moves
   `REQUIRED_ABI` in `bioheaders/_engine.py` to `X.Y` and
   `.github/engine-pin.json` to the step 1 merge commit on Tools `main`; its
   `engine.yml` runs the suite against that engine.
3. **Tools: the follow-up.** After step 2 merges, a Tools PR moves
   `TOOLKIT_COMMIT` to that Tools-Python `main` commit and clears
   `TOOLKIT_ABI_TRANSITION` (`''`). The jobs fail if the marker is left set
   once the toolkit requires the engine's ABI, so it cannot be forgotten.

No `core-v*` tag falls between steps 1 and 3: `engine_release.py preflight`
refuses a release while `TOOLKIT_ABI_TRANSITION` is set. After the release,
Tools-Python moves its engine pin from the `main` commit to the tag's commit.

## Third-party notices

Every wheel and the sdist carry `LICENSE`, `THIRD-PARTY-LICENSES.yaml`,
`THIRD-PARTY-LICENSES-SUPPLEMENT.json` and `CPYTHON-3.13.16-LICENSE.txt`
(`crates/fair-bioheaders-tools-python/`). The last is the PSF License of the
CPython data in `html_entities.rs`, a byte-identical copy of
`crates/fair-bioheaders-tools/licenses/` (`engine_release_test.py` checks it).
`THIRD-PARTY-LICENSES.yaml` is exactly what `cargo-bundle-licenses` 5.0.0
writes; `Engine (Python)` → `notices` regenerates and compares it. Some crates
ship no licence file, so the tool records their text as `NOT FOUND`. Their
texts live in the supplement, which the tool reads through its own `--previous`
option (Tools#237). Whenever `Cargo.lock` changes:

1. Regenerate the notices without the supplement and check them against it:

   ```bash
   cargo install --locked cargo-bundle-licenses@5.0.0
   cd crates/fair-bioheaders-tools-python
   cargo bundle-licenses --format json --output /tmp/generated.json
   python3 ../../release/engine_release.py notices --generated /tmp/generated.json
   ```

2. If the check reports a crate with no supplement entry, add one to
   `THIRD-PARTY-LICENSES-SUPPLEMENT.json`: `package_name`, `package_version`,
   `repository` and `license` as in the generated notices, and one `licenses`
   item per licence recorded as `NOT FOUND` (every licence a dual-licensed crate
   offers) with the full `text` and its `text_sources`. Take the text from the
   crate's upstream repository at the released commit (the crate's
   `.cargo_vcs_info.json` names it) and link that file in `text_sources`. If
   the release has no licence file, use the file upstream added later, or the
   SPDX License List text, and say so in a first paragraph of the text. Never
   invent copyright lines. Remove entries the check reports as stale (a crate
   that was updated or now ships its licence).
3. Write the notices with the supplement filled in and commit both files. If
   `Cargo.lock` changed after step 1, regenerate `/tmp/generated.json` first
   (repeat step 1); the check is only as current as that file.

   ```bash
   cargo bundle-licenses --format yaml --previous THIRD-PARTY-LICENSES-SUPPLEMENT.json \
     --output THIRD-PARTY-LICENSES.yaml
   python3 ../../release/engine_release.py notices --generated /tmp/generated.json
   ```

`check-dist` refuses a wheel or sdist without the four licence files, or
whose notices still hold `NOT FOUND`.

The Wasm workspace (`crates/fair-bioheaders-tools-wasm`) has its own lockfile
and so its own notices, `crates/fair-bioheaders-tools-wasm/THIRD-PARTY-LICENSES.yaml`,
generated with the same tool and the same supplement (the crates without
licence files are the same; `tests/lockfile.rs` keeps the shared versions
equal). `Wasm` → `notices` regenerates and compares it. Whenever the Wasm
`Cargo.lock` changes:

```bash
cd crates/fair-bioheaders-tools-wasm
cargo bundle-licenses --format json --output /tmp/generated-wasm.json
python3 ../../release/engine_release.py notices --generated /tmp/generated-wasm.json \
  --supplement ../fair-bioheaders-tools-python/THIRD-PARTY-LICENSES-SUPPLEMENT.json \
  --supplement-root fair-bioheaders-tools-python --notices THIRD-PARTY-LICENSES.yaml
cargo bundle-licenses --format yaml \
  --previous ../fair-bioheaders-tools-python/THIRD-PARTY-LICENSES-SUPPLEMENT.json \
  --output THIRD-PARTY-LICENSES.yaml
```

A crate only the Wasm workspace has that ships no licence text gets its entry
in the same supplement (step 2 above); the Python crate's check then reports
it as stale, so such an entry needs the `notices` check to learn about the
second workspace first. The npm package and the jar (`META-INF/`) carry
`LICENSE`, these notices, the supplement and the CPython licence;
`check-wasm` refuses them otherwise.

The published `core-v0.1.0` files predate this: their notices still hold
`NOT FOUND` for the 26 crates (46 licence texts) and they carry no supplement.
Engine 0.2.0 is the first release with complete notices, and 0.3.0 the
first with the CPython licence.

## Release

1. Push an annotated tag on the merged commit (admins only):

   ```bash
   git tag -a core-vX.Y.Z -m "FAIR-bioHeaders-Tools core X.Y.Z" origin/main
   git push origin core-vX.Y.Z
   ```

2. Watch **Actions → Release**. `preflight`, `wheels` (every build, installed
   suite and sdist job), `wasm` (the module, its parity on Node and Chicory,
   the packages), `assemble` and `github-release` must all pass. Any
   failure stops the run before anything is published; fix forward with a new
   PR and a new patch version. Never move or delete a pushed tag.
3. Check the new GitHub Release: eight distribution files, the six Wasm
   artifacts (`fhcore-X.Y.Z.wasm`, `fair-bioheaders-core-X.Y.Z.tgz`, and the
   jar, sources jar, javadoc jar and pom of `fair-bioheaders-core-wasm`
   `X.Y.Z`), `SHA256SUMS` and the two SBOMs are attached.
4. The `pypi` job waits for approval. Review the run, then **Approve** the
   `pypi` deployment.

## The Wasm packages (npm and Maven Central)

Neither release.yml nor wasm.yml publishes them; npm is published by a
maintainer and Maven Central by the manually triggered `maven-central.yml`
(below). The names are decided (Tools#249,
2026-12-07): npm `@fair-bioheaders/core` and Maven
`io.github.fair-bioheaders:fair-bioheaders-core-wasm`. A maintainer publishes
the attested files of the GitHub Release, never a local rebuild:

```bash
d=$(mktemp -d)   # SHA256SUMS in $d, the six Wasm artifacts (and nothing else) in $d/wasm
gh release download core-vX.Y.Z -R FAIR-bioHeaders/FAIR-bioHeaders-Tools -D "$d" -p SHA256SUMS
gh release download core-vX.Y.Z -R FAIR-bioHeaders/FAIR-bioHeaders-Tools -D "$d/wasm" \
  -p 'fhcore-*.wasm' -p 'fair-bioheaders-core-*'
(cd "$d/wasm" && sha256sum --ignore-missing -c ../SHA256SUMS)
for f in "$d"/wasm/*; do gh attestation verify "$f" -R FAIR-bioHeaders/FAIR-bioHeaders-Tools; done
python3 release/engine_release.py check-wasm "$d/wasm" --version X.Y.Z
```

The patterns leave out the Wasm SBOM (`fhcore-X.Y.Z.cdx.json`), which
`check-wasm` would refuse as an unexpected file; `check-wasm` also checks that
the jar's Chicory classes were translated from the module it carries, and that
the pom is the consumer pom (no build section or test dependencies).

- **npm**: `npm publish "$d/wasm/fair-bioheaders-core-X.Y.Z.tgz"` from an
  account in the `fair-bioheaders` npm organisation (the package declares
  public access). `wasm.yml` runs `npm publish --dry-run` on every build.
- **Maven Central**: the `io.github.fair-bioheaders` namespace must be
  verified on the Central Portal for the GitHub organisation first. Preferred
  route: **Actions → Maven Central → Run workflow** from `main` with
  `tag = core-vX.Y.Z` ([`maven-central.yml`](../.github/workflows/maven-central.yml)).
  It runs the download, checksum, attestation and `check-wasm` steps above
  (attestations must come from `release.yml` at that tag), refuses a
  version already on Central, signs the jar, sources jar, javadoc jar and
  pom with the release key ([SIGNING.md](SIGNING.md)), builds the Portal
  bundle with `engine_release.py maven-bundle` and uploads it as a
  `USER_MANAGED` deployment. When Central reports `VALIDATED`, a maintainer
  clicks **Publish** on <https://central.sonatype.com/publishing/deployments>;
  the workflow never publishes by itself (`AUTOMATIC` publishing is a
  possible later change, not used).

  Maintainer setup, once, **before merging the workflow** (GitHub creates a
  missing environment, unprotected, on its first run): create the
  **`maven-central`** environment (Settings → Environments) with
  - Deployment branches and tags = Selected branches and tags, one branch
    rule `main`, no tag rules (this, not the workflow's own `main` check, is
    the protection);
  - Required reviewers = both maintainers;
  - "Allow administrators to bypass" unticked;

  and only then add these environment secrets:

  | Secret | Value |
  |---|---|
  | `MAVEN_GPG_PRIVATE_KEY` | the armored secret key `BF09EC8A35333B6D34B506AE4C31313EAB549FE7` (`gpg --armor --export-secret-keys`); the revocation certificate stays offline and is never a secret |
  | `MAVEN_GPG_PASSPHRASE` | its passphrase |
  | `CENTRAL_TOKEN_USERNAME` | the Portal user token's username |
  | `CENTRAL_TOKEN_PASSWORD` | the Portal user token's password |

  The workflow has two jobs. `verify` (no environment, no secrets) runs
  `release/verify-wasm-release.sh core-vX.Y.Z DIR`: download, `SHA256SUMS`,
  `gh attestation verify` (provenance, from `release.yml` at that tag) and
  `check-wasm`. `publish` (environment `maven-central`) re-runs the same
  script, refuses a version already on Central, signs, uploads and polls.
  Run with `verify_only = true` to check a release without publishing; after
  merging, dispatch `tag = core-v0.10.0`, `verify_only = true` once to prove
  the verification steps (0.10.0 is already on Central, so it cannot be
  published). If a run fails after "Uploaded ... as deployment", check or
  drop that deployment in the Portal before re-running, or Central gets a
  duplicate.

  Generate the user token at <https://central.sonatype.com/account> (View
  Account → Generate User Token); it belongs to a namespace member and
  can be revoked there.

  Manual route (the fallback, and how 0.10.0 was published): sign the jar,
  sources jar, javadoc jar and pom with
  `gpg -ab -u BF09EC8A35333B6D34B506AE4C31313EAB549FE7`, add their
  `.md5`/`.sha1` files, and upload them under
  `io/github/fair-bioheaders/fair-bioheaders-core-wasm/X.Y.Z/` as one Central
  Portal bundle (`python3 release/engine_release.py maven-bundle DIR
  --version X.Y.Z --out bundle.zip` lays it out from the four files and their
  `.asc` signatures). The pom is the flattened consumer pom that `build.sh`
  writes (flatten-maven-plugin), not `java/pom.xml`.

Record what was published, with the hashes, on Tools#249.

## Verify after upload

```bash
python3 -m venv /tmp/fht-check && . /tmp/fht-check/bin/activate
pip download --no-deps --only-binary :all: -d /tmp/fht-dl fair-bioheaders-tools==X.Y.Z
pip install --no-cache-dir fair-bioheaders-tools==X.Y.Z
python -c "import fair_bioheaders_tools as f; print(f.__version__, f.ENGINE_VERSION, f.ABI_VERSION)"
gh release download core-vX.Y.Z -R FAIR-bioHeaders/FAIR-bioHeaders-Tools -p SHA256SUMS -D /tmp/fht-dl
(cd /tmp/fht-dl && sha256sum --ignore-missing -c SHA256SUMS)
gh attestation verify /tmp/fht-dl/*.whl -R FAIR-bioHeaders/FAIR-bioHeaders-Tools
```

Also check on <https://pypi.org/project/fair-bioheaders-tools/X.Y.Z/#files>
that all eight files are listed, each shows a provenance attestation, and the
metadata (licence `MPL-2.0`, `Requires-Python >=3.9`, URLs) is correct. Record
the run URL, file hashes and the clean-install output on Tools-Python#4,
Tools#205 and specification#296.

Check the new Zenodo record against the full tag, tagged commit, archive
bytes, title, creators, rights and publication date. Confirm its parent DOI
is `10.5281/zenodo.6762547` and check community membership separately.
Record the result in [Specification #299](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/299).
Append the confirmed version DOI to the citation identifiers and README
release table in a follow-up PR. Preserve earlier titles, tags and DOIs,
including those with the same numeric version. Tools-Python has a separate
[concept DOI](https://doi.org/10.5281/zenodo.24576019).

## Recovery

- **The upload failed part-way, or the `pypi` job was rejected by mistake.**
  Run **Actions → Release → Run workflow** with `tag = core-vX.Y.Z`. It
  downloads the GitHub Release's files, verifies them against `SHA256SUMS`,
  and uploads only what PyPI is missing, after the same `pypi` approval. It
  never rebuilds. It runs `check-dist --recovery`: the release must still be
  the exact eight files with `LICENSE` and the notices, but the
  complete-notices rule (the supplement in every file, no `NOT FOUND` text)
  applies only when the release's files carry the supplement. Releases cut
  before Tools#237, such as `core-v0.1.0`, are checked against the rule they
  were built under; a release with the supplement in some files but not all
  is refused. The CPython licence follows the same rule: releases before
  0.3.0 need not carry it, but a release that carries it in some files must
  carry it in all.
- **The first upload was rejected by PyPI** (name taken, publisher mismatch):
  nothing else is changed. Do not upload under another name; record the error
  on Tools-Python#4 for a maintainer decision.
- **A released file is bad.** Yank the version on PyPI (with a reason) and
  release a fixed `X.Y.(Z+1)`. Files are never deleted or replaced; the GitHub
  Release stays as history.
- **Users need to roll back.** Pin the previous version
  (`fair-bioheaders-tools==<previous>`); the toolkit does not depend on the
  engine yet, so toolkit users are unaffected.

## After the first release

- Move the Tools-Python engine pin (`.github/engine-pin.json`) to the
  `core-vX.Y.Z` commit.
- Downstream handoffs (separate work): Tools-Python toolkit extra
  `fair-bioheaders[engine]` (#205 S3a), Bioconda, GHCR, Janeway.

## Prepared Specification releases (specs/020)

While a Specification release is prepared but not tagged, the engine bundles
its contracts from one pinned commit (`"prepared"` in
`crates/fair-bioheaders-tools-bundles/data/bundle.json`) and CI checks its
conformance vectors (`FH_SPEC_V100` in `rust.yml`, `C_V100` in
`crates/fair-bioheaders-tools/tests/corpus/mod.rs`). Draft PR branches can be
rewritten, so the pinned commit is kept reachable by a branch in
FAIR-bioHeaders-Specification named `prep/<release>-<short commit>` (for
v1.0.0: `prep/v1.0.0-896341a`). It is a branch, not a tag: a `v*` tag is a
release.

To re-pin when the Specification PR moves:

1. Push a new branch `prep/<release>-<short commit>` at the new commit (keep
   the old one until no open PR uses it).
2. In a Specification checkout at that commit, run
   `python3 crates/fair-bioheaders-tools-bundles/tools/refresh_bundle.py --spec <checkout> --release <release>`.
3. Update `rust.yml` (both corpus loops) and `C_V100` (commit, manifest
   SHA-256 and vector count), and the known-gap list in `tests/conformance.rs`
   to the new outcomes.

After the tag, step 2 with the tag present turns the prepared row into a
released one (it refuses a tag that is not in the canonical repository or
whose `schemas/versions.json` still names the release as `preRelease`); the
`C_V100` pin then moves to the tag's commit, in the same change as that
refresh (the conformance suite checks the corpus against the bundled bytes,
so a refresh without the re-pin, or the reverse, fails CI); the `prep/`
branch can then be deleted.
