//! Loading extensions from a temporary folder into an engine.

use std::time::{Duration, Instant};

use numero_engine::Engine;
use numero_extensions::{DEFAULT_FILE, DEFAULT_SOURCE, LoadLog, load};

/// Creates a temporary folder with the given relative paths and script sources.
fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    for (name, source) in files {
        let path = dir.path().join(name);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("folders");
        }
        std::fs::write(path, source).expect("write");
    }
    dir
}

/// Loads the supplied scripts into a fresh engine and returns it with the log and folder.
fn loaded(files: &[(&str, &str)]) -> (Engine, LoadLog, tempfile::TempDir) {
    let dir = folder(files);
    let mut engine = Engine::default();
    let log = load(dir.path(), &mut engine);
    (engine, log, dir)
}

/// Evaluates one line in the given engine and returns its displayed result, if any.
fn result(engine: &Engine, line: &str) -> Option<String> {
    engine.evaluate(line).pop().and_then(|r| r.display)
}

/// Extracts the script names from the given startup log in load order.
fn loading_lines(log: &LoadLog) -> Vec<&str> {
    log.lines
        .iter()
        .filter_map(|l| l.strip_prefix("Loading "))
        .collect()
}

#[test]
fn seeds_default_js_into_a_missing_folder() {
    let root = tempfile::tempdir().expect("temp dir");
    let dir = root.path().join("numero").join("extensions");
    let mut engine = Engine::default();
    let log = load(&dir, &mut engine);
    let seeded = std::fs::read_to_string(dir.join(DEFAULT_FILE)).expect("seeded");
    assert_eq!(seeded, DEFAULT_SOURCE);
    assert!(seeded.contains("restart Numero"));
    assert_eq!(loading_lines(&log), ["Default.js"]);
    assert_eq!(log.errors().count(), 0, "{log:?}");
    assert_ne!(result(&engine, "zum(2;3)").as_deref(), Some("5"));
}

#[test]
fn keeps_an_existing_default_js() {
    let (_, _, dir) = loaded(&[("Default.js", "log('mine')")]);
    let kept = std::fs::read_to_string(dir.path().join(DEFAULT_FILE)).expect("read");
    assert_eq!(kept, "log('mine')");
}

#[test]
fn loads_every_js_file_recursively_in_sorted_order_in_one_context() {
    let (engine, log, _dir) = loaded(&[
        ("b.js", "shared.push('b'); log(shared.join(','));"),
        ("a.js", "var shared = ['a'];"),
        (
            "sub/deeper/c.js",
            "shared.push('c'); log(shared.join(','));",
        ),
        ("sub/a2.js", "shared.push('a2');"),
        ("notes.txt", "this is not javascript"),
        ("sub/readme.JSON", "{}"),
    ]);
    assert_eq!(
        loading_lines(&log),
        ["Default.js", "a.js", "b.js", "sub/a2.js", "sub/deeper/c.js"]
    );
    assert!(log.lines.contains(&"a,b".to_string()), "{log:?}");
    assert!(log.lines.contains(&"a,b,a2,c".to_string()), "{log:?}");
    assert_eq!(log.errors().count(), 0, "{log:?}");
    drop(engine);
}

#[test]
fn log_joins_its_arguments() {
    let (_, log, _dir) = loaded(&[("a.js", "log('x', 1, true); log();")]);
    let after = log
        .lines
        .iter()
        .skip_while(|l| *l != "Loading a.js")
        .skip(1)
        .collect::<Vec<_>>();
    assert_eq!(after, ["x 1 true", ""]);
}

#[test]
fn set_variable_with_numbers_and_value_dicts() {
    let (engine, log, _dir) = loaded(&[(
        "vars.js",
        r#"
        numi.setVariable("anothervar", 333);
        numi.setVariable("myvar", { "double": 5, "unitId": "USD" });
        numi.setVariable("len", { "decimal": "2", "unit": "km" });
        "#,
    )]);
    assert_eq!(log.errors().count(), 0, "{log:?}");
    assert_eq!(result(&engine, "anothervar + 1").as_deref(), Some("334"));
    assert_eq!(result(&engine, "myvar * 2").as_deref(), Some("$10"));
    assert_eq!(result(&engine, "len in m").as_deref(), Some("2,000 m"));
}

