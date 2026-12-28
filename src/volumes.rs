//! One call from a set of disks to the `md` arrays and LVM2 volumes on
//! them.
//!
//! [`scan`] takes whole disks, partitions or images, in any order, and does
//! what a Linux host does as it boots: it walks each partition table, groups
//! `md` members into arrays and assembles them, walks what the arrays hold,
//! groups physical volumes into volume groups, and opens every logical
//! volume. [`md`] and [`lvm`] do each step; this module runs them in order
//! and names what each device was found on.
//!
//! # Which device holds a byte
//!
//! An array or volume that lies end to end over its members (a linear array,
//! or a logical volume whose segments are each on one physical volume) is
//! read through rust-fs-core's [`JoinedSource`], and
//! [`Assembled::device_map`] is its [`DeviceMap`]. That map lists each
//! device once, as one run of the volume, so it cannot describe a stripe,
//! where a device's chunks recur, nor a mirror or parity, where a byte is on
//! several devices or on none. Those are read by [`MdArray`] and
//! [`LogicalVolume`], and have no map.
//!
//! # What is not walked
//!
//! A logical volume that is itself an `md` member or a physical volume.
//!
//! Read-only: every device here is a [`BlockRead`], which has no write.

use std::fmt;
use std::sync::Arc;

use fs_core::layers::{Device, DeviceMap, JoinedSource};

use crate::lvm::{self, LogicalVolume, LvmError};
use crate::md::{self, MdArray, MdError, MdGroup};
use crate::{BlockRead, Error, FsKind, OwnedSlice, TableKind};

/// Arrays of arrays are followed this deep: RAID0 over RAID1 is two. A
/// superblock that describes an array holding itself is stopped here.
const MAX_NESTING: usize = 4;

/// A device and the name it is reported by.
#[derive(Clone)]
pub struct NamedDevice {
    name: String,
    source: Arc<dyn BlockRead>,
}

impl NamedDevice {
    /// `source`, reported as `name`: a path, or whatever tells the caller's
    /// devices apart.
    pub fn new(name: impl Into<String>, source: Arc<dyn BlockRead>) -> Self {
        Self {
            name: name.into(),
            source,
        }
    }

    /// The name given, or for a device found by [`scan`] where it is:
    /// `"<disk> partition 2"`, `"md array <name>"`.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The device itself.
    pub fn source(&self) -> &Arc<dyn BlockRead> {
        &self.source
    }
}

impl fmt::Debug for NamedDevice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("NamedDevice").field(&self.name).finish()
    }
}

impl BlockRead for NamedDevice {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_core::Result<()> {
        self.source.read_at(offset, buf)
    }

    fn size_bytes(&self) -> u64 {
        self.source.size_bytes()
    }
}

/// An assembled array or an opened logical volume: a read-only device.
#[derive(Clone)]
pub struct Assembled {
    source: Arc<dyn BlockRead>,
    map: Option<DeviceMap>,
    degraded: bool,
}

impl Assembled {
    /// Which device holds each byte, when the devices lie end to end.
    /// `None` for anything striped, mirrored, with parity or thin: see the
    /// [module documentation](self).
    ///
    /// A run is one device of the map, named
    /// `"<device> from byte <start>"`; offsets within it count from there.
    pub fn device_map(&self) -> Option<&DeviceMap> {
        self.map.as_ref()
    }

    /// Whether a member or image is missing and is being read around. For a
    /// logical volume this is about its own images: an array beneath it
    /// says so for itself.
    pub fn is_degraded(&self) -> bool {
        self.degraded
    }

    /// The device, to share or to hand to a filesystem driver.
    pub fn source(&self) -> &Arc<dyn BlockRead> {
        &self.source
    }

