#!/usr/bin/env bash
# Build LUKS volumes with cryptsetup and record what the kernel's dm-crypt
# device reads back, for tests/oracle_luks.rs to compare against.
#
# Every image is 16 MiB with a 1 MiB keyslot area. Each one that holds
# data was opened by the kernel, given an ext4 filesystem with a random
# file on it, and dumped whole from /dev/mapper before it was closed:
#
#   argon2id-512-s4096   argon2id, 512-bit key, 4096-byte sectors
#   argon2i-256-s512     argon2i, 256-bit key, 512-byte sectors
#   pbkdf2-512-s512      pbkdf2-sha256, 512-bit key, 512-byte sectors
#   pbkdf2-sha512-256-s4096
#                        pbkdf2-sha512, 256-bit key, 4096-byte sectors
#   two-slots            argon2id, a second passphrase added with luksAddKey
#   killed-slot          two-slots, then slot 0 removed with luksKillSlot
#   primary-zeroed       argon2id, the primary header zeroed afterwards
#   both-zeroed          argon2id, both header copies zeroed afterwards
#   luks1                LUKS1 (the test expects it refused)
#   cbc-essiv            LUKS2 with aes-cbc-essiv:sha256 (refused by name)
#   detached             a LUKS2 volume whose header is detached.hdr, so
#                        detached.img itself carries no header
#
# For each case NAME it writes NAME.img, NAME.uuid (cryptsetup's luksUUID)
# and, where the volume was opened, NAME.plain (every byte the kernel's
# device returned) and NAME.json (the header metadata as cryptsetup dumps
# it, for reading by hand). `pass` and `pass2` hold the two passphrases,
# written without a newline because cryptsetup reads a key file verbatim.
# `manifest.txt` lists every image and dump as `NAME SHA256 SIZE`.
#
# NEEDS ROOT, cryptsetup, mkfs.ext4 AND dm-crypt. Nothing here skips.
#
# Usage: sudo scripts/make-luks-oracle.sh [OUT]   (default
#        $LUKS_ORACLE_DIR, else tmp/luks-oracle)
set -euo pipefail

out="${1:-${LUKS_ORACLE_DIR:-tmp/luks-oracle}}"
[ "$(id -u)" = 0 ] || { echo "make-luks-oracle.sh needs root (cryptsetup open, mount); this script does not skip" >&2; exit 1; }
for t in cryptsetup mkfs.ext4 sha256sum; do
    command -v "$t" >/dev/null || { echo "$t not found (apt-get install cryptsetup-bin e2fsprogs); this script does not skip" >&2; exit 1; }
done
modprobe dm_crypt 2>/dev/null || true

rm -rf "$out"
mkdir -p "$out"
out="$(cd "$out" && pwd)"
mnt="$(mktemp -d)"
tag="luksoracle$$"
open_name=""

