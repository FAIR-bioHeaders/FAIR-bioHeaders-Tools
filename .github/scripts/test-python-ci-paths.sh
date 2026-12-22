#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Run at the checkout root with yq v4 (available on ubuntu-24.04).
set -euo pipefail
push=$(yq -r '.on.push.paths[]' .github/workflows/pytest.yaml)
gate=$(yq -r '.jobs.changes.with.paths' .github/workflows/python-ci.yml)
if [[ $push != "$gate" ]]; then
    echo 'Snapshot push and PR/merge group paths differ' >&2
    diff -u <(printf '%s\n' "$push") <(printf '%s\n' "$gate")
    exit 1
fi

# Include root configuration even before those paths exist. A newly added
# conftest can change discovery without touching tests/ or the package.
for path in conftest.py pytest.ini .pytest.ini pytest.toml .pytest.toml \
            setup.cfg tox.ini pyproject.toml 'tests/**' \
            '!tests/galaxy_metadata_tool_test.py' .github/scripts/test-python-ci-paths.sh; do
    if ! grep -Fxq -- "$path" <<< "$gate"; then
        echo "Missing snapshot path: $path" >&2
        exit 1
    fi
done