#[test]
fn engine_rejections_are_logged() {
    let (_, log, _dir) = loaded(&[(
        "bad.js",
        r#"
        numi.setVariable("x", { "double": 1, "unitId": "parsec" });
        numi.addUnit({ "id": "blob", "phrases": "blob", "baseUnitId": "USD", "format": "blob", "ratio": 1 });
        "#,
    )]);
    let errors: Vec<_> = log.errors().collect();
    assert_eq!(errors.len(), 2, "{log:?}");
    assert!(errors[0].contains("parsec"), "{errors:?}");
    assert!(errors[1].contains("blob"), "{errors:?}");
}

#[test]
fn add_unit_converts() {
    let (engine, log, _dir) = loaded(&[(
        "horse.js",
        r#"
        numi.addUnit({
            "id": "horse",
            "phrases": "horse, horses, hrs",
            "baseUnitId": "m",
            "format": "hrs",
            "ratio": 2.4,
            "internationalSymbol": "hrs",
        });
        "#,
    )]);
    assert_eq!(log.errors().count(), 0, "{log:?}");
    assert_eq!(result(&engine, "3 horses in m").as_deref(), Some("7.2 m"));
    assert_eq!(
        result(&engine, "10 m in horses").as_deref(),
        Some("4.17 hrs")
    );
}

#[test]
fn add_function_is_callable_from_a_document() {
    let (engine, log, _dir) = loaded(&[(
        "zum.js",
        r#"
        numi.addFunction({ "id": "zum", "phrases": "zum" }, function (values) {
            return { "double": values[0].double + values[1].double };
        });
        numi.addFunction({ "id": "twice", "phrases": "twice" }, function (values) {
            return values[0].double * 2;
        });
        numi.addFunction({ "id": "same", "phrases": "same" }, function (values) {
            const v = values[0];
            return { "double": v.double, "unitId": v.unitId };
        });
        numi.addFunction({ "id": "kind", "phrases": "kind" }, function (values) {
            return values.length * 100 + (values[0].type === "unit" ? 1 : 0);
        });
        "#,
    )]);
    assert_eq!(log.errors().count(), 0, "{log:?}");
    let lines = engine.evaluate("zum(2;3)\nzum(2; 3) * 2\ntwice(21)\nsame(3 km) in m\nkind(5 m)");
    let shown: Vec<_> = lines.into_iter().map(|r| r.display).collect();
    assert_eq!(
        shown,
        [
            Some("5".to_string()),
            Some("10".to_string()),
            Some("42".to_string()),
            Some("3,000 m".to_string()),
            Some("101".to_string()),
        ]
    );
}

#[test]
fn exceptions_in_functions_give_no_result() {
    let (engine, _, _dir) = loaded(&[(
        "throws.js",
        r#"
        numi.addFunction({ "id": "boom", "phrases": "boom" }, function () { throw new Error("no"); });
        numi.addFunction({ "id": "junk", "phrases": "junk" }, function () { return "text"; });
        "#,
    )]);
    assert_eq!(result(&engine, "boom(1)"), None);
    assert_eq!(result(&engine, "junk(1)"), None);
}

#[test]
fn exceptions_are_logged_with_line_numbers_and_later_files_still_load() {
    let (engine, log, _dir) = loaded(&[
        ("a.js", "\n\nundefinedThing();\n"),
        ("b.js", "var x = ;"),
        ("c.js", "\nnumi.addUnit({ \"id\": \"nope\" });"),
        ("d.js", "numi.setVariable('later', 7);"),
    ]);
    let errors: Vec<_> = log.errors().collect();
    assert_eq!(errors.len(), 3, "{log:?}");
    assert!(errors[0].starts_with("Error on line 3: "), "{errors:?}");
    assert!(errors[0].contains("undefinedThing"), "{errors:?}");
    assert!(errors[1].starts_with("Error on line 1: "), "{errors:?}");
    assert!(errors[2].starts_with("Error on line 2: "), "{errors:?}");
    assert!(errors[2].contains("baseUnitId"), "{errors:?}");
    assert_eq!(result(&engine, "later").as_deref(), Some("7"));
}

