//! Numi's JavaScript value dictionaries and the engine's types.
//!
//! A value dict is `{double | decimal, unit?, unitId?, type?}`; a bare
//! number is accepted wherever a dict is. Dates cross as Unix seconds with
//! unit id `date`.

use numero_engine::{FunctionSpec, ScriptValue, UnitSpec};
use rquickjs::{Ctx, Object, Value};

/// Extension phrases are aliases. Bound the work needed to read a script array.
const MAX_PHRASES: usize = 4096;

const DATE: &str = "date";

/// Converts a JavaScript number or value dictionary to a [`ScriptValue`].
///
/// # Errors
///
/// Rejects unsupported values and invalid dictionary fields.
pub fn script_value(value: &Value<'_>) -> Result<ScriptValue, String> {
    if let Some(number) = value.as_number() {
        return Ok(number.into());
    }
    let Some(dict) = value.as_object() else {
        return Err("expected a number or a value dictionary".into());
    };
    let number = match number_field(dict, "double")? {
        Some(number) => number,
        None => number_field(dict, "decimal")?
            .ok_or("value dictionary has no \"double\" or \"decimal\"")?,
    };
    let unit = match string_field(dict, "unitId")? {
        Some(id) => Some(id),
        None => string_field(dict, "unit")?,
    };
    let unit_id = match unit {
        Some(id) => Some(id),
        None if string_field(dict, "type")?.as_deref() == Some(DATE) => Some(DATE.into()),
        None => None,
    };
    Ok(ScriptValue {
        number,
        unit_id: unit_id.filter(|id| !id.is_empty()),
    })
}

/// Builds the dictionary for `value` in the JavaScript context `ctx`.
///
/// # Errors
///
/// Propagates JavaScript object construction and property-write errors.
pub fn value_dict<'js>(ctx: &Ctx<'js>, value: &ScriptValue) -> rquickjs::Result<Object<'js>> {
    let dict = Object::new(ctx.clone())?;
    dict.set("double", value.number)?;
    dict.set("decimal", value.number)?;
    let kind = match value.unit_id.as_deref() {
        Some(DATE) => DATE,
        Some(_) => "unit",
        None => "number",
    };
    dict.set("type", kind)?;
    if let Some(id) = &value.unit_id {
        dict.set("unitId", id.as_str())?;
        dict.set("unit", id.as_str())?;
    }
    Ok(dict)
}

/// Converts the unit dictionary `dict` to an engine unit specification.
///
/// # Errors
///
/// Rejects missing required fields or invalid field values.
pub fn unit_spec(dict: &Object<'_>) -> Result<UnitSpec, String> {
    let id = required_string(dict, "id")?;
    Ok(UnitSpec {
        phrases: phrases(dict)?.unwrap_or_else(|| id.clone()),
        base_unit_id: required_string(dict, "baseUnitId")?,
        format: string_field(dict, "format")?.unwrap_or_else(|| id.clone()),
        ratio: number_field(dict, "ratio")?.ok_or("missing \"ratio\"")?,
        international_symbol: string_field(dict, "internationalSymbol")?,
        id,
    })
}

/// Converts the function dictionary `dict` to an engine function specification.
///
/// # Errors
///
/// Rejects an invalid or missing ID or invalid phrases.
pub fn function_spec(dict: &Object<'_>) -> Result<FunctionSpec, String> {
    let id = required_string(dict, "id")?;
    Ok(FunctionSpec {
        phrases: phrases(dict)?.unwrap_or_else(|| id.clone()),
        id,
    })
}

/// Returns aliases from `dict` as a comma-separated string, if provided.
///
/// # Errors
///
/// Rejects invalid values and arrays longer than the alias limit.
fn phrases(dict: &Object<'_>) -> Result<Option<String>, String> {
    let value: Value<'_> = dict.get("phrases").map_err(|e| e.to_string())?;
    if let Some(array) = value.as_array() {
        let count = array
            .as_object()
            .get::<_, f64>("length")
            .map_err(|e| e.to_string())?;
        if !(0.0..=MAX_PHRASES as f64).contains(&count) || count.fract() != 0.0 {
            return Err(format!("expected at most {MAX_PHRASES} phrases"));
        }
        let parts = (0..count as usize)
            .map(|index| array.get::<String>(index))
            .collect::<rquickjs::Result<Vec<_>>>()
            .map_err(|_| "\"phrases\" must be a string")?;
        return Ok(Some(parts.join(", ")));
    }
    string_field(dict, "phrases")
}

/// Reads `key` from `dict` and returns a nonblank string.
///
/// # Errors
///
/// Rejects missing, blank or non-string values and failed property reads.
fn required_string(dict: &Object<'_>, key: &str) -> Result<String, String> {
    string_field(dict, key)?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("missing \"{key}\""))
}

/// Reads `key` from `dict` as a string, retaining blank values.
/// Missing and null values return `None`.
///
/// # Errors
///
/// Rejects non-string values and failed property reads.
fn string_field(dict: &Object<'_>, key: &str) -> Result<Option<String>, String> {
    let value: Value<'_> = dict.get(key).map_err(|e| e.to_string())?;
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    match value.as_string() {
        Some(s) => s.to_string().map(Some).map_err(|e| e.to_string()),
        None => Err(format!("\"{key}\" must be a string")),
    }
}

/// Reads `key` from `dict` as a number, including numeric strings.
/// Missing and null fields return `None`.
///
/// # Errors
///
/// Rejects invalid numbers and failed property reads.
fn number_field(dict: &Object<'_>, key: &str) -> Result<Option<f64>, String> {
    let value: Value<'_> = dict.get(key).map_err(|e| e.to_string())?;
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    if let Some(number) = value.as_number() {
        return Ok(Some(number));
    }
    value
        .as_string()
        .and_then(|s| s.to_string().ok())
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(Some)
        .ok_or_else(|| format!("\"{key}\" must be a number"))
}
