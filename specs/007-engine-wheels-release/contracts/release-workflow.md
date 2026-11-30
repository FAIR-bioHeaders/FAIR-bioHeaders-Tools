# Contract: Tools `.github/workflows/release.yml` (engine release)

## Triggers

- `push` of tags matching `core-v*.*.*`. No branch triggers; `v*` tags do not
  match and therefore never start it.
- `workflow_dispatch` with input `tag` (recovery). Refused unless `tag`
  matches `core-v*.*.*` and a GitHub Release with that tag exists.

## Jobs (push)

| Job | Needs | Permissions | Gate / effect |
| --- | --- | --- | --- |
| `preflight` | — | contents: read | `engine_release.py preflight`; tagged commit ancestor of `origin/main`; outputs `version` |
| `wheels` | preflight | contents: read | calls `engine-wheels.yml` with `version`; every build + installed-suite + sdist job must pass |
| `assemble` | wheels | contents: read, id-token: write, attestations: write | download, `check-dist`, SBOM, `SHA256SUMS`, provenance + SBOM attestations; uploads artifact `release-files` |
| `github-release` | assemble | contents: write | `gh release create TAG <files> --verify-tag --notes-file notes.md` (published) |
| `pypi` | github-release | id-token: write | environment `pypi` (human approval); `check-dist` again; upload wheels + sdist only |

## Jobs (workflow_dispatch)

| Job | Permissions | Effect |
| --- | --- | --- |
| `pypi-recovery` | contents: read, id-token: write | environment `pypi`; download Release assets; `sums --verify`; `check-dist`; publish with `skip-existing: true`; no build |

## Invariants

- No file other than the exact `fair-bioheaders-tools` set reaches the upload
  step (`check-dist` immediately before upload, in the same job).
- No secrets besides `GITHUB_TOKEN` and OIDC. All actions pinned by SHA.
- Nothing is uploaded or released unless every Tier-1/Tier-2 target and the
  sdist pass (all-or-nothing).

# Contract: `.github/workflows/engine-wheels.yml` (reusable)

`on: workflow_call` with input `version` (string, optional; when set, each
installed job asserts the installed package version equals it). Produces
artifacts `engine-wheel-<target>` (seven) and `engine-sdist`. Jobs: `build`
(matrix of seven + sdist), `installed` (matrix per data-model runtime table),
`sdist-source`. Called by `engine-python.yml` and `release.yml`.
