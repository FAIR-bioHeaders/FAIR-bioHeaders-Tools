// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The exact metadata value tree (Tools#207 section 4).
//!
//! Every number keeps the text it was written as (its *lexeme*) and an exact
//! value: integers are arbitrary precision, decimals keep the exact decimal the
//! source wrote, never a binary64 approximation. Conversions to host types are
//! explicit and report whether they were exact.
//!
//! The exact value is `mantissa * 10^exponent`. A decimal literal's mantissa
//! is kept as its digits, ranges of the lexeme (Tools#307), so reading a
//! long literal and writing its canonical, JSON or Python text costs time
//! linear in its length; a binary integer is built only where arithmetic
//! needs one ([`Number::to_bigint`], in less than quadratic time, `radix`).
//! A `0x`/`0o` literal's value is kept binary, as before, and written in
//! decimal by `num-bigint` where a text needs it.

use num_bigint::{BigInt, BigUint, Sign};
use num_traits::{ToPrimitive, Zero};
use std::fmt;

#[cfg(test)]
#[path = "value_before_307.rs"]
mod before_307;

/// Python's default `sys.get_int_max_str_digits()`: `int()` refuses a
/// decimal literal with more digits, and `str()` an integer with more.
pub const PY_INT_MAX_STR_DIGITS: usize = 4300;

/// Whether a number was written as an integer or as a decimal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NumberKind {
    /// An integer literal (decimal or `0x` hexadecimal).
    Int,
    /// A decimal or exponent literal.
    Decimal,
}

/// An exact number: `mantissa * 10^exponent`, plus the source text.
#[derive(Clone)]
pub struct Number {
    kind: NumberKind,
    lexeme: String,
    /// Whether the mantissa is negative (never for zero).
    negative: bool,
    /// The mantissa's absolute value: in decimal, no leading zeros, empty
    /// for zero; or binary.
    digits: Digits,
    exponent: i64,
}

/// Where a mantissa's absolute value is kept.
#[derive(Clone)]
enum Digits {
    /// Decimal digits: `lexeme[head.0..head.1]` followed, when `tail_end`
    /// is past `head.1`, by `lexeme[head.1 + 1..tail_end]` (a decimal's
    /// digits can straddle its point, which is at `head.1`). Three words,
    /// so a `Value` is no larger than before Tools#307 (40 bytes in Wasm,
    /// where memory is reserved by the node; asserted below).
    Lexeme {
        head: (usize, usize),
        tail_end: usize,
    },
    /// A nonzero value read from binary digits (a `0x`/`0o` literal,
    /// [`Number::from_bigint`]), kept binary as before Tools#307 (its
    /// decimal digits would take 2.4 times the memory) and written in
    /// decimal by `num-bigint` where a text needs it.
    Binary(BigUint),
}

/// Significant digits kept when a long mantissa with a large exponent is
/// rounded to binary64 (Tools#333, [`Number::nearest_f64`]): more than the
/// significant digits of any binary64 rounding boundary. A binary64 value
/// has at most 767; a boundary (a point halfway between two adjacent
/// values, or between the largest and 2^1024) has at most 768, for example
/// `(2^53 + 1) * 2^-1075` = `(2^53 + 1) * 5^1075 / 10^1075`. So these
/// digits, with a `1` after them standing for the nonzero digits dropped,
/// round as the whole value does.
const F64_DIGITS: usize = 800;

/// The range of a [`Digits::Lexeme`]'s second part (empty at `head.1`).
fn tail_range(head: (usize, usize), tail_end: usize) -> (usize, usize) {
    if tail_end > head.1 {
        (head.1 + 1, tail_end)
    } else {
        (head.1, head.1)
    }
}

/// A mantissa's digits as (at most) two pieces of text.
#[derive(Clone, Copy)]
struct DigitText<'a> {
    head: &'a str,
    tail: &'a str,
}

impl DigitText<'_> {
    fn len(self) -> usize {
        self.head.len() + self.tail.len()
    }

    fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// Append digits `start..end` of the whole.
    fn push_range(self, out: &mut String, start: usize, end: usize) {
        let split = self.head.len();
        if start < split {
            out.push_str(&self.head[start..end.min(split)]);
        }
        if end > split {
            out.push_str(&self.tail[start.max(split) - split..end - split]);
        }
    }

    /// Whether any of digits `start..` is not zero.
    fn any_nonzero_from(self, start: usize) -> bool {
        let split = self.head.len();
        let head = self.head.get(start.min(split)..).unwrap_or("");
        let tail = &self.tail[start.saturating_sub(split).min(self.tail.len())..];
        head.bytes().chain(tail.bytes()).any(|b| b != b'0')
    }

    fn push_all(self, out: &mut String) {
        out.push_str(self.head);
        out.push_str(self.tail);
    }

    fn same(self, other: DigitText<'_>) -> bool {
        self.len() == other.len()
            && self
                .head
                .bytes()
                .chain(self.tail.bytes())
                .eq(other.head.bytes().chain(other.tail.bytes()))
    }

    /// The bit length of the digits' value, for at most 1,000 digits,
    /// computed without allocating (a value below 10^1000 has at most
    /// 3,322 bits: 52 words).
    fn short_bits(self) -> u64 {
        const WORDS: usize = 53;
        debug_assert!(self.len() <= 1000);
        let mut words = [0u64; WORDS];
        let mut used = 0;
        let mut bytes = self.head.bytes().chain(self.tail.bytes()).peekable();
        while bytes.peek().is_some() {
            // Up to 19 digits at a time: words = words * 10^count + chunk.
            let (mut chunk, mut scale) = (0u64, 1u64);
            for b in bytes.by_ref().take(19) {
                chunk = chunk * 10 + u64::from(b - b'0');
                scale *= 10;
            }
            let mut carry = u128::from(chunk);
            for word in &mut words[..used] {
                let t = u128::from(*word) * u128::from(scale) + carry;
                *word = t as u64;
                carry = t >> 64;
            }
            if carry != 0 && used < WORDS {
                words[used] = carry as u64;
                used += 1;
            }
        }
        match used {
            0 => 0,
            n => 64 * (n as u64 - 1) + u64::from(64 - words[n - 1].leading_zeros()),
        }
    }

    /// The digits' value.
    fn to_biguint(self) -> BigUint {
        if self.tail.is_empty() {
            crate::radix::parse_decimal(self.head.as_bytes())
        } else if self.head.is_empty() {
            crate::radix::parse_decimal(self.tail.as_bytes())
        } else {
            let mut joined = String::with_capacity(self.len());
            self.push_all(&mut joined);
            crate::radix::parse_decimal(joined.as_bytes())
        }
    }
}

impl fmt::Debug for Number {
    /// As `#[derive(Debug)]` wrote it when the mantissa was a `BigInt`:
    /// `Number { kind, lexeme, mantissa, exponent }`, formatter flags
    /// included (`{:+?}`, `{:08?}`, `{:#?}`).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        struct Mantissa<'a>(&'a Number);
        impl fmt::Debug for Mantissa<'_> {
            /// As `BigInt`'s `Debug` (its `Display`): `pad_integral`.
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                let text = self.0.mantissa_text();
                match text.strip_prefix('-') {
                    Some(digits) => f.pad_integral(false, "", digits),
                    None => f.pad_integral(true, "", &text),
                }
            }
        }
        f.debug_struct("Number")
            .field("kind", &self.kind)
            .field("lexeme", &self.lexeme)
            .field("mantissa", &Mantissa(self))
            .field("exponent", &self.exponent)
            .finish()
    }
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

/// The range of `part` (a subslice of `lexeme`) within `lexeme`.
fn range_in(lexeme: &str, part: &str) -> (usize, usize) {
    let start = part.as_ptr() as usize - lexeme.as_ptr() as usize;
    (start, start + part.len())
}