#[test]
fn a_runaway_load_is_stopped() {
    let (engine, log, _dir) = loaded(&[
        ("a.js", "while (true) {}"),
        ("b.js", "numi.setVariable('after', 1);"),
    ]);
    let errors: Vec<_> = log.errors().collect();
    assert_eq!(errors.len(), 1, "{log:?}");
    assert!(errors[0].contains("ran longer than"), "{errors:?}");
    assert_eq!(result(&engine, "after").as_deref(), Some("1"));
}

#[test]
fn a_timed_out_function_yields_no_result_rather_than_hanging() {
    let (engine, _, _dir) = loaded(&[(
        "slow.js",
        r#"
        numi.addFunction({ "id": "spin", "phrases": "spin" }, function () { while (true) {} });
        numi.addFunction({ "id": "zum", "phrases": "zum" }, function (v) { return v[0].double + v[1].double; });
        "#,
    )]);
    let started = Instant::now();
    let lines = engine.evaluate(&"spin(1)\n".repeat(20));
    assert!(lines.iter().all(|r| r.display.is_none()));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(result(&engine, "zum(2;3)").as_deref(), Some("5"));
}

/// Checks startup and evaluation time after warming the engine as the editor does.
#[test]
fn performance_budgets() {
    let source = r#"
        numi.addFunction({ "id": "zum", "phrases": "zum" }, function (v) {
            return { "double": v[0].double + v[1].double };
        });
        numi.addUnit({ "id": "horse", "phrases": "horse, horses", "baseUnitId": "m", "format": "hrs", "ratio": 2.4 });
        numi.setVariable("rate", 3);
    "#;
    let dir = folder(&[
        ("a.js", source),
        ("b.js", "log('b')"),
        ("c/d.js", "log('d')"),
    ]);
    let mut engine = Engine::default();
    let started = Instant::now();
    let log = load(dir.path(), &mut engine);
    let load_time = started.elapsed();
    assert_eq!(log.errors().count(), 0, "{log:?}");
    let document = (0..100)
        .map(|i| format!("zum({i}; 3)"))
        .collect::<Vec<_>>()
        .join("\n");
    let _ = engine.evaluate(&document);
    let started = Instant::now();
    let lines = engine.evaluate(&document);
    let eval_time = started.elapsed();
    assert_eq!(lines[99].display.as_deref(), Some("102"));
    let release = !cfg!(debug_assertions);
    eprintln!("load {load_time:?}, 100 calls {eval_time:?}");
    if release {
        assert!(load_time < Duration::from_millis(50), "{load_time:?}");
        assert!(eval_time < Duration::from_millis(20), "{eval_time:?}");
    } else {
        assert!(load_time < Duration::from_millis(500), "{load_time:?}");
        assert!(eval_time < Duration::from_millis(200), "{eval_time:?}");
    }
}

#[test]
fn engine_clones_share_the_functions() {
    let (engine, _, _dir) = loaded(&[(
        "zum.js",
        "numi.addFunction({ id: 'zum', phrases: 'zum, add2' }, v => v[0].double + v[1].double);",
    )]);
    let clone = engine.clone();
    drop(engine);
    assert_eq!(result(&clone, "add2(1;1)").as_deref(), Some("2"));
}

#[test]
fn script_logs_starting_with_error_are_plain_output() {
    let (_, log, _) = loaded(&[("a.js", "log('Errors: none');")]);
    assert!(log.lines.iter().any(|line| line == "Errors: none"));
    assert_eq!(log.errors().count(), 0);
}

