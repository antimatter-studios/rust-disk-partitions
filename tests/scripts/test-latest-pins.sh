#!/usr/bin/env bash
# Pins name the newest released sibling versions, and a check mode fails when
# any one of them is stale.
#
# The script under test, scripts/latest-pins.py, resolves the newest stable
# rust-fs-core and image-reader releases at run time, rewrites every
# declaration and lockfile consistently, and records what it resolved. This
# guard drives it against a known fixture tree, so the check cannot go green
# because the network or crates.io changed under it.
#
# It also holds the two production release workflows to resolving at run time
# rather than trusting a stale checked-in pin, and to recording the versions
# they resolved in the release notes and attestation.
#
#   bash tests/scripts/test-latest-pins.sh
set -uo pipefail

REPO="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
SCRIPT="$REPO/scripts/latest-pins.py"

fails=0
ok()   { echo "ok    $*"; }
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

if [[ ! -f "$SCRIPT" ]]; then
    fail "scripts/latest-pins.py is missing"
    echo "FAIL  $fails check(s) failed" >&2
    exit 1
fi

SANDBOX="$(mktemp -d "${TMPDIR:-/tmp}/latest-pins.XXXXXX")"
trap 'rm -rf "$SANDBOX"' EXIT HUP INT TERM

# The resolved latest versions this guard pins the fixture's future to.
LATEST=(
    --version rust-fs-core=0.7.2
    --version rust-img-qcow2=0.9.0
    --version rust-img-vhd=0.9.1
    --version rust-img-vhdx=0.9.0
    --version rust-img-vmdk=0.8.0
)

fresh_fixture() {
    local dir="$1"
    rm -rf "$dir"
    mkdir -p "$dir/fuzz" "$dir/crates/blk-probe/fuzz" \
        "$dir/.github/workflows" "$dir/crates/blk-probe"
    cat >"$dir/Cargo.toml" <<'EOF'
[package]
name = "fixture"
[dependencies]
rust-fs-core = "0.7.2"
EOF
    cat >"$dir/fuzz/Cargo.toml" <<'EOF'
[dependencies]
rust-fs-core = { path = "../../rust-fs-core", version = "0.7.2" }
EOF
    cat >"$dir/crates/blk-probe/Cargo.toml" <<'EOF'
[dependencies]
rust-fs-core = { version = "0.7.2", features = ["cli"] }
rust-img-qcow2 = "0.9.0"
rust-img-vhd = "0.9.1"
rust-img-vhdx = "0.9.0"
rust-img-vmdk = "0.8.0"
EOF
    cat >"$dir/.github/workflows/ci.yml" <<'EOF'
jobs:
  a:
    steps:
      - run: git clone --depth 1 --branch v0.7.2 https://example.test/rust-fs-core.git ../rust-fs-core
EOF
    cat >"$dir/.github/workflows/fuzz.yml" <<'EOF'
jobs:
  a:
    steps:
      - run: git clone --depth 1 --branch v0.7.2 https://example.test/rust-fs-core.git ../rust-fs-core
EOF
    for wf in release.yml release-blk-probe.yml; do
        cat >"$dir/.github/workflows/$wf" <<'EOF'
env:
  FS_CORE_REF: v0.7.2
jobs:
  a:
    steps:
      - run: git clone --depth 1 --branch "$FS_CORE_REF" https://example.test/rust-fs-core.git ../rust-fs-core
EOF
    done
    make_lock "$dir/Cargo.lock" 0.7.2 0.9.0 0.9.1 0.9.0 0.8.0
    make_lock "$dir/fuzz/Cargo.lock" 0.7.2
    make_lock "$dir/crates/blk-probe/fuzz/Cargo.lock" 0.7.2 0.9.0 0.9.1 0.9.0 0.8.0
}

make_lock() {
    local path="$1"; shift
    cat >"$path" <<'EOF'
version = 3

[[package]]
name = "fixture"
version = "0.1.0"
EOF
    local names=(rust-fs-core rust-img-qcow2 rust-img-vhd rust-img-vhdx rust-img-vmdk)
    local i=0
    for v in "$@"; do
        printf '\n[[package]]\nname = "%s"\nversion = "%s"\n' "${names[$i]}" "$v" >>"$path"
        i=$((i + 1))
    done
}

# --- 1. The check mode passes a current tree and rejects every stale pin ---
fresh_fixture "$SANDBOX/good"
if python3 "$SCRIPT" --root "$SANDBOX/good" --check "${LATEST[@]}" >"$SANDBOX/out" 2>&1; then
    ok "the check mode passes when every pin names the latest release"
else
    fail "the check mode refused a current tree:"
    cat "$SANDBOX/out" >&2
fi

