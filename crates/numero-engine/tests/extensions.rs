//! The extension hooks a scripting layer drives (§12.8, `Sample.js`):
//! `set_global_variable`, `add_unit`, `add_function`.

mod common;

use std::sync::Arc;

use common::{check_with, ctx, engine, shown};
use numero_engine::{Engine, ExtensionError, FunctionSpec, ScriptValue, UnitSpec};

/// Returns a test unit worth 2.4 metres.
fn horse() -> UnitSpec {
    UnitSpec {
        id: "horse".into(),
        phrases: "horse, horses, hrs".into(),
        base_unit_id: "m".into(),
        format: "hrs".into(),
        ratio: 2.4,
        international_symbol: None,
    }
}

/// Checks that documents start with extension globals and may override them.
#[test]
fn global_variables() {
    let mut engine = engine();
    engine
        .set_global_variable("myvar", ScriptValue::new(5.0, Some("USD")))
        .expect("valid");
    engine
        .set_global_variable("anothervar", 333.0.into())
        .expect("valid");
    engine
        .set_global_variable("len", ScriptValue::new(2.0, Some("km")))
        .expect("valid");
    check_with(
        &engine,
        &[
            ("myvar * 2", "$10"),
            ("anothervar + 1", "334"),
            ("len in m", "2,000 m"),
            ("anothervar = 1\nanothervar", "1"),
        ],
    );
}

/// Checks rejection of invalid names, quantities and unit IDs.
#[test]
fn global_variables_validate() {
    let mut engine = engine();
    assert_eq!(
        engine.set_global_variable("x", ScriptValue::new(1.0, Some("parsec"))),
        Err(ExtensionError::UnknownUnit("parsec".into()))
    );
    assert!(engine.set_global_variable("2x", 1.0.into()).is_err());
    assert!(engine.set_global_variable("x", f64::NAN.into()).is_err());
}

/// Checks conversion, arithmetic and display of extension units.
#[test]
fn custom_units() {
    let mut engine = engine();
    engine.add_unit(horse()).expect("valid unit");
    check_with(
        &engine,
        &[
            ("2 horses in m", "4.8 m"),
            ("10 m in horses", "4.17 hrs"),
            ("1 horse + 1 m", "3.4 m"),
            ("3 hrs", "3 hrs"),
            ("1 horse in km", "0 km"),
        ],
    );
}

/// Checks permitted extension bases and rejects invalid ratios.
#[test]
fn custom_units_validate() {
    let mut engine = engine();
    let with = |base: &str, ratio: f64| UnitSpec {
        base_unit_id: base.into(),
        ratio,
        ..horse()
    };
    assert_eq!(
        engine.add_unit(with("parsec", 1.0)),
        Err(ExtensionError::UnknownUnit("parsec".into()))
    );
    assert_eq!(
        engine.add_unit(with("USD", 1.0)),
        Err(ExtensionError::UnsupportedBase("USD".into()))
    );
    assert_eq!(
        engine.add_unit(with("celsius", 1.0)),
        Err(ExtensionError::UnsupportedBase("celsius".into()))
    );
    assert!(engine.add_unit(with("m", 0.0)).is_err());
    engine.add_unit(with("km", 2.0)).expect("prefixed base");
    check_with(&engine, &[("1 horse in m", "2,000 m")]);
}

/// Checks extension function arguments, return values, aliases and errors.
#[test]
fn custom_functions() {
    let mut engine = engine();
    engine
        .add_function(
            FunctionSpec {
                id: "zum".into(),
                phrases: "zum".into(),
            },
            Arc::new(|values: &[ScriptValue]| {
                Ok(ScriptValue::from(
                    values.iter().map(|v| v.number).sum::<f64>(),
                ))
            }),
        )
        .expect("valid function");
    engine
        .add_function(
            FunctionSpec {
                id: "echo".into(),
                phrases: "echo, same".into(),
            },
            Arc::new(|values: &[ScriptValue]| {
                values
                    .first()
                    .cloned()
                    .ok_or_else(|| "no argument".to_string())
            }),
        )
        .expect("valid function");
    engine
        .add_function(
            FunctionSpec {
                id: "boom".into(),
                phrases: "boom".into(),
            },
            Arc::new(|_: &[ScriptValue]| Err("always fails".to_string())),
        )
        .expect("valid function");
    check_with(
        &engine,
        &[
            ("zum(2;3)", "5"),
            ("zum(2; 3) * 2", "10"),
            ("echo(5 km)", "5 km"),
            ("same($3)", "$3"),
            ("echo(20%)", "20 %"),
            ("boom(1)", "ERR"),
        ],
    );
}

