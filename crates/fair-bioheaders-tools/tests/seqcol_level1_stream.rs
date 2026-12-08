// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The level-1 digests stream canonical JSON into the hasher (review of
//! #299). They must be byte-identical to the digests of the materialised
//! canonical JSON that 559c3ae hashed: the functions below are 559c3ae's,
//! verbatim, and 600,000 seeded random collections are compared.

use fair_bioheaders_tools::SeqCol;
use fair_bioheaders_tools::seqcol::{canonical_integers, canonical_strings, sha512t24u};

// --- 559c3ae's canonical JSON, the oracle.
fn old_canonical_strings(items: &[String]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + items.iter().map(|s| s.len() + 3).sum::<usize>());
    out.push(b'[');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        old_canonical_json_string(item, &mut out);
    }
    out.push(b']');
    out
}

fn old_canonical_json_string(item: &str, out: &mut Vec<u8>) {
    out.push(b'"');
    for &byte in item.as_bytes() {
        match byte {
            b'"' => out.extend_from_slice(b"\\\""),
            b'\\' => out.extend_from_slice(b"\\\\"),
            0x08 => out.extend_from_slice(b"\\b"),
            b'\t' => out.extend_from_slice(b"\\t"),
            b'\n' => out.extend_from_slice(b"\\n"),
            0x0c => out.extend_from_slice(b"\\f"),
            b'\r' => out.extend_from_slice(b"\\r"),
            0x00..=0x1f => out.extend_from_slice(format!("\\u{byte:04x}").as_bytes()),
            _ => out.push(byte),
        }
    }
    out.push(b'"');
}

fn old_canonical_integers(items: &[u64]) -> Vec<u8> {
    let mut out = String::with_capacity(2 + items.len() * 8);
    out.push('[');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push(',');
        }
        out.push_str(&item.to_string());
    }
    out.push(']');
    out.into_bytes()
}

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// A string mixing ASCII, every control, `"`, `\`, DEL and multi-byte
    /// characters.
    fn string(&mut self) -> String {
        const PICKS: &[char] = &[
            'a',
            'Z',
            '0',
            ' ',
            '"',
            '\\',
            '/',
            '\u{0}',
            '\u{1}',
            '\u{8}',
            '\t',
            '\n',
            '\u{b}',
            '\u{c}',
            '\r',
            '\u{1f}',
            '\u{7f}',
            'é',
            '\u{2028}',
            '\u{feff}',
            '😀',
            '\u{10ffff}',
        ];
        let len = self.below(12) as usize;
        (0..len)
            .map(|_| match self.below(4) {
                0 => char::from_u32(self.below(0x80) as u32).unwrap(),
                _ => PICKS[self.below(PICKS.len() as u64) as usize],
            })
            .collect()
    }

    fn integer(&mut self) -> u64 {
        match self.below(4) {
            0 => self.below(10),
            1 => self.next(),
            2 => u64::MAX - self.below(3),
            _ => self.below(1 << 32),
        }
    }
}

#[test]
fn streamed_level1_equals_the_materialised_digests_of_559c3ae() {
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for _ in 0..600_000 {
        let records = rng.below(6) as usize;
        let c = SeqCol {
            names: (0..records).map(|_| rng.string()).collect(),
            lengths: (0..records).map(|_| rng.integer()).collect(),
            sequences: (0..records).map(|_| rng.string()).collect(),
            warnings: Vec::new(),
        };
        let l1 = c.level1();
        assert_eq!(
            l1.names,
            sha512t24u(&old_canonical_strings(&c.names)),
            "{c:?}"
        );
        assert_eq!(
            l1.lengths,
            sha512t24u(&old_canonical_integers(&c.lengths)),
            "{c:?}"
        );
        assert_eq!(
            l1.sequences,
            sha512t24u(&old_canonical_strings(&c.sequences)),
            "{c:?}"
        );
        // The public materialising functions give the old bytes too.
        assert_eq!(canonical_strings(&c.names), old_canonical_strings(&c.names));
        assert_eq!(
            canonical_integers(&c.lengths),
            old_canonical_integers(&c.lengths)
        );
    }
}
