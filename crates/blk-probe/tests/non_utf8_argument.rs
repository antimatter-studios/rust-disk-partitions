//! A non-UTF-8 argument is an argument error, not a panic (#221).
//!
//! On Unix a path is arbitrary bytes, so a caller can pass a path that is not
//! valid UTF-8. Collecting arguments with `std::env::args()` panicked on it
//! and exited 101, outside the published exit-code table, before `--version`
//! or `--help` was even considered. A non-UTF-8 path is rejected as an
//! argument error: exit 1, one `blk.probe:` diagnostic on stderr, nothing on
//! stdout. `--version` and help still answer and exit 0 with a non-UTF-8
//! argument anywhere on the line.

#![cfg(unix)]

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStringExt;
use std::process::{Command, Output};

fn invalid_path() -> OsString {
    OsString::from_vec(b"bad-\xff-path".to_vec())
}

fn run(args: &[&OsStr]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_blk_probe"))
        .args(args)
        .output()
        .expect("run blk_probe")
}

#[test]
fn a_non_utf8_path_is_an_argument_error_not_a_panic() {
    let path = invalid_path();
    let out = run(&[path.as_os_str()]);
    assert_eq!(
        out.status.code(),
        Some(1),
        "a non-UTF-8 path must be an argument error; stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        out.stdout.is_empty(),
        "a rejected path wrote to stdout: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        !stderr.contains("panicked"),
        "a non-UTF-8 path panicked: {stderr}"
    );
    let lines: Vec<&str> = stderr.lines().collect();
    assert_eq!(
        lines.len(),
        1,
        "expected a single blk.probe diagnostic, got: {stderr}"
    );
    assert!(
        lines[0].starts_with("blk.probe:"),
        "the diagnostic does not start with blk.probe: {stderr}"
    );
    assert!(
        lines[0].contains("not valid UTF-8"),
        "the diagnostic does not say the path is not valid UTF-8: {stderr}"
    );
    assert!(
        stderr.ends_with('\n'),
        "the diagnostic is not newline-terminated: {stderr:?}"
    );
}

#[test]
fn version_answers_with_a_non_utf8_argument_on_the_line() {
    let expected = format!(
        "blk.probe ({}) {}\n",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    );
    let path = invalid_path();
    for args in [
        [path.as_os_str(), OsStr::new("--version")],
        [OsStr::new("--version"), path.as_os_str()],
    ] {
        let out = run(&args);
        assert_eq!(
            out.status.code(),
            Some(0),
            "--version exited {:?}; stderr: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&out.stdout), expected);
        assert!(
            out.stderr.is_empty(),
            "--version wrote to stderr: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[test]
fn help_answers_with_a_non_utf8_argument_on_the_line() {
    let path = invalid_path();
    for flag in ["-h", "--help"] {
        for args in [
            [path.as_os_str(), OsStr::new(flag)],
            [OsStr::new(flag), path.as_os_str()],
        ] {
            let out = run(&args);
            assert_eq!(
                out.status.code(),
                Some(0),
                "{flag} exited {:?}; stderr: {}",
                out.status,
                String::from_utf8_lossy(&out.stderr)
            );
            let stdout = String::from_utf8_lossy(&out.stdout);
            assert!(
                stdout.contains("usage: blk.probe"),
                "{flag} wrote no usage to stdout: {stdout}"
            );
            assert!(
                out.stderr.is_empty(),
                "{flag} wrote to stderr: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
}
