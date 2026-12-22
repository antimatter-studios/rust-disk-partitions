### Added

- **One call goes from a set of disks to the md arrays and LVM2 volumes on them.** `volumes::scan` takes whole disks, partitions or images in any order, walks MBR and GPT tables, assembles every `md` array, including nested ones, and opens every logical volume, on `md` or not. What is neither is returned as a plain device, and what is damaged or unsupported is returned with an error naming it.
- **An array or volume lying end to end over its members says which one holds a byte.** `Assembled::device_map` is rust-fs-core's `DeviceMap` for linear arrays and for logical volumes whose segments are each on one physical volume.
- **A logical volume says whether it is degraded and whether it is hidden.** `LogicalVolume::is_degraded` and `LogicalVolumeInfo::visible`.