    /// `runs` read end to end, each a device, its start there and its length.
    fn joined(runs: Vec<(&NamedDevice, u64, u64)>) -> fs_core::Result<Self> {
        let devices = runs
            .into_iter()
            .map(|(device, start, length)| {
                Device::declared(
                    format!("{} from byte {start}", device.name),
                    length,
                    OwnedSlice::new(device.source.clone(), start, length),
                )
            })
            .collect();
        let joined = JoinedSource::new(devices)?;
        Ok(Self {
            map: Some(joined.map().clone()),
            source: Arc::new(joined),
            degraded: false,
        })
    }
}

impl fmt::Debug for Assembled {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Assembled")
            .field("size", &self.size_bytes())
            .field("degraded", &self.degraded)
            .field("map", &self.map)
            .finish()
    }
}

impl BlockRead for Assembled {
    fn read_at(&self, offset: u64, buf: &mut [u8]) -> fs_core::Result<()> {
        self.source.read_at(offset, buf)
    }

    fn size_bytes(&self) -> u64 {
        self.source.size_bytes()
    }
}

/// Why a device, an array or a volume that is there cannot be read. Each
/// message names it.
#[derive(Debug)]
#[non_exhaustive]
pub enum VolumeError {
    /// `device` could not be read, or its partition table could not be.
    Device { device: String, source: Error },
    /// `device` is an `md` member whose superblock cannot be used.
    Member { device: String, source: MdError },
    /// The `md` array `array` cannot be assembled from the members found.
    Array {
        array: String,
        /// The members found, in the order `source` numbers them.
        members: Vec<String>,
        /// Slots of the array that no usable member fills.
        missing: Vec<u32>,
        source: MdError,
    },
    /// `device` is an LVM2 physical volume whose label or metadata cannot
    /// be used.
    PhysicalVolume { device: String, source: LvmError },
    /// `device` is an LVM2 physical volume, and no metadata on the devices
    /// given names it.
    UnclaimedPhysicalVolume { device: String },
    /// A logical volume cannot be opened.
    LogicalVolume {
        volume_group: String,
        volume: String,
        /// The physical volumes of the group that were not found.
        missing: Vec<MissingPv>,
        source: LvmError,
    },
    /// `device` is an `md` member inside more arrays than are followed.
    TooDeep { device: String },
}

impl fmt::Display for VolumeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            VolumeError::Device { device, source } => write!(f, "{device}: {source}"),
            VolumeError::Member { device, source } => write!(f, "md member {device}: {source}"),
            VolumeError::Array {
                array,
                members,
                missing,
                source,
            } => {
                write!(f, "md array {array}: {source}")?;
                for slot in missing {
                    write!(f, "; the member in slot {slot} is missing")?;
                }
                write!(f, " (found: {})", members.join(", "))
            }
            VolumeError::PhysicalVolume { device, source } => {
                write!(f, "LVM2 physical volume {device}: {source}")
            }
            VolumeError::UnclaimedPhysicalVolume { device } => write!(
                f,
                "LVM2 physical volume {device}: no volume group on the devices given names it"
            ),
            VolumeError::LogicalVolume {
                volume_group,
                volume,
                missing,
                source,
            } => {
                write!(
                    f,
                    "volume group {volume_group}, logical volume {volume}: {source}"
                )?;
                for pv in missing {
                    write!(
                        f,
                        "; the group's physical volume {} ({}) is missing",
                        pv.name, pv.uuid
                    )?;
                }
                Ok(())
            }
            VolumeError::TooDeep { device } => write!(
                f,
                "unsupported: {device} is an md member nested in more than {MAX_NESTING} arrays"
            ),
        }
    }
}

impl std::error::Error for VolumeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            VolumeError::Device { source, .. } => Some(source),
            VolumeError::Member { source, .. } | VolumeError::Array { source, .. } => Some(source),
            VolumeError::PhysicalVolume { source, .. }
            | VolumeError::LogicalVolume { source, .. } => Some(source),
            VolumeError::UnclaimedPhysicalVolume { .. } | VolumeError::TooDeep { .. } => None,
        }
    }
}

