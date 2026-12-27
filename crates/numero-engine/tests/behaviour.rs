//! Table-driven behaviour tests against the public API, one table per
//! section of `docs/numi-spec.md`. Each case is a document and the
//! expected result column of its last line: the display text, `ERR` for an
//! error line, or `` for a line without a result.

mod common;

use common::{check, ctx, engine, shown};
use numero_engine::{Config, Engine, LineKind, TokenClass};

/// Checks arithmetic operators, decimal precision and mathematical domain errors.
#[test]
fn arithmetic() {
    check(&[
        ("1 + 2", "3"),
        ("0.1 + 0.2", "0.3"),
        ("10 / 4", "2.5"),
        ("2 ^ 10", "1,024"),
        ("-(3 + 4)", "-7"),
        ("10 mod 3", "1"),
        ("-7 mod 3", "-1"),
        ("1/3", "0.33"),
        ("2/3", "0.67"),
        ("1000000 * 1000000", "1,000,000,000,000"),
        ("8 / 0", "ERR"),
        ("3 x 4", "12"),
        ("3x4", "12"),
        ("3 × 4 ÷ 2", "6"),
        ("3 ✕ 4", "12"),
        ("2**3", "8"),
        ("2ˆ3", "8"),
        ("10 − 3", "7"),
        ("10 — 3", "7"),
        ("(2+3", ""),
    ]);
}

/// §2.2-2.3: priorities 100/200/300, leftmost first, unary minus tightest.
#[test]
fn precedence() {
    check(&[
        ("2 * 3 + 4", "10"),
        ("2 + 3 * 4", "14"),
        ("(2 + 3) * 4", "20"),
        ("2^3^2", "64"),
        ("-2^2", "4"),
        ("2 * -3", "-6"),
        ("2 * 3 ^ 2", "18"),
        ("6 / 2 * 3", "9"),
        ("5 & 3 + 1", "2"),
        ("1 + 5 & 3", "2"),
        ("1 << 4 + 1", "17"),
        ("1 + 2 m in cm", "201 cm"),
        ("(1 + 2 m) in cm", "300 cm"),
        ("5!", "5"),
        ("2(3 + 4)", "14"),
        ("(1 + 2)(3 + 4)", "21"),
        ("2 pi", "2"),
        ("1 + 5% of 100", "ERR"),
    ]);
}

/// Checks calculator operations written as English phrases.
#[test]
fn word_operators() {
    check(&[
        ("3 plus 4", "7"),
        ("1 plus kg 5", "6 kg"),
        ("1 plus kg about 5", "6 kg"),
        ("5 and 6", "11"),
        ("5 with 2", "7"),
        ("10 minus 3", "7"),
        ("10 without 3", "7"),
        ("10 subtract 3", "7"),
        ("6 times 7", "42"),
        ("3 multiplied by 4", "12"),
        ("4 mul 5", "20"),
        ("4 multiply 5", "20"),
        ("12 divided by 4", "3"),
        ("12 divide by 4", "3"),
        ("12 divide 4", "3"),
    ]);
}

/// Checks bitwise operations and shifts.
#[test]
fn bitwise() {
    check(&[
        ("10 & 6", "2"),
        ("10 | 6", "14"),
        ("10 xor 6", "12"),
        ("1 << 4", "16"),
        ("256 >> 4", "16"),
        ("5.7 & 3", "1"),
    ]);
}

/// §4.1: grouping with spaces, underscores and commas.
#[test]
fn number_literals() {
    check(&[
        ("1,000 + 1", "1,001"),
        ("1 000 + 1", "1,001"),
        ("1_000 * 2", "2,000"),
        ("5 3", "53"),
        (".5 + 1", "1.5"),
        ("1,234.5", "1,234.5"),
        (
            "123456789012345678901234",
            "123,456,789,012,345,678,901,234",
        ),
        ("0.000001", "0"),
    ]);
}

/// §2.1, §5: free text, comments, labels, headers.
#[test]
fn free_text_comments_labels() {
    check(&[
        ("$9 for coffee + $3 tip", "$12"),
        ("hello world", ""),
        ("// just a note", ""),
        ("5 + 5 // ten", "10"),
        ("\"quoted 5\" 10 + 1", "11"),
        ("10 + \"five\" 1", "11"),
        ("5 apples + 3 apples", "8"),
        ("Label: 5 + 5", "10"),
        ("Rent: $500", "$500"),
        ("Item 2: 5", "5"),
        ("a: b: 7", "7"),
        ("Meeting: 2:30 pm", "2:30 PM"),
        ("# Header", ""),
        ("   # Indented header", ""),
        ("I need a car", ""),
        ("in the morning", ""),
    ]);
}

/// §1.5, §5: variables and constants.
#[test]
fn variables_and_constants() {
    check(&[
        ("v = 20\nv * 2", "40"),
        ("v is 20\nv + 1", "21"),
        ("v equal 20\nv", "20"),
        ("v = 20", "20"),
        ("price = $10\nprice * 3", "$30"),
        ("a = 5\nb = 6\na * b", "30"),
        ("x = 3\nx^2", "9"),
        ("x = 3\n2 x", "2"),
        ("v = 2\nv = v + 1\nv", "3"),
        ("pi", "3.14"),
        ("π * 2", "6.28"),
        ("e", "2.72"),
        ("r", "8.31"),
        ("2 * pi", "6.28"),
        ("ppi", "96"),
        ("pi = 3\npi * 2", "6"),
        ("unknown * 2", "2"),
    ]);
}

