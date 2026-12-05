//! Calculated values and how they read in the result column.

use std::fmt::Write;

use chrono::format::{Fixed, Item, Numeric, Padding, StrftimeItems};
use chrono::{DateTime, Locale, NaiveDateTime, Offset, Timelike};
use chrono_tz::Tz;

use crate::format;
use crate::num::Num;
use crate::units::{Dim, UnitRef, UnitTable, unit_index};
use crate::vocab::{NumFmt, Vocab};
use crate::{Config, EvalContext};

/// The chain a fractional duration is spelled out in (§1.2, §7 [oracle]).
const DURATION_CHAIN: [&str; 7] = ["year", "month", "week", "day", "hour", "minute", "second"];

/// What a number measures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Unit {
    None,
    Percent,
    Phys(UnitRef),
    Currency(u16),
}

/// A number with a unit and the representation the line asked for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quantity {
    pub n: Num,
    pub unit: Unit,
    pub fmt: NumFmt,
}

/// A point in time, in the zone it is shown in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Moment {
    pub at: DateTime<Tz>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Value {
    Q(Quantity),
    Date(Moment),
}

/// Why a line has no result. `empty` is Numi's empty value (a function
/// called with the wrong arguments), which starts the grand total over;
/// any other failure is NaN, which empties it for good (§5 [oracle]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EvalError {
    pub empty: bool,
}

pub type Eval<T> = Result<T, EvalError>;

/// Return a line error that invalidates the grand total.
///
/// # Errors
/// Always returns a non-empty evaluation error.
pub fn fail<T>() -> Eval<T> {
    Err(EvalError { empty: false })
}

/// Return an empty-value error that resets the grand total.
///
/// # Errors
/// Always returns an empty-value evaluation error.
pub fn fail_empty<T>() -> Eval<T> {
    Err(EvalError { empty: true })
}

impl Moment {
    /// Return this instant's wall time when it fits Chrono's date range.
    pub fn local(self) -> Option<NaiveDateTime> {
        self.at
            .naive_utc()
            .checked_add_offset(self.at.offset().fix())
    }
}

impl Quantity {
    /// Create a unitless decimal-format quantity from the given number.
    pub fn plain(n: Num) -> Self {
        Self {
            n,
            unit: Unit::None,
            fmt: NumFmt::Decimal,
        }
    }

    /// Create a decimal-format quantity from the given number and unit.
    pub fn with(n: Num, unit: Unit) -> Self {
        Self {
            n,
            unit,
            fmt: NumFmt::Decimal,
        }
    }

    /// Replace the number while keeping this quantity's unit and format.
    pub fn map(self, n: Num) -> Self {
        Self { n, ..self }
    }
}

impl Value {
    /// Wrap the given number as a unitless value.
    pub fn plain(n: Num) -> Self {
        Value::Q(Quantity::plain(n))
    }

    /// Format this value using the vocabulary, display settings and current date.
    pub fn display(&self, vocab: &Vocab, config: &Config, ctx: &EvalContext) -> String {
        match self {
            Value::Q(q) => display_quantity(q, vocab, config),
            Value::Date(m) => display_moment(m, ctx, config.date_time),
        }
    }
}

/// `<id>.format` rendering (§1.1, §7): a template with `%@` takes the
/// number in its place (`$%@` → `$5`); any other format follows the number
/// after a space (`5 m`, `36 ″`). `%%` is a literal percent sign, so the
/// percent format `%%` renders `20 %`.
fn apply_template(template: &str, number: &str) -> String {
    let filled = if template.contains("%@") {
        template.replace("%@", number)
    } else {
        format!("{number} {template}")
    };
    filled.replace("%%", "%")
}

/// Render the quantity with its unit and the configured number format.
/// A negative value keeps its sign even when it rounds to zero (§7 [oracle]).
fn display_quantity(q: &Quantity, vocab: &Vocab, config: &Config) -> String {
    if let Some(compound) = compound_duration(q, vocab, config) {
        return compound;
    }
    let currency = matches!(q.unit, Unit::Currency(_));
    let number = format::with_format(q.n.abs(), q.fmt, config, currency);
    let body = match q.unit {
        Unit::None => number.clone(),
        Unit::Percent => apply_template("%%", &number),
        Unit::Phys(unit) => apply_template(&vocab.unit_format(unit), &number),
        Unit::Currency(c) => apply_template(&vocab.currency_format(c), &number),
    };
    if q.n.is_negative() {
        format!("-{body}")
    } else {
        body
    }
}