/// An `md` array found by [`scan`].
#[derive(Debug)]
#[non_exhaustive]
pub struct Array {
    /// The array's name (`host:0`), or its UUID in hex when it has none, as
    /// metadata 0.90 never does.
    pub name: String,
    /// The array's UUID, in on-disk byte order.
    pub array_uuid: [u8; 16],
    /// RAID level as stored; -1 is linear.
    pub level: i32,
    /// The devices found that are members, usable or not.
    pub members: Vec<String>,
    /// Slots no usable member fills: absent, failed, or out of date.
    pub missing: Vec<u32>,
    /// The array, or why it cannot be read.
    pub device: Result<Assembled, VolumeError>,
}

/// A physical volume that a group's metadata names and no device given is.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct MissingPv {
    /// Its key in the metadata (`pv0`, `pv1`, ...).
    pub name: String,
    /// Its UUID, dashes removed.
    pub uuid: String,
}

/// An LVM2 volume group found by [`scan`].
#[derive(Debug)]
#[non_exhaustive]
pub struct VolumeGroup {
    /// The group's name.
    pub name: String,
    /// Its UUID as the metadata writes it.
    pub id: String,
    /// The devices found that are its physical volumes.
    pub members: Vec<String>,
    /// Its physical volumes that were not found.
    pub missing: Vec<MissingPv>,
    /// Its logical volumes, less the hidden ones others are built on.
    pub volumes: Vec<Volume>,
}

/// A logical volume of a [`VolumeGroup`].
#[derive(Debug)]
#[non_exhaustive]
pub struct Volume {
    /// The volume's name.
    pub name: String,
    /// Its UUID as the metadata writes it.
    pub id: String,
    /// The volume, or why it cannot be read.
    pub device: Result<Assembled, VolumeError>,
}

/// A device that is there and could not be used, and why.
#[derive(Debug)]
#[non_exhaustive]
pub struct Refused {
    pub device: NamedDevice,
    pub error: VolumeError,
}

/// What [`scan`] found.
#[derive(Debug, Default)]
#[non_exhaustive]
pub struct Volumes {
    /// Every `md` array, readable or not.
    pub arrays: Vec<Array>,
    /// Every LVM2 volume group, with its logical volumes.
    pub volume_groups: Vec<VolumeGroup>,
    /// What is neither an `md` member nor a physical volume: plain
    /// partitions, disks with no partition table, and arrays with nothing
    /// stacked on them. A filesystem not in a logical volume is on one of
    /// these.
    pub others: Vec<NamedDevice>,
    /// Devices that hold something damaged or unsupported. None of them is
    /// in `others`, so none is taken for a filesystem.
    pub refused: Vec<Refused>,
}

impl Volumes {
    fn refuse(&mut self, device: NamedDevice, error: impl FnOnce(String) -> VolumeError) {
        let error = error(device.name.clone());
        self.refused.push(Refused { device, error });
    }
}

/// Find every `md` array and LVM2 volume on `devices`: whole disks,
/// partitions or images, in any order.
///
/// Nothing found stops the scan. An array or volume that cannot be read is
/// listed with the reason, and one that can be read without its missing
/// members opens and [says so](Assembled::is_degraded).
pub fn scan(devices: Vec<NamedDevice>) -> Volumes {
    let mut found = Volumes::default();
    let mut pieces = split(devices, &mut found);
    let mut stacked = Vec::new();
    for _ in 0..MAX_NESTING {
        let sorted = md::scan(pieces);
        for (device, source) in sorted.refused {
            found.refuse(device, |device| VolumeError::Member { device, source });
        }
        stacked.extend(sorted.others);
        let mut assembled = Vec::new();
        for group in sorted.arrays {
            let array = assemble(group);
            if let Ok(device) = &array.device {
                assembled.push(NamedDevice::new(
                    format!("md array {}", array.name),
                    device.source.clone(),
                ));
            }
            found.arrays.push(array);
        }
        pieces = split(assembled, &mut found);
        if pieces.is_empty() {
            break;
        }
    }
    // Arrays were still turning up at the last level.
    let deepest = md::scan(pieces);
    stacked.extend(deepest.others);
    let members = deepest.arrays.into_iter().flat_map(|group| group.members);
    for device in members.chain(deepest.refused.into_iter().map(|(device, _)| device)) {
        found.refuse(device, |device| VolumeError::TooDeep { device });
    }

    let sorted = lvm::scan(stacked);
    found.others = sorted.others;
    for (device, source) in sorted.refused {
        found.refuse(device, |device| VolumeError::PhysicalVolume {
            device,
            source,
        });
    }
    for device in sorted.unclaimed {
        found.refuse(device, |device| VolumeError::UnclaimedPhysicalVolume {
            device,
        });
    }
    for group in sorted.volume_groups {
        found.volume_groups.push(open_volumes(group));
    }
    found
}