/// §5: `prev`, `sum`, `avg`.
#[test]
fn prev_sum_and_average() {
    check(&[
        ("10\nprev * 2", "20"),
        ("10\nhello\nprev + 1", "1"),
        ("prev", ""),
        ("10\n20\n30\nsum", "60"),
        ("10\n20\n30\ntotal", "60"),
        ("10\n20\n30\navg", "20"),
        ("10\n20\n30\naverage", "20"),
        ("10\n\n20\n30\nsum", "50"),
        ("10\n# Section\n20\n30\nsum", "50"),
        ("10\nhello\n20\n30\nsum", "50"),
        ("10\n5 km in kg\n20\nsum", "20"),
        ("$10\n$20\nsum", "$30"),
        ("1 km\n500 m\nsum", "1,500 m"),
        ("500 m\n1 km\nsum", "1.5 km"),
        ("sum", "ERR"),
        ("10\n20\nsum * 2", "60"),
        ("10\n20\nsum\nsum", "60"),
        ("1 km\n5 kg\nsum", "ERR"),
        ("10\ntoday\n20\nsum", "10/14/26"),
        ("10\n20\navg + 1", "16"),
    ]);
}

/// §4.3: scales.
#[test]
fn scales() {
    check(&[
        ("$2k", "$2,000"),
        ("3 million", "3,000,000"),
        ("2 billion", "2,000,000,000"),
        ("2 milliard", "2,000,000,000"),
        ("5M", "5,000,000"),
        ("1.5k", "1,500"),
        ("2 thousand", "2,000"),
        ("2k + 500", "2,500"),
        ("5k USD", "$5,000"),
        ("3 million EUR", "€ 3,000,000"),
        ("5 m", "5 m"),
    ]);
}

/// §3: the twelve percent operations.
#[test]
fn percentages() {
    check(&[
        ("20% of 10", "2"),
        ("20% from 10", "2"),
        ("5% on 30", "31.5"),
        ("6% off 40", "37.6"),
        ("5% of what is 6", "120"),
        ("5% on what is 6", "5.71"),
        ("5% off what is 6", "6.32"),
        ("50 as a % of 100", "50 %"),
        ("130 as a % on 100", "30 %"),
        ("70 as a % off 100", "30 %"),
        ("70 as a % on 20", "250 %"),
        ("20 as a % off 70", "71.43 %"),
        ("50 as a % increase of 40", "25 %"),
        ("30 as a percent decrease of 40", "25 %"),
        ("50 as a percent of 200", "25 %"),
        ("50 cm as a % of 1 m", "50 %"),
        ("100 + 20%", "120"),
        ("100 - 20%", "80"),
        ("50 * 20%", "10"),
        ("20% * 50", "1,000 %"),
        ("100 / 20%", "5"),
        ("8 / (45 - 20%)", "0.22"),
        ("10%", "10 %"),
        ("20 percent of 50", "10"),
        ("$100 + 15%", "$115"),
        ("10% + 5%", "15 %"),
        ("10% + 5", "15 %"),
        ("0.25 in %", "0.25 %"),
    ]);
}

/// §1.2-1.3: length, area, volume with Numi's ratios.
#[test]
fn length_area_volume() {
    check(&[
        ("5 inches in cm", "12.7 cm"),
        ("1 km in m", "1,000 m"),
        ("1 mile in km", "1.61 km"),
        ("3 feet in inches", "36 ″"),
        ("1 yard in feet", "3 ft"),
        ("1 league in miles", "3 mi."),
        ("1 nautical mile in m", "1,853.18 m"),
        ("1 cable in m", "185.32 m"),
        ("1 point in mm", "0.35 mm"),
        ("72 pt in inches", "1 ″"),
        ("1 kilometer in meters", "1,000 m"),
        ("5 millimeters in cm", "0.5 cm"),
        ("5 m + 3 ft", "19.4 ft"),
        ("1 m + 20 cm", "120 cm"),
        ("20 cm + 1 m", "1.2 m"),
        ("5 + 3 cm", "8 cm"),
        ("2 km * 3", "6 km"),
        ("3 * 2 km", "6 km"),
        ("10 km / 2 km", "5"),
        ("10 km / 2", "5 km"),
        ("10 km / 2 h", "5"),
        ("100 / 4 m", "25"),
        ("3 m * 4 m", "12 m"),
        ("12 m² / 3 m", "4"),
        ("1 hectare in m²", "10,000 m²"),
        ("1 acre in square meters", "4,046.86 m²"),
        ("1 acre in hectares", "0.4 ha"),
        ("1 sq km in hectares", "100 ha"),
        ("1 km2 in m2", "1,000,000 m²"),
        ("1 ping in m2", "3.31 m²"),
        ("1 square foot in square inches", "144 ″²"),
        ("1 sq mi in acres", "640 acre"),
        ("1 m³ in liters", "1,000 L"),
        ("1 cubic meter in litres", "1,000 L"),
        ("5 cm3 in ml", "5 ml"),
        ("1 cc in ml", "1 ml"),
        ("1 cu inch in cm3", "16.39 cm³"),
        ("2 cups in ml", "473.18 ml"),
        ("1 gallon in litres", "3.79 L"),
        ("1 tbsp in tsp", "3 tsp."),
        ("1 quart in pints", "2 pint"),
        ("5 km in kg", "ERR"),
        ("5 km + 3 kg", "ERR"),
        ("3 m 20 cm", "320 cm"),
        ("5 km 3", "5 km³"),
    ]);
}

