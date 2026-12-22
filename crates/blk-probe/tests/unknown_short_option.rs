//! An unknown single-dash option is an argument error, not a path (#222).
//!
//! The argument loop recognised only options starting with `--`, so `-x` fell
//! through to the positional path branch and was opened as a filename. That
//! reported an open error and exited 2 instead of rejecting the option with
//! exit 1.
//!
//! The binary is run because the exit code, stdout and stderr are its published
//! interface.

use std::process::Command;

#[test]
fn an_unknown_short_option_is_an_argument_error() {
    let out = Command::new(env!("CARGO_BIN_EXE_blk_probe"))
        .arg("-x")
        .output()
        .expect("run blk_probe");
    assert_eq!(
        out.status.code(),
        Some(1),
        "an unknown short option must be an argument error; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.is_empty(),
        "a rejected option wrote to stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(
        lines.first().copied(),
        Some("blk.probe: unknown flag: -x"),
        "expected an unknown-flag diagnostic on stderr, got: {stderr}"
    );
    assert!(
        stderr.ends_with('\n'),
        "the diagnostic is not newline-terminated: {stderr:?}"
    );
}
