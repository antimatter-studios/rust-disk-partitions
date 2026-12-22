#[test]
fn the_workspace_uses_one_published_core_on_the_07_line() {
    let lock = include_str!("../Cargo.lock")
        .parse::<toml::Table>()
        .expect("parse Cargo.lock");
    let packages = lock["package"].as_array().expect("lockfile packages");
    let cores: Vec<_> = packages
        .iter()
        .filter(|package| package.get("name").and_then(toml::Value::as_str) == Some("rust-fs-core"))
        .collect();

    assert_eq!(
        cores.len(),
        1,
        "expected one rust-fs-core package: {cores:?}"
    );
    let core = cores[0];
    let version = core["version"].as_str().expect("core version");
    assert!(
        version.starts_with("0.7."),
        "expected core 0.7.x, got {version}"
    );
    assert_eq!(
        core.get("source").and_then(toml::Value::as_str),
        Some("registry+https://github.com/rust-lang/crates.io-index"),
        "the workspace must test the same published core that consumers resolve"
    );
}