/// Checks conversions among mass, time, angle and temperature units.
#[test]
fn mass_time_angle_temperature() {
    check(&[
        ("1 kg in pounds", "2.2 lb"),
        ("1 lb in g", "453.59 g"),
        ("1 stone in kg", "6.35 kg"),
        ("1 tonne in kg", "1,000 kg"),
        ("1 kt in tonnes", "1,000 t"),
        ("1 oz in g", "28.35 g"),
        ("1 carat in g", "0.2 g"),
        ("1 centner in kg", "100 kg"),
        ("1 hour in minutes", "60 min"),
        ("1 day in hours", "24 h"),
        ("1 week in days", "7 day"),
        ("90 min in hours", "1 h 30 min"),
        ("1000 ms in s", "1 s"),
        ("1 µs in ns", "1,000 ns"),
        ("1 μs in ns", "1,000 ns"),
        ("1 year in days", "365 day"),
        ("1 month in days", "30 day"),
        ("1 year in months", "12 mon. 5 day"),
        ("180 degrees in radians", "3.14 rad"),
        ("1 rad in degrees", "57.3 °"),
        ("90°", "90 °"),
        ("100 °C in °F", "100 °"),
        ("32 F in C", "0 °C"),
        ("0 K in celsius", "0 °C"),
        ("20 celsius in kelvin", "293.15 K"),
        ("-40 C in F", "-40 °F"),
    ]);
}

/// §1.2 data and CSS, §1.4 prefixes.
#[test]
fn data_and_css() {
    check(&[
        ("1 GB in MB", "1,000 MB"),
        ("1 GiB in MiB", "1,024 MiB"),
        ("1 byte in bits", "8 b"),
        ("8 bits in bytes", "1 B"),
        ("1 kB in bytes", "1,000 B"),
        ("1 KB in B", "125 B"),
        ("2 megabytes in kilobytes", "2,000 kB"),
        ("1 kibibyte in bytes", "1,024 B"),
        ("1 Mb in kB", "125 kB"),
        ("5 mb", "5"),
        ("12 pt in px", "16 px"),
        ("1 inch in px", "96 px"),
        ("2 em in px", "32 px"),
        ("ppi = 326\n1 inch in px", "326 px"),
        ("ppi = 72\n1 inch in px", "72 px"),
        ("em = 20px\n2 em in px", "40 px"),
        ("32 px in em", "2 em"),
    ]);
}

/// §4.1-4.2: numeral systems in and out.
#[test]
fn number_formats() {
    check(&[
        ("255 in hex", "0xff"),
        ("0xFF", "0xff"),
        ("0b1010", "0b1010"),
        ("0o17", "0o17"),
        ("0xFF in decimal", "255"),
        ("0xFF in dec", "255"),
        ("0xFF + 1", "0x100"),
        ("1 + 0xFF", "0x100"),
        ("10 in binary", "0b1010"),
        ("10 in bin", "0b1010"),
        ("8 in octal", "0o10"),
        ("1234 in sci", "1.23E3"),
        ("1234 in scientific", "1.23E3"),
        ("1234 in exp", "1.23E3"),
        ("255 in hex + 1", "0x100"),
        ("-255 in hex", "-0xff"),
        ("255.9 in hex", "0xff"),
        ("1e3", "1E3"),
        ("1e3 in decimal", "1,000"),
        ("2.5e-3", "2.5E-3"),
    ]);
}

/// §1.2 currency, §4.4 placement, §7 currency formatting.
#[test]
fn currencies() {
    check(&[
        ("$9 in EUR", "€ 8.10"),
        ("$9 in Euro", "€ 8.10"),
        ("10 EUR in USD", "$11.11"),
        ("€10 + $10", "$21.11"),
        ("$10 + €9", "€ 18"),
        ("100 JPY in USD", "$0.67"),
        ("10 EUR in JPY", "¥ 1,666.67"),
        ("¥150 in dollars", "$1"),
        ("1 BTC in USD", "$100,000"),
        ("1 bitcoin in dollars", "$100,000"),
        ("2 ETH in $", "$5,000"),
        ("£5 in dollars", "$6.25"),
        ("10 dollars", "$10"),
        ("5 euro", "€ 5"),
        ("5$", "$5"),
        ("USD 5", "$5"),
        ("€5", "€ 5"),
        ("$5 * 3", "$15"),
        ("$5 * $3", "$15"),
        ("20 USD / 4", "$5"),
        ("$20 / $4", "5"),
        ("10 CHF in USD", "ERR"),
        ("5 Swiss francs", "5 SFr."),
        ("$1,000 in EUR", "€ 900"),
        ("$1.5", "$1.50"),
        ("$1.25", "$1.25"),
        ("-$5", "-$5"),
        ("$5 - $8", "-$3"),
        ("$0.1 + $0.2", "$0.30"),
        ("10 RUB", "10 ₽"),
    ]);
}