#[test]
fn original_diagnostics_survive_display_log_edits() {
    let (_, mut log, _) = loaded(&[("a.js", "throw new Error('original');")]);
    let original = log.errors().next().expect("error").to_owned();
    log.lines.clear();
    log.lines.push("Error: unrelated display line".into());
    assert_eq!(log.errors().collect::<Vec<_>>(), [original.as_str()]);
}

#[test]
fn preferred_value_fields_take_precedence() {
    let (engine, log, _) = loaded(&[(
        "vars.js",
        "numi.setVariable('distance', {double: 3, decimal: 'ignore', unitId: 'km', unit: 5});",
    )]);
    assert_eq!(log.errors().count(), 0, "{log:?}");
    assert_eq!(result(&engine, "distance in m").as_deref(), Some("3,000 m"));
}

#[cfg(unix)]
#[test]
fn seeding_leaves_a_dangling_default_link_alone() {
    let root = tempfile::tempdir().expect("temp dir");
    let dir = root.path().join("extensions");
    std::fs::create_dir(&dir).expect("extensions folder");
    let target = root.path().join("missing.js");
    std::os::unix::fs::symlink(&target, dir.join(DEFAULT_FILE)).expect("link");
    let mut engine = Engine::default();
    let log = load(&dir, &mut engine);
    assert_eq!(log.errors().count(), 0, "{log:?}");
    assert!(!target.exists());
}

#[test]
fn repeated_short_calls_share_a_burst_budget() {
    let (engine, _, _) = loaded(&[(
        "timing.js",
        "numi.addFunction({id:'waitabit'}, () => { const end = Date.now() + 120; while (Date.now() < end) {} return 7; });",
    )]);
    let started = Instant::now();
    let lines = engine.evaluate(&"waitabit(1)\n".repeat(12));
    assert_eq!(lines[0].display.as_deref(), Some("7"));
    assert!(lines.iter().filter(|line| line.display.is_some()).count() <= 3);
    assert!(started.elapsed() < Duration::from_secs(1));
    numero_extensions::reset_evaluation_budget();
    assert_eq!(result(&engine, "waitabit(1)").as_deref(), Some("7"));
}

#[test]
fn startup_log_has_a_byte_limit() {
    let (engine, log, _) = loaded(&[(
        "messages.js",
        "for (let i = 0; i < 128; i++) log('ü'.repeat(4096)); numi.setVariable('after', 1);",
    )]);
    assert!(log.lines.iter().map(String::len).sum::<usize>() < 256 * 1024);
    assert_eq!(
        log.lines
            .iter()
            .filter(|line| line.contains("truncated"))
            .count(),
        1
    );
    assert_eq!(result(&engine, "after").as_deref(), Some("1"));
}

#[test]
fn phrase_arrays_accept_aliases_and_report_the_limit() {
    let (engine, log, _) = loaded(&[(
        "aliases.js",
        r#"
        numi.addFunction({id: 'sumtwo', phrases: ['sumtwo', 'addtwo']}, v => v[0].double + v[1].double);
        numi.addFunction({id: 'many', phrases: Array(4097).fill('alias')}, () => 1);
        "#,
    )]);
    assert!(
        log.errors()
            .any(|error| error.contains("at most 4096 phrases"))
    );
    assert_eq!(result(&engine, "addtwo(1;2)").as_deref(), Some("3"));
}

#[test]
fn function_registration_is_closed_after_startup() {
    let (engine, log, _) = loaded(&[(
        "startup.js",
        r#"
        numi.addFunction({id: 'outer'}, () => {
            numi.addFunction({}, () => 1);
            return 7;
        });
        "#,
    )]);
    assert_eq!(log.errors().count(), 0, "{log:?}");
    assert_eq!(result(&engine, "outer(1)").as_deref(), Some("7"));
}

#[test]
fn large_startup_errors_leave_a_bounded_diagnostic() {
    let (engine, log, _) = loaded(&[
        ("a.js", "throw new Error('x'.repeat(256 * 1024));"),
        ("b.js", "numi.setVariable('after', 1);"),
    ]);
    assert_eq!(
        log.errors().collect::<Vec<_>>(),
        ["Error: startup diagnostic truncated"]
    );
    assert_eq!(result(&engine, "after").as_deref(), Some("1"));
}