impl Number {
    /// An integer from decimal digits with an optional sign, or `0x` hex digits
    /// (no sign), as YAML 1.2 core and JSON write them.
    pub fn parse_int(lexeme: &str) -> Result<Number, NumberError> {
        let (negative, body) = split_sign(lexeme);
        let converted =
            if let Some(hex) = body.strip_prefix("0x").or_else(|| body.strip_prefix("0X")) {
                if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
                    return Err(NumberError);
                }
                Some(BigUint::parse_bytes(hex.as_bytes(), 16).ok_or(NumberError)?)
            } else if let Some(oct) = body.strip_prefix("0o") {
                if oct.is_empty() || !oct.bytes().all(|b| (b'0'..=b'7').contains(&b)) {
                    return Err(NumberError);
                }
                Some(BigUint::parse_bytes(oct.as_bytes(), 8).ok_or(NumberError)?)
            } else {
                if body.is_empty() || !body.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(NumberError);
                }
                None
            };
        let digits = match converted {
            Some(value) if !value.is_zero() => Digits::Binary(value),
            // Zero: no digits.
            Some(_) => Digits::Lexeme {
                head: (0, 0),
                tail_end: 0,
            },
            None => {
                let head = range_in(lexeme, body.trim_start_matches('0'));
                Digits::Lexeme {
                    head,
                    tail_end: head.1,
                }
            }
        };
        let mut number = Number {
            kind: NumberKind::Int,
            lexeme: lexeme.to_owned(),
            negative: false,
            digits,
            exponent: 0,
        };
        number.negative = negative && !number.is_zero();
        Ok(number)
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
            // Empty, but within the lexeme (the digits are kept as ranges).
            None => (significand, &significand[significand.len()..]),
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
            // The written exponent's range is `i64`'s, both ends (so every
            // canonical text reads back, `1e-9223372036854775808` too,
            // Tools#334); beyond it is absurd: refused rather than wrapped.
            let value: u64 = digits.parse().map_err(|_| NumberError)?;
            let signed = if exp_negative {
                -i128::from(value)
            } else {
                i128::from(value)
            };
            exponent = i64::try_from(signed).map_err(|_| NumberError)?;
        }
        exponent = exponent
            .checked_sub(fraction.len() as i64)
            .ok_or(NumberError)?;
        // The mantissa is the digits of `whole` then `fraction`, without
        // leading zeros; normalized, without trailing zeros either, each
        // moved into the exponent.
        let (mut head, mut tail) = {
            let whole_significant = whole.trim_start_matches('0');
            if whole_significant.is_empty() {
                (fraction.trim_start_matches('0'), "")
            } else {
                (whole_significant, fraction)
            }
        };
        let mut trailing = tail.len() - tail.trim_end_matches('0').len();
        tail = &tail[..tail.len() - trailing];
        if tail.is_empty() {
            let zeros = head.len() - head.trim_end_matches('0').len();
            head = &head[..head.len() - zeros];
            trailing += zeros;
        }
        let head_range = range_in(lexeme, head);
        let digits = Digits::Lexeme {
            head: head_range,
            tail_end: if tail.is_empty() {
                head_range.1
            } else {
                // A nonempty tail is the fraction after a whole part that
                // keeps its last digit: it starts just past the point.
                let tail_range = range_in(lexeme, tail);
                debug_assert_eq!(tail_range.0, head_range.1 + 1);
                tail_range.1
            },
        };
        let zero = head.is_empty() && tail.is_empty();
        exponent = if zero {
            0
        } else {
            exponent.checked_add(trailing as i64).ok_or(NumberError)?
        };
        Ok(Number {
            kind: NumberKind::Decimal,
            lexeme: lexeme.to_owned(),
            negative: negative && !zero,
            digits,
            exponent,
        })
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
        let negative = value.sign() == Sign::Minus;
        let (_, magnitude) = value.into_parts();
        Number {
            kind: NumberKind::Int,
            lexeme,
            negative,
            digits: if magnitude.is_zero() {
                Digits::Lexeme {
                    head: (0, 0),
                    tail_end: 0,
                }
            } else {
                Digits::Binary(magnitude)
            },
            exponent: 0,
        }
    }

    /// `f` of the mantissa's decimal digits: the kept ones, or for a
    /// binary value its decimal text (written by `num-bigint`, as before).
    fn with_digits<R>(&self, f: impl FnOnce(DigitText<'_>) -> R) -> R {
        match &self.digits {
            &Digits::Lexeme { head, tail_end } => {
                let tail = tail_range(head, tail_end);
                f(DigitText {
                    head: &self.lexeme[head.0..head.1],
                    tail: &self.lexeme[tail.0..tail.1],
                })
            }
            Digits::Binary(value) => f(DigitText {
                head: &value.to_string(),
                tail: "",
            }),
        }
    }

    fn is_zero(&self) -> bool {
        match &self.digits {
            &Digits::Lexeme { head, tail_end } => head.0 == head.1 && tail_end <= head.1,
            Digits::Binary(_) => false,
        }
    }

    /// The mantissa as `BigInt`'s `Display` writes it: `-?[0-9]+`, `0` for
    /// zero.
    fn mantissa_text(&self) -> String {
        self.with_digits(|digits| {
            if digits.is_empty() {
                return "0".to_owned();
            }
            let mut text = String::with_capacity(digits.len() + 1);
            if self.negative {
                text.push('-');
            }
            digits.push_all(&mut text);
            text
        })
    }

    /// The exact decimal text of an integer number's value (`Int` numbers
    /// have no exponent): `-?[0-9]+` with no leading zeros, as Python's
    /// `str(int)` writes it, whatever the length (the same as
    /// [`Number::canonical`], Tools#335).
    pub(crate) fn int_text(&self) -> String {
        debug_assert!(self.kind == NumberKind::Int && self.exponent == 0);
        self.mantissa_text()
    }

    fn mantissa(&self) -> BigInt {
        let magnitude = match &self.digits {
            Digits::Binary(value) => value.clone(),
            Digits::Lexeme { .. } => self.with_digits(|digits| digits.to_biguint()),
        };
        BigInt::from_biguint(
            if self.negative {
                Sign::Minus
            } else {
                Sign::Plus
            },
            magnitude,
        )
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
            return if self.is_zero() {
                Some(BigInt::zero())
            } else {
                None
            };
        }
        Some(self.mantissa() * BigInt::from(10).pow(self.exponent as u32))
    }

    /// The value as `i64`, or `None` when it is not an integer in range.
    pub fn as_i64(&self) -> Option<i64> {
        // An integer of 20 or more digits is beyond i64 (|i64::MIN| has 19);
        // decided without building it.
        let decimal_digits = match &self.digits {
            &Digits::Lexeme { head, tail_end } => {
                let tail = tail_range(head, tail_end);
                (head.1 - head.0) + (tail.1 - tail.0)
            }
            Digits::Binary(_) => 0,
        };
        if (0..=4096).contains(&self.exponent)
            && (decimal_digits as i64).saturating_add(self.exponent) > 19
        {
            return None;
        }
        self.to_bigint().and_then(|v| v.to_i64())
    }

    /// The nearest binary64, as Python's `float` reads the literal: a decimal
    /// `-0.0` keeps its sign. Cheap (one parse); [`Number::as_f64`] also
    /// says whether it is exact, which costs far more.
    pub fn to_f64(&self) -> f64 {
        let value = self.nearest_f64();
        if value == 0.0
            && self.kind == NumberKind::Decimal
            && self.lexeme.trim_start().starts_with('-')
        {
            return -0.0;
        }
        value
    }

    /// The nearest binary64 to the value (a zero is unsigned), correctly
    /// rounded, as Python's `float` reads it.
    ///
    /// `str::parse::<f64>` of [`Number::scientific`] rounds correctly
    /// except where it cannot read the exponent: it stops reading one at
    /// 65,536 or more (so `e-655360` reads as `e-65536`), which misreads a
    /// mantissa of more digits than that (Tools#333: `1.000…01` with
    /// 655,360 or more digits after the point read as infinity). Such a
    /// mantissa is rounded from its first [`F64_DIGITS`] digits, then a
    /// `1` when any digit dropped is nonzero, with the exponent moved by
    /// the digits dropped: the same binary64, from a short text. Every
    /// other value is parsed as before, so its result is unchanged.
    fn nearest_f64(&self) -> f64 {
        if self.exponent.unsigned_abs() < 0x10000 {
            return self.scientific().parse().unwrap_or(f64::NAN);
        }
        let short = self.with_digits(|digits| {
            if digits.len() <= F64_DIGITS {
                return None;
            }
            let mut text = String::with_capacity(F64_DIGITS + 32);
            if self.negative {
                text.push('-');
            }
            digits.push_range(&mut text, 0, F64_DIGITS);
            // In `i128`: the exponent is any `i64` and the digits dropped
            // can number up to `isize::MAX`.
            let exponent = i128::from(self.exponent) + (digits.len() - F64_DIGITS) as i128;
            // A decimal's mantissa ends in a nonzero digit (its trailing
            // zeros are in its exponent; only an integer keeps them, and its
            // exponent is 0), so some digit dropped is nonzero: the `1`.
            debug_assert!(digits.any_nonzero_from(F64_DIGITS));
            text.push('1');
            let exponent = exponent - 1;
            text.push('e');
            text.push_str(&exponent.to_string());
            Some(text)
        });
        // A short mantissa past such an exponent is infinite or zero
        // however far the exponent is read; a long one, rewritten, has an
        // exponent past 65,536 only where its value is too.
        short
            .unwrap_or_else(|| self.scientific())
            .parse()
            .unwrap_or(f64::NAN)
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
    /// round-trip text (`repr`; of equally short texts, the correctly
    /// rounded one, ties to even) is not this exact value (excess precision,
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
                let value = self.nearest_f64();
                if !value.is_finite() {
                    return true;
                }
                if self.is_zero() {
                    // `-0.0` is a float Python prints with its sign.
                    return self.lexeme.starts_with('-');
                }
                // Python's `repr`: the shortest round-trip text and, among
                // equally short ones, the correctly rounded one, ties to
                // even. Rust's `{:e}` rounds a tie up (Tools#348).
                match Number::parse_decimal(&crate::serialize::shortest_nearest(value)) {
                    Ok(shortest) => !shortest.same_value(self),
                    Err(_) => true,
                }
            }
        }
    }

    /// Whether the integer value has more decimal digits than Python's
    /// default limit on integer string conversion.
    pub(crate) fn py_int_over_limit(&self) -> bool {
        if self.kind != NumberKind::Int {
            return false;
        }
        match &self.digits {
            &Digits::Lexeme { head, tail_end } => {
                let tail = tail_range(head, tail_end);
                (head.1 - head.0) + (tail.1 - tail.0) > PY_INT_MAX_STR_DIGITS
            }
            // 14,000 bits is at most 4,215 decimal digits.
            Digits::Binary(value) => {
                value.bits() >= 14_000 && value.to_string().len() > PY_INT_MAX_STR_DIGITS
            }
        }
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

    /// Whether binary64 rounding of the value overflows to infinity (R13):
    /// whether its magnitude rounds above `f64::MAX`, that is, is at least
    /// 2^1024 - 2^970 (halfway to 2^1024, which rounds to even, up).
    /// Decided from the digit count and the exponent: a value of `order`
    /// digits before its point (`10^(order-1)` up to `10^order`) is finite
    /// up to 308 and overflows from 310; only at 309 do its digits decide
    /// ([`Number::nearest_f64`], Tools#333: a long fraction never makes a
    /// finite value infinite).
    pub fn overflows_binary64(&self) -> bool {
        let order = match &self.digits {
            &Digits::Lexeme { head, tail_end } => {
                let tail = tail_range(head, tail_end);
                let length = (head.1 - head.0) + (tail.1 - tail.0);
                if length == 0 {
                    return false;
                }
                length as i128 + i128::from(self.exponent)
            }
            // An integer (exponent 0): 2^1023 <= value < 2^1024 has 308 or
            // 309 digits, so the bits decide all but that range.
            Digits::Binary(value) => match value.bits() {
                ..=1023 => return false,
                1024 => 309,
                _ => return true,
            },
        };
        match order {
            ..=308 => false,
            309 => self.nearest_f64().is_infinite(),
            _ => true,
        }
    }

    fn same_value(&self, other: &Number) -> bool {
        self.negative == other.negative
            && self.exponent == other.exponent
            && self.with_digits(|mine| other.with_digits(|theirs| mine.same(theirs)))
    }

    fn from_f64_exact(value: f64) -> Option<Number> {
        // Rust's `{}` prints the shortest text that round-trips, which is not the
        // exact binary value; exactness is decided by printing with enough digits.
        let text = format!("{value:.1100e}");
        Number::parse_decimal(&text).ok()
    }

    /// `mantissa e exponent`, parseable by `str::parse::<f64>`.
    fn scientific(&self) -> String {
        let mut text = self.mantissa_text();
        text.push('e');
        text.push_str(&self.exponent.to_string());
        text
    }

    /// The canonical exact text (Tools#207 section 4): integers as
    /// `-?[0-9]+` with no leading zeros, whatever their length (Tools#335:
    /// past 1,000 digits they were `<digits>e0`, which reads back as a
    /// decimal); decimals as the exact value in plain positional notation
    /// with trailing fractional zeros removed (an integral decimal has no
    /// fractional part). Decimals whose positional form would exceed 1,000
    /// digits use `<digits>e<exponent>`. Total: every exponent (to the `i64`
    /// limits) gives its exact text, and no allocation grows with the
    /// exponent (an integer's is 0).
    pub fn canonical(&self) -> String {
        self.with_digits(|digits| self.canonical_of(digits))
    }

    fn canonical_of(&self, digits: DigitText<'_>) -> String {
        if digits.is_empty() {
            return "0".to_owned();
        }
        let sign = if self.negative { "-" } else { "" };
        // In `i128`, so the sizes below cannot overflow for any `i64`
        // exponent (Tools#334: `1e9223372036854775807` overflowed `i64`;
        // such a value takes the exponent form, never an allocation the
        // size of its exponent).
        let length = digits.len() as i128;
        let exponent = i128::from(self.exponent);
        let mut out = String::new();
        let with_exponent = |mut out: String| {
            out.push_str(sign);
            digits.push_all(&mut out);
            out.push('e');
            out.push_str(&self.exponent.to_string());
            out
        };
        if exponent >= 0 {
            // An integer (exponent 0) is its digits at any length.
            if self.kind == NumberKind::Decimal && length + exponent > 1000 {
                return with_exponent(out);
            }
            // At most 1,000 zeros.
            let zeros = exponent as usize;
            out.reserve(digits.len() + 1 + zeros);
            out.push_str(sign);
            digits.push_all(&mut out);
            out.extend(std::iter::repeat_n('0', zeros));
            return out;
        }
        let fraction = -exponent;
        if fraction > 1000 {
            return with_exponent(out);
        }
        out.reserve(digits.len() + fraction as usize + 3);
        out.push_str(sign);
        if fraction >= length {
            out.push_str("0.");
            out.extend(std::iter::repeat_n('0', (fraction - length) as usize));
            digits.push_all(&mut out);
        } else {
            let split = (length - fraction) as usize;
            digits.push_range(&mut out, 0, split);
            out.push('.');
            digits.push_range(&mut out, split, digits.len());
        }
        out
    }

    /// About how many digits [`Number::canonical`] adds to the mantissa's
    /// (the zeros an exponent expands to): the exponent's size, or 0 when
    /// the canonical text keeps the exponent (past 1,000 digits). No
    /// allocation: the mantissa's digits are counted from its bits, at most
    /// one too many (so a mantissa of more than 1,000 digits is never
    /// expanded, and a shorter one's bits are counted on the stack).
    pub(crate) fn expanded_digits(&self) -> usize {
        // Nothing to expand (and every binary value is an integer).
        if self.exponent == 0 {
            return 0;
        }
        let &Digits::Lexeme { head, tail_end } = &self.digits else {
            return 0;
        };
        let tail = tail_range(head, tail_end);
        let digits = DigitText {
            head: &self.lexeme[head.0..head.1],
            tail: &self.lexeme[tail.0..tail.1],
        };
        if digits.is_empty() {
            return 0;
        }
        let expanded = if self.exponent >= 0 {
            // The count from the bits is the digits' or one more.
            if digits.len() > 1000 {
                false
            } else {
                let length =
                    (digits.short_bits() as f64 * std::f64::consts::LOG10_2).floor() as i64 + 1;
                length.saturating_add(self.exponent) <= 1000
            }
        } else {
            // Not `-exponent`, which overflows for `i64::MIN` (Tools#334).
            self.exponent >= -1000
        };
        if expanded {
            usize::try_from(self.exponent.unsigned_abs()).unwrap_or(0)
        } else {
            0
        }
    }

    /// An upper bound of the bytes a copy of this number holds and its
    /// canonical text writes, without building that text: its source text
    /// ([`Number::lexeme`], which a copy keeps: `1.` and 900,000 zeros is
    /// 900 KB although the canonical text is `1.0`), plus the canonical
    /// text's digits, the zeros an exponent expands to, and a sign, a point
    /// and an exponent. For a binding that reserves room before copying
    /// values (Wasm). Not part of the stable API.
    #[doc(hidden)]
    pub fn text_bytes_bound(&self) -> usize {
        let digits = match &self.digits {
            Digits::Lexeme { .. } => self.lexeme.len(),
            // Decimal digits of a binary value: its bits times log10(2), and one.
            Digits::Binary(b) => usize::try_from(b.bits() / 3)
                .unwrap_or(usize::MAX)
                .saturating_add(1),
        };
        // A sign and `0.` or `.0`, and `e` with the exponent's sign and
        // digits when it is kept (always charged: a few bytes).
        let exponent = self.exponent.unsigned_abs().checked_ilog10().unwrap_or(0) as usize + 1;
        self.lexeme
            .len()
            .saturating_add(digits)
            .saturating_add(self.canonical_zeros())
            .saturating_add(6 + exponent)
    }

    /// The zeros [`Number::canonical`] writes beyond the mantissa's
    /// digits (an exponent expanded), exactly, by the rule `canonical`
    /// follows, without building the text: part of
    /// [`Number::text_bytes_bound`]. For a binding that reserves room
    /// before copying values (Wasm). Not part of the stable API.
    #[doc(hidden)]
    pub fn canonical_zeros(&self) -> usize {
        // Every binary value is an integer (exponent 0).
        let &Digits::Lexeme { head, tail_end } = &self.digits else {
            return 0;
        };
        if self.exponent == 0 {
            return 0;
        }
        let tail = tail_range(head, tail_end);
        let digits = DigitText {
            head: &self.lexeme[head.0..head.1],
            tail: &self.lexeme[tail.0..tail.1],
        };
        if digits.is_empty() {
            return 0;
        }
        // As `canonical_of`, in `i128`.
        let length = digits.len() as i128;
        let exponent = i128::from(self.exponent);
        let zeros = if exponent > 0 {
            if self.kind == NumberKind::Decimal && length + exponent > 1000 {
                0
            } else {
                exponent
            }
        } else if -exponent > 1000 {
            0
        } else {
            // `0.` and the fraction's leading zeros, or a point inside.
            (-exponent - length).max(0)
        };
        usize::try_from(zeros).unwrap_or(usize::MAX)
    }

    /// JSON text of the exact value, valid for `serde_json` with
    /// `arbitrary_precision`, which [`Number::parse_json`] reads back as the
    /// same kind and value: integers as digits (at any length, Tools#335),
    /// decimals as the canonical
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

/// A metadata value. Object keys keep their source order and are unique.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `null`, `~` or an empty plain scalar.
    Null,
    /// `true` or `false`.
    Bool(bool),
    /// An exact number.
    Number(Number),
    /// A string.
    String(String),
    /// A sequence.
    Array(Vec<Value>),
    /// A mapping with string keys in source order.
    Object(Vec<(String, Value)>),
}

