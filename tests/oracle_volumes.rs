//! From a set of disks to the md arrays and LVM volumes on them, in one
//! call, against the kernel (#227).
//!
//! [`disk_partitions::volumes::scan`] is handed nothing but the images that
//! `scripts/make-md-oracle.sh` and `scripts/make-lvm-oracle.sh` had `mdadm`,
//! `lvm2` and `sfdisk` make. It must list every array and logical volume on
//! them, and each must read the bytes the kernel's own device returned.
//!
//! The fixtures need root, so the `oracle (external tools)` job builds them
//! before this test runs. When they are missing this test fails naming the
//! script; it does not skip.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use disk_partitions::md::{read_superblock, v1_checksum};
use disk_partitions::volumes::{self, Array, NamedDevice, Volume, VolumeGroup, Volumes};
use disk_partitions::{BlockRead, FileBlock, OwnedSlice};
use fs_core::layers::salvage::Extent;

fn oracle_dir(var: &str, kind: &str) -> PathBuf {
    let dir = std::env::var_os(var).map(PathBuf::from).unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tmp/{kind}-oracle"))
    });
    assert!(
        dir.is_dir(),
        "{0} does not exist. Build it first with `sudo scripts/make-{kind}-oracle.sh {0}` \
         (the `oracle (external tools)` job in .github/workflows/ci.yml does this). \
         This test does not skip.",
        dir.display()
    );
    dir
}

fn md_dir() -> PathBuf {
    oracle_dir("MD_ORACLE_DIR", "md")
}

fn lvm_dir(case: &str) -> PathBuf {
    oracle_dir("LVM_ORACLE_DIR", "lvm").join(case)
}

fn vg_name(dir: &Path) -> String {
    let path = dir.join("vg-name");
    let name = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    name.trim_end().to_owned()
}

/// `<stem>-<n>.img` for each n below `count` but `skip`, named `<stem>-<n>`.
fn images(dir: &Path, stem: &str, count: usize, skip: Option<usize>) -> Vec<NamedDevice> {
    (0..count)
        .filter(|&n| Some(n) != skip)
        .map(|n| {
            let name = format!("{stem}-{n}");
            let file = FileBlock::open(dir.join(format!("{name}.img"))).expect("open an image");
            NamedDevice::new(name, Arc::new(file))
        })
        .collect()
}

/// Every byte of `dev` is the kernel's.
fn same(what: &str, dev: &dyn BlockRead, expect: &Path) {
    let expect = fs::read(expect).unwrap_or_else(|e| panic!("{}: {e}", expect.display()));
    assert_eq!(
        dev.size_bytes(),
        expect.len() as u64,
        "{what}: size, ours vs the kernel's"
    );
    let mut got = vec![0u8; expect.len()];
    dev.read_at(0, &mut got)
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    if let Some(at) = got.iter().zip(&expect).position(|(a, b)| a != b) {
        panic!("{what}: first differing byte at {at}");
    }
}

fn nothing_refused(what: &str, found: &Volumes) {
    let refused: Vec<String> = found.refused.iter().map(|r| r.error.to_string()).collect();
    assert!(refused.is_empty(), "{what}: {refused:?}");
}

fn only_array<'a>(what: &str, found: &'a Volumes) -> &'a Array {
    nothing_refused(what, found);
    assert_eq!(found.arrays.len(), 1, "{what}: arrays");
    &found.arrays[0]
}

fn only_group<'a>(what: &str, found: &'a Volumes) -> &'a VolumeGroup {
    nothing_refused(what, found);
    assert_eq!(found.volume_groups.len(), 1, "{what}: volume groups");
    &found.volume_groups[0]
}

fn volume<'a>(group: &'a VolumeGroup, name: &str) -> &'a Volume {
    let listed: Vec<&str> = group.volumes.iter().map(|v| v.name.as_str()).collect();
    group
        .volumes
        .iter()
        .find(|v| v.name == name)
        .unwrap_or_else(|| panic!("{}: no {name} in {listed:?}", group.name))
}

/// (case, level, members) of every array the md script built.
fn md_cases() -> Vec<(PathBuf, String, usize)> {
    let mut out = Vec::new();
    for entry in fs::read_dir(md_dir()).unwrap() {
        let dir = entry.unwrap().path();
        let Ok(spec) = fs::read_to_string(dir.join("case")) else {
            continue;
        };
        let field = |key: &str| {
            spec.split_whitespace()
                .find_map(|w| w.strip_prefix(key))
                .unwrap_or_else(|| panic!("{}: no {key} in {spec:?}", dir.display()))
                .to_owned()
        };
        out.push((
            dir.clone(),
            field("level="),
            field("members=").parse().unwrap(),
        ));
    }
    assert!(out.len() >= 40, "only {} md oracle cases", out.len());
    out.sort();
    out
}

/// `key : value` in an `mdadm --examine` dump.
fn examined(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (k, v) = line.split_once(" : ")?;
        (k.trim() == key).then(|| v.trim().to_owned())
    })
}

