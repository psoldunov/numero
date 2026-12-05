//! Evaluating an expression tree against the document's state (§2.4, §3).
//!
//! Units follow Numi 3.35 as the oracle shows it (§2.4 [oracle]): `+ −`
//! convert the left operand into the right one's unit and keep that unit
//! (`5 m + 3 ft` = `19.4 ft`); a bare number takes the other side's unit.
//! `×` keeps the right operand's unit when it has one, without converting
//! or compounding (`2 m × 3 m` = `6 m`); `÷` by a value with a unit drops
//! both units without converting (`5 m / 2 cm` = 2.5); `mod` and `^` keep
//! the left unit. A percentage on the right of `+ − ×` is relative to the
//! left (`100 + 20%` = 120). Failures (incompatible units, missing rates,
//! division by zero) leave the line without a result, as Numi's NaN does.

use std::collections::HashMap;

use crate::dates;
use crate::ext::ExtFunction;
use crate::functions;
use crate::num::Num;
use crate::parser::{BinOp, Expr, Target};
use crate::units::{UnitEnv, UnitRef, UnitTable};
use crate::value::{Eval, Quantity, Unit, Value, fail};
use crate::vocab::{NumFmt, PctOp, Vocab};
use crate::{EvalContext, Rates};

/// The source digits of Euler's number. The numeric parser chooses the stored precision.
pub const E: &str =
    "2.718281828459045235360287471352662497757247093699959574966967627724076630353547";

/// Everything an expression can refer to.
#[derive(Debug)]
pub struct Scope<'a> {
    pub rates: &'a Rates,
    pub vocab: &'a Vocab,
    pub ctx: &'a EvalContext,
    pub vars: &'a HashMap<String, Value>,
    /// The result of the line directly above, if it had one.
    pub prev: Option<&'a Value>,
    /// The consecutive block above this line, folded top to bottom with addition.
    pub block_sum: Option<Eval<Value>>,
    /// The number of values in the consecutive block above this line.
    pub block_count: usize,
    pub env: UnitEnv,
    pub functions: &'a [ExtFunction],
}

/// Evaluate an expression against the scope and reject unrepresentable results.
/// Numi's double-to-decimal conversion supplies π. An empty previous line
/// counts as zero in the left operand of addition. Zone conversions apply
/// after now (§1.5, §5, §8.3 [oracle]).
///
/// # Errors
/// Returns a line error for invalid operations or non-displayable values.
pub fn eval(expr: &Expr, scope: &Scope<'_>) -> Eval<Value> {
    let value = match expr {
        Expr::Num(n, fmt) => Ok(Value::Q(Quantity {
            n: *n,
            unit: Unit::None,
            fmt: *fmt,
        })),
        Expr::Var(name) => scope.vars.get(name).copied().map_or_else(fail, Ok),
        Expr::Pi => Ok(Value::plain(
            Num::from_double(std::f64::consts::PI).unwrap_or(Num::ZERO),
        )),
        Expr::E => Ok(Value::plain(Num::exact(E))),
        Expr::Prev => scope.prev.copied().map_or_else(fail, Ok),
        Expr::Sum => total(scope),
        Expr::Avg => average(scope),
        Expr::Date(word) => dates::date_word(*word, scope.ctx),
        Expr::Now(zone) => Ok(dates::now(*zone, scope.ctx)),
        Expr::Clock { .. } | Expr::Meridiem(..) => dates::clock(expr, None, scope.ctx),
        Expr::InZone(inner, tz) => dates::in_zone(inner, *tz, scope),
        Expr::Day(day, month) => dates::day_of_month(eval(day, scope)?, *month, scope.ctx),
        Expr::Neg(inner) => negate(eval(inner, scope)?),
        Expr::Bin(op, a, b) => binary(*op, eval(a, scope)?, eval(b, scope)?, scope),
        Expr::Add(terms) => add_terms(terms, scope),
        Expr::Pct(op, a, b) => percent_op(
            *op,
            quantity(eval(a, scope)?)?,
            quantity(eval(b, scope)?)?,
            scope,
        ),
        Expr::Percent(inner) => with_unit(eval(inner, scope)?, Unit::Percent),
        Expr::Unit(inner, unit) => with_unit(eval(inner, scope)?, Unit::Phys(*unit)),
        Expr::Currency(inner, c) => with_currency(eval(inner, scope)?, *c, scope),
        Expr::Scale(inner, factor) => {
            let q = quantity(eval(inner, scope)?)?;
            Ok(Value::Q(q.map(q.n.mul(*factor))))
        }
        Expr::Call(func, args) => {
            let values = args
                .iter()
                .map(|a| eval(a, scope))
                .collect::<Eval<Vec<_>>>()?;
            functions::call(*func, &values, scope)
        }
        Expr::Convert(inner, target) => {
            let value = eval(inner, scope)?;
            let converts_zone = matches!(inner.as_ref(), Expr::Now(_));
            match (value, target) {
                (_, Target::Zone(_) | Target::Local) if !converts_zone => Ok(value),
                _ => convert(value, *target, scope),
            }
        }
    }?;
    valid_result(value)
}

