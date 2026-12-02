#!/usr/bin/env bash
# Shared by the md and LVM oracle builders. Hold each reservation until the
# builder exits, including between cases that stop and reuse the same md slot.
# Keep the locks in the guest's shared /run, outside the build's scratch tree.
oracle_md_lock_dir=${ORACLE_MD_LOCK_DIR:-/run/rust-disk-partitions-oracle}
oracle_md_sysfs=${ORACLE_MD_SYSFS:-/sys/class/block}

oracle_reserve_md() {
    local minor fd
    command -v flock >/dev/null || {
        echo "flock not found (install util-linux); cannot reserve a shared md minor" >&2
        return 1
    }
    mkdir -p "$oracle_md_lock_dir"
    # Metadata 0.90 requires an md minor below 128. Skip slots the kernel
    # already has, and check again after getting the builder's reservation.
    for ((minor = 127; minor >= 0; minor--)); do
        [[ ! -e "$oracle_md_sysfs/md$minor" ]] || continue
        exec {fd}>>"$oracle_md_lock_dir/md$minor.lock"
        if flock -n "$fd" && [[ ! -e "$oracle_md_sysfs/md$minor" ]]; then
            # Returned in reserved_md when this file is sourced.
            # shellcheck disable=SC2034
            reserved_md="/dev/md$minor"
            return
        fi
        exec {fd}>&-
    done
    echo "no free md minor below 128 for the oracle builder" >&2
    return 1
}
