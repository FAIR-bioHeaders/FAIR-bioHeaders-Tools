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
   `Engine (Python)`.
5. If the release changes the ABI (`ABI_VERSION` in
   `crates/fair-bioheaders-tools/src/engine.rs`, for example 0.1 → 0.2),
   a Tools-Python PR that moves `REQUIRED_ABI` in `bioheaders/_engine.py`
   and `.github/engine-pin.json` to the same ABI is ready to merge
   alongside it. Development ABIs match exactly (decision 14), so the
   released toolkit refuses the new engine in `BIOHEADERS_ENGINE=rust`
   mode until its pin moves. `engine-python.yml`'s `toolkit` jobs run the
   Tools-Python toolkit at the commit in their `TOOLKIT_COMMIT` against the
   engine built from the commit under test, so an ABI change here also moves
   that pin to a Tools-Python commit that requires the new ABI.
6. Locally, from a clean checkout of that commit:

   ```bash
   git fetch origin && git checkout --detach origin/main
   python3 release/engine_release.py preflight --tag core-vX.Y.Z
   ```

   It must print `version=X.Y.Z`.

## Third-party notices

Every wheel and the sdist carry `LICENSE`, `THIRD-PARTY-LICENSES.yaml` and
`THIRD-PARTY-LICENSES-SUPPLEMENT.json` (`crates/fair-bioheaders-tools-python/`).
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

`check-dist` refuses a wheel or sdist without the three licence files, or
whose notices still hold `NOT FOUND`.

The published `core-v0.1.0` files predate this: their notices still hold
`NOT FOUND` for the 26 crates (46 licence texts) and they carry no supplement.
Engine 0.2.0 is the first release with complete notices.

## Release

1. Push an annotated tag on the merged commit (admins only):

   ```bash
   git tag -a core-vX.Y.Z -m "FAIR-bioHeaders-Tools core X.Y.Z" origin/main
   git push origin core-vX.Y.Z
   ```

2. Watch **Actions → Release**. `preflight`, `wheels` (every build, installed
   suite and sdist job), `assemble` and `github-release` must all pass. Any
   failure stops the run before anything is published; fix forward with a new
   PR and a new patch version. Never move or delete a pushed tag.
3. Check the new GitHub Release: eight distribution files, `SHA256SUMS` and the
   SBOM are attached.
4. The `pypi` job waits for approval. Review the run, then **Approve** the
   `pypi` deployment.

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
  is refused.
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
