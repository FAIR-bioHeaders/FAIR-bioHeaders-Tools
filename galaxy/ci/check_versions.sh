#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
# Check the actual XML tokens, independent of the retained toolkit checkout.
set -euo pipefail
file=${1:?expected macros.xml}
pin=${2:?expected published toolkit version}
tool='/macros/token[@name="@TOOL_VERSION@"]'
suffix='/macros/token[@name="@VERSION_SUFFIX@"]'

# A sentinel preserves trailing whitespace through command substitution.
actual=$(xmllint --nonet --xpath "concat(count($tool), ':', string($tool), ':', count($tool/*))" "$file")
if [[ $actual != "1:$pin:0" ]]; then
    echo "Expected exactly one @TOOL_VERSION@ equal to $pin" >&2
    exit 1
fi
valid=$(xmllint --nonet --xpath "count($suffix) = 1 and not($suffix/*) and string-length($suffix) > 0 and translate($suffix, '0123456789', '') = ''" "$file")
if [[ $valid != true ]]; then
    echo 'Galaxy @VERSION_SUFFIX@ must be one nonnegative integer' >&2
    exit 1
fi