#[test]
fn startup_deadline_includes_exception_text_conversion() {
    let (engine, log, _) = loaded(&[
        (
            "slow-error.js",
            r#"
            throw {toString() {
                const end = Date.now() + 1250;
                while (Date.now() < end) {}
                return 'slow diagnostic';
            }};
            "#,
        ),
        ("z.js", "numi.setVariable('after', 1);"),
    ]);
    assert!(log.errors().any(|error| error.contains("ran longer than")));
    assert_eq!(result(&engine, "after").as_deref(), Some("1"));
}

#[test]
fn large_engine_rejections_are_bounded_in_both_log_views() {
    let (_, log, _) = loaded(&[(
        "unit.js",
        "numi.setVariable('x', {double: 1, unitId: 'z'.repeat(256 * 1024)});",
    )]);
    let diagnostic = "Error: startup diagnostics truncated";
    assert_eq!(log.errors().collect::<Vec<_>>(), [diagnostic]);
    assert!(log.lines.iter().any(|line| line == diagnostic));
    assert!(log.lines.iter().map(String::len).sum::<usize>() < 1024);
}

#[test]
fn consecutive_documents_have_separate_extension_budgets() {
    let (engine, _, _) = loaded(&[(
        "timing.js",
        "numi.addFunction({id:'waitabit'}, () => { const end = Date.now() + 25; while (Date.now() < end) {} return 7; });",
    )]);
    let document = "waitabit(1)\n".repeat(5);
    for _ in 0..3 {
        numero_extensions::reset_evaluation_budget();
        let evaluation =
            engine.evaluate_document(document.trim_end(), &numero_engine::EvalContext::system());
        assert_eq!(evaluation.lines.len(), 5);
        assert!(
            evaluation
                .lines
                .iter()
                .all(|line| line.display.as_deref() == Some("7"))
        );
    }
}

#[test]
fn registrations_share_a_startup_byte_budget() {
    let (engine, log, _) = loaded(&[(
        "registrations.js",
        r#"
        const id = 'a'.repeat(16 * 1024);
        for (let i = 0; i < 80; i++) numi.setVariable(id, 1);
        numi.setVariable('after', 1);
        "#,
    )]);
    assert!(log.errors().any(|error| error.contains("byte limit")));
    assert_eq!(result(&engine, "after"), None);
}

#[test]
fn phrase_array_is_charged_for_each_utf8_alias() {
    let (engine, log, _) = loaded(&[
        (
            "aliases.js",
            r#"
            const alias = 'ü'.repeat(256);
            numi.addFunction({id: 'tooLarge', phrases: Array(2300).fill(alias)}, () => 73);
            "#,
        ),
        ("later.js", "numi.setVariable('after', 1);"),
    ]);
    assert!(log.errors().any(|error| error.contains("byte limit")));
    assert_eq!(result(&engine, "tooLarge(1)").as_deref(), Some("1"));
    assert_eq!(result(&engine, "after").as_deref(), Some("1"));
}

#[test]
fn each_extension_alias_is_bounded_before_registration() {
    let (engine, log, _) = loaded(&[
        (
            "0-definition.js",
            "const long = 'alpha '.repeat(100) + 'omega';",
        ),
        (
            "1-string.js",
            "numi.addFunction({id: 'stringalias', phrases: 'normal, ' + long}, () => 42);",
        ),
        (
            "2-array.js",
            "numi.addFunction({id: 'arrayalias', phrases: ['normal', long]}, () => 42);",
        ),
        (
            "3-function-id.js",
            "numi.addFunction({id: long, phrases: 'normal'}, () => 42);",
        ),
        (
            "4-unit-id.js",
            "numi.addUnit({id: long, phrases: 'normal', baseUnitId: 'm', ratio: 1, format: 'n'});",
        ),
        (
            "5-symbol.js",
            "numi.addUnit({id: 'symbolalias', internationalSymbol: long, baseUnitId: 'm', ratio: 1});",
        ),
        (
            "6-valid.js",
            "numi.addFunction({id: 'validalias', phrases: ['b'.repeat(512), 'shortalias']}, () => 42);",
        ),
    ]);
    let errors: Vec<_> = log.errors().collect();
    assert_eq!(errors.len(), 5, "{errors:?}");
    assert!(
        errors
            .iter()
            .all(|error| error.contains("alias exceeds the 512-byte limit")),
        "{errors:?}"
    );
    assert_eq!(result(&engine, "shortalias(1)").as_deref(), Some("42"));
}

