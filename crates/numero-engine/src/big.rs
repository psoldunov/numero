//! Decimals beyond `rust_decimal`'s 28 digits.
//!
//! Numi computes with `NSDecimalNumber`: a 128-bit mantissa (38 or 39
//! decimal digits) and a base-10 exponent (§0). Integer powers and long
//! literals stay exact there (`10^38 + 1`, `2^100`, a 30-digit number), so
//! [`Big`] keeps the same shape: `±mantissa × 10^exponent` with a `u128`
//! mantissa, rounded half away from zero whenever a result needs more.
//! [`crate::num::Num`] only reaches for it when a `Decimal` overflows.

use rust_decimal::Decimal;

/// Significant digits a mantissa always holds (`10^38 < 2^128`).
const DIGITS: u32 = 38;
/// `10^38`, the scale a quotient is computed at.
const LIMIT: u128 = 10u128.pow(DIGITS);
/// Exponent range of `NSDecimal`.
const MIN_EXPONENT: i32 = -128;
const MAX_EXPONENT: i32 = 127;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Big {
    negative: bool,
    mantissa: u128,
    exponent: i32,
}

/// A 256-bit unsigned integer as two halves, for products and dividends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Wide {
    hi: u128,
    lo: u128,
}

impl Wide {
    /// Widen a 128-bit mantissa without changing its value.
    fn from(value: u128) -> Self {
        Self { hi: 0, lo: value }
    }

    /// The full product of two `u128`s.
    fn product(a: u128, b: u128) -> Self {
        const MASK: u128 = u64::MAX as u128;
        let (a_hi, a_lo) = (a >> 64, a & MASK);
        let (b_hi, b_lo) = (b >> 64, b & MASK);
        let low = a_lo * b_lo;
        let mid1 = a_hi * b_lo;
        let mid2 = a_lo * b_hi;
        let high = a_hi * b_hi;
        let (mid, mid_carry) = mid1.overflowing_add(mid2);
        let (lo, lo_carry) = low.overflowing_add(mid << 64);
        let hi = high + (mid >> 64) + (u128::from(mid_carry) << 64) + u128::from(lo_carry);
        Self { hi, lo }
    }

    /// Divide by a small number; returns the quotient and remainder.
    fn div_small(self, divisor: u64) -> (Self, u64) {
        let d = u128::from(divisor);
        let hi = self.hi / d;
        let mut rem = self.hi % d;
        let mut lo = 0u128;
        for shift in [64u32, 0] {
            let chunk = (rem << 64) | ((self.lo >> shift) & u128::from(u64::MAX));
            lo |= (chunk / d) << shift;
            rem = chunk % d;
        }
        (Self { hi, lo }, u64::try_from(rem).unwrap_or(0))
    }

    /// Return the quotient and remainder of this dividend divided by a non-zero `u128`.
    fn div_wide(self, divisor: u128) -> (Self, u128) {
        let mut quotient = Self { hi: 0, lo: 0 };
        let mut rem = 0u128;
        for bit in (0..256u32).rev() {
            let word = if bit >= 128 { self.hi } else { self.lo };
            let carry = rem >> 127;
            rem = (rem << 1) | ((word >> (bit % 128)) & 1);
            if carry == 1 || rem >= divisor {
                rem = rem.wrapping_sub(divisor);
                if bit >= 128 {
                    quotient.hi |= 1 << (bit - 128);
                } else {
                    quotient.lo |= 1 << bit;
                }
            }
        }
        (quotient, rem)
    }

    /// Add both wide integers, returning none when their sum does not fit.
    fn checked_add(self, other: Self) -> Option<Self> {
        let (lo, carry) = self.lo.overflowing_add(other.lo);
        let hi = self
            .hi
            .checked_add(other.hi)?
            .checked_add(u128::from(carry))?;
        Some(Self { hi, lo })
    }

