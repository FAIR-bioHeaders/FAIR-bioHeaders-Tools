#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Complete a staged release directory (specs/007): check it holds exactly the
# eight fair-bioheaders-tools artifacts of VERSION, add the source SBOM and
# write SHA256SUMS. release.yml's `assemble` job and engine-python.yml's
# `release-checks` job both run this, so PR CI exercises the release layout.
#
#   release/stage-release.sh STAGEDIR VERSION [--wasm]
#
# --wasm (release.yml): STAGEDIR also holds the Wasm release artifacts
# (crates/fair-bioheaders-tools-wasm/packaging/build.sh, specs/017), checked
# by `engine_release.py check-dist --wasm`, and gets the Wasm workspace's SBOM
# (fhcore-VERSION.cdx.json) too.
#
# STAGEDIR must be an untracked directory outside the checkout's tooling
# (release.yml uses $RUNNER_TEMP/release-dist); a tracked directory is refused.
set -euo pipefail

stage=${1:?usage: stage-release.sh STAGEDIR VERSION}
version=${2:?usage: stage-release.sh STAGEDIR VERSION}
wasm=${3:-}
[ -z "$wasm" ] || [ "$wasm" = --wasm ] || { echo "stage-release.sh: unknown option $wasm" >&2; exit 2; }
root=$(cd "$(dirname "$0")/.." && pwd)
cyclonedx_version=${CARGO_CYCLONEDX_VERSION:-0.5.10}

python3 "$root/release/engine_release.py" check-dist "$stage" --version "$version" ${wasm:+"$wasm"}

command -v cargo-cyclonedx >/dev/null 2>&1 || cargo install --locked "cargo-cyclonedx@$cyclonedx_version"
cd "$root"
cargo metadata --locked --format-version 1 > /dev/null
cargo cyclonedx --manifest-path crates/fair-bioheaders-tools-python/Cargo.toml \
  --format json --spec-version 1.5 --target all \
  --override-filename "fair-bioheaders-tools-$version.cdx"
# cargo-cyclonedx writes one file per workspace member; keep the engine's.
mv "crates/fair-bioheaders-tools-python/fair-bioheaders-tools-$version.cdx.json" "$stage/"
rm -f crates/*/"fair-bioheaders-tools-$version.cdx.json"
if [ -n "$wasm" ]; then
  # The Wasm crate is its own workspace: one SBOM, for the module's target.
  cargo cyclonedx --manifest-path crates/fair-bioheaders-tools-wasm/Cargo.toml \
    --format json --spec-version 1.5 --target wasm32-wasip1 \
    --override-filename "fhcore-$version.cdx"
  mv "crates/fair-bioheaders-tools-wasm/fhcore-$version.cdx.json" "$stage/"
fi

python3 "$root/release/engine_release.py" sums "$stage"
python3 "$root/release/engine_release.py" sums "$stage" --verify > /dev/null
cat "$stage/SHA256SUMS"
