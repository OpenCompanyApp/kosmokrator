#!/bin/sh
# Prints what CHANGELOG.md says about a version: ./scripts/release-notes.sh 1.2.3
set -eu

notes="$(awk -v heading="## [$1]" '
    index($0, "## [") == 1 { inside = index($0, heading) == 1; next }
    inside { print }
' "$(dirname "$0")/../CHANGELOG.md" | sed -e '/./,$!d')"
if [ -z "$notes" ]; then
    echo "CHANGELOG.md has nothing about $1." >&2
    exit 1
fi
echo "$notes"