/// Evaluate the terms in the supplied scope and apply their operators in order.
///
/// # Errors
/// Returns the first term or arithmetic error.
fn add_terms(terms: &[(BinOp, Expr)], scope: &Scope<'_>) -> Eval<Value> {
    let terms = if scope.prev.is_none() && matches!(terms, [(_, Expr::Prev), (BinOp::Add, _), ..]) {
        &terms[1..]
    } else {
        terms
    };
    let Some(((_, first), rest)) = terms.split_first() else {
        return fail();
    };
    rest.iter().try_fold(eval(first, scope)?, |a, (op, b)| {
        binary(*op, a, eval(b, scope)?, scope)
    })
}

/// Return the calculated value when it can be stored and displayed.
///
/// # Errors
/// Returns a line error for non-finite quantities or out-of-range wall times.
fn valid_result(value: Value) -> Eval<Value> {
    match value {
        Value::Q(q) if !q.n.is_finite() => fail(),
        Value::Date(m) if m.local().is_none() => fail(),
        _ => Ok(value),
    }
}

/// Extract a quantity from a calculated value.
///
/// # Errors
/// Returns a line error for a date.
pub fn quantity(value: Value) -> Eval<Quantity> {
    match value {
        Value::Q(q) => Ok(q),
        Value::Date(_) => fail(),
    }
}

/// Negate the quantity's number while keeping its unit and format.
///
/// # Errors
/// Returns a line error for a date.
fn negate(value: Value) -> Eval<Value> {
    let q = quantity(value)?;
    Ok(Value::Q(q.map(q.n.neg())))
}

/// Apply the unit to a bare number or keep the same existing unit.
///
/// # Errors
/// Returns a line error for a date or conflicting unit.
fn with_unit(value: Value, unit: Unit) -> Eval<Value> {
    let q = quantity(value)?;
    match q.unit {
        Unit::None => Ok(Value::Q(Quantity { unit, ..q })),
        existing if existing == unit => Ok(Value::Q(q)),
        _ => fail(),
    }
}

/// Express a quantity in the given currency using the scope's exchange rates.
///
/// # Errors
/// Returns a line error for non-currency units, dates or missing rates.
fn with_currency(value: Value, code: u16, scope: &Scope<'_>) -> Eval<Value> {
    let q = quantity(value)?;
    match q.unit {
        Unit::None => Ok(Value::Q(Quantity {
            unit: Unit::Currency(code),
            ..q
        })),
        Unit::Currency(from) => Ok(Value::Q(Quantity::with(
            currency(q.n, from, code, scope)?,
            Unit::Currency(code),
        ))),
        _ => fail(),
    }
}