/// Checks that currency conversion fails when no rate is available.
#[test]
fn currencies_without_rates_have_no_result() {
    let engine = Engine::new(Config::default());
    let results = engine.evaluate_with("$9 in Euro\n$9 + $1", &ctx());
    assert_eq!(results[0].kind, LineKind::Error);
    assert_eq!(results[0].display, None);
    assert_eq!(results[1].display.as_deref(), Some("$10"));
}

/// §9: functions.
#[test]
fn functions() {
    check(&[
        ("sqrt(16)", "4"),
        ("sqrt 16", "4"),
        ("sqrt 16 + 9", "13"),
        ("square root 16", "4"),
        ("cbrt(27)", "3"),
        ("cube root 27", "3"),
        ("root 3 (27)", "3"),
        ("root(3; 27)", "3"),
        ("root 3 (-27)", "-3"),
        ("abs(-5)", "5"),
        ("log(100)", "ERR"),
        ("log 100", "ERR"),
        ("log 2 (8)", "3"),
        ("log(2; 8)", "3"),
        ("log 1 (5)", "ERR"),
        ("ln(e)", "1"),
        ("ln 0", "ERR"),
        ("fact(5)", "120"),
        ("fact 0", "1"),
        ("fact 0.5", "0.89"),
        ("round(3.6)", "4"),
        ("round(2.5)", "3"),
        ("round(-2.5)", "-3"),
        ("ceil(3.2)", "4"),
        ("floor(3.8)", "3"),
        ("sin(30)", "0.5"),
        ("sin 30", "0.5"),
        ("sin(30°)", "0.5"),
        ("sin(pi rad)", "0"),
        ("cos(0)", "1"),
        ("cos 60", "0.5"),
        ("tan(45)", "1"),
        ("arcsin(1)", "90 °"),
        ("arccos(1)", "0 °"),
        ("arctan(1)", "45 °"),
        ("sinh(0)", "0"),
        ("cosh(0)", "1"),
        ("tanh(0)", "0"),
        ("sqrt(-4)", "ERR"),
        ("sqrt(16) + 0.1", "4.1"),
        ("sqrt(16 m2)", "4 m²"),
        ("abs(-5 km)", "5 km"),
        ("2 sqrt(9)", "2"),
        ("fromunix(0)", "1/1/70, 1:00 AM"),
        ("unixtime(86400)", "1/2/70, 1:00 AM"),
    ]);
}

/// §8: dates and time zones, en_US short styles.
#[test]
fn dates_and_times() {
    check(&[
        ("today", "10/14/26"),
        ("tomorrow", "10/15/26"),
        ("yesterday", "10/13/26"),
        ("today + 3 weeks", "11/4/26, 11:00 AM"),
        ("today + 1 month", "11/13/26, 11:00 AM"),
        ("today - 1 year", "10/14/25"),
        ("today + 3 days", "10/17/26"),
        ("tomorrow - yesterday", "2 day"),
        ("(tomorrow - yesterday) in days", "2 day"),
        ("now", "2:00 PM"),
        ("time", "2:00 PM"),
        ("now + 2 hours", "4:00 PM"),
        ("now + 1 day", "10/15/26, 2:00 PM"),
        ("PST time", "5:00 AM"),
        ("pst time", "5:00 AM"),
        ("MST time", "5:00 AM"),
        ("Berlin time", "2:00 PM"),
        ("time in New York", "8:00 AM"),
        ("now in Tokyo", "9:00 PM"),
        ("2:30 pm HKT in Berlin", "8:30 AM"),
        ("14:30 in UTC", "2:30 PM"),
        ("3pm in London", "3:00 PM"),
        ("12:00", "10/14/26"),
        ("12 am", "12:00 AM"),
        ("time in local", "2:00 PM"),
        ("time in Sao Paulo", "9:00 AM"),
        ("NYC time", "8:00 AM"),
        ("time in Mumbai", "5:30 PM"),
        ("time in GMT+3", "10/14/26"),
        ("now in gmt -5", "10/14/26"),
        ("now - today", "2 h"),
        ("today + 5 km", "ERR"),
    ]);
}

/// Checks that the results preserve the original document line boundaries.
#[test]
fn every_line_gets_a_result() {
    let doc = "1\n\n# h\n// c\nfoo\n2 +\n$1 in XYZ";
    let results = engine().evaluate_with(doc, &ctx());
    assert_eq!(results.len(), 7);
    let kinds: Vec<LineKind> = results.iter().map(|r| r.kind).collect();
    assert_eq!(
        kinds[..5],
        [
            LineKind::Value,
            LineKind::Empty,
            LineKind::Header,
            LineKind::Comment,
            LineKind::Comment
        ]
    );
}

