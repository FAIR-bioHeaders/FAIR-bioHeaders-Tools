#!/usr/bin/env bash
# Download the Wasm artifacts of a GitHub Release and check them: SHA256SUMS,
# GitHub build-provenance attestations (built by release.yml at that tag) and
# check-wasm. Used by .github/workflows/maven-central.yml (both jobs); also
# runnable by a maintainer (needs gh >= 2.49 for `gh attestation verify`).
#
#   release/verify-wasm-release.sh core-vX.Y.Z DIR
#
# DIR must be empty or absent; it receives SHA256SUMS and wasm/ (the six
# artifacts). GH_TOKEN (or gh auth) is needed. REPO overrides the repository.
set -euo pipefail

tag=${1:?usage: verify-wasm-release.sh core-vX.Y.Z DIR}
dir=${2:?usage: verify-wasm-release.sh core-vX.Y.Z DIR}
repo=${REPO:-FAIR-bioHeaders/FAIR-bioHeaders-Tools}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)

[[ "$tag" =~ ^core-v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || {
  echo "refusing tag '$tag': not core-vX.Y.Z" >&2; exit 1; }
version=${tag#core-v}

if [ -e "$dir" ] && [ -n "$(ls -A "$dir")" ]; then
  echo "refusing: $dir is not empty" >&2; exit 1
fi
mkdir -p "$dir/wasm"

# SHA256SUMS in $dir, the six Wasm artifacts (and nothing else) in $dir/wasm.
gh release download "$tag" -R "$repo" -D "$dir" -p SHA256SUMS
gh release download "$tag" -R "$repo" -D "$dir/wasm" -p 'fhcore-*.wasm' -p 'fair-bioheaders-core-*'
(cd "$dir/wasm" && sha256sum --ignore-missing -c ../SHA256SUMS)

# Each file also has an SBOM attestation, so pin the provenance predicate.
for f in "$dir"/wasm/*; do
  gh attestation verify "$f" -R "$repo" \
    --cert-identity "https://github.com/$repo/.github/workflows/release.yml@refs/tags/$tag" \
    --cert-oidc-issuer https://token.actions.githubusercontent.com \
    --source-ref "refs/tags/$tag" \
    --deny-self-hosted-runners \
    --predicate-type https://slsa.dev/provenance/v1
done

python3 "$here/engine_release.py" check-wasm "$dir/wasm" --version "$version"
