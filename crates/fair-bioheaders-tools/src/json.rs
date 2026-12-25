// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! JSON metadata files (RFC 8259) read into the exact value tree.
//!
//! Matches the Python reference (`json.loads` with `_unique_object`):
//! duplicate object keys are refused, numbers keep their text, and the
//! non-standard `NaN`/`Infinity` tokens Python accepts are read so that R13
//! (not a syntax error) rejects them. Node and depth limits apply as for YAML.
//! Syntax errors end with Python's position text, `line L column C (char
//! P)` (P in characters); the wording before it follows `json.decoder`
//! where the engine's parser fails at the same place.

use crate::diagnostics::Code;
use crate::value::{Number, Value};
use crate::yaml::{LoadError, Loaded, YamlLimits, py_repr};
use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;

/// An object with more members than this is checked for duplicate keys with
/// a [`KeyIndex`]; a smaller one with a scan, which allocates nothing.
const SCANNED_KEYS: usize = 16;

/// The keys of one object being read, by hash (specs/021 R-06): an open
/// table of positions in its member list, so no key is copied. At most half
/// of the table is used.
struct KeyIndex {
    hasher: RandomState,
    /// 0 for a free slot, otherwise a member's position plus one.
    slots: Vec<usize>,
}

impl KeyIndex {
    /// The index of `items`, whose keys are distinct.
    fn new(items: &[(String, Value)]) -> KeyIndex {
        let mut index = KeyIndex {
            hasher: RandomState::new(),
            slots: Vec::new(),
        };
        index.rebuild(items);
        index
    }

    /// A table four times as long as `items`, holding them.
    fn rebuild(&mut self, items: &[(String, Value)]) {
        // Freed first, so that the two tables are never held together.
        self.slots = Vec::new();
        self.slots = vec![0; (items.len() * 4).next_power_of_two()];
        for (i, (key, _)) in items.iter().enumerate() {
            if let Err(slot) = self.find(items, key) {
                self.slots[slot] = i + 1;
            }
        }
    }

    /// The slot that holds `key`, or the free slot where it belongs.
    fn find(&self, items: &[(String, Value)], key: &str) -> Result<usize, usize> {
        let mask = self.slots.len() - 1;
        let mut slot = self.hasher.hash_one(key) as usize & mask;
        loop {
            match self.slots[slot] {
                0 => return Err(slot),
                n if items[n - 1].0 == key => return Ok(slot),
                _ => slot = (slot + 1) & mask,
            }
        }
    }

    /// Add `key`, the member about to be pushed to `items`; false when it
    /// is there already.
    fn insert(&mut self, items: &[(String, Value)], key: &str) -> bool {
        if (items.len() + 1) * 2 > self.slots.len() {
            self.rebuild(items);
        }
        match self.find(items, key) {
            Ok(_) => false,
            Err(slot) => {
                self.slots[slot] = items.len() + 1;
                true
            }
        }
    }
}

/// One step of the path to a value.
enum Step {
    Key(String),
    Item(usize),
}

struct Reader<'a> {
    text: &'a [u8],
    position: usize,
    nodes: u64,
    limits: YamlLimits,
    /// The first non-finite number: the steps to it, innermost first (each
    /// container adds its own once the value is read, so that no path is
    /// built for the other values), and its text.
    non_finite: Option<(Vec<Step>, String)>,
}

/// Parse one JSON document.
pub fn load(text: &str, limits: YamlLimits) -> Result<Loaded, LoadError> {
    let mut reader = Reader {
        text: text.as_bytes(),
        position: 0,
        nodes: 0,
        limits,
        non_finite: None,
    };
    reader.skip_space();
    let value = reader.value(0)?;
    reader.skip_space();
    if reader.position != reader.text.len() {
        return Err(reader.error("Extra data"));
    }
    Ok(Loaded {
        value: Some(value),
        non_finite: reader
            .non_finite
            .map(|(steps, text)| (path_text(&steps), text)),
    })
}

/// The path of `steps` (innermost first): `a.b[2]`.
fn path_text(steps: &[Step]) -> String {
    let mut path = String::new();
    for step in steps.iter().rev() {
        match step {
            Step::Key(key) => {
                if !path.is_empty() {
                    path.push('.');
                }
                path.push_str(key);
            }
            Step::Item(i) => path.push_str(&format!("[{i}]")),
        }
    }
    path
}

