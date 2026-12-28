### Fixed

- **`volumes::scan` walks MBR extended partitions.** An md array or LVM2 physical volume inside a logical partition is found there, with the logical partitions numbered from 5 as Linux numbers them, rather than the extended container being passed over.
