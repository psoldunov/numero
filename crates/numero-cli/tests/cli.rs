//! Command-line behavior through the built binary.

use std::io::Write;
use std::process::{Command, Output, Stdio};

/// Runs Numero with the given arguments, environment overrides and stdin text,
/// returning the child's status and captured output.
fn run(args: &[&str], env: &[(&str, &str)], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_numero"))
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start numero");
    child
        .stdin
        .take()
        .expect("stdin pipe")
        .write_all(input.as_bytes())
        .expect("write input");
    child.wait_with_output().expect("wait for numero")
}

#[test]
fn help_succeeds_on_stdout() {
    for flag in ["-h", "--help"] {
        let output = run(&[flag], &[], "");
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(String::from_utf8_lossy(&output.stdout).starts_with("usage: numero"));
    }
}

#[test]
fn carriage_returns_do_not_affect_output() {
    let output = run(&["--no-extensions"], &[], "1+1\r\n2\r\n");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1+1  │ 2\n2    │ 2\nTotal  │ 4\n"
    );
}

#[test]
fn the_first_nonempty_locale_is_used() {
    let output = run(
        &["--no-extensions"],
        &[
            ("LC_ALL", ""),
            ("LC_MESSAGES", "es_ES.UTF-8"),
            ("LANG", "C"),
        ],
        "5 millas in km\n",
    );
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("│ 8.05 km"));
}

#[test]
fn colon_prefixed_tz_overrides_the_system_zone() {
    let output = run(
        &["--no-extensions"],
        &[("TZ", ":Asia/Tokyo"), ("LC_ALL", "C")],
        "fromunix(0)\n",
    );
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("│ 1/1/70, 9:00 AM"));
}

#[test]
fn closed_stdout_is_successful() {
    let mut child = Command::new(env!("CARGO_BIN_EXE_numero"))
        .arg("--no-extensions")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start numero");
    drop(child.stdout.take());
    child
        .stdin
        .take()
        .expect("stdin pipe")
        .write_all("1 + 1\n".repeat(2400).as_bytes())
        .expect("write input");
    let output = child.wait_with_output().expect("wait for numero");
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
}
