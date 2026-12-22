#!/usr/bin/env bash
# ci.yml asks for one Mac, and that job runs all that the three Mac legs ran,
# each check whatever happened to the one before it.
#
#   bash tests/scripts/test-one-mac-job.sh [WORKFLOW]
#
# With no WORKFLOW it checks ci.yml, then breaks copies of it in one way at a
# time and requires each to be refused.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.." || exit 1
python3 - "${1:-.github/workflows/ci.yml}" <<'PY' || exit 1
import sys, yaml
jobs = (yaml.safe_load(open(sys.argv[1])) or {})["jobs"]
faults = []
macs = [n for n, j in jobs.items() if "macos" in str(j.get("runs-on")) + str(j.get("strategy") or "")]
if macs != ["macos"]:
    faults.append(f"the jobs that ask for a Mac are {macs}, not only macos")
job = jobs.get("macos") or {}
if job.get("continue-on-error") or any(s.get("continue-on-error") for s in job.get("steps") or []):
    faults.append("a failure is forgiven")
if str(job.get("strategy") or ""):
    faults.append("the Mac job has a matrix")
steps = {s.get("name"): s for s in job.get("steps") or []}
if (steps.get("ready to check") or {}).get("id") != "ready":
    faults.append("no step says the job is ready")
CHECKS = {
    "build": ["cargo build --locked --all-targets --features ffi"],
    "test": ["-- cargo test --locked --all-targets --features ffi", "test-floor.sh debug 258"],
    "clippy": ["cargo clippy --locked --all-targets --features ffi -- -D warnings"],
    "build blk-probe": ["cargo test --locked -p rust-blk-probe --all-targets --no-run"],
    "build blk-probe (release)": ["cargo test --locked --release -p rust-blk-probe --all-targets --no-run"],
    "test blk-probe (debug)": ["-- cargo test --locked -p rust-blk-probe --all-targets", "test-floor.sh blk-probe-debug 51"],
    "test blk-probe (release)": ["-- cargo test --locked --release -p rust-blk-probe --all-targets", "test-floor.sh blk-probe-release 51"],
    "clippy blk-probe": ["cargo clippy --locked -p rust-blk-probe --all-targets -- -D warnings"],
    "build the binary the tarball carries": ["cargo build --locked --release -p rust-blk-probe --bin blk_probe"],
    "package it, and check what was packaged": ["package.sh target/release/blk_probe", "darwin-arm64", "check-package.sh"],
}
for name, parts in CHECKS.items():
    step = steps.get(name) or {}
    for part in parts:
        if part not in str(step.get("run") or ""):
            faults.append(f"'{name}' does not run: {part}")
    # The tarball needs its binary, and nothing else needs another check.
    after = "binary" if name.startswith("package it") else "ready"
    if str(step.get("if")) != "${{ !cancelled() && steps.%s.outcome == 'success' }}" % after:
        faults.append(f"can be skipped: {name}")
if (steps.get("build the binary the tarball carries") or {}).get("id") != "binary":
    faults.append("no step says the binary was built")
if str(((steps.get("test") or {}).get("env") or {}).get("EXPECT_OVERFLOW_CHECKS")) != "1":
    faults.append("the test does not check that overflows trap")
if "macos" not in (jobs["ci-ok"].get("needs") or []):
    faults.append("ci-ok does not wait for the Mac job")
for f in faults:
    print("FAIL  " + f)
sys.exit(bool(faults))
PY
[ $# -eq 0 ] || exit 0

broken="$(mktemp)"
trap 'rm -f -- "$broken"' EXIT
tried=0 fails=0
while IFS='|' read -r what edit; do
    python3 - .github/workflows/ci.yml "$broken" "$edit" <<'PY' || { echo "FAIL  this changed nothing: $what"; fails=1; continue; }
import sys
text = open(sys.argv[1]).read()
at = text.index("\n  macos:\n") if not sys.argv[3].startswith("ALL ") else 0
old, new = sys.argv[3].removeprefix("ALL ").split(" => ")
new = new.strip("'")
tail = text[at:].replace(old, new, 1)
if tail == text[at:]: sys.exit(1)
open(sys.argv[2], "w").write(text[:at] + tail)
PY
    bash "${BASH_SOURCE[0]}" "$broken" >/dev/null 2>&1 && { echo "FAIL  accepted: $what"; fails=1; }
    tried=$((tried + 1))
done <<'BREAKS'
a second job asks for a Mac|ALL os: [ubuntu-latest, windows-latest] => os: [ubuntu-latest, macos-latest]
the tests are gone|-- cargo test --locked --all-targets --features ffi => -- true
the floor is gone|test-floor.sh debug 258 => test-floor.sh debug 0
the lint is gone|cargo clippy --locked --all-targets --features ffi => true
blk-probe's debug tests are gone|-- cargo test --locked -p rust-blk-probe => -- true
blk-probe's release tests are gone|-- cargo test --locked --release -p rust-blk-probe => -- true
blk-probe's lint is gone|cargo clippy --locked -p rust-blk-probe => true
the tarball is not built|cargo build --locked --release => true
the tarball is not checked|check-package.sh => true
a tarball is packed without its binary|steps.binary.outcome => steps.ready.outcome
a check stops after a failure|!cancelled() && steps.ready => success() && steps.ready
overflows are not checked|EXPECT_OVERFLOW_CHECKS: "1" => EXPECT_OVERFLOW_CHECKS: "0"
a failure is forgiven|id: ready => continue-on-error: true
ci-ok does not wait|blk-probe-package, macos] => blk-probe-package]
BREAKS
[ "$fails" -eq 0 ] || exit 1
echo "PASS  one Mac job runs every check ($tried ways to break it are caught)"