    /// Subtract a wide integer whose magnitude is at most this one's.
    fn sub(self, other: Self) -> Self {
        let (lo, borrow) = self.lo.overflowing_sub(other.lo);
        Self {
            hi: self.hi - other.hi - u128::from(borrow),
            lo,
        }
    }

    /// Multiply this integer by ten, returning none if the result overflows.
    fn checked_times_ten(self) -> Option<Self> {
        let product = Self::product(self.lo, 10);
        let hi = self.hi.checked_mul(10)?.checked_add(product.hi)?;
        Some(Self { hi, lo: product.lo })
    }
}

impl Big {
    /// `±mantissa × 10^exponent` from a wide mantissa, rounded to fit a
    /// `u128`. If no digits are dropped, use the supplied rounding decision.
    /// Returns none outside `NSDecimal`'s exponent range.
    fn from_wide(
        negative: bool,
        mut mantissa: Wide,
        mut exponent: i32,
        round_up: bool,
    ) -> Option<Self> {
        let mut dropped = if round_up { 5 } else { 0 };
        while mantissa.hi != 0 || exponent < MIN_EXPONENT {
            if mantissa == Wide::from(0) {
                return Some(Self::ZERO);
            }
            (mantissa, dropped) = mantissa.div_small(10);
            exponent = exponent.checked_add(1)?;
        }
        let mut mantissa = mantissa.lo;
        if dropped >= 5 {
            mantissa = match mantissa.checked_add(1) {
                Some(m) => m,
                None => {
                    exponent = exponent.checked_add(1)?;
                    mantissa / 10 + 1
                }
            };
        }
        Self::normal(negative, mantissa, exponent)
    }

    /// Normalize the given signed magnitude within the exponent range,
    /// shifting excess positive exponent into the mantissa when it fits.
    fn normal(negative: bool, mut mantissa: u128, mut exponent: i32) -> Option<Self> {
        if mantissa == 0 {
            return Some(Self::ZERO);
        }
        while exponent > MAX_EXPONENT {
            mantissa = mantissa.checked_mul(10)?;
            exponent -= 1;
        }
        while exponent < MAX_EXPONENT && mantissa.is_multiple_of(10) {
            mantissa /= 10;
            exponent += 1;
        }
        Some(Self {
            negative,
            mantissa,
            exponent,
        })
    }

    pub const ZERO: Big = Big {
        negative: false,
        mantissa: 0,
        exponent: 0,
    };

    /// `±mantissa × 10^exponent`.
    pub fn new(negative: bool, mantissa: u128, exponent: i32) -> Option<Self> {
        Self::from_wide(negative, Wide::from(mantissa), exponent, false)
    }

    /// Widen the given small decimal without rounding.
    pub fn from_decimal(d: Decimal) -> Self {
        let scale = i32::try_from(d.scale()).unwrap_or(0);
        Self::new(d.is_sign_negative(), d.mantissa().unsigned_abs(), -scale).unwrap_or(Self::ZERO)
    }

    /// The same value as a `Decimal`, if it fits one exactly.
    pub fn to_decimal(self) -> Option<Decimal> {
        let mut mantissa = i128::try_from(self.mantissa).ok()?;
        let mut scale = 0u32;
        if self.exponent >= 0 {
            mantissa = mantissa.checked_mul(10i128.checked_pow(self.exponent.unsigned_abs())?)?;
        } else {
            scale = self.exponent.unsigned_abs();
        }
        if self.negative {
            mantissa = -mantissa;
        }
        Decimal::try_from_i128_with_scale(mantissa, scale).ok()
    }

