//! Built-in functions (§9). `sin cos tan` read a unitless argument as
//! degrees and honour `rad`/`°`; `arcsin arccos arctan` answer in degrees,
//! with the `°` unit. `log b (x)` takes the base first and needs both;
//! `root n (x)` keeps the sign for odd roots of negatives; `fact x` is
//! Γ(x + 1). `sqrt`, `cbrt`, `abs` and the roundings keep the argument's
//! unit (§9 [oracle]). Every `f64` result comes back through Foundation's
//! double-to-decimal conversion ([`Num::from_double`]). Extension
//! functions run through [`crate::ext`].

use rust_decimal::Decimal;

use crate::dates;
use crate::eval::{Scope, quantity, unit_ref};
use crate::ext;
use crate::num::Num;
use crate::units::{Dim, UnitTable};
use crate::value::{Eval, Quantity, Unit, Value, fail, fail_empty};
use crate::vocab::Func;

/// Largest `x` for `fact x`; beyond it Γ(x + 1) overflows a double.
const MAX_FACTORIAL: f64 = 170.0;

/// An `f64` result as Numi stores it.
///
/// # Errors
/// Returns a line error for a non-finite result or exponent outside the decimal range.
fn clean(f: f64) -> Eval<Num> {
    Num::from_double(f).map_or_else(fail, Ok)
}

/// Extract the argument's numeric magnitude as a float.
///
/// # Errors
/// Returns a line error for a date.
fn plain_arg(value: Value) -> Eval<f64> {
    Ok(quantity(value)?.n.to_f64())
}

/// Check that the argument count falls in the given inclusive range.
///
/// # Errors
/// Returns an empty-value error if the argument count is wrong.
fn arity(args: &[Value], min: usize, max: usize) -> Eval<()> {
    if (min..=max).contains(&args.len()) {
        Ok(())
    } else {
        fail_empty()
    }
}

/// Call the given built-in or extension with its operands and evaluation scope.
///
/// # Errors
/// Returns a line error for invalid arguments or an invalid result.
pub fn call(func: Func, args: &[Value], scope: &Scope<'_>) -> Eval<Value> {
    if let Func::Custom(index) = func {
        return ext::call(index, args, scope);
    }
    match func {
        Func::Log => arity(args, 2, 2)?,
        Func::Root | Func::Round => arity(args, 1, 2)?,
        _ => arity(args, 1, 1)?,
    }
    let first = args[0];
    match func {
        Func::Sqrt => root_of(first, 2, f64::sqrt),
        Func::Cbrt => root_of(first, 3, f64::cbrt),
        Func::Root => nth_root(args),
        Func::Abs => keep_unit(first, |n| n.abs()),
        Func::Log => log(args),
        Func::Ln => plain(first, f64::ln),
        Func::Fact => factorial(first),
        Func::Round => round(args),
        Func::Ceil => keep_unit(first, |n| n.map_integer(|d: Decimal| d.ceil(), f64::ceil)),
        Func::Floor => keep_unit(first, |n| n.map_integer(|d: Decimal| d.floor(), f64::floor)),
        Func::Sin => trig(first, f64::sin, scope),
        Func::Cos => trig(first, f64::cos, scope),
        Func::Tan => trig(first, f64::tan, scope),
        Func::Asin => inverse_trig(first, f64::asin, scope),
        Func::Acos => inverse_trig(first, f64::acos, scope),
        Func::Atan => inverse_trig(first, f64::atan, scope),
        Func::Sinh => plain(first, f64::sinh),
        Func::Cosh => plain(first, f64::cosh),
        Func::Tanh => plain(first, f64::tanh),
        Func::FromUnix => dates::from_unix(first, scope.ctx),
        Func::Custom(_) => fail(),
    }
}

/// Apply a floating-point function to the argument and return a unitless value.
///
/// # Errors
/// Returns a line error for a date or an unrepresentable result.
fn plain(value: Value, f: fn(f64) -> f64) -> Eval<Value> {
    Ok(Value::plain(clean(f(plain_arg(value)?))?))
}

/// Apply a numeric function to the argument while keeping its unit and format.
///
/// # Errors
/// Returns a line error for a date.
fn keep_unit(value: Value, f: impl Fn(Num) -> Num) -> Eval<Value> {
    let q = quantity(value)?;
    Ok(Value::Q(q.map(f(q.n))))
}

/// `sqrt(16 m)` = `4 m`, `sqrt(16 m2)` = `4 m²`: computed in `f64` with
/// the unit unchanged, except that a power written `²`/`³` matching the
/// root goes away (`sqrt(16 km²)` = `4 km`).
///
/// # Errors
/// Returns a line error for a date or unrepresentable result.
fn root_of(value: Value, degree: u8, f: fn(f64) -> f64) -> Eval<Value> {
    let q = quantity(value)?;
    let n = clean(f(q.n.to_f64()))?;
    let unit = match q.unit {
        Unit::Phys(u) if u.superscript && u.power == degree => Unit::Phys(u.with_power(1)),
        other => other,
    };
    Ok(Value::Q(Quantity { n, unit, ..q }))
}

