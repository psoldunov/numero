//! Numi's JavaScript value dictionaries and the engine's types.
//!
//! A value dict is `{double | decimal, unit?, unitId?, type?}`; a bare
//! number is accepted wherever a dict is. Dates cross as Unix seconds with
//! unit id `date`.

use std::cell::Cell;

use numero_engine::{FunctionSpec, ScriptValue, UnitSpec};
use rquickjs::{
    CString, Coerced, Ctx, Exception, Function, Object, String as JsString, Utf8, Value,
};

/// Extension phrases are aliases. Bound the work needed to read a script array.
const MAX_PHRASES: usize = 4096;

/// Caps how far the lexer can look ahead while matching one extension alias.
const MAX_ALIAS_BYTES: usize = 512;

/// Caps the template that the engine expands on each result line.
const MAX_UNIT_FORMAT_BYTES: usize = 256;

const DATE: &str = "date";

pub const BYTE_LIMIT: &str = "extension text exceeds the byte limit";

/// Reserves bytes before copying JS text. Uncommitted reservations are returned on drop.
pub struct TextBudget<'a, 'js> {
    available: &'a Cell<usize>,
    length: &'a Function<'js>,
    limit: usize,
    used: usize,
}

impl<'a, 'js> TextBudget<'a, 'js> {
    /// Starts a reservation against `available` up to `limit` bytes, using the
    /// trusted `length` helper to read a primitive string's UTF-16 length.
    pub fn new(available: &'a Cell<usize>, length: &'a Function<'js>, limit: usize) -> Self {
        Self {
            available,
            length,
            limit,
            used: 0,
        }
    }

    /// Returns the smaller of the remaining shared and per-reservation allowances.
    pub fn remaining(&self) -> usize {
        self.available.get().min(self.limit - self.used)
    }

    /// Reserves `bytes` from the shared and per-reservation allowances.
    ///
    /// # Errors
    ///
    /// Returns the byte-limit diagnostic when either allowance is too small.
    pub fn charge(&mut self, bytes: usize) -> Result<(), &'static str> {
        if bytes > self.remaining() {
            return Err(BYTE_LIMIT);
        }
        self.used += bytes;
        self.available.set(self.available.get() - bytes);
        Ok(())
    }

    /// Borrows the UTF-8 text of `value` from QuickJS and charges its exact byte length.
    /// The UTF-16 length gates QuickJS's own conversion and rope flattening.
    ///
    /// # Errors
    ///
    /// Propagates conversion failures. Returns `None` if the byte budget would be exceeded.
    pub fn read(&mut self, value: JsString<'js>) -> rquickjs::Result<Option<CString<'js, Utf8>>> {
        let units: usize = self.length.call((value.clone(),))?;
        if units > self.remaining() {
            return Ok(None);
        }
        let text = value.to_cstring()?;
        if text.len() > self.remaining() {
            return Ok(None);
        }
        let text = text.validate()?;
        Ok(self.charge(text.len()).ok().map(|()| text))
    }

    /// Copies the UTF-8 text of `value` after reserving its bytes.
    ///
    /// # Errors
    ///
    /// Rejects invalid text and strings exceeding the remaining budget.
    pub fn copy(&mut self, value: JsString<'js>) -> Result<String, String> {
        self.read(value)
            .map_err(|error| error.to_string())?
            .map(|text| text.as_str().to_owned())
            .ok_or_else(|| BYTE_LIMIT.into())
    }

    /// Keeps the reservation after its event has been queued.
    pub fn commit(mut self) {
        self.used = 0;
    }
}

impl Drop for TextBudget<'_, '_> {
    /// Returns all bytes reserved for a conversion that was discarded.
    fn drop(&mut self) {
        self.available.set(self.available.get() + self.used);
    }
}

/// Reads and coerces `key` on an `exception` within the `text` allowance.
///
/// # Errors
///
/// Returns the byte-limit diagnostic for an oversized field.
pub fn exception_text<'js>(
    exception: &Exception<'js>,
    key: &str,
    text: &mut TextBudget<'_, 'js>,
) -> Result<Option<CString<'js, Utf8>>, &'static str> {
    let value = exception
        .as_object()
        .get::<_, Option<Coerced<JsString<'js>>>>(key);
    match value {
        Ok(Some(Coerced(value))) => bounded_error_text(value, text),
        _ => Ok(None),
    }
}