    /// Parse a signed decimal literal with an optional point and exponent.
    /// Round excess digits and check the range after combining both scales.
    pub fn parse(text: &str) -> Option<Self> {
        let (text, exponent) = match text.split_once(['e', 'E']) {
            Some((mantissa, exponent)) => (mantissa, exponent.parse::<i32>().ok()?),
            None => (text, 0),
        };
        let negative = text.starts_with('-');
        let text = text.strip_prefix(['-', '+']).unwrap_or(text);
        let (int, frac) = text.split_once('.').unwrap_or((text, ""));
        if int.is_empty() && frac.is_empty()
            || !int.bytes().chain(frac.bytes()).all(|b| b.is_ascii_digit())
        {
            return None;
        }
        let digits: String = format!("{int}{frac}");
        let digits = digits.trim_start_matches('0');
        let exponent = i64::from(exponent) - i64::try_from(frac.len()).ok()?;
        let digits_len = i64::try_from(digits.len()).ok()?;
        let min_dropped = (i64::from(MIN_EXPONENT) - exponent).max(0);
        if digits_len == 0 || min_dropped > digits_len {
            return Some(Self::ZERO);
        }
        let max_kept = usize::try_from(digits_len - min_dropped).ok()?;
        let mut keep = max_kept.min(DIGITS as usize + 1);
        let mantissa = loop {
            if keep == 0 {
                break 0;
            }
            match digits[..keep].parse::<u128>() {
                Ok(m) => break m,
                Err(_) => keep -= 1,
            }
        };
        let dropped = i64::try_from(digits.len() - keep).ok()?;
        let round_up = digits.as_bytes().get(keep).is_some_and(|b| *b >= b'5');
        let mantissa = Wide::from(mantissa).checked_add(Wide::from(u128::from(round_up)))?;
        let exponent = i32::try_from(exponent + dropped).ok()?;
        Self::from_wide(negative, mantissa, exponent, false)
    }

    /// Convert this decimal to a double as Foundation's `Decimal.doubleValue` does.
    /// Assemble the unsigned mantissa from 16-bit words, high to low, then multiply
    /// or divide by ten once per exponent step, rounding in binary each time.
    /// Apply the decimal's sign to the resulting double.
    pub fn to_foundation_f64(self) -> f64 {
        let magnitude = (0..u128::BITS / u16::BITS).rev().fold(0.0, |value, index| {
            let word = ((self.mantissa >> (index * u16::BITS)) & u128::from(u16::MAX)) as u16;
            value * 65536.0 + f64::from(word)
        });
        let magnitude = (0..self.exponent.unsigned_abs()).fold(magnitude, |value, _| {
            if self.exponent < 0 {
                value / 10.0
            } else {
                value * 10.0
            }
        });
        if self.negative { -magnitude } else { magnitude }
    }

    /// Round this decimal to its nearest binary floating-point value.
    pub fn to_f64(self) -> f64 {
        let sign = if self.negative { "-" } else { "" };
        format!("{sign}{}e{}", self.mantissa, self.exponent)
            .parse()
            .unwrap_or(f64::NAN)
    }

    /// Return whether this decimal has a zero mantissa.
    pub fn is_zero(self) -> bool {
        self.mantissa == 0
    }

    /// Return whether this decimal is strictly negative.
    pub fn is_negative(self) -> bool {
        self.negative && self.mantissa != 0
    }

    /// Return whether this decimal has no fractional part.
    pub fn is_integer(self) -> bool {
        self.exponent >= 0 || self.mantissa == 0
    }

    /// Return this decimal with its sign reversed, keeping zero unsigned.
    pub fn neg(self) -> Self {
        Self {
            negative: !self.negative && self.mantissa != 0,
            ..self
        }
    }

    /// Return the unsigned magnitude of this decimal.
    pub fn abs(self) -> Self {
        Self {
            negative: false,
            ..self
        }
    }