#[test]
fn display_format_limits_cover_explicit_and_fallback_formats() {
    let (engine, log, _) = loaded(&[
        (
            "a-explicit.js",
            "numi.addUnit({id: 'wide', baseUnitId: 'm', ratio: 1, format: '%@'.repeat(1024)});",
        ),
        (
            "b-fallback.js",
            "numi.addUnit({id: 'ü'.repeat(129), phrases: 'fallback', baseUnitId: 'm', ratio: 1});",
        ),
        (
            "b-empty.js",
            "numi.addUnit({id: 'ö'.repeat(129), phrases: 'emptyformat', baseUnitId: 'm', ratio: 1, format: ''});",
        ),
        (
            "c-formats.js",
            r#"
            numi.addUnit({id: 'prefixunit', baseUnitId: 'm', ratio: 1, format: '~%@'});
            numi.addUnit({id: 'suffixunit', baseUnitId: 'm', ratio: 1, format: 'su'});
            "#,
        ),
    ]);
    let errors: Vec<_> = log.errors().collect();
    assert_eq!(errors.len(), 3, "{log:?}");
    assert!(
        errors
            .iter()
            .all(|error| error.contains("format") && error.contains("byte")),
        "{errors:?}"
    );
    assert_eq!(result(&engine, "2 prefixunit").as_deref(), Some("~2"));
    assert_eq!(result(&engine, "2 suffixunit").as_deref(), Some("2 su"));
}

#[test]
fn oversized_script_is_skipped_before_evaluation() {
    let source = format!(
        "/*{}*/ numi.setVariable('skipme', 1);",
        "x".repeat(2 * 1024 * 1024)
    );
    let (engine, log, _) = loaded(&[
        ("a-oversized.js", &source),
        ("b-small.js", "numi.setVariable('after', 7);"),
    ]);
    assert!(
        log.errors()
            .any(|error| error.contains("a-oversized.js") && error.contains("byte")),
        "{log:?}"
    );
    assert_eq!(result(&engine, "skipme"), None);
    assert_eq!(result(&engine, "after").as_deref(), Some("7"));
}

#[test]
fn later_errors_survive_oversized_diagnostics() {
    let (_, log, _) = loaded(&[
        ("a.js", "throw new Error('x'.repeat(256 * 1024));"),
        ("b.js", "throw new Error('real');"),
    ]);
    assert!(log.errors().any(|error| error.contains("real")), "{log:?}");
    assert!(log.lines.iter().map(String::len).sum::<usize>() < 256 * 1024);
}

#[test]
fn startup_drains_promise_registrations() {
    let (engine, log, _) = loaded(&[(
        "jobs.js",
        "Promise.resolve().then(() => numi.setVariable('deferredvalue', 7));",
    )]);
    assert_eq!(log.errors().count(), 0, "{log:?}");
    assert_eq!(result(&engine, "deferredvalue").as_deref(), Some("7"));
}

#[test]
fn queued_jobs_throw_and_time_out_with_the_script() {
    let (engine, log, _) = loaded(&[
        (
            "a.js",
            "queueMicrotask(() => { throw new Error('job failed'); });",
        ),
        (
            "b.js",
            "function again() { Promise.resolve().then(again); } again();",
        ),
        ("c.js", "numi.setVariable('afterjobs', 9);"),
    ]);
    assert!(log.errors().any(|e| e.contains("job failed")), "{log:?}");
    assert!(
        log.errors().any(|e| e.contains("ran longer than")),
        "{log:?}"
    );
    assert_eq!(result(&engine, "afterjobs").as_deref(), Some("9"));
}

