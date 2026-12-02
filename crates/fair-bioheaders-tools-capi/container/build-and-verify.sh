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
git archive "$REV" Cargo.toml Cargo.lock rust-toolchain.toml LICENSE crates \
  | tar xf - -C "$CTX"

echo "== build candidate =="
docker buildx build --load -f "$CTX/crates/fair-bioheaders-tools-capi/container/Dockerfile" \
  --build-arg CORE_REVISION="$REV" --target candidate -t "$TAG_CANDIDATE" "$CTX"

echo "== build acceptance overlay (candidate bytes unchanged; RUN executes the harness at build) =="
docker buildx build --load -f "$CTX/crates/fair-bioheaders-tools-capi/container/Dockerfile" \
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

expect_rejection() {
  local name="$1"
  local expected_check="$2"
  shift 2
  local output
  if output="$(docker run --rm "$@" "$TAG_ACCEPT" 2>&1)"; then
    echo "FAIL $name: acceptance unexpectedly succeeded" >&2
    exit 1
  fi
  if ! grep -Fq "FAIL $expected_check" <<<"$output"; then
    echo "FAIL $name: acceptance failed for an unexpected reason" >&2
    printf '%s\n' "$output" >&2
    exit 1
  fi
  echo "PASS $name: $expected_check rejected the input"
}

echo "--- installed-artifact identity negative controls ---"
CORRUPT_ARTIFACT="$(mktemp /tmp/fh-core-corrupt.XXXXXX)"
trap 'rm -rf "$CTX"; rm -f "$CORRUPT_ARTIFACT"' EXIT
expect_rejection "missing archive" "installed-artifact-identity" \
  --mount type=tmpfs,destination=/usr/local/lib
expect_rejection "missing header" "installed-artifact-identity" \
  --mount type=tmpfs,destination=/usr/local/include
expect_rejection "corrupted archive" "installed-artifact-identity" \
  --mount "type=bind,source=$CORRUPT_ARTIFACT,target=/usr/local/lib/libfhcore.a,readonly"
expect_rejection "corrupted header" "installed-artifact-identity" \
  --mount "type=bind,source=$CORRUPT_ARTIFACT,target=/usr/local/include/fhcore.h,readonly"

echo "--- forged engine provenance must not pass ---"
FORGED_PROVENANCE="$(mktemp /tmp/fh-core-provenance.XXXXXX)"
trap 'rm -rf "$CTX"; rm -f "$CORRUPT_ARTIFACT" "$FORGED_PROVENANCE"' EXIT
docker run --rm --entrypoint cat "$TAG_CANDIDATE" \
  /usr/local/share/doc/libfhcore/PROVENANCE \
  | sed 's/^engine_version=.*/engine_version=0.0.0-forged/' > "$FORGED_PROVENANCE"
grep -Fxq 'engine_version=0.0.0-forged' "$FORGED_PROVENANCE"
expect_rejection "forged engine version" "provenance-agrees" \
  --mount "type=bind,source=$FORGED_PROVENANCE,target=/usr/local/share/doc/libfhcore/PROVENANCE,readonly"

echo "--- no compilers/cargo/sources in the final image (must print nothing) ---"
docker run --rm --entrypoint sh "$TAG_CANDIDATE" -c \
  'set -eu
   for path in /usr/local/cargo /root/.cargo /src; do
     if [ -e "$path" ]; then
       echo "forbidden build path present: $path" >&2
       exit 1
     fi
   done
   for tool in cargo rustc gcc cc clang make; do
     if command -v "$tool" >/dev/null 2>&1; then
       echo "forbidden build tool present: $tool" >&2
       exit 1
     fi
   done'
echo "== candidate image reference: $TAG_CANDIDATE ($PLATFORM) =="
