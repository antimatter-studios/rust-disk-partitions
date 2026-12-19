#!/usr/bin/env bash
# The release notes for a blk.probe tag come from the tool's own changelog,
# crates/blk-probe/CHANGELOG.md, not the workspace root CHANGELOG.md (#218).
#
# The changelog-notes action resolves the repository root inside the guard and
# reads the root CHANGELOG.md no matter which `path:` it is given, so a
# blk-probe-v0.2.2 tag failed with "no '## v0.2.2' section" although
# crates/blk-probe/CHANGELOG.md has one. The workflow's notes step must
# extract the section from the tool's changelog itself, and the extraction
# must produce that version's notes and stop before the next version.
#
#   bash crates/blk-probe/tests/scripts/test-release-notes.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)"

fails=0
ok()   { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

command -v python3 >/dev/null 2>&1 || { echo "FAIL  python3 is required" >&2; exit 1; }
python3 -c 'import yaml' 2>/dev/null ||
    { echo "FAIL  the python3 yaml module is required (pip install pyyaml)" >&2; exit 1; }

SANDBOX="$(mktemp -d "${TMPDIR:-/tmp}/blk-probe-release-notes.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

WORKFLOW="$REPO/.github/workflows/release-blk-probe.yml"
if [[ ! -f "$WORKFLOW" ]]; then
    fail ".github/workflows/release-blk-probe.yml is missing"
    echo "FAIL  $fails check(s) failed" >&2
    exit 1
fi

# Pull the notes step's run script and env out of the publish job, expanded as
# YAML rather than scanned by line.
python3 - "$WORKFLOW" "$SANDBOX/notes-run.sh" "$SANDBOX/notes.env" <<'PY'
import sys, yaml

workflow, run_path, env_path = sys.argv[1:4]
doc = yaml.safe_load(open(workflow)) or {}
jobs = doc.get("jobs") or {}
step = None
for name, job in jobs.items():
    for s in job.get("steps") or []:
        if "release notes" in str(s.get("name") or "").lower():
            step = s
            break
    if step is not None:
        break

if step is None:
    sys.exit("no step named for the release notes")

uses = str(step.get("uses") or "")
if uses:
    sys.exit(f"the release notes step delegates to {uses}; it must read crates/blk-probe/CHANGELOG.md itself")

run = str(step.get("run") or "")
if "crates/blk-probe/CHANGELOG.md" not in run:
    sys.exit("the release notes step does not read crates/blk-probe/CHANGELOG.md")

env = step.get("env") or {}
if "${{ needs.verify-tag.outputs.version }}" not in str(env.get("VERSION") or ""):
    sys.exit("the release notes step does not take VERSION from verify-tag")

open(run_path, "w").write(run)
open(env_path, "w").write("\n".join(f"{k}={v}" for k, v in env.items() if k != "VERSION"))
PY
if [[ ! -f "$SANDBOX/notes-run.sh" ]]; then
    fail "the release-blk-probe workflow's notes step does not read crates/blk-probe/CHANGELOG.md itself"
    echo "FAIL  $fails check(s) failed" >&2
    exit 1
fi
ok "the release notes step reads crates/blk-probe/CHANGELOG.md itself"

# 0.2.2 is the release whose notes failed (#218); its section stays in the
# changelog, so the guard does not depend on the version currently in Cargo.toml.
version=0.2.2

# Run the workflow's own notes step against the real changelog.
(
    cd "$REPO" || exit 1
    export VERSION="$version"
    export RUNNER_TEMP="$SANDBOX"
    bash "$SANDBOX/notes-run.sh"
) >"$SANDBOX/step.log" 2>&1
status=$?
notes="$SANDBOX/release-notes.md"
if [[ $status -ne 0 ]]; then
    fail "the workflow's notes step failed for $version:"
    cat "$SANDBOX/step.log" >&2
elif [[ ! -s "$notes" ]]; then
    fail "the workflow's notes step wrote no release notes for $version"
else
    ok "the workflow's notes step writes release notes for $version"
    if grep -qF "## What's Changed" "$notes" &&
       grep -qF "rust-fs-core\` 0.5.2" "$notes"; then
        ok "the notes carry crates/blk-probe/CHANGELOG.md's $version section"
    else
        fail "the notes do not carry crates/blk-probe/CHANGELOG.md's $version section:"
        cat "$notes" >&2
    fi
    if grep -qF "## 0.2.1" "$notes" || grep -qF "linux-arm64 tarball" "$notes"; then
        fail "the notes run past $version into the next release's section"
    else
        ok "the notes stop before the next release's section"
    fi
    if grep -qF "LUKS volumes are recognised" "$notes"; then
        fail "the notes came from the workspace root CHANGELOG.md"
    else
        ok "the notes are not the workspace root CHANGELOG.md's section"
    fi
fi

# A missing section fails loudly instead of writing empty notes.
(
    cd "$REPO" || exit 1
    export RUNNER_TEMP="$SANDBOX/missing"
    mkdir -p "$RUNNER_TEMP"
    bash crates/blk-probe/scripts/changelog-notes.sh crates/blk-probe/CHANGELOG.md 99.99.99 "$RUNNER_TEMP/release-notes.md"
) >"$SANDBOX/missing.log" 2>&1
if [[ $? -ne 0 ]] && [[ ! -s "$SANDBOX/missing/release-notes.md" ]]; then
    ok "a version with no section fails and writes no notes"
else
    fail "a version with no section did not fail loudly"
fi

if (( fails > 0 )); then
    echo "FAIL  $fails check(s) failed" >&2
    exit 1
fi
echo "PASS  the release notes come from crates/blk-probe/CHANGELOG.md"