/// Return the scope's cached block sum, using the bottom line's unit (§5).
///
/// # Errors
///
/// Returns a line error for an empty or incompatible block.
fn total(scope: &Scope<'_>) -> Eval<Value> {
    scope.block_sum.unwrap_or_else(fail)
}

/// Return the scope's block total divided by its count.
///
/// # Errors
/// Returns a line error for an empty or incompatible block.
fn average(scope: &Scope<'_>) -> Eval<Value> {
    if scope.block_count == 0 {
        return fail();
    }
    let count = Num::int(i64::try_from(scope.block_count).unwrap_or(i64::MAX));
    let sum = quantity(total(scope)?)?;
    let n = sum.n.div(count).map_or_else(fail, Ok)?;
    Ok(Value::Q(sum.map(n)))
}

/// Combine both operands with the operator and scope's conversions.
///
/// # Errors
/// Returns a line error if the operation fails or its result is unrepresentable.
pub fn binary(op: BinOp, a: Value, b: Value, scope: &Scope<'_>) -> Eval<Value> {
    let value = match (a, b) {
        (Value::Q(a), Value::Q(b)) => arith(op, a, b, scope).map(Value::Q),
        (Value::Date(d), Value::Q(q)) if matches!(op, BinOp::Add | BinOp::Sub) => {
            dates::shift(d, q, op == BinOp::Sub, scope)
        }
        (Value::Q(q), Value::Date(d)) if op == BinOp::Add => dates::shift(d, q, false, scope),
        (Value::Date(a), Value::Date(b)) if op == BinOp::Sub => Ok(dates::difference(a, b, scope)),
        _ => fail(),
    }?;
    valid_result(value)
}

/// Apply the operator to both quantities using the scope's conversions.
/// The right operand's numeral system wins when it specifies one. A power
/// preserves its base's unit, just as on Numi.
///
/// # Errors
/// Returns a line error for invalid arithmetic or incompatible quantities.
fn arith(op: BinOp, a: Quantity, b: Quantity, scope: &Scope<'_>) -> Eval<Quantity> {
    let fmt = if b.fmt == NumFmt::Decimal {
        a.fmt
    } else {
        b.fmt
    };
    let result = match op {
        BinOp::Add => add(a, b, false, scope),
        BinOp::Sub => add(a, b, true, scope),
        BinOp::Mul => Ok(multiply(a, b)),
        BinOp::Div => divide(a, b),
        BinOp::Mod => modulo(a, b),
        BinOp::Pow => Ok(a.map(a.n.pow(b.n))),
        BinOp::And | BinOp::Or | BinOp::Xor | BinOp::Shl | BinOp::Shr => bitwise(op, a, b),
    }?;
    Ok(Quantity { fmt, ..result })
}

/// Add or subtract the quantities using the scope's conversions.
/// A percentage on the right is relative to the left operand.
///
/// # Errors
/// Returns a line error for incompatible units or missing rates.
fn add(a: Quantity, b: Quantity, subtract: bool, scope: &Scope<'_>) -> Eval<Quantity> {
    let combine = |x: Num, y: Num| if subtract { x.sub(y) } else { x.add(y) };
    match (a.unit, b.unit) {
        (Unit::Percent, Unit::Percent) | (Unit::None, Unit::None) | (Unit::Percent, Unit::None) => {
            Ok(a.map(combine(a.n, b.n)))
        }
        (_, Unit::Percent) => Ok(a.map(combine(a.n, a.n.mul(fraction(b.n))))),
        (Unit::None, _) => Ok(b.map(combine(a.n, b.n))),
        (_, Unit::None) => Ok(a.map(combine(a.n, b.n))),
        _ => {
            let a_n = convert_quantity(a, b.unit, scope)?;
            Ok(b.map(combine(a_n, b.n)))
        }
    }
}

/// Return the fractional equivalent of a percentage amount.
fn fraction(percent: Num) -> Num {
    percent.div(Num::HUNDRED).unwrap_or(Num::ZERO)
}