/// Checks that highlighting uses ordered, non-overlapping byte ranges.
#[test]
fn spans_are_ordered_disjoint_and_in_bounds() {
    let doc = "Label: $9 for coffee + 20% of 5 km in miles // note\nv = sqrt(16) + 0xFF\n# Head\n\"q\" 2:30 pm HKT in Berlin\nκόσμε 5 €\n1 000 + GMT+3";
    let results = engine().evaluate_with(doc, &ctx());
    for (line, result) in doc.split('\n').zip(&results) {
        let mut end = 0;
        for span in &result.spans {
            assert!(span.range.start >= end, "{line:?}: overlapping {span:?}");
            assert!(
                span.range.end <= line.len() && span.range.start < span.range.end,
                "{line:?}: {span:?}"
            );
            assert!(
                line.is_char_boundary(span.range.start) && line.is_char_boundary(span.range.end)
            );
            end = span.range.end;
        }
    }
}

/// Checks highlighting for arithmetic, units and document syntax.
#[test]
fn highlight_classes() {
    let line = "Label: v = $9 in EUR + sqrt(4) // hi";
    let results = engine().evaluate_with(&format!("v = 1\n{line}"), &ctx());
    let classes: Vec<(&str, TokenClass)> = results[1]
        .spans
        .iter()
        .map(|s| (&line[s.range.clone()], s.class))
        .collect();
    let expect = [
        ("Label:", TokenClass::Label),
        ("v", TokenClass::Variable),
        ("=", TokenClass::Operator),
        ("$", TokenClass::Currency),
        ("9", TokenClass::Number),
        ("in", TokenClass::Keyword),
        ("EUR", TokenClass::Currency),
        ("+", TokenClass::Operator),
        ("sqrt", TokenClass::Function),
        ("(", TokenClass::Operator),
        ("4", TokenClass::Number),
        (")", TokenClass::Operator),
        ("// hi", TokenClass::Comment),
    ];
    assert_eq!(classes, expect);
}

/// Checks highlighting of headings and recognized units.
#[test]
fn header_and_unit_spans() {
    let results = engine().evaluate_with("# Sample\n5 inches in cm", &ctx());
    assert_eq!(results[0].spans[0].class, TokenClass::Header);
    let classes: Vec<TokenClass> = results[1].spans.iter().map(|s| s.class).collect();
    assert_eq!(
        classes,
        [
            TokenClass::Number,
            TokenClass::Unit,
            TokenClass::Keyword,
            TokenClass::Unit
        ]
    );
}

/// Checks the displayed results from a document combining several calculator features.
#[test]
fn sample_document() {
    let results = engine().evaluate_with(
        "# Sample\n8 / (45 - 20%)\n5 inches in cm\n$9 in Euro",
        &ctx(),
    );
    let shown: Vec<String> = results.iter().map(shown).collect();
    assert_eq!(shown, ["", "0.22", "12.7 cm", "€ 8.10"]);
}

/// §7: precision and separators come from the config.
#[test]
fn precision_and_separators_follow_config() {
    let mut engine = engine();
    engine.set_config(Config {
        precision: 4,
        grouping_separator: None,
        decimal_separator: ',',
        ..Config::default()
    });
    let results = engine.evaluate_with("1/3\n1234567,5\n1.234.567,5", &ctx());
    let shown: Vec<String> = results.iter().map(shown).collect();
    assert_eq!(shown, ["0,3333", "1234567,5", "1234567,5"]);
    engine.set_config(Config {
        precision: 0,
        ..Config::default()
    });
    assert_eq!(
        engine.evaluate_with("2.5", &ctx())[0].display.as_deref(),
        Some("3")
    );
}

/// §5: the bottom-bar grand total takes the bottom result’s unit and is
/// cleared by an incompatible addition.
#[test]
fn grand_total() {
    let engine = engine();
    let evaluation = engine.evaluate_document("10\n20\nhello\n\n$5", &ctx());
    assert_eq!(evaluation.grand_total.as_deref(), Some("$35"));
    let evaluation = engine.evaluate_document("1 km\n500 m", &ctx());
    assert_eq!(evaluation.grand_total.as_deref(), Some("1,500 m"));
    let evaluation = engine.evaluate_document("1 km\n500 m\n2 kg", &ctx());
    assert_eq!(evaluation.grand_total, None);
    assert_eq!(engine.evaluate_document("hello", &ctx()).grand_total, None);
}

/// §1.1: other locales' phrases, English merged in.
#[test]
fn locales() {
    let mut engine = engine();
    engine.set_locale("de").expect("German tables");
    common::check_with(
        &engine,
        &[
            ("5 Meter in cm", "500 cm"),
            ("heute", "10/14/26"),
            ("5 meters in cm", "500 cm"),
        ],
    );
    assert!(engine.set_locale("xx").is_err());
    common::check_with(&engine, &[("heute", "10/14/26")]);
}

/// Checks throughput for 1,000 mixed lines, with a larger budget for debug builds.
#[test]
fn thousand_lines_evaluate_quickly() {
    let lines = [
        "price = $1,250",
        "price * 3 + 15% // markup",
        "5 inches in cm",
        "20% of 10 km in miles",
        "sqrt(16) + 2^10",
        "today + 3 weeks",
        "Groceries: $45 for food + $12 tip",
        "sum",
        "",
        "# Section",
    ];
    let doc: Vec<&str> = lines.iter().cycle().take(1000).copied().collect();
    let doc = doc.join("\n");
    let engine = engine();
    let ctx = ctx();
    let started = std::time::Instant::now();
    let results = engine.evaluate_with(&doc, &ctx);
    let elapsed = started.elapsed();
    assert_eq!(results.len(), 1000);
    eprintln!("1,000 lines evaluated in {elapsed:?}");
    let budget = if cfg!(debug_assertions) { 400 } else { 10 };
    assert!(elapsed.as_millis() < budget, "1,000 lines took {elapsed:?}");
}

