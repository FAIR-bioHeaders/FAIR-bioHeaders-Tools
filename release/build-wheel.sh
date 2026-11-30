#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Build one fair-bioheaders-tools wheel (or the sdist) from the repository root
# (specs/007 research R2). Runs on a host runner or inside a manylinux or
# musllinux container started with `docker run`.
#
#   release/build-wheel.sh OUTDIR [COMPATIBILITY|sdist]
#
# COMPATIBILITY is a maturin --compatibility value (manylinux_2_28,
# musllinux_1_2); omit it on macOS and Windows. Uses the toolchain pinned in
# rust-toolchain.toml, maturin $MATURIN_VERSION, --release --locked and default
# features only (never fault-injection).
set -euo pipefail

out=${1:?usage: build-wheel.sh OUTDIR [COMPATIBILITY|sdist]}
compat=${2:-}
maturin_version=${MATURIN_VERSION:-1.16.0}
manifest=crates/fair-bioheaders-tools-python/Cargo.toml
work=${RUNNER_TEMP:-${TMPDIR:-/tmp}}
if command -v cygpath >/dev/null 2>&1; then work=$(cygpath -u "$work"); fi
work=$work/fht-build

if ! command -v cargo >/dev/null 2>&1; then
  # Containers have no Rust: a private rustup per build. The toolchain itself
  # comes from rust-toolchain.toml on first use.
  export RUSTUP_HOME="$work/rustup" CARGO_HOME="$work/cargo"
  curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain none
  # shellcheck disable=SC1091
  . "$CARGO_HOME/env"
fi

# A Python to run maturin: the manylinux/musllinux images keep theirs in /opt/python.
py=""
for candidate in /opt/python/cp312-cp312/bin/python python3 python; do
  if command -v "$candidate" >/dev/null 2>&1; then py=$candidate; break; fi
done
[ -n "$py" ] || { echo "build-wheel.sh: no Python found" >&2; exit 1; }
rm -rf "$work/venv"
"$py" -m venv "$work/venv"
if [ -x "$work/venv/Scripts/python.exe" ]; then vpy="$work/venv/Scripts/python.exe"; else vpy="$work/venv/bin/python"; fi
"$vpy" -m pip install -q "maturin==$maturin_version"

if [ -z "${SOURCE_DATE_EPOCH:-}" ] && command -v git >/dev/null 2>&1; then
  SOURCE_DATE_EPOCH=$(git log -1 --format=%ct 2>/dev/null || true)
fi
[ -n "${SOURCE_DATE_EPOCH:-}" ] && export SOURCE_DATE_EPOCH

rustc --version || true
mkdir -p "$out"
if [ "$compat" = sdist ]; then
  "$vpy" -m maturin sdist -m "$manifest" -o "$out"
else
  "$vpy" -m maturin build --release --locked -m "$manifest" -o "$out" ${compat:+--compatibility "$compat"}
fi
ls -l "$out"
