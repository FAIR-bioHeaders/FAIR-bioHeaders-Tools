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
  # Containers have no Rust: a private rustup per build, with no toolchain
  # until the explicit install below.
  export RUSTUP_HOME="$work/rustup" CARGO_HOME="$work/cargo"
  curl -sSf https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal --default-toolchain none
  # shellcheck disable=SC1091
  . "$CARGO_HOME/env"
fi

# Install the pinned toolchain once, explicitly, before anything else can run a
# rustup proxy, and then stop rustup from installing anything on its own.
# pip runs `rustc --version` with a 0.5 s timeout for its user agent. Under
# rustup's auto-install, that call from the repository root starts installing
# the rust-toolchain.toml toolchain with its clippy and rustfmt, and pip kills
# it part-way. The next rustup call then has to recover the partial toolchain,
# which fails at random with "failed to install component:
# 'clippy-preview-<target>', detected conflict: 'bin/cargo-clippy'" (seen on
# the aarch64 container builds, including the core-v0.3.0 release run).
# A wheel needs neither clippy nor rustfmt: RUSTUP_TOOLCHAIN selects the pinned
# channel without the file's components, and RUSTUP_AUTO_INSTALL=0 makes any
# later proxy call use exactly what is installed here or fail.
# RUSTUP_AUTO_INSTALL is honoured from rustup 1.28.1; an older rustup ignores
# it, but the explicit install and RUSTUP_TOOLCHAIN still pin the toolchain.
# Without rustup (a host Rust from elsewhere), the same version check applies:
# a release wheel is built with the pinned rustc or not at all.
channel=$(sed -n 's/^channel *= *"\([^"]*\)".*/\1/p' rust-toolchain.toml)
[ -n "$channel" ] || { echo "build-wheel.sh: no channel in rust-toolchain.toml" >&2; exit 1; }
if command -v rustup >/dev/null 2>&1; then
  export RUSTUP_AUTO_INSTALL=0 RUSTUP_TOOLCHAIN="$channel"
  rustup toolchain install "$channel" --profile minimal --no-self-update
fi
version=$(rustc --version)
case "$version" in
  "rustc $channel "*) echo "$version" ;;
  *) echo "build-wheel.sh: rustc is not the pinned $channel: $version" >&2; exit 1 ;;
esac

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

mkdir -p "$out"
if [ "$compat" = sdist ]; then
  "$vpy" -m maturin sdist -m "$manifest" -o "$out"
else
  "$vpy" -m maturin build --release --locked -m "$manifest" -o "$out" ${compat:+--compatibility "$compat"}
fi
ls -l "$out"
