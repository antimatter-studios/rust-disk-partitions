#!/usr/bin/env bash
# Build LVM2 volume groups with the kernel, including one stacked on md
# the way a Synology volume is, and record what the kernel reads back,
# for tests/oracle_lvm.rs to compare against.
#
#   linear/    one PV, two LVs; `a` is extended after `b`, so it has two
#              segments that are not adjacent on the PV
#   striped/   three PVs, one LV striped across them at 64 KiB
#   synology/  three GPT disks: partition 1 of each is an md RAID1 with
#              0.90 metadata (the system volume), partition 2 an md RAID5
#              with 1.2 metadata, which is an LVM PV holding the vg1000 case
#   shr/       four GPT disks of two sizes, the way Synology's SHR builds
#              them: an md RAID5 over a partition of every disk, an md
#              RAID1 over the extra partition of the two larger disks, and
#              one vgshr group over both arrays with an LV spanning them
#   two-mdas/  two PVs made with `--pvmetadatacopies 2`, so each keeps a
#              second copy of the metadata at its end; one LV across both
#   raid/      five PVs holding LVs whose segments are dm-raid and
#              dm-mirror rather than striped: r1 (raid1, two images), r5
#              (raid5, two data stripes), r6 (raid6, three data stripes),
#              r10 (raid10, two stripes of two near copies) and m1
#              (mirror, two images, core log)
#   thin/      two PVs holding a thin pool (64 KiB blocks) and t, a thin
#              volume written in places and left with holes, and snap, a
#              thin snapshot of t taken before t was written again
#   mixed/     two MBR disks, each with a plain partition, a member of an
#              md RAID1 (metadata 1.0) and an LVM PV, beside one another;
#              the LV `span` runs from one disk's PV onto the other's
#
# Each case holds the member images (`pv-<n>.img` or `disk-<n>.img`),
# and `<name>.bin` for each volume: every byte the kernel's device returned
# after random data was written through it. `vg-name` records the name
# passed to LVM so the fixture can be checked after its devices are detached.
#
# NEEDS ROOT, THE md DRIVER AND DEVICE-MAPPER. CI runs it under sudo in
# the `oracle (external tools)` job; nothing here skips.
#
# Usage: sudo scripts/make-lvm-oracle.sh OUT
set -euo pipefail

# shellcheck source=scripts/oracle-io.sh
source "$(dirname "${BASH_SOURCE[0]}")/oracle-io.sh"

out="${1:?usage: make-lvm-oracle.sh OUT}"
for t in mdadm pvcreate sfdisk; do
    command -v "$t" >/dev/null || { echo "$t not found (apt-get install mdadm lvm2 fdisk); this script does not skip" >&2; exit 1; }
done
# Named here so a missing one says which, rather than surfacing as a
# create error further down.
modprobe -a raid1 raid456 raid10 dm_mod dm_raid dm_mirror dm_thin_pool || { echo "cannot load raid1, raid456, raid10, dm_mod, dm_raid, dm_mirror or dm_thin_pool; this script does not skip" >&2; exit 1; }