/// Each device's partitions, or the device whole when it has none.
fn split(devices: Vec<NamedDevice>, found: &mut Volumes) -> Vec<NamedDevice> {
    let mut pieces = Vec::new();
    for device in devices {
        match partitions(&device) {
            Ok(Some(partitions)) => pieces.extend(partitions),
            Ok(None) => pieces.push(device),
            Err(source) => found.refuse(device, |device| VolumeError::Device { device, source }),
        }
    }
    pieces
}

/// `disk`'s partitions, or `None` when it is to be taken whole.
fn partitions(disk: &NamedDevice) -> crate::Result<Option<Vec<NamedDevice>>> {
    // A damaged superblock or label counts as one: the scans refuse the
    // device by name, and no partition table is read out of it.
    let whole = md::read_superblock(disk);
    let (kind, table) = match crate::probe(disk) {
        Ok(found) => found,
        Err(Error::NoPartitionTable) => return Ok(None),
        // What is left of a table that a member or label overwrote.
        Err(_) if !matches!(whole, Ok(None)) => return Ok(None),
        Err(_) if !matches!(lvm::read_pv_label(disk), Ok(None)) => return Ok(None),
        Err(e) => return Err(e),
    };
    // The boot sector of a FAT or NTFS volume ends in the MBR's signature,
    // and its code is where the MBR's entries would be.
    if kind == TableKind::Mbr && holds_boot_sector_filesystem(disk)? {
        return Ok(None);
    }
    let mut pieces: Vec<(u64, NamedDevice)> = Vec::new();
    if kind == TableKind::Mbr {
        let mut sector = [0u8; crate::SECTOR_SIZE_USIZE];
        disk.read_at(0, &mut sector)?;
        let all = crate::mbr::parse_all_entries(&sector, disk.source.size_bytes())?;
        for (i, p) in all.into_iter().enumerate() {
            let number = p.slot.map_or(i as u64, u64::from) + 1;
            let extended = matches!(
                p.kind,
                crate::PartitionKind::Mbr { type_byte, .. }
                    if crate::mbr::entry_role(type_byte)
                        == crate::mbr::EntryRole::ExtendedContainer
            );
            if extended {
                let before = pieces.len();
                walk_extended(disk, p.start, p.length, &mut pieces);
                if pieces.len() == before {
                    push_piece(disk, number, p.start, p.length, &mut pieces);
                }
            } else {
                push_piece(disk, number, p.start, p.length, &mut pieces);
            }
        }
    } else {
        for (i, p) in table.iter().enumerate() {
            let number = p.slot.map_or(i as u64, u64::from) + 1;
            push_piece(disk, number, p.start, p.length, &mut pieces);
        }
    }
    if pieces.is_empty() {
        return Ok(None);
    }
    // Metadata 0.90 and 1.0 is near the end of the member. On a whole-disk
    // member the table is the array's own first bytes; but the superblock of
    // a last partition can be where the whole disk's would be, and then the
    // partition is the member. It lies inside that partition only then,
    // since an array ends before its superblock.
    if let Ok(Some(whole)) = whole {
        let in_a_partition = pieces.iter().any(|(start, piece)| {
            matches!(md::read_superblock(piece), Ok(Some(sb))
                if start + sb.superblock_offset == whole.superblock_offset)
        });
        if !in_a_partition {
            return Ok(None);
        }
    }
    Ok(Some(pieces.into_iter().map(|(_, piece)| piece).collect()))
}

