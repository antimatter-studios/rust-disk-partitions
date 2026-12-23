#!/usr/bin/env bash
# A newer push to a pull request cancels its older CI run, and no other run is
# ever cancelled or replaced.
#
#   bash tests/scripts/test-superseded-runs.sh
#
# TWO KINDS OF RUN MUST SURVIVE A LATER ONE. The run of a pull request titled
# "red:" is the evidence that its test fails, so the push that adds the fix
# must not stop it. A run that is not a pull request's -- a push, the merge
# queue, the schedule, a manual run -- answers for something of its own.
#
# SURVIVING TAKES A GROUP OF ITS OWN. GitHub keeps one waiting run per group
# and replaces it with the next, even with cancel-in-progress off, so a run
# that shares a group is not safe.
#
# ci.yml's expressions are evaluated rather than compared, so a reworded one
# is judged by what it does. Settings known to be right and wrong go through
# the same judgement first, so it is itself shown to work.
set -uo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/../.." || exit 1
python3 - .github/workflows/ci.yml <<'PY'
import re, sys, yaml

def text(v):
    return "" if v is None else str(v).lower() if isinstance(v, bool) else str(v)

def evaluate(expr, github):
    def lookup(path):
        v = github
        for key in path.split("."):
            v = v.get(key) if isinstance(v, dict) else None
        return v
    expr = expr.replace("&&", " and ").replace("||", " or ")
    expr = re.sub(r"!(?!=)", " not ", expr)
    expr = re.sub(r"\bgithub\.([A-Za-z_.]+)", r"_g('\1')", expr)
    return eval(expr.strip(), {"__builtins__": {}, "_g": lookup, "true": True, "false": False,
        "startsWith": lambda s, p: text(s).lower().startswith(text(p).lower()),
        "format": lambda t, *a: re.sub(r"\{(\d+)\}", lambda m: text(a[int(m[1])]), t)})

def fill(setting, github):
    return re.sub(r"\$\{\{(.*?)\}\}", lambda m: text(evaluate(m[1], github)), text(setting))

RUN_IDS = iter(range(1000, 10**9))

def run(event, sha="a", pr=None, title="fix: the bound is checked", ref="refs/heads/main"):
    github = {"workflow": "CI", "event_name": event, "run_id": next(RUN_IDS), "sha": sha,
              "ref": ref, "ref_name": ref.split("/", 2)[2], "head_ref": "", "event": {}}
    if pr:
        # github.sha is the merge commit there, not the head.
        github.update(sha="merge-" + sha, ref=f"refs/pull/{pr}/merge",
                      ref_name=f"{pr}/merge", head_ref=f"fix/{pr}")
        github["event"] = {"pull_request": {"number": pr, "title": title, "head": {"sha": sha}}}
    return github

PR = "pull_request"
RED = "red: the bound is checked"
NOT_CANCELLED = "a push does not cancel the pull request's superseded run"
OTHER_PR = "one pull request's run can stop another's"
RED_LOST = "a red: pull request's run can be cancelled or replaced"
def lost(event): return f"a {event} run can be cancelled or replaced"

def judge(group, cancel):
    """What a workflow with these two settings gets wrong."""
    def same_group(old, new):
        # Group names are case-insensitive.
        return fill(group, old).lower() == fill(group, new).lower()
    faults = []
    old, new = run(PR, "a", 7), run(PR, "b", 7)
    if not same_group(old, new) or fill(cancel, new) != "true":
        faults.append(NOT_CANCELLED)
    if same_group(old, run(PR, "c", 8)):
        faults.append(OTHER_PR)
    # The fix may be pushed before or after the title loses its "red:".
    if any(same_group(run(PR, "a", 7, RED), run(PR, "b", 7, title)) for title in (RED, "fix: it")):
        faults.append(RED_LOST)
    for event in ("push", "merge_group", "schedule", "workflow_dispatch"):
        # The same commit twice is still two runs, and so is a later commit.
        if any(same_group(run(event), later) for later in (run(event), run(event, "b"), new)):
            faults.append(lost(event))
    # release-blk-probe.yml calls ci.yml, which then sees the tag's push.
    tag = "refs/tags/blk-probe-v1.0.0"
    if same_group(run("push", ref=tag), run("push", ref=tag)):
        faults.append(lost("tag"))
    return faults

ONLY_PRS = "${{ github.event_name == 'pull_request' && !startsWith(github.event.pull_request.title, 'red:') }}"
BY_RUN = "ci-${{ github.event_name == 'pull_request' && github.ref || github.run_id }}"
RED_APART = "${{ startsWith(github.event.pull_request.title, 'red:') && format('-red-{0}', github.event.pull_request.head.sha) || '' }}"
REST = [lost(e) for e in ("push", "merge_group", "schedule", "workflow_dispatch", "tag")]
KNOWN = [
    ("a right one", BY_RUN + RED_APART, ONLY_PRS, []),
    ("nothing is cancelled", BY_RUN + RED_APART, False, [NOT_CANCELLED]),
    ("only red: runs cancel", BY_RUN + RED_APART, ONLY_PRS.replace("!", ""), [NOT_CANCELLED]),
    ("one group for everything", "ci", ONLY_PRS, [OTHER_PR, RED_LOST] + REST),
    ("a group per run", "ci-${{ github.run_id }}", True, [NOT_CANCELLED]),
    ("a group per ref", "ci-${{ github.ref }}" + RED_APART, ONLY_PRS,
     [lost(e) for e in ("push", "schedule", "workflow_dispatch", "merge_group", "tag")]),
    ("a group per commit off pull requests",
     "ci-${{ github.event.pull_request.number || github.sha }}" + RED_APART, ONLY_PRS, REST),
    ("red: runs share the pull request's group", BY_RUN, ONLY_PRS, [RED_LOST]),
    ("red: runs share one group", BY_RUN + "${{ startsWith(github.event.pull_request.title, 'red:') && '-red' || '' }}",
     ONLY_PRS, [RED_LOST]),
]
wrong = 0
for name, group, cancel, expected in KNOWN:
    found = judge(group, cancel)
    if sorted(found) != sorted(expected):
        wrong += 1
        print(f"FAIL  this guard misjudges '{name}': expected {expected}, found {found}")
if wrong:
    sys.exit(1)

setting = yaml.safe_load(open(sys.argv[1])).get("concurrency")
if not isinstance(setting, dict) or not {"group", "cancel-in-progress"} <= set(setting):
    sys.exit("FAIL  ci.yml has no concurrency group with cancel-in-progress, "
             "so a push never cancels the run it supersedes")
faults = judge(setting["group"], setting["cancel-in-progress"])
for fault in faults:
    print("FAIL  ci.yml: " + fault)
if faults:
    sys.exit(1)
print(f"PASS  only a pull request's superseded run is cancelled ({len(KNOWN) - 1} ways to break it are caught)")
PY
