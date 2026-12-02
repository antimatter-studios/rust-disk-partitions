### Added

- **A crate that depends on this one alone can implement `BlockRead` and
  `BlockDevice`** (#200). `fs_core` is re-exported, so the `Result` and `Error`
  those traits name are `disk_partitions::fs_core::Result` and
  `disk_partitions::fs_core::Error`. Without it a consumer had to depend on the
  exact `rust-fs-core` version this crate uses. `rust-fs-core`'s types are part
  of this crate's public interface: moving to a `rust-fs-core` that breaks them
  is a breaking change here too.
