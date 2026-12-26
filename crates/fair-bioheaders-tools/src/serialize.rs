// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Metadata serializers (Tools#214, W2): the exact bytes the Python
//! reference writes.
//!
//! The reference serializes YAML with PyYAML's pure-Python `SafeDumper`
//! (`yaml.dump(..., sort_keys=False, allow_unicode=True)`) through two
//! subclasses in `bioheaders/__init__.py`:
//!
//! * `_Dumper` quotes every string that YAML 1.1 or YAML 1.2 would read as
//!   another type (FORMAT.md R12), and double-quotes strings holding a
//!   YAML-only line break (U+0085, U+2028, U+2029), which FASTA/GFA line
//!   splitting does not see;
//! * `_FastaDumper` also double-quotes strings holding a FASTA record marker
//!   (`>` or `@`), and `output_fasta` then writes every marker as the YAML
//!   escape `\x3E`/`\x40` (FORMAT.md R11).
//!
//! [`Emitter`] is a port of PyYAML 6.0.4's `Emitter` restricted to what those
//! dumpers produce from a metadata tree: block mappings and sequences
//! (indentless inside mappings), `[]`/`{}` for empty collections, and plain,
//! single-quoted and double-quoted scalars with PyYAML's width-80 folding,
//! simple-key rule (scalar length plus the 5-character `!!str` tag it
//! prepares but never writes, under 128) and `allow_unicode` escaping.
//! Columns count Unicode scalar values, as Python's `len` does.
//!
//! Numbers are written as the reference holds them: integers as Python
//! `int` text (exact, any size), decimals as Python `float` (binary64,
//! correctly rounded from the exact value) with PyYAML's `repr(...).lower()`
//! plus `.0` before a bare exponent. That rounding is the reference's
//! behaviour, not a loss this crate introduces; the exact value stays in
//! [`Value`].
//!
//! # Where the engine and the reference differ
//!
//! The writers match the reference byte for byte for every value both read.
//! The values only one side reads are:
//!
//! * integers of more than 4,300 digits: the reference refuses them on
//!   reading (Python's default `int` conversion limit, "Exceeds the limit
//!   (4300 digits) for integer string conversion"); the engine reader admits
//!   them and the writers write them exactly;
//! * lone surrogates (`"\ud800"` in JSON, `"\uD800"` in YAML): the reference
//!   reads them and writes YAML `"\uD800"`; the engine reader refuses them
//!   (JSON "Invalid \uXXXX escape", YAML "found invalid Unicode character
//!   escape code"), since a Rust string cannot hold one, so the writers
//!   never see one;
//! * collections nested deeper than [`MAX_DEPTH`]: refused here
//!   ([`SerializeError::TooDeep`]); the reference stops with `RecursionError`
//!   near depth 330, and the engine reader's default depth limit is 64.

use crate::framing::Kind;
use crate::value::{NumberKind, Value};
use std::fmt;
use std::sync::OnceLock;

/// Why a value could not be serialized as the reference would.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SerializeError {
    /// A number is NaN or infinite, or rounds to infinity as a binary64
    /// (FORMAT.md R13). `path` is the dotted path, as the reference prints it.
    NonFinite {
        /// Dotted path (`vitalStats.N50`, `x[2]`).
        path: String,
    },
    /// Collections nest deeper than [`MAX_DEPTH`]. The engine reader's
    /// default depth limit (64) keeps read values far below it; the limit
    /// bounds the serializers' recursion for values built otherwise or read
    /// with a raised limit. (The reference fails with Python's
    /// `RecursionError` near depth 330.)
    TooDeep {
        /// Dotted path of the first node past the limit.
        path: String,
    },
}

/// The deepest collection nesting the serializers write (the root is depth
/// 0). Deeper values are refused with [`SerializeError::TooDeep`] before
/// anything is written, so the recursive emitter's stack use stays bounded.
pub const MAX_DEPTH: usize = 1000;

impl fmt::Display for SerializeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SerializeError::NonFinite { path } => {
                write!(f, "{path} is not a finite number (FORMAT.md R13)")
            }
            SerializeError::TooDeep { path } => write!(
                f,
                "{path} nests deeper than {MAX_DEPTH} collections, which is not written"
            ),
        }
    }
}

impl std::error::Error for SerializeError {}