#[test]
fn md_alone_is_listed_and_reads_the_kernels_bytes() {
    let cases = md_cases();
    for (dir, level, members) in &cases {
        let what = dir.file_name().unwrap().to_string_lossy();
        let found = volumes::scan(images(dir, "member", *members, None));
        let array = only_array(&what, &found);
        assert_eq!(array.members.len(), *members, "{what}: members");
        assert!(array.missing.is_empty(), "{what}: {:?}", array.missing);
        let device = array
            .device
            .as_ref()
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(!device.is_degraded(), "{what}: no member is missing");
        same(&what, device, &dir.join("array.bin"));

        // mdadm's name for a 1.x array, less the note it adds about hosts.
        let text = fs::read_to_string(dir.join("member-0.examine")).unwrap();
        if let Some(name) = examined(&text, "Name") {
            assert_eq!(array.name, name.split("  (").next().unwrap(), "{what}");
        }

        // Members placed end to end say which of them holds a byte; a
        // DeviceMap cannot describe a stripe, a mirror or parity.
        assert_eq!(device.device_map().is_some(), level == "linear", "{what}");
        if let Some(map) = device.device_map() {
            assert_eq!(map.devices.len(), *members, "{what}");
            for (slot, span) in map.devices.iter().enumerate() {
                assert!(span.name.contains(&format!("member-{slot}")), "{what}");
                let held = map.locate(Extent::new(span.span.offset, 1)).unwrap();
                assert_eq!(held[0].device as usize, slot, "{what}");
            }
        }
    }
    println!("volumes oracle: {} md arrays match the kernel", cases.len());
}

#[test]
fn an_array_missing_a_member_opens_degraded_or_names_what_is_missing() {
    let (mut degraded, mut refused) = (0, 0);
    for (dir, level, members) in md_cases() {
        let what = format!("{} without slot 0", dir.display());
        let found = volumes::scan(images(&dir, "member", members, Some(0)));
        let array = only_array(&what, &found);
        assert_eq!(array.missing, [0], "{what}");
        match &array.device {
            Ok(device) => {
                assert!(device.is_degraded(), "{what}: says it is degraded");
                same(&what, device, &dir.join("array.bin"));
                degraded += 1;
            }
            Err(e) => {
                assert!(level == "0" || level == "linear", "{what}: {e}");
                let text = e.to_string();
                assert!(text.contains(&array.name), "{what}: {text}");
                assert!(text.contains("slot 0"), "{what}: {text}");
                refused += 1;
            }
        }
    }
    assert!(refused >= 5, "only {refused} arrays without redundancy");
    println!("volumes oracle: {degraded} degraded arrays match the kernel, {refused} are refused");
}

#[test]
fn lvm_alone_lists_every_volume_with_the_kernels_bytes() {
    for (case, pvs, names) in [
        ("linear", 1, &["a", "b"][..]),
        ("striped", 3, &["s"]),
        ("two-mdas", 2, &["m"]),
        ("raid", 5, &["r1", "r5", "r6", "r10", "m1"]),
        ("thin", 2, &["t", "snap"]),
    ] {
        let dir = lvm_dir(case);
        let found = volumes::scan(images(&dir, "pv", pvs, None));
        let group = only_group(case, &found);
        assert_eq!(group.name, vg_name(&dir));
        assert_eq!(group.members.len(), pvs, "{case}");
        // The hidden sub-volumes under a raid or thin volume are not listed.
        let expected = names.len() + usize::from(case == "thin");
        assert_eq!(group.volumes.len(), expected, "{case}: {group:?}");
        for name in names {
            let what = format!("{case}/{name}");
            let device = volume(group, name).device.as_ref();
            let device = device.unwrap_or_else(|e| panic!("{what}: {e}"));
            same(&what, device, &dir.join(format!("{name}.bin")));
            let joined = matches!(case, "linear" | "two-mdas");
            assert_eq!(device.device_map().is_some(), joined, "{what}");
        }
        if case == "thin" {
            let pool = volume(group, "pool").device.as_ref().unwrap_err();
            assert!(pool.to_string().contains("thin pool"), "{pool}");
        }
    }
    println!("volumes oracle: every volume of five groups matches the kernel");
}

#[test]
fn lvm_on_md_in_gpt_partitions_reads_with_and_without_a_disk() {
    for (case, disks, skips) in [
        ("synology", 3, [None, Some(0), Some(2)]),
        ("shr", 4, [None, Some(0), Some(3)]),
    ] {
        let dir = lvm_dir(case);
        for skip in skips {
            let what = format!("{case} without {skip:?}");
            let found = volumes::scan(images(&dir, "disk", disks, skip));
            let group = only_group(&what, &found);
            assert_eq!(found.arrays.len(), 2, "{what}: arrays");
            assert_eq!(group.name, vg_name(&dir), "{what}");
            let lv = volume(group, "lv").device.as_ref().unwrap();
            same(&what, lv, &dir.join("lv.bin"));
            let hurt = found
                .arrays
                .iter()
                .filter(|a| a.device.as_ref().unwrap().is_degraded())
                .count();
            // The first two shr disks are in only one of its two arrays.
            let expect = match (case, skip) {
                (_, None) => 0,
                ("shr", Some(0)) => 1,
                _ => 2,
            };
            assert_eq!(hurt, expect, "{what}: degraded arrays");
            if case == "synology" {
                let system = found.arrays.iter().find(|a| a.level == 1).unwrap();
                let system = system.device.as_ref().unwrap();
                same(&what, system, &dir.join("system.bin"));
            }
        }
    }
    println!("volumes oracle: LVM on md in GPT partitions matches the kernel");
}