# A run with every version pinned never resolves over the network: the
# fixture's versions are the whole answer, so the check cannot drift with
# crates.io.
if env NO_PROXY= no_proxy= HTTP_PROXY=http://127.0.0.1:1 HTTPS_PROXY=http://127.0.0.1:1 \
    http_proxy=http://127.0.0.1:1 https_proxy=http://127.0.0.1:1 \
    python3 "$SCRIPT" --root "$SANDBOX/good" --check "${LATEST[@]}" >"$SANDBOX/out" 2>&1; then
    ok "a fully pinned check never resolves over the network"
else
    fail "a fully pinned check tried to resolve over the network:"
    cat "$SANDBOX/out" >&2
fi

fresh_fixture "$SANDBOX/stale-manifest"
sed -i 's/rust-fs-core = "0.7.2"/rust-fs-core = "0.5.1"/' "$SANDBOX/stale-manifest/Cargo.toml"
if python3 "$SCRIPT" --root "$SANDBOX/stale-manifest" --check "${LATEST[@]}" >"$SANDBOX/out" 2>&1; then
    fail "the check mode accepted a stale Cargo.toml pin"
elif grep -qF "Cargo.toml" "$SANDBOX/out" && grep -qF "0.5.1" "$SANDBOX/out"; then
    ok "the check mode names a stale manifest pin"
else
    fail "the check mode failed without naming the stale manifest pin:"
    cat "$SANDBOX/out" >&2
fi

fresh_fixture "$SANDBOX/stale-tag"
sed -i 's/FS_CORE_REF: v0.7.2/FS_CORE_REF: v0.5.1/' "$SANDBOX/stale-tag/.github/workflows/release.yml"
if python3 "$SCRIPT" --root "$SANDBOX/stale-tag" --check "${LATEST[@]}" >"$SANDBOX/out" 2>&1; then
    fail "the check mode accepted a stale workflow tag"
elif grep -qF "release.yml" "$SANDBOX/out"; then
    ok "the check mode names a stale workflow pin"
else
    fail "the check mode failed without naming the stale workflow pin:"
    cat "$SANDBOX/out" >&2
fi

fresh_fixture "$SANDBOX/stale-lock"
python3 - "$SANDBOX/stale-lock/Cargo.lock" <<'PY'
import sys
p = sys.argv[1]
s = open(p).read()
s = s.replace('name = "rust-fs-core"\nversion = "0.7.2"', 'name = "rust-fs-core"\nversion = "0.5.1"')
open(p, "w").write(s)
PY
if python3 "$SCRIPT" --root "$SANDBOX/stale-lock" --check "${LATEST[@]}" >"$SANDBOX/out" 2>&1; then
    fail "the check mode accepted a stale lockfile"
elif grep -qF "Cargo.lock" "$SANDBOX/out"; then
    ok "the check mode names a stale lockfile"
else
    fail "the check mode failed without naming the stale lockfile:"
    cat "$SANDBOX/out" >&2
fi

# --- 2. The update mode rewrites every declaration consistently ------------
fresh_fixture "$SANDBOX/update"
sed -i 's/"0.7.2"/"0.5.2"/g; s/v0.7.2/v0.5.2/g' "$SANDBOX/update/Cargo.toml" "$SANDBOX/update/fuzz/Cargo.toml" "$SANDBOX/update/crates/blk-probe/Cargo.toml" "$SANDBOX/update/.github/workflows/"*.yml
sed -i 's/rust-img-qcow2 = "0.9.0"/rust-img-qcow2 = "0.7.0"/; s/rust-img-vhd = "0.9.1"/rust-img-vhd = "0.7.0"/; s/rust-img-vhdx = "0.9.0"/rust-img-vhdx = "0.7.0"/; s/rust-img-vmdk = "0.8.0"/rust-img-vmdk = "0.6.0"/' "$SANDBOX/update/crates/blk-probe/Cargo.toml"
rm -f "$SANDBOX/update/Cargo.lock" "$SANDBOX/update/fuzz/Cargo.lock" \
    "$SANDBOX/update/crates/blk-probe/fuzz/Cargo.lock"
if python3 "$SCRIPT" --root "$SANDBOX/update" --update "${LATEST[@]}" >"$SANDBOX/out" 2>&1; then
    ok "the update mode rewrites the fixture"
else
    fail "the update mode failed:"
    cat "$SANDBOX/out" >&2
fi
if python3 "$SCRIPT" --root "$SANDBOX/update" --check "${LATEST[@]}" >"$SANDBOX/out" 2>&1; then
    ok "the rewritten tree passes the check mode"
else
    fail "the rewritten tree still fails the check mode:"
    cat "$SANDBOX/out" >&2
