//! `blk.probe --container=raw` forces a raw image when auto-detection would
//! choose a container, and the published usage names `raw` among the accepted
//! kinds (#220).
//!
//! The image here is the MBR corpus image with the qcow2 magic written over
//! its first four bytes. Auto-detection therefore chooses qcow2 and its reader
//! refuses the file, while `--container=raw` skips the reader and finds the
//! same MBR table in the bytes at offset 0. Both are run through the built
//! binary because the argument, the output and the exit code are the contract
//! a caller sees.

use std::path::PathBuf;
use std::process::{Command, Output};

fn run(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_blk_probe"))
        .args(args)
        .output()
        .expect("run blk_probe")
}

fn image_looking_like_qcow2() -> PathBuf {
    let mut bytes =
        std::fs::read(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("fuzz/corpus/probe/mbr.img"))
            .expect("read the mbr corpus image");
    assert!(bytes.len() >= 512, "the mbr corpus image has a sector");
    bytes[..4].copy_from_slice(b"QFI\xfb");

    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("container_raw");
    std::fs::create_dir_all(&dir).expect("create the container_raw fixture directory");
    let path = dir.join("qcow2-magic-mbr.img");
    std::fs::write(&path, bytes).expect("write the qcow2-magic mbr fixture");
    path
}

#[test]
fn explicit_raw_probes_an_image_auto_detection_treats_as_a_container() {
    let path = image_looking_like_qcow2();
    let path = path.to_str().expect("the fixture path is UTF-8");

    let auto = run(&[path]);
    assert_eq!(
        auto.status.code(),
        Some(2),
        "auto-detection did not hand the qcow2 magic to its reader; stderr: {}",
        String::from_utf8_lossy(&auto.stderr)
    );
    assert!(
        String::from_utf8_lossy(&auto.stderr).contains("qcow2"),
        "auto-detection did not choose qcow2: {}",
        String::from_utf8_lossy(&auto.stderr)
    );
    assert!(
        auto.stdout.is_empty(),
        "a refused container wrote to stdout: {}",
        String::from_utf8_lossy(&auto.stdout)
    );

    let raw = run(&[path, "--container=raw"]);
    assert_eq!(
        raw.status.code(),
        Some(0),
        "--container=raw failed; stderr: {}",
        String::from_utf8_lossy(&raw.stderr)
    );
    assert!(
        raw.stderr.is_empty(),
        "--container=raw wrote to stderr: {}",
        String::from_utf8_lossy(&raw.stderr)
    );
    let stdout = String::from_utf8_lossy(&raw.stdout);
    assert!(
        stdout.contains("\"container\":\"raw\""),
        "--container=raw did not report a raw container: {stdout}"
    );
    assert!(
        stdout.contains("\"table\":\"mbr\""),
        "--container=raw did not probe the raw bytes as an MBR disk: {stdout}"
    );
}

#[test]
fn usage_lists_raw_as_an_accepted_container() {
    let out = run(&["--help"]);
    assert_eq!(
        out.status.code(),
        Some(0),
        "--help exited {:?}; stderr: {}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("--container=qcow2|vhd|vhdx|vmdk|raw"),
        "--help usage omits raw from the accepted container kinds: {stdout}"
    );
}
