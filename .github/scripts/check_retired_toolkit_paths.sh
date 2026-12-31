#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Path-only guard against reintroducing the retired toolkit. This does not
# inspect file contents or govern the separately owned engine infrastructure.
set -euo pipefail
back=$(
  git ls-files -z -- bioheaders tests examples docs fasta gfa fhr compat docker \
    ':(glob)*.py' pyproject.toml poetry.lock Dockerfile |
  while IFS= read -r -d '' tracked_path; do
    case "$tracked_path" in
      bioheaders/assess/data/assessment-report.schema.json|bioheaders/assess/data/rubric.schema.json|bioheaders/assess/data/synonyms.schema.json|tests/galaxy_metadata_tool_test.py)
        continue ;;
      tests/data/*|tests/fixtures/*|examples/*|docs/*)
        # Add new retained formats explicitly through review; never edit sample
        # bytes. Reject known packaging/config names even with an asset suffix.
        name=${tracked_path##*/}
        case "${name,,}" in
          dockerfile*|*.dockerfile|requirements*|pipfile*|environment*.yaml|environment*.yml|compose*.yaml|compose*.yml|docker-compose*.yaml|docker-compose*.yml)
            ;;
          *)
            case "${name,,}" in
              *.fasta|*.fasta.gz|*.gfa|*.json|*.jsonld|*.yaml|*.html|*.md|*.gff3|*.fa|*.fna)
                continue ;;
            esac ;;
        esac ;;
    esac
    # Preserve a single diagnostic record even with whitespace/control bytes.
    printf '%q\n' "$tracked_path"
  done
)
if [[ -n "$back" ]]; then
  echo "::error::the Python toolkit lives in FAIR-bioHeaders-Tools-Python; remove or review retained asset format:"
  printf '%s\n' "$back"
  exit 1
fi
