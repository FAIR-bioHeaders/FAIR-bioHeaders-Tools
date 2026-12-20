#!/usr/bin/env bash
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
#
# Python-native acceptance of an installed fair-bioheaders-tools wheel, outside
# the checkout (specs/007 research R5; native-language CI rule). Runs on a host
# runner or inside a container started with `docker run`.
#
#   release/installed-suite.sh WHEELDIR PYTHON [EXPECTED_VERSION]
#
# WHEELDIR holds the wheel(s) to install; pip may only use them (no index, no
# sdist). FH_SPEC_V060 and FH_SPEC_34BBE21A name where the pinned corpora are
# cloned (created when absent); FH_RECEIPT_DIR receives the receipts.
set -euo pipefail

wheels=${1:?usage: installed-suite.sh WHEELDIR PYTHON [EXPECTED_VERSION]}
python=${2:?usage: installed-suite.sh WHEELDIR PYTHON [EXPECTED_VERSION]}
expected=${3:-}
root=$(cd "$(dirname "$0")/.." && pwd)
tmp=${RUNNER_TEMP:-${TMPDIR:-/tmp}}
# Git Bash on Windows: work in POSIX paths; native() converts for Python.
if command -v cygpath >/dev/null 2>&1; then tmp=$(cygpath -u "$tmp"); root=$(cygpath -u "$root"); fi

native() {  # a path every tool on this platform accepts (Windows: D:/a/...)
  if command -v cygpath >/dev/null 2>&1; then cygpath -m "$1"; else printf '%s\n' "$1"; fi
}

: "${FH_SPEC_V060:=$tmp/spec-v0.6.0}"
: "${FH_SPEC_34BBE21A:=$tmp/spec-34bbe21a}"
: "${FH_RECEIPT_DIR:=$tmp/receipts}"
export FH_SPEC_V060 FH_SPEC_34BBE21A FH_RECEIPT_DIR
for pin in "$FH_SPEC_V060 0ae18b00ee4bd71ab2dc28bae706b0f9d195076b" \
           "$FH_SPEC_34BBE21A 34bbe21ac68a99c6e9324cbe7b6a66cd449fbe3b"; do
  # shellcheck disable=SC2086 # split "dir commit" on purpose
  set -- $pin
  if [ ! -d "$1/.git" ]; then
    # Exact bytes: never convert line endings (Windows runners default to autocrlf).
    git -c core.autocrlf=false init -q "$1"
    git -C "$1" config core.autocrlf false
    # Retry: a stalled fetch (under 1 KB/s for 120 s) or a network error
    # fails the attempt instead of hanging until the job times out.
    for attempt in 1 2 3; do
      git -c http.lowSpeedLimit=1000 -c http.lowSpeedTime=120 -C "$1" fetch -q --depth 1 https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification.git "$2" && break
      if [ "$attempt" = 3 ]; then echo "fetching Specification $2 failed 3 times" >&2; exit 1; fi
      sleep $((attempt * 15))
    done
    git -C "$1" checkout -q FETCH_HEAD
  fi
  test "$(git -C "$1" rev-parse HEAD)" = "$2"
done
FH_SPEC_V060=$(native "$FH_SPEC_V060")
FH_SPEC_34BBE21A=$(native "$FH_SPEC_34BBE21A")
FH_RECEIPT_DIR=$(native "$FH_RECEIPT_DIR")

venv="$tmp/fht-installed-venv"
rm -rf "$venv"
"$python" -m venv "$venv"
if [ -x "$venv/Scripts/python.exe" ]; then vpy="$venv/Scripts/python.exe"; else vpy="$venv/bin/python"; fi
# Old pips (as packaged on AlmaLinux 8) may not know the manylinux_2_28 tag.
"$vpy" -m pip install -q --upgrade pip
"$vpy" -m pip install -q pytest
"$vpy" -m pip install --no-index --only-binary :all: --find-links "$(native "$wheels")" fair-bioheaders-tools

cd "$tmp"
"$vpy" - "$expected" <<'PY'
import platform, sys
import fair_bioheaders_tools as fht
from fair_bioheaders_tools import _native
expected = sys.argv[1]
print(f"python {platform.python_version()} ({platform.python_implementation()}) on {platform.platform()}")
print(f"fair-bioheaders-tools {fht.__version__}; engine {fht.ENGINE_VERSION}; ABI {fht.ABI_VERSION}")
assert _native.FAULT_INJECTION is False, "a release wheel must not carry fault injection"
if expected:
    assert fht.__version__ == expected, f"installed {fht.__version__}, expected {expected}"
PY
"$vpy" -m pytest -rs -p no:cacheprovider "$(native "$root/crates/fair-bioheaders-tools-python/tests")"
cat "$FH_RECEIPT_DIR"/*.json