// A `Value` per metadata node is what the Wasm memory sweeps (and the
// `room` reservations in combine.rs) are measured against: Tools#307 must
// not make it larger than it was before (40 bytes in Wasm, 72 natively).
// At most, not exactly: `repr(Rust)` layout is unspecified, and a compiler
// that packs these smaller must not break the build.
#[cfg(target_arch = "wasm32")]
const _: () = assert!(std::mem::size_of::<Value>() <= 40 && std::mem::size_of::<Number>() <= 40);
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Value>() <= 72 && std::mem::size_of::<Number>() <= 72);

impl Value {
    /// The value under `key` when this is an object.
    pub fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Object(items) => items.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The string, when this is a string.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// Whether any number in this value [differs in
    /// Python](Number::differs_in_python).
    pub fn has_python_number_difference(&self) -> bool {
        match self {
            Value::Number(n) => n.differs_in_python(),
            Value::Array(items) => items.iter().any(Value::has_python_number_difference),
            Value::Object(items) => items.iter().any(|(_, v)| v.has_python_number_difference()),
            _ => false,
        }
    }

    /// A `serde_json::Value` with exact number text (for schema evaluation and
    /// the derived JSON view only).
    pub fn to_json(&self) -> serde_json::Value {
        match self {
            Value::Null => serde_json::Value::Null,
            Value::Bool(b) => serde_json::Value::Bool(*b),
            Value::Number(n) => {
                let parsed: serde_json::Number = n
                    .json_text()
                    .parse()
                    .expect("canonical number text is valid JSON");
                serde_json::Value::Number(parsed)
            }
            Value::String(s) => serde_json::Value::String(s.clone()),
            Value::Array(items) => {
                serde_json::Value::Array(items.iter().map(Value::to_json).collect())
            }
            Value::Object(items) => {
                let mut map = serde_json::Map::new();
                for (key, value) in items {
                    map.insert(key.clone(), value.to_json());
                }
                serde_json::Value::Object(map)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A deterministic pseudo-random generator (xorshift64*).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
        fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
            items[self.below(items.len())]
        }
        /// `n` digits, biased towards zeros (leading and trailing zeros
        /// matter) and nines.
        fn digits(&mut self, n: usize) -> String {
            let style = self.below(6);
            (0..n)
                .map(|i| match style {
                    0 => '0',
                    1 if i > 0 => '0',
                    2 => '9',
                    3 if i * 2 < n => '0',
                    4 if i * 2 >= n => '0',
                    _ => (b'0' + (self.next() % 10) as u8) as char,
                })
                .collect()
        }
        fn length(&mut self) -> usize {
            const EDGES: &[usize] = &[
                0, 1, 2, 3, 15, 16, 17, 18, 19, 20, 21, 308, 309, 310, 999, 1000, 1001, 1002, 1023,
                1024, 1025, 2048, 4096, 4215, 4299, 4300, 4301, 5000,
            ];
            match self.below(4) {
                0 => EDGES[self.below(EDGES.len())],
                1 => self.below(40),
                2 => self.below(1100),
                _ => self.below(6000),
            }
        }
    }

    /// A lexeme the readers may hand `parse_int`, `parse_decimal` or
    /// `parse_json`: the grammars' forms (signs, leading zeros, `0x`/`0X`,
    /// `0o`, points, exponents), their edges, and malformed text.
    fn lexeme(rng: &mut Rng) -> String {
        let sign = rng.pick(&["", "", "-", "+"]);
        let n = rng.length();
        match rng.below(12) {
            0..=2 => {
                let digits = rng.digits(n.max(1));
                format!("{sign}{digits}")
            }
            3 => {
                let hex: String = (0..n.max(1))
                    .map(|_| b"0123456789abcdefABCDEF"[rng.below(22)] as char)
                    .collect();
                format!("{sign}{}{hex}", rng.pick(&["0x", "0X"]))
            }
            4 => {
                let oct: String = (0..n.max(1))
                    .map(|_| (b'0' + rng.below(8) as u8) as char)
                    .collect();
                format!("{sign}0o{oct}")
            }
            5..=10 => {
                let n = if rng.below(3) == 0 { 0 } else { rng.length() };
                let whole = rng.digits(n);
                let n = if rng.below(3) == 0 { 0 } else { rng.length() };
                let fraction = rng.digits(n);
                let point = if fraction.is_empty() && rng.below(2) == 0 {
                    ""
                } else {
                    "."
                };
                let exponent = match rng.below(5) {
                    0 | 1 => String::new(),
                    2 => format!(
                        "{}{}{}",
                        rng.pick(&["e", "E"]),
                        rng.pick(&["", "+", "-"]),
                        rng.below(400)
                    ),
                    3 => format!(
                        "e{}{}",
                        rng.pick(&["", "+", "-"]),
                        rng.pick(&[
                            "0",
                            "00007",
                            "1000",
                            "1001",
                            "4096",
                            "4097",
                            "9223372036854775807",
                            "9223372036854775808",
                            "9223372036854775000",
                        ])
                    ),
                    _ => {
                        let sign = rng.pick(&["", "-"]);
                        let n = rng.below(25);
                        format!("e{sign}{}", rng.digits(n))
                    }
                };
                format!("{sign}{whole}{point}{fraction}{exponent}")
            }
            _ => rng
                .pick(&[
                    "",
                    "-",
                    "+",
                    ".",
                    "e5",
                    ".e5",
                    "0x",
                    "0o",
                    "0b1",
                    "1_000",
                    "--1",
                    "+-1",
                    " 1",
                    "1 ",
                    "1e",
                    "1e+",
                    "1.2.3",
                    "1e5.5",
                    "0x1g",
                    "0o8",
                    "١",
                    "1ee5",
                    "-0",
                    "+0",
                    "0",
                    "-0.0",
                    "0.0",
                    "-.0e-0",
                    "0e9223372036854775807",
                    "1e9223372036854775807",
                    "1e-9223372036854775808",
                    "-0x0",
                    "0X00",
                    "0o0",
                    "00",
                    "007",
                    "1.",
                    ".5",
                    "1.e+300",
                    "1.5e300",
                    "1e308",
                    "1e309",
                    "2.2250738585072014e-308",
                    "4.9e-324",
                    "2e-324",
                    "9007199254740993",
                    "9223372036854775807",
                    "9223372036854775808",
                    "-9223372036854775808",
                    "-9223372036854775809",
                    "18446744073709551616",
                    "0.1",
                    "1.10",
                    "100e-2",
                ])
                .to_owned(),
        }
    }

    type Old = before_307::Number;

    /// Keeps the panics these tests cause on purpose (and catch) from
    /// printing hundreds of messages. While a [`QuietPanics`] lives, the
    /// process's panic hook is one that stays silent for a panic on a
    /// thread inside [`caught`] and otherwise calls the hook it replaced,
    /// so other tests running in parallel, and a failing assertion here,
    /// report as usual; the last guard dropped puts the replaced hook back.
    mod quiet_panics {
        use std::cell::{Cell, RefCell};
        use std::panic::{self, AssertUnwindSafe, PanicHookInfo};
        use std::sync::{Arc, Mutex};

        type Hook = Box<dyn Fn(&PanicHookInfo<'_>) + Sync + Send + 'static>;

        thread_local! {
            static QUIET: Cell<bool> = const { Cell::new(false) };
            /// The message and location of the last panic silenced here.
            static SILENCED: RefCell<Option<String>> = const { RefCell::new(None) };
        }

        /// The live guards and the hook they replaced.
        static STATE: Mutex<(usize, Option<Arc<Hook>>)> = Mutex::new((0, None));

        pub(super) struct QuietPanics;

        impl QuietPanics {
            pub(super) fn new() -> Self {
                let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
                if state.0 == 0 {
                    let previous = Arc::new(panic::take_hook());
                    let fallback = Arc::clone(&previous);
                    panic::set_hook(Box::new(move |info| {
                        if QUIET.with(Cell::get) {
                            SILENCED.with(|s| *s.borrow_mut() = Some(info.to_string()));
                        } else {
                            fallback(info);
                        }
                    }));
                    state.1 = Some(previous);
                }
                state.0 += 1;
                QuietPanics
            }
        }

        impl Drop for QuietPanics {
            fn drop(&mut self) {
                let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
                state.0 -= 1;
                // `set_hook` cannot be called while this thread panics (a
                // failed assertion); the silent-or-forward hook then stays,
                // which forwards every panic outside `caught`.
                if state.0 == 0 && !std::thread::panicking() {
                    drop(panic::take_hook());
                    if let Some(previous) = state.1.take() {
                        match Arc::try_unwrap(previous) {
                            Ok(hook) => panic::set_hook(hook),
                            Err(shared) => panic::set_hook(Box::new(move |info| shared(info))),
                        }
                    }
                }
            }
        }

        /// `f`'s result, or `None` when it panicked (silently), with the
        /// panic's message and location (for an assertion's message).
        pub(super) fn caught<T>(f: impl FnOnce() -> T) -> (Option<T>, Option<String>) {
            let was = QUIET.with(|q| q.replace(true));
            let outer = SILENCED.with(|s| s.borrow_mut().take());
            let result = panic::catch_unwind(AssertUnwindSafe(f)).ok();
            QUIET.with(|q| q.set(was));
            let panic = SILENCED.with(|s| std::mem::replace(&mut *s.borrow_mut(), outer));
            let failed = result.is_none();
            (result, panic.filter(|_| failed))
        }

        /// Asserts that `new` and `old` give the same result or both panic;
        /// when they differ, the message names any panic and its location.
        pub(super) fn agree<T: PartialEq + std::fmt::Debug>(
            what: &str,
            new: impl FnOnce() -> T,
            old: impl FnOnce() -> T,
        ) {
            let ((n, n_panic), (o, o_panic)) = (caught(new), caught(old));
            let why = |side: &str, panic: Option<String>| {
                panic.map_or_else(String::new, |p| format!("; {side} panicked: {p}"))
            };
            assert!(
                n == o,
                "{what}: new {n:?}, old {o:?}{}{}",
                why("new", n_panic),
                why("old", o_panic)
            );
        }
    }
    use quiet_panics::{QuietPanics, agree};

    /// Whether the implementation before Tools#307 overflowed `i64` in
    /// `canonical` (so `json_text` and `==`) for `n` (Tools#334): exactly
    /// when `n` is nonzero and its exponent is `i64::MIN` (`-exponent`) or
    /// more than `i64::MAX` less its digit count (`length + exponent`):
    /// `1e9223372036854775807`. A debug build panicked there; a release
    /// build wrapped and asked for about 2^63 bytes, aborting the process.
    /// Its `expanded_digits` overflowed for `i64::MIN` only. These calls
    /// are now total; for such `n` they are compared with the exact
    /// expected results instead of the old implementation's.
    fn overflowed_before_334(n: &Number) -> bool {
        if n.exponent == 0 || n.is_zero() {
            return false;
        }
        let length = n.with_digits(|digits| digits.len()) as i64;
        n.exponent == i64::MIN || n.exponent > i64::MAX - length
    }

    /// Whether `n` is a decimal whose binary64 is an exact tie between two
    /// equally short round-trip texts, where Rust's `{:e}` (rounding the
    /// tie up) and Python's `repr` (ties to even) differ. The old
    /// `differs_in_python` compared with `{:e}`, so it answered such a
    /// value the other way (Tools#348).
    fn tie_before_348(n: &Number) -> bool {
        let value = n.to_f64();
        n.kind == NumberKind::Decimal
            && value.is_finite()
            && crate::serialize::shortest_nearest(value) != format!("{value:e}")
    }

    /// The exact value of `n`, comparable across kinds: its sign, its
    /// digits without trailing zeros and its exponent with them.
    fn exact_value(n: &Number) -> (bool, String, i128) {
        let digits = n.with_digits(|d| {
            let mut text = String::new();
            d.push_all(&mut text);
            text
        });
        let significant = digits.trim_end_matches('0');
        let zeros = (digits.len() - significant.len()) as i128;
        if significant.is_empty() {
            return (false, String::new(), 0);
        }
        (
            n.negative,
            significant.to_owned(),
            i128::from(n.exponent) + zeros,
        )
    }

    /// Every text of `n` reads back as `n` (Tools#334, Tools#335): its
    /// JSON text through `parse_json` as the same kind and exact value, at
    /// any length; its canonical text through `parse_decimal` as the same
    /// exact value (the canonical text of an integral decimal, `1.0`, is
    /// `1`, so it does not keep the kind); and an integer's canonical text
    /// is its JSON text, plain digits.
    fn reads_back(n: &Number) {
        let (json, canonical) = (n.json_text(), n.canonical());
        let what = |text: &str| format!("{:?}: {}", n.lexeme(), &text[..text.len().min(80)]);
        let back = Number::parse_json(&json).unwrap_or_else(|_| panic!("{} refused", what(&json)));
        assert_eq!(
            (back.kind(), exact_value(&back)),
            (n.kind(), exact_value(n)),
            "{}",
            what(&json)
        );
        assert!(back == *n, "{}", what(&json));
        let back = Number::parse_decimal(&canonical)
            .unwrap_or_else(|_| panic!("{} refused", what(&canonical)));
        assert_eq!(exact_value(&back), exact_value(n), "{}", what(&canonical));
        if n.kind() == NumberKind::Decimal {
            assert!(back == *n, "{}", what(&canonical));
        } else {
            assert!(
                canonical == json && !canonical.contains(['e', '.']),
                "{}",
                what(&canonical)
            );
        }
    }

    /// Whether `n` is an integer of more than 1,000 digits, whose canonical
    /// and JSON texts were `<digits>e0` before Tools#335 and are its digits
    /// now ([`Number::int_text`], unchanged).
    fn long_integer_before_335(n: &Number) -> bool {
        n.kind() == NumberKind::Int && n.with_digits(|digits| digits.len()) > 1000
    }

    thread_local! {
        /// How many lexemes [`same_as_written_at_i64_min`] checked.
        static WIDENED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// For a decimal lexeme whose written exponent is `-9223372036854775808`
    /// (`i64::MIN`, refused before Tools#334, read since), the lexeme with
    /// `-9223372036854775807` instead.
    fn widened(lexeme: &str) -> Option<String> {
        let at = lexeme.rfind(['e', 'E'])?;
        let (body, exponent) = lexeme.split_at(at + 1);
        let digits = exponent.strip_prefix('-')?;
        (!digits.is_empty()
            && digits.bytes().all(|b| b.is_ascii_digit())
            && digits.parse::<u64>() == Ok(1 << 63))
        .then(|| format!("{body}-9223372036854775807"))
    }

    /// `new` is the reading of a lexeme written with the exponent
    /// `i64::MIN` ([`widened`]), which the old code refused: the value of
    /// the same lexeme with `-9223372036854775807` (read by the old code)
    /// divided by ten, or refused when a digit after the point takes the
    /// exponent below `i64::MIN`.
    fn same_as_written_at_i64_min(lexeme: &str, new: Result<Number, NumberError>) {
        let near = widened(lexeme).unwrap();
        let fraction = {
            let body = &lexeme[..lexeme.rfind(['e', 'E']).unwrap()];
            body.find('.').map_or(0, |point| body.len() - point - 1)
        };
        let reference = Old::parse_decimal(&near);
        match (new, reference) {
            (Err(_), _) if fraction > 0 => {}
            (Ok(new), Ok(old)) if fraction == 0 => {
                reads_back(&new);
                // `mantissa e exponent`, the mantissa as `BigInt` writes it.
                let text = old.scientific();
                let (mantissa, exponent) = text.split_once('e').unwrap();
                let exponent: i64 = exponent.parse().unwrap();
                let expected = if mantissa == "0" {
                    "0e0".to_owned()
                } else {
                    format!("{mantissa}e{}", exponent - 1)
                };
                assert_eq!(new.scientific(), expected, "{lexeme}");
            }
            (new, old) => panic!("{lexeme:?}: {new:?} vs {near:?} {old:?}"),
        }
    }

    /// The canonical text of a nonzero number past 1,000 positional
    /// digits, written independently of `canonical`.
    fn exponent_form(n: &Number) -> String {
        format!(
            "{}{}e{}",
            if n.negative { "-" } else { "" },
            n.with_digits(|digits| {
                let mut text = String::new();
                digits.push_all(&mut text);
                text
            }),
            n.exponent
        )
    }

    /// Every observable of `new` equals the pre-Tools#307 implementation's
    /// for the same lexeme, in debug and release builds alike, except
    /// where the old one overflowed `i64` (exponents near the limits,
    /// [`overflowed_before_334`]): there the results are the exact
    /// expected ones. `differs_in_python` may also differ for a tie
    /// ([`tie_before_348`]), where the old answer followed Rust's `{:e}`.
    fn same_as_before(lexeme: &str) {
        let _quiet = QuietPanics::new();
        for parse in 0..3 {
            let (new, old) = match parse {
                0 => (Number::parse_int(lexeme), Old::parse_int(lexeme)),
                1 => (Number::parse_decimal(lexeme), Old::parse_decimal(lexeme)),
                _ => (Number::parse_json(lexeme), Old::parse_json(lexeme)),
            };
            let (new, old) = match (new, old) {
                (Err(_), Err(_)) => continue,
                (Ok(new), Ok(old)) => (new, old),
                (new, Err(_)) if parse > 0 && widened(lexeme).is_some() => {
                    WIDENED.with(|w| w.set(w.get() + 1));
                    same_as_written_at_i64_min(lexeme, new);
                    continue;
                }
                (new, old) => panic!("{lexeme:?} (parse {parse}): {new:?} vs {old:?}"),
            };
            let at = |what: &str| format!("{what} of {lexeme:?} (parse {parse})");
            reads_back(&new);
            let overflowed = overflowed_before_334(&new);
            assert_eq!(new.kind(), old.kind(), "{}", at("kind"));
            assert_eq!(new.lexeme(), old.lexeme(), "{}", at("lexeme"));
            assert_eq!(
                new.is_integral(),
                old.is_integral(),
                "{}",
                at("is_integral")
            );
            agree(&at("Debug"), || format!("{new:?}"), || format!("{old:?}"));
            // With formatter flags, which reach every field.
            agree(
                &at("Debug with flags"),
                || format!("{new:+?} {new:08?} {new:<6?} {new:#?}"),
                || format!("{old:+?} {old:08?} {old:<6?} {old:#?}"),
            );
            if overflowed {
                // A decimal (an integer's exponent is 0): its JSON text is
                // its canonical text, which keeps the exponent.
                assert_eq!(new.kind(), NumberKind::Decimal, "{}", at("kind"));
                assert_eq!(new.canonical(), exponent_form(&new), "{}", at("canonical"));
                assert_eq!(new.json_text(), exponent_form(&new), "{}", at("json_text"));
                assert_eq!(new.to_string(), exponent_form(&new), "{}", at("Display"));
            } else if long_integer_before_335(&new) {
                let digits = old.int_text();
                assert_eq!(
                    old.canonical(),
                    format!("{digits}e0"),
                    "{}",
                    at("old canonical")
                );
                assert_eq!(new.canonical(), digits, "{}", at("canonical"));
                assert_eq!(new.json_text(), digits, "{}", at("json_text"));
                assert_eq!(new.to_string(), digits, "{}", at("Display"));
            } else {
                agree(&at("canonical"), || new.canonical(), || old.canonical());
                agree(&at("json_text"), || new.json_text(), || old.json_text());
                agree(&at("Display"), || new.to_string(), || old.to_string());
            }
            assert_eq!(new.scientific(), old.scientific(), "{}", at("scientific"));
            assert_eq!(new.to_bigint(), old.to_bigint(), "{}", at("to_bigint"));
            assert_eq!(new.as_i64(), old.as_i64(), "{}", at("as_i64"));
            let (nf, of) = (new.to_f64(), old.to_f64());
            assert!(
                nf.to_bits() == of.to_bits() || (nf.is_nan() && of.is_nan()),
                "{}",
                at("to_f64")
            );
            let (nf, ne) = new.as_f64();
            let (of, oe) = old.as_f64();
            assert!(
                (nf.to_bits() == of.to_bits() || (nf.is_nan() && of.is_nan())) && ne == oe,
                "{}",
                at("as_f64")
            );
            if new.differs_in_python() != old.differs_in_python() {
                assert!(tie_before_348(&new), "{}", at("differs_in_python"));
            }
            assert_eq!(
                new.py_int_over_limit(),
                old.py_int_over_limit(),
                "{}",
                at("py_int_over_limit")
            );
            assert_eq!(
                new.py_int_literal_over_limit(),
                old.py_int_literal_over_limit(),
                "{}",
                at("py_int_literal_over_limit")
            );
            assert_eq!(
                new.overflows_binary64(),
                old.overflows_binary64(),
                "{}",
                at("overflows_binary64")
            );
            if new.exponent == i64::MIN && !new.is_zero() {
                // The old one overflowed (`-i64::MIN`): a panic in a debug
                // build, 2^63 in a release build. Never expanded.
                assert_eq!(new.expanded_digits(), 0, "{}", at("expanded_digits"));
            } else {
                agree(
                    &at("expanded_digits"),
                    || new.expanded_digits().to_string(),
                    || old.expanded_digits().to_string(),
                );
            }
            if new.kind() == NumberKind::Int {
                assert_eq!(new.int_text(), old.int_text(), "{}", at("int_text"));
            }
            // The value, through its integer (exact for integral values) and
            // through a number built from it.
            if let Some(value) = old.to_bigint() {
                let rebuilt = Number::from_bigint(value.clone(), lexeme.to_owned());
                let reference = Old::from_bigint(value, lexeme.to_owned());
                assert_eq!(
                    format!("{rebuilt:?}"),
                    format!("{reference:?}"),
                    "{}",
                    at("from_bigint")
                );
                if long_integer_before_335(&rebuilt) {
                    assert_eq!(
                        rebuilt.canonical(),
                        reference.int_text(),
                        "{}",
                        at("from_bigint canonical")
                    );
                } else {
                    assert_eq!(
                        rebuilt.canonical(),
                        reference.canonical(),
                        "{}",
                        at("from_bigint canonical")
                    );
                }
            }
        }
    }

    /// Reading, validating and combining a record with a long decimal
    /// literal (integer or decimal) builds no binary integer: its texts come
    /// from the kept digits (Tools#307).
    #[test]
    fn the_common_calls_convert_no_digits() {
        use crate::{Container, Engine, Operation};
        let record = "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\nschemaVersion: '2.1'\ngenome: G\ntaxon:\n  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606\nversion: 0.0.1\nmetadataAuthor:\n- name: A\n  uri: https://orcid.org/0000-0002-5719-4024\nassemblyAuthor:\n- name: D\n  uri: https://orcid.org/0000-0003-3192-6538\ndateCreated: '2022-03-21'\nmasking: soft-masked\n";
        let digits = "7".repeat(50_000);
        let engine = Engine::new().unwrap();
        for value in [
            digits.clone(),
            format!("-{digits}"),
            format!("0.{digits}"),
            format!("-1.{digits}e-7"),
            format!("{digits}.0e-49990"),
        ] {
            let metadata = format!("{record}x-n: {value}\nx-m: [{value}, {{a: {value}}}]\n");
            crate::radix::CONVERSIONS.with(|c| c.set(0));
            // The record as YAML, then as JSON with the same literals.
            let as_json = serde_json::to_string(
                &engine
                    .read_metadata(Container::MetadataYaml, record.as_bytes())
                    .unwrap()
                    .to_json(),
            )
            .unwrap();
            let as_json = format!(
                "{},\"x-n\":{value},\"x-m\":[{value},{{\"a\":{value}}}]}}",
                as_json.strip_suffix('}').unwrap()
            );
            for (container, text) in [
                (Container::MetadataYaml, &metadata),
                (Container::MetadataJson, &as_json),
            ] {
                engine
                    .verify_bytes(Operation::Validate, container, text.as_bytes())
                    .unwrap();
                let read = engine.read_metadata(container, text.as_bytes()).unwrap();
                assert!(read.to_json().get("x-n").is_some_and(|n| n.is_number()));
                engine
                    .combine_bytes(text.as_bytes(), container, b">s\nACGT\n", Container::Fasta)
                    .unwrap();
            }
            assert_eq!(
                crate::radix::CONVERSIONS.with(|c| c.get()),
                0,
                "{}",
                &value[..60]
            );
        }
    }

    /// Tools#335: an integer's canonical and JSON texts are its digits at
    /// any length (past 1,000 digits they were `<digits>e0`), so JSON from
    /// [`Value::to_json`] reads back as the same integer: valid, where a
    /// 50,000-digit integer read back as a decimal failed R13. A decimal
    /// past 1,000 digits keeps its exponent form.
    #[test]
    fn long_integers_round_trip_through_json_as_integers() {
        use crate::{Container, Engine, Operation};
        let hex = format!("0x{}", "f".repeat(4000));
        for lexeme in [
            "7".repeat(1000),
            "7".repeat(1001),
            format!("-{}", "7".repeat(1001)),
            format!("+000{}", "7".repeat(1001)),
            format!("1{}", "0".repeat(1000)),
            format!("-1{}", "0".repeat(49_999)),
            "7".repeat(50_000),
            hex.clone(),
        ] {
            let n = Number::parse_int(&lexeme).unwrap();
            let digits = n.int_text();
            assert!(!digits.contains('e'));
            assert_eq!(n.canonical(), digits);
            assert_eq!(n.json_text(), digits);
            assert_eq!(n.to_string(), digits);
            reads_back(&n);
            let json = serde_json::to_string(&Value::Number(n.clone()).to_json()).unwrap();
            assert_eq!(json, digits);
            assert!(
                Number::parse_json(&json)
                    .is_ok_and(|back| back == n && back.kind() == NumberKind::Int)
            );
        }
        for decimal in [format!("{}.0", "7".repeat(1001)), "1.0e+1000".to_owned()] {
            let n = Number::parse_decimal(&decimal).unwrap();
            assert!(n.canonical().contains('e'), "{decimal}");
            reads_back(&n);
        }
        // Through the engine: a record with a 50,000-digit integer, read,
        // written by `to_json` and read back, is valid with the same value.
        let digits = "7".repeat(50_000);
        let record = format!(
            "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\nschemaVersion: '2.1'\ngenome: G\ntaxon:\n  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606\nversion: 0.0.1\nmetadataAuthor:\n- name: A\n  uri: https://orcid.org/0000-0002-5719-4024\nassemblyAuthor:\n- name: D\n  uri: https://orcid.org/0000-0003-3192-6538\ndateCreated: '2022-03-21'\nmasking: soft-masked\nx-n: {digits}\nx-m: [-{digits}, {{a: {digits}}}]\n"
        );
        let engine = Engine::new().unwrap();
        let read = engine
            .read_metadata(Container::MetadataYaml, record.as_bytes())
            .unwrap();
        let json = serde_json::to_string(&read.to_json()).unwrap();
        assert!(json.contains(&format!("\"x-n\":{digits},")));
        assert!(!json.contains(&format!("{digits}e0")));
        let report = engine
            .verify_bytes(
                Operation::Validate,
                Container::MetadataJson,
                json.as_bytes(),
            )
            .unwrap();
        let yaml_report = engine
            .verify_bytes(
                Operation::Validate,
                Container::MetadataYaml,
                record.as_bytes(),
            )
            .unwrap();
        // The same findings (the record has no checksum) and no R13.
        let found = |r: &crate::Report| {
            r.diagnostics
                .iter()
                .map(|d| (d.code, d.rule, d.message.clone()))
                .collect::<Vec<_>>()
        };
        assert_eq!(found(&report), found(&yaml_report));
        assert!(!report.diagnostics.iter().any(|d| d.rule == Some("R13")));
        let back = engine
            .read_metadata(Container::MetadataJson, json.as_bytes())
            .unwrap();
        assert_eq!(back, read);
        assert!(matches!(back.get("x-n"), Some(Value::Number(n)) if n.kind() == NumberKind::Int));
    }

    #[test]
    fn short_bit_lengths_are_exact() {
        let mut rng = Rng(1000);
        for n in (0..=1000).step_by(7).chain([999, 1000]) {
            for _ in 0..4 {
                let digits = rng.digits(n);
                let text = DigitText {
                    head: &digits[..n / 3],
                    tail: &digits[n / 3..],
                };
                assert_eq!(text.short_bits(), text.to_biguint().bits(), "{digits}");
            }
        }
        let nines = "9".repeat(1000);
        let all = DigitText {
            head: &nines,
            tail: "",
        };
        assert_eq!(all.short_bits(), all.to_biguint().bits());
    }

    #[test]
    fn numbers_match_the_implementation_before_tools_307() {
        let _quiet = QuietPanics::new();
        let rounds: usize = std::env::var("FH_NUMBER_ROUNDS")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(4000);
        let mut rng = Rng(0x0307_0307_0307_0307);
        let mut lexemes: Vec<String> = Vec::new();
        for _ in 0..rounds {
            lexemes.push(lexeme(&mut rng));
        }
        // Equality between numbers, old and new alike, over pairs.
        for pair in lexemes.chunks(2).take(rounds / 4) {
            if let [a, b] = pair {
                for (pa, pb) in [(a, b), (a, a)] {
                    let new = (Number::parse_json(pa), Number::parse_json(pb));
                    let old = (Old::parse_json(pa), Old::parse_json(pb));
                    if let ((Ok(n1), Ok(n2)), (Ok(o1), Ok(o2))) = (new, old) {
                        let what = format!("{pa:?} == {pb:?}");
                        if overflowed_before_334(&n1) || overflowed_before_334(&n2) {
                            // The old `==` overflowed (Tools#334).
                            let same = n1.kind == n2.kind && n1.same_value(&n2);
                            assert_eq!(n1 == n2, same, "{what}");
                        } else {
                            agree(&what, || n1 == n2, || o1 == o2);
                        }
                    }
                }
            }
        }
        // Written with the exponent `i64::MIN` (read since Tools#334).
        for lexeme in [
            "1e-9223372036854775808",
            "-120E-9223372036854775808",
            "+0e-9223372036854775808",
            "000.e-9223372036854775808",
            "5.e-0009223372036854775808",
            "0.5e-9223372036854775808",
        ] {
            lexemes.push(lexeme.to_owned());
        }
        WIDENED.with(|w| w.set(0));
        for lexeme in &lexemes {
            same_as_before(lexeme);
        }
        assert!(WIDENED.with(|w| w.get()) >= 12);
    }

    #[test]
    fn long_integers_match_the_implementation_before_tools_307() {
        let _quiet = QuietPanics::new();
        // Past the conversion's leaf size, in every form: decimal (with
        // signs and leading zeros), hex and octal, and decimals whose
        // digits straddle the point.
        let mut rng = Rng(307);
        for n in [1024, 1025, 2049, 4301, 9000, 20_000, 41_000] {
            let digits = rng.digits(n);
            let nonzero = format!("7{}", &digits[1..]);
            let hex: String = (0..n)
                .map(|_| b"0123456789abcdef"[rng.below(16)] as char)
                .collect();
            for lexeme in [
                nonzero.clone(),
                format!("-{nonzero}"),
                format!("+000{nonzero}"),
                format!("1{}", "0".repeat(n)),
                format!("0x{hex}"),
                format!("-0X{hex}"),
                format!("0o{}", "7".repeat(n)),
                format!("{}.{}", &nonzero[..n / 2], &nonzero[n / 2..]),
                format!("-0.{}e{}", nonzero, n / 3),
                format!("1.{}1", "0".repeat(n)),
                format!("{nonzero}000.000e-5"),
            ] {
                same_as_before(&lexeme);
            }
        }
    }

    fn canon(text: &str) -> String {
        Number::parse_json(text).unwrap().canonical()
    }

    #[test]
    fn integers_are_exact() {
        assert_eq!(canon("3100000000"), "3100000000");
        assert_eq!(canon("9007199254740993"), "9007199254740993");
        assert_eq!(canon("-9223372036854775809"), "-9223372036854775809");
        assert_eq!(
            canon("1000000000000000000000000000000"),
            "1000000000000000000000000000000"
        );
        assert_eq!(Number::parse_int("0x1F").unwrap().canonical(), "31");
        assert_eq!(Number::parse_int("+5").unwrap().canonical(), "5");
        assert_eq!(Number::parse_int("0x1F").unwrap().lexeme(), "0x1F");
    }

    #[test]
    fn decimals_are_exact() {
        assert_eq!(canon("1.10"), "1.1");
        assert_eq!(canon("0.1"), "0.1");
        assert_eq!(canon("1.0"), "1");
        assert_eq!(canon("1.5e+3"), "1500");
        assert_eq!(canon("-0.00120"), "-0.0012");
        assert_eq!(Number::parse_decimal(".5").unwrap().canonical(), "0.5");
        assert_eq!(Number::parse_decimal("1.").unwrap().canonical(), "1");
        assert!(Number::parse_decimal("1.0").unwrap().is_integral());
        assert_eq!(Number::parse_decimal("1.0").unwrap().json_text(), "1.0");
        // Python's `float("-0.0")` keeps the sign (#280 review, `hr.py`).
        let negative_zero = Number::parse_decimal("-0.0").unwrap().as_f64().0;
        assert!(negative_zero == 0.0 && negative_zero.is_sign_negative());
        assert!(
            Number::parse_decimal("0.0")
                .unwrap()
                .as_f64()
                .0
                .is_sign_positive()
        );
        assert!(
            Number::parse_int("-0")
                .unwrap()
                .as_f64()
                .0
                .is_sign_positive()
        );
    }

    #[test]
    fn python_number_differences() {
        let d = |t: &str| Number::parse_decimal(t).unwrap().differs_in_python();
        let i = |t: &str| Number::parse_int(t).unwrap().differs_in_python();
        for same in [
            "0.1",
            "1.0",
            "1.5e+3",
            "0.0",
            "1.7976931348623157e+308",
            "5e-324",
            "1e22",
        ] {
            assert!(!d(same), "{same}");
        }
        for differs in [
            "0.99999999999999999999",
            "1.0e-400",
            "1.0e+400",
            "1.7976931348623159e+308",
            "9007199254740993.0",
            "2.0e-324",
            "-0.0",
            "0.10000000000000001",
        ] {
            assert!(d(differs), "{differs}");
        }
        // Ties (Tools#348): the binary64 lies exactly halfway between two
        // equally short round-trip texts. Python's `repr` takes the
        // correctly rounded one, ties to even; Rust's `{:e}` rounds the tie
        // up, to the lexeme. Python's text, pinned from CPython 3.15, is
        // not the lexeme's value, so the lexeme is marked, and Python's own
        // text is no longer marked (the old check marked it). Most are from
        // the serializer manifest; the last two are in lower binades.
        for (tie, python) in [
            ("2171989563243622.3", "2171989563243622.2"),
            ("2005422031217405.3", "2005422031217405.2"),
            ("863349599694349.3", "863349599694349.2"),
            ("91360131761621.13", "91360131761621.12"),
            ("95591888807833.13", "95591888807833.12"),
            ("905595688918708.3", "905595688918708.2"),
            ("598033647021860.3", "598033647021860.2"),
            ("-1140626226217675.3", "-1140626226217675.2"),
            ("-111708738123459.13", "-111708738123459.12"),
            ("566891578549.6563", "566891578549.6562"),
            ("2.9802322387695313e-8", "2.9802322387695312e-08"),
        ] {
            let n = Number::parse_decimal(tie).unwrap();
            let p = Number::parse_decimal(python).unwrap();
            assert_eq!(p.to_f64().to_bits(), n.to_f64().to_bits(), "{tie}");
            let ours = crate::serialize::shortest_nearest(n.to_f64());
            assert!(
                Number::parse_decimal(&ours).unwrap().same_value(&p),
                "{tie}: {ours}"
            );
            assert!(d(tie), "{tie}");
            assert!(!d(python), "{python}");
        }
        assert!(!i(&"9".repeat(4300)));
        assert!(i(&"9".repeat(4301)));
        assert!(i(&format!("-{}", "9".repeat(4301))));
        assert!(!i(&format!("0x{}", "f".repeat(3571))));
        assert!(i(&format!("0x{}", "f".repeat(3572))));
        assert_eq!(
            Number::parse_int(&format!("+{}", "9".repeat(4302)))
                .unwrap()
                .py_int_literal_over_limit(),
            Some(4302)
        );
        assert!(!i("9007199254740993"));
    }

    #[test]
    fn binary64_overflow() {
        assert!(
            !Number::parse_decimal("1.7976931348623157e308")
                .unwrap()
                .overflows_binary64()
        );
        assert!(
            Number::parse_decimal("1.8e308")
                .unwrap()
                .overflows_binary64()
        );
        let (value, exact) = Number::parse_decimal("0.1").unwrap().as_f64();
        assert_eq!(value, 0.1);
        assert!(!exact);
        let (value, exact) = Number::parse_decimal("0.5").unwrap().as_f64();
        assert_eq!(value, 0.5);
        assert!(exact);
        assert!(!Number::parse_int("9007199254740993").unwrap().as_f64().1);
        assert!(Number::parse_int("9007199254740992").unwrap().as_f64().1);
    }

    /// Tools#334: numbers whose exponent is at or near the `i64` limits,
    /// for 1 to 50 digits, every sign, integer and decimal mantissas (the
    /// digits on both sides of the point), as `(lexeme, negative, digits,
    /// exponent)`. Their positional form is far past 1,000 digits.
    fn at_the_i64_limits() -> Vec<(String, bool, String, i64)> {
        let mut numbers = Vec::new();
        for length in 1..=50usize {
            // No trailing zero, so the mantissa keeps every digit.
            let digits: String = (0..length)
                .map(|i| (b'1' + (i * 7 % 9) as u8) as char)
                .collect();
            let length = length as i64;
            for split in [length, 1, length / 2] {
                if split == 0 {
                    continue;
                }
                let fraction = length - split;
                let mantissa = if fraction == 0 {
                    digits.clone()
                } else {
                    let split = split as usize;
                    format!("{}.{}", &digits[..split], &digits[split..])
                };
                for exponent in [
                    i64::MAX,
                    i64::MAX - 1,
                    // The last exponent the old `canonical` did not
                    // overflow, and the first it did.
                    i64::MAX - length,
                    i64::MAX - length + 1,
                    i64::MIN,
                    i64::MIN + 1,
                    -i64::MAX + 50,
                ] {
                    // The exponent written: the value's plus the digits
                    // after the point.
                    let Some(written) = exponent.checked_add(fraction) else {
                        continue;
                    };
                    for sign in ["", "-", "+"] {
                        for zeros in ["", "000"] {
                            numbers.push((
                                format!("{sign}{zeros}{mantissa}e{written}"),
                                sign == "-",
                                digits.clone(),
                                exponent,
                            ));
                        }
                    }
                }
            }
        }
        numbers
    }

    #[test]
    fn exponents_at_the_i64_limits_are_exact() {
        let numbers = at_the_i64_limits();
        let mut min = 0;
        for (lexeme, negative, digits, exponent) in &numbers {
            let n = Number::parse_json(lexeme).unwrap();
            assert_eq!(
                (n.kind(), n.negative, n.exponent),
                (NumberKind::Decimal, *negative, *exponent),
                "{lexeme}"
            );
            min += usize::from(*exponent == i64::MIN);
            reads_back(&n);
            let sign = if *negative { "-" } else { "" };
            let text = format!("{sign}{digits}e{exponent}");
            assert_eq!(n.canonical(), text, "{lexeme}");
            assert_eq!(n.json_text(), text, "{lexeme}");
            assert_eq!(n.to_string(), text, "{lexeme}");
            assert_eq!(n.scientific(), text, "{lexeme}");
            assert_eq!(n.expanded_digits(), 0, "{lexeme}");
            assert_eq!(n.is_integral(), *exponent >= 0, "{lexeme}");
            assert_eq!(n.to_bigint(), None, "{lexeme}");
            assert_eq!(n.as_i64(), None, "{lexeme}");
            assert!(n.differs_in_python(), "{lexeme}");
            // R13: a positive exponent overflows binary64, a negative one
            // underflows to a zero of the lexeme's sign.
            let value = n.to_f64();
            assert_eq!(n.overflows_binary64(), *exponent > 0, "{lexeme}");
            if *exponent > 0 {
                assert!(value.is_infinite(), "{lexeme}");
            } else {
                assert_eq!(value, 0.0, "{lexeme}");
            }
            assert_eq!(value.is_sign_negative(), *negative, "{lexeme}");
            assert_eq!(n.as_f64(), (value, false), "{lexeme}");
            // `==`: the same value however written; not the other sign, a
            // digit more or less, or the next exponent.
            for (other, _, other_digits, other_exponent) in numbers.iter().take(400) {
                let m = Number::parse_json(other).unwrap();
                let same =
                    m.negative == *negative && other_digits == digits && other_exponent == exponent;
                assert_eq!(n == m, same, "{lexeme} == {other}");
            }
            let mut negated = n.clone();
            negated.negative = !n.negative;
            assert!(n == n.clone() && n != negated, "{lexeme}");
        }
        assert!(numbers.len() > 2000 && min > 100, "{} {min}", numbers.len());
        // The written exponent's range is `i64`'s; the value's exponent
        // (less the digits after the point, before trailing zeros are
        // moved into it) must stay within it too.
        for refused in [
            "1e9223372036854775808",
            "1e-9223372036854775809",
            "-1e18446744073709551616",
            "0.1e-9223372036854775808",
            "1.0e-9223372036854775808",
            "-.5e-9223372036854775808",
        ] {
            assert_eq!(Number::parse_json(refused), Err(NumberError), "{refused}");
        }
        for (read, exponent) in [
            ("1e-9223372036854775808", i64::MIN),
            ("-10e-9223372036854775808", i64::MIN + 1),
            ("0e-9223372036854775808", 0),
            ("7e-09223372036854775808", i64::MIN),
        ] {
            let n = Number::parse_json(read).unwrap();
            assert_eq!(n.exponent, exponent, "{read}");
            reads_back(&n);
        }
        // Zero has no exponent, however written.
        for zero in [
            "0e9223372036854775807",
            "-0.0e-9223372036854775807",
            "0.0e9223372036854775807",
        ] {
            let n = Number::parse_json(zero).unwrap();
            assert_eq!((n.canonical(), n.expanded_digits()), ("0".to_owned(), 0));
        }
    }

    /// Tools#334 through the engine: a record with such a number is
    /// read, validated and combined without a panic. R13 refuses an
    /// exponent past binary64; one below it reads as any other number
    /// (before, an exponent of `i64::MIN`, `0.1e-9223372036854775807`,
    /// was an internal error: `canonical` overflowed in the schema check).
    /// JSON, and YAML for the lexemes with a point (R12 refuses a plain
    /// `1e+5` and `1.5e5`, which YAML 1.1 reads as strings).
    #[test]
    fn exponents_at_the_i64_limits_through_the_engine() {
        use crate::{Container, Engine, Operation};
        let json_record = "{\"schema\":\"https://w3id.org/fair-bioheaders/fhr/v0.6.0\",\"schemaVersion\":\"2.1\",\"genome\":\"G\",\"taxon\":{\"name\":\"Homo sapiens\",\"uri\":\"https://identifiers.org/taxonomy:9606\"},\"version\":\"0.0.1\",\"metadataAuthor\":[{\"name\":\"A\",\"uri\":\"https://orcid.org/0000-0002-5719-4024\"}],\"assemblyAuthor\":[{\"name\":\"D\",\"uri\":\"https://orcid.org/0000-0003-3192-6538\"}],\"dateCreated\":\"2022-03-21\",\"masking\":\"soft-masked\"";
        let yaml_record = "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\nschemaVersion: '2.1'\ngenome: G\ntaxon:\n  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606\nversion: 0.0.1\nmetadataAuthor:\n- name: A\n  uri: https://orcid.org/0000-0002-5719-4024\nassemblyAuthor:\n- name: D\n  uri: https://orcid.org/0000-0003-3192-6538\ndateCreated: '2022-03-21'\nmasking: soft-masked\n";
        let engine = Engine::new().unwrap();
        // Refused, read, and read with an exponent of `i64::MIN`.
        let mut results = [0usize; 3];
        for (lexeme, _, _, exponent) in at_the_i64_limits().iter().step_by(3) {
            // As JSON and YAML write it: no `+` sign or leading zeros.
            if lexeme.starts_with('+') || lexeme.trim_start_matches('-').starts_with("00") {
                continue;
            }
            let json = format!("{json_record},\"x-n\":{lexeme},\"x-m\":[{lexeme}]}}");
            // YAML 1.1 floats sign their exponent (R12 refuses `1.5e5`).
            let signed = if lexeme.contains("e-") {
                lexeme.clone()
            } else {
                lexeme.replace('e', "e+")
            };
            let yaml = format!("{yaml_record}x-n: {signed}\nx-m: [{signed}]\n");
            let mut inputs = vec![(Container::MetadataJson, json)];
            if lexeme.contains('.') {
                inputs.push((Container::MetadataYaml, yaml));
            }
            for (container, text) in inputs {
                let text = text.as_bytes();
                let what = format!("{lexeme} ({container:?})");
                let valid = engine.verify_bytes(Operation::Validate, container, text);
                let read = engine.read_metadata(container, text);
                let combined =
                    engine.combine_bytes(text, container, b">s\nACGT\n", Container::Fasta);
                if *exponent > 0 {
                    assert!(read.is_err() && combined.is_err(), "{what}");
                    assert!(format!("{valid:?}").contains("R13"), "{what}: {valid:?}");
                    results[0] += 1;
                } else {
                    let read = read.unwrap();
                    let expected = Number::parse_json(lexeme).unwrap();
                    assert!(
                        matches!(read.get("x-n"), Some(Value::Number(n)) if *n == expected
                            && n.canonical() == expected.canonical()),
                        "{what}"
                    );
                    combined.unwrap();
                    results[1] += 1;
                    results[2] += usize::from(*exponent == i64::MIN);
                }
            }
        }
        assert!(
            results[0] > 50 && results[1] > 50 && results[2] > 10,
            "{results:?}"
        );
    }

    /// Tools#333: a finite decimal with 655,360 or more digits after its
    /// point was read as infinite (`str::parse::<f64>` stops reading an
    /// exponent at 65,536) and refused by R13. Expected values are Python's
    /// `float()` of the same literals (the reference's reader), checked
    /// when this test was written: `1.0`, `-1.0`, `100000.0`, `f64::MAX`,
    /// `inf`, `-inf`, `0.0`, `5e-324`, `1.0000000000000002`. Around the
    /// boundary, near `f64::MAX` (2^1024 - 2^970, halfway to 2^1024, rounds
    /// up), tiny values, and the halfway points next to the least
    /// subnormal and to 1, each followed by a long fraction (a nonzero
    /// digit 700,000 places on decides the rounding).
    #[test]
    fn long_fractions_round_as_python_reads_them() {
        const F: usize = 700_000;
        let threshold: BigInt = (BigInt::from(1) << 1024) - (BigInt::from(1) << 970);
        let below = &threshold - 1;
        // 2^-1075 = 5^1075 / 10^1075: 752 digits after 323 zeros.
        let five = BigUint::from(5u32).pow(1075).to_string();
        let half_min = format!("0.{}{five}", "0".repeat(1075 - five.len()));
        let half_min_less = format!("{}4{}", &half_min[..half_min.len() - 1], "9".repeat(F));
        let half_one = "1.00000000000000011102230246251565404236316680908203125";
        let half_one_less = format!("{}4{}", &half_one[..half_one.len() - 1], "9".repeat(F));
        let one = |f: usize| format!("1.{}1", "0".repeat(f - 1));
        let tiny = format!("{}1", "0".repeat(F));
        let mut cases: Vec<(String, f64)> = [65_535, 65_536, 65_537, 655_359, 655_360, 655_361]
            .into_iter()
            .chain([1_000_000])
            .map(|f| (one(f), 1.0))
            .collect();
        cases.extend([
            (format!("-{}", one(655_360)), -1.0),
            (format!("{}e+5", one(655_360)), 100_000.0),
            (format!("1.7976931348623157{tiny}e308"), f64::MAX),
            (format!("{threshold}.{tiny}"), f64::INFINITY),
            (format!("{threshold}.0"), f64::INFINITY),
            (format!("{below}.{}", "9".repeat(F)), f64::MAX),
            (format!("-{threshold}.{tiny}"), f64::NEG_INFINITY),
            (format!("0.{}{}", "0".repeat(400), "1".repeat(F)), 0.0),
            // Orders 308 and 310 (digits before the point), either side of
            // the one whose digits decide.
            (format!("{}.{}", "9".repeat(308), "9".repeat(F)), 1e308),
            (format!("1{}.{tiny}", "0".repeat(309)), f64::INFINITY),
            // Not only infinity: the old parse read this exponent as
            // -65,536, so this value, which underflows to 0, as about
            // 1.11e-237.
            (format!("{}e-655360", "1".repeat(65_300)), 0.0),
            (format!("4.9406564584124654{tiny}e-324"), 5e-324),
            (half_min.clone(), 0.0),
            (format!("{half_min}{tiny}"), 5e-324),
            (half_min_less, 0.0),
            (half_one.to_owned(), 1.0),
            (format!("{half_one}{tiny}"), 1.000_000_000_000_000_2),
            (half_one_less, 1.0),
        ]);
        let mut misread = 0;
        for (lexeme, expected) in &cases {
            let what = format!(
                "{}… ({} bytes)",
                &lexeme[..lexeme.len().min(40)],
                lexeme.len()
            );
            let n = Number::parse_decimal(lexeme).unwrap();
            let value = n.to_f64();
            assert_eq!(value.to_bits(), expected.to_bits(), "{what}: {value:e}");
            assert_eq!(n.overflows_binary64(), expected.is_infinite(), "{what}");
            assert_eq!(n.as_f64(), (*expected, false), "{what}");
            assert!(n.differs_in_python(), "{what}");
            // The implementation before: the same wherever its parse could
            // read the exponent; past it (-655,360 or below, read as -65,536
            // to -655,359), a larger magnitude than the value's: infinity,
            // or a finite nonzero value where the value underflows to 0.
            let old = Old::parse_decimal(lexeme).unwrap();
            if old.to_f64().to_bits() != value.to_bits() {
                misread += 1;
                assert!(n.exponent <= -655_360, "{what}");
                assert!(old.to_f64().abs() > value.abs(), "{what}");
                assert!(!n.overflows_binary64(), "{what}");
            } else {
                assert_eq!(old.overflows_binary64(), n.overflows_binary64(), "{what}");
            }
        }
        // 655,360 and 655,361 digits after the point, 1,000,000 and the
        // negative (not `e+5`, whose exponent, -655,355, the old parse
        // read), the nine 700,000-digit fractions of finite values, and the
        // 65,300 ones read as a finite nonzero value.
        assert_eq!(misread, 14);
        // An integer read from binary digits: its bits decide, but for
        // 1,024 bits, where the value does (2^1024 - 2^970 overflows).
        for (value, overflows) in [
            (threshold.clone() - 1, false),
            (threshold.clone(), true),
            (threshold.clone() + 1, true),
            (BigInt::from(1) << 1023, false),
            ((BigInt::from(1) << 1024) - 1, true),
            (BigInt::from(1) << 1024, true),
        ] {
            for lexeme in [
                format!("0x{value:x}"),
                format!("-0x{value:x}"),
                format!("0o{value:o}"),
            ] {
                // `-0x` is not a YAML/JSON integer: built from the value.
                let n = match lexeme.strip_prefix('-') {
                    Some(_) => Number::from_bigint(-value.clone(), lexeme.clone()),
                    None => Number::parse_int(&lexeme).unwrap(),
                };
                assert!(matches!(n.digits, Digits::Binary(_)), "{lexeme}");
                assert_eq!(n.overflows_binary64(), overflows, "{lexeme}");
                assert_eq!(n.to_f64().is_infinite(), overflows, "{lexeme}");
            }
        }
    }

    /// Tools#333 through the engine: a record with a finite decimal of
    /// 655,360 or more fraction digits is valid (R13) and written as
    /// Python's float; one just past `f64::MAX` is refused (R13), JSON and
    /// YAML alike.
    #[test]
    fn long_fractions_through_the_engine() {
        use crate::{Container, Engine, Operation};
        let yaml_record = "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\nschemaVersion: '2.1'\ngenome: G\ntaxon:\n  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606\nversion: 0.0.1\nmetadataAuthor:\n- name: A\n  uri: https://orcid.org/0000-0002-5719-4024\nassemblyAuthor:\n- name: D\n  uri: https://orcid.org/0000-0003-3192-6538\ndateCreated: '2022-03-21'\nmasking: soft-masked\n";
        let json_record = "{\"schema\":\"https://w3id.org/fair-bioheaders/fhr/v0.6.0\",\"schemaVersion\":\"2.1\",\"genome\":\"G\",\"taxon\":{\"name\":\"Homo sapiens\",\"uri\":\"https://identifiers.org/taxonomy:9606\"},\"version\":\"0.0.1\",\"metadataAuthor\":[{\"name\":\"A\",\"uri\":\"https://orcid.org/0000-0002-5719-4024\"}],\"assemblyAuthor\":[{\"name\":\"D\",\"uri\":\"https://orcid.org/0000-0003-3192-6538\"}],\"dateCreated\":\"2022-03-21\",\"masking\":\"soft-masked\"";
        let engine = Engine::new().unwrap();
        let threshold = (BigInt::from(1) << 1024) - (BigInt::from(1) << 970);
        let tiny = format!("{}1", "0".repeat(655_360));
        for (lexeme, written) in [
            (format!("1.{tiny}"), Some("1.0")),
            (format!("-2.5{tiny}e+3"), Some("-2500.0")),
            (
                format!("{}.{}", &threshold - 1, "9".repeat(655_360)),
                Some("1.7976931348623157e+308"),
            ),
            (format!("{threshold}.{tiny}"), None),
        ] {
            for (container, text) in [
                (
                    Container::MetadataYaml,
                    format!("{yaml_record}x-n: {lexeme}\n"),
                ),
                (
                    Container::MetadataJson,
                    format!("{json_record},\"x-n\":{lexeme}}}"),
                ),
            ] {
                let what = format!("{}… ({container:?})", &lexeme[..12]);
                let report = engine
                    .verify_bytes(Operation::Validate, container, text.as_bytes())
                    .unwrap();
                let r13 = report.diagnostics.iter().any(|d| d.rule == Some("R13"));
                assert_eq!(r13, written.is_none(), "{what}: {:?}", report.diagnostics);
                let combined = engine.combine_bytes(
                    text.as_bytes(),
                    container,
                    b">s\nACGT\n",
                    Container::Fasta,
                );
                match written {
                    Some(float) => {
                        let read = engine.read_metadata(container, text.as_bytes()).unwrap();
                        assert!(
                            matches!(read.get("x-n"), Some(Value::Number(n)) if n.lexeme() == lexeme),
                            "{what}"
                        );
                        let header = String::from_utf8(combined.unwrap().output).unwrap();
                        assert!(header.contains(&format!("\n;~x-n: {float}\n")), "{what}");
                    }
                    None => assert!(combined.is_err(), "{what}"),
                }
            }
        }
    }

    #[test]
    fn i64_fast_path() {
        assert_eq!(
            Number::parse_int("9223372036854775807").unwrap().as_i64(),
            Some(i64::MAX)
        );
        assert_eq!(
            Number::parse_int("9223372036854775808").unwrap().as_i64(),
            None
        );
    }

    #[test]
    fn text_bytes_bound_covers_the_source_and_the_canonical_text() {
        let zeros = "0".repeat(5000);
        let mut cases: Vec<Number> = [
            "0",
            "-0",
            "1",
            "-1.5",
            "1.0",
            "1e3",
            "1e999",
            "1e1000",
            "1E-999",
            "1e-1001",
            "123.456e-7",
            "0.000001",
            "9223372036854775808",
            "1e9223372036854775807",
            "-1e-9223372036854775808",
        ]
        .iter()
        .map(|t| Number::parse_json(t).unwrap())
        .collect();
        cases.push(Number::parse_json(&format!("1.{zeros}")).unwrap());
        cases.push(Number::parse_json(&format!("1e{zeros}1")).unwrap());
        cases.push(Number::parse_json(&format!("0.{zeros}1")).unwrap());
        cases.push(Number::parse_int("0x1F").unwrap());
        cases.push(Number::parse_int(&format!("0x{}", "f".repeat(3000))).unwrap());
        cases.push(Number::from_bigint(
            BigInt::from(10).pow(4000),
            "1e4000".to_owned(),
        ));
        for n in &cases {
            let held = n.lexeme().len() + n.json_text().len();
            assert!(
                n.text_bytes_bound() >= held,
                "{}: {} < {held}",
                n.lexeme(),
                n.text_bytes_bound()
            );
        }
        // The edge an estimated digit count misjudged (9e999 expands to
        // 1,000 digits): the exact zeros keep the bound there too.
        for t in [
            "9e999", "8e999", "-9.9e998", "9e998", "-8e999", "9.99e997", "9e-1000", "-9e-999",
        ] {
            let n = Number::parse_json(t).unwrap();
            let held = n.lexeme().len() + n.json_text().len();
            assert!(
                n.text_bytes_bound() >= held,
                "{t}: {} < {held}",
                n.text_bytes_bound()
            );
            assert!(
                n.canonical_zeros() + n.with_digits(|d| d.len()) + 3 >= n.canonical().len(),
                "{t}"
            );
        }
        // Small numbers stay small: no per-number allowance for 1,000 zeros.
        assert!(Number::parse_json("0").unwrap().text_bytes_bound() <= 9);
    }
}