    /// Add two decimals, aligning their mantissas in a wide integer so
    /// cancellation retains low digits before the result is rounded.
    /// Reserve room for a carry from adding the smaller aligned mantissa.
    /// Returns none if the sum's exponent is too large.
    pub fn add(self, other: Self) -> Option<Self> {
        if self.is_zero() {
            return Some(other);
        }
        if other.is_zero() {
            return Some(self);
        }
        let (a, b) = if self.exponent >= other.exponent {
            (self, other)
        } else {
            (other, self)
        };
        let shift = (a.exponent - b.exponent).unsigned_abs().min(DIGITS);
        let mut a_m = Wide::product(a.mantissa, 10u128.pow(shift));
        let mut a_e = a.exponent - i32::try_from(shift).unwrap_or(0);
        while a_e > b.exponent {
            let Some(scaled) = a_m.checked_times_ten().filter(|m| m.hi < u128::MAX) else {
                break;
            };
            a_m = scaled;
            a_e -= 1;
        }
        let shift = (a_e - b.exponent).unsigned_abs();
        let b_m = if shift == 0 {
            b.mantissa
        } else if shift <= DIGITS {
            let divisor = 10u128.pow(shift);
            b.mantissa / divisor + u128::from(b.mantissa % divisor >= divisor / 2)
        } else {
            0
        };
        let b_m = Wide::from(b_m);
        let (negative, mantissa) = match (a.negative, b.negative) {
            (x, y) if x == y => (x, a_m.checked_add(b_m)?),
            _ if a_m >= b_m => (a.negative, a_m.sub(b_m)),
            _ => (b.negative, b_m.sub(a_m)),
        };
        Self::from_wide(negative, mantissa, a_e, false)
    }

    /// Subtract the other decimal with wide alignment before rounding.
    /// Returns none if the result exceeds the exponent range.
    pub fn sub(self, other: Self) -> Option<Self> {
        self.add(other.neg())
    }

    /// Multiply the two decimal mantissas in a wide integer and round the product.
    /// Returns none if the result exceeds the exponent range.
    pub fn mul(self, other: Self) -> Option<Self> {
        Self::from_wide(
            self.negative != other.negative,
            Wide::product(self.mantissa, other.mantissa),
            self.exponent + other.exponent,
            false,
        )
    }

    /// Divide by the other decimal, widening the dividend before long division.
    /// The quotient has at least 37 significant digits before exponent rounding.
    /// Returns none for a zero divisor or an out-of-range exponent.
    pub fn div(self, other: Self) -> Option<Self> {
        if other.is_zero() {
            return None;
        }
        if self.is_zero() {
            return Some(Self::ZERO);
        }
        let mut dividend = self.mantissa;
        let mut shift = 0i32;
        while dividend <= u128::MAX / 10 {
            dividend *= 10;
            shift += 1;
        }
        let (quotient, remainder) = Wide::product(dividend, LIMIT).div_wide(other.mantissa);
        Self::from_wide(
            self.negative != other.negative,
            quotient,
            self.exponent - shift - other.exponent - i32::try_from(DIGITS).unwrap_or(0),
            remainder >= other.mantissa.div_ceil(2),
        )
    }

    /// Round to `dp` fraction digits, halves away from zero.
    pub fn round_dp(self, dp: u32) -> Self {
        let target = -i32::try_from(dp).unwrap_or(i32::MAX);
        if self.exponent >= target {
            return self;
        }
        let drop = (target - self.exponent).unsigned_abs();
        if drop > DIGITS {
            return Self::ZERO;
        }
        let divisor = 10u128.pow(drop);
        let mut mantissa = self.mantissa / divisor;
        if self.mantissa % divisor >= divisor / 2 {
            mantissa += 1;
        }
        Self::normal(self.negative, mantissa, target).unwrap_or(Self::ZERO)
    }

    /// Drop the fraction (towards zero).
    pub fn trunc(self) -> Self {
        if self.is_integer() {
            return self;
        }
        let drop = self.exponent.unsigned_abs();
        if drop > DIGITS {
            return Self::ZERO;
        }
        Self::normal(self.negative, self.mantissa / 10u128.pow(drop), 0).unwrap_or(Self::ZERO)
    }