/// A time value with a fractional amount, spelled out from its own unit
/// down to whole seconds: `1.5 h` → `1 h 30 min`, `400 days in years` →
/// `1 yr 1 mon. 5 day`. Zero parts are skipped except the first; every
/// non-zero part carries the sign (`-1 h -30 min`, `0 h -30 min`). Whole
/// amounts and seconds print plainly (`1.5 s`).
/// Round to a microsecond before decomposing to preserve exact seconds
/// when unit conversion introduced a small rounding difference.
fn compound_duration(q: &Quantity, vocab: &Vocab, config: &Config) -> Option<String> {
    let Unit::Phys(unit) = q.unit else {
        return None;
    };
    if q.fmt != NumFmt::Decimal || q.n.is_integer() || unit.prefix.is_some() || unit.power != 1 {
        return None;
    }
    if vocab.dim(unit) != Dim::Time {
        return None;
    }
    let start = DURATION_CHAIN
        .iter()
        .position(|id| vocab.unit_def(unit).id == *id)
        .filter(|&i| i + 1 < DURATION_CHAIN.len())?;
    let ratio = |id: &str| {
        unit_index(&vocab.units, id)
            .map(|i| vocab.ratio(UnitRef::plain(i), crate::doc::DEFAULT_ENV))
    };
    let sign = if q.n.is_negative() { "-" } else { "" };
    let mut remaining = q.n.abs().mul(ratio(DURATION_CHAIN[start])?).round_dp(6);
    let mut parts = Vec::new();
    for (i, id) in DURATION_CHAIN.iter().enumerate().skip(start) {
        let size = ratio(id)?;
        let count = remaining.div(size)?.map_integer(|d| d.trunc(), f64::trunc);
        remaining = remaining.sub(count.mul(size));
        if i == start || !count.is_zero() {
            let unit = UnitRef::plain(unit_index(&vocab.units, id)?);
            let number = format::number(count, config, false);
            let sign = if count.is_zero() { "" } else { sign };
            parts.push(format!(
                "{sign}{}",
                apply_template(&vocab.unit_format(unit), &number)
            ));
        }
    }
    Some(parts.join(" "))
}

/// Format the moment with the configured short styles. Noon shows its date,
/// other times today show their time, and other days show both.
fn display_moment(m: &Moment, ctx: &EvalContext, locale: Option<Locale>) -> String {
    let date = || {
        let pattern = match locale {
            None | Some(Locale::en_US) => "%-m/%-d/%y",
            Some(Locale::de_DE | Locale::de_DE_euro) => "%d.%m.%y",
            Some(_) => "%x",
        };
        let mut out = String::new();
        if write!(
            out,
            "{}",
            m.at.format_localized(pattern, locale.unwrap_or(Locale::en_US))
        )
        .is_ok()
        {
            out
        } else {
            m.at.format("%Y-%m-%d").to_string()
        }
    };
    if m.at.hour() == 12 && m.at.minute() == 0 {
        return date();
    }
    let time = short_time(m, locale);
    let today = Moment {
        at: ctx.now.with_timezone(&ctx.local_tz),
    }
    .local();
    if today.is_some_and(|today| m.at.date_naive() == today.date()) {
        time
    } else {
        format!("{}, {time}", date())
    }
}

/// Format a moment's local time to the minute using the given regional style.
fn short_time(m: &Moment, locale: Option<Locale>) -> String {
    let Some(locale) = locale.filter(|locale| *locale != Locale::en_US) else {
        return m.at.format("%-I:%M %p").to_string();
    };
    let mut items = Vec::new();
    let mut source = StrftimeItems::new_with_locale("%X", locale).peekable();
    while let Some(item) = source.next() {
        match item {
            Item::Numeric(Numeric::Second, _) => {
                if matches!(
                    items.last(),
                    Some(Item::Literal(":" | "." | "ཀསར་ཆ") | Item::Space(_))
                ) {
                    items.pop();
                }
                if matches!(source.peek(), Some(Item::Literal("秒" | "초"))) {
                    source.next();
                }
            }
            Item::Fixed(Fixed::TimezoneName | Fixed::TimezoneOffset) => {
                if matches!(items.last(), Some(Item::Space(_))) {
                    items.pop();
                }
            }
            Item::Numeric(Numeric::Hour12, _) => {
                items.push(Item::Numeric(Numeric::Hour12, Padding::None))
            }
            _ => items.push(item),
        }
    }
    let mut out = String::new();
    if write!(
        out,
        "{}",
        m.at.format_localized_with_items(items.iter(), locale)
    )
    .is_ok()
    {
        out.trim().to_owned()
    } else {
        m.at.format("%H:%M").to_string()
    }
}
