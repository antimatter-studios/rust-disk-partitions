#!/usr/bin/env python3
"""Keep sibling pins on the newest released versions, and prove it.

The owner policy is that every pin names the latest released version, that
production release workflows resolve the newest versions at release time and
encode what they resolved into the release, and that a maintained script
keeps the checked-in pins current.  This is that script.

  --check              resolve the newest versions (or take --version /
                       --versions-file) and fail if any declaration or
                       lockfile names anything else
  --check-consistency  fail if declarations disagree with each other or with
                       a lockfile, without asking the network
  --update             rewrite every declaration to the resolved versions and
                       update the lockfiles with cargo
  --write-versions F   write the resolved versions as JSON
  --versions-file F    read versions recorded by an earlier run, so every job
                       of a release resolves the same versions exactly once
  --version NAME=VER   pin the expected version for a crate (repeatable;
                       overrides resolution, used by offline fixtures)
  --root DIR           repository root (defaults to the script's parent)
"""
import argparse
import json
import os
import re
import subprocess
import sys
import urllib.request
from pathlib import Path

CRATES = [
    "rust-fs-core",
    "rust-img-qcow2",
    "rust-img-vhd",
    "rust-img-vhdx",
    "rust-img-vmdk",
]
CORE = "rust-fs-core"
NAME_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+$")
MANIFESTS = ["Cargo.toml", "fuzz/Cargo.toml", "crates/blk-probe/Cargo.toml"]
WORKFLOWS = [
    ".github/workflows/ci.yml",
    ".github/workflows/fuzz.yml",
    ".github/workflows/release.yml",
    ".github/workflows/release-blk-probe.yml",
]
LOCKS = [
    ("Cargo.lock", "Cargo.toml"),
    ("fuzz/Cargo.lock", "fuzz/Cargo.toml"),
    ("crates/blk-probe/fuzz/Cargo.lock", "crates/blk-probe/fuzz/Cargo.toml"),
]


def fetch_json(url, token=None):
    headers = {"User-Agent": "rust-disk-partitions latest-pins"}
    if token:
        headers["Authorization"] = f"Bearer {token}"
    req = urllib.request.Request(url, headers=headers)
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.load(resp)


def newest_crate(name):
    data = fetch_json(f"https://crates.io/api/v1/crates/{name}")
    version = data["crate"]["max_stable_version"]
    if not version or not NAME_RE.match(version):
        raise SystemExit(f"{name}: crates.io returned no stable version ({version!r})")
    return version


def resolve_latest():
    token = os.environ.get("GITHUB_TOKEN")
    versions = {name: newest_crate(name) for name in CRATES}
    tags = fetch_json(
        "https://api.github.com/repos/antimatter-studios/rust-fs-core/tags?per_page=100",
        token,
    )
    stable = []
    for tag in tags:
        name = tag.get("name", "")
        if name.startswith("v") and NAME_RE.match(name[1:]):
            stable.append(name[1:])
    if not stable:
        raise SystemExit("rust-fs-core: no stable vX.Y.Z tag found on GitHub")
    newest_tag_version = max(stable, key=lambda v: tuple(map(int, v.split("."))))
    if newest_tag_version != versions[CORE]:
        raise SystemExit(
            f"{CORE}: crates.io latest is {versions[CORE]} but the newest GitHub tag is "
            f"v{newest_tag_version}; refusing to record a version the two disagree on"
        )
    return versions


def read_versions_file(path):
    data = json.loads(Path(path).read_text())
    out = {}
    for name in CRATES:
        entry = data.get(name)
        if isinstance(entry, dict):
            entry = entry.get("version")
        if not isinstance(entry, str) or not NAME_RE.match(entry):
            raise SystemExit(f"{path}: no valid version recorded for {name}")
        out[name] = entry
    return out


