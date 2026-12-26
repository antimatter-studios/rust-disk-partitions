//! The image readers' C ABI is compiled only when blk.probe asks for it
//! (#239).
//!
//! `blk.probe` calls `qcow2_open_on_device`, `vhd_open_on_device`,
//! `vhdx_open_on_device` and `vmdk_open_on_device` through `extern "C"`
//! declarations in `crates/blk-probe/src/lib.rs`, and links each reader crate
//! with `use img_* as _;`. rust-img-qcow2 0.9, rust-img-vhd 0.9,
//! rust-img-vhdx 0.9 and rust-img-vmdk 0.8 put that `capi` module behind an
//! `ffi` feature, as rust-fs-core 0.7 did for its own C ABI (#226). Without
//! the feature the crates still compile and link, but the four symbols are
//! absent, so the release tag's newest-sibling build fails at link time.
//!
//! The manifest is parsed as TOML, not scanned, so comments cannot satisfy
//! the guard.

use std::path::Path;

const IMAGE_CRATES: [&str; 4] = [
    "rust-img-qcow2",
    "rust-img-vhd",
    "rust-img-vhdx",
    "rust-img-vmdk",
];

#[test]
fn blk_probe_enables_each_image_readers_ffi_feature() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("crates/blk-probe/Cargo.toml");
    let manifest: toml::Table = std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
        .parse()
        .expect("crates/blk-probe/Cargo.toml parses as TOML");
    let deps = manifest
        .get("dependencies")
        .and_then(toml::Value::as_table)
        .expect("crates/blk-probe/Cargo.toml has [dependencies]");

    for name in IMAGE_CRATES {
        let dep = deps
            .get(name)
            .unwrap_or_else(|| panic!("blk.probe depends on {name}"));
        let features: Vec<&str> = dep
            .get("features")
            .and_then(toml::Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(toml::Value::as_str)
            .collect();
        assert!(
            features.contains(&"ffi"),
            "{name} is declared without the `ffi` feature ({features:?}); \
             its `*_open_on_device` C symbols are not compiled and blk_probe fails to link"
        );
    }
}
