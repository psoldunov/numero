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

/// Prints help to stdout and succeeds for both help flags.
#[test]
fn help_succeeds_on_stdout() {
    for flag in ["-h", "--help"] {
        let output = run(&[flag], &[], "");
        assert!(output.status.success());
        assert!(output.stderr.is_empty());
        assert!(String::from_utf8_lossy(&output.stdout).starts_with("usage: numero"));
    }
}

/// Evaluates CRLF input and prints the lines without carriage returns.
#[test]
fn carriage_returns_do_not_affect_output() {
    let output = run(&["--no-extensions"], &[], "1+1\r\n2\r\n");
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "1+1    │ 2\n2      │ 2\nTotal  │ 4\n"
    );
}

/// Skips an empty LC_ALL and uses the phrase table selected by LC_MESSAGES.
#[test]
fn the_first_nonempty_locale_is_used() {
    let output = run(
        &["--no-extensions"],
        &[
            ("LC_ALL", ""),
            ("LC_MESSAGES", "es_ES.UTF-8"),
            ("LC_NUMERIC", "C"),
            ("LANG", "C"),
        ],
        "5 millas in km\n",
    );
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("│ 8.05 km"));
}

/// Uses LC_ALL for numeric separators ahead of LC_NUMERIC and LANG.
#[test]
fn lc_all_overrides_the_numeric_locale() {
    let output = run(
        &["--no-extensions"],
        &[
            ("LC_ALL", "de_DE.UTF-8"),
            ("LC_NUMERIC", "C"),
            ("LANG", "C"),
        ],
        "1,5 + 2\n",
    );
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("│ 3,5"));
}

/// Uses the numeric region even when its vocabulary falls back to the base language.
#[test]
fn mexican_spanish_uses_a_decimal_point() {
    let output = run(
        &["--no-extensions"],
        &[("LC_ALL", "es_MX.UTF-8")],
        "1.5 + 2\n",
    );
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("│ 3.5"));
}

/// Uses LC_NUMERIC for parsing and grouping while LC_MESSAGES sets phrases.
#[test]
fn numeric_and_message_locales_are_independent() {
    let output = run(
        &["--no-extensions"],
        &[
            ("LC_ALL", ""),
            ("LC_NUMERIC", "de_DE.UTF-8"),
            ("LC_MESSAGES", "es_ES.UTF-8"),
            ("LANG", "C"),
        ],
        "1234,5 + 2\n5 millas in km\n",
    );
    assert!(output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("│ 1.236,5"));
    assert!(stdout.contains("│ 8,05 km"));
}

/// Accepts Swiss and French grouping marks when the platform locale is unavailable.
#[test]
fn localized_grouped_input_round_trips() {
    for (locale, amount, expected) in [
        ("de_CH.UTF-8", "1’234.5 + 2\n", "│ 1’236.5"),
        ("fr_FR.UTF-8", "1\u{202f}234,5 + 2\n", "│ 1\u{202f}236,5"),
    ] {
        let output = run(
            &["--no-extensions"],
            &[("LC_ALL", locale), ("PATH", "")],
            amount,
        );
        assert!(output.status.success());
        assert!(String::from_utf8_lossy(&output.stdout).contains(expected));
    }
}

/// Aligns result separators for fullwidth and combining characters.
#[test]
fn result_columns_align_by_terminal_width() {
    let output = run(
        &["--no-extensions"],
        &[("LC_ALL", "C")],
        "価格: 5\nprice: 5\ncafe\u{301}: 5\n",
    );
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "価格: 5   │ 5\nprice: 5  │ 5\ncafe\u{301}: 5   │ 5\nTotal     │ 15\n"
    );
}

/// Uses the zone named by TZ even when it begins with a colon.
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

/// Exits successfully without an error message when the stdout reader closes.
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

#[test]
fn tabs_expand_at_terminal_columns() {
    let output = run(
        &["--no-extensions"],
        &[("LC_ALL", "C")],
        "\t1\n価格\t2\nprice: 5\n",
    );
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "        1  │ 1\n価格    2  │ 2\nprice: 5   │ 5\nTotal      │ 8\n"
    );
}

#[test]
fn lc_time_sets_short_date_and_time_independently_of_vocabulary() {
    let output = run(
        &["--no-extensions"],
        &[
            ("LC_ALL", ""),
            ("LC_TIME", "de_DE.UTF-8"),
            ("LC_MESSAGES", "C"),
            ("TZ", "UTC"),
            ("LANG", "C"),
        ],
        "fromunix(0)\n",
    );
    assert!(output.status.success());
    assert!(String::from_utf8_lossy(&output.stdout).contains("│ 01.01.70, 00:00"));
}

#[test]
fn an_invalid_literal_displays_an_error_and_breaks_the_total() {
    let output = run(
        &["--no-extensions"],
        &[("LC_ALL", "C")],
        "100\n1e309 + 2\n3\n",
    );
    assert!(output.status.success());
    assert_eq!(
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .map(|line| line.split_once('│').expect("result separator").1.trim())
            .collect::<Vec<_>>(),
        ["100", "⚠", "3"]
    );
}

/// Checks the same size limit for streamed and named input.
#[test]
fn oversized_documents_are_rejected_from_a_file_or_stdin() {
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("oversized.txt");
    let mut file = std::fs::File::create(&path).expect("create input");
    file.write_all(b"#").expect("write header");
    file.set_len(8 * 1024 * 1024 + 1).expect("set input size");
    drop(file);
    let from_file = Command::new(env!("CARGO_BIN_EXE_numero"))
        .args(["--no-extensions"])
        .arg(&path)
        .output()
        .expect("run with input file");
    let from_stdin = Command::new(env!("CARGO_BIN_EXE_numero"))
        .args(["--no-extensions"])
        .stdin(std::fs::File::open(&path).expect("open input"))
        .output()
        .expect("run with stdin");
    std::fs::remove_file(path).expect("remove input");
    for output in [from_file, from_stdin] {
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(String::from_utf8_lossy(&output.stderr).contains("8388608 bytes"));
    }
}

/// Checks loader diagnostics and the first unit’s conversion after a conflict.
#[test]
fn extension_loading_reports_conflicting_unit_phrases() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("unit-conflict");
    std::fs::create_dir_all(&dir).expect("create extension directory");
    std::fs::write(
        dir.join("a.js"),
        "numi.addUnit({id: 'carton', phrases: 'cratesize', baseUnitId: 'm', ratio: 2});",
    )
    .expect("write first extension");
    std::fs::write(
        dir.join("b.js"),
        "numi.addUnit({id: 'crate', phrases: 'cratesize', baseUnitId: 'm', ratio: 5});",
    )
    .expect("write conflicting extension");
    let mut engine = numero_engine::Engine::default();
    let log = numero_extensions::load(&dir, &mut engine);
    std::fs::remove_dir_all(dir).expect("remove test extensions");
    assert!(
        log.errors()
            .any(|message| message.contains("addUnit \"crate\"")
                && message.contains("unit phrase conflicts with unit")),
        "{log:?}"
    );
    let lines = engine.evaluate("1 cratesize in m");
    assert_eq!(lines[0].display.as_deref(), Some("2 m"));
}

#[test]
fn byte_order_mark_keeps_first_header_out_of_total() {
    let output = run(&["--no-extensions"], &[("LC_ALL", "C")], "\u{feff}# 2026 budget\n5\n");
    assert!(output.status.success());
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(!text.contains("2,026"));
    assert!(text.lines().last().unwrap().ends_with("│ 5"));
}