def declared_pins(root):
    """Every (file, kind, version) declaration of a tracked crate."""
    pins = []
    for rel in MANIFESTS:
        path = root / rel
        if not path.is_file():
            continue
        for lineno, line in enumerate(path.read_text().splitlines(), 1):
            stripped = line.strip()
            if not stripped or stripped.startswith("#"):
                continue
            for crate in CRATES:
                if not re.match(rf"^{re.escape(crate)}\s*=", stripped):
                    continue
                match = re.search(r'version\s*=\s*"([^"]+)"', line)
                if not match:
                    match = re.match(
                        rf'^\s*{re.escape(crate)}\s*=\s*"([^"]+)"', line
                    )
                if match:
                    pins.append((rel, crate, match.group(1), lineno))
                else:
                    pins.append((rel, crate, None, lineno))
    for rel in WORKFLOWS:
        path = root / rel
        if not path.is_file():
            continue
        for lineno, line in enumerate(path.read_text().splitlines(), 1):
            if line.lstrip().startswith("#"):
                continue
            if CORE not in line and "FS_CORE_REF" not in line:
                continue
            match = re.search(r"FS_CORE_REF:\s*v?([0-9]+\.[0-9]+\.[0-9]+)", line)
            if not match and CORE in line:
                match = re.search(r"--branch\s+v?([0-9]+\.[0-9]+\.[0-9]+)", line)
            if match:
                pins.append((rel, CORE, match.group(1), lineno))
    return pins


def lock_pins(root):
    """Every (lockfile path, crate, version) in existing Cargo.lock files."""
    pins = []
    for rel, _manifest in LOCKS:
        path = root / rel
        if not path.is_file():
            continue
        text = path.read_text()
        for crate in CRATES:
            pattern = re.compile(
                rf'name\s*=\s*"{re.escape(crate)}"\s*\nversion\s*=\s*"([^"]+)"'
            )
            for match in pattern.finditer(text):
                pins.append((rel, crate, match.group(1)))
    return pins


def consistency_problems(root):
    pins = declared_pins(root)
    problems = []
    for crate in CRATES:
        versions = [p for p in pins if p[1] == crate]
        if not versions:
            problems.append(f"{crate}: no declaration found in the repository")
            continue
        for rel, _crate, version, lineno in versions:
            if version is None:
                problems.append(f"{rel}:{lineno}: {crate} has no version string")
        found = {p[2] for p in versions if p[2]}
        if len(found) > 1:
            problems.append(
                f"{crate}: declarations disagree: "
                + ", ".join(f"{rel}:{ver}" for rel, _c, ver, _l in versions)
            )
        agreed = sorted(found)[0] if found else None
        for rel, _crate, version in lock_pins(root):
            if _crate != crate:
                continue
            if version != agreed:
                problems.append(
                    f"{rel}: {crate} is locked at {version} but declarations say {agreed}"
                )
    return problems


def check_against(root, expected):
    pins = declared_pins(root)
    problems = []
    for crate in CRATES:
        want = expected[crate]
        found = [p for p in pins if p[1] == crate]
        if not found:
            problems.append(f"{crate}: no declaration found in the repository")
        for rel, _crate, version, lineno in found:
            if version != want:
                problems.append(
                    f"{rel}:{lineno}: {crate} pin names {version}, latest released is {want}"
                )
    for rel, crate, version in lock_pins(root):
        want = expected[crate]
        if version != want:
            problems.append(
                f"{rel}: {crate} is locked at {version}, latest released is {want}"
            )
    return problems