/// Read a degree and a radicand and return the corresponding unitless root.
///
/// # Errors
/// Returns a line error for missing arguments or an unrepresentable root.
fn nth_root(args: &[Value]) -> Eval<Value> {
    let [degree, x] = args else {
        return fail();
    };
    let (n, x) = (plain_arg(*degree)?, plain_arg(*x)?);
    let odd = n.fract() == 0.0 && (n as i64) % 2 != 0;
    let r = if x < 0.0 && odd {
        -(-x).powf(1.0 / n)
    } else {
        x.powf(1.0 / n)
    };
    Ok(Value::plain(clean(r)?))
}

/// Read a base and argument and return their unitless logarithm.
///
/// # Errors
/// Returns a line error when the arguments or result are invalid.
fn log(args: &[Value]) -> Eval<Value> {
    let [base, x] = args else {
        return fail_empty();
    };
    let result = plain_arg(*x)?.log2() / plain_arg(*base)?.log2();
    Ok(Value::plain(clean(result)?))
}

/// Γ(x + 1) in `f64`, as Numi's `tgamma`: whole numbers give the double
/// nearest the exact factorial, others use Lanczos.
///
/// # Errors
/// Returns a line error for dates, gamma poles or unrepresentable results.
fn factorial(value: Value) -> Eval<Value> {
    let x = plain_arg(value)?;
    if x > MAX_FACTORIAL || (x < 0.0 && x.fract() == 0.0) {
        return fail();
    }
    if x.fract() == 0.0 && x >= 0.0 {
        let n = x as i64;
        let exact = (2..=n).fold(Num::ONE, |acc, k| acc.mul(Num::int(k)));
        let nearest = exact
            .to_big_lossy()
            .and_then(|b| b.digits().parse::<f64>().ok())
            .unwrap_or(f64::NAN);
        return Ok(Value::plain(clean(nearest)?));
    }
    Ok(Value::plain(clean(gamma(x + 1.0))?))
}

/// Lanczos approximation (g = 7, n = 9), about 15 significant digits.
fn gamma(x: f64) -> f64 {
    const G: f64 = 7.0;
    const C: [f64; 9] = [
        0.999_999_999_999_809_9,
        676.520_368_121_885_1,
        -1_259.139_216_722_402_8,
        771.323_428_777_653_1,
        -176.615_029_162_140_6,
        12.507_343_278_686_905,
        -0.138_571_095_265_720_12,
        9.984_369_578_019_572e-6,
        1.505_632_735_149_311_6e-7,
    ];
    use std::f64::consts::PI;
    if x < 0.5 {
        return PI / ((PI * x).sin() * gamma(1.0 - x));
    }
    let x = x - 1.0;
    let t = x + G + 0.5;
    let sum = C
        .iter()
        .enumerate()
        .skip(1)
        .fold(C[0], |acc, (i, c)| acc + c / (x + i as f64));
    (2.0 * PI).sqrt() * t.powf(x + 0.5) * (-t).exp() * sum
}

/// Round the first argument to the optional decimal places, preserving its unit.
///
/// # Errors
/// Returns a line error if an argument is a date.
fn round(args: &[Value]) -> Eval<Value> {
    let digits = match args.get(1) {
        Some(d) => u32::try_from(plain_arg(*d)? as i64).unwrap_or(0),
        None => 0,
    };
    keep_unit(args[0], |n| n.round_dp(digits))
}

/// Evaluate the given trigonometric function on the argument in radians,
/// using the scope to convert units and treating unitless input as degrees.
/// Snap floating-point residue near zero to zero (as for sin(180°)).
///
/// # Errors
/// Returns a line error for invalid inputs or an unrepresentable result.
fn trig(value: Value, f: fn(f64) -> f64, scope: &Scope<'_>) -> Eval<Value> {
    let q = quantity(value)?;
    let (Some(radian), Some(degree)) = (
        unit_ref(scope.vocab, "radian"),
        unit_ref(scope.vocab, "degree"),
    ) else {
        return fail();
    };
    let from = match q.unit {
        Unit::Phys(u) if scope.vocab.dim(u) == Dim::Angle => u,
        _ => degree,
    };
    let radians = scope
        .vocab
        .convert(q.n, from, radian, scope.env)
        .unwrap_or(q.n);
    let result = f(radians.to_f64());
    let result = if result.abs() < 1e-15 { 0.0 } else { result };
    Ok(Value::plain(clean(result)?))
}

/// `arcsin`/`arccos`/`arctan`: computed in radians, answered in degrees
/// with the `°` unit, so `arctan 1 in rad` converts back (§9 [oracle]).
///
/// # Errors
/// Returns a line error for invalid inputs or an unavailable angle conversion.
fn inverse_trig(value: Value, f: fn(f64) -> f64, scope: &Scope<'_>) -> Eval<Value> {
    let radians = clean(f(plain_arg(value)?))?;
    let (Some(radian), Some(degree)) = (
        unit_ref(scope.vocab, "radian"),
        unit_ref(scope.vocab, "degree"),
    ) else {
        return fail();
    };
    let degrees = scope
        .vocab
        .convert(radians, radian, degree, scope.env)
        .map_or_else(fail, Ok)?;
    Ok(Value::Q(Quantity::with(degrees, Unit::Phys(degree))))
}