/// Most logical partitions an MBR extended chain may hold. A real chain
/// is far shorter; this bounds a cycle a corrupt link could make.
const MAX_LOGICAL_PARTITIONS: usize = 128;

/// A partition slice of `disk`, reported by `number` (one-based).
fn push_piece(
    disk: &NamedDevice,
    number: u64,
    start: u64,
    length: u64,
    pieces: &mut Vec<(u64, NamedDevice)>,
) {
    let slice = OwnedSlice::new(disk.source.clone(), start, length);
    let name = format!("{} partition {number}", disk.name);
    pieces.push((start, NamedDevice::new(name, Arc::new(slice))));
}

/// The logical partitions in the MBR extended container starting at
/// `start`. Each EBR names its own partition relative to itself and the
/// next EBR relative to the container; logical partitions are numbered
/// from 5, as Linux numbers them.
fn walk_extended(
    disk: &NamedDevice,
    start: u64,
    length: u64,
    pieces: &mut Vec<(u64, NamedDevice)>,
) {
    let base = start / crate::SECTOR_SIZE;
    let end = base + length / crate::SECTOR_SIZE;
    let mut visited: Vec<u64> = Vec::new();
    let mut next = Some(base);
    let mut number = 5u64;
    let mut sector = [0u8; crate::SECTOR_SIZE_USIZE];
    while let Some(lba) = next {
        if visited.len() >= MAX_LOGICAL_PARTITIONS
            || visited.contains(&lba)
            || lba < base
            || lba >= end
        {
            break;
        }
        visited.push(lba);
        let Some(offset) = lba.checked_mul(crate::SECTOR_SIZE) else {
            break;
        };
        if disk.read_at(offset, &mut sector).is_err() || sector[510..512] != [0x55, 0xaa] {
            break;
        }
        let entry = 446;
        let field = |at: usize| {
            u64::from(u32::from_le_bytes(
                sector[at..at + 4].try_into().expect("four bytes"),
            ))
        };
        let type_byte = sector[entry + 4];
        let count = field(entry + 12);
        if crate::mbr::entry_role(type_byte) == crate::mbr::EntryRole::Volume && count != 0 {
            let Some(partition_lba) = lba.checked_add(field(entry + 8)) else {
                break;
            };
            push_piece(
                disk,
                number,
                partition_lba * crate::SECTOR_SIZE,
                count * crate::SECTOR_SIZE,
                pieces,
            );
            number += 1;
        }
        let link = entry + 16;
        let link_type = sector[link + 4];
        next = (crate::mbr::entry_role(link_type) == crate::mbr::EntryRole::ExtendedContainer
            && field(link + 12) != 0)
            .then(|| base + field(link + 8));
    }
}

