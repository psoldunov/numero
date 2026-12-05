//! Regression tests for expression boundaries, document blocks, and CSS units.

mod common;

use common::{check, check_with, ctx, engine, shown};
use numero_engine::{Config, Engine};

/// Checks that overly deep or long expressions do not affect the next line.
#[test]
fn overcomplex_expressions_leave_the_next_line_evaluable() {
    let engine = engine();
    let ctx = ctx();
    for expression in [
        format!("{}1{}", "(".repeat(100_000), ")".repeat(100_000)),
        format!("{}1", "1 + ".repeat(5_000)),
        format!("{}1 abs", "1 + ".repeat(5_000)),
        format!("{}1", "1 * ".repeat(300)),
        format!("{}(1)", "-".repeat(300)),
        format!("{}9", "sqrt ".repeat(300)),
    ] {
        let result = engine.evaluate_document(&format!("10\n{expression}\n2 + 3"), &ctx);
        assert_eq!(shown(&result.lines[1]), "ERR");
        assert_eq!(shown(&result.lines[2]), "5");
        assert_eq!(result.grand_total, None);
    }
}

/// Checks that long shallow sequences and ordinary sums fit the expression limits.
#[test]
fn depth_limits_allow_wide_expressions() {
    let shallow = format!("(1;{}1)", "1;".repeat(300));
    let sum = format!("{}1", "1 + ".repeat(149));
    check(&[
        (&shallow, "1"),
        (&sum, "150"),
        ("prev + 1 + 2", "3"),
        ("prev + 5 - 2", "3"),
        ("prev - 1 + 2", "ERR"),
        ("10 - (3 - 1)", "8"),
        ("100 - 20% + 15%", "92"),
        ("100 + 20% + 15%", "138"),
        ("1 m + 2 cm + 3 mm", "1,023 mm"),
    ]);
}

/// Checks that parsing, evaluation, and destruction fit the default-sized stack.
#[test]
fn five_thousand_addends_fit_on_a_two_mib_stack() {
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            let sum = format!("{}1", "1 + ".repeat(4_999));
            let alternating = format!("1 {}+ 1", "+ 1 - 1 ".repeat(2_499));
            assert_eq!(shown(&engine().evaluate_with(&sum, &ctx())[0]), "5,000");
            assert_eq!(shown(&engine().evaluate_with(&alternating, &ctx())[0]), "2");
        })
        .expect("start evaluation thread")
        .join()
        .expect("evaluate long sum");
}

/// Checks that the configured decimal separator can start a fractional literal.
#[test]
fn a_leading_decimal_point_uses_the_configured_separator() {
    let engine = Engine::new(Config {
        decimal_separator: ',',
        ..Config::default()
    });
    check_with(
        &engine,
        &[(",5 + 1", "1,5"), ("3 x ,5", "1,5"), ("3x,5", "1,5")],
    );
}

/// Checks that scientific literals accept recognized unit suffixes.
#[test]
fn scientific_literals_take_unit_suffixes() {
    check(&[
        ("1.2e3m in km", "1.2E0 km"),
        ("1.2e3m in km in dec", "1.2 km"),
        ("1.2e-3m in mm in dec", "1.2 mm"),
        ("1.2e3quux", "1.2"),
    ]);
}

/// Checks token boundaries for adjacent numbers, units, currencies, and functions.
#[test]
fn glued_prefixes_keep_the_longest_phrase() {
    check(&[
        ("km5", "5 km"),
        ("USD5", "$5"),
        ("m2 5", "5 m²"),
        ("1 m 20 cm", "120 cm"),
        ("sqrt16", "4"),
    ]);
}

/// Checks matching of names containing Turkish dotted I and Greek sigma.
#[test]
fn variables_match_expanding_lowercase_and_sigma() {
    check(&[
        ("İndirim = 5\ni̇NDIRIM * 2", "10"),
        ("ΦΠΑΣ = 24\nΦΠΑΣ + 1", "25"),
        ("ΦΠΑΣ = 24\nφπας + 1", "25"),
    ]);
}

/// Checks that changing PPI preserves the basis of an assigned em size.
#[test]
fn assigned_em_retains_its_physical_or_pixel_basis() {
    check(&[
        ("em = 1 cm\nppi = 192\n1 em in cm", "1 cm"),
        ("em = 20 px\nppi = 192\n1 em in px", "20 px"),
        ("em = 1 cm\nem = 2 em\nppi = 192\n1 em in cm", "2 cm"),
    ]);
}

/// Checks that invalid PPI assignments leave both the setting and conversions intact.
#[test]
fn invalid_ppi_keeps_the_previous_value_and_scale() {
    let engine = engine();
    let lines = engine.evaluate_with("ppi = 192\nppi = 0\nppi = -5\nppi\n96 px in cm", &ctx());
    assert_eq!(
        lines.iter().map(shown).collect::<Vec<_>>(),
        ["192", "ERR", "ERR", "192", "1.27 cm"]
    );

    let invalid_config = Engine::new(Config {
        ppi: 0.0,
        ..Config::default()
    });
    check_with(
        &invalid_config,
        &[("96 px in m", "ERR"), ("1 cm in em", "ERR")],
    );
}

/// Checks that long passages of free text preserve token spans and nearby arithmetic.
#[test]
fn long_prose_keeps_resolution_and_highlighting() {
    let engine = engine();
    let text = format!("1 + {} 2", "quux ".repeat(20_000));
    let lines = engine.evaluate_with(&text, &ctx());
    assert_eq!(shown(&lines[0]), "3");
    assert_eq!(lines[0].spans.len(), 20_003);
}

/// Checks that block totals and averages track CSS changes and block boundaries.
#[test]
fn block_aggregates_follow_css_changes_and_empty_lines() {
    check(&[
        ("96 px\n2.54 cm\nppi = 192\nsum", "195.81 cm"),
        ("1 m\n2 m\nsum\navg", "2 m"),
        ("1 m\n1 kg\nsum\n2\navg", "2"),
    ]);
    let text = format!("7\n{}avg", "avg\n".repeat(4_000));
    check(&[(&text, "7")]);
}