/// Coerces a thrown `value` to text within the shared `text` allowance.
///
/// # Errors
///
/// Returns the byte-limit diagnostic for an oversized string.
pub fn coerce_text<'js>(
    value: Value<'js>,
    text: &mut TextBudget<'_, 'js>,
) -> Result<Option<CString<'js, Utf8>>, &'static str> {
    match value.get::<Coerced<JsString<'js>>>() {
        Ok(Coerced(value)) => bounded_error_text(value, text),
        Err(_) => Ok(None),
    }
}

/// Returns borrowed diagnostic `value` after debiting `text`.
///
/// # Errors
///
/// Returns the byte-limit diagnostic when the value will not fit.
fn bounded_error_text<'js>(
    value: JsString<'js>,
    text: &mut TextBudget<'_, 'js>,
) -> Result<Option<CString<'js, Utf8>>, &'static str> {
    match text.read(value) {
        Ok(None) => Err(BYTE_LIMIT),
        Ok(Some(value)) => Ok(Some(value)),
        Err(_) => Ok(None),
    }
}

/// Converts a JavaScript number or value dictionary to a [`ScriptValue`].
///
/// # Errors
///
/// Rejects unsupported values and invalid dictionary fields.
pub fn script_value<'js>(
    value: &Value<'js>,
    text: &mut TextBudget<'_, 'js>,
) -> Result<ScriptValue, String> {
    if let Some(number) = value.as_number() {
        return Ok(number.into());
    }
    let Some(dict) = value.as_object() else {
        return Err("expected a number or a value dictionary".into());
    };
    let number = match number_field(dict, "double", text)? {
        Some(number) => number,
        None => number_field(dict, "decimal", text)?
            .ok_or("value dictionary has no \"double\" or \"decimal\"")?,
    };
    let unit = match string_field(dict, "unitId", text)? {
        Some(id) => Some(id),
        None => string_field(dict, "unit", text)?,
    };
    let unit_id = match unit {
        Some(id) => Some(id),
        None => string_field(dict, "type", text)?.filter(|kind| kind == DATE),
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

/// Converts the unit dictionary `dict` to an engine unit specification within
/// the `text` budget.
///
/// # Errors
///
/// Rejects missing or invalid fields, oversized aliases and oversized display formats.
pub fn unit_spec<'js>(
    dict: &Object<'js>,
    text: &mut TextBudget<'_, 'js>,
) -> Result<UnitSpec, String> {
    let id = required_string(dict, "id", text)?;
    let phrases = default_to_id(phrases(dict, text)?, &id, text)?;
    let base_unit_id = required_string(dict, "baseUnitId", text)?;
    let format = string_field(dict, "format", text)?.filter(|value| !value.is_empty());
    if format.as_deref().unwrap_or(&id).len() > MAX_UNIT_FORMAT_BYTES {
        return Err(format!(
            "unit format exceeds the {MAX_UNIT_FORMAT_BYTES}-byte limit"
        ));
    }
    let format = default_to_id(format, &id, text)?;
    let ratio = number_field(dict, "ratio", text)?.ok_or("missing \"ratio\"")?;
    let international_symbol = string_field(dict, "internationalSymbol", text)?;
    check_aliases(&id, &phrases, international_symbol.as_deref())?;
    Ok(UnitSpec {
        phrases,
        base_unit_id,
        format,
        ratio,
        international_symbol,
        id,
    })
}

/// Converts the function dictionary `dict` to an engine function
/// specification within the `text` budget.
///
/// # Errors
///
/// Rejects a missing or invalid ID or any invalid or oversized alias.
pub fn function_spec<'js>(
    dict: &Object<'js>,
    text: &mut TextBudget<'_, 'js>,
) -> Result<FunctionSpec, String> {
    let id = required_string(dict, "id", text)?;
    let phrases = default_to_id(phrases(dict, text)?, &id, text)?;
    check_aliases(&id, &phrases, None)?;
    Ok(FunctionSpec { phrases, id })
}