/// Checks that a duration beyond Chrono's range produces a line error.
#[test]
fn audit_duration_beyond_chrono_limit_is_a_line_error() {
    check(&[("today + 1e16", "ERR")]);
}

/// Checks that a converted Unix time with an out-of-range wall date produces a line error.
#[test]
fn audit_local_date_beyond_chrono_limit_is_a_line_error() {
    let tokyo = numero_engine::EvalContext {
        local_tz: chrono_tz::Asia::Tokyo,
        ..ctx()
    };
    let results = engine().evaluate_with("fromunix(8210266876799)", &tokyo);
    assert_eq!(shown(&results[0]), "ERR");
}

/// Checks that clocks in Berlin's skipped hour move forward by one hour.
#[test]
fn audit_clock_moves_forward_through_dst_gap() {
    let berlin = numero_engine::EvalContext {
        now: "2026-03-29T12:00:00Z".parse().expect("valid instant"),
        ..ctx()
    };
    let results = engine().evaluate_with("2:30 am\n2:30 am CET", &berlin);
    assert_eq!(shown(&results[0]), "3:30 AM");
    assert_eq!(shown(&results[1]), "3:30 AM");
}

/// Checks that a skipped clock time advances by Lord Howe's half-hour offset change.
#[test]
fn audit_clock_uses_actual_dst_gap_length() {
    let lord_howe = numero_engine::EvalContext {
        now: "2026-10-04T03:00:00Z".parse().expect("valid instant"),
        local_tz: chrono_tz::Australia::Lord_Howe,
    };
    let results = engine().evaluate_with("2:15 am", &lord_howe);
    assert_eq!(shown(&results[0]), "2:45 AM");
}

/// Checks that the minimum signed 64-bit exponent can be evaluated.
#[test]
fn audit_minimum_i64_exponent_is_evaluated() {
    check(&[("2 ^ (-9223372036854775808)", "0")]);
}

/// Checks the precision and range of products, quotients, powers, and unit conversions.
#[test]
fn audit_wide_decimal_arithmetic() {
    check(&[
        ("1e-20 * 1e-20", "1E-40"),
        ("1e-20 / 1e20", "1E-40"),
        ("(1e-20)^2", "1E-40"),
        ("1.25e-14 * 1e-14", "1.25E-28"),
        (
            "1 m³ in ym³",
            concat!(
                "1,000,000,000,000,000,000,000,000,000,000,000,000",
                ",000,000,000,000,000,000,000,000,000,000,000,000 ym³",
            ),
        ),
        (
            "400000000000000000000000000000000000000 - 339999999999999999999999999999999999999",
            "60,000,000,000,000,000,000,000,000,000,000,000,001",
        ),
        ("10^40 mod 3", "1"),
    ]);
}

/// Checks that non-finite arithmetic or conversions cannot produce a displayed result.
#[test]
fn audit_nonfinite_results_are_line_errors() {
    check(&[("1e200 * 1e200", "ERR"), ("1e308 km in mm", "ERR")]);
    let result = engine().evaluate_document("1e308\n1e308", &ctx());
    assert_eq!(result.grand_total, None);
}

/// Checks that factorial rejects a negative integer and evaluates a negative fraction.
#[test]
fn audit_factorial_rejects_negative_integer_poles() {
    check(&[("fact(-2)", "ERR"), ("fact(-0.5)", "1.77")]);
}

/// Checks midpoint rounding, scientific exponent carry, and negative zero display.
#[test]
fn audit_scientific_rounding_is_half_up() {
    check(&[
        ("1125 in sci", "1.13E3"),
        ("-1125 in sci", "-1.13E3"),
        ("9995 in sci", "1E4"),
        ("-0.004", "-0"),
    ]);
}

/// Checks that overflowing radix literals invalidate the line without dropping the token.
#[test]
fn overflowing_radix_literals_have_no_result() {
    let binary = format!("0b1{} in decimal", "0".repeat(127));
    let octal = format!("0o2{} in decimal", "0".repeat(42));
    check(&[
        (&binary, "ERR"),
        (&octal, "ERR"),
        ("0x80000000000000000000000000000000 in decimal", "ERR"),
        ("999 0x80000000000000000000000000000000", "ERR"),
        (
            "0x7fffffffffffffffffffffffffffffff in decimal",
            "170,141,183,460,469,231,731,687,303,715,884,105,727",
        ),
    ]);
}

/// Keeps an out-of-range decimal in the calculation as an invalid number.
#[test]
fn overflowing_decimal_literals_have_no_result() {
    let result = engine().evaluate_document("100\n1e309 + 2\n3 + 4", &ctx());
    assert_eq!(result.lines[1].kind, LineKind::Error);
    assert_eq!(result.lines[1].spans[0].class, TokenClass::Number);
    assert_eq!(shown(&result.lines[2]), "7");
    assert_eq!(result.grand_total, None);
    let note = engine().evaluate_document(
        "100\nWallet 0x742d35Cc6634C0532925a3b844Bc454e4438f44e\n7",
        &ctx(),
    );
    assert_eq!(note.lines[1].kind, LineKind::Comment);
    assert_eq!(note.grand_total.as_deref(), Some("107"));
    check(&[("x = 1e309", "ERR"), ("1e309", "ERR"), ("1 // 1e309", "1")]);
}

