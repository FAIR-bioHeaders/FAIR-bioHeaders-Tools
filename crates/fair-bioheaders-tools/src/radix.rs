// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Decimal digits to binary for long integers in less than quadratic time
//! (Tools#307).
//!
//! `num-bigint`'s `parse_bytes` reads decimal text one machine word at a
//! time, multiplying the whole value read so far by 10^19 for each, so
//! reading n digits costs O(n^2) (about 1 s for 900,000 digits, 14 s for
//! 3,000,000, natively). [`parse_decimal`] divides the digits in halves
//! instead and joins them with one multiplication by a power of ten
//! (`num-bigint`'s Karatsuba and Toom-3), so it costs O(M(n) log n), M(n)
//! the cost of a multiplication. Up to [`LEAF_DIGITS`] digits it uses
//! `parse_bytes`, whose quadratic cost is small there. The result is
//! exact and equal to `parse_bytes`' (`tests` compares them).
//!
//! The other direction needs nothing here: `num-bigint` 0.4.8 writes a
//! long integer in decimal by halves already (dividing by squared powers
//! of its base, with its schoolbook division), and only a value read from
//! binary digits (a `0x`/`0o` literal, `Number::from_bigint`) is written
//! that way. A Newton-reciprocal (Barrett) division was tried for it and
//! dropped: with `num-bigint`'s multiplication it was slower than
//! `to_string` up to 3,000,000 digits.
//!
//! Memory: beside the result, the powers of ten the digits are split at
//! (their sizes double, up to about half the value's) and the halves being
//! joined; a few times the value's binary size at most.

use num_bigint::BigUint;
use num_traits::Zero;

#[cfg(test)]
thread_local! {
    /// How many times [`parse_decimal`] ran on this thread (tests count the
    /// conversions a call needs).
    pub(crate) static CONVERSIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Values of at most this many decimal digits use `num-bigint`'s
/// conversion, whose quadratic cost is small there.
const LEAF_DIGITS: usize = 1024;

/// The integer that `digits` (ASCII decimal digits, leading zeros allowed,
/// empty for zero) denote.
pub(crate) fn parse_decimal(digits: &[u8]) -> BigUint {
    debug_assert!(digits.iter().all(u8::is_ascii_digit));
    #[cfg(test)]
    CONVERSIONS.with(|c| c.set(c.get() + 1));
    if digits.len() <= LEAF_DIGITS {
        return parse_leaf(digits);
    }
    // powers[j] = 10^(LEAF_DIGITS * 2^j), while that is shorter than `digits`.
    let mut powers = vec![BigUint::from(10u32).pow(LEAF_DIGITS as u32)];
    while LEAF_DIGITS << powers.len() < digits.len() {
        let next = {
            let last = powers.last().expect("one power");
            last * last
        };
        powers.push(next);
    }
    parse_split(digits, &powers)
}

fn parse_leaf(digits: &[u8]) -> BigUint {
    if digits.is_empty() {
        return BigUint::zero();
    }
    BigUint::parse_bytes(digits, 10).expect("decimal digits")
}

fn parse_split(digits: &[u8], powers: &[BigUint]) -> BigUint {
    if digits.len() <= LEAF_DIGITS {
        return parse_leaf(digits);
    }
    // The low part is the largest LEAF_DIGITS * 2^j digits shorter than the
    // whole, so the high part is at most as long.
    let mut level = 0;
    while LEAF_DIGITS << (level + 1) < digits.len() {
        level += 1;
    }
    let split = digits.len() - (LEAF_DIGITS << level);
    let high = parse_split(&digits[..split], powers);
    let low = parse_split(&digits[split..], powers);
    high * &powers[level] + low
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
        fn digits(&mut self, n: usize) -> Vec<u8> {
            (0..n).map(|_| b'0' + (self.next() % 10) as u8).collect()
        }
    }

    fn reference(digits: &[u8]) -> BigUint {
        if digits.is_empty() {
            BigUint::zero()
        } else {
            BigUint::parse_bytes(digits, 10).unwrap()
        }
    }

    fn check(digits: &[u8]) {
        let expected = reference(digits);
        let parsed = parse_decimal(digits);
        assert_eq!(parsed, expected, "parse of {} digits", digits.len());
    }

    #[test]
    fn parse_equals_num_bigint() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        // Around every split size and leaf boundary, random digits.
        let mut lengths: Vec<usize> = (0..40).collect();
        for k in 0..6 {
            let edge = LEAF_DIGITS << k;
            lengths.extend([edge - 1, edge, edge + 1, edge + edge / 2]);
        }
        lengths.extend([3 * 4096, 20_000, 50_001]);
        for &n in &lengths {
            check(&rng.digits(n));
        }
        // Shapes: zeros, leading zeros, runs of nines, a one and zeros
        // (a power of ten), a power of ten minus one, around each power.
        for &n in &[1, 2, 1023, 1024, 1025, 2048, 2049, 4097, 9000, 33_000] {
            check(&vec![b'0'; n]);
            check(&vec![b'9'; n]);
            let mut one = vec![b'0'; n];
            one[0] = b'1';
            check(&one);
            let mut lead = rng.digits(n);
            lead[..n / 2].fill(b'0');
            check(&lead);
            let mut tail = rng.digits(n);
            tail[n / 2..].fill(b'0');
            check(&tail);
            // 10^k - 1, 10^k and 10^k + 1 for every split power.
            for k in [
                LEAF_DIGITS,
                2 * LEAF_DIGITS,
                4 * LEAF_DIGITS,
                8 * LEAF_DIGITS,
            ] {
                let p = BigUint::from(10u32).pow(k as u32);
                for v in [&p - 1u32, p.clone(), &p + 1u32, &p * &p - 1u32, &p * &p] {
                    assert_eq!(parse_decimal(v.to_string().as_bytes()), v);
                }
            }
        }
    }
}