    /// Return the nearest integer at or below this decimal.
    pub fn floor(self) -> Self {
        let t = self.trunc();
        if self.is_negative() && t != self {
            t.sub(Self::new(false, 1, 0).unwrap_or(Self::ZERO))
                .unwrap_or(t)
        } else {
            t
        }
    }

    /// Return the nearest integer at or above this decimal.
    pub fn ceil(self) -> Self {
        let t = self.trunc();
        if !self.is_negative() && t != self {
            t.add(Self::new(false, 1, 0).unwrap_or(Self::ZERO))
                .unwrap_or(t)
        } else {
            t
        }
    }

    /// The value as an integer, if it is one and fits.
    pub fn to_i128(self) -> Option<i128> {
        if !self.is_integer() {
            return None;
        }
        let mut value = i128::try_from(self.mantissa).ok()?;
        value = value.checked_mul(10i128.checked_pow(self.exponent.unsigned_abs())?)?;
        Some(if self.negative { -value } else { value })
    }

    /// Split this value into a mantissa with one integer digit and its power of ten.
    pub fn scientific_parts(self) -> (Self, i32) {
        if self.is_zero() {
            return (self, 0);
        }
        let places = i32::try_from(self.mantissa.ilog10()).unwrap_or(0);
        (
            Self::normal(self.negative, self.mantissa, -places).unwrap_or(self),
            self.exponent + places,
        )
    }

    /// Plain digits with a point, no sign and no exponent: `1000`,
    /// `0.25`, `333.33`.
    pub fn digits(self) -> String {
        let m = self.mantissa.to_string();
        if self.exponent >= 0 {
            return format!("{m}{}", "0".repeat(self.exponent.unsigned_abs() as usize));
        }
        let frac = self.exponent.unsigned_abs() as usize;
        if m.len() > frac {
            let (int, rest) = m.split_at(m.len() - frac);
            format!("{int}.{rest}")
        } else {
            format!("0.{}{m}", "0".repeat(frac - m.len()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Parse a test decimal from plain digits and an optional decimal point.
    ///
    /// # Panics
    /// Panics if the fixture is invalid.
    fn big(text: &str) -> Big {
        Big::parse(text).expect("literal")
    }

    /// Checks that parsed integers beyond the small decimal range retain their low digits.
    #[test]
    fn long_literals_stay_exact() {
        let n = big("123456789012345678901234567890");
        assert_eq!(n.digits(), "123456789012345678901234567890");
        let one = big("1");
        assert_eq!(
            n.add(one).map(Big::digits).as_deref(),
            Some("123456789012345678901234567891")
        );
    }

    /// Checks precision and rounding when multiplying or dividing wide decimals.
    #[test]
    fn products_and_quotients_round_to_38_digits() {
        let nines = big("99999999999999999999999999999");
        let nine = big("9");
        assert_eq!(
            nines.mul(nine).map(Big::digits).as_deref(),
            Some("899999999999999999999999999991")
        );
        let third = big("1000000000000000000000000000000")
            .div(big("3"))
            .expect("div");
        assert_eq!(
            third.round_dp(2).digits(),
            "333333333333333333333333333333.33"
        );
        assert_eq!(
            big("2")
                .div(big("3"))
                .map(|b| b.round_dp(2).digits())
                .as_deref(),
            Some("0.67")
        );
    }

    /// Checks the quotient and remainder of wide integer division by a small divisor.
    #[test]
    fn wide_division_by_small_numbers() {
        let w = Wide::product(u128::MAX, 10);
        let (q, r) = w.div_small(10);
        assert_eq!((q, r), (Wide::from(u128::MAX), 0));
    }

    /// Checks conversion to and from the small decimal type.
    #[test]
    fn decimals_round_trip() {
        let d = Decimal::new(-12345, 2);
        assert_eq!(Big::from_decimal(d).to_decimal(), Some(d));
    }
}
