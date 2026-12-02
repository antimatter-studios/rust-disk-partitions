#!/usr/bin/env bash
# The oracle builders write random data through an array or logical volume and then
# read every byte of it back. They must do that without dd's iflag/oflag=direct
# or fullblock: the ubuntu-26.04 runner's dd answered `IO error: Invalid input` to
# the first one (merge-queue run 46880377787). scripts/oracle-io.sh does it with
# buffered I/O, flushes the device, and reads it back after the flush, so what is
# read is what the array holds. A regular file stands in for the device here; the
# flush is overridden, since blockdev does not take a file.
set -uo pipefail
cd "$(dirname "$0")/../.."
fails=0
fail() { echo "FAIL  $*" >&2; fails=$((fails + 1)); }

for b in scripts/make-md-oracle.sh scripts/make-lvm-oracle.sh; do
    if grep -nE 'oflag=direct|iflag=direct|iflag=fullblock' "$b" >/dev/null; then
        fail "$b still uses dd with direct or fullblock flags"
    fi
    grep -q 'oracle-io.sh' "$b" || fail "$b does not use scripts/oracle-io.sh"
done

[ -f scripts/oracle-io.sh ] || { fail "scripts/oracle-io.sh is missing"; exit 1; }
# shellcheck source=scripts/oracle-io.sh
source scripts/oracle-io.sh
export ORACLE_FLUSH=true

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

# A whole device: every byte written, and the read is the file.
size=$((3 * 1048576 + 512))
truncate -s "$size" "$tmp/dev"
oracle_write_random "$tmp/dev" 0 "$size" || fail "write of a whole device failed"
oracle_read_all "$tmp/dev" "$tmp/out" || fail "read of a whole device failed"
cmp -s "$tmp/dev" "$tmp/out" || fail "what was read is not what the device holds"
[ "$(stat -c %s "$tmp/out")" = "$size" ] || fail "the read is not the device's size"
[ "$(tr -d '\0' <"$tmp/dev" | wc -c)" -gt $((size - size / 100)) ] || fail "the device was not filled with random data"

# A region: only it is written.
truncate -s 0 "$tmp/thin"
truncate -s $((24 * 65536)) "$tmp/thin"
oracle_write_random "$tmp/thin" $((8 * 65536)) $((4 * 65536)) || fail "write of a region failed"
head -c $((8 * 65536)) "$tmp/thin" | tr -d '\0' | cmp -s - /dev/null || fail "bytes before the region were written"
tail -c $((12 * 65536)) "$tmp/thin" | tr -d '\0' | cmp -s - /dev/null || fail "bytes after the region were written"
[ "$(tail -c +$((8 * 65536 + 1)) "$tmp/thin" | head -c $((4 * 65536)) | tr -d '\0' | wc -c)" -gt 250000 ] ||
    fail "the region was not filled"

# A device that cannot be opened says so and fails, rather than writing nowhere.
if out="$(oracle_write_random "$tmp/missing/dev" 0 4096 2>&1)"; then
    fail "writing to a device that is not there succeeded"
else
    case "$out" in *"$tmp/missing/dev"*) ;; *) fail "the failure does not name the device: $out" ;; esac
fi
# A read that comes back short fails.
truncate -s 4096 "$tmp/short"
if ORACLE_SIZE_OF=8192 oracle_read_all "$tmp/short" "$tmp/short.out" 2>/dev/null; then
    fail "a short read was accepted"
fi

[ "$fails" -eq 0 ] || exit 1
echo "test-oracle-io: all checks passed"
