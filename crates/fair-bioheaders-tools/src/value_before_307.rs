// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Test only: `Number` as it was before Tools#307 (the mantissa a
//! `BigInt`, converted with `num-bigint`'s quadratic decimal parse and
//! print), kept verbatim as the reference the differential tests in
//! `value.rs` compare the current implementation with. The only edits:
//! `pub(crate)`/`pub` visibility for the tests, `PY_INT_MAX_STR_DIGITS`
//! and `NumberKind` from the current module, and `int_text` (the old
//! serializer's `str(int)`).

#![allow(dead_code)]

use super::{NumberKind, PY_INT_MAX_STR_DIGITS};
use num_bigint::{BigInt, Sign};
use num_traits::{ToPrimitive, Zero};
use std::fmt;

/// An exact number: `mantissa * 10^exponent`, plus the source text.
#[derive(Clone, Debug)]
pub struct Number {
    kind: NumberKind,
    lexeme: String,
    mantissa: BigInt,
    exponent: i64,
}

impl PartialEq for Number {
    /// Numbers are equal when they have the same kind and the same exact value
    /// (the lexeme is provenance, not value).
    fn eq(&self, other: &Self) -> bool {
        self.kind == other.kind && self.canonical() == other.canonical()
    }
}

/// A number literal that could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NumberError;