/// Checks that registered units and functions survive locale changes.
#[test]
fn extensions_survive_a_locale_change() {
    let mut engine = engine();
    engine
        .add_unit(UnitSpec {
            phrases: "horse, horses".into(),
            ..horse()
        })
        .expect("valid unit");
    engine
        .add_function(
            FunctionSpec {
                id: "zum".into(),
                phrases: "zum".into(),
            },
            Arc::new(|values: &[ScriptValue]| {
                Ok(ScriptValue::from(
                    values.iter().map(|v| v.number).sum::<f64>(),
                ))
            }),
        )
        .expect("valid function");
    engine.set_locale("fr").expect("French tables");
    check_with(&engine, &[("2 horses in m", "4.8 m"), ("zum(1;1)", "2")]);
}

/// Checks that a locale change cannot hide an existing extension alias behind a new built-in unit.
#[test]
fn a_new_locale_cannot_take_over_an_extension_unit_alias() {
    let mut engine = engine();
    engine.add_unit(horse()).expect("valid unit");
    assert_eq!(
        engine.set_locale("fr"),
        Err(ExtensionError::Invalid("unit phrase conflicts with unit"))
    );
    check_with(&engine, &[("2 hrs in m", "4.8 m")]);
}

/// Checks that an extension receives and returns dates as Unix seconds.
#[test]
fn dates_cross_as_unix_seconds() {
    let mut engine = engine();
    engine
        .add_function(
            FunctionSpec {
                id: "later".into(),
                phrases: "later".into(),
            },
            Arc::new(|values: &[ScriptValue]| {
                let date = values.first().ok_or("no date")?;
                Ok(ScriptValue::new(
                    date.number + 3600.0,
                    date.unit_id.as_deref(),
                ))
            }),
        )
        .expect("valid function");
    let results = engine.evaluate_with("later(now)", &ctx());
    assert_eq!(shown(&results[0]), "3:00 PM");
}

/// Checks that English prefixed units keep their canonical IDs after a locale switch.
#[test]
fn english_prefixed_units_keep_their_ids_in_russian() {
    let mut engine = engine();
    engine
        .add_unit(UnitSpec {
            base_unit_id: "km".into(),
            ..horse()
        })
        .expect("valid unit");
    engine
        .add_function(
            FunctionSpec {
                id: "checkid".into(),
                phrases: "checkid".into(),
            },
            Arc::new(|values| {
                let value = values.first().ok_or("no argument")?;
                if value.unit_id.as_deref() != Some("km") {
                    return Err("expected the canonical km id".into());
                }
                Ok(value.clone())
            }),
        )
        .expect("valid function");
    engine.set_locale("ru").expect("Russian vocabulary");
    check_with(
        &engine,
        &[
            ("1 km in m", "1,000 м"),
            ("1 km² in m²", "1,000,000 м²"),
            ("1 horse in m", "2,400 м"),
            ("checkid(1 km) in m", "1,000 м"),
        ],
    );
}

/// Checks that a registered unit ID can end with a digit without becoming a powered unit.
#[test]
fn exact_extension_ids_win_over_power_suffixes() {
    let mut engine = engine();
    engine
        .add_unit(UnitSpec {
            id: "widget2".into(),
            ..horse()
        })
        .expect("custom unit");
    engine
        .set_global_variable("length", ScriptValue::new(1.0, Some("widget2")))
        .expect("exact unit id");
    check_with(&engine, &[("length in m", "2.4 m")]);
    assert_eq!(
        engine.set_global_variable("bad", ScriptValue::new(1.0, Some("bit2"))),
        Err(ExtensionError::UnknownUnit("bit2".into()))
    );
}

/// Checks that duplicate unit registrations preserve the first definition.
#[test]
fn duplicate_extension_unit_ids_leave_the_original_unit_intact() {
    let mut engine = engine();
    engine.add_unit(horse()).expect("original unit");
    assert!(
        engine
            .add_unit(UnitSpec {
                ratio: 5.0,
                phrases: "mare".into(),
                ..horse()
            })
            .is_err()
    );
    check_with(&engine, &[("1 horse in m", "2.4 m")]);
}

/// Rejects a unit whose ratio overflows when multiplied by the base-unit factor.
#[test]
fn extension_unit_with_overflowing_combined_ratio_is_rejected() {
    let mut engine = engine();
    assert_eq!(
        engine.add_unit(UnitSpec {
            ratio: 1e308,
            base_unit_id: "km".into(),
            ..horse()
        }),
        Err(ExtensionError::Invalid("unit ratio"))
    );
    engine
        .add_unit(horse())
        .expect("unit ID is still available");
    check_with(&engine, &[("1 horse in m", "2.4 m")]);
}