def rewrite_declarations(root, expected):
    for rel in MANIFESTS:
        path = root / rel
        if not path.is_file():
            continue
        lines = path.read_text().splitlines(keepends=True)
        changed = []
        for line in lines:
            stripped = line.strip()
            if not stripped or stripped.startswith("#"):
                changed.append(line)
                continue
            updated = line
            for crate in CRATES:
                if not re.match(rf"^{re.escape(crate)}\s*=", stripped):
                    continue
                version = expected[crate]
                block = re.search(r'(\bversion\s*=\s*")([^"]+)(")', updated)
                if block:
                    updated = updated[: block.start(2)] + version + updated[block.end(2) :]
                else:
                    short = re.search(
                        rf'^(\s*{re.escape(crate)}\s*=\s*")([^"]+)(")',
                        updated,
                    )
                    if short:
                        updated = (
                            updated[: short.start(2)]
                            + version
                            + updated[short.end(2) :]
                        )
            changed.append(updated)
        path.write_text("".join(changed))
    for rel in WORKFLOWS:
        path = root / rel
        if not path.is_file():
            continue
        tag = f"v{expected[CORE]}"
        out = []
        for line in path.read_text().splitlines(keepends=True):
            updated = line
            if not updated.lstrip().startswith("#"):
                updated = re.sub(
                    r"(FS_CORE_REF:\s*)v[0-9]+\.[0-9]+\.[0-9]+",
                    rf"\g<1>{tag}",
                    updated,
                )
                if CORE in updated:
                    updated = re.sub(
                        r"(--branch\s+)v[0-9]+\.[0-9]+\.[0-9]+",
                        rf"\g<1>{tag}",
                        updated,
                    )
            out.append(updated)
        path.write_text("".join(out))


def update_locks(root, expected):
    for rel, manifest in LOCKS:
        lock = root / rel
        if not lock.is_file() or not (root / manifest).is_file():
            continue
        text = lock.read_text()
        for crate in CRATES:
            pattern = re.compile(
                rf'name\s*=\s*"{re.escape(crate)}"\s*\nversion\s*=\s*"([^"]+)"'
            )
            match = pattern.search(text)
            if not match or match.group(1) == expected[crate]:
                continue
            cmd = [
                "cargo",
                "update",
                "--manifest-path",
                str(root / manifest),
                "-p",
                crate,
                "--precise",
                expected[crate],
            ]
            print("+", " ".join(cmd), file=sys.stderr)
            subprocess.run(cmd, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", default=str(Path(__file__).resolve().parent.parent))
    parser.add_argument("--check", action="store_true")
    parser.add_argument("--check-consistency", action="store_true")
    parser.add_argument("--update", action="store_true")
    parser.add_argument("--write-versions")
    parser.add_argument("--versions-file")
    parser.add_argument("--version", action="append", default=[])
    args = parser.parse_args()

    root = Path(args.root).resolve()
    if args.check_consistency:
        problems = consistency_problems(root)
        if problems:
            print("\n".join(problems), file=sys.stderr)
            return 1
        print("pins agree across declarations and lockfiles")
        if not (args.check or args.update or args.write_versions):
            return 0

    if args.versions_file:
        expected = read_versions_file(args.versions_file)
    else:
        overrides = {}
        for item in args.version:
            if "=" not in item:
                raise SystemExit(f"--version expects NAME=VERSION, got {item!r}")
            name, version = item.split("=", 1)
            if name not in CRATES:
                raise SystemExit(f"--version names unknown crate {name!r}")
            if not NAME_RE.match(version):
                raise SystemExit(f"--version {name}: invalid version {version!r}")
            overrides[name] = version
        if len(overrides) == len(CRATES):
            expected = overrides
        else:
            expected = resolve_latest()
            expected.update(overrides)

    recorded = {
        name: {"version": expected[name], "tag": f"v{expected[name]}"}
        if name == CORE
        else {"version": expected[name]}
        for name in CRATES
    }
    if args.write_versions:
        Path(args.write_versions).write_text(json.dumps(recorded, indent=2) + "\n")

    if args.update:
        rewrite_declarations(root, expected)
        update_locks(root, expected)

    if args.check:
        problems = check_against(root, expected)
        if problems:
            print("\n".join(problems), file=sys.stderr)
            return 1
        print(
            "every pin names the latest released version: "
            + ", ".join(f"{name} {expected[name]}" for name in CRATES)
        )
    elif args.update:
        print(
            "updated pins: "
            + ", ".join(f"{name} {expected[name]}" for name in CRATES)
        )
    elif args.write_versions:
        print(f"wrote {args.write_versions}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
