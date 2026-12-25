#!/usr/bin/env python3
"""Stand-ins for the Linux storage tools used by the oracle builders."""

import fcntl
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import time
import uuid


STUBS = (
    "blockdev", "cat", "dd", "dmsetup", "losetup", "lvchange", "lvcreate",
    "lvextend", "lvs", "mdadm", "modprobe", "pvcreate", "sfdisk", "sync",
    "truncate", "udevadm", "vgcfgbackup", "vgchange", "vgcreate",
)
SUPPORT = ("bash", "basename", "chmod", "dirname", "grep", "mkdir",
           "mktemp", "rm", "rmdir", "stat", "tr", "uname")


def stand_in(tool, args):
    root = Path(os.environ["MOCK_KERNEL"])
    owner = os.environ["MOCK_OWNER"]
    barrier = os.environ["MOCK_BARRIER"]
    fault = os.environ["MOCK_FAULT"]

    def event(*data):
        with (root / "events").open("a") as log:
            log.write(json.dumps([owner, *data]) + "\n")

    def create(kind, name, who=owner):
        handle = root / kind / Path(name).name
        try:
            handle.mkdir()
        except FileExistsError:
            event("collision", kind, name)
            return False
        (handle / "owner").write_text(who)
        event("create", kind, name)
        return True

    def forget(kind, name):
        handle = root / kind / Path(name).name
        who = (handle / "owner").read_text() if (handle / "owner").exists() else None
        if who != owner:
            event("foreign-cleanup", kind, name)
            return 9
        shutil.rmtree(handle)
        event("cleanup", kind, name)
        return 0

    def build(kind, name):
        if kind == "md" and fault == "md-create":
            # A different tool claims the free device just before mdadm.
            assert create(kind, name, "external")
            return 9
        made = create(kind, name)
        if barrier == kind:
            arrival = root / f"arrived-{owner}"
            if not arrival.exists():
                arrival.touch()
                deadline = time.monotonic() + 30
                while len(list(root.glob("arrived-*"))) != 2:
                    if time.monotonic() >= deadline:
                        raise RuntimeError(f"{owner} timed out waiting for the other builder")
                    time.sleep(0.01)
        return 0 if made else 9

    def require_owned(kind, name):
        handle = root / kind / Path(name).name
        assert (handle / "owner").read_text() == owner, f"{owner} does not own {name}"

    def require_vg(path):
        vg = path.split("/", 1)[0]
        require_owned("vg", vg)
        devices = args[args.index("--devices") + 1]
        assert devices == (root / "vg" / vg / "pvs").read_text(), (tool, args)

    if tool == "mdadm":
        if args[0] == "--create":
            return build("md", args[1])
        if args[0] == "--stop":
            return forget("md", args[1])
        assert args[0] in ("--examine", "--wait"), args
    elif tool == "losetup":
        if args[0] == "-d":
            return forget("loop", args[1])
        assert args[0] == "--find", args
        name = f"/dev/loop-{uuid.uuid4().hex}"
        assert create("loop", name)
        print(name)
    elif tool == "vgcreate":
        name, *devices = args[args.index("-s") + 2:]
        status = build("vg", name)
        if status == 0:
            scope = ",".join(devices)
            assert scope == args[args.index("--devices") + 1], args
            (root / "vg" / name / "pvs").write_text(scope)
        return status
    elif tool == "vgchange":
        assert "-an" in args, args
        require_vg(args[-1])
        return forget("vg", args[-1])
    elif tool == "lvcreate":
        volume = args[args.index("-T") + 1] if "-T" in args else args[-1]
        require_vg(volume)
        if fault == "lv-create" and "-n" in args and args[args.index("-n") + 1] == "lv":
            return 9
    elif tool in ("lvchange", "lvextend", "lvs"):
        require_vg(args[-1])
        if tool == "lvs":
            print("100.00")
    elif tool == "dmsetup":
        assert args == ["table"], args
        for vg in (root / "vg").iterdir():
            if (vg / "owner").exists():
                print(vg.name.replace("-", "--") + "-data: 0 1 linear 0:0 0")
    elif tool == "vgcfgbackup":
        require_vg(args[-1])
        Path(args[args.index("-f") + 1]).write_text(f"{args[-1]} {{\n}}\n")
    elif tool == "blockdev":
        if args[0] == "--getsize64":
            print("1048576")
        else:
            assert args[0] == "--flushbufs", args
    elif tool == "truncate":
        assert args[0] == "-s", args
        Path(args[-1]).touch()
    elif tool == "cat":
        # oracle_read_all reads a device into a file, as long as blockdev says it is.
        assert len(args) == 1 and args[0].startswith("/dev/"), args
        os.ftruncate(1, 1048576)
    elif tool == "dd":
        out = next(arg[3:] for arg in args if arg.startswith("of="))
        if not out.startswith("/dev/"):
            Path(out).touch()
    elif tool == "flock":
        # macOS development machines may lack util-linux; simulate only its
        # non-blocking file-descriptor operation, with genuine kernel locks.
        assert args[0] == "-n", args
        try:
            fcntl.flock(int(args[1]), fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            return 1
    assert tool in (*STUBS, "flock"), tool
    return 0


def exercise(work, bindir, repo, kinds, fault=""):
    kind = "/".join(kinds)
    kernel = work / "kernel"
    for namespace in ("md", "vg", "loop"):
        (kernel / namespace).mkdir(parents=True)
    for namespace, name in (("md", "md127"), ("vg", "foreign-vg"), ("loop", "loop-foreign")):
        handle = kernel / namespace / name
        handle.mkdir()
        (handle / "owner").write_text("external")
    env = dict(os.environ, PATH=str(bindir), MOCK_KERNEL=str(kernel),
               MOCK_BARRIER="" if fault else "md" if "md" in kinds else "vg", MOCK_FAULT=fault,
               ORACLE_MD_SYSFS=str(kernel / "md"), ORACLE_MD_LOCK_DIR=str(work / "locks"))
    children = []
    try:
        for index, builder in enumerate(kinds):
            out = work / f"out-{index}"
            log = (work / f"builder-{index}.log").open("w+")
            child = subprocess.Popen(
                ["bash", repo / f"scripts/make-{builder}-oracle.sh", out],
                env=dict(env, MOCK_OWNER=str(index)),
                stdout=log, stderr=subprocess.STDOUT,
            )
            children.append((child, log, out))
        statuses = [child.wait(timeout=120) for child, _, _ in children]
        events = [json.loads(line) for line in (kernel / "events").read_text().splitlines()]
        collisions = [event for event in events if event[1] == "collision"]
        assert not collisions, f"{kind} oracle kernel-name collisions: {collisions}"
        foreign = [event for event in events if event[1] == "foreign-cleanup"]
        assert not foreign, f"{kind} cleanup touched a foreign resource: {foreign}"
        if fault:
            assert statuses[0] != 0, f"{kind} ignored injected failure {fault}"
        else:
            assert statuses == [0, 0], f"{kind} builders exited {statuses}"
        leaked = [str(file.parent) for file in kernel.glob("*/*/owner")
                  if file.read_text() != "external"]
        assert not leaked, f"{kind} leaked devices: {leaked}"
        assert (kernel / "md/md127/owner").read_text() == "external"
        if not fault:
            by_owner = [{(kind, name) for owner, action, kind, name in events
                         if owner == str(index) and action == "create"}
                        for index in range(2)]
            assert by_owner[0] and by_owner[1] and by_owner[0].isdisjoint(by_owner[1])
            for builder, (_, _, out) in zip(kinds, children):
                if builder == "md":
                    assert len(list(out.glob("*/case"))) == 40
                else:
                    assert {case.name for case in out.iterdir()} == {
                        "linear", "striped", "synology", "shr", "two-mdas", "raid", "thin",
                        "mixed",
                    }
                    expected = {name for _, action, namespace, name in events
                                if action == "create" and namespace == "vg"}
                    names = {path.read_text().strip() for path in out.glob("*/vg-name")}
                    assert len(names) == 8 and names <= expected
                    for case in ("raid", "thin"):
                        vg = (out / case / "vg-name").read_text().strip()
                        table = (out / case / "dm.table").read_text().splitlines()
                        prefix = vg.replace("-", "--") + "-"
                        assert table and all(line.startswith(prefix) for line in table)
    except (AssertionError, OSError, subprocess.TimeoutExpired):
        for _, log, _ in children:
            log.seek(0)
            print(log.read(), file=sys.stderr, end="")
        raise
    finally:
        for child, log, _ in children:
            if child.poll() is None:
                child.kill()
                child.wait()
            log.close()


def main():
    repo = Path(__file__).resolve().parents[2]
    with tempfile.TemporaryDirectory(prefix="oracle-builder-names-") as directory:
        root = Path(directory)
        bindir = root / "bin"
        bindir.mkdir()
        for tool in SUPPORT:
            path = shutil.which(tool)
            assert path, f"the oracle builder test needs {tool}"
            (bindir / tool).symlink_to(path)
        # oracle_write_random feeds python3 a program that writes to a device, and the
        # devices are not there. Anything else is the real interpreter, by its own
        # path: the stand-ins start it through this one.
        python = bindir / "python3"
        python.write_text(
            "#!/bin/bash\n"
            'if [ "${1:-}" = - ] && [ $# -eq 4 ] && [[ "$2" == /dev/* ]]; then exit 0; fi\n'
            f'exec "{sys.executable}" "$@"\n'
        )
        python.chmod(0o755)
        for tool in STUBS:
            (bindir / tool).symlink_to(Path(__file__).resolve())
        (bindir / "flock").symlink_to(shutil.which("flock") or Path(__file__).resolve())
        failures = []
        for label, kinds, fault in (
            ("md-pair", ("md", "md"), ""), ("lvm-pair", ("lvm", "lvm"), ""),
            ("mixed-pair", ("md", "lvm"), ""),
            ("md-error", ("md",), "md-create"), ("lvm-error", ("lvm",), "lv-create"),
        ):
            try:
                exercise(root / label, bindir, repo, kinds, fault)
            except AssertionError as error:
                failures.append(f"{label}: {error}")
        if failures:
            sys.exit("\n".join(failures))
    print("oracle builder names: concurrent md and LVM builds, and isolated failure cleanup passed")


if __name__ == "__main__":
    command = Path(sys.argv[0]).name
    sys.exit(stand_in(command, sys.argv[1:]) if command in (*STUBS, "flock") else main())