cleanup() {
    mountpoint -q "$mnt" && umount "$mnt" || true
    [ -n "$open_name" ] && cryptsetup close "$open_name" 2>/dev/null || true
    rmdir "$mnt" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
trap 'exit 129' HUP

printf 'correct horse battery staple' > "$out/pass"
printf 'second passphrase for slot one' > "$out/pass2"

# Options that keep every KDF cheap, per KDF family.
ARGON=(--pbkdf-memory 65536 --pbkdf-parallel 2 --iter-time 100)
PBKDF2=(--pbkdf-force-iterations 10000)
COMMON=(--batch-mode --luks2-keyslots-size 1M --key-file "$out/pass")

# format NAME ARGS... : a fresh 16 MiB image formatted with ARGS.
format() {
    local name="$1"; shift
    truncate -s 16M "$out/$name.img"
    cryptsetup luksFormat "$@" "$out/$name.img"
    cryptsetup luksUUID "$out/$name.img" > "$out/$name.uuid"
}

# fill NAME KEYFILE : open, make and populate ext4, dump the plaintext, close.
fill() {
    local name="$1" key="$2"
    open_name="$tag-$name"
    cryptsetup open --key-file "$key" "$out/$name.img" "$open_name"
    mkfs.ext4 -q -L "$name" "/dev/mapper/$open_name"
    mount "/dev/mapper/$open_name" "$mnt"
    head -c 3145728 /dev/urandom > "$mnt/random.bin"
    printf 'hello from %s\n' "$name" > "$mnt/hello.txt"
    sync
    umount "$mnt"
    dd if="/dev/mapper/$open_name" of="$out/$name.plain" bs=1M status=none
    cryptsetup close "$open_name"
    open_name=""
    cryptsetup luksDump --dump-json-metadata "$out/$name.img" > "$out/$name.json"
}

format argon2id-512-s4096 --type luks2 --cipher aes-xts-plain64 --key-size 512 \
    --sector-size 4096 --pbkdf argon2id "${ARGON[@]}" "${COMMON[@]}"
fill argon2id-512-s4096 "$out/pass"

format argon2i-256-s512 --type luks2 --cipher aes-xts-plain64 --key-size 256 \
    --sector-size 512 --pbkdf argon2i "${ARGON[@]}" "${COMMON[@]}"
fill argon2i-256-s512 "$out/pass"

format pbkdf2-512-s512 --type luks2 --cipher aes-xts-plain64 --key-size 512 \
    --sector-size 512 --pbkdf pbkdf2 --hash sha256 "${PBKDF2[@]}" "${COMMON[@]}"
fill pbkdf2-512-s512 "$out/pass"

format pbkdf2-sha512-256-s4096 --type luks2 --cipher aes-xts-plain64 --key-size 256 \
    --sector-size 4096 --pbkdf pbkdf2 --hash sha512 "${PBKDF2[@]}" "${COMMON[@]}"
fill pbkdf2-sha512-256-s4096 "$out/pass"

for name in two-slots killed-slot; do
    format "$name" --type luks2 --cipher aes-xts-plain64 --key-size 512 \
        --pbkdf argon2id "${ARGON[@]}" "${COMMON[@]}"
    cryptsetup luksAddKey --batch-mode --key-file "$out/pass" --pbkdf argon2id "${ARGON[@]}" \
        "$out/$name.img" "$out/pass2"
    fill "$name" "$out/pass"
done
cryptsetup luksKillSlot --batch-mode --key-file "$out/pass2" "$out/killed-slot.img" 0
cryptsetup luksDump --dump-json-metadata "$out/killed-slot.img" > "$out/killed-slot.json"

# The headers are zeroed after the plaintext is recorded: the data area is
# untouched, so the dump is still what the volume holds. The primary copy
# is the first 16 KiB, the secondary the next 16 KiB.
for name in primary-zeroed both-zeroed; do
    format "$name" --type luks2 --cipher aes-xts-plain64 --key-size 512 \
        --pbkdf argon2id "${ARGON[@]}" "${COMMON[@]}"
    fill "$name" "$out/pass"
done
dd if=/dev/zero of="$out/primary-zeroed.img" bs=16384 count=1 conv=notrunc status=none
dd if=/dev/zero of="$out/both-zeroed.img" bs=16384 count=2 conv=notrunc status=none

format luks1 --type luks1 --cipher aes-xts-plain64 --key-size 256 --hash sha256 \
    "${PBKDF2[@]}" --batch-mode --key-file "$out/pass"

format cbc-essiv --type luks2 --cipher aes-cbc-essiv:sha256 --key-size 256 \
    --pbkdf argon2id "${ARGON[@]}" "${COMMON[@]}"
cryptsetup luksDump --dump-json-metadata "$out/cbc-essiv.img" > "$out/cbc-essiv.json"

truncate -s 16M "$out/detached.img"
truncate -s 4M "$out/detached.hdr"
cryptsetup luksFormat --type luks2 --cipher aes-xts-plain64 --key-size 512 \
    --pbkdf argon2id "${ARGON[@]}" "${COMMON[@]}" --header "$out/detached.hdr" "$out/detached.img"
cryptsetup luksUUID "$out/detached.hdr" > "$out/detached.uuid"

(
    cd "$out"
    for f in *.img *.plain *.hdr; do
        printf '%s %s %s\n' "$f" "$(sha256sum "$f" | cut -d' ' -f1)" "$(stat -c %s "$f")"
    done
) > "$out/manifest.txt"

# The fixtures are read by an unprivileged test run.
chmod -R a+rX "$out"
echo "luks oracle: $(wc -l < "$out/manifest.txt") files in $out"