/// Restarts the grand total after a call missing the radicand.
#[test]
fn root_with_one_argument_restarts_the_grand_total() {
    let result = engine().evaluate_document("5\nroot(3)\n2", &ctx());
    assert_eq!(result.grand_total.as_deref(), Some("2"));
}

/// Rejects relative dates and clocks when UTC now has no representable local date.
#[test]
fn context_now_outside_the_local_date_range_is_a_line_error() {
    let context = numero_engine::EvalContext {
        now: chrono::DateTime::<chrono::Utc>::MAX_UTC,
        local_tz: chrono_tz::Asia::Tokyo,
    };
    for expr in ["today", "tomorrow", "5 oct", "2:30 am", "2:30"] {
        let lines = engine().evaluate_with(expr, &context);
        assert_eq!(shown(&lines[0]), "ERR", "{expr}");
    }
    for (now, expr) in [
        (chrono::DateTime::<chrono::Utc>::MAX_UTC, "tomorrow"),
        (chrono::DateTime::<chrono::Utc>::MIN_UTC, "yesterday"),
    ] {
        let context = numero_engine::EvalContext {
            now,
            local_tz: chrono_tz::UTC,
        };
        assert_eq!(shown(&engine().evaluate_with(expr, &context)[0]), "ERR");
    }
}

#[test]
fn wide_addition_and_subtraction_preserve_small_differences() {
    check(&[
        (
            "(10000000000000000000000000000 + 0.01) - 10000000000000000000000000000",
            "0.01",
        ),
        (
            "(10000000000000000000000000000 - 0.01) - 10000000000000000000000000000",
            "-0.01",
        ),
    ]);
}

#[test]
fn greek_mu_prefixes_powered_units() {
    check(&[("1 μm² in nm²", "1,000,000 nm²")]);
}

#[test]
fn tiny_literals_round_once_at_the_minimum_exponent() {
    check(&[
        ("4.9e-129", "0E0"),
        ("5e-129", "1E-128"),
        ("-4.9e-129", "0E0"),
        ("4.99999999999999999999999999999999999999999e-129", "0E0"),
        ("49e-128 * 0.01", "0E0"),
    ]);
}

#[test]
fn rounding_a_large_integral_float_keeps_it_finite() {
    check(&[
        ("round(1e308; 1) in sci", "1E308"),
        ("round(-1e308; 1) in sci", "-1E308"),
    ]);
}

#[test]
fn e_preserves_wide_decimal_precision() {
    check(&[("(e - 2.718281828459045235360287471) * 1e28 in dec", "3.53")]);
}

#[test]
fn short_date_and_time_formats_preserve_the_value_selection() {
    let engine = Engine::new(Config {
        date_time: numero_engine::date_time_locale("de-DE"),
        ..Config::default()
    });
    let cases = engine.evaluate_with("today\nnow\nfromunix(0)", &ctx());
    assert_eq!(
        cases.iter().map(shown).collect::<Vec<_>>(),
        ["14.10.26", "14:00", "01.01.70, 01:00"]
    );
}

/// Checks AM/PM in each of the supported 12-hour regions and in the default locale.
#[test]
fn short_clocks_follow_the_region() {
    for tag in [
        "C",
        "en",
        "en_US.UTF-8",
        "en-PH",
        "en-AU",
        "en-CA",
        "en-IN",
        "en-NZ",
        "en-US",
    ] {
        let locale = numero_engine::date_time_locale(tag);
        assert_eq!(locale.is_none(), tag == "C", "{tag}");
        let engine = Engine::new(Config {
            date_time: locale,
            ..Config::default()
        });
        let lines = engine.evaluate_with("2:30 pm", &ctx());
        assert_eq!(shown(&lines[0]), "2:30 PM", "{tag}");
    }
}

/// Checks numeric dates and short clocks across the available regional formats.
#[test]
fn configured_short_dates_and_times_are_numeric() {
    for tag in [
        "af", "ar", "bs-BA", "cs", "da", "de", "de-AT", "de-CH", "el", "en", "he-IL", "en-GB",
        "en-PH", "en-US", "es", "fi", "fr", "it", "ja", "ko", "nb", "nl", "nl-BE", "nn", "no",
        "pl", "pt", "pt-BR", "pt-PT", "ro", "ru", "sv", "tr", "uk", "zh-Hans", "zh-Hant",
    ] {
        let locale = numero_engine::date_time_locale(tag).expect(tag);
        let engine = Engine::new(Config {
            date_time: Some(locale),
            ..Config::default()
        });
        let lines = engine.evaluate_with("today\nnow", &ctx());
        if matches!(tag, "en-PH" | "en-US") {
            assert_eq!(
                lines.iter().map(shown).collect::<Vec<_>>(),
                ["10/14/26", "2:00 PM"]
            );
        }
        for (index, line) in lines.into_iter().enumerate() {
            let display = line.display.expect(tag);
            let digits = if index == 1 && matches!(tag, "en" | "en-PH" | "en-US") {
                display.strip_suffix(" PM").expect(tag)
            } else {
                &display
            };
            assert!(
                digits.chars().any(|c| c.is_ascii_digit())
                    && !digits.chars().any(char::is_alphabetic),
                "{tag}: {display}"
            );
        }
    }
}

