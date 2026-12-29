#!/usr/bin/env bash
# Every artifact upload goes through rust-fs-core's waiting upload action,
# and every job that runs a budgeted tier still keeps its logs.
#
# A direct actions/upload-artifact action can fail a job whose tests passed
# when the artifact service briefly refuses the upload. rust-fs-core's
# upload-artifact action waits boundedly for the service and uploads once
# (rust-fs-core#680, #687). This guard refuses any direct use in the
# workflows and refuses a job that runs a cargo test tier without keeping
# its logs with if: always() and a path under tmp/logs/.
#
# Parsed as YAML, so a step name, comment or run block cannot satisfy it.
#
#   bash tests/scripts/test-upload-artifacts.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"

fails=0
ok()   { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

command -v python3 >/dev/null 2>&1 || { echo "FAIL  python3 is required" >&2; exit 1; }
python3 -c 'import yaml' 2>/dev/null ||
    { echo "FAIL  the python3 yaml module is required (pip install pyyaml)" >&2; exit 1; }

CORE_UPLOAD="antimatter-studios/rust-fs-core/.github/actions/upload-artifact"

# scan <path> [--tier-logs]: every gap, one per line; nothing when clean.
scan() {
    python3 - "$1" "${2-}" "$CORE_UPLOAD" <<'PY'
import sys, yaml

path = sys.argv[1]
mode = sys.argv[2] if len(sys.argv) > 2 else ""
core = sys.argv[3]
doc = yaml.safe_load(open(path)) or {}
jobs = doc.get("jobs") or {}
gaps = []

def uses(step):
    return str(step.get("uses") or "")

def runs_tiers(job):
    for step in job.get("steps") or []:
        run = str(step.get("run") or "")
        if "tier.sh" in run and "cargo test" in run:
            return True
    return False

for name, job in jobs.items():
    for step in job.get("steps") or []:
        u = uses(step)
        if u.startswith("actions/upload-artifact@"):
            gaps.append(f"job {name} uses a direct actions/upload-artifact: {u}; "
                        f"call {core}@latest instead")
    if mode == "--tier-logs" and runs_tiers(job):
        kept = False
        for step in job.get("steps") or []:
            if not uses(step).startswith(core + "@"):
                continue
            cond = str(step.get("if", "")).replace("${{", "").replace("}}", "").strip()
            path_in_upload = str((step.get("with") or {}).get("path", ""))
            if cond == "always()" and "tmp/logs" in path_in_upload:
                kept = True
                break
        if not kept:
            gaps.append(f"job {name} runs a budgeted tier and does not keep its logs "
                        f"with {core}@latest, if: always(), path: tmp/logs/")

for g in gaps:
    print(g)
PY
}

SANDBOX="$(mktemp -d "${TMPDIR:-/tmp}/upload-artifacts.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

# --- 1. The scan refuses what it exists to refuse. ------------------------
cat >"$SANDBOX/good.yml" <<'GOOD'
on: push
jobs:
  tier:
    runs-on: ubuntu-latest
    steps:
      - run: bash ../rust-fs-core/scripts/tier.sh test debug 10 100 -- cargo test
      - name: keep the tier logs
        if: always()
        uses: antimatter-studios/rust-fs-core/.github/actions/upload-artifact@latest
        with:
          name: logs
          path: tmp/logs/
          if-no-files-found: warn
GOOD

if found="$(scan "$SANDBOX/good.yml" --tier-logs)" && [[ -z "$found" ]]; then
    ok "the scan accepts a tier job whose logs go through rust-fs-core's upload action"
else
    fail "the scan refused a good tier job:"$'\n'"${found:-<nothing>}"
fi

refused() { # <description> <expected gap> <sed expression>
    sed -e "$3" "$SANDBOX/good.yml" >"$SANDBOX/bad.yml"
    if cmp -s "$SANDBOX/good.yml" "$SANDBOX/bad.yml"; then
        fail "the mutation for '$1' changed nothing"
        return
    fi
    found="$(scan "$SANDBOX/bad.yml" --tier-logs)" || { fail "the scan itself failed on '$1'"; return; }
    if grep -qF "$2" <<<"$found"; then
        ok "the scan refuses $1"
    else
        fail "the scan missed $1: expected '$2', got:"$'\n'"${found:-<nothing>}"
    fi
}

refused "a tier job that keeps no logs" \
    "does not keep its logs" \
    '/keep the tier logs/,/if-no-files-found: warn/d'
refused "a tier job that uploads with direct actions/upload-artifact" \
    "uses a direct actions/upload-artifact" \
    's|antimatter-studios/rust-fs-core/.github/actions/upload-artifact@latest|actions/upload-artifact@v4|'
refused "a tier job whose upload runs only on success" \
    "does not keep its logs" \
    's/if: always()/if: success()/'
refused "a tier job whose upload does not name tmp/logs" \
    "does not keep its logs" \
    's|path: tmp/logs/|path: target/|'

# --- 2. The real workflows. -----------------------------------------------
shopt -s nullglob
workflows=("$REPO"/.github/workflows/*.yml "$REPO"/.github/workflows/*.yaml)
[[ ${#workflows[@]} -gt 0 ]] || fail "no workflows under .github/workflows"

for wf in "${workflows[@]}"; do
    rel="${wf#"$REPO"/}"
    if found="$(scan "$wf")" && [[ -z "$found" ]]; then
        ok "$rel has no direct actions/upload-artifact"
    else
        fail "$rel uses a direct actions/upload-artifact:"$'\n'"${found:-<nothing>}"
    fi
done

if found="$(scan "$REPO/.github/workflows/ci.yml" --tier-logs)" && [[ -z "$found" ]]; then
    ok "ci.yml keeps the logs of every job that runs a budgeted tier"
else
    fail "ci.yml drops tier logs:"$'\n'"${found:-<nothing>}"
fi

if (( fails > 0 )); then
    echo "FAIL  $fails check(s) failed" >&2
    exit 1
fi
echo "PASS  uploads go through rust-fs-core's action and tier logs are kept"
