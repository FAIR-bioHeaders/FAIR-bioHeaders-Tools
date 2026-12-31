#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
set -euo pipefail
guard="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)/check_retired_toolkit_paths.sh"
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT
unset GIT_DIR GIT_WORK_TREE GIT_INDEX_FILE GIT_COMMON_DIR GIT_OBJECT_DIRECTORY GIT_ALTERNATE_OBJECT_DIRECTORIES
cd "$tmp"
git init -q
valid=(
  bioheaders/assess/data/{assessment-report,rubric,synonyms}.schema.json
  tests/galaxy_metadata_tool_test.py
  tests/fixtures/fhp/manifest.json
  tests/fixtures/sample.{fasta,gfa,json,jsonld,yaml,html,md,gff3,fa,fna,fasta.gz}
  examples/ordinary.md 'docs/résumé.md' $'docs/tab\tname.md'
  $'docs/newline\nname.md' 'docs/quote".md'
  crates/engine/binding.py scripts/release.py
)
invalid=(
  docs/tool.pyw docs/tool.pyx examples/tool.pxd examples/tool.PY
  examples/Pipfile docs/MANIFEST.in examples/requirements-dev.in
  docs/environment.yml docs/environment.yaml examples/Dockerfile
  examples/requirements.txt docs/pack.tar.gz docs/Dockerfile.yaml
  docs/docker-compose.yaml docs/compose.production.yaml
  $'docs/newline\ncode.py' tests/other.py
  bioheaders/assess/data/unapproved.schema.json fhr.py
)
for tracked_path in "${valid[@]}"; do
  mkdir -p -- "$(dirname -- "$tracked_path")"
  touch -- "$tracked_path"
done
git add -f -- .
bash "$guard"
for tracked_path in "${invalid[@]}"; do
  mkdir -p -- "$(dirname -- "$tracked_path")"
  touch -- "$tracked_path"
  git add -f -- "$tracked_path"
  if output=$(bash "$guard" 2>&1); then
    printf 'Unexpected admission: %q\n' "$tracked_path" >&2
    exit 1
  fi
  expected=$(printf '%q' "$tracked_path")
  if ! grep -Fxq -- "$expected" <<< "$output"; then
    printf 'Missing exact path diagnostic for %q\n%s\n' "$tracked_path" "$output" >&2
    exit 1
  fi
  rm -- "$tracked_path"
  git add -u -- "$tracked_path"
done
bash "$guard"
# Missing repository must not be confused with a successful empty index.
mkdir -- "$tmp/not-a-repo"
if output=$(cd "$tmp/not-a-repo" && GIT_CEILING_DIRECTORIES="$tmp" bash "$guard" 2>&1); then
  echo 'Unexpected successful guard outside a Git repository' >&2
  exit 1
fi
if ! grep -Fq 'fatal: not a git repository' <<< "$output"; then
  printf 'Unexpected failure outside a Git repository:\n%s\n' "$output" >&2
  exit 1
fi
printf 'Passed %d retained-path and %d single-path rejection controls plus Git failure\n' "${#valid[@]}" "${#invalid[@]}"
