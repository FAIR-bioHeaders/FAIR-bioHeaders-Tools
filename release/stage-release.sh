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
#   release/stage-release.sh STAGEDIR VERSION
#
# STAGEDIR must be an untracked directory outside the checkout's tooling
# (release.yml uses $RUNNER_TEMP/release-dist); a tracked directory is refused.
set -euo pipefail

stage=${1:?usage: stage-release.sh STAGEDIR VERSION}
version=${2:?usage: stage-release.sh STAGEDIR VERSION}
root=$(cd "$(dirname "$0")/.." && pwd)
cyclonedx_version=${CARGO_CYCLONEDX_VERSION:-0.5.10}

python3 "$root/release/engine_release.py" check-dist "$stage" --version "$version"

command -v cargo-cyclonedx >/dev/null 2>&1 || cargo install --locked "cargo-cyclonedx@$cyclonedx_version"
cd "$root"
cargo metadata --locked --format-version 1 > /dev/null
cargo cyclonedx --manifest-path crates/fair-bioheaders-tools-python/Cargo.toml \
  --format json --spec-version 1.5 --target all \
  --override-filename "fair-bioheaders-tools-$version.cdx"
# cargo-cyclonedx writes one file per workspace member; keep the engine's.
mv "crates/fair-bioheaders-tools-python/fair-bioheaders-tools-$version.cdx.json" "$stage/"
rm -f crates/*/"fair-bioheaders-tools-$version.cdx.json"

python3 "$root/release/engine_release.py" sums "$stage"
python3 "$root/release/engine_release.py" sums "$stage" --verify > /dev/null
cat "$stage/SHA256SUMS"