#[test]
fn global_ppi_sets_both_the_variable_and_css_conversion() {
    let mut engine = engine();
    engine
        .set_global_variable("PPI", 192.0.into())
        .expect("valid PPI");
    check_with(&engine, &[("ppi", "192"), ("1 inch in px", "192 px")]);

    let mut invalid = common::engine();
    invalid
        .set_global_variable("ppi", ScriptValue::new(192.0, Some("m")))
        .expect("valid quantity");
    check_with(&invalid, &[("ppi", "96"), ("1 inch in px", "96 px")]);
}

#[test]
fn duplicate_extension_function_ids_are_reported() {
    let mut engine = engine();
    let register = |engine: &mut Engine, id: &str, phrases: &str| {
        engine.add_function(
            FunctionSpec {
                id: id.into(),
                phrases: phrases.into(),
            },
            Arc::new(|_| Ok(10.0.into())),
        )
    };
    for id in ["round", "TOTAL", "e", "m", "("] {
        assert_eq!(
            register(&mut engine, id, ""),
            Err(ExtensionError::Invalid("duplicate function id"))
        );
    }
    assert_eq!(
        register(&mut engine, "customround", "fresh, total"),
        Err(ExtensionError::Invalid("duplicate function phrase"))
    );
    register(&mut engine, "fresh", "custom alias").expect("unused spellings");
    assert_eq!(
        register(&mut engine, "fresh", ""),
        Err(ExtensionError::Invalid("duplicate function id"))
    );
    assert_eq!(
        register(&mut engine, "unused", "CUSTOM  alias"),
        Err(ExtensionError::Invalid("duplicate function phrase"))
    );
    assert_eq!(
        engine.add_unit(UnitSpec {
            phrases: "custom alias".into(),
            ..horse()
        }),
        Err(ExtensionError::Invalid(
            "unit phrase conflicts with function"
        ))
    );
    engine.set_locale("en").expect("existing functions replay");
    register(&mut engine, "summe", "").expect("unknown in English");
    assert_eq!(
        engine.set_locale("de"),
        Err(ExtensionError::Invalid("duplicate function id"))
    );
    check_with(&engine, &[("round(12)", "12"), ("summe(12)", "10")]);
}

#[test]
fn global_em_sets_the_css_conversion_without_shadowing_the_unit() {
    let mut engine = engine();
    for em in [20.0.into(), ScriptValue::new(20.0, Some("pixel"))] {
        engine.set_global_variable("em", em).expect("valid em");
        check_with(&engine, &[("2 em in px", "40 px")]);
    }
}

/// Checks that extension IDs and aliases cannot occupy built-in document names.
#[test]
fn extension_functions_cannot_shadow_document_context() {
    for name in ["ppi", "PPI", "r", "em", "prev"] {
        for (id, phrases) in [(name, ""), ("myfn", name)] {
            let mut engine = engine();
            assert!(
                engine
                    .add_function(
                        FunctionSpec {
                            id: id.into(),
                            phrases: phrases.into()
                        },
                        Arc::new(|_| Ok(0.0.into())),
                    )
                    .is_err(),
                "{id:?} {phrases:?}"
            );
        }
    }
}

/// Checks that numeric lexemes cannot be registered as extension IDs or aliases.
#[test]
fn extension_functions_cannot_register_unreachable_numeric_spellings() {
    for name in ["42", "1e2", "0x20", "12:30", ".5", ",5", "2example", "٫5"] {
        for (id, phrases) in [(name, ""), ("myfn", name)] {
            let mut engine = Engine::new(numero_engine::Config {
                decimal_separator: '٫',
                ..numero_engine::Config::default()
            });
            assert!(
                engine
                    .add_function(
                        FunctionSpec {
                            id: id.into(),
                            phrases: phrases.into()
                        },
                        Arc::new(|_| Ok(0.0.into())),
                    )
                    .is_err(),
                "{id:?} {phrases:?}"
            );
        }
    }
}

/// Checks that a conflicting unit ID or alias leaves the existing unit intact.
#[test]
fn conflicting_extension_units_preserve_the_existing_meaning() {
    let mut engine = engine();
    let mut unit = horse();
    unit.id = "feet".into();
    assert!(engine.add_unit(unit).is_err());
    engine.add_unit(horse()).expect("first unit");
    let conflicting = UnitSpec {
        id: "pony".into(),
        phrases: "Horses".into(),
        ratio: 5.0,
        ..horse()
    };
    assert!(engine.add_unit(conflicting).is_err());
    assert!(
        engine
            .set_global_variable("x", ScriptValue::new(1.0, Some("pony")))
            .is_err()
    );
    check_with(&engine, &[("1 horses in m", "2.4 m")]);
}