/// PercentageMultiplication for `x × p%` (`x × p/100`, in x's unit);
/// otherwise the plain product in the right operand's unit, or the left
/// one's when the right has none.
fn multiply(a: Quantity, b: Quantity) -> Quantity {
    match (a.unit, b.unit) {
        (_, Unit::Percent) => a.map(a.n.mul(fraction(b.n))),
        (_, Unit::None) => a.map(a.n.mul(b.n)),
        _ => b.map(a.n.mul(b.n)),
    }
}

/// By a plain number or a percentage, the left unit stays; by anything
/// with a unit, both units drop and nothing is converted.
///
/// # Errors
/// Returns a line error when the divisor is zero.
fn divide(a: Quantity, b: Quantity) -> Eval<Quantity> {
    let Some(n) = a.n.div(b.n) else {
        return fail();
    };
    match (a.unit, b.unit) {
        (Unit::Percent, Unit::Percent) => Ok(Quantity::plain(n)),
        (_, Unit::None | Unit::Percent) => Ok(a.map(n)),
        _ => Ok(Quantity::plain(n)),
    }
}

/// The remainder of the bare numbers, in the left operand's unit.
///
/// # Errors
/// Returns a line error when the divisor is zero.
fn modulo(a: Quantity, b: Quantity) -> Eval<Quantity> {
    a.n.rem(b.n).map_or_else(fail, |n| Ok(a.map(n)))
}

/// `& | xor << >>` on the integer parts, as Numi's `integerValue` (§2.4).
///
/// # Errors
/// Returns a line error if either operand's integer part is out of range.
fn bitwise(op: BinOp, a: Quantity, b: Quantity) -> Eval<Quantity> {
    let integer = |n: Num| n.map_integer(|d| d.trunc(), f64::trunc).to_i64();
    let (Some(x), Some(y)) = (integer(a.n), integer(b.n)) else {
        return fail();
    };
    let shift = |y: i64| u32::try_from(y).ok().filter(|s| *s < 64);
    let result = match op {
        BinOp::And => x & y,
        BinOp::Or => x | y,
        BinOp::Xor => x ^ y,
        BinOp::Shl => shift(y).map_or(0, |s| x.wrapping_shl(s)),
        _ => shift(y).map_or(0, |s| x >> s),
    };
    Ok(a.map(Num::int(result)))
}

/// The twelve percent operations of §3, minus the three `x ± × p%` forms
/// that live in [`add`] and [`multiply`]. The scope supplies conversions
/// from the left operand's unit into the right in “as a %” forms.
///
/// # Errors
/// Returns a line error for invalid operands, units or divisor.
fn percent_op(op: PctOp, a: Quantity, b: Quantity, scope: &Scope<'_>) -> Eval<Value> {
    let divided = |x: Num, y: Num| x.div(y).map_or_else(fail, Ok);
    if op.needs_percent_left() {
        if a.unit != Unit::Percent {
            return fail();
        }
        let p = a.n;
        let y = b.n;
        let n = match op {
            PctOp::Of => y.mul(fraction(p)),
            PctOp::On => y.add(y.mul(fraction(p))),
            PctOp::Off => y.sub(y.mul(fraction(p))),
            PctOp::OfWhatIs => divided(y, fraction(p))?,
            PctOp::OnWhatIs => divided(y.mul(Num::HUNDRED), Num::HUNDRED.add(p))?,
            _ => divided(y.mul(Num::HUNDRED), Num::HUNDRED.sub(p))?,
        };
        return Ok(Value::Q(b.map(n)));
    }
    let a_n = match (a.unit, b.unit) {
        (Unit::None, _) | (_, Unit::None) => a.n,
        _ => convert_quantity(a, b.unit, scope)?,
    };
    let b_n = b.n;
    let n = match op {
        PctOp::AsOf => divided(a_n, b_n)?.mul(Num::HUNDRED),
        PctOp::AsOn => divided(a_n.sub(b_n), b_n)?.mul(Num::HUNDRED),
        _ => divided(b_n.sub(a_n), b_n)?.mul(Num::HUNDRED),
    };
    Ok(Value::Q(Quantity::with(n, Unit::Percent)))
}

