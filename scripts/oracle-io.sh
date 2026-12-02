#!/usr/bin/env bash
# Shared by the md and LVM oracle builders: random data through a block device, and
# every byte of it read back, without dd's direct or fullblock flags. The
# ubuntu-26.04 runner's dd answered the first `oflag=direct iflag=fullblock` write
# with `dd: IO error: Invalid input` (merge-queue run 46880377787), so nothing here
# depends on which dd the runner has.
#
# Buffered I/O proves what reached the array just as well: a write is fsynced and
# the device's buffers are flushed and dropped (BLKFLSBUF) before it is read, so
# the read comes from the array, not from the page cache of what was written.

# The flush is `blockdev --flushbufs`, overridable (ORACLE_FLUSH) so that a test can
# stand a regular file in for the device.
oracle_flush() { ${ORACLE_FLUSH:-blockdev --flushbufs} "$1"; }

oracle_size() {
    if [ -n "${ORACLE_SIZE_OF:-}" ]; then
        echo "$ORACLE_SIZE_OF"
    else
        blockdev --getsize64 "$1" 2>/dev/null || stat -c %s "$1"
    fi
}

# oracle_write_random DEVICE OFFSET_BYTES LENGTH_BYTES
oracle_write_random() {
    local dev="$1" offset="$2" length="$3"
    command -v python3 >/dev/null || { echo "python3 not found; the oracle builders do not skip" >&2; return 1; }
    python3 - "$dev" "$offset" "$length" <<'PY' || { echo "oracle: writing $length bytes at $offset of $dev failed" >&2; return 1; }
import os, sys
dev, offset, left = sys.argv[1], int(sys.argv[2]), int(sys.argv[3])
fd = os.open(dev, os.O_WRONLY)
try:
    os.lseek(fd, offset, os.SEEK_SET)
    while left:
        chunk = memoryview(os.urandom(min(left, 1 << 20)))
        left -= len(chunk)
        while chunk:
            chunk = chunk[os.write(fd, chunk):]
    os.fsync(fd)
finally:
    os.close(fd)
PY
    oracle_flush "$dev"
}

# oracle_read_all DEVICE OUTFILE: every byte of the device, after its buffers are dropped.
oracle_read_all() {
    local dev="$1" out="$2" want got
    oracle_flush "$dev" || return 1
    want="$(oracle_size "$dev")"
    cat "$dev" >"$out" || { echo "oracle: reading $dev failed" >&2; return 1; }
    got="$(stat -c %s "$out")"
    [ "$got" = "$want" ] || { echo "oracle: read $got bytes of $dev, which is $want bytes" >&2; return 1; }
}