/// Python `repr(float)`: the shortest text that round-trips, in positional
/// notation when the decimal exponent is in `-4 < e <= 16`, else
/// `d[.ddd]e±XX`.
pub fn py_float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".to_owned();
    }
    if value.is_infinite() {
        return if value < 0.0 { "-inf" } else { "inf" }.to_owned();
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    if value == 0.0 {
        return format!("{sign}0.0");
    }
    let scientific = shortest_nearest(value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("`{:e}` always writes an exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exponent: i64 = exponent.parse().expect("`{:e}` exponent is an integer");
    let point = exponent + 1; // Digits before the decimal point.
    let length = digits.len() as i64;
    if point <= -4 || point > 16 {
        let mut text = String::from(sign);
        text.push_str(&digits[..1]);
        if digits.len() > 1 {
            text.push('.');
            text.push_str(&digits[1..]);
        }
        let shown = point - 1;
        text.push('e');
        text.push(if shown < 0 { '-' } else { '+' });
        text.push_str(&format!("{:02}", shown.abs()));
        return text;
    }
    if point <= 0 {
        format!("{sign}0.{}{digits}", "0".repeat((-point) as usize))
    } else if point >= length {
        format!("{sign}{digits}{}.0", "0".repeat((point - length) as usize))
    } else {
        let split = point as usize;
        format!("{sign}{}.{}", &digits[..split], &digits[split..])
    }
}

/// Python's `repr` digits (David Gay's `dtoa` mode 0): the fewest
/// significant digits that round-trip and, among equally short round-trip
/// texts, the correctly rounded one, ties to even. Rust's `{:e}` gives the
/// fewest digits but rounds an exact tie up (`863349599694349.27` is
/// `…349.3` there and `…349.2` in Python), so the correctly rounded string
/// of that length is used whenever it round-trips. It fails to round-trip
/// only next to a power of two, where the shorter lower half-interval can
/// exclude it; `{:e}` is then kept. Checked against CPython 3.13 `repr` on
/// 2.9 million values (random bit patterns, 15-30-digit lexemes, exact ties
/// next to binade boundaries, powers of two and their neighbours); the
/// serializer manifest carries about 2,400 such lexemes. A negative value
/// is accepted and keeps its sign. Besides the writers,
/// [`crate::value::Number::differs_in_python`] uses it to decide whether a
/// decimal is Python's `repr` (Tools#348).
pub(crate) fn shortest_nearest(value: f64) -> String {
    let shortest = format!("{value:e}");
    let digits = shortest.split_once('e').map_or(0, |(mantissa, _)| {
        mantissa.chars().filter(char::is_ascii_digit).count()
    });
    let nearest = format!("{value:.*e}", digits.saturating_sub(1));
    if nearest.parse::<f64>() == Ok(value) {
        nearest
    } else {
        shortest
    }
}

/// The binary64 the reference holds for a decimal number, or `None` when it
/// rounds to infinity. Negative zero keeps its sign, as `float("-0.0")` does.
fn decimal_as_f64(number: &crate::value::Number) -> Option<f64> {
    if number.overflows_binary64() {
        return None;
    }
    Some(number.to_f64())
}

/// The Python text of a number as the reference holds it: `str(int)` or
/// `repr(float)`.
fn python_number(number: &crate::value::Number, path: &str) -> Result<PyNumber, SerializeError> {
    match number.kind() {
        NumberKind::Int => {
            // Python's default 4300-digit `int` conversion limit is a reader
            // limit there; the engine reader admits such integers (W0), so the
            // writer writes them exactly (from the kept digits: no binary
            // round trip, Tools#307).
            Ok(PyNumber::Int(number.int_text()))
        }
        NumberKind::Decimal => match decimal_as_f64(number) {
            Some(value) => Ok(PyNumber::Float(value)),
            None => Err(SerializeError::NonFinite {
                path: path.to_owned(),
            }),
        },
    }
}

enum PyNumber {
    Int(String),
    Float(f64),
}

/// Number text shared by the emitters and export loss accounting.
#[derive(Clone, Copy)]
pub(crate) enum NumberFormat {
    Json,
    Yaml,
}

pub(crate) fn number_text(
    number: &crate::value::Number,
    format: NumberFormat,
) -> Result<String, SerializeError> {
    match python_number(number, "")? {
        PyNumber::Int(text) => Ok(text),
        PyNumber::Float(value) => {
            let mut text = py_float_repr(value);
            if matches!(format, NumberFormat::Yaml) {
                // PyYAML SafeRepresenter.represent_float.
                text = text.to_lowercase();
                if !text.contains('.') && text.contains('e') {
                    text = text.replacen('e', ".0e", 1);
                }
            }
            Ok(text)
        }
    }
}

fn child(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

/// Check every number first, so a failure names the first bad path in
/// document order, as the reference's `check_finite` does, and bound the
/// nesting depth ([`MAX_DEPTH`]) before the recursive emitter runs.
fn check_numbers(value: &Value, path: &str) -> Result<(), SerializeError> {
    check_numbers_at(value, path, 0)
}

fn check_numbers_at(value: &Value, path: &str, depth: usize) -> Result<(), SerializeError> {
    if depth > MAX_DEPTH {
        return Err(SerializeError::TooDeep {
            path: path.to_owned(),
        });
    }
    match value {
        Value::Number(n) => python_number(n, path).map(|_| ()),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                check_numbers_at(item, &format!("{path}[{index}]"), depth + 1)?;
            }
            Ok(())
        }
        Value::Object(items) => {
            for (key, item) in items {
                check_numbers_at(item, &child(path, key), depth + 1)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

// ---------------------------------------------------------------------------
// YAML: PyYAML 6.0.4 `Resolver` and the `_Dumper` override.

struct Resolvers {
    bool11: regress::Regex,
    float11: regress::Regex,
    int11: regress::Regex,
    null11: regress::Regex,
    timestamp11: regress::Regex,
    null12: regress::Regex,
    bool12: regress::Regex,
    int12: regress::Regex,
    float12: regress::Regex,
}

fn resolvers() -> &'static Resolvers {
    static R: OnceLock<Resolvers> = OnceLock::new();
    R.get_or_init(|| {
        let r = |p: &str| regress::Regex::new(&format!("^(?:{p})$")).expect("static pattern");
        Resolvers {
            // PyYAML 6.0.4 resolver.py, verbatim (re.X whitespace removed).
            bool11: r("yes|Yes|YES|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF"),
            float11: r(concat!(
                "[-+]?(?:[0-9][0-9_]*)\\.[0-9_]*(?:[eE][-+][0-9]+)?",
                "|\\.[0-9][0-9_]*(?:[eE][-+][0-9]+)?",
                "|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\\.[0-9_]*",
                "|[-+]?\\.(?:inf|Inf|INF)",
                "|\\.(?:nan|NaN|NAN)"
            )),
            int11: r(concat!(
                "[-+]?0b[0-1_]+",
                "|[-+]?0[0-7_]+",
                "|[-+]?(?:0|[1-9][0-9_]*)",
                "|[-+]?0x[0-9a-fA-F_]+",
                "|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+"
            )),
            null11: r("~|null|Null|NULL|"),
            timestamp11: r(concat!(
                "[0-9][0-9][0-9][0-9]-[0-9][0-9]-[0-9][0-9]",
                "|[0-9][0-9][0-9][0-9]-[0-9][0-9]?-[0-9][0-9]?",
                "(?:[Tt]|[ \\t]+)[0-9][0-9]?:[0-9][0-9]:[0-9][0-9]",
                "(?:\\.[0-9]*)?(?:[ \\t]*(?:Z|[-+][0-9][0-9]?(?::[0-9][0-9])?))?"
            )),
            // bioheaders `_YAML12_TYPES` (fullmatch).
            null12: r("~|null|Null|NULL|"),
            bool12: r("true|True|TRUE|false|False|FALSE"),
            int12: r("[-+]?[0-9]+|0o[0-7]+|0x[0-9a-fA-F]+"),
            float12: r(concat!(
                "[-+]?(?:\\.[0-9]+|[0-9]+(?:\\.[0-9]*)?)(?:[eE][-+]?[0-9]+)?",
                "|[-+]?\\.(?:inf|Inf|INF)|\\.(?:nan|NaN|NAN)"
            )),
        }
    })
}

/// Python `re.match` with a pattern ending in `$`: `$` also matches before
/// a final line feed.
fn py_match(re: &regress::Regex, value: &str) -> bool {
    re.find(value).is_some()
        || value
            .strip_suffix('\n')
            .is_some_and(|v| re.find(v).is_some())
}

/// Whether PyYAML's YAML 1.1 resolver reads the plain scalar as a string
/// (first-character dispatch, every registered resolver).
fn yaml11_is_str(value: &str) -> bool {
    let r = resolvers();
    let first = value.chars().next();
    let in_set = |set: &str| first.is_some_and(|c| set.contains(c));
    if in_set("yYnNtTfFoO") && py_match(&r.bool11, value) {
        return false;
    }
    if in_set("-+0123456789.") && py_match(&r.float11, value) {
        return false;
    }
    if in_set("-+0123456789") && py_match(&r.int11, value) {
        return false;
    }
    if first == Some('<') && matches!(value, "<<" | "<<\n") {
        return false;
    }
    if (first.is_none() || in_set("~nN")) && py_match(&r.null11, value) {
        return false;
    }
    if in_set("0123456789") && py_match(&r.timestamp11, value) {
        return false;
    }
    if first == Some('=') && matches!(value, "=" | "=\n") {
        return false;
    }
    if in_set("!&*") && matches!(value, "!" | "&" | "*" | "!\n" | "&\n" | "*\n") {
        return false;
    }
    true
}

fn yaml12_is_str(value: &str) -> bool {
    let r = resolvers();
    ![&r.null12, &r.bool12, &r.int12, &r.float12]
        .iter()
        .any(|re| re.find(value).is_some())
}

/// `_Dumper.resolve(ScalarNode, value, (True, False)) == str`: whether a
/// string may be written plain (R12).
fn plain_reads_as_str(value: &str) -> bool {
    yaml11_is_str(value) && !matches!(value, "y" | "Y" | "n" | "N") && yaml12_is_str(value)
}

const BEST_INDENT: usize = 2;
const BEST_WIDTH: usize = 80;

fn is_break(c: char) -> bool {
    matches!(c, '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

fn is_space_or_break_or_nul(c: char) -> bool {
    matches!(
        c,
        '\0' | ' ' | '\t' | '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}'
    )
}

#[derive(Clone, Copy)]
struct Analysis {
    empty: bool,
    multiline: bool,
    allow_flow_plain: bool,
    allow_block_plain: bool,
    allow_single_quoted: bool,
}

/// PyYAML `Emitter.analyze_scalar` with `allow_unicode=True`.
fn analyze(scalar: &[char]) -> Analysis {
    if scalar.is_empty() {
        return Analysis {
            empty: true,
            multiline: false,
            allow_flow_plain: false,
            allow_block_plain: true,
            allow_single_quoted: true,
        };
    }
    let mut block_indicators = false;
    let mut flow_indicators = false;
    let mut line_breaks = false;
    let mut special_characters = false;
    let mut leading_space = false;
    let mut leading_break = false;
    let mut trailing_space = false;
    let mut trailing_break = false;
    let mut break_space = false;
    let mut space_break = false;
    let starts = |p: &str| {
        let p: Vec<char> = p.chars().collect();
        scalar.starts_with(&p)
    };
    if starts("---") || starts("...") {
        block_indicators = true;
        flow_indicators = true;
    }
    let mut preceded_by_whitespace = true;
    let mut followed_by_whitespace = scalar.len() == 1 || is_space_or_break_or_nul(scalar[1]);
    let mut previous_space = false;
    let mut previous_break = false;
    let n = scalar.len();
    for index in 0..n {
        let ch = scalar[index];
        if index == 0 {
            if "#,[]{}&*!|>'\"%@`".contains(ch) {
                flow_indicators = true;
                block_indicators = true;
            }
            if "?:".contains(ch) {
                flow_indicators = true;
                if followed_by_whitespace {
                    block_indicators = true;
                }
            }
            if ch == '-' && followed_by_whitespace {
                flow_indicators = true;
                block_indicators = true;
            }
        } else {
            if ",?[]{}".contains(ch) {
                flow_indicators = true;
            }
            if ch == ':' {
                flow_indicators = true;
                if followed_by_whitespace {
                    block_indicators = true;
                }
            }
            if ch == '#' && preceded_by_whitespace {
                flow_indicators = true;
                block_indicators = true;
            }
        }
        if is_break(ch) {
            line_breaks = true;
        }
        if !(ch == '\n' || ('\x20'..='\x7E').contains(&ch)) {
            let unicode = (ch == '\u{85}'
                || ('\u{A0}'..='\u{D7FF}').contains(&ch)
                || ('\u{E000}'..='\u{FFFD}').contains(&ch)
                || ('\u{10000}'..'\u{10FFFF}').contains(&ch))
                && ch != '\u{FEFF}';
            if !unicode {
                special_characters = true;
            }
        }
        if ch == ' ' {
            if index == 0 {
                leading_space = true;
            }
            if index == n - 1 {
                trailing_space = true;
            }
            if previous_break {
                break_space = true;
            }
            previous_space = true;
            previous_break = false;
        } else if is_break(ch) {
            if index == 0 {
                leading_break = true;
            }
            if index == n - 1 {
                trailing_break = true;
            }
            if previous_space {
                space_break = true;
            }
            previous_space = false;
            previous_break = true;
        } else {
            previous_space = false;
            previous_break = false;
        }
        preceded_by_whitespace = is_space_or_break_or_nul(ch);
        followed_by_whitespace = index + 2 >= n || is_space_or_break_or_nul(scalar[index + 2]);
    }
    let mut allow_flow_plain = true;
    let mut allow_block_plain = true;
    let mut allow_single_quoted = true;
    if leading_space || leading_break || trailing_space || trailing_break {
        allow_flow_plain = false;
        allow_block_plain = false;
    }
    if break_space {
        allow_flow_plain = false;
        allow_block_plain = false;
        allow_single_quoted = false;
    }
    if space_break || special_characters {
        allow_flow_plain = false;
        allow_block_plain = false;
        allow_single_quoted = false;
    }
    if line_breaks {
        allow_flow_plain = false;
        allow_block_plain = false;
    }
    if flow_indicators {
        allow_flow_plain = false;
    }
    if block_indicators {
        allow_block_plain = false;
    }
    Analysis {
        empty: false,
        multiline: line_breaks,
        allow_flow_plain,
        allow_block_plain,
        allow_single_quoted,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Style {
    Plain,
    Single,
    Double,
}

/// One scalar event: its text, whether it may be written plain
/// (`implicit[0]`), and whether the representer forced double quotes.
struct Scalar {
    text: Vec<char>,
    implicit_plain: bool,
    double: bool,
}

/// A port of the PyYAML 6.0.4 emitter state for block-style documents.
struct Emitter {
    out: String,
    column: usize,
    whitespace: bool,
    indention: bool,
    indent: Option<usize>,
    indents: Vec<Option<usize>>,
    flow_level: usize,
    mapping_context: bool,
    simple_key_context: bool,
    fasta: bool,
    /// Where to stop (see [`Bound`]); `None` writes everything.
    bound: Option<Bound>,
    /// The line feeds written, and in FASTA the `>`/`@` written (each
    /// grows by three bytes when escaped).
    newlines: usize,
    escaped: usize,
    /// Whether the bound was passed: nothing more is written.
    full: bool,
    /// Whether output is only counted ([`Emitter::counted`] bytes), not kept.
    count_only: bool,
    counted: usize,
}

/// A limit on the framed header: writing stops once what was written,
/// framed, is certainly past `bytes` or holds more than `lines` lines. What
/// was written is then the start of the whole header, so a reader finds the
/// same limit error in it that it would in the whole header.
#[derive(Clone, Copy)]
struct Bound {
    bytes: usize,
    lines: usize,
    /// The line prefix's length (`;~`, `#~`).
    prefix: usize,
}

impl Emitter {
    fn new(fasta: bool, bound: Option<Bound>) -> Emitter {
        Emitter {
            bound,
            newlines: 0,
            escaped: 0,
            full: false,
            count_only: false,
            counted: 0,
            out: String::new(),
            column: 0,
            whitespace: true,
            indention: true,
            indent: None,
            indents: Vec::new(),
            flow_level: 0,
            mapping_context: false,
            simple_key_context: false,
            fasta,
        }
    }

    fn increase_indent(&mut self, flow: bool, indentless: bool) {
        self.indents.push(self.indent);
        match self.indent {
            None => self.indent = Some(if flow { BEST_INDENT } else { 0 }),
            Some(i) if !indentless => self.indent = Some(i + BEST_INDENT),
            Some(_) => {}
        }
    }

    fn pop_indent(&mut self) {
        self.indent = self.indents.pop().expect("balanced indents");
    }

    fn write(&mut self, data: &str) {
        self.column += data.chars().count();
        if self.bound.is_none() {
            self.out.push_str(data);
            return;
        }
        self.put(data.chars());
    }

    fn write_chars(&mut self, data: &[char]) {
        self.column += data.len();
        self.put(data.iter().copied());
    }

    /// Append `data` unless the bound was passed (only count it when
    /// counting), and check the bound.
    fn put(&mut self, data: impl Iterator<Item = char>) {
        if self.full {
            return;
        }
        let Some(bound) = self.bound else {
            self.out.extend(data);
            return;
        };
        for c in data {
            if self.count_only {
                self.counted += c.len_utf8();
            } else {
                self.out.push(c);
            }
            match c {
                '\n' => self.newlines += 1,
                '>' | '@' if self.fasta => self.escaped += 1,
                _ => {}
            }
        }
        // At least what this much YAML frames to: each `>`/`@` escaped to
        // four bytes and each line behind the prefix.
        let framed = (self.out.len() + self.counted)
            .saturating_add(self.escaped.saturating_mul(3))
            .saturating_add(self.newlines.saturating_mul(bound.prefix));
        if framed > bound.bytes || self.newlines > bound.lines {
            self.full = true;
        }
    }

    fn write_indicator(
        &mut self,
        indicator: &str,
        need_whitespace: bool,
        whitespace: bool,
        indention: bool,
    ) {
        if self.whitespace || !need_whitespace {
            self.write(indicator);
        } else {
            self.write(" ");
            self.write(indicator);
        }
        self.whitespace = whitespace;
        self.indention = self.indention && indention;
    }

    fn write_indent(&mut self) {
        let indent = self.indent.unwrap_or(0);
        if !self.indention || self.column > indent || (self.column == indent && !self.whitespace) {
            self.write_line_break(None);
        }
        if self.column < indent {
            self.whitespace = true;
            self.put(std::iter::repeat_n(' ', indent - self.column));
            self.column = indent;
        }
    }

    fn write_line_break(&mut self, data: Option<char>) {
        self.whitespace = true;
        self.indention = true;
        self.column = 0;
        self.put(std::iter::once(data.unwrap_or('\n')));
    }

    /// `expect_node` for one value.
    fn node(&mut self, value: &Value, mapping: bool, simple_key: bool) {
        if self.full {
            return;
        }
        self.mapping_context = mapping;
        self.simple_key_context = simple_key;
        match value {
            Value::Array(items) if items.is_empty() => self.empty_flow("[", "]"),
            Value::Object(items) if items.is_empty() => self.empty_flow("{", "}"),
            Value::Array(items) => {
                let indentless = self.mapping_context && !self.indention;
                self.increase_indent(false, indentless);
                for item in items {
                    if self.full {
                        break;
                    }
                    self.write_indent();
                    self.write_indicator("-", true, false, true);
                    self.node(item, false, false);
                }
                self.pop_indent();
            }
            Value::Object(items) => {
                self.increase_indent(false, false);
                for (key, item) in items {
                    if self.full {
                        break;
                    }
                    self.write_indent();
                    let key = self.string_scalar(key);
                    let analysis = analyze(&key.text);
                    // check_simple_key: the prepared `!!str` tag counts.
                    let simple = key.text.len() + 5 < 128 && !analysis.empty && !analysis.multiline;
                    if simple {
                        self.scalar(&key, analysis, true, true);
                        self.write_indicator(":", false, false, false);
                        self.node(item, true, false);
                    } else {
                        self.write_indicator("?", true, false, true);
                        self.scalar(&key, analysis, true, false);
                        self.write_indent();
                        self.write_indicator(":", true, false, true);
                        self.node(item, true, false);
                    }
                }
                self.pop_indent();
            }
            other => {
                let scalar = self.value_scalar(other);
                let analysis = analyze(&scalar.text);
                self.scalar(&scalar, analysis, mapping, simple_key);
            }
        }
    }

    fn empty_flow(&mut self, open: &str, close: &str) {
        self.write_indicator(open, true, true, false);
        self.flow_level += 1;
        self.increase_indent(true, false);
        self.pop_indent();
        self.flow_level -= 1;
        self.write_indicator(close, false, false, false);
    }

    fn string_scalar(&self, text: &str) -> Scalar {
        let mut double = text.contains(['\u{85}', '\u{2028}', '\u{2029}']);
        if self.fasta && text.contains(['>', '@']) {
            double = true;
        }
        Scalar {
            text: text.chars().collect(),
            implicit_plain: plain_reads_as_str(text),
            double,
        }
    }

    fn value_scalar(&self, value: &Value) -> Scalar {
        let text = match value {
            Value::Null => "null".to_owned(),
            Value::Bool(true) => "true".to_owned(),
            Value::Bool(false) => "false".to_owned(),
            Value::String(s) => return self.string_scalar(s),
            Value::Number(n) => number_text(n, NumberFormat::Yaml).expect("numbers checked first"),
            Value::Array(_) | Value::Object(_) => unreachable!("collections are nodes"),
        };
        Scalar {
            text: text.chars().collect(),
            // Non-string scalars resolve to their own tag, so they are
            // implicit and written plain.
            implicit_plain: true,
            double: false,
        }
    }

    fn choose_style(&self, scalar: &Scalar, analysis: Analysis) -> Style {
        if scalar.double {
            return Style::Double;
        }
        if scalar.implicit_plain
            && !(self.simple_key_context && (analysis.empty || analysis.multiline))
            && ((self.flow_level > 0 && analysis.allow_flow_plain)
                || (self.flow_level == 0 && analysis.allow_block_plain))
        {
            return Style::Plain;
        }
        if analysis.allow_single_quoted && !(self.simple_key_context && analysis.multiline) {
            return Style::Single;
        }
        Style::Double
    }

    /// `process_tag` (never writes a tag here) then `expect_scalar`.
    fn scalar(&mut self, scalar: &Scalar, analysis: Analysis, mapping: bool, simple_key: bool) {
        self.mapping_context = mapping;
        self.simple_key_context = simple_key;
        let style = self.choose_style(scalar, analysis);
        self.increase_indent(true, false);
        let split = !self.simple_key_context;
        match style {
            Style::Double => self.write_double_quoted(&scalar.text, split),
            Style::Single => self.write_single_quoted(&scalar.text, split),
            Style::Plain => self.write_plain(&scalar.text, split),
        }
        self.pop_indent();
    }

    fn write_plain(&mut self, text: &[char], split: bool) {
        if text.is_empty() {
            return;
        }
        if !self.whitespace {
            self.write(" ");
        }
        self.whitespace = false;
        self.indention = false;
        let mut spaces = false;
        let mut breaks = false;
        let (mut start, mut end) = (0usize, 0usize);
        while end <= text.len() {
            let ch = text.get(end).copied();
            if spaces {
                if ch != Some(' ') {
                    if start + 1 == end && self.column > BEST_WIDTH && split {
                        self.write_indent();
                        self.whitespace = false;
                        self.indention = false;
                    } else {
                        self.write_chars(&text[start..end]);
                    }
                    start = end;
                }
            } else if breaks {
                if !ch.is_some_and(is_break) {
                    if text[start] == '\n' {
                        self.write_line_break(None);
                    }
                    for &br in &text[start..end] {
                        self.write_line_break(Some(br));
                    }
                    self.write_indent();
                    self.whitespace = false;
                    self.indention = false;
                    start = end;
                }
            } else if ch.is_none_or(|c| c == ' ' || is_break(c)) {
                self.write_chars(&text[start..end]);
                start = end;
            }
            if let Some(c) = ch {
                spaces = c == ' ';
                breaks = is_break(c);
            }
            end += 1;
        }
    }

    fn write_single_quoted(&mut self, text: &[char], split: bool) {
        self.write_indicator("'", true, false, false);
        let mut spaces = false;
        let mut breaks = false;
        let (mut start, mut end) = (0usize, 0usize);
        while end <= text.len() {
            let ch = text.get(end).copied();
            if spaces {
                if ch != Some(' ') {
                    if start + 1 == end
                        && self.column > BEST_WIDTH
                        && split
                        && start != 0
                        && end != text.len()
                    {
                        self.write_indent();
                    } else {
                        self.write_chars(&text[start..end]);
                    }
                    start = end;
                }
            } else if breaks {
                if !ch.is_some_and(is_break) {
                    if text[start] == '\n' {
                        self.write_line_break(None);
                    }
                    for &br in &text[start..end] {
                        self.write_line_break(Some(br));
                    }
                    self.write_indent();
                    start = end;
                }
            } else if ch.is_none_or(|c| c == ' ' || is_break(c) || c == '\'') && start < end {
                self.write_chars(&text[start..end]);
                start = end;
            }
            if ch == Some('\'') {
                self.write("''");
                start = end + 1;
            }
            if let Some(c) = ch {
                spaces = c == ' ';
                breaks = is_break(c);
            }
            end += 1;
        }
        self.write_indicator("'", false, false, false);
    }

    fn write_double_quoted(&mut self, text: &[char], split: bool) {
        self.write_indicator("\"", true, false, false);
        let (mut start, mut end) = (0usize, 0usize);
        while end <= text.len() {
            let ch = text.get(end).copied();
            let escape = match ch {
                None => true,
                Some(c) => {
                    matches!(
                        c,
                        '"' | '\\' | '\u{85}' | '\u{2028}' | '\u{2029}' | '\u{FEFF}'
                    ) || !(('\x20'..='\x7E').contains(&c)
                        || ('\u{A0}'..='\u{D7FF}').contains(&c)
                        || ('\u{E000}'..='\u{FFFD}').contains(&c))
                }
            };
            if escape {
                if start < end {
                    self.write_chars(&text[start..end]);
                    start = end;
                }
                if let Some(c) = ch {
                    let data = match c {
                        '\0' => "\\0".to_owned(),
                        '\x07' => "\\a".to_owned(),
                        '\x08' => "\\b".to_owned(),
                        '\x09' => "\\t".to_owned(),
                        '\x0A' => "\\n".to_owned(),
                        '\x0B' => "\\v".to_owned(),
                        '\x0C' => "\\f".to_owned(),
                        '\x0D' => "\\r".to_owned(),
                        '\x1B' => "\\e".to_owned(),
                        '"' => "\\\"".to_owned(),
                        '\\' => "\\\\".to_owned(),
                        '\u{85}' => "\\N".to_owned(),
                        '\u{A0}' => "\\_".to_owned(),
                        '\u{2028}' => "\\L".to_owned(),
                        '\u{2029}' => "\\P".to_owned(),
                        c if (c as u32) <= 0xFF => format!("\\x{:02X}", c as u32),
                        c if (c as u32) <= 0xFFFF => format!("\\u{:04X}", c as u32),
                        c => format!("\\U{:08X}", c as u32),
                    };
                    self.write(&data);
                    start = end + 1;
                }
            }
            if 0 < end
                && end + 1 < text.len()
                && (ch == Some(' ') || start >= end)
                // `end - start` is -1 right after an escape (start = end + 1).
                && self.column as isize + (end as isize - start as isize) > BEST_WIDTH as isize
                && split
            {
                let mut data: String = if start < end {
                    text[start..end].iter().collect()
                } else {
                    String::new()
                };
                data.push('\\');
                if start < end {
                    start = end;
                }
                self.write(&data);
                self.write_indent();
                self.whitespace = false;
                self.indention = false;
                if text[start] == ' ' {
                    self.write("\\");
                }
            }
            end += 1;
        }
        self.write_indicator("\"", false, false, false);
    }
}

fn emit(value: &Value, fasta: bool, bound: Option<Bound>) -> Result<String, SerializeError> {
    check_numbers(value, "")?;
    let mut emitter = Emitter::new(fasta, bound);
    // An implicit document: no `---`, no `...` (the root is a collection or
    // a non-plain-root scalar here).
    emitter.node(value, false, false);
    // expect_document_end: write_indent at indent 0.
    emitter.indent = None;
    emitter.write_indent();
    Ok(emitter.out)
}

/// `fhr.output_yaml`: `yaml.dump(metadata, Dumper=_Dumper, sort_keys=False,
/// allow_unicode=True)`.
pub fn yaml(value: &Value) -> Result<String, SerializeError> {
    emit(value, false, None)
}

/// The FASTA YAML of `fhr.output_fasta` before framing: `_FastaDumper`, then
/// every `>`/`@` written as `\x3E`/`\x40` (R11).
fn fasta_yaml(value: &Value, bound: Option<Bound>) -> Result<String, SerializeError> {
    let text = emit(value, true, bound)?;
    if !text.contains(['>', '@']) {
        return Ok(text);
    }
    Ok(text.replace('>', "\\x3E").replace('@', "\\x40"))
}

/// `fhr._output_header`: each YAML line behind `prefix`, LF-terminated.
/// The lines are not collected first: a header of many short lines would
/// hold a slice per line beside it.
fn frame(prefix: &str, text: &str) -> String {
    if text.is_empty() {
        return String::new();
    }
    // A last line feed ends the last line; it does not start another.
    let text = text.strip_suffix('\n').unwrap_or(text);
    let lines = text.bytes().filter(|b| *b == b'\n').count() + 1;
    let mut out = String::with_capacity(text.len() + lines * (prefix.len() + 1));
    for line in text.split('\n') {
        out.push_str(prefix);
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// The header block the reference writes for a container: `output_fasta`
/// (`;~`, R11 escaping), `output_gfa` or `output_gff3` (`#~`). For GFF3 this
/// is the header only; the `##gff-version` line before it is the caller's
/// (combine keeps the input's line, convert writes `##gff-version 3`).
pub fn header(value: &Value, kind: Kind) -> Result<String, SerializeError> {
    header_bounded(value, kind, None)
}

/// [`header`], stopped once it is past `max_bytes` or `max_lines` (FHR
/// header lines): then only its start is written, enough for a reader to
/// find there the limit error the whole header has. Its memory is bounded by
/// the limits, not by how far the record expands (review of #305).
pub(crate) fn header_within(
    value: &Value,
    kind: Kind,
    max_bytes: usize,
    max_lines: usize,
) -> Result<String, SerializeError> {
    header_bounded(
        value,
        kind,
        Some(Bound {
            bytes: max_bytes,
            lines: max_lines,
            prefix: 2,
        }),
    )
}

/// About the size of [`header_within`]'s output (at most a line's prefix
/// and terminator more), without writing it: the header is emitted and
/// only counted. Its memory is the emitter's transient scalars, not the
/// header (review of #308: room for writing the header is reserved by
/// this size before it is written).
pub(crate) fn header_size_within(
    value: &Value,
    kind: Kind,
    max_bytes: usize,
    max_lines: usize,
) -> Result<usize, SerializeError> {
    check_numbers(value, "")?;
    let fasta = kind == Kind::Fasta;
    let mut emitter = Emitter::new(
        fasta,
        Some(Bound {
            bytes: max_bytes,
            lines: max_lines,
            prefix: 2,
        }),
    );
    emitter.count_only = true;
    emitter.node(value, false, false);
    emitter.indent = None;
    emitter.write_indent();
    Ok(emitter
        .counted
        .saturating_add(emitter.escaped.saturating_mul(3))
        .saturating_add(emitter.newlines.saturating_add(1).saturating_mul(2))
        .saturating_add(1))
}

fn header_bounded(
    value: &Value,
    kind: Kind,
    bound: Option<Bound>,
) -> Result<String, SerializeError> {
    match kind {
        Kind::Fasta => Ok(frame(";~", &fasta_yaml(value, bound)?)),
        Kind::Gfa | Kind::Gff3 => Ok(frame("#~", &emit(value, false, bound)?)),
    }
}

// ---------------------------------------------------------------------------
// JSON: `json.dumps(metadata, ensure_ascii=False, indent=2) + "\n"`.

/// Where the JSON writer puts its text.
trait Text {
    fn push(&mut self, c: char);
    fn push_str(&mut self, text: &str);
}

impl Text for String {
    fn push(&mut self, c: char) {
        String::push(self, c);
    }
    fn push_str(&mut self, text: &str) {
        String::push_str(self, text);
    }
}

/// Counts the bytes written.
struct Counted(usize);

impl Text for Counted {
    fn push(&mut self, c: char) {
        self.0 = self.0.saturating_add(c.len_utf8());
    }
    fn push_str(&mut self, text: &str) {
        self.0 = self.0.saturating_add(text.len());
    }
}

/// `json` string encoding with `ensure_ascii=False`: `"`, `\\` and the C0
/// controls are escaped (`\b \f \n \r \t` by name, others `\u00xx`);
/// everything else, DEL and non-ASCII included, is written as is.
fn json_string(out: &mut impl Text, text: &str) {
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}

fn json_value<T: Text>(out: &mut T, value: &Value, level: usize) {
    let newline = |out: &mut T, level: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(level));
    };
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::String(s) => json_string(out, s),
        Value::Number(n) => {
            out.push_str(&number_text(n, NumberFormat::Json).expect("numbers checked first"))
        }
        Value::Array(items) if items.is_empty() => out.push_str("[]"),
        Value::Object(items) if items.is_empty() => out.push_str("{}"),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(out, level + 1);
                json_value(out, item, level + 1);
            }
            newline(out, level);
            out.push(']');
        }
        Value::Object(items) => {
            out.push('{');
            for (index, (key, item)) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                newline(out, level + 1);
                json_string(out, key);
                out.push_str(": ");
                json_value(out, item, level + 1);
            }
            newline(out, level);
            out.push('}');
        }
    }
}

/// `fhr.output_json`: `json.dumps(metadata, ensure_ascii=False, indent=2)`
/// plus a line feed. Decimals are Python floats (`repr`), as in [`yaml`].
pub fn json(value: &Value) -> Result<String, SerializeError> {
    check_numbers(value, "")?;
    let mut out = String::new();
    json_value(&mut out, value, 0);
    out.push('\n');
    Ok(out)
}

/// The bytes of [`json`]'s or [`yaml`]'s text, without writing it. It takes
/// at most [`working_room`].
pub(crate) fn document_size(value: &Value, as_json: bool) -> Result<usize, SerializeError> {
    check_numbers(value, "")?;
    if as_json {
        let mut out = Counted(1);
        json_value(&mut out, value, 0);
        return Ok(out.0);
    }
    let everything = Bound {
        bytes: usize::MAX,
        lines: usize::MAX,
        prefix: 0,
    };
    let mut emitter = Emitter::new(false, Some(everything));
    emitter.count_only = true;
    emitter.node(value, false, false);
    emitter.indent = None;
    emitter.write_indent();
    Ok(emitter.counted)
}

/// At least the memory a writer takes beside its output, whatever the
/// format: the keys on the way to a scalar (their characters, and the path a
/// number's error would name) and that scalar's characters, all growing.
/// Counted by recursion, without allocating.
pub(crate) fn working_room(value: &Value) -> usize {
    /// `path`: the path's length here; `held`: what its ancestors hold.
    fn most(value: &Value, path: usize, held: usize) -> usize {
        // The path is written at each level, in a text that grows.
        let below = |path: usize, key: usize| {
            held.saturating_add(path.saturating_mul(3))
                .saturating_add(key.saturating_mul(8))
                .saturating_add(128)
        };
        match value {
            Value::Object(items) => items.iter().fold(held, |max, (key, item)| {
                let path = path.saturating_add(key.len()).saturating_add(1);
                max.max(most(item, path, below(path, key.len())))
            }),
            Value::Array(items) => {
                let path = path.saturating_add(22);
                let held = below(path, 0);
                items
                    .iter()
                    .fold(held, |max, item| max.max(most(item, path, held)))
            }
            Value::String(text) => held.saturating_add(text.len().saturating_mul(8)),
            Value::Number(n) => held.saturating_add(n.text_bytes_bound().saturating_mul(17)),
            Value::Null | Value::Bool(_) => held,
        }
    }
    most(value, 0, 4096)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Number;

    fn s(text: &str) -> Value {
        Value::String(text.to_owned())
    }

    fn obj(items: Vec<(&str, Value)>) -> Value {
        Value::Object(items.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
    }

    #[test]
    // The review's lexemes, as written: the parse to binary64 is the point.
    #[allow(clippy::excessive_precision)]
    fn float_repr_matches_python() {
        for (value, text) in [
            (0.0, "0.0"),
            (-0.0, "-0.0"),
            (1.0, "1.0"),
            (1.5, "1.5"),
            (0.1, "0.1"),
            (1e16, "1e+16"),
            (1e15, "1000000000000000.0"),
            (1e-5, "1e-05"),
            (0.0001, "0.0001"),
            (1.5e-7, "1.5e-07"),
            (123456789012345678.0, "1.2345678901234568e+17"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (5e-324, "5e-324"),
            (-2.5e100, "-2.5e+100"),
            // Several 16-digit strings round-trip; Python takes the nearest.
            (863349599694349.27, "863349599694349.2"),
            (-96393217654163.62467, "-96393217654163.62"),
            (95591888807833.123852, "95591888807833.12"),
            (2005422031217405.2619062812, "2005422031217405.2"),
            (91360131761621.1309, "91360131761621.12"),
            (905595688918708.245351206314583, "905595688918708.2"),
        ] {
            assert_eq!(py_float_repr(value), text, "{value:e}");
        }
    }

    #[test]
    fn nesting_is_bounded() {
        fn nest(depth: usize) -> Value {
            let mut value = Value::Bool(true);
            for level in 0..depth {
                value = if level % 2 == 0 {
                    Value::Array(vec![value])
                } else {
                    obj(vec![("k", value)])
                };
            }
            value
        }
        // Run on a small stack, as a host thread might.
        std::thread::Builder::new()
            .stack_size(2 << 20)
            .spawn(|| {
                let deepest = nest(MAX_DEPTH);
                assert!(yaml(&deepest).is_ok());
                assert!(header(&deepest, Kind::Fasta).is_ok());
                assert!(json(&deepest).is_ok());
                let deeper = nest(MAX_DEPTH + 1);
                assert!(matches!(yaml(&deeper), Err(SerializeError::TooDeep { .. })));
                assert!(matches!(
                    header(&deeper, Kind::Gfa),
                    Err(SerializeError::TooDeep { .. })
                ));
                assert!(matches!(json(&deeper), Err(SerializeError::TooDeep { .. })));
            })
            .unwrap()
            .join()
            .unwrap();
    }

    #[test]
    fn plain_scalars_follow_r12() {
        for plain in ["abc", "1.2.3", "x-y", "2.1a", "._5"] {
            assert!(plain_reads_as_str(plain), "{plain}");
        }
        for quoted in [
            "",
            "1",
            "1.0",
            "1e5",
            "true",
            "yes",
            "y",
            "N",
            "null",
            "~",
            "0x1F",
            "0o17",
            "2024-01-01",
            "=",
            "<<",
            ".inf",
            "1:20",
        ] {
            assert!(!plain_reads_as_str(quoted), "{quoted}");
        }
    }

    #[test]
    fn small_document() {
        let value = obj(vec![
            ("schema", s("https://raw.githubusercontent.com/x/fhr.json")),
            (
                "schemaVersion",
                Value::Number(Number::parse_decimal("2.1").unwrap()),
            ),
            ("version", s("1.0")),
            (
                "taxon",
                obj(vec![
                    ("name", s("Homo sapiens")),
                    ("uri", s("https://x/9606")),
                ]),
            ),
            (
                "list",
                Value::Array(vec![s("a"), Value::Number(Number::parse_int("3").unwrap())]),
            ),
            ("empty", Value::Array(vec![])),
            ("none", Value::Object(vec![])),
            ("marker", s("a>b")),
        ]);
        assert_eq!(
            yaml(&value).unwrap(),
            "schema: https://raw.githubusercontent.com/x/fhr.json\nschemaVersion: 2.1\nversion: '1.0'\n\
             taxon:\n  name: Homo sapiens\n  uri: https://x/9606\nlist:\n- a\n- 3\nempty: []\nnone: {}\n\
             marker: a>b\n"
        );
        assert!(
            header(&value, Kind::Fasta)
                .unwrap()
                .contains(";~marker: \"a\\x3Eb\"\n")
        );
    }

    #[test]
    fn a_document_is_counted_as_it_is_written() {
        let long = "word ".repeat(60);
        let deep = (0..40).fold(s(&long), |v, _| obj(vec![("k", v)]));
        for value in [
            obj(vec![]),
            obj(vec![
                (
                    "a: b",
                    s("\u{1}\u{7f}\u{85}\u{2028}\u{1f600} \"'\\\n\r\t\u{8}\u{c}"),
                ),
                ("yes", s("no")),
                ("empty", s("")),
                ("long", s(&long)),
                ("lines", s("a\n\nb\n")),
                (
                    "list",
                    Value::Array(vec![s("x"), Value::Null, Value::Array(vec![])]),
                ),
                (
                    "n",
                    Value::Number(Number::parse_decimal("1.50e300").unwrap()),
                ),
                ("t", Value::Bool(true)),
            ]),
            deep,
        ] {
            assert_eq!(
                document_size(&value, true).unwrap(),
                json(&value).unwrap().len()
            );
            assert_eq!(
                document_size(&value, false).unwrap(),
                yaml(&value).unwrap().len()
            );
        }
    }
}