impl Reader<'_> {
    fn line(&self) -> u64 {
        1 + self.text[..self.position.min(self.text.len())]
            .iter()
            .filter(|b| **b == b'\n')
            .count() as u64
    }

    /// Python's `JSONDecodeError` position: `line L column C (char P)`,
    /// where P counts characters (not bytes) and C is 1-based from the
    /// last line feed.
    fn error(&self, message: &str) -> LoadError {
        self.error_at(message, self.position)
    }

    /// [`Reader::error`] at `position`, where Python's scanner reports it.
    fn error_at(&self, message: &str, position: usize) -> LoadError {
        let before = &self.text[..position.min(self.text.len())];
        let chars = |bytes: &[u8]| bytes.iter().filter(|b| (**b & 0xC0) != 0x80).count();
        let line_start = before
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |i| i + 1);
        LoadError {
            code: Code::JsonSyntax,
            message: format!(
                "{message}: line {} column {} (char {})",
                self.line(),
                chars(&before[line_start..]) + 1,
                chars(before)
            ),
            line: Some(self.line()),
        }
    }

    fn skip_space(&mut self) {
        while self.position < self.text.len()
            && matches!(self.text[self.position], b' ' | b'\t' | b'\n' | b'\r')
        {
            self.position += 1;
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.get(self.position).copied()
    }

    fn value(&mut self, depth: u64) -> Result<Value, LoadError> {
        self.nodes += 1;
        if self.nodes > self.limits.nodes {
            return Err(LoadError {
                code: Code::LimitYamlNodes,
                message: format!("FHR metadata exceeds {} YAML nodes", self.limits.nodes),
                line: Some(self.line()),
            });
        }
        if depth >= self.limits.depth {
            return Err(LoadError {
                code: Code::LimitYamlDepth,
                message: "metadata is nested too deeply".into(),
                line: Some(self.line()),
            });
        }
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.array(depth),
            Some(b'"') => Ok(Value::String(self.string()?)),
            Some(b't') => self.literal("true", Value::Bool(true)),
            Some(b'f') => self.literal("false", Value::Bool(false)),
            Some(b'n') => self.literal("null", Value::Null),
            Some(b'N') => self.non_finite_literal("NaN"),
            Some(b'I') => self.non_finite_literal("Infinity"),
            Some(b'-') if self.text[self.position..].starts_with(b"-Infinity") => {
                self.non_finite_literal("-Infinity")
            }
            Some(b'-' | b'0'..=b'9') => self.number(),
            _ => Err(self.error("Expecting value")),
        }
    }

    fn literal(&mut self, word: &str, value: Value) -> Result<Value, LoadError> {
        if self.text[self.position..].starts_with(word.as_bytes()) {
            self.position += word.len();
            Ok(value)
        } else {
            Err(self.error("Expecting value"))
        }
    }

    fn non_finite_literal(&mut self, word: &str) -> Result<Value, LoadError> {
        let value = self.literal(word, Value::Null)?;
        if self.non_finite.is_none() {
            self.non_finite = Some((Vec::new(), word.to_owned()));
        }
        Ok(value)
    }

    fn number(&mut self) -> Result<Value, LoadError> {
        let start = self.position;
        let t = self.text;
        let mut i = self.position;
        if t.get(i) == Some(&b'-') {
            i += 1;
        }
        match t.get(i) {
            Some(b'0') => i += 1,
            Some(b'1'..=b'9') => {
                while t.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
            }
            _ => return Err(self.error("Expecting value")),
        }
        if t.get(i) == Some(&b'.') && t.get(i + 1).is_some_and(u8::is_ascii_digit) {
            i += 1;
            while t.get(i).is_some_and(u8::is_ascii_digit) {
                i += 1;
            }
        }
        if matches!(t.get(i), Some(b'e' | b'E')) {
            let mut j = i + 1;
            if matches!(t.get(j), Some(b'+' | b'-')) {
                j += 1;
            }
            if t.get(j).is_some_and(u8::is_ascii_digit) {
                while t.get(j).is_some_and(u8::is_ascii_digit) {
                    j += 1;
                }
                i = j;
            }
        }
        self.position = i;
        // The same scalar bound as JSON strings and YAML scalars, checked on
        // the token before any arbitrary-precision value is built from it.
        if (i - start) as u64 > self.limits.scalar_bytes {
            return Err(LoadError {
                code: Code::LimitScalarBytes,
                message: "a JSON number exceeds the scalar size limit".into(),
                line: Some(self.line()),
            });
        }
        let lexeme = std::str::from_utf8(&t[start..i]).expect("ASCII");
        let number = Number::parse_json(lexeme).map_err(|_| self.error("Expecting value"))?;
        if number.kind() == crate::value::NumberKind::Decimal
            && number.overflows_binary64()
            && self.non_finite.is_none()
        {
            self.non_finite = Some((Vec::new(), lexeme.to_owned()));
        }
        Ok(Value::Number(number))
    }

    fn string(&mut self) -> Result<String, LoadError> {
        let t = self.text;
        let start = self.position;
        self.position += 1; // opening quote
        let mut out: Vec<u8> = Vec::new();
        loop {
            let Some(&b) = t.get(self.position) else {
                return Err(self.error_at("Unterminated string starting at", start));
            };
            match b {
                b'"' => {
                    self.position += 1;
                    if out.len() as u64 > self.limits.scalar_bytes {
                        return Err(LoadError {
                            code: Code::LimitScalarBytes,
                            message: "a JSON string exceeds the scalar size limit".into(),
                            line: Some(self.line()),
                        });
                    }
                    return String::from_utf8(out).map_err(|_| self.error("Invalid UTF-8"));
                }
                b'\\' => {
                    let escape = t.get(self.position + 1).copied();
                    self.position += 2;
                    match escape {
                        Some(b'"') => out.push(b'"'),
                        Some(b'\\') => out.push(b'\\'),
                        Some(b'/') => out.push(b'/'),
                        Some(b'b') => out.push(8),
                        Some(b'f') => out.push(12),
                        Some(b'n') => out.push(b'\n'),
                        Some(b'r') => out.push(b'\r'),
                        Some(b't') => out.push(b'\t'),
                        Some(b'u') => {
                            let first = self.hex4()?;
                            let code = if (0xd800..0xdc00).contains(&first)
                                && t[self.position..].starts_with(b"\\u")
                            {
                                let save = self.position;
                                self.position += 2;
                                let second = self.hex4()?;
                                if (0xdc00..0xe000).contains(&second) {
                                    0x10000 + ((first - 0xd800) << 10) + (second - 0xdc00)
                                } else {
                                    self.position = save;
                                    first
                                }
                            } else {
                                first
                            };
                            // Python keeps lone surrogates; they cannot be valid
                            // UTF-8, so they are refused here (never valid metadata).
                            let c = char::from_u32(code)
                                .ok_or_else(|| self.error("Invalid \\uXXXX escape"))?;
                            let mut buffer = [0u8; 4];
                            out.extend_from_slice(c.encode_utf8(&mut buffer).as_bytes());
                        }
                        _ => return Err(self.error_at("Invalid \\escape", self.position - 2)),
                    }
                }
                0..=0x1f => return Err(self.error("Invalid control character at")),
                _ => {
                    out.push(b);
                    self.position += 1;
                }
            }
        }
    }

    /// Four hex digits after `\u` (Python reports a bad one at the `u`).
    fn hex4(&mut self) -> Result<u32, LoadError> {
        let bad = || self.error_at("Invalid \\uXXXX escape", self.position - 1);
        let digits = self
            .text
            .get(self.position..self.position + 4)
            .filter(|d| d.iter().all(u8::is_ascii_hexdigit))
            .ok_or_else(bad)?;
        let value = digits.iter().fold(0, |acc, d| {
            acc * 16 + (*d as char).to_digit(16).expect("hex digit")
        });
        self.position += 4;
        Ok(value)
    }

    fn array(&mut self, depth: u64) -> Result<Value, LoadError> {
        self.position += 1;
        let mut items = Vec::new();
        self.skip_space();
        if self.peek() == Some(b']') {
            self.position += 1;
            return Ok(Value::Array(items));
        }
        loop {
            self.skip_space();
            let found = self.non_finite.is_some();
            items.push(self.value(depth + 1)?);
            if let (false, Some((steps, _))) = (found, &mut self.non_finite) {
                steps.push(Step::Item(items.len() - 1));
            }
            self.skip_space();
            match self.peek() {
                Some(b',') => {
                    let comma = self.position;
                    self.position += 1;
                    self.skip_space();
                    if self.peek() == Some(b']') {
                        return Err(
                            self.error_at("Illegal trailing comma before end of array", comma)
                        );
                    }
                }
                Some(b']') => {
                    self.position += 1;
                    return Ok(Value::Array(items));
                }
                _ => return Err(self.error("Expecting ',' delimiter")),
            }
        }
    }

    fn object(&mut self, depth: u64) -> Result<Value, LoadError> {
        self.position += 1;
        let mut items: Vec<(String, Value)> = Vec::new();
        let mut index: Option<KeyIndex> = None;
        self.skip_space();
        if self.peek() == Some(b'}') {
            self.position += 1;
            return Ok(Value::Object(items));
        }
        loop {
            self.skip_space();
            if self.peek() != Some(b'"') {
                return Err(self.error("Expecting property name enclosed in double quotes"));
            }
            let key = self.string()?;
            self.skip_space();
            if self.peek() != Some(b':') {
                return Err(self.error("Expecting ':' delimiter"));
            }
            self.position += 1;
            self.skip_space();
            let found = self.non_finite.is_some();
            let value = self.value(depth + 1)?;
            if let (false, Some((steps, _))) = (found, &mut self.non_finite) {
                steps.push(Step::Key(key.clone()));
            }
            if items.len() == SCANNED_KEYS {
                index = Some(KeyIndex::new(&items));
            }
            let distinct = match &mut index {
                Some(index) => index.insert(&items, &key),
                None => items.iter().all(|(k, _)| *k != key),
            };
            if !distinct {
                return Err(LoadError {
                    code: Code::R8DuplicateKey,
                    message: format!("Duplicate JSON object key: {}", py_repr(&key)),
                    line: Some(self.line()),
                });
            }
            items.push((key, value));
            self.skip_space();
            match self.peek() {
                Some(b',') => {
                    let comma = self.position;
                    self.position += 1;
                    self.skip_space();
                    if self.peek() == Some(b'}') {
                        return Err(
                            self.error_at("Illegal trailing comma before end of object", comma)
                        );
                    }
                }
                Some(b'}') => {
                    self.position += 1;
                    return Ok(Value::Object(items));
                }
                _ => return Err(self.error("Expecting ',' delimiter")),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: YamlLimits = YamlLimits {
        nodes: 20_000,
        depth: 64,
        scalar_bytes: 1 << 20,
    };

    /// The messages of CPython 3.13's `json` module, position included
    /// (`column`, and `char` counted in characters).
    #[test]
    fn syntax_errors_carry_pythons_position() {
        for (text, message) in [
            ("{\"a\": }", "Expecting value: line 1 column 7 (char 6)"),
            (
                "{\n  \"é\": \"x\",\n  \"b\": tru}",
                "Expecting value: line 3 column 8 (char 21)",
            ),
            (
                "{\"a\": 1,}",
                "Illegal trailing comma before end of object: line 1 column 8 (char 7)",
            ),
            (
                "[1 ,  ]",
                "Illegal trailing comma before end of array: line 1 column 4 (char 3)",
            ),
            (
                "{\"a\": \"é\\q\"}",
                "Invalid \\escape: line 1 column 9 (char 8)",
            ),
            (
                "{\"a\": \"\\u12G4\"}",
                "Invalid \\uXXXX escape: line 1 column 9 (char 8)",
            ),
            (
                "{\"a\": \"\\u+123\"}",
                "Invalid \\uXXXX escape: line 1 column 9 (char 8)",
            ),
            (
                "\"abc",
                "Unterminated string starting at: line 1 column 1 (char 0)",
            ),
            ("{\"a\":1}x", "Extra data: line 1 column 8 (char 7)"),
        ] {
            assert_eq!(load(text, LIMITS).unwrap_err().message, message, "{text}");
        }
    }

    #[test]
    fn reads_exact_numbers_and_rejects_duplicates() {
        let loaded = load(
            r#"{"a": 18446744073709551617, "b": 1.10, "c": "\u00e9\ud83d\ude00"}"#,
            LIMITS,
        )
        .unwrap();
        let v = loaded.value.unwrap();
        assert!(
            matches!(v.get("a"), Some(Value::Number(n)) if n.canonical() == "18446744073709551617")
        );
        assert!(matches!(v.get("b"), Some(Value::Number(n)) if n.lexeme() == "1.10"));
        assert_eq!(v.get("c").and_then(Value::as_str), Some("é😀"));
        assert_eq!(
            load(r#"{"a": 1, "a": 2}"#, LIMITS).unwrap_err().code,
            Code::R8DuplicateKey
        );
        assert_eq!(
            load(r#"{"a": 1} x"#, LIMITS).unwrap_err().code,
            Code::JsonSyntax
        );
        let nan = load(r#"{"a": [1, NaN]}"#, LIMITS).unwrap();
        assert_eq!(nan.non_finite.unwrap().0, "a[1]");
        assert_eq!(
            load(r#"{"a": 1e400}"#, LIMITS)
                .unwrap()
                .non_finite
                .unwrap()
                .0,
            "a"
        );
    }

    /// Around the size where the scan gives way to the index, and through
    /// its growth: the second occurrence is reported, on its line, whatever
    /// the first one's position, and distinct keys all read, in order.
    #[test]
    fn duplicate_keys_are_found_at_every_size() {
        for n in (1..70).chain([127, 128, 129, 1000]) {
            let member = |i: usize| format!("\"k{i}\":\n{i}");
            let members: Vec<String> = (0..n).map(member).collect();
            let text = format!("{{{}}}", members.join(","));
            let Some(Value::Object(read)) = load(&text, LIMITS).unwrap().value else {
                panic!("{n} keys: not an object");
            };
            let keys: Vec<String> = read.into_iter().map(|(k, _)| k).collect();
            assert_eq!(keys, (0..n).map(|i| format!("k{i}")).collect::<Vec<_>>());
            for first in [0, n / 2, n - 1] {
                // Two members after the duplicate; the last repeats another.
                let text = format!(
                    "{{{},\"k{first}\": [\n\n1],\"z\":1,\"k0\":1}}",
                    members.join(",")
                );
                let e = load(&text, LIMITS).unwrap_err();
                assert_eq!(e.code, Code::R8DuplicateKey);
                assert_eq!(e.message, format!("Duplicate JSON object key: 'k{first}'"));
                assert_eq!(e.line, Some(n as u64 + 3), "{n} keys, first {first}");
            }
        }
    }

    /// The path of the first non-finite number, whatever holds it.
    #[test]
    fn a_non_finite_number_is_named_by_its_path() {
        for (text, path) in [
            ("NaN", ""),
            ("[1, [2, -Infinity]]", "[1][1]"),
            (r#"{"a": {"b": [{}, {"c": 1e999}]}, "d": NaN}"#, "a.b[1].c"),
            (r#"{"a": [1, {"b": 2}], "c": Infinity}"#, "c"),
            (r#"{"": {"a": NaN}}"#, "a"),
            (r#"{"a": {"": NaN}}"#, "a."),
            (r#"[{"a": NaN}]"#, "[0].a"),
        ] {
            let loaded = load(text, LIMITS).unwrap();
            assert_eq!(loaded.non_finite.unwrap().0, path, "{text}");
        }
    }

    /// A JSON number token is held to the scalar bound exactly as a YAML
    /// plain scalar of the same text is (review 6088963147, finding 2).
    #[test]
    fn number_tokens_obey_the_scalar_bound_like_yaml() {
        let limits = YamlLimits {
            scalar_bytes: 100,
            ..LIMITS
        };
        for (digits, ok) in [(100usize, true), (101, false)] {
            let n = "7".repeat(digits);
            let json = load(&format!(r#"{{"a": {n}}}"#), limits);
            let yaml = crate::yaml::load(&format!("a: {n}\n"), limits);
            assert_eq!(json.is_ok(), ok, "JSON {digits} digits");
            assert_eq!(yaml.is_ok(), ok, "YAML {digits} digits");
            if !ok {
                assert_eq!(json.unwrap_err().code, Code::LimitScalarBytes);
                assert_eq!(yaml.unwrap_err().code, Code::LimitScalarBytes);
            }
        }
        let decimal = format!("-1.{}e5", "2".repeat(97));
        assert_eq!(decimal.len(), 102);
        assert_eq!(
            load(&format!(r#"{{"a": {decimal}}}"#), limits)
                .unwrap_err()
                .code,
            Code::LimitScalarBytes
        );
    }
}
