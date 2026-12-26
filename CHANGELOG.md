# Changelog

Notable changes to `rust-disk-partitions` (published as `am-partitions` until its last version), newest first. This is a `0.x` crate, so the
**minor** is the compatibility boundary: a minor bump may break API, a patch
never does.

Changes not yet released are fragments in [`changelog.d/`](changelog.d/), one per
pull request; a release gathers them into a section here.

## [Unreleased]

## [0.9.0] — 2026-12-26

### Added

- **One call goes from a set of disks to the md arrays and LVM2 volumes on them.** `volumes::scan` takes whole disks, partitions or images in any order, walks MBR and GPT tables, assembles every `md` array, including nested ones, and opens every logical volume, on `md` or not. What is neither is returned as a plain device, and what is damaged or unsupported is returned with an error naming it.
- **An array or volume lying end to end over its members says which one holds a byte.** `Assembled::device_map` is rust-fs-core's `DeviceMap` for linear arrays and for logical volumes whose segments are each on one physical volume.
- **A logical volume says whether it is degraded and whether it is hidden.** `LogicalVolume::is_degraded` and `LogicalVolumeInfo::visible`.

### Changed

- **Release workflows resolve the newest sibling versions and record them.** A release resolves the latest stable `rust-fs-core` and image-reader releases at run time, rewrites every pin and lockfile consistently, and records the resolved versions in the release notes and attestation. `scripts/latest-pins.py` keeps the checked-in pins current and its `--check` mode fails on any stale pin.

- **Breaking: the C ABI is behind an `ffi` feature that is off by default.** `disk_partitions::capi`, and rust-fs-core's `fs_core::ffi` under it, are compiled only when a consumer asks for `features = ["ffi"]`. A build of `libdisk_partitions.a` needs `--features ffi`; without it the archive has no C entry points. A Rust consumer no longer inherits the `#[no_mangle]` functions, so two versions in one program no longer define each symbol twice.
- **Breaking: `rust-fs-core` is 0.7.2.** The block-device traits in this crate's public API are that release's.

### Fixed

- **`blk.probe` rejects an unknown single-dash option as a flag.** `blk.probe -x` exits 1 with `blk.probe: unknown flag: -x` on stderr and nothing on stdout instead of opening `-x` as a path and exiting 2.

- **`blk.probe` rejects a non-UTF-8 path as an argument error.** A path argument that is not valid UTF-8 exits 1 with one `blk.probe:` diagnostic and no panic, and `--version` and help still answer with a non-UTF-8 argument on the line.

## [0.8.0] — 2026-12-15

### Added

- **LUKS volumes are recognised, and LUKS2 ones open read-only.**
  `luks::probe` reads a LUKS1 or LUKS2 header without a passphrase,
  recovering a LUKS2 header from its secondary copy when the primary is
  damaged or wiped. `luks::unlock` opens a LUKS2 volume with its
  passphrase (Argon2id, Argon2i or PBKDF2 keyslots, `aes-xts-plain64`
  data with 512 to 4096-byte sectors) and serves the decrypted data as a
  `BlockRead`, never writing to the source. LUKS1, other ciphers,
  integrity protection and volumes mid-reencryption are refused by name.
- **`container::detect` names LUKS volumes.** `Container::Luks1` and
  `Container::Luks2` carry the volume UUID; an `md` member or an LVM2
  physical volume still wins over a LUKS header in its data, and a LUKS
  header with no valid copy is `ContainerError::Luks`.