#[test]
fn a_plain_partition_beside_members_stays_a_plain_partition() {
    let dir = lvm_dir("mixed");
    let before: Vec<Vec<u8>> = (0..2)
        .map(|n| fs::read(dir.join(format!("disk-{n}.img"))).unwrap())
        .collect();
    let found = volumes::scan(images(&dir, "disk", 2, None));
    let array = only_array("mixed", &found);
    let device = array.device.as_ref().unwrap();
    same("mixed/array", device, &dir.join("array.bin"));

    // Two plain partitions and the array, which holds nothing stacked.
    assert_eq!(found.others.len(), 3, "{:?}", found.others);
    for n in 0..2 {
        let name = format!("disk-{n} partition 1");
        let plain = found.others.iter().find(|d| d.name() == name);
        let plain = plain.unwrap_or_else(|| panic!("no {name} in {:?}", found.others));
        same(&name, plain, &dir.join(format!("plain-{n}.bin")));
    }

    // The volume runs from one PV onto the other, and the map says where.
    let group = only_group("mixed", &found);
    let span = volume(group, "span").device.as_ref().unwrap();
    same("mixed/span", span, &dir.join("span.bin"));
    let map = span.device_map().expect("end to end over two PVs");
    assert_eq!(map.devices.len(), 2);
    for (n, device) in map.devices.iter().enumerate() {
        let on = format!("disk-{n} partition 3");
        assert!(device.name.contains(&on), "{:?}", map.devices);
    }

    for (n, bytes) in before.iter().enumerate() {
        let after = fs::read(dir.join(format!("disk-{n}.img"))).unwrap();
        assert!(after == *bytes, "disk-{n} was written to");
    }
    println!("volumes oracle: plain partitions beside md and LVM match the kernel");
}

#[test]
fn a_missing_physical_volume_is_named_with_its_group() {
    for (case, stem, disks) in [("striped", "pv", 3), ("mixed", "disk", 2)] {
        let dir = lvm_dir(case);
        let found = volumes::scan(images(&dir, stem, disks, Some(1)));
        let group = only_group(case, &found);
        assert_eq!(group.missing.len(), 1, "{case}: {:?}", group.missing);
        let volume = &group.volumes[0];
        let error = volume.device.as_ref().unwrap_err().to_string();
        let gone = &group.missing[0];
        for part in [&vg_name(&dir), &volume.name, &gone.name, &gone.uuid] {
            assert!(error.contains(part.as_str()), "{case}: no {part}: {error}");
        }
    }
    println!("volumes oracle: a missing physical volume is named");
}

/// The members `mdadm` made, with the layout number changed to one nothing
/// defines and the checksum made right again.
#[test]
fn an_unsupported_layout_is_refused_by_name() {
    let dir = md_dir().join("raid5-ls-v1.2");
    let members = (0..4)
        .map(|n| {
            let mut image = fs::read(dir.join(format!("member-{n}.img"))).unwrap();
            let at = {
                let whole: Arc<dyn BlockRead> =
                    Arc::new(FileBlock::open(dir.join(format!("member-{n}.img"))).unwrap());
                let whole = OwnedSlice::new(whole.clone(), 0, whole.size_bytes());
                read_superblock(&whole).unwrap().unwrap().superblock_offset as usize
            };
            image[at + 76..at + 80].copy_from_slice(&99u32.to_le_bytes());
            // The checksum covers the fixed part and the role table.
            let roles = u32::from_le_bytes(image[at + 220..at + 224].try_into().unwrap());
            let sum = v1_checksum(&image[at..at + 256 + 2 * roles as usize]);
            image[at + 216..at + 220].copy_from_slice(&sum.to_le_bytes());
            NamedDevice::new(format!("member-{n}"), Arc::new(Memory(image)))
        })
        .collect();
    let found = volumes::scan(members);
    let array = only_array("layout 99", &found);
    let error = array.device.as_ref().unwrap_err().to_string();
    assert!(error.contains("unsupported"), "{error}");
    assert!(error.contains("RAID5 layout 99"), "{error}");
    assert!(error.contains(&array.name), "{error}");
    assert!(found.others.is_empty(), "no member passes for a plain disk");
    println!("volumes oracle: an unsupported layout is refused by name");
}

struct Memory(Vec<u8>);

impl BlockRead for Memory {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_core::Result<()> {
        let short = fs_core::Error::OutOfBounds {
            offset,
            len: buf.len() as u64,
            size: self.0.len() as u64,
        };
        let end = offset as usize + buf.len();
        buf.copy_from_slice(self.0.get(offset as usize..end).ok_or(short)?);
        Ok(())
    }

    fn size_bytes(&self) -> u64 {
        self.0.len() as u64
    }
}