/// Checks the ID, comma-separated phrases and optional symbol before registration.
///
/// # Errors
///
/// Returns a diagnostic when any alias is longer than the byte limit.
fn check_aliases(id: &str, phrases: &str, symbol: Option<&str>) -> Result<(), String> {
    let mut aliases = phrases.split(',').map(str::trim).chain([id]).chain(symbol);
    if aliases.any(|alias| alias.len() > MAX_ALIAS_BYTES) {
        return Err(format!(
            "extension alias exceeds the {MAX_ALIAS_BYTES}-byte limit"
        ));
    }
    Ok(())
}

/// Uses `value` if present, or reserves and copies the fallback `id`.
///
/// # Errors
///
/// Rejects a fallback that exceeds the `text` budget.
fn default_to_id(
    value: Option<String>,
    id: &str,
    text: &mut TextBudget<'_, '_>,
) -> Result<String, String> {
    if let Some(value) = value {
        return Ok(value);
    }
    text.charge(id.len())?;
    Ok(id.into())
}

/// Returns aliases from `dict` as a comma-separated string, if provided.
///
/// # Errors
///
/// Rejects invalid values and arrays longer than the alias limit.
fn phrases<'js>(
    dict: &Object<'js>,
    text: &mut TextBudget<'_, 'js>,
) -> Result<Option<String>, String> {
    let value: Value<'_> = dict.get("phrases").map_err(|e| e.to_string())?;
    if let Some(array) = value.as_array() {
        let count = array
            .as_object()
            .get::<_, f64>("length")
            .map_err(|e| e.to_string())?;
        if !(0.0..=MAX_PHRASES as f64).contains(&count) || count.fract() != 0.0 {
            return Err(format!("expected at most {MAX_PHRASES} phrases"));
        }
        let mut joined = String::new();
        for index in 0..count as usize {
            if index != 0 {
                text.charge(", ".len())?;
                joined.push_str(", ");
            }
            let part: JsString<'js> = array
                .get(index)
                .map_err(|_| "\"phrases\" must be a string")?;
            let part = text
                .read(part)
                .map_err(|e| e.to_string())?
                .ok_or(BYTE_LIMIT)?;
            joined.push_str(part.as_str());
        }
        return Ok(Some(joined));
    }
    optional_string(value, "phrases", text)
}

/// Reads `key` from `dict` and returns a nonblank string.
///
/// # Errors
///
/// Rejects missing, blank or non-string values and failed property reads.
fn required_string<'js>(
    dict: &Object<'js>,
    key: &str,
    text: &mut TextBudget<'_, 'js>,
) -> Result<String, String> {
    string_field(dict, key, text)?
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("missing \"{key}\""))
}

/// Reads `key` from `dict` as a string, retaining blank values.
/// Missing and null values return `None`.
///
/// # Errors
///
/// Rejects non-string values and failed property reads.
fn string_field<'js>(
    dict: &Object<'js>,
    key: &str,
    text: &mut TextBudget<'_, 'js>,
) -> Result<Option<String>, String> {
    let value: Value<'_> = dict.get(key).map_err(|e| e.to_string())?;
    optional_string(value, key, text)
}

/// Copies the optional string `value` for `key` within the `text` budget.
///
/// # Errors
///
/// Rejects non-string, invalid or oversized values.
fn optional_string<'js>(
    value: Value<'js>,
    key: &str,
    text: &mut TextBudget<'_, 'js>,
) -> Result<Option<String>, String> {
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    match value.as_string() {
        Some(s) => text.copy(s.clone()).map(Some),
        None => Err(format!("\"{key}\" must be a string")),
    }
}

/// Reads `key` from `dict` as a number, including numeric strings.
/// Missing and null fields return `None`.
///
/// # Errors
///
/// Rejects invalid numbers and failed property reads.
fn number_field<'js>(
    dict: &Object<'js>,
    key: &str,
    text: &mut TextBudget<'_, 'js>,
) -> Result<Option<f64>, String> {
    let value: Value<'_> = dict.get(key).map_err(|e| e.to_string())?;
    if value.is_undefined() || value.is_null() {
        return Ok(None);
    }
    if let Some(number) = value.as_number() {
        return Ok(Some(number));
    }
    if let Some(string) = value.into_string() {
        let number = text
            .read(string)
            .map_err(|e| e.to_string())?
            .ok_or(BYTE_LIMIT)?;
        if let Ok(number) = number.as_str().trim().parse::<f64>() {
            return Ok(Some(number));
        }
    }
    Err(format!("\"{key}\" must be a number"))
}