fi
if grep -qF 'rust-fs-core = "0.7.2"' "$SANDBOX/update/Cargo.toml" &&
   grep -qF 'version = "0.7.2"' "$SANDBOX/update/fuzz/Cargo.toml" &&
   grep -qF 'rust-img-vmdk = "0.8.0"' "$SANDBOX/update/crates/blk-probe/Cargo.toml" &&
   grep -qF 'FS_CORE_REF: v0.7.2' "$SANDBOX/update/.github/workflows/release.yml" &&
   grep -qF -- '--branch v0.7.2' "$SANDBOX/update/.github/workflows/ci.yml"; then
    ok "the update mode names the latest versions in every declaration"
else
    fail "the update mode left a declaration behind"
fi

# --- 3. The resolved versions can be recorded and replayed ------------------
if python3 "$SCRIPT" --root "$SANDBOX/good" --write-versions "$SANDBOX/versions.json" "${LATEST[@]}" >"$SANDBOX/out" 2>&1 &&
   python3 - "$SANDBOX/versions.json" <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
assert d["rust-fs-core"] == {"version": "0.7.2", "tag": "v0.7.2"}, d
assert d["rust-img-vhd"]["version"] == "0.9.1", d
assert d["rust-img-vmdk"]["version"] == "0.8.0", d
PY
then
    ok "the resolved versions are recorded as structured data"
else
    fail "the write-versions mode did not record the resolved versions:"
    cat "$SANDBOX/out" >&2
fi

if python3 "$SCRIPT" --root "$SANDBOX/good" --check --versions-file "$SANDBOX/versions.json" >"$SANDBOX/out" 2>&1; then
    ok "a recorded versions file replays without resolving again"
else
    fail "the recorded versions file did not pass the check mode:"
    cat "$SANDBOX/out" >&2
fi

# --- 4. This repository's declarations and lockfiles agree with each other --
if python3 "$SCRIPT" --root "$REPO" --check-consistency >"$SANDBOX/out" 2>&1; then
    ok "this repository's declarations and lockfiles agree"
else
    fail "this repository's declarations do not agree:"
    cat "$SANDBOX/out" >&2
fi

# --- 5. Release workflows resolve at run time and record the result ---------
python3 - "$REPO" <<'PY'
import sys, yaml

repo = sys.argv[1]
problems = []
for rel in (".github/workflows/release.yml", ".github/workflows/release-blk-probe.yml"):
    path = f"{repo}/{rel}"
    try:
        doc = yaml.safe_load(open(path)) or {}
    except Exception as e:
        problems.append(f"{rel}: not valid YAML: {e}")
        continue
    jobs = doc.get("jobs") or {}
    resolve_jobs = []
    for name, job in jobs.items():
        for step in job.get("steps") or []:
            run = str(step.get("run") or "")
            for line in run.splitlines():
                if "scripts/latest-pins.py" in line:
                    if "--version " not in line and "--versions-file" not in line and "--check" not in line:
                        resolve_jobs.append(name)
    if not resolve_jobs:
        problems.append(f"{rel}: no job resolves the latest sibling versions at run time")
    text = open(path).read()
    for what in ("--versions-file", "resolved-versions.json"):
        if what not in text:
            problems.append(f"{rel}: does not carry the resolved versions ({what}) between jobs")
    if "latest-pins.py" not in text:
        problems.append(f"{rel}: does not apply the resolved pins")
    # The publish job must record the versions in both notes and attestation.
    pub_steps = []
    for name, job in jobs.items():
        if any("attest-build-provenance" in str(s.get("uses") or "") for s in job.get("steps") or []):
            pub_steps = job.get("steps") or []
    if not pub_steps:
        problems.append(f"{rel}: no attesting job")
    else:
        subject = "\n".join(
            str((s.get("with") or {}).get("subject-path", "")) for s in pub_steps
        )
        notes = "\n".join(str(s.get("run") or "") for s in pub_steps)
        if "resolved-versions.json" not in subject:
            problems.append(f"{rel}: the attestation does not cover the resolved versions")
        if "resolved-versions.json" not in notes:
            problems.append(f"{rel}: the release notes do not record the resolved versions")
        upload = "\n".join(
            str(s.get("run") or "") for s in pub_steps
            if "gh release upload" in str(s.get("run") or "")
        )
        if "resolved-versions.json" not in upload:
            problems.append(f"{rel}: the release does not attach the resolved versions")

for p in problems:
    print(p)
sys.exit(bool(problems))
PY
status=$?
if [[ $status -eq 0 ]]; then
    ok "both release workflows resolve newest at runtime and record it"
else
    fail "a release workflow does not resolve newest at runtime and record it"
fi

if (( fails > 0 )); then
    echo "FAIL  $fails check(s) failed" >&2
    exit 1
fi
echo "PASS  latest pins are checked at run time and recorded"