#[test]
fn calls_drain_jobs_before_the_next_call() {
    let (engine, _, _) = loaded(&[(
        "calls.js",
        "let count = 0; numi.addFunction({id:'jobcount'}, () => { Promise.resolve().then(() => count++); return count; });",
    )]);
    assert_eq!(result(&engine, "jobcount(1)").as_deref(), Some("0"));
    assert_eq!(result(&engine, "jobcount(1)").as_deref(), Some("1"));
}

#[test]
fn timed_out_jobs_do_not_delay_later_files_or_calls() {
    let (engine, log, _) = loaded(&[
        (
            "a.js",
            "function again() { Promise.resolve().then(again); } again(); again();",
        ),
        ("b.js", "numi.addFunction({id:'fastafterjobs'}, () => 17);"),
        ("c.js", "numi.setVariable('lastfile', 23);"),
    ]);
    assert_eq!(log.errors().count(), 1, "{log:?}");
    assert!(
        log.errors()
            .next()
            .expect("timeout")
            .contains("ran longer than")
    );
    assert_eq!(result(&engine, "lastfile").as_deref(), Some("23"));
    let started = Instant::now();
    assert_eq!(result(&engine, "fastafterjobs(1)").as_deref(), Some("17"));
    assert!(started.elapsed() < Duration::from_millis(200));
}

#[test]
fn throwing_startup_jobs_do_not_delay_their_siblings() {
    let (engine, log, _) = loaded(&[
        (
            "a.js",
            "queueMicrotask(() => { throw new Error('first job'); }); queueMicrotask(() => { throw new Error('second job'); }); queueMicrotask(() => { globalThis.finished = 31; });",
        ),
        (
            "b.js",
            "numi.setVariable('siblingsfinished', globalThis.finished || 0);",
        ),
    ]);
    assert_eq!(log.errors().count(), 1, "{log:?}");
    assert!(
        log.errors()
            .next()
            .expect("job error")
            .contains("first job")
    );
    assert_eq!(result(&engine, "siblingsfinished").as_deref(), Some("31"));
}

#[test]
fn throwing_call_jobs_preserve_the_normal_return_value() {
    let (engine, _, _) = loaded(&[(
        "calls.js",
        "numi.addFunction({id:'valuebeforejob'}, () => { queueMicrotask(() => { throw new Error('later job'); }); return 19; });",
    )]);
    assert_eq!(result(&engine, "valuebeforejob(1)").as_deref(), Some("19"));
}

#[test]
fn synchronous_startup_timeout_keeps_later_promise_jobs_enabled() {
    let (engine, log, _) = loaded(&[
        ("a.js", "while (true) {}"),
        (
            "b.js",
            "Promise.resolve().then(() => numi.setVariable('after', 7));",
        ),
    ]);
    assert_eq!(log.errors().count(), 1, "{log:?}");
    assert_eq!(result(&engine, "after").as_deref(), Some("7"));
}

#[test]
fn synchronous_call_timeout_keeps_later_promise_jobs_enabled() {
    let (engine, log, _) = loaded(&[
        (
            "a.js",
            "numi.addFunction({id:'overrun'}, () => { while (true) {} });",
        ),
        (
            "b.js",
            "let count = 0; numi.addFunction({id:'laterjobs'}, () => { Promise.resolve().then(() => count++); return count; });",
        ),
    ]);
    assert_eq!(log.errors().count(), 0, "{log:?}");
    assert_eq!(result(&engine, "overrun(1)"), None);
    assert_eq!(result(&engine, "laterjobs(1)").as_deref(), Some("0"));
    assert_eq!(result(&engine, "laterjobs(1)").as_deref(), Some("1"));
}