#[test]
fn quoted_label_text_does_not_hide_the_label_colon() {
    check(&[
        ("USD \"estimate\": 5", "5"),
        ("USD \"estimate: // draft\": 5 // note: 99", "5"),
        ("USD \"estimate: draft\" 5", "$5"),
    ]);
}

#[test]
fn glued_quantities_reach_the_parser_limit() {
    let line = "1m".repeat(50_000);
    let start = std::time::Instant::now();
    check(&[(&line, "ERR")]);
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
}

#[test]
fn large_integer_powers_preserve_decimal_precision() {
    check(&[
        (
            "(1.0000000000000000000000000001 ^ 257 - 1) * 10000000000000000000000000000",
            "257",
        ),
        ("0.4 ^ -322 in sci", "1.37E128"),
    ]);
}

#[test]
fn wide_decimals_use_the_mantissa_above_the_maximum_exponent() {
    check(&[
        ("(1e128 + 1e90) - 1e128", "1E90"),
        ("(1e127 * 10 + 1e90) - 1e128", "1E90"),
    ]);
}

#[test]
fn rounding_a_float_beyond_its_precision_keeps_it_finite() {
    check(&[
        ("round(1e200 / 3e200; 309) in dec", "0.33"),
        ("round(1.49 / 1e308; 309) * 1e308", "1.5E0"),
    ]);
}

/// Checks case-sensitive unit symbols inside folded area and volume phrases.
#[test]
fn powered_unit_templates_preserve_symbol_case() {
    check(&[
        ("1 sq mm in mm²", "1 mm²"),
        ("1 SQ mm in mm²", "1 mm²"),
        ("1 Sq   Mm in km²", "1,000,000 km²"),
        ("1 CUBIC mm in mm³", "1 mm³"),
    ]);
}

/// Checks that Russian and English prefix names work in the Russian vocabulary.
#[test]
fn localized_prefix_names_apply_to_plain_and_powered_units() {
    let mut engine = engine();
    engine.set_locale("ru").expect("Russian vocabulary");
    common::check_with(
        &engine,
        &[
            ("1 километр in m", "1,000 м"),
            ("1 square километр in m²", "1,000,000 м²"),
            ("1 kilometer in m", "1,000 м"),
        ],
    );
}

/// Checks that an overflowing amount with a currency or unit breaks the total.
#[test]
fn overflowing_quantities_with_units_break_the_total() {
    let engine = engine();
    for line in [
        "$1e309 for rent",
        "1e309 USD for rent",
        "1e309 m for cable",
        "m 1e309 for cable",
    ] {
        let evaluation = engine.evaluate_document(&format!("100\n{line}\n7"), &ctx());
        assert_eq!(evaluation.lines[1].kind, LineKind::Error, "{line}");
        assert_eq!(evaluation.grand_total, None, "{line}");
    }
}

/// Checks that empty function results cannot recover a failed grand total.
#[test]
fn a_wrong_arity_call_cannot_reset_a_broken_total() {
    let result = engine().evaluate_document("1 / 0\nlog 100\n3", &ctx());
    assert_eq!(result.grand_total, None);
}

/// Checks that clocks keep their colons and numeric labels still parse.
#[test]
fn only_valid_clock_colons_escape_label_parsing() {
    check(&[
        ("2026:5", "5"),
        ("12:60", "60"),
        ("GMT+3: 7", "7"),
        ("GMT+03:30: 7", "7"),
        ("Meet: 14:30:15", "2:30 PM"),
        ("At 14:30: price 5", "5"),
    ]);
}

/// Checks that conversion succeeds when only the intermediate base value overflows.
#[test]
fn conversion_can_cancel_unit_scales_before_overflow() {
    check(&[("1e308 GB in TB", "1E305 TB")]);
}

/// Checks that equivalent fractions round to the same wide decimal.
#[test]
fn wide_division_rounds_a_quotient_that_already_fits() {
    check(&[(
        "(200000000000000000000000000000000000002 / 300000000000000000000000000000000000003 - 2 / 3) * 1e38 in dec",
        "0",
    )]);
}

/// Checks scientific display of decimals at the exponent limit.
#[test]
fn scientific_output_strips_zeros_stored_at_the_exponent_limit() {
    check(&[
        ("1e128", "1E128"),
        ("-1e129", "-1E129"),
        ("12e128", "1.2E129"),
    ]);
}

#[test]
fn byte_order_mark_preserves_headers_and_spans() {
    let document = "\u{feff}# 2026 budget\n5";
    let result = engine().evaluate_with(document, &ctx());
    assert_eq!(result[0].kind, LineKind::Header);
    assert_eq!(result[0].spans[0].range, 3..16);
    assert_eq!(shown(&result[1]), "5");
    let values = engine().evaluate_with("\u{feff}5 + 2", &ctx());
    assert_eq!(shown(&values[0]), "7");
    assert_eq!(values[0].spans[0].range.start, 3);
}