- **A crate that depends on this one alone can implement `BlockRead` and
  `BlockDevice`** (#200). `fs_core` is re-exported, so the `Result` and `Error`
  those traits name are `disk_partitions::fs_core::Result` and
  `disk_partitions::fs_core::Error`. Without it a consumer had to depend on the
  exact `rust-fs-core` version this crate uses. `rust-fs-core`'s types are part
  of this crate's public interface: moving to a `rust-fs-core` that breaks them
  is a breaking change here too.

### Changed

- **The XFS, Btrfs and EROFS sniff checks the superblock's own fields, not
  only its magic.** XFS needs block and sector sizes that agree with their
  stored logarithms and at least one allocation group, Btrfs a `bytenr` naming
  64 KiB (the primary copy, not a mirror), and EROFS a block size from 512
  bytes to 64 KiB; eight right bytes inside some other structure are
  `Unknown`. The rules are the blk.probe tool's, moved into `sniff.rs` with
  the tool (#150), and its oracle holds them to `blkid -p` over images each
  format's own mkfs wrote.
- **The repository is a Cargo workspace.** The library stays at the root and
  is its only default member, so its dependencies, build and publish are
  unchanged; the `blk.probe` command-line tool, formerly the rust-blk-probe
  repository, is the second member at `crates/blk-probe` (#150).

- **Pull requests run a quick CI profile; the merge queue runs the full pipeline.**
  A pull request runs the three-OS unit matrix, fmt and the script tests, and
  semver. The merge queue, a manual dispatch, a workflow call, a push to main
  and any unknown event also run the release-profile suite and the oracle job
  against sgdisk, sfdisk, blkid, partx, mdadm and LVM, with every floor and
  budget unchanged. `ci-ok` remains the one required check and now fails on a
  missing or invalid plan, a missing job, and any skip the plan did not ask
  for, held to an event and result truth table in `tests/scripts`.

- The library and `blk.probe` share published `rust-fs-core` 0.5.2 with the image readers, so consumers of those versions can link them together.

## [0.7.1] — 2026-10-13

### Added

- **The sniffer reports XFS, Btrfs and EROFS (#184).** `FsKind::Xfs`,
  `FsKind::Btrfs` and `FsKind::Erofs`, from each superblock's magic, and
  `PART_FS_XFS` (14), `PART_FS_BTRFS` (15) and `PART_FS_EROFS` (16) through
  the C ABI, where a partition or image holding one was `unknown`. The
  sniff window grows to 64 KiB plus the 72 bytes Btrfs's magic needs.
  Checked against windows of images each reference formatter made.

## [0.7.0] — 2026-10-13

### Added

- **The sniffer reports bcachefs (#182).** `FsKind::Bcachefs`, from the
  superblock magic at byte 4096 + 0x18, and `PART_FS_BCACHEFS` (13) through
  the C ABI, where a bcachefs partition or image was `unknown`. Checked
  against a window of an image the reference formatter made.

- **LVM volumes with `raid10` segments are read (#166).** lvm2's raid10 is
  dm-raid over md's raid10 personality in the near layout; each chunk is
  read from its first near copy, placed by md's own RAID10 geometry. Checked
  byte for byte against a volume lvm2 built and the kernel filled. dm-raid's
  far and offset layouts stay refused.
- **LVM raid and mirror volumes are read with images missing (#166).** An
  image whose PV was not given is read around as md reads around a missing
  member: from another mirror or raid10 copy, or rebuilt from raid5 parity
  or raid6 P and Q, sharing md's own reconstruction. A volume missing more
  images than its level survives names the missing PV. Checked against the
  kernel's bytes with each PV of the oracle left out, and every pair for
  raid6.
- **LVM thin volumes and thin snapshots are read (#166).** A thin volume's
  blocks are looked up in its pool's dm-thin metadata: the superblock, then
  the two-level btree from device to block to pool data block, every
  metadata block's checksum verified. A block never written reads as zeros.
  Checked byte for byte against a thin volume and a thin snapshot lvm2
  built and the kernel filled. A thin volume over an external origin is
  refused.
- **md linear arrays are read (#165).** The members' data areas end to end in
  slot order, each rounded down to the chunk when the superblock records a
  rounding, as the kernel's `linear_conf` sizes them. Checked byte for byte
  against linear arrays mdadm built in metadata 1.2 and 0.90, and one
  rounded to 64 KiB, on a kernel that has the linear personality again
  (it was absent from 6.8 to 6.13).

### Changed

- **`FsKind` and `FsKindCode` are `#[non_exhaustive]`**, so a filesystem
  the sniffer learns to recognise from now on is a new variant without
  breaking a caller's `match` (#184).
- **`FsKind` and `FsKindCode` have a new variant**, which breaks an
  exhaustive `match` on either; hence 0.7.0.

## [0.6.1] — 2026-10-09

Everything here adds to the public surface; nothing a consumer already builds
with changed, so the minor stays.

### Added

- **LVM volumes with `raid1`, `raid4`, `raid5`, `raid6` and `mirror` segments
  are read (#166).** Each image is a hidden sub-volume. The array's level,
  layout, chunk and data offset come from the dm-raid superblock in its
  metadata sub-volume, which is what the kernel was given, and raid5 and
  raid6 chunks are placed by the md parity map. Checked byte for byte against
  volumes lvm2 built and the kernel filled. A degraded array, `raid10`, and
  thin, cache and snapshot segments stay refused.
- **md arrays and LVM logical volumes open through the C ABI (#164).**
  `partitions_md_assemble` assembles an array from N device handles and
  `partitions_lvm_open` opens a logical volume by name; each returns one
  read-only `FsCoreDevice` usable wherever a partition slice is, so a C
  caller can go from disks through GPT, md and LVM to a filesystem.
  `PartitionsArrayError` says why one was refused. Both are checked byte for
  byte against the kernel's arrays and volumes.
- **md arrays and LVM volume groups are discovered from a set of devices
  (#163).** `md::scan` groups devices by array UUID and `lvm::scan` groups
  physical volumes by volume group, so a caller handed a NAS's disks no
  longer has to know which partitions belong together. `container::detect`
  names an `md` member or an LVM2 PV, which `sniff` reports as `Unknown`;
  it is a separate probe so that `FsKind` keeps its variants.
- **Every RAID6 layout and multi-zone RAID0 in the original layout are read
  (#165).** RAID6 was read in left-symmetric only; the other rotations,
  parity-first and -last, the DDF layouts and the `-6` layouts are read now,
  with Q's coefficients numbered the way the kernel numbers them. A multi-zone
  RAID0 recording the original layout was refused and is read. Each is checked
  byte for byte against an array `mdadm` built, with members missing.
- **Linux software RAID members can be read as the array they belong to.**
  `md::read_superblock` decodes 0.90, 1.0, 1.1 and 1.2 superblocks, and
  `md::MdArray::assemble` turns the members into one `BlockRead` over the
  array: RAID0, RAID1, RAID4, RAID5 in all six layouts and RAID6
  left-symmetric, with one redundant member missing recovered from the
  mirror or from P. RAID10, linear, multi-zone RAID0, two missing RAID6
  members and mid-reshape arrays are refused by name (#151).
- **The md reader is checked against the kernel.** `scripts/make-md-oracle.sh`
  has `mdadm` build 15 arrays on loop devices, and `tests/oracle_md.rs`
  requires every byte of each, whole and with each redundant member left
  out, to match the kernel's `/dev/mdX`, and every 1.x superblock to agree
  with `mdadm --examine`.
- **RAID10 and multi-zone RAID0 arrays are read.** `md::MdArray` places
  RAID10 chunks in near, far and offset layouts, reading any copy that is
  present and naming the slots when every copy of some chunk is missing,
  and stripes a RAID0 over members of different sizes zone by zone in the
  `alternate` layout. The `original` multi-zone layout, or none recorded,
  is refused. Eight more `mdadm` arrays check both against the kernel
  (#151).
- **A RAID6 array reads with any two members missing.** Q is the
  Reed-Solomon syndrome over GF(2^8) that "The mathematics of RAID-6"
  describes, and a row that has lost two data chunks, or one with P, is
  rebuilt from it. The kernel's RAID6 array is read with every pair of
  members left out (#151).
- **LVM2 logical volumes can be read as block devices.** `lvm::read_pv_label`
  reads a physical volume's label, `lvm::read_volume_group` the newest
  metadata among the given PVs (including text that wraps round its
  ring), and `lvm::LogicalVolume::open` maps a linear or striped volume
  onto them as one `BlockRead`. Other segment types and missing PVs are
  refused by name (#151).
- **The LVM reader is checked against the kernel.** `scripts/make-lvm-oracle.sh`
  has `lvm2` build a two-segment linear volume, a three-way striped one,
  and a Synology-shaped stack of GPT, md RAID1 and RAID5, and LVM, and
  `tests/oracle_lvm.rs` requires every byte read through this crate to
  match the kernel's devices, with each RAID member left out in turn.

### Fixed

- **A PV's second metadata copy is read (#166).** A PV made with
  `--pvmetadatacopies 2` keeps a copy at its end; only the first area was
  read, so a damaged first copy made the volume group unreadable. Every area
  is read now and the newest valid copy wins. A volume group spanning two md
  arrays, as Synology's SHR builds on disks of mixed sizes, is checked against
  the kernel too.

- **A cold cache no longer fails a test tier on its line count.** The
  `test (release)` and oracle jobs build their tests in a step before the
  budgeted one, so cargo's `Downloaded` and `Compiling` lines stay out of the
  budget. `tests/ci_profile.rs` refuses a budgeted `cargo test` that no
  earlier step builds (#155).

### Changed

- **The family's scripts run in place from rust-fs-core, and this repository
  keeps no copy.** `scripts/core.sh` and `scripts/tier.sh` are gone; CI and
  chores run `../rust-fs-core/scripts/NAME.sh` at the pinned version
  (rust-fs-core 0.3.3, #212).
- **A release's notes are its CHANGELOG section**, and a tag the CHANGELOG
  does not describe stops before anything is published (rust-fs-core#209).

## [0.6.0] — 2026-10-06

### Changed

- **Published as `rust-disk-partitions`, the repository's name.** The crate was `am-partitions`
  until its last version, which stays on crates.io pointing here. A
  dependent changes one line in `Cargo.toml`; the import moves from `partitions` to `disk_partitions`, and the C symbols are unchanged.
- **Depends on `rust-fs-core` 0.3.0**, the same library under its new name.

## [0.5.1] — 2026-10-06

### Renamed

- **The last version published as `am-partitions`.** The crate is renamed to
  `rust-disk-partitions`, the repository's name; every later version is published under
  that name only, starting at 0.6.0. The description and the README say where
  the crate went. The import changes too: `use partitions::...` becomes `use disk_partitions::...`.


### Added

- Releases carry a build-provenance attestation: the published `.crate` is
  attached to the GitHub release for its tag, checked first against the
  crates.io checksum, and verifiable with `gh attestation verify` (see the
  README, "Verifying a release").

## [0.5.0] — 2026-09-29

### Changed — breaking, and this is why the minor moved

Everything in this section has been on `main` since `v0.4.1` without the
version moving, which is what made it findable only by building a
consumer against a sibling checkout (#74, #131). The list was produced by
diffing the public surface against the `v0.4.1` tag rather than from
memory, because the two structs a consumer builds with a struct literal
took **six** required-field additions between them, not the four that
were first reported.

- **`Partition` has three new required fields.** `slot` (the table slot
  an entry came from), `issues` (which of the table's own rules the entry
  breaks) and `available_length` (how much of the partition the device
  actually holds, #38). The fields are public, the struct has no
  `Default` and no constructor, so every `Partition { .. }` literal built
  outside this crate must name them.

- **`PartitionSet` has three new required fields**, and they were the
  half nobody had counted: `gpt_entry_tails` (the vendor bytes past the
  standard 128 of each entry, carried across a rewrite), `gpt_geometry`
  (the entry-array geometry a probed table is written back with) and
  `reserved` (the MBR entries that are not volumes and must go back into
  the slots they came from). A downstream `PartitionSet { .. }` literal
  breaks exactly as a `Partition` one does.

- **`mbr::parse` takes the device's size as a second argument.** It was
  handed a sector and nothing to compare its entries against, so it could
  not say how much of a partition is on the device (#38).
  `mbr::parse_all_entries`, added in this release, takes it too.

- **`Error` has a new variant, `UnsupportedSectorSize`.** A downstream
  `match` over `Error` with no wildcard arm no longer compiles. The
  variant is how a 4Kn disk is refused by name rather than reported as a
  corrupt table.

- **The C ABI's `PartitionInfo` is 96 bytes, up from 80 at `v0.4.1`**,
  having gained `slot` (+ four bytes of padding, 88), `issues` (into that
  padding, still 88) and `available_length` (96). No existing field moved
  at any step. `include/partitions.h` carries all three and
  `tests/c_abi.rs` compiles the header against the Rust struct with a C
  compiler, so the two cannot drift — but **a C consumer must be
  rebuilt**, and one that builds a `PartitionInfo` by hand must fill the
  new fields in.

`rust-blk-probe` is the known consumer that does not build against this
crate's `main` because of the above (`missing fields issues and slot in
initializer of PartitionInfo`); its pin moves to 0.5.0 in lockstep with
this release.

### Changed

- **A tier prints a verdict, not a transcript.** Every green matrix leg
  replayed 289 `... ok` lines — the test step captured its log by
  redirection and then `cat`-ed the whole thing back from a trap, so the
  capture bought nothing and a green run cost 4,262 lines across six jobs.
  `chore test`, `chore test:release` and `chore test:oracle` now run
  through `scripts/tier.sh`: the whole run goes to `tmp/logs/<tier>.log`,
  a pass prints one verdict line naming it, and a run that passed but
  printed more than its measured budget fails with status 65. Measured
  here: 348 lines and 21,474 bytes of log, two lines on the terminal. The
  budgets and the executed-test floors live in `chores.yml` beside the
  command each one bounds, `scripts/test-floor.sh` enforces the floors
  from the log, and CI keeps every tier log as an artefact with
  `if: always()`, so nothing that stopped being printed stopped being
  retrievable.

  The wrapper itself is **not** committed here: `scripts/output-budget.sh`
  belongs to `rust-fs-core` and is resolved at run time, verified by
  `--version` rather than by a pinned digest, and a present-but-wrong copy
  is fatal rather than a reason to look elsewhere.
  `tests/scripts/test-tier-resolver.sh` drives every one of those
  refusals, and `tests/ci_profile.rs` learned to read through the wrapper
  so the guard that holds the PR gate to a debug run still finds it
  (#127).

### Added

- **The 4Kn refusal is checked against a disk somebody else wrote.**
  `Error::UnsupportedSectorSize` — how a disk whose logical sectors are
  4096 bytes is refused by name rather than reported as a corrupt table —
  was asserted only against 4Kn headers this repository builds itself,
  which is our writer against our reader and cannot catch a misreading.
  The external-tool oracle could not cover it: `sfdisk --sector-size
  4096` is the only way to put a 4Kn table in a plain file, that option
  arrived in util-linux 2.40, and the CI runner ships 2.39.3.
  `scripts/make-4kn-fixture.sh` writes `tests/images/4kn-gpt.img` with a
  modern `sfdisk` and records that tool's own `--json` description beside
  it, so the tool is recorded rather than required at test time — the
  same arrangement `fuzz/corpus/` already uses. `tests/sector_size.rs`
  holds this crate's refusal, and the image's bytes, to that record, on
  every leg of the matrix rather than the one with util-linux (#123).


- **One check gates a merge, and it stands for every job.** `ci.yml` grows an
  always-run `ci-ok` job that `needs:` every other job in the workflow and
  fails when any of them failed, was cancelled or was *skipped*, and
  `.github-guard` now requires that one name instead of the six real check
  names it used to list. A renamed job, an added matrix leg or a job split in
  two no longer changes what gates a merge without anyone deciding to, and a
  required check that no job produces — which GitHub reads as permanently
  pending, with nothing to point at — can no longer be left behind by a
  rename. `tests/ci_aggregate_gate.rs` holds both halves to it.

- **The parsers are fuzzed, on two tiers.** This crate is the first thing
  to touch an untrusted disk — it reads sector 0 before anything has
  established what the device even is, and whatever it decides sends the
  bytes to some other parser — and nothing here had a fuzz target.
  `fuzz/` holds four `cargo-fuzz` targets and runs nightly on a bounded
  budget; `tests/fuzz_decoders.rs` is the gate, replaying and mutating the
  same corpus deterministically on the stable toolchain in a fifth of a
  second.

  The corpus is five disks `sgdisk` and `sfdisk` wrote — an ordinary GPT,
  one with sixteen entries, one carrying a real filesystem, an MBR with
  four primaries, and an MBR with an extended container and a logical
  chain — at 256 KiB each, which is a whole disk as far as a partition
  table is concerned. Plus the window `classify` reads, cut from
  filesystems `mke2fs`, `mkfs.vfat`, `mkswap` and `mksquashfs` wrote.

  Two of the tests are oracles rather than fuel.
  `every_committed_disk_probes_to_the_table_the_tool_wrote` checks the
  table kind and partition count against what the tool actually wrote.
  `the_sniffer_agrees_with_the_tool_that_made_each_window` checks each
  classification against the tool that produced the filesystem — both on
  a machine with none of those tools installed (#125).

- **This crate's tables are checked against `sgdisk`, `sfdisk`, `blkid` and
  `partx`.** `tests/oracle_tools.rs` builds every table shape the crate can
  write and requires the reference tools to report it field by field -- table
  type, partition count, start and end LBA, size, type GUID and type byte,
  unique GUID, name, attributes, disk GUID, and that both GPT headers verify
  -- then has `sgdisk` and `sfdisk` write tables and requires this crate to
  read the same values back. 775 field comparisons over nine tests, each with
  a floor on the number it made, so a parsing change cannot reduce the oracle
  to nothing. A missing tool fails naming the package that carries it; it
  never skips. Behind the `oracle` feature, because the macOS and Windows CI
  legs have none of these tools (#119).

- **The backup GPT is consulted, and the caller is told.** `probe_with_status`
  returns the table kind, the partitions and a `TableSource`: the primary with
  the backup agreeing, the primary with a stale or damaged backup, or
  partitions recovered from the backup because the primary could not be read.
  A disk whose first sectors were overwritten read as unpartitioned, where
  gdisk, parted and Linux recover it, and a stale backup was never reported.
  `probe` is unchanged. The C ABI's `partitions_probe` now probes this way,
  and `partitions_table_source` returns the source as
  `PartitionsTableSource` (#30).

- **A partition running past the end of the disk reports what is there as
  well as what it claims.** `Partition` and the C ABI's `PartitionInfo`
  gain `available_length`: the number of the partition's bytes the device
  actually holds, equal to `length` on every disk that holds everything
  its table describes. A `dd` that stopped early, an image copied off a
  larger disk and a table left stale after a shrink all produce a table
  that describes more disk than is there, and the claim used to be the
  only answer available — while `partitions_open_slice` handed out a
  device clamped to what was on it, so a caller sizing a buffer from
  `length` met the difference as an unexpected short read several layers
  later. Both numbers are now reported, because the claim is what says
  how large the partition was when the table was written and the
  available length is what can be read. A device that states no size at
  all (a raw device node through `FileDevice`) has contradicted nothing,
  so the two agree there (#38).

  **Breaking, twice.** `Partition` has a new required field, so a struct
  literal built outside this crate no longer compiles; and
  `mbr::parse`/`mbr::parse_all_entries` take the device's size as a
  second argument, having previously been handed a sector and nothing to
  compare it against. `PartitionInfo` grows from 88 bytes to 96, which is
  a C ABI break: a consumer must be rebuilt against the new
  `include/partitions.h`.

### Fixed

- **The fuzz manifest uses the same am-fs-core release as the main crate.**
  A CI guard checks every declared pin and names any file left behind by a
  future version bump (#135).

- **An MBR commit keeps the boot code and the disk identifier.**
  `write_mbr_preserving` built a fresh all-zero sector, so a probe-then-commit
  that edited nothing zeroed bytes 0..446 of LBA 0: the boot code a BIOS
  executes, and the 32-bit disk identifier at 440..444 that Linux turns into
  every `PARTUUID` on the disk. Measured against `sfdisk --dump` on an image
  it wrote, `label-id: 0xb05958d4` came back `0x00000000` and `blkid` stopped
  reporting a `PTUUID` at all. The sector now starts as the one on the device,
  with only the four entries rebuilt; a blank device still reads as zeros, so
  a table being created is written exactly as before (#101).
- **An MBR entry whose sectors did not change keeps its CHS bytes.** The
  writer zeroed the legacy first/last CHS fields of every entry it wrote, so
  the same unchanged commit rewrote `00 20 21 00 83 41 01 00` as
  `00 00 00 00 83 00 00 00`. An entry whose start and length are unchanged
  keeps the CHS pair it came with; a new or moved one still gets zeros, which
  is unchanged behaviour (#101).
- **The protective MBR's ending CHS is the disk's last block, not always
  `FF FF FF`.** The UEFI specification asks for the CHS address of the last
  logical block, and `FF FF FF` only when that cannot be represented; this
  crate wrote `FF FF FF` on every disk. Measured against `sgdisk` 1.0.10 on
  the same images, byte for byte: 8 MiB `05 04 01`, 64 MiB `28 20 08`,
  512 MiB `45 04 41`, and `FF FF FF` only from about 7.8 GiB up, where the
  cylinder passes the ten bits a CHS address has. `mbr::chs_for_lba` is the
  conversion, in the 255x63 geometry every tool assumes (#119).
- **A GPT commit keeps a hybrid disk's narrow `0xEE` marker.** #66 kept the
  mirrored entries and the boot code but still rebuilt the marker from the
  device's size, so a commit that changed nothing widened `sgdisk -h`'s
  marker over LBA 1..2047 into one over the whole disk -- swallowing the
  mirrored entry beside it, which is a malformed hybrid MBR rather than a
  hybrid one. A hybrid LBA 0 now keeps its marker byte for byte, like every
  other entry there. A bare protective MBR is still rebuilt from the device's
  size, so a resized image does not keep a stale marker and earn `sfdisk`'s
  `GPT PMBR size mismatch` (#119).
- **`probe` reads LBA 1 instead of guessing from the device size.** A
  device reporting a size below 1024 bytes -- `FileDevice` over a raw
  device node reports 0 -- had LBA 1 skipped, so an intact GPT was called
  "protective MBR present but no GPT signature", and the entry-array
  bound refused it too. LBA 1 is now read, and only a read past the end,
  or a device that stated its small size, means there is none; a size of
  0 no longer bounds the entry array (#37).
- **A 4Kn GPT header larger than 512 bytes is still recognised as 4Kn.**
  The 4Kn check read a 512-byte sector at byte 4096 and `parse_header`
  capped `header_size` at 512, while a header may fill its 4096-byte
  logical block. Such a disk was reported as a corrupt table instead of
  refused by its sector size. The check now reads the whole block and
  accepts a `header_size` up to it (#75).
- **A GPT commit keeps a hybrid disk's MBR.** A hybrid (a GPT with
  partitions mirrored into LBA 0, as Boot Camp and isohybrid images carry)
  was probed as GPT, and every commit -- including one that changed
  nothing -- replaced LBA 0 with a bare protective MBR, erasing the
  mirrored entries and the boot code. `from_probe` now records LBA 0's
  entries for a GPT set, and the writer keeps the boot code and each
  mirror whose partition is still written, and puts the `0xEE` marker back
  in the slot it came from. A set built from scratch still writes a bare
  protective MBR (#66, #82).
- **A new partition is not placed over an MBR extended container.** `add`,
  `find_free`, `resize` and the MBR writer's overlap pass walked only the
  volumes, and the container is a preserved entry, so `add` placed a
  partition over it and `commit` returned `Ok(())`. `ReservedEntry::span`
  gives each preserved entry's range -- none for a `0xEE` marker, by type,
  or an entry with no sectors -- and all four now respect it (#67).
- **Two GPT entries sharing a UUID no longer trade entry tails on commit.**
  `PartitionSet` keeps each wide entry's tail bytes keyed by UUID, so a
  cloned table with a duplicate UUID kept one tail for both, and a commit
  wrote it into both entries -- or, with one removed, gave the survivor
  the other's. `from_probe` now refuses such a table with `GptCorrupt`
  when the two tails differ; identical tails still round-trip, and
  `probe` still reads the table (#81).
- **A GPT image nested in an MBR disk no longer makes the disk "4Kn".**
  `probe` refused any disk whose byte 4096 parsed as a GPT header with
  `my_lba == 1`, which a disk image stored at LBA 7 of an ordinary MBR
  disk provides, so the outer disk's partitions were unreachable behind
  `UnsupportedSectorSize`. The 4Kn check now runs only when LBA 0
  carries a `0xEE` GPT marker, alone or in a hybrid, so a 4Kn hybrid is
  still refused by name (#68).
- **`slot` is documented as zero-based.** `Partition::slot`,
  `PartitionInfo.slot` and `include/partitions.h` said the slot *was* the
  `3` in `/dev/sda3`, while the value is the entry's zero-based position
  in the table, one lower. The value is unchanged; the docs now say the
  system's number is `slot + 1`, and a test pins slots 0 and 1 for the
  first two partitions written on both table types (#57).
- **`PartitionSet::commit_mut` records the slots a commit assigned.**
  `commit` takes `&self`, so a partition given the lowest free slot on
  disk still said `slot: None` in the set; after removing a partition in
  a lower slot, committing again moved it — slot 2 became slot 0 with
  nothing about it changed. `commit_mut` writes, flushes, and only then
  stores each partition's slot. `commit` is unchanged and documents the
  hazard (#69).
- **`Partition::issues` follows `remove` and `resize` on a GPT set.**
  The flags were computed once by `probe`, so removing one of an
  overlapping pair left the survivor reporting `OVERLAPS_ANOTHER`, and
  shrinking an entry back inside the usable range left
  `PAST_LAST_USABLE` set. The overlap bit is now re-derived from the set
  after either edit, and a successful resize clears `PAST_LAST_USABLE`
  on the entry it changed. MBR entries still carry no issues (#73).
- **`PartitionSet::add` and `resize` document the rounding they do.**
  Both round a length up to the next 1 MiB, not the next sector as their
  docs said (`add(None, 4096)` gives 1 MiB; `resize` to 512 bytes gives
  1 MiB), and `add` raises a start hint below the first usable LBA to it
  before aligning. The behaviour is unchanged and now pinned by tests;
  `add`'s "hinted start before first usable LBA" refusal, which tested
  the already-raised value and could not fire, is removed (#42, #26).
- **`probe` refuses GPT headers the specification forbids.** A primary
  header whose `my_lba` is not 1 — a backup header copied over LBA 1,
  whose entry-array pointer sent the parse to the far end of the disk —
  a major revision other than 1, and a `partition_entry_size` that is not
  128 times a power of two were all accepted with valid CRCs. Each is now
  `GptCorrupt` naming the field, matching what `sgdisk -v` reports; the
  writer refuses such an entry size too. Non-zero reserved bytes are
  still accepted, as `sgdisk` and Linux accept them (#29).
- **A Linux extended container (`0x85`) is no longer reported as a
  volume.** `mbr::entry_role` knew only `0x05` and `0x0F`, so `probe`
  returned a `0x85` container beside the real partitions: sniffing it
  read an EBR, and `partitions_open_slice` handed a driver the chain.
  It is now a container, preserved through `reserved_entries` with its
  original bytes like the other two, and `mbr::types::LINUX_EXTENDED`
  names it (#70).
- **`PartitionSet::add(None, ..)` finds space on a disk with a nested
  partition.** `find_free` walks partitions sorted by start and moved its
  cursor to each one's end, so a partition nested inside another dragged
  the cursor back inside the outer one; `add` then refused its own answer
  as an overlap, whatever the size asked for. Such a table is what
  `probe` keeps editable on purpose. The cursor now only moves forward
  (#27).
- **`sniff` refuses a partition starting at or past the end of the
  device before sizing its window.** It relied on the read to fail, and
  a zero-length read is `Ok` at any offset on a real `FileDevice`, so a
  region entirely off the device was sniffed as `Unknown` while
  `partitions_open_slice` refused the same entry. The test mock now
  behaves like `FileDevice` on an empty read (#53).
- **A 64 KiB-page Linux swap partition is recognised through `sniff`.**
  The window was 0x8800 bytes, sized for ISO9660, while `classify`
  probes swap pages up to 64 KiB. The window is now `sniff::WINDOW`,
  derived from the furthest probe (65536 bytes), which also means every
  sniff reads up to 65536 bytes instead of 34816 (#25).
- **`partitions_sniff_device` no longer answers `PART_FS_UNKNOWN` for a
  window its declared size cut short.** A declared size below both the
  device's real size and `sniff::WINDOW` that recognises nothing now
  returns -1 with a last-error naming both sizes; a recognised
  filesystem in a short window is still returned (#83).
- **`Partition::sector_span` refuses a zero-length partition wherever it
  starts, and counts a partly-occupied last sector.** The refusal was an
  underflow that only happened below byte 512, so `{start: 512, length:
  0}` returned the inverted span `(1, 0)`, and `{start: 0, length: 600}`
  returned `(0, 0)` for a partition that reaches into sector 1. The
  overlap checks in `PartitionSet::add`, `resize` and `find_free` read
  both as "no overlap" on a hand-built set. A set holding a zero-length
  entry now makes those calls return `Error::Invalid` (#71).
- **A GPT label is no longer dropped for the sake of its last
  character.** The name field holds 36 UTF-16 code units and a character
  outside the basic multilingual plane takes two of them, so cutting at
  36 units left a lone high surrogate on disk — not a shortened label but
  one that is not valid UTF-16 at all. The reader decoded strictly and
  answered `None`, so a 35-character name ending in an emoji came back as
  a partition with no name and nothing said why. The writer now truncates
  at a character boundary, and the reader shows what is readable of a
  name some other writer cut mid-pair rather than throwing all of it
  away.
- **Sniffing a partition clamps to the device the way slicing does.**
  `capi::slice_on_device` clamps a partition that runs past the end of
  the device it was found on, because a truncated image or a stale table
  produces one and refusing takes away the one thing the user wants.
  `sniff` sized its read window from the partition's declared length and
  `read_at` is all-or-nothing, so `partitions_sniff` returned a short
  read for exactly the image the clamp exists for, on the same index
  where `partitions_open_slice` returned a working device. A partition
  beginning *past* the end of the device still has nothing to read and
  stays an error.
- **A commit no longer renumbers the disk.** A partition's slot in the
  on-disk table is its identity to everything above this crate — the `3`
  in `/dev/sda3`, the `s3` in `disk4s3` — and it was dropped on the way
  in and re-derived from vector position on the way out. A GPT with a
  hole in it is routine, so probe → any edit → commit compacted a sparse
  table into slots 0..n: nothing about the surviving partitions changed
  except their numbers, and every fstab entry, boot-loader config and
  bookmark that named one by number then pointed at a different volume,
  with the operation reporting success. `PartitionSet::remove` made it
  worse by shifting every later partition down one.

### Added

- `Partition::slot` — the table slot an entry came from, `None` for a
  partition not yet placed in one. The writers honour it, give the lowest
  free slot to a partition that has none, and refuse two partitions
  claiming the same slot.

### Changed

- **C ABI break.** `PartitionInfo` grows a `slot` field (`-1` when the
  entry has none) and four bytes of padding, so it is 88 bytes rather
  than 80. `include/partitions.h` is updated in the same commit and
  `tests/c_abi.rs` compiles the header against the Rust struct, so the
  two cannot drift. A C caller that reads `PartitionInfo` needs a
  recompile.

### Fixed

- **An MBR entry that is not a volume is no longer reported as one.**
  `mbr::parse` emitted every non-empty entry, including the two kinds
  that describe no filesystem: the `0x05` / `0x0F` extended-partition
  containers, whose contents are a linked list of EBRs, and the `0xEE`
  GPT-protective marker, which in a hybrid MBR comes back as a whole-disk
  partition overlapping every real one. Sniffing a container read an EBR
  and called it an unknown filesystem; slicing one handed a driver the
  chain.
- **The GPT writer no longer commits a table it cannot read back.** The
  ending-LBA derivation `(start + length) / SECTOR_SIZE - 1` was written
  inline at five sites; `mutation` had been fixed for the overflow it can
  carry and the other four had not. In release, where these crates ship
  with `overflow-checks` off, `write_gpt` accepted a partition whose span
  leaves a `u64` and wrote an entry with `ending_lba` below
  `starting_lba` — both CRCs valid, backup written, success reported, and
  the table unparseable by this crate and by anything else that checks
  the pair. In debug the same input panicked. The derivation now lives in
  one checked place and the two profiles agree.
- `validate_partition` bounds a partition's *start* against the last
  usable LBA, not only its end. Without that the only thing keeping an
  absurd start out of the table was the end check, which a wrapped end
  passes trivially.

### Added

- `mbr::EntryRole` and `mbr::entry_role`, naming what an MBR entry
  describes, and `mbr::parse_all_entries` for a caller that wants the
  table as it is on disk — a repair or inspection tool — where leaving an
  entry out would be its own kind of wrong answer.
- `Partition::sector_span`, the one checked derivation of a partition's
  first and last sector.
- A `test (release)` CI job. A guard against a wrapping computation
  passes in a debug `cargo test` for the wrong reason — the panic — while
  the behaviour it guards against is still live in the built library.

## [0.4.1] — 2026-09-06

### Fixed

- A partition table's own numbers no longer drive unchecked arithmetic.
  A GPT entry states a first and a last LBA, and both come off the disk;
  multiplying them out to a byte range could wrap in the release
  profile, where overflow-checks is off.
- An oversized partition is clamped to the device rather than refused.
  A table that describes a partition running past the end of the device
  it is on is ordinary — an image truncated after the fact has one — and
  refusing the whole table made the disk unreadable when the partition
  before it was intact.

## [0.4.0] — 2026-09-04

### Changed

- **One description of the GPT and MBR layouts.** The two table formats were
  each described in more than one place, and the copies had begun to disagree
  about field offsets. There is now a single description of each that the
  parser and the writer both read.
- **One sector size, and one MBR LBA ceiling.** Both values appeared as bare
  literals at several sites. The LBA ceiling in particular is the boundary
  where MBR stops being able to address a disk at all, so a copy that drifted
  would silently accept a table that cannot be written back.

## [0.3.4] — 2026-08-29

### Fixed

- **`include/partitions.h` restored to the ABI actually shipped.** The header
  had drifted from the real `PartitionInfo` layout, so a C consumer compiling
  against it read the wrong fields.
- The release workflow's toolchain now agrees with `rust-toolchain.toml`. It
  had been building the published artifact with a different compiler than the
  one the repo pins.

### Added

- `chore` tasks own this crate's build, and the code-review report is recorded
  in the repo.
- Sibling clones in CI are pinned to a tag, `Cargo.lock` is committed, and the
  gate commands pass `--locked`. A release built from a floating dependency is
  not reproducible.

## [0.3.3] — 2026-06-21

### Changed

- Pinned toolchain moves from 1.94.1 to 1.95.0, in lockstep with the rest of
  the family.

## [0.3.2] — 2026-05-31

### Fixed

- A device reporting `device_size_bytes == 0` no longer divides by it.

### Added

- Tests for `partitions_sniff_device`.

## [0.3.1] — 2026-05-31

### Added

- **`partitions_sniff_device`**, for detecting a filesystem on a whole device
  that has no partition table at all — the superfloppy case.

## [0.3.0] — 2026-05-15

### Added

- The MBR active flag and GPT partition attributes are exposed, with
  `is_bootable()` over them.

## [0.2.0] — 2026-05-12

### Added

- CI (test, fmt, clippy) and a release-on-tag pipeline using trusted
  publishing.

### Changed

- `am-fs-core` dependency moves to 0.2.

## [0.1.0] — 2026-05-08

### Added

- Initial release: MBR and GPT partition-table probing.

[Unreleased]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.9.0...HEAD
[0.9.0]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.8.0...v0.9.0
[0.8.0]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.7.1...v0.8.0
[0.7.1]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.7.0...v0.7.1
[0.7.0]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.6.1...v0.7.0
[0.6.1]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.6.0...v0.6.1
[0.6.0]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.5.1...v0.6.0
[0.5.1]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.5.0...v0.5.1
[0.5.0]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.4.1...v0.5.0
[0.4.1]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.4.0...v0.4.1
[0.4.0]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.3.4...v0.4.0
[0.3.4]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.3.3...v0.3.4
[0.3.3]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.3.2...v0.3.3
[0.3.2]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.3.1...v0.3.2
[0.3.1]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.3.0...v0.3.1
[0.3.0]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.2.0...v0.3.0
[0.2.0]: https://github.com/antimatter-studios/rust-disk-partitions/compare/v0.1.0...v0.2.0
[0.1.0]: https://github.com/antimatter-studios/rust-disk-partitions/releases/tag/v0.1.0