/// `q`'s number expressed in `unit`.
///
/// # Errors
/// Returns a line error for incompatible units or an unavailable conversion.
fn convert_quantity(q: Quantity, unit: Unit, scope: &Scope<'_>) -> Eval<Num> {
    let units = scope.vocab;
    match (q.unit, unit) {
        (Unit::Phys(from), Unit::Phys(to)) if units.dim(from) == units.dim(to) => units
            .convert(q.n, from, to, scope.env)
            .map_or_else(fail, Ok),
        (Unit::Currency(from), Unit::Currency(to)) => currency(q.n, from, to, scope),
        (from, to) if from == to => Ok(q.n),
        _ => fail(),
    }
}

/// Units of a currency one US dollar buys.
///
/// # Errors
/// Returns a line error when no positive, finite rate is available for the currency.
fn rate(code: u16, scope: &Scope<'_>) -> Eval<Num> {
    let name = scope
        .vocab
        .currencies
        .get(usize::from(code))
        .map_or("", |c| c.code.as_str());
    if name == "USD" {
        return Ok(Num::ONE);
    }
    match scope
        .rates
        .per_usd
        .get(name)
        .filter(|r| r.is_finite() && **r > 0.0)
    {
        Some(r) => Ok(Num::parse(&r.to_string()).unwrap_or(Num::Float(*r))),
        None => fail(),
    }
}

/// Convert the given number from one currency to another using the scope's rates.
///
/// # Errors
/// Returns a line error for missing or invalid rates.
pub fn currency(n: Num, from: u16, to: u16, scope: &Scope<'_>) -> Eval<Num> {
    if from == to {
        return Ok(n);
    }
    let usd = n.div(rate(from, scope)?).map_or_else(fail, Ok)?;
    Ok(usd.mul(rate(to, scope)?))
}

/// Convert the value to the target unit, zone or number format using the scope.
///
/// # Errors
/// Returns a line error for incompatible conversions.
fn convert(value: Value, target: Target, scope: &Scope<'_>) -> Eval<Value> {
    match (value, target) {
        (Value::Date(m), Target::Zone(tz)) => Ok(dates::to_zone(m, tz)),
        (Value::Date(m), Target::Local) => Ok(dates::to_zone(m, scope.ctx.local_tz)),
        (Value::Date(_), _) => fail(),
        (Value::Q(_), Target::Month) => fail(),
        (Value::Q(q), Target::Format(fmt)) => Ok(Value::Q(Quantity { fmt, ..q })),
        (Value::Q(q), Target::Unit(unit)) => convert_to(q, Unit::Phys(unit), scope),
        (Value::Q(q), Target::Currency(code)) => convert_to(q, Unit::Currency(code), scope),
        (Value::Q(q), Target::Percent) => convert_to(q, Unit::Percent, scope),
        (Value::Q(q), Target::Zone(_) | Target::Local) => Ok(Value::Q(q)),
    }
}

/// `in <unit>`: a bare number takes the unit; a quantity converts within
/// its base unit (§6).
///
/// # Errors
/// Returns a line error if the quantity's unit cannot be converted to the target.
fn convert_to(q: Quantity, unit: Unit, scope: &Scope<'_>) -> Eval<Value> {
    let n = match q.unit {
        Unit::None => q.n,
        _ => convert_quantity(q, unit, scope)?,
    };
    Ok(Value::Q(Quantity { n, unit, ..q }))
}

/// `UnitRef` for a unit id of the built-in table, for tests and helpers.
pub fn unit_ref(vocab: &Vocab, id: &str) -> Option<UnitRef> {
    crate::units::unit_index(&vocab.units, id).map(UnitRef::plain)
}