impl Number {
    /// An integer from decimal digits with an optional sign, or `0x` hex digits
    /// (no sign), as YAML 1.2 core and JSON write them.
    pub fn parse_int(lexeme: &str) -> Result<Number, NumberError> {
        let (negative, body) = split_sign(lexeme);
        let mantissa =
            if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
                if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(NumberError);
                }
                BigInt::parse_bytes(hex.as_bytes(), 16).ok_or(NumberError)?
            } else if let Some(oct) = body.strip_prefix("0o") {
                if oct.is_empty() || !oct.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
                    return Err(NumberError);
                }
                BigInt::parse_bytes(oct.as_bytes(), 8).ok_or(NumberError)?
            } else {
                if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(NumberError);
                }
                BigInt::parse_bytes(body.as_bytes(), 10).ok_or(NumberError)?
            };
        Ok(Number {
            kind: NumberKind::Int,
            lexeme: lexeme.to_owned(),
            mantissa: if negative { -mantissa } else { mantissa },
            exponent: 0,
        })
    }

    /// A decimal: `[-+]?(digits[.digits*] | .digits)([eE][-+]?digits)?`.
    pub fn parse_decimal(lexeme: &str) -> Result<Number, NumberError> {
        let (negative, body) = split_sign(lexeme);
        let (significand, exp_text) = match body.find(['e', 'E']) {
            Some(index) => (&body[..index], Some(&body[index + 1..])),
            None => (body, None),
        };
        let (whole, fraction) = match significand.find('.') {
            Some(index) => (&significand[..index], &significand[index + 1..]),
            None => (significand, ""),
        };
        if whole.is_empty() && fraction.is_empty() {
            return Err(NumberError);
        }
        if !whole.bytes().all(|b| b.is_ascii_digit())
            || !fraction.bytes().all(|b| b.is_ascii_digit())
        {
            return Err(NumberError);
        }
        let mut exponent: i64 = 0;
        if let Some(text) = exp_text {
            let (exp_negative, digits) = split_sign(text);
            if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(NumberError);
            }
            // Exponents beyond i64 are absurd; refuse rather than wrap.
            let value: i64 = digits.parse().map_err(|_| NumberError)?;
            exponent = if exp_negative { -value } else { value };
        }
        let digits = format!("{whole}{fraction}");
        let digits = if digits.is_empty() {
            "0".to_owned()
        } else {
            digits
        };
        let mut mantissa = BigInt::parse_bytes(digits.as_bytes(), 10).ok_or(NumberError)?;
        if negative {
            mantissa = -mantissa;
        }
        exponent = exponent
            .checked_sub(fraction.len() as i64)
            .ok_or(NumberError)?;
        let mut number = Number {
            kind: NumberKind::Decimal,
            lexeme: lexeme.to_owned(),
            mantissa,
            exponent,
        };
        number.normalize()?;
        Ok(number)
    }

    /// A JSON number lexeme (RFC 8259 grammar; kind from the presence of `.`/`e`).
    pub fn parse_json(lexeme: &str) -> Result<Number, NumberError> {
        if lexeme.contains(['.', 'e', 'E']) {
            Number::parse_decimal(lexeme)
        } else {
            Number::parse_int(lexeme)
        }
    }

    /// An exact integer value with the given lexeme.
    pub fn from_bigint(value: BigInt, lexeme: String) -> Number {
        Number {
            kind: NumberKind::Int,
            lexeme,
            mantissa: value,
            exponent: 0,
        }
    }

    pub(crate) fn normalize(&mut self) -> Result<(), NumberError> {
        if self.mantissa.is_zero() {
            self.exponent = 0;
            return Ok(());
        }
        let ten = BigInt::from(10);
        while (&self.mantissa % &ten).is_zero() {
            self.mantissa /= &ten;
            self.exponent = self.exponent.checked_add(1).ok_or(NumberError)?;
        }
        Ok(())
    }

    /// The number's kind.
    pub fn kind(&self) -> NumberKind {
        self.kind
    }

    /// The source text, for example `0x1F` or `1.10`.
    pub fn lexeme(&self) -> &str {
        &self.lexeme
    }

    /// Whether the exact value is a mathematical integer (`1.0` is).
    pub fn is_integral(&self) -> bool {
        self.exponent >= 0
    }

    /// The exact value as an integer, when it is integral and the exponent is
    /// small enough to expand (|exponent| up to 4096 digits).
    pub fn to_bigint(&self) -> Option<BigInt> {
        if self.exponent < 0 || self.exponent > 4096 {
            return if self.mantissa.is_zero() {
                Some(BigInt::zero())
            } else {
                None
            };
        }
        Some(&self.mantissa * BigInt::from(10).pow(self.exponent as u32))
    }

    /// The value as `i64`, or `None` when it is not an integer in range.
    pub fn as_i64(&self) -> Option<i64> {
        self.to_bigint().and_then(|v| v.to_i64())
    }

    /// The nearest binary64, as Python's `float` reads the literal: a decimal
    /// `-0.0` keeps its sign. Cheap (one parse); [`Number::as_f64`] also
    /// says whether it is exact, which costs far more.
    pub fn to_f64(&self) -> f64 {
        let value: f64 = self.scientific().parse().unwrap_or(f64::NAN);
        if value == 0.0
            && self.kind == NumberKind::Decimal
            && self.lexeme.trim_start().starts_with('-')
        {
            return -0.0;
        }
        value
    }

    /// The nearest binary64 ([`Number::to_f64`]) and whether it is exactly
    /// the value.
    pub fn as_f64(&self) -> (f64, bool) {
        let value = self.to_f64();
        if !value.is_finite() {
            return (value, false);
        }
        let exact = Number::from_f64_exact(value).is_some_and(|back| back.same_value(self));
        (value, exact)
    }

    /// Whether Python, reading this literal as PyYAML's `int` and `float`
    /// constructors do, can behave differently from this exact number.
    ///
    /// An integer differs when Python's default limit on integer string
    /// conversion ([`PY_INT_MAX_STR_DIGITS`] digits) applies: a decimal
    /// literal longer than that cannot be read at all, and a value longer
    /// than that (a long `0x` literal) cannot be printed or serialised. A
    /// decimal differs when Python's `float` does not denote the same
    /// value: the binary64 rounding overflows (`inf`), or its shortest
    /// round-trip text (`repr`) is not this exact value (excess precision,
    /// an underflow to zero, a negative zero). Where `repr` is the exact
    /// value, a type test, a comparison with an integer bound, an equality
    /// with another such number and the printed text agree with Python's
    /// (`0.1` stays unmarked).
    pub fn differs_in_python(&self) -> bool {
        match self.kind {
            NumberKind::Int => {
                self.py_int_literal_over_limit().is_some() || self.py_int_over_limit()
            }
            NumberKind::Decimal => {
                let value: f64 = match self.scientific().parse() {
                    Ok(v) if f64::is_finite(v) => v,
                    _ => return true,
                };
                if self.mantissa.is_zero() {
                    // `-0.0` is a float Python prints with its sign.
                    return self.lexeme.starts_with('-');
                }
                // Rust's `{:e}` is the shortest round-trip text, as Python's
                // `repr` is.
                match Number::parse_decimal(&format!("{value:e}")) {
                    Ok(shortest) => !shortest.same_value(self),
                    Err(_) => true,
                }
            }
        }
    }

    /// Whether the integer value has more decimal digits than Python's
    /// default limit on integer string conversion.
    pub(crate) fn py_int_over_limit(&self) -> bool {
        // 14,000 bits is at most 4,215 decimal digits.
        if self.kind != NumberKind::Int || self.mantissa.bits() < 14_000 {
            return false;
        }
        self.mantissa.magnitude().to_string().len() > PY_INT_MAX_STR_DIGITS
    }

    /// The digit count Python's `int()` reports for an over-limit decimal
    /// literal (`value has N digits`), or `None` for any other number.
    pub(crate) fn py_int_literal_over_limit(&self) -> Option<usize> {
        if self.kind != NumberKind::Int {
            return None;
        }
        let (_, body) = split_sign(&self.lexeme);
        let decimal_literal =
            !body.starts_with("0x") && !body.starts_with("0X") && !body.starts_with("0o");
        (decimal_literal && body.len() > PY_INT_MAX_STR_DIGITS).then_some(body.len())
    }

    /// Whether binary64 rounding of the value overflows to infinity (R13).
    pub fn overflows_binary64(&self) -> bool {
        let text = self.scientific();
        text.parse::<f64>().map(|v| v.is_infinite()).unwrap_or(true)
    }

    pub(crate) fn same_value(&self, other: &Number) -> bool {
        self.mantissa == other.mantissa && self.exponent == other.exponent
    }

    pub(crate) fn from_f64_exact(value: f64) -> Option<Number> {
        // Rust's `{}` prints the shortest text that round-trips, which is not the
        // exact binary value; exactness is decided by printing with enough digits.
        let text = format!("{value:.1100e}");
        let mut number = Number::parse_decimal(&text).ok()?;
        number.normalize().ok()?;
        Some(number)
    }

    /// `mantissa e exponent`, parseable by `str::parse::<f64>`.
    pub(crate) fn scientific(&self) -> String {
        format!("{}e{}", self.mantissa, self.exponent)
    }

    /// The canonical exact text (Tools#207 section 4): integers as
    /// `-?[0-9]+` with no leading zeros; decimals as the exact value in plain
    /// positional notation with trailing fractional zeros removed (an integral
    /// decimal has no fractional part). Values whose positional form would
    /// exceed 1,000 digits use `<digits>e<exponent>`.
    pub fn canonical(&self) -> String {
        if self.mantissa.is_zero() {
            return "0".to_owned();
        }
        let negative = self.mantissa.sign() == Sign::Minus;
        let digits = self.mantissa.magnitude().to_string();
        let sign = if negative { "-" } else { "" };
        let length = digits.len() as i64;
        if self.exponent >= 0 {
            if length + self.exponent > 1000 {
                return format!("{sign}{digits}e{}", self.exponent);
            }
            return format!("{sign}{digits}{}", "0".repeat(self.exponent as usize));
        }
        let fraction = -self.exponent;
        if fraction > 1000 {
            return format!("{sign}{digits}e{}", self.exponent);
        }
        if fraction >= length {
            format!(
                "{sign}0.{}{digits}",
                "0".repeat((fraction - length) as usize)
            )
        } else {
            let split = (length - fraction) as usize;
            format!("{sign}{}.{}", &digits[..split], &digits[split..])
        }
    }

    /// About how many digits [`Number::canonical`] adds to the mantissa's
    /// (the zeros an exponent expands to): the exponent's size, or 0 when
    /// the canonical text keeps the exponent (past 1,000 digits). No
    /// allocation: the mantissa's digits are counted from its bits, at most
    /// one too many.
    pub(crate) fn expanded_digits(&self) -> usize {
        if self.mantissa.is_zero() {
            return 0;
        }
        let length = (self.mantissa.magnitude().bits() as f64 * std::f64::consts::LOG10_2).floor()
            as i64
            + 1;
        let expanded = if self.exponent >= 0 {
            length.saturating_add(self.exponent) <= 1000
        } else {
            -self.exponent <= 1000
        };
        if expanded {
            usize::try_from(self.exponent.unsigned_abs()).unwrap_or(0)
        } else {
            0
        }
    }

    /// JSON text of the exact value, valid for `serde_json` with
    /// `arbitrary_precision`: integers as digits, decimals as the canonical
    /// text, keeping a `.0` on integral decimals so JSON Schema sees the
    /// same number (it treats `1.0` as an integer either way).
    pub fn json_text(&self) -> String {
        let canonical = self.canonical();
        match self.kind {
            NumberKind::Int => canonical,
            NumberKind::Decimal if canonical.contains(['.', 'e']) => canonical,
            NumberKind::Decimal => format!("{canonical}.0"),
        }
    }
}

fn split_sign(text: &str) -> (bool, &str) {
    if let Some(rest) = text.strip_prefix('-') {
        (true, rest)
    } else if let Some(rest) = text.strip_prefix('+') {
        (false, rest)
    } else {
        (false, text)
    }
}

impl fmt::Display for Number {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.canonical())
    }
}

impl Number {
    /// The serializer's `str(int)` before Tools#307 (`python_number`).
    pub(crate) fn int_text(&self) -> String {
        let value = self.to_bigint().expect("an Int number is integral");
        let digits = value.magnitude().to_string();
        let sign = if value.sign() == Sign::Minus { "-" } else { "" };
        format!("{sign}{digits}")
    }
}
