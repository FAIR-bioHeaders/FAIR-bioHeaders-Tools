#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Reproducible build + acceptance + measurement for the Alpine runtime
# container candidate (Tools #210 container slice). Run from any directory;
# everything is measured on the ACTUAL images built on THIS machine — the
# numbers printed are evidence for the current host architecture only.
set -euo pipefail

HERE="$(cd "$(dirname "$0")" && pwd)"
ROOT="$(cd "$HERE/../../.." && pwd)"
cd "$ROOT"

REV="$(git rev-parse HEAD)"
TAG_CANDIDATE="fh-core-alpine:candidate-$REV"
TAG_ACCEPT="fh-core-alpine:acceptance-$REV"
PLATFORM="$(docker version --format '{{.Server.Os}}/{{.Server.Arch}}')"

echo "== context: git-tracked Rust-owned inputs only (no local caches) =="
CTX="$(mktemp -d /tmp/fh-core-ctx.XXXXXX)"
trap 'rm -rf "$CTX"' EXIT
git ls-files Cargo.toml Cargo.lock rust-toolchain.toml LICENSE crates \
  | tar cf - -T - | tar xf - -C "$CTX"

echo "== build candidate =="
docker buildx build --load -f crates/fair-bioheaders-tools-capi/container/Dockerfile \
  --build-arg CORE_REVISION="$REV" --target candidate -t "$TAG_CANDIDATE" "$CTX"

echo "== build acceptance overlay (candidate bytes unchanged; RUN executes the harness at build) =="
docker buildx build --load -f crates/fair-bioheaders-tools-capi/container/Dockerfile \
  --build-arg CORE_REVISION="$REV" --target acceptance -t "$TAG_ACCEPT" "$CTX"

echo "== execute acceptance against the INSTALLED artifacts (fresh container) =="
docker run --rm --entrypoint /usr/local/libexec/fh-acceptance/acceptance "$TAG_ACCEPT"

echo "== measurements ($PLATFORM) =="
docker history --no-trunc --format '{{.Size}}\t{{.CreatedBy}}' "$TAG_CANDIDATE" | head -20
echo "--- compressed/unpacked size ---"
docker image inspect "$TAG_CANDIDATE" --format 'unpacked_bytes={{.Size}}'
docker save "$TAG_CANDIDATE" | gzip | wc -c | awk '{print "compressed_bytes="$1}'
echo "--- final-layer file inventory ---"
docker run --rm --entrypoint sh "$TAG_CANDIDATE" -c \
  'find /usr/local -type f -o -type l 2>/dev/null | sort | xargs ls -l 2>/dev/null | awk "{print \$5, \$9}"'
echo "--- runtime artifact identity (static archive; binutils stays out of the candidate) ---"
docker run --rm --entrypoint sh "$TAG_CANDIDATE" -c \
  'sha256sum /usr/local/lib/libfhcore.a; ls -l /usr/local/lib /usr/local/include'
docker run --rm --entrypoint sh "$TAG_ACCEPT" -c \
  'apk add --no-cache binutils >/dev/null 2>&1 && nm -g /usr/local/lib/libfhcore.a 2>/dev/null | grep -cE " T fh_"' | \
  awk '{print "exported fh_* symbols in the installed archive: "$1}'
echo "--- no compilers/cargo/sources in the final image (must print nothing) ---"
docker run --rm --entrypoint sh "$TAG_CANDIDATE" -c \
  'ls /usr/local/cargo /root/.cargo /src 2>/dev/null; command -v cargo rustc gcc 2>/dev/null' || true
echo "== candidate image reference: $TAG_CANDIDATE ($PLATFORM) =="
