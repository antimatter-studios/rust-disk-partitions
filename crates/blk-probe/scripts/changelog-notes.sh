#!/usr/bin/env bash
# Extract one version's release notes from a CHANGELOG.md.
#
# blk.probe is a workspace member with its own changelog, so its release notes
# must come from crates/blk-probe/CHANGELOG.md, not the workspace root (#218).
# The caller passes the changelog path explicitly; this script reads that file
# and writes the section under a "What's Changed" heading like the family's
# release notes.
#
# Usage: scripts/changelog-notes.sh <changelog> <version> <output-file>
#   e.g. scripts/changelog-notes.sh crates/blk-probe/CHANGELOG.md 0.2.2 notes.md
set -euo pipefail

if [[ $# -ne 3 ]]; then
    echo "usage: changelog-notes.sh <changelog> <version> <output-file>" >&2
    exit 1
fi

changelog="$1"
version="${2#v}"
out="$3"

if [[ ! -f "$changelog" ]]; then
    echo "changelog-notes: no $changelog" >&2
    exit 1
fi

# A version heading is `## vX.Y.Z`, `## [X.Y.Z]` or `## X.Y.Z`, anything after
# it (a date, a title) ignored. The section ends at the next `## ` heading or
# at Keep a Changelog's link definitions (`[x]: url`) at the end of the file.
body="$(awk -v ver="$version" '
    /^##[[:space:]]/ {
      if (insec) exit
      s=$0; sub(/^##[[:space:]]+/, "", s); sub(/^\[/, "", s); sub(/^v/, "", s)
      split(s, a, /[][[:space:]]/)
      if (a[1] == ver) { insec=1; next }
    }
    insec && /^\[[^]]+\]:[[:space:]]/ { exit }
    insec {
      if (!started && $0 ~ /^[[:space:]]*$/) next
      started=1; print
    }
  ' "$changelog")"

if [[ -z "$body" ]]; then
    echo "changelog-notes: no '## v$version' section in $changelog" >&2
    exit 1
fi

mkdir -p "$(dirname "$out")"
printf "## What's Changed\n\n%s\n" "$body" > "$out"
