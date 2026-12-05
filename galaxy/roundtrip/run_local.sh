#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Serve the local Galaxy 27 (native pearson_fasta, pinned merge commit of
# Galaxy #24967) with the five fair_bioheaders wrappers and execute the
# complete author round trip against it. Passes extra args to the driver
# (e.g. --learner /path/to/S288C_reference_sequence_R64-1-1_20110203.fasta).
#
# Overridable environment:
#   RT_VENV   venv with planemo==0.75.47, bioblend and fair-bioheaders==0.14.0
#             (also supplies the `bioheaders` CLI used by jobs under
#             --no_dependency_resolution; the executed version is measured
#             into the receipt from the report's "Checked with:" line)
#   GX_ROOT   Galaxy source checkout at commit
#             9447878dec976bc4b8e60d9c1c8b2ba3a940603b (merged #24967)
#   RT_PORT   local port (default 19312)
#   RT_OUT    output directory for the receipt (default ./roundtrip-out)
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TOOLS_REPO="$(cd "$HERE/../.." && pwd)"
WS="$(cd "$HERE/../../../.." && pwd)"   # federation workspace root

RT_VENV="${RT_VENV:-$WS/.venvs/gloria-galaxy-rt}"
RT_VENV="$(cd "$RT_VENV" && pwd)"
GX_ROOT="${GX_ROOT:-$WS/worktrees/galaxy-27-pin}"
RT_PORT="${RT_PORT:-19312}"
RT_OUT="${RT_OUT:-$PWD/roundtrip-out}"
GX_PIN=9447878dec976bc4b8e60d9c1c8b2ba3a940603b

# The served Galaxy and its jobs inherit THIS environment (--no_dependency_
# resolution): the toolkit CLI and any tool-side interpreter must be on PATH
# before planemo starts, not only for the driver.
export PATH="$RT_VENV/bin:$PATH"

[ -x "$RT_VENV/bin/planemo" ] || { echo "planemo not found in $RT_VENV (see README)" >&2; exit 1; }
[ "$(git -C "$GX_ROOT" rev-parse HEAD)" = "$GX_PIN" ] || { echo "$GX_ROOT is not at the pinned Galaxy commit $GX_PIN" >&2; exit 1; }
mkdir -p "$RT_OUT"
LOG="$RT_OUT/planemo-serve.log"

# Start a private session so teardown cannot target another Planemo run.
"$RT_VENV/bin/python" -c 'import os, sys; os.setsid(); os.execv(sys.argv[1], sys.argv[1:])' \
  "$RT_VENV/bin/planemo" serve --port "$RT_PORT" --galaxy_root "$GX_ROOT" \
  --no_dependency_resolution "$TOOLS_REPO/galaxy/tools/fair_bioheaders" >"$LOG" 2>&1 &
PLANEMO=$!
cleanup() {
  # Only signal this invocation's private process group, including reparented
  # children that remain in the session. Never match host-wide command names.
  kill -TERM -- "-$PLANEMO" 2>/dev/null || true
  for _ in $(seq 1 20); do
    kill -0 -- "-$PLANEMO" 2>/dev/null || break
    sleep 0.1
  done
  kill -KILL -- "-$PLANEMO" 2>/dev/null || true
  wait "$PLANEMO" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

CFG=""
for _ in $(seq 1 240); do
  CFG="$(sed -n 's|.*GALAXY_CONFIG_FILE=\([^ ]*galaxy.yml\).*|\1|p' "$LOG" | head -1)"
  if [ -n "$CFG" ] && [ -f "$CFG" ]; then break; fi
  if ! kill -0 "$PLANEMO" 2>/dev/null; then echo "planemo died; see $LOG" >&2; tail -20 "$LOG" >&2; exit 1; fi
  sleep 2
done
KEY="$("$RT_VENV/bin/python" "$HERE/read_key.py" "$CFG")"
[ -n "$KEY" ] || { echo "no admin key in $CFG" >&2; exit 1; }
for _ in $(seq 1 240); do
  if curl -fsS "http://127.0.0.1:$RT_PORT/api/version" >/dev/null 2>&1; then break; fi
  sleep 2
done
curl -fsS "http://127.0.0.1:$RT_PORT/api/version" >/dev/null || { echo "Galaxy did not come up; see $LOG" >&2; exit 1; }
echo "[run_local] Galaxy up on :$RT_PORT; executing round trip"

PATH="$RT_VENV/bin:$PATH" "$RT_VENV/bin/python" "$HERE/run_roundtrip.py" \
  --url "http://127.0.0.1:$RT_PORT" --key "$KEY" --outdir "$RT_OUT" "$@"
STATUS=$?
echo "$CFG" > "$RT_OUT/galaxy-config-path.txt"
exit "$STATUS"