# shellcheck source=scripts/oracle-md-device.sh
source "$(dirname "${BASH_SOURCE[0]}")/oracle-md-device.sh"
oracle_reserve_md
md1=$reserved_md
oracle_reserve_md
md2=$reserved_md
oracle_reserve_md
md3=$reserved_md
oracle_reserve_md
md4=$reserved_md
vg_reservation="$(mktemp -d "$oracle_md_lock_dir/vg-XXXXXXXXXXXX")"
vg_suffix=${vg_reservation##*/vg-}

loops=()
active_vg=""
mds=()
cleanup() {
    [ -n "$active_vg" ] && vgchange "${LVM[@]}" -an "$active_vg" >/dev/null 2>&1 || true
    for m in "${mds[@]}"; do mdadm --stop "$m" >/dev/null 2>&1 || true; done
    for l in "${loops[@]}"; do losetup -d "$l" 2>/dev/null || true; done
    rmdir "$vg_reservation"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

rm -rf "$out"
mkdir -p "$out"

attach() {
    attached_loop="$(losetup --find --show --partscan "$1")"
    loops+=("$attached_loop")
}

# Restrict every LVM command, including deactivation, to this case's own PVs.
use_devices() {
    local IFS=,
    LVM=(--devices "$*")
}

start_vg() {
    local base="$1" extent="$2"
    shift 2
    vg="$base-$vg_suffix"
    vgcreate "${LVM[@]}" -q -s "$extent" "$vg" "$@"
    active_vg=$vg
    printf '%s\n' "$vg" >"$d/vg-name"
}

stop_mds() {
    local m
    for m in "${mds[@]}"; do
        mdadm --stop "$m" >/dev/null
        mds=("${mds[@]:1}")
    done
}

# fill DEVICE NAME DIR: random data through DEVICE, then every byte of it.
fill() {
    local dev="$1" bytes
    bytes="$(blockdev --getsize64 "$dev")"
    oracle_write_random "$dev" 0 "$bytes"
    sync
    oracle_read_all "$dev" "$3/$2.bin"
    echo "lvm oracle: $(basename "$3")/$2 ($bytes bytes)"
}

finish() {
    vgchange "${LVM[@]}" -an "$active_vg" >/dev/null
    active_vg=""
}

# --- linear: two segments of one LV, out of order on the PV ------------
d="$out/linear"
mkdir -p "$d"
truncate -s 32M "$d/pv-0.img"
attach "$d/pv-0.img"
p0=$attached_loop
use_devices "$p0"
pvcreate "${LVM[@]}" -q "$p0"
start_vg oracle-linear 1M "$p0"
lvcreate "${LVM[@]}" -q -y -L 4M -n a "$vg"
lvcreate "${LVM[@]}" -q -y -L 8M -n b "$vg"
lvextend "${LVM[@]}" -q -L +4M "$vg/a"
fill "/dev/$vg/a" a "$d"
fill "/dev/$vg/b" b "$d"
finish

# --- striped: three PVs, 64 KiB stripes ---------------------------------
d="$out/striped"
mkdir -p "$d"
pvs=()
for n in 0 1 2; do
    truncate -s 24M "$d/pv-$n.img"
    attach "$d/pv-$n.img"
    pvs+=("$attached_loop")
done
use_devices "${pvs[@]}"
pvcreate "${LVM[@]}" -q "${pvs[@]}"
start_vg oracle-striped 1M "${pvs[@]}"
lvcreate "${LVM[@]}" -q -y -i 3 -I 64k -L 30M -n s "$vg"
fill "/dev/$vg/s" s "$d"
finish

# --- synology: GPT disks, md RAID1 system + md RAID5 data + LVM --------
d="$out/synology"
mkdir -p "$d"
parts1=()
parts2=()
for n in 0 1 2; do
    truncate -s 64M "$d/disk-$n.img"
    printf 'label: gpt\nsize=16MiB, type=A19D880F-05FC-4D3B-A006-743F0F84911E\ntype=A19D880F-05FC-4D3B-A006-743F0F84911E\n' \
        | sfdisk -q "$d/disk-$n.img"
    attach "$d/disk-$n.img"
    l=$attached_loop
    parts1+=("${l}p1")
    parts2+=("${l}p2")
done
udevadm settle || true
mdadm --create "$md1" --run --level=1 --raid-devices=3 --metadata=0.90 "${parts1[@]}" </dev/null
mds+=("$md1")
mdadm --create "$md2" --run --level=5 --raid-devices=3 --metadata=1.2 --chunk=64 "${parts2[@]}" </dev/null
mds+=("$md2")
mdadm --wait "$md1" "$md2" >/dev/null 2>&1 || true
fill "$md1" system "$d"
use_devices "$md2"
pvcreate "${LVM[@]}" -q "$md2"
start_vg vg1000 4M "$md2"
lvcreate "${LVM[@]}" -q -y -l 100%FREE -n lv "$vg"
fill "/dev/$vg/lv" lv "$d"
mdadm --wait "$md2" >/dev/null 2>&1 || true
finish
stop_mds

# --- shr: one VG over two md arrays, from disks of two sizes -----------
d="$out/shr"
mkdir -p "$d"
raid5=()
raid1=()
for n in 0 1 2 3; do
    if [ "$n" -lt 2 ]; then
        truncate -s 48M "$d/disk-$n.img"
        printf 'label: gpt\nsize=40MiB, type=A19D880F-05FC-4D3B-A006-743F0F84911E\n' \
            | sfdisk -q "$d/disk-$n.img"
    else
        truncate -s 80M "$d/disk-$n.img"
        printf 'label: gpt\nsize=40MiB, type=A19D880F-05FC-4D3B-A006-743F0F84911E\nsize=32MiB, type=A19D880F-05FC-4D3B-A006-743F0F84911E\n' \
            | sfdisk -q "$d/disk-$n.img"
    fi
    attach "$d/disk-$n.img"
    l=$attached_loop
    raid5+=("${l}p1")
    [ "$n" -lt 2 ] || raid1+=("${l}p2")
done
udevadm settle || true
mdadm --create "$md3" --run --level=5 --raid-devices=4 --metadata=1.2 --chunk=64 "${raid5[@]}" </dev/null
mds+=("$md3")
mdadm --create "$md4" --run --level=1 --raid-devices=2 --metadata=1.2 "${raid1[@]}" </dev/null
mds+=("$md4")
mdadm --wait "$md3" "$md4" >/dev/null 2>&1 || true
use_devices "$md3" "$md4"
pvcreate "${LVM[@]}" -q "$md3" "$md4"
start_vg vgshr 4M "$md3" "$md4"
lvcreate "${LVM[@]}" -q -y -l 100%FREE -n lv "$vg"
fill "/dev/$vg/lv" lv "$d"
mdadm --wait "$md3" "$md4" >/dev/null 2>&1 || true
finish
stop_mds

# --- two-mdas: a second metadata copy at the end of each PV -------------
d="$out/two-mdas"
mkdir -p "$d"
pvs=()
for n in 0 1; do
    truncate -s 24M "$d/pv-$n.img"
    attach "$d/pv-$n.img"
    pvs+=("$attached_loop")
done
use_devices "${pvs[@]}"
pvcreate "${LVM[@]}" -q --pvmetadatacopies 2 "${pvs[@]}"
start_vg oracle-two-mdas 1M "${pvs[@]}"
lvcreate "${LVM[@]}" -q -y -l 100%FREE -n m "$vg"
fill "/dev/$vg/m" m "$d"
finish

# --- raid: dm-raid and dm-mirror segments --------------------------------
d="$out/raid"
mkdir -p "$d"
pvs=()
for n in 0 1 2 3 4; do
    truncate -s 32M "$d/pv-$n.img"
    attach "$d/pv-$n.img"
    pvs+=("$attached_loop")
done
use_devices "${pvs[@]}"
pvcreate "${LVM[@]}" -q "${pvs[@]}"
start_vg oracle-raid 1M "${pvs[@]}"
lvcreate "${LVM[@]}" -q -y --type raid1 -m 1 -L 8M -n r1 "$vg"
lvcreate "${LVM[@]}" -q -y --type raid5 -i 2 -L 8M -n r5 "$vg"
lvcreate "${LVM[@]}" -q -y --type raid6 -i 3 -L 12M -n r6 "$vg"
lvcreate "${LVM[@]}" -q -y --type raid10 -i 2 -m 1 -L 8M -n r10 "$vg"
lvcreate "${LVM[@]}" -q -y --type mirror -m 1 --mirrorlog core -L 8M -n m1 "$vg"
# synced LV: wait until the kernel reports every copy and parity in step,
# so what is read back is what the kernel keeps on every member.
synced() {
    local lv="$1" i pct
    for ((i = 0; i < 120; i++)); do
        pct="$(lvs "${LVM[@]}" --noheadings -o sync_percent "$vg/$lv" | tr -d ' ')"
        [ "$pct" = "100.00" ] && return 0
        sleep 1
    done
    echo "$vg/$lv did not finish syncing ($pct%); this script does not skip" >&2
    exit 1
}
for lv in r1 r5 r6 r10 m1; do
    synced "$lv"
    fill "/dev/$vg/$lv" "$lv" "$d"
    synced "$lv"
done
# What the kernel was told: the metadata lvm2 wrote, and each device-mapper
# table, whose dm-raid lines carry the level, layout, chunk and data offset.
vgcfgbackup "${LVM[@]}" -q -f "$d/vg.txt" "$vg"
dmsetup table | grep "^${vg//-/--}-" > "$d/dm.table"
finish

# --- thin: a thin pool, a thin volume with holes, and a snapshot of it ---
# Only some 64 KiB blocks of t are ever written, so the rest are holes
# the kernel reads as zeros. snap is taken part way, then t is written
# again: snap keeps the blocks they shared before, t gets new ones.
d="$out/thin"
mkdir -p "$d"
pvs=()
for n in 0 1; do
    truncate -s 32M "$d/pv-$n.img"
    attach "$d/pv-$n.img"
    pvs+=("$attached_loop")
done
use_devices "${pvs[@]}"
pvcreate "${LVM[@]}" -q "${pvs[@]}"
start_vg oracle-thin 1M "${pvs[@]}"
lvcreate "${LVM[@]}" -q -y --type thin-pool --chunksize 64k -L 16M -n pool "$vg"
lvcreate "${LVM[@]}" -q -y -V 24M -T "$vg/pool" -n t
put() {
    oracle_write_random "/dev/$vg/t" $(($1 * 65536)) $(($2 * 65536))
}
put 0 16
put 100 8
put 300 4
sync
lvcreate "${LVM[@]}" -q -y -s -n snap "$vg/t"
lvchange "${LVM[@]}" -q -ay -K "$vg/snap"
put 8 4
put 200 2
sync
for lv in t snap; do
    oracle_read_all "/dev/$vg/$lv" "$d/$lv.bin"
    echo "lvm oracle: thin/$lv ($(blockdev --getsize64 "/dev/$vg/$lv") bytes)"
done
vgcfgbackup "${LVM[@]}" -q -f "$d/vg.txt" "$vg"
dmsetup table | grep "^${vg//-/--}-" > "$d/dm.table"
finish

# --- mixed: a plain partition, an md member and a PV on each MBR disk ----
d="$out/mixed"
mkdir -p "$d"
raid1=()
pvs=()
for n in 0 1; do
    truncate -s 48M "$d/disk-$n.img"
    printf 'label: dos\nsize=8MiB, type=83\nsize=16MiB, type=fd\ntype=8e\n' \
        | sfdisk -q "$d/disk-$n.img"
    attach "$d/disk-$n.img"
    l=$attached_loop
    raid1+=("${l}p2")
    pvs+=("${l}p3")
done
udevadm settle || true
for n in 0 1; do
    fill "${loops[$((${#loops[@]} - 2 + n))]}p1" "plain-$n" "$d"
done
mdadm --create "$md1" --run --level=1 --raid-devices=2 --metadata=1.0 "${raid1[@]}" </dev/null
mds+=("$md1")
mdadm --wait "$md1" >/dev/null 2>&1 || true
fill "$md1" array "$d"
mdadm --wait "$md1" >/dev/null 2>&1 || true
use_devices "${pvs[@]}"
pvcreate "${LVM[@]}" -q "${pvs[@]}"
start_vg oracle-mixed 1M "${pvs[@]}"
lvcreate "${LVM[@]}" -q -y -l 100%FREE -n span "$vg"
fill "/dev/$vg/span" span "$d"
finish
stop_mds

for l in "${loops[@]}"; do losetup -d "$l"; done
loops=()
chmod -R a+rX "$out"
