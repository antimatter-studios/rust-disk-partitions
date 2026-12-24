### Changed

- **Breaking: the C ABI is behind an `ffi` feature that is off by default.** `disk_partitions::capi`, and rust-fs-core's `fs_core::ffi` under it, are compiled only when a consumer asks for `features = ["ffi"]`. A build of `libdisk_partitions.a` needs `--features ffi`; without it the archive has no C entry points. A Rust consumer no longer inherits the `#[no_mangle]` functions, so two versions in one program no longer define each symbol twice.
- **Breaking: `rust-fs-core` is 0.7.2.** The block-device traits in this crate's public API are that release's.
