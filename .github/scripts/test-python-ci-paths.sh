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

# Matching filters can both miss an input. Cover the release preflight,
# matrix links, plugin and container tests, and root pytest/mypy configuration
# even before a configuration file is added.
for path in conftest.py pytest.ini .pytest.ini pytest.toml .pytest.toml \
            setup.cfg tox.ini pyproject.toml mypy.ini .mypy.ini \
            CITATION.cff README.md CHANGELOG.md AGENTS.md LICENSE \
            .claude-plugin/marketplace.json docker/requirements.in \
            docker/requirements.txt 'tests/**' \
            '!tests/galaxy_metadata_tool_test.py' .github/scripts/test-python-ci-paths.sh; do
    if ! grep -Fxq -- "$path" <<< "$gate"; then
        echo "Missing snapshot path: $path" >&2
        exit 1
    fi
done
