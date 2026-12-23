#!/usr/bin/env bash
# SPDX-License-Identifier: MPL-2.0
set -euo pipefail
check=$(dirname "$0")/check_versions.sh
tmp=$(mktemp -d)
trap 'rm -f "$tmp/macros.xml"; rmdir "$tmp"' EXIT
file=$tmp/macros.xml
tool='<token name="@TOOL_VERSION@">0.14.1</token>'
suffix() { printf '<token name="@VERSION_SUFFIX@">%s</token>' "$1"; }

expect() {
    local expected=$1 output
    printf '<macros>%s</macros>\n' "$2" > "$file"
    if output=$(bash "$check" "$file" 0.14.1 2>&1); then
        [[ $expected == pass ]] && return 0
    elif [[ $expected != pass && $output == *"$expected"* ]]; then
        return 0
    fi
    echo "Expected $expected for $2, got $output" >&2
    exit 1
}

for n in 0 2 007; do
    expect pass "$tool$(suffix "$n")"
done
expect @VERSION_SUFFIX@ "$tool"
expect @VERSION_SUFFIX@ "$tool$(suffix 0)$(suffix 0)"
for n in '' -1 +1 2.5 ' 1' '1&#10;' '٢' '<x>1</x>'; do
    expect @VERSION_SUFFIX@ "$tool$(suffix "$n")"
done
expect @TOOL_VERSION@ "$(suffix 0)"
expect @TOOL_VERSION@ "$tool$tool$(suffix 0)"
expect @TOOL_VERSION@ "${tool/0.14.1/0.14.2}$(suffix 0)"