/// Whether byte 0 of `disk` starts a filesystem that keeps its boot code
/// where an MBR keeps its entries.
fn holds_boot_sector_filesystem(disk: &NamedDevice) -> crate::Result<bool> {
    let mut sector = [0u8; crate::SECTOR_SIZE_USIZE];
    disk.read_at(0, &mut sector)?;
    Ok(matches!(
        crate::sniff::classify(&sector),
        FsKind::Ntfs | FsKind::ExFat | FsKind::Fat32 | FsKind::Fat16
    ))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn assemble(group: MdGroup<NamedDevice>) -> Array {
    let lead = &group.superblock;
    let name = if lead.name.is_empty() {
        hex(&group.array_uuid)
    } else {
        lead.name.clone()
    };
    let filled: Vec<u32> = group
        .members
        .iter()
        .filter_map(|member| md::read_superblock(member).ok().flatten())
        .filter_map(|sb| sb.usable_slot(lead.events, lead.raid_disks))
        .collect();
    let missing: Vec<u32> = (0..lead.raid_disks)
        .filter(|slot| !filled.contains(slot))
        .collect();
    let members: Vec<String> = group.members.iter().map(|m| m.name.clone()).collect();
    let (array_uuid, level) = (group.array_uuid, lead.level);
    let device = group
        .assemble()
        .and_then(|array| Ok(array_device(array)?))
        .map_err(|source| VolumeError::Array {
            array: name.clone(),
            members: members.clone(),
            missing: missing.clone(),
            source,
        });
    Array {
        name,
        array_uuid,
        level,
        members,
        missing,
        device,
    }
}

fn array_device(array: MdArray<NamedDevice>) -> fs_core::Result<Assembled> {
    if let Some(runs) = array.end_to_end() {
        return Assembled::joined(runs);
    }
    Ok(Assembled {
        degraded: array.is_degraded(),
        source: Arc::new(array),
        map: None,
    })
}

fn open_volumes(group: lvm::VolumeGroupDevices<NamedDevice>) -> VolumeGroup {
    let vg = &group.volume_group;
    let missing: Vec<MissingPv> = vg
        .physical_volumes
        .iter()
        .filter(|pv| group.missing.contains(&pv.name))
        .map(|pv| MissingPv {
            name: pv.name.clone(),
            uuid: pv.uuid.clone(),
        })
        .collect();
    let volumes = vg
        .logical_volumes
        .iter()
        .filter(|lv| lv.visible)
        .map(|lv| Volume {
            name: lv.name.clone(),
            id: lv.id.clone(),
            device: open_volume(&group.devices, &lv.name).map_err(|source| {
                VolumeError::LogicalVolume {
                    volume_group: vg.name.clone(),
                    volume: lv.name.clone(),
                    missing: missing.clone(),
                    source,
                }
            }),
        })
        .collect();
    VolumeGroup {
        name: vg.name.clone(),
        id: vg.id.clone(),
        members: group.devices.iter().map(|d| d.name.clone()).collect(),
        missing,
        volumes,
    }
}

fn open_volume(devices: &[NamedDevice], name: &str) -> Result<Assembled, LvmError> {
    // Two copies of one physical volume may have parted since they were
    // the same, and nothing here says which is current.
    let mut seen: Vec<(String, &str)> = Vec::new();
    for device in devices {
        let Some(label) = lvm::read_pv_label(device)? else {
            continue;
        };
        if let Some((uuid, first)) = seen.iter().find(|(uuid, _)| *uuid == label.uuid) {
            return Err(LvmError::Unsupported(format!(
                "{first} and {} are both physical volume {uuid}",
                device.name
            )));
        }
        seen.push((label.uuid, &device.name));
    }
    let volume = LogicalVolume::open(devices.to_vec(), name)?;
    if let Some(runs) = volume.end_to_end().filter(|runs| !runs.is_empty()) {
        let runs = runs
            .into_iter()
            .map(|(device, start, length)| (&devices[device], start, length))
            .collect();
        return Ok(Assembled::joined(runs)?);
    }
    Ok(Assembled {
        degraded: volume.is_degraded(),
        source: Arc::new(volume),
        map: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lvm::tests::{pv_image, uuid, vg_text};
    use crate::md::tests::{raid1_member, Mem};

    fn named(name: &str, bytes: Vec<u8>) -> NamedDevice {
        NamedDevice::new(name, Arc::new(Mem(bytes)))
    }

    /// `parts` one after another on a disk with an MBR, the last of them
    /// ending where the disk does.
    fn mbr_disk(parts: &[&[u8]]) -> Vec<u8> {
        let mut disk = vec![0u8; 64 * 1024];
        for (i, part) in parts.iter().enumerate() {
            let entry = 446 + 16 * i;
            let (start, sectors) = (disk.len() as u32 / 512, part.len() as u32 / 512);
            disk[entry + 4] = 0x83;
            disk[entry + 8..entry + 12].copy_from_slice(&start.to_le_bytes());
            disk[entry + 12..entry + 16].copy_from_slice(&sectors.to_le_bytes());
            disk.extend_from_slice(part);
        }
        disk[510..512].copy_from_slice(&[0x55, 0xaa]);
        disk
    }

    fn names(devices: &[NamedDevice]) -> Vec<&str> {
        devices.iter().map(NamedDevice::name).collect()
    }

    #[test]
    fn members_and_plain_partitions_on_one_disk_are_told_apart() {
        let member = raid1_member(7, 0, 1, 0x5a).0;
        let disk = mbr_disk(&[&[0u8; 65536], &member]);
        let found = scan(vec![named("sda", disk)]);
        assert!(found.refused.is_empty(), "{:?}", found.refused);
        assert_eq!(found.arrays.len(), 1);
        assert_eq!(found.arrays[0].members, ["sda partition 2"]);
        assert_eq!(found.arrays[0].missing, [1]);
        assert!(found.arrays[0].device.as_ref().unwrap().is_degraded());
        let array = format!("md array {}", found.arrays[0].name);
        assert_eq!(names(&found.others), ["sda partition 1", array.as_str()]);
    }

    /// A last partition's metadata 1.0 superblock, found from the disk's
    /// end as well, does not make the disk the member.
    #[test]
    fn a_superblock_at_the_end_of_the_last_partition_is_that_partitions() {
        let mut member = raid1_member(7, 0, 1, 0).0;
        let mut sb = member[4096..8192].to_vec();
        member.fill(0);
        let at = member.len() - 8192;
        sb[144..152].copy_from_slice(&(at as u64 / 512).to_le_bytes());
        sb[128..136].fill(0); // data_offset
        sb[80..88].copy_from_slice(&(at as u64 / 512).to_le_bytes()); // size
        sb[136..144].copy_from_slice(&(at as u64 / 512).to_le_bytes()); // data_size
        let sum = md::v1_checksum(&sb[..260]);
        sb[216..220].copy_from_slice(&sum.to_le_bytes());
        member[at..at + 4096].copy_from_slice(&sb);
        // Where the superblock says it is depends on the device it is on,
        // so only the partition's view of it is valid.
        let found = scan(vec![named("sda", mbr_disk(&[&member]))]);
        assert_eq!(found.arrays.len(), 1, "{found:?}");
        assert_eq!(found.arrays[0].members, ["sda partition 1"]);

        // The same member as a whole disk is the disk.
        let found = scan(vec![named("sdb", member)]);
        assert_eq!(found.arrays[0].members, ["sdb"]);
    }

    #[test]
    fn a_damaged_member_is_refused_and_not_taken_for_a_plain_disk() {
        let mut member = raid1_member(7, 0, 1, 0).0;
        member[4096 + 100] ^= 0xff;
        let found = scan(vec![named("sda", member)]);
        assert!(found.arrays.is_empty() && found.others.is_empty());
        let error = found.refused[0].error.to_string();
        assert!(error.starts_with("md member sda: "), "{error}");
    }

    #[test]
    fn a_physical_volume_given_twice_is_refused_by_name() {
        let lv = "\nroot {\nid = \"l\"\nstatus = [\"READ\", \"VISIBLE\"]\nsegment1 {\n\
                  start_extent = 0\nextent_count = 1\ntype = \"striped\"\nstripe_count = 1\n\
                  stripes = [\"pv0\", 0]\n}\n}\n\
                  hidden {\nid = \"h\"\nstatus = [\"READ\"]\nsegment1 {\n\
                  start_extent = 0\nextent_count = 1\ntype = \"striped\"\nstripe_count = 1\n\
                  stripes = [\"pv0\", 1]\n}\n}\n";
        let pv = pv_image(&uuid(0), &vg_text(1, lv), 512);
        let found = scan(vec![named("sda", pv.clone())]);
        let group = &found.volume_groups[0];
        assert_eq!(group.missing[0].name, "pv1");
        assert_eq!(group.volumes.len(), 1, "the hidden volume is not listed");
        let root = group.volumes[0].device.as_ref().unwrap();
        assert!(root.device_map().unwrap().devices[0]
            .name
            .starts_with("sda from byte "));

        let found = scan(vec![named("sda", pv.clone()), named("sdb", pv)]);
        let error = found.volume_groups[0].volumes[0]
            .device
            .as_ref()
            .unwrap_err();
        assert!(
            error.to_string().contains("sda and sdb are both"),
            "{error}"
        );
    }

    /// A logical partition in an MBR extended container is a partition,
    /// and the member inside it is found there rather than on the
    /// container's EBR sector.
    #[test]
    fn members_inside_an_mbr_extended_partition_are_found() {
        let members = [raid1_member(7, 0, 1, 0x5a).0, raid1_member(7, 1, 1, 0x5a).0];
        let sectors_each = members[0].len() as u64 / 512;
        let first_lba = 9u64;
        let second_ebr_lba = first_lba + sectors_each;
        let second_lba = second_ebr_lba + 8;
        let total = second_lba + sectors_each;
        let mut disk = vec![0u8; (total * 512) as usize];
        // Primary slot 0 is the extended container, starting at LBA 1.
        let mbr = 446;
        disk[mbr + 4] = 0x0f;
        disk[mbr + 8..mbr + 12].copy_from_slice(&1u32.to_le_bytes());
        disk[mbr + 12..mbr + 16].copy_from_slice(&((total - 1) as u32).to_le_bytes());
        disk[510..512].copy_from_slice(&[0x55, 0xaa]);
        // EBR 1 holds logical partition 5 and links to EBR 2.
        let ebr = 512usize;
        let at = ebr + 446;
        disk[at + 4] = 0x83;
        disk[at + 8..at + 12].copy_from_slice(&8u32.to_le_bytes());
        disk[at + 12..at + 16].copy_from_slice(&(sectors_each as u32).to_le_bytes());
        let at = at + 16;
        disk[at + 4] = 0x0f;
        disk[at + 8..at + 12].copy_from_slice(&((second_ebr_lba - 1) as u32).to_le_bytes());
        disk[at + 12..at + 16].copy_from_slice(&((total - second_ebr_lba) as u32).to_le_bytes());
        disk[ebr + 510..ebr + 512].copy_from_slice(&[0x55, 0xaa]);
        // EBR 2 holds logical partition 6.
        let ebr = (second_ebr_lba * 512) as usize;
        let at = ebr + 446;
        disk[at + 4] = 0x83;
        disk[at + 8..at + 12].copy_from_slice(&8u32.to_le_bytes());
        disk[at + 12..at + 16].copy_from_slice(&(sectors_each as u32).to_le_bytes());
        disk[ebr + 510..ebr + 512].copy_from_slice(&[0x55, 0xaa]);
        for (i, member) in members.iter().enumerate() {
            let lba = if i == 0 { first_lba } else { second_lba };
            let start = (lba * 512) as usize;
            disk[start..start + member.len()].copy_from_slice(member);
        }
        let found = scan(vec![named("sda", disk)]);
        assert!(found.refused.is_empty(), "{:?}", found.refused);
        assert_eq!(found.arrays.len(), 1, "{found:?}");
        assert_eq!(
            found.arrays[0].members,
            ["sda partition 5", "sda partition 6"]
        );
        assert!(found.arrays[0].missing.is_empty());
        assert!(
            found.arrays[0].device.is_ok(),
            "{:?}",
            found.arrays[0].device
        );
    }
}
