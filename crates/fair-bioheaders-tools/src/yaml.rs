// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Portable YAML metadata (FORMAT.md R8, R12, R13) read from parser events
//! into the exact value tree.
//!
//! The rules follow `_Loader` in the Python reference
//! (`bioheaders/__init__.py`): no directives or explicit document start, no
//! anchors, aliases, tags or merge keys, no duplicate keys, node and depth
//! limits checked before a node is built, and plain scalars typed by the YAML
//! 1.2 core schema only where YAML 1.1 (PyYAML's resolver plus `y`/`n`) reads
//! the same type. Numbers keep their source text.
//!
//! The events come from `saphyr-parser` (YAML 1.2). Where PyYAML's scanner
//! reads the same text differently, `PyScan` reproduces PyYAML:
//!
//! * a tab is accepted only inside a quoted scalar, inside block-scalar
//!   content and in a comment; anywhere else PyYAML refuses it ("found
//!   character '\t' that cannot start any token", or the block-scalar header
//!   messages), where YAML 1.2 reads it as separation;
//! * a block scalar (`|`, `>`) that runs to the end of a text that ends
//!   without a line break has no final line break in PyYAML, whatever its
//!   chomping. That is every block scalar ending an FHR header, whose YAML
//!   text is the header lines joined by `\n`. Its value is re-read with a
//!   port of PyYAML's `scan_block_scalar`.
//!
//! `saphyr-parser` stays stricter than PyYAML in two places, which are
//! refused here (never read differently): a quoted scalar's continuation
//! line indented no deeper than its block, or starting with a tab ("invalid
//! indentation in quoted scalar"), and a block-scalar line indented less
//! than an explicit indentation indicator asks for ("wrongly indented line
//! in block scalar"). PyYAML accepts both.

use crate::diagnostics::Code;
use crate::value::{Number, Value};
use saphyr_parser::{Event, Parser, ScalarStyle, Span};
use std::sync::OnceLock;

/// Limits that apply while loading.
#[derive(Clone, Copy, Debug)]
pub struct YamlLimits {
    /// Maximum nodes (scalars and collections).
    pub nodes: u64,
    /// Maximum depth (the root is depth 0; a node at this depth is refused).
    pub depth: u64,
    /// Maximum bytes of one scalar.
    pub scalar_bytes: u64,
}

/// A load failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadError {
    /// Registry code.
    pub code: Code,
    /// Message (Python wording where practical).
    pub message: String,
    /// 1-based line in the YAML text, when known.
    pub line: Option<u64>,
}

fn fail(code: Code, message: impl Into<String>, line: Option<u64>) -> LoadError {
    LoadError {
        code,
        message: message.into(),
        line,
    }
}

/// A table of about `bytes` could not grow while the call's room was armed
/// (Tools#336): the call's room records the failure
/// ([`crate::combine::room::growth_failed`]) and reports its out-of-memory
/// error instead of the report this read is part of. The load stops with a
/// refusal, never a pass, should a caller not check.
fn out_of_memory(bytes: usize, line: Option<u64>) -> LoadError {
    crate::combine::room::growth_failed(bytes);
    fail(
        Code::YamlSyntax,
        format!("memory ran out reading a flow collection ({bytes} bytes)"),
        line,
    )
}

/// Bytes of one token in the parser's queue (saphyr 0.4: 52 in Wasm).
const QUEUED_TOKEN: usize = 56;
/// Beside the queue, what the check of the collection holds: a token of its
/// own table and the text as chars (these grow fallibly).
const CHECKED_TOKEN: usize = 32;
const CHECKED_CHAR: usize = 5;
/// The chars of a flow collection from which its check's tables matter
/// beside the room reserved for the read.
const LONG_FLOW: usize = 4 << 10;
/// Bytes of a queued scalar's own text beside it (a block of the allocator).
const QUEUED_SCALAR: usize = 32;

/// The room the parser needs to queue tokens of `text` (0: a few at a time).
/// A flow collection that starts where a key can (at a line's start, or
/// after `-`, `?`, `:`, an anchor or a tag there, or inside another) may
/// itself be a key, so the parser reads it to its end, and queues it, before
/// it returns its first event: past `yaml_nodes`, which counts events (a
/// one-line list of 40,000 items trapped in Wasm; review of PR-10). An upper
/// estimate: the longest such collection by its brackets, or, where a quote
/// or a comment may hide one, all the text from there.
fn queue_room(text: &str) -> usize {
    let bytes = text.as_bytes();
    // Past what may stand between a line's start, or a `:`, and a value.
    let value_at = |mut at: usize| {
        loop {
            while matches!(bytes.get(at), Some(b' ' | b'\t' | b'-' | b'?' | b':')) {
                at += 1;
            }
            if !matches!(bytes.get(at), Some(b'&' | b'!')) {
                return at;
            }
            while !matches!(bytes.get(at), None | Some(b' ' | b'\t' | b'\n' | b'\r')) {
                at += 1;
            }
        }
    };
    let mut most = Queued::default();
    let mut at = 0;
    let mut line_start = true;
    while at < bytes.len() {
        let start = value_at(at);
        if matches!(bytes.get(start), Some(b'[' | b'{')) {
            let (queued, end) = Queued::longest(&bytes[start..], line_start);
            most = most.max(queued);
            at = start + end;
        } else {
            at = start;
        }
        // The next line, or the next `:` a value may follow on this one.
        let Some(next) = memchr::memchr3(b'\n', b'\r', b':', &bytes[at..]) else {
            break;
        };
        line_start = bytes[at + next] != b':';
        at += next + 1;
    }
    most.bytes(text.len())
}

/// What the parser queues of a flow collection, at most.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Queued {
    tokens: usize,
    scalars: usize,
}

impl Queued {
    /// Of the collection `bytes` starts with, whole when it may be a key
    /// (`key`), else of the longest inside it; and where it ends.
    fn longest(bytes: &[u8], key: bool) -> (Queued, usize) {
        let (mut depth, mut opaque, mut nested) = (0usize, false, false);
        let (mut most, mut whole, mut inner) =
            (Queued::default(), Queued::default(), Queued::default());
        let mut end = bytes.len();
        for (at, b) in bytes.iter().enumerate() {
            match b {
                b'[' | b'{' => {
                    depth += 1;
                    nested |= depth > 1;
                    if depth == 2 {
                        inner = Queued::default();
                    }
                }
                b']' | b'}' => depth = depth.saturating_sub(1),
                b'"' | b'\'' | b'#' => opaque = true,
                b',' | b':' | b'?' => {}
                _ => continue,
            }
            // Each delimiter is a token, with a scalar before it; a `:` or
            // `?` with a key's start too, and in a list with the start and
            // end of the mapping its pair is.
            for queued in [&mut whole, &mut inner] {
                queued.tokens += if matches!(b, b':' | b'?') { 5 } else { 2 };
                queued.scalars += 1;
            }
            if depth == 1 {
                most = most.max(inner);
            }
            if depth == 0 && !opaque {
                end = at + 1;
                break;
            }
        }
        // Never closed, or not known where: all of it.
        if key || (nested && end == bytes.len()) {
            most = whole;
        }
        (
            if key || nested {
                most
            } else {
                Queued::default()
            },
            end,
        )
    }

    fn bytes(self, text: usize) -> usize {
        if self.tokens == 0 {
            return 0;
        }
        // The queue doubles: the old one is held while it is copied.
        let queue = self.tokens.saturating_add(8).checked_next_power_of_two();
        queue
            .unwrap_or(usize::MAX)
            .saturating_mul(QUEUED_TOKEN / 2 * 3)
            .saturating_add(self.scalars.saturating_mul(QUEUED_SCALAR))
            .saturating_add(self.tokens.saturating_mul(CHECKED_TOKEN))
            .saturating_add(text.saturating_mul(CHECKED_CHAR))
    }
}

/// A successfully loaded document.
#[derive(Debug, Clone)]
pub struct Loaded {
    /// The value; `None` for an empty stream (PyYAML returns `None`).
    pub value: Option<Value>,
    /// Python-style dotted path of the first NaN or infinity, if any (R13 is
    /// decided by the caller, which knows the header type for its message).
    pub non_finite: Option<(String, String)>,
}

/// The type a YAML resolver gives a plain scalar.
///
/// Non-exhaustive: a later release may add a tag, for example one of the
/// YAML 1.1 types (`timestamp`, `binary`, `set`, `omap`) that now read as
/// [`Tag::Str`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Tag {
    Null,
    Bool,
    Int,
    Float,
    Str,
    /// The YAML 1.1 merge key `<<` as a plain scalar.
    ///
    /// [`portable_plain_tag`] never returns `Some(Tag::Merge)`: YAML 1.2 has
    /// no merge key, so the two resolvers always disagree on `<<`. The
    /// variant exists to name the YAML 1.1 resolution.
    Merge,
    /// The YAML 1.1 value key `=` as a plain scalar.
    ///
    /// [`portable_plain_tag`] never returns `Some(Tag::Value)`: YAML 1.2 has
    /// no value key, so the two resolvers always disagree on `=`. The variant
    /// exists to name the YAML 1.1 resolution.
    Value,
}

impl Tag {
    /// Short name of the tag: `null`, `bool`, `int`, `float`, `str`, `merge`
    /// or `value`.
    ///
    /// Language wrappers map these names to their own types (the R reader
    /// does), so the spellings are part of the 1.x stability promise: an
    /// existing tag keeps its name, and a tag added later gets a new one.
    pub const fn as_str(self) -> &'static str {
        match self {
            Tag::Null => "null",
            Tag::Bool => "bool",
            Tag::Int => "int",
            Tag::Float => "float",
            Tag::Str => "str",
            Tag::Merge => "merge",
            Tag::Value => "value",
        }
    }
}

struct Patterns {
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

fn patterns() -> &'static Patterns {
    static PATTERNS: OnceLock<Patterns> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let r = |p: &str| regress::Regex::new(&format!("^(?:{p})$")).expect("static YAML pattern");
        Patterns {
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

fn matches(re: &regress::Regex, value: &str) -> bool {
    re.find(value).is_some()
}

fn yaml12_tag(value: &str) -> Tag {
    let p = patterns();
    if matches(&p.null12, value) {
        Tag::Null
    } else if matches(&p.bool12, value) {
        Tag::Bool
    } else if matches(&p.int12, value) {
        Tag::Int
    } else if matches(&p.float12, value) {
        Tag::Float
    } else {
        Tag::Str
    }
}

/// PyYAML's implicit resolver (YAML 1.1), first-character dispatch and
/// registration order, plus `y`/`n` booleans; timestamps read as strings.
fn yaml11_tag(value: &str) -> Tag {
    if matches!(value, "y" | "Y" | "n" | "N") {
        return Tag::Bool;
    }
    let p = patterns();
    let first = value.chars().next();
    let in_set = |set: &str| first.is_some_and(|c| set.contains(c));
    if in_set("yYnNtTfFoO") && matches(&p.bool11, value) {
        return Tag::Bool;
    }
    if in_set("-+0123456789.") && matches(&p.float11, value) {
        return Tag::Float;
    }
    if in_set("-+0123456789") && matches(&p.int11, value) {
        return Tag::Int;
    }
    if first == Some('<') && value == "<<" {
        return Tag::Merge;
    }
    if (first.is_none() || in_set("~nN")) && matches(&p.null11, value) {
        return Tag::Null;
    }
    if in_set("0123456789") && matches(&p.timestamp11, value) {
        return Tag::Str; // Dates and times stay strings, as written (R12).
    }
    if first == Some('=') && value == "=" {
        return Tag::Value;
    }
    Tag::Str
}

/// The tag of a plain scalar, or `None` if YAML 1.1 and 1.2 disagree (R12).
/// Public so language wrappers can ask the engine for the R12 decision instead
/// of keeping their own copies of the two resolvers.
pub fn portable_plain_tag(value: &str) -> Option<Tag> {
    let tag = yaml12_tag(value);
    if tag != yaml11_tag(value) {
        return None;
    }
    if tag == Tag::Int {
        let digits = value.trim_start_matches(['+', '-']);
        let bytes = digits.as_bytes();
        // Only `0x` needs exempting. `tag` is `Int` only if the YAML 1.2
        // `int12` pattern matched, so the second byte is a digit, `o` or `x`
        // (`0X…` is not an int under 1.2, so it never reaches this check).
        if bytes.len() > 1 && bytes[0] == b'0' && bytes[1] != b'x' {
            return None; // YAML 1.1 reads a leading zero as octal.
        }
    }
    Some(tag)
}

/// The Unicode version of [`py_repr`]'s printability table: CPython
/// 3.13's `unicodedata.unidata_version`. A Python on another version may
/// escape a character above U+00FF that this table prints, or the reverse.
pub const PY_UNICODE_VERSION: &str = "15.1.0";

thread_local! {
    /// Whether [`py_printable`] has judged a character above U+00FF on this
    /// thread since [`take_unicode_printability_use`] last reset it.
    static UNICODE_PRINTABILITY_USED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a `repr` on this thread has depended on printability above
/// U+00FF (whose answer can change with the Unicode version) since the last
/// call; resets the record.
pub(crate) fn take_unicode_printability_use() -> bool {
    UNICODE_PRINTABILITY_USED.with(|used| used.replace(false))
}

/// Python's `str.isprintable` for one character: false for general
/// categories Cc, Cf, Cs, Co, Cn, Zl, Zp and Zs other than the space
/// (Unicode 15.1, Python 3.13's tables; see `pyrepr_table`).
pub(crate) fn py_printable(c: char) -> bool {
    let code = c as u32;
    if (0x20..0x7f).contains(&code) {
        return true;
    }
    if code > 0xff {
        UNICODE_PRINTABILITY_USED.with(|used| used.set(true));
    }
    table_printable(c)
}

/// [`py_printable`] without recording the use: the table's answer.
pub(crate) fn table_printable(c: char) -> bool {
    let code = c as u32;
    if (0x20..0x7f).contains(&code) {
        return true;
    }
    let table = &crate::pyrepr_table::NOT_PRINTABLE;
    let after = table.partition_point(|&(low, _)| low <= code);
    after == 0 || table[after - 1].1 < code
}

/// Python `repr` of a string, for messages: `\\`, `\n`, `\r`, `\t` and the
/// quote escaped, and every character `str.isprintable` rejects written as
/// `\xHH`, `\uHHHH` or `\UHHHHHHHH`.
pub fn py_repr(text: &str) -> String {
    let mut out = String::with_capacity(py_repr_len(text));
    push_py_repr(&mut out, text);
    out
}

/// The quote `repr` picks: `"` when the text has a `'` and no `"`.
fn py_repr_quote(text: &str) -> char {
    if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    }
}

/// The length in bytes of [`py_repr`]`(text)`, counted without building it,
/// so a caller can hold it in one buffer of exactly its size (in Wasm a
/// message that shows a long text is room charged once, not grown by
/// doubling).
pub fn py_repr_len(text: &str) -> usize {
    let quote = py_repr_quote(text);
    text.chars().fold(2usize, |n, c| {
        n.saturating_add(match c {
            '\\' | '\n' | '\r' | '\t' => 2,
            c if c == quote => 2,
            c if !py_printable(c) => match c as u32 {
                0..=0xff => 4,
                0x100..=0xffff => 6,
                _ => 10,
            },
            c => c.len_utf8(),
        })
    })
}

/// The bytes escaping adds to `text` in a message that quotes it, as
/// [`py_repr_len`] counts them (every quote mark counted), without recording
/// the use of the printability table: for a room, not for a text.
pub(crate) fn escapes_len(text: &str) -> usize {
    text.chars().fold(0usize, |n, c| {
        n.saturating_add(match c {
            '\\' | '\n' | '\r' | '\t' | '\'' | '"' => 1,
            c if table_printable(c) => 0,
            c => match c as u32 {
                0..=0xff => 4 - c.len_utf8(),
                0x100..=0xffff => 6 - c.len_utf8(),
                _ => 10 - c.len_utf8(),
            },
        })
    })
}

/// Append [`py_repr`]`(text)` to `out` (no allocation of its own).
pub fn push_py_repr(out: &mut String, text: &str) {
    use std::fmt::Write as _;
    let quote = py_repr_quote(text);
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if !py_printable(c) => {
                let code = c as u32;
                // Writing to a String cannot fail.
                let _ = if code <= 0xff {
                    write!(out, "\\x{code:02x}")
                } else if code <= 0xffff {
                    write!(out, "\\u{code:04x}")
                } else {
                    write!(out, "\\U{code:08x}")
                };
            }
            c => out.push(c),
        }
    }
    out.push(quote);
}

/// A scalar after resolution, used for keys and values.
#[derive(Clone, Debug)]
enum Scalar {
    Null,
    Bool(bool),
    Number(Number),
    /// `inf`, `-inf` or `nan`.
    NonFinite(f64),
    Str(String),
}

/// A constructed key in a form whose equality and hash are Python's dict-key
/// equality: `int` exactly, with `bool` and every integral finite `float`
/// as their integer (`1 == 1.0 == True`, `0.99999999999999999999` is `1.0`),
/// every other `float` by its bits (with `0.0 == -0.0` already integral),
/// and one NaN, as PyYAML's `.nan` is one shared object.
#[derive(PartialEq, Eq, Hash)]
enum PyKey {
    Int(num_bigint::BigInt),
    Float(u64),
    Nan,
    Null,
    Str(String),
}

impl PyKey {
    fn float(f: f64) -> PyKey {
        use num_traits::FromPrimitive;
        if f.is_nan() {
            PyKey::Nan
        } else if f.is_finite() && f.fract() == 0.0 {
            // Python's `hash(1.0) == hash(1)`, and they are equal.
            PyKey::Int(num_bigint::BigInt::from_f64(f).unwrap_or_default())
        } else {
            PyKey::Float(f.to_bits())
        }
    }
}

impl Scalar {
    /// The key as Python constructs it; None for an integer Python cannot
    /// construct (an over-limit decimal literal raises first).
    fn py_key(&self) -> Option<PyKey> {
        Some(match self {
            Scalar::Null => PyKey::Null,
            Scalar::Bool(b) => PyKey::Int(num_bigint::BigInt::from(u8::from(*b))),
            Scalar::Number(n) => match n.kind() {
                crate::value::NumberKind::Int => {
                    if n.py_int_literal_over_limit().is_some() {
                        return None;
                    }
                    PyKey::Int(n.to_bigint()?)
                }
                crate::value::NumberKind::Decimal => PyKey::float(n.to_f64()),
            },
            Scalar::NonFinite(f) => PyKey::float(*f),
            Scalar::Str(s) => PyKey::Str(s.clone()),
        })
    }

    fn py_repr(&self) -> String {
        match self {
            Scalar::Null => "None".into(),
            Scalar::Bool(true) => "True".into(),
            Scalar::Bool(false) => "False".into(),
            Scalar::Number(n) => match n.kind() {
                crate::value::NumberKind::Decimal => crate::serialize::py_float_repr(n.to_f64()),
                crate::value::NumberKind::Int => n.canonical(),
            },
            Scalar::NonFinite(f) => crate::serialize::py_float_repr(*f),
            Scalar::Str(s) => py_repr(s),
        }
    }
}

enum Frame {
    Seq {
        items: Vec<Value>,
        path: String,
    },
    Map {
        items: Vec<(String, Value)>,
        /// The keys so far, as Python's dict compares them.
        keys: std::collections::HashSet<PyKey>,
        pending: Option<Key>,
        path: String,
    },
}

enum Key {
    Str(String),
    Other,
}

struct Builder {
    stack: Vec<Frame>,
    /// Start of each open collection (char index, column, is a sequence
    /// inside a mapping), for PyYAML's block indentation
    /// ([`PyScan::parent_indent`]).
    starts: Vec<(usize, usize, bool)>,
    root: Option<Value>,
    non_finite: Option<(String, String)>,
    /// The line of the first non-string key of the root mapping, and of
    /// the first one nested deeper.
    root_key: Option<u64>,
    nested_key: Option<u64>,
}

impl Builder {
    fn child_path(&self) -> String {
        match self.stack.last() {
            None => String::new(),
            Some(Frame::Seq { items, path }) => format!("{path}[{}]", items.len()),
            Some(Frame::Map {
                pending: Some(Key::Str(key)),
                path,
                ..
            }) => {
                if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                }
            }
            Some(Frame::Map { path, .. }) => path.clone(),
        }
    }

    fn json_pointer_child(&self) -> String {
        String::new()
    }

    /// Whether the next node is a mapping key.
    fn expecting_key(&self) -> bool {
        matches!(self.stack.last(), Some(Frame::Map { pending: None, .. }))
    }

    fn push_value(&mut self, value: Value) {
        match self.stack.last_mut() {
            None => self.root = Some(value),
            Some(Frame::Seq { items, .. }) => items.push(value),
            Some(Frame::Map { items, pending, .. }) => match pending.take() {
                Some(Key::Str(key)) => items.push((key, value)),
                Some(Key::Other) | None => {}
            },
        }
    }
}

/// Load one YAML document under the portability rules.
/// PyYAML's `Reader.NON_PRINTABLE` test: the characters it refuses
/// anywhere in a stream, before scanning.
pub fn pyyaml_printable(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\r' | '\u{20}'..='\u{7e}' | '\u{85}' | '\u{a0}'..='\u{d7ff}'
        | '\u{e000}'..='\u{fffd}' | '\u{10000}'..)
}

/// The first character PyYAML's reader refuses, with its character index
/// (`ReaderError`: "unacceptable character #x...: special characters are not
/// allowed", at "position" index).
pub fn pyyaml_unprintable(text: &str) -> Option<(usize, char)> {
    text.chars()
        .enumerate()
        .find(|(_, c)| !pyyaml_printable(*c))
}

/// Whether the first token PyYAML scans is a document end (`...` at column
/// 0 followed by white space, a line break or the end), after blank and
/// comment lines: PyYAML then parses an implicit document and fails with
/// "expected the node content, but found '<document end>'".
fn starts_with_document_end(text: &str) -> Option<u64> {
    for (number, line) in text.split('\n').enumerate() {
        let line = line.strip_suffix('\r').unwrap_or(line);
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let end = line
            .strip_prefix("...")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with([' ', '\t']));
        return end.then_some(number as u64 + 1);
    }
    None
}

/// PyYAML's problem text for a document end where a node should start
/// (a `ParserError`); `header_report` classifies on this constant.
pub(crate) const DOCUMENT_END_MESSAGE: &str =
    "expected the node content, but found '<document end>'";
/// The problem text for a flow collection PyYAML refuses (a `ScannerError`
/// or `ParserError` whose text this reader does not reproduce).
pub(crate) const FLOW_MESSAGE: &str =
    "PyYAML refuses this flow collection (FAIR-bioHeaders-Specification docs/FORMAT.md R8)";
/// The problem text for a flow collection PyYAML reads as other values than
/// YAML 1.2 does (`[?x]`): the reference's reading is not
/// reproduced.
pub(crate) const FLOW_VALUE_MESSAGE: &str = "PyYAML reads this flow collection as other values than YAML 1.2 does; \
     write it in block style or quote its scalars";
/// PyYAML's problem text for a block-context empty key (a `ParserError`).
pub(crate) const EMPTY_KEY_MESSAGE: &str = "expected <block end>, but found ':'";

pub fn load(text: &str, limits: YamlLimits) -> Result<Loaded, LoadError> {
    let _ = Builder::json_pointer_child;
    // PyYAML's reader refuses these before it scans anything.
    if let Some((_, c)) = pyyaml_unprintable(text) {
        return Err(fail(
            Code::YamlSyntax,
            format!(
                "unacceptable character #x{:04x}: special characters are not allowed",
                u32::from(c)
            ),
            None,
        ));
    }
    if let Some(line) = starts_with_document_end(text) {
        return Err(fail(Code::YamlSyntax, DOCUMENT_END_MESSAGE, Some(line)));
    }
    let mut builder = Builder {
        stack: Vec::new(),
        starts: Vec::new(),
        root: None,
        non_finite: None,
        root_key: None,
        nested_key: None,
    };
    let mut nodes: u64 = 0;
    let mut documents = 0u32;
    let mut scan = PyScan::new(text);
    // Held while the document is built, so in one room with it.
    let mut needed = 0;
    if !crate::combine::room::schema_fits(|| match queue_room(text) {
        0 => None,
        queue => {
            needed = queue.saturating_add(crate::combine::text_room(text, limits.nodes));
            Some(needed)
        }
    }) {
        return Err(out_of_memory(needed, None));
    }
    let parser = Parser::new_from_str(text);
    for item in parser {
        let (event, span) = match item {
            Ok(item) => item,
            Err(e) => {
                let error = fail(
                    Code::YamlSyntax,
                    e.info().to_owned(),
                    Some(e.marker().line() as u64),
                );
                // PyYAML stops at the first tab it refuses; a tab error from
                // saphyr may point before the tab, and a wrongly indented
                // block-scalar line ends the scalar in PyYAML, which then
                // meets a tab on that line.
                let at = e.marker().index();
                let limit = if e.info().contains("tab") {
                    usize::MAX
                } else if e.info().starts_with("wrongly indented line") {
                    scan.line_end(at)
                } else if e.info().starts_with("while parsing") {
                    // A parser error: PyYAML's scanner has read the token at
                    // `at` and the white space after it.
                    scan.after_token(at)
                } else {
                    at
                };
                if let Some(tab) = scan.tab_error(limit) {
                    return Err(tab);
                }
                if e.info().starts_with("while scanning a block scalar") {
                    if let Some(message) = scan.block_header_error(at) {
                        return Err(LoadError { message, ..error });
                    }
                }
                return Err(error);
            }
        };
        let end = span.end.index();
        if let Err(error) = step(
            &mut scan,
            &mut builder,
            &mut nodes,
            &mut documents,
            limits,
            event,
            span,
        ) {
            if scan.out_of_memory {
                return Err(error);
            }
            // PyYAML scans one token ahead of the event it composes.
            let limit = scan.next_token(end);
            return Err(scan.tab_error(limit).unwrap_or(error));
        }
    }
    if let Some(error) = scan.tab_error(usize::MAX) {
        return Err(error);
    }
    // The reference checks that the root is a mapping with string keys,
    // then walks the values for nested keys (`fhr._input`, `_json_value`).
    let root_map = matches!(builder.root, Some(Value::Object(_)));
    if let Some(line) = builder
        .root_key
        .or(builder.nested_key.filter(|_| !root_map))
    {
        return Err(fail(
            Code::InputNotObject,
            "FHR metadata must be an object with string keys",
            Some(line),
        ));
    }
    if let Some(line) = builder.nested_key {
        return Err(fail(
            Code::InputNotObject,
            "Metadata object keys must be strings",
            Some(line),
        ));
    }
    Ok(Loaded {
        value: builder.root,
        non_finite: builder.non_finite,
    })
}

/// One parser event: build the value and apply the portability rules.
fn step(
    scan: &mut PyScan<'_>,
    builder: &mut Builder,
    nodes: &mut u64,
    documents: &mut u32,
    limits: YamlLimits,
    event: Event<'_>,
    span: Span,
) -> Result<(), LoadError> {
    let line = Some(span.start.line() as u64);
    let is_node = matches!(
        event,
        Event::Scalar(..) | Event::SequenceStart(..) | Event::MappingStart(..) | Event::Alias(..)
    );
    if is_node {
        *nodes += 1;
        if *nodes > limits.nodes {
            return Err(fail(
                Code::LimitYamlNodes,
                format!("FHR metadata exceeds {} YAML nodes", limits.nodes),
                line,
            ));
        }
        if builder.stack.len() as u64 >= limits.depth {
            return Err(fail(
                Code::LimitYamlDepth,
                "metadata is nested too deeply",
                line,
            ));
        }
    }
    let is_map = matches!(event, Event::MappingStart(..));
    match event {
        Event::StreamStart | Event::StreamEnd | Event::Nothing | Event::DocumentEnd => {}
        Event::DocumentStart(explicit) => {
            *documents += 1;
            if explicit {
                return Err(fail(
                    Code::R12Directive,
                    "YAML directives and document-start markers are not allowed (R12)",
                    line,
                ));
            }
            if *documents > 1 {
                return Err(fail(
                    Code::YamlSyntax,
                    "expected a single document in the stream",
                    line,
                ));
            }
        }
        Event::Alias(_) => {
            return Err(fail(
                Code::R8AnchorAlias,
                "YAML anchors and aliases are not allowed in FHR metadata",
                line,
            ));
        }
        Event::Scalar(value, style, anchor, tag) => {
            let fixed = scan.scalar(&value, style, &span, &builder.starts);
            let value: &str = fixed.as_deref().unwrap_or(&value);
            if anchor != 0 {
                return Err(fail(
                    Code::R8AnchorAlias,
                    "YAML anchors and aliases are not allowed in FHR metadata",
                    line,
                ));
            }
            if let Some(tag) = tag {
                return Err(fail(
                    Code::R12Tag,
                    format!(
                        "YAML tags such as {}{} are not allowed in FHR metadata",
                        tag.handle, tag.suffix
                    ),
                    line,
                ));
            }
            scan.flow_event(
                crate::yaml_flow::FlowEvent::Scalar(value.to_owned(), style == ScalarStyle::Plain),
                line,
            )?;
            if value.len() as u64 > limits.scalar_bytes {
                return Err(fail(
                    Code::LimitScalarBytes,
                    "a YAML scalar exceeds the scalar size limit",
                    line,
                ));
            }
            let scalar = resolve(value, style, line)?;
            if builder.expecting_key()
                && value.is_empty()
                && style == ScalarStyle::Plain
                && scan.empty_block_key(span.start.index())
            {
                // `: a` at the start of a line: PyYAML's block parser has no
                // implicit empty key.
                return Err(fail(Code::YamlSyntax, EMPTY_KEY_MESSAGE, line));
            }
            if builder.expecting_key() {
                if let Some(Frame::Map {
                    keys,
                    pending,
                    path,
                    ..
                }) = builder.stack.last_mut()
                {
                    if let Some(key) = scalar.py_key() {
                        if !keys.insert(key) {
                            return Err(fail(
                                Code::R8DuplicateKey,
                                format!("found duplicate key {}", scalar.py_repr()),
                                line,
                            ));
                        }
                    }
                    *pending = Some(match scalar {
                        Scalar::Str(s) => Key::Str(s),
                        _ => {
                            let first = if path.is_empty() {
                                &mut builder.root_key
                            } else {
                                &mut builder.nested_key
                            };
                            first.get_or_insert(span.start.line() as u64);
                            Key::Other
                        }
                    });
                }
            } else {
                let path = builder.child_path();
                let value = match scalar {
                    Scalar::Null => Value::Null,
                    Scalar::Bool(b) => Value::Bool(b),
                    Scalar::Number(n) => {
                        if n.kind() == crate::value::NumberKind::Decimal
                            && n.overflows_binary64()
                            && builder.non_finite.is_none()
                        {
                            builder.non_finite = Some((path.clone(), n.lexeme().to_owned()));
                        }
                        Value::Number(n)
                    }
                    Scalar::NonFinite(_) => {
                        if builder.non_finite.is_none() {
                            builder.non_finite = Some((path.clone(), value.to_string()));
                        }
                        Value::Null
                    }
                    Scalar::Str(s) => Value::String(s),
                };
                builder.push_value(value);
            }
        }
        Event::SequenceStart(anchor, tag) | Event::MappingStart(anchor, tag) => {
            if anchor != 0 {
                return Err(fail(
                    Code::R8AnchorAlias,
                    "YAML anchors and aliases are not allowed in FHR metadata",
                    line,
                ));
            }
            if let Some(tag) = tag {
                return Err(fail(
                    Code::R12Tag,
                    format!(
                        "YAML tags such as {}{} are not allowed in FHR metadata",
                        tag.handle, tag.suffix
                    ),
                    line,
                ));
            }
            let at = span.start.index();
            // A block collection's span is empty; a flow collection's is its
            // `[` or `{`.
            let flow = scan.flow_events.is_none() && at >= scan.flow_until && span.end.index() > at;
            if flow {
                // The check below scans the whole collection (Tools#336).
                scan.try_chars(line)?;
            }
            if flow && matches!(scan.chars().get(at), Some('[' | '{')) {
                // An outermost flow collection: YAML 1.2 accepts forms in it
                // that PyYAML refuses or reads as other values. Its events
                // are kept for the nodes the limit lets through (this one
                // and those left); its tokens grow with its items, past
                // `yaml_nodes` too: fallibly while the call's room is armed
                // (Wasm), where running out is the call's out-of-memory
                // error, not a trap (Tools#336).
                let budget = usize::try_from(limits.nodes.saturating_sub(*nodes))
                    .unwrap_or(usize::MAX)
                    .saturating_add(1);
                let fallible = crate::combine::room::fallible_growth();
                match crate::yaml_flow::pyyaml_flow(scan.chars(), at, budget, fallible) {
                    Ok(read) if !read.checked => {
                        // Too deep to follow (past the YAML 1.2 scanner's
                        // own 255 levels): refused inexactly, so no reader
                        // upgrade can make it a silent exact read.
                        return Err(fail(Code::YamlSyntax, FLOW_MESSAGE, line));
                    }
                    Ok(read) => {
                        // The tables of a long one may have taken what was
                        // reserved for the rest of the read.
                        if read.end.saturating_sub(at) >= LONG_FLOW {
                            scan.reserve_rest(limits.nodes, line)?;
                        }
                        // After an anchor, alias or tag this load refuses,
                        // nothing more is read.
                        scan.flow_until = if read.stopped { usize::MAX } else { read.end };
                        scan.flow_events = Some((read, 0));
                    }
                    Err(crate::yaml_flow::FlowError::Refused(crate::yaml_flow::Refused(limit))) => {
                        // A tab PyYAML refuses before that point is its error.
                        return Err(scan
                            .tab_error(limit)
                            .unwrap_or_else(|| fail(Code::YamlSyntax, FLOW_MESSAGE, line)));
                    }
                    Err(crate::yaml_flow::FlowError::OutOfMemory(bytes)) => {
                        scan.out_of_memory = true;
                        return Err(out_of_memory(bytes, line));
                    }
                }
            }
            scan.flow_event(
                if is_map {
                    crate::yaml_flow::FlowEvent::MappingStart
                } else {
                    crate::yaml_flow::FlowEvent::SequenceStart
                },
                line,
            )?;
            if builder.expecting_key() {
                // A collection used as a key: PyYAML refuses unhashable keys.
                return Err(fail(Code::YamlSyntax, "found unhashable key", line));
            }
            let path = builder.child_path();
            let in_mapping = matches!(builder.stack.last(), Some(Frame::Map { .. }));
            builder
                .starts
                .push((span.start.index(), span.start.col(), !is_map && in_mapping));
            builder.stack.push(if is_map {
                Frame::Map {
                    items: Vec::new(),
                    keys: std::collections::HashSet::new(),
                    pending: None,
                    path,
                }
            } else {
                Frame::Seq {
                    items: Vec::new(),
                    path,
                }
            });
        }
        Event::SequenceEnd | Event::MappingEnd => {
            scan.flow_event(crate::yaml_flow::FlowEvent::End, line)?;
            builder.starts.pop();
            let frame = builder.stack.pop().expect("balanced events");
            let value = match frame {
                Frame::Seq { items, .. } => Value::Array(items),
                Frame::Map { items, .. } => Value::Object(items),
            };
            builder.push_value(value);
        }
    }
    Ok(())
}

fn resolve(value: &str, style: ScalarStyle, line: Option<u64>) -> Result<Scalar, LoadError> {
    if style != ScalarStyle::Plain {
        return Ok(Scalar::Str(value.to_owned()));
    }
    if value == "<<" {
        return Err(fail(
            Code::R8MergeKey,
            "YAML merge keys are not allowed in FHR metadata",
            line,
        ));
    }
    let Some(tag) = portable_plain_tag(value) else {
        return Err(fail(
            Code::R12NonPortable,
            format!(
                "the plain YAML value {} is read differently by YAML 1.1 and YAML 1.2 readers; quote it",
                py_repr(value)
            ),
            line,
        ));
    };
    Ok(match tag {
        Tag::Null => Scalar::Null,
        Tag::Bool => Scalar::Bool(value.starts_with(['t', 'T'])),
        Tag::Int => Scalar::Number(Number::parse_int(value).map_err(|_| {
            fail(
                Code::YamlSyntax,
                format!("cannot read the integer {}", py_repr(value)),
                line,
            )
        })?),
        Tag::Float => {
            let lower = value.to_ascii_lowercase();
            if lower.ends_with("nan") {
                Scalar::NonFinite(f64::NAN)
            } else if lower.ends_with("inf") {
                Scalar::NonFinite(if lower.starts_with('-') {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                })
            } else {
                Scalar::Number(Number::parse_decimal(value).map_err(|_| {
                    fail(
                        Code::YamlSyntax,
                        format!("cannot read the number {}", py_repr(value)),
                        line,
                    )
                })?)
            }
        }
        Tag::Str => Scalar::Str(value.to_owned()),
        Tag::Merge | Tag::Value => {
            return Err(fail(
                Code::R12NonPortable,
                format!(
                    "the plain YAML value {} is read differently by YAML 1.1 and YAML 1.2 readers; quote it",
                    py_repr(value)
                ),
                line,
            ));
        }
    })
}

// ---------------------------------------------------------------------------
// Where PyYAML's scanner and saphyr's differ: tabs and block scalars at the
// end of the text.

/// A scalar's place in the text, in chars.
#[derive(Clone, Copy, Debug)]
enum Region {
    Plain {
        start: usize,
        end: usize,
    },
    Quoted {
        start: usize,
        end: usize,
    },
    /// `start` is the indicator; `indicators_end` follows the chomping and
    /// indentation indicators; `eol` is the header line's break; the
    /// content PyYAML reads ends before `content_end`.
    Block {
        start: usize,
        indicators_end: usize,
        eol: usize,
        content_end: usize,
    },
}

impl Region {
    fn start(&self) -> usize {
        match *self {
            Region::Plain { start, .. }
            | Region::Quoted { start, .. }
            | Region::Block { start, .. } => start,
        }
    }

    fn end(&self) -> usize {
        match *self {
            Region::Plain { end, .. } | Region::Quoted { end, .. } => end,
            Region::Block { content_end, .. } => content_end,
        }
    }
}

pub(crate) fn is_break(c: char) -> bool {
    matches!(c, '\r' | '\n' | '\u{85}' | '\u{2028}' | '\u{2029}')
}

/// The PyYAML side of one load: the scalars seen so far (only when the text
/// holds a tab) and the text as chars (built only when needed).
struct PyScan<'a> {
    text: &'a str,
    has_tab: bool,
    /// The char index just past the outermost flow collection checked
    /// against PyYAML's reading.
    flow_until: usize,
    /// PyYAML's reading of the flow collection being read, and how many of
    /// its events `saphyr-parser`'s events have matched.
    flow_events: Option<(crate::yaml_flow::FlowRead, usize)>,
    chars: Option<Vec<char>>,
    regions: Vec<Region>,
    /// A table could not grow while the call's room was armed
    /// ([`out_of_memory`]): the load stops with that error, building
    /// nothing more (not even the char table its tab check would need, the
    /// table that may be what could not grow; Tools#336).
    out_of_memory: bool,
    /// The room for building the document, once counted.
    rest: Option<usize>,
}

impl<'a> PyScan<'a> {
    /// Whether the empty key at char index `at` is a `:` with no key before
    /// it in the block context: on its line, only spaces and block
    /// indicators (`- `, `? `, `: `) precede it. PyYAML's scanner then emits
    /// a VALUE with no KEY, which starts a block mapping its parser refuses
    /// ("expected <block end>, but found ':'"). A `:` after a key's own `:`
    /// (`a: : b`) is instead the scanner's "mapping values are not allowed
    /// here", so text before the indicators means no. The one `:` PyYAML
    /// pairs with a `?` is at the `?`'s column on a later line, where no key
    /// is expected.
    fn empty_block_key(&mut self, at: usize) -> bool {
        let text = self.text;
        let chars = self.chars.get_or_insert_with(|| text.chars().collect());
        if chars.get(at) != Some(&':') {
            return false;
        }
        let mut i = at;
        let mut indicator = at;
        while i > 0 {
            match chars[i - 1] {
                ' ' => i -= 1,
                '\n' | '\r' => return true,
                // An indicator is followed by a space.
                '-' | '?' | ':' if i < indicator => {
                    i -= 1;
                    indicator = i;
                }
                _ => return false,
            }
        }
        true
    }

    fn new(text: &'a str) -> PyScan<'a> {
        PyScan {
            text,
            has_tab: text.contains('\t'),
            flow_until: 0,
            flow_events: None,
            chars: None,
            regions: Vec::new(),
            out_of_memory: false,
            rest: None,
        }
    }

    /// Match one of `saphyr-parser`'s events with PyYAML's for the flow
    /// collection being read; refuse the collection where they differ.
    fn flow_event(
        &mut self,
        event: crate::yaml_flow::FlowEvent,
        line: Option<u64>,
    ) -> Result<(), LoadError> {
        let Some((read, matched)) = &mut self.flow_events else {
            return Ok(());
        };
        // Past PyYAML's events where it stopped at an anchor, alias or tag,
        // an event reaching this point carries none: PyYAML refuses, this
        // load would not.
        if !read.events.get(*matched).is_some_and(|e| e.same(&event)) {
            return Err(fail(Code::YamlSyntax, FLOW_VALUE_MESSAGE, line));
        }
        *matched += 1;
        // Events cut at the first node past the limit (`truncated`) stay:
        // a later event reaching this point is not a node (the loader fails
        // a node past the limit before comparing it), so it is refused, as
        // it was against PyYAML's next event, that node.
        if *matched == read.events.len() && !read.stopped && !read.truncated {
            self.flow_events = None;
        }
        Ok(())
    }

    fn chars(&mut self) -> &[char] {
        debug_assert!(
            !self.out_of_memory,
            "no char table is built after a table could not grow"
        );
        if self.chars.is_none() {
            self.chars = Some(self.text.chars().collect());
        }
        self.chars.as_deref().expect("just built")
    }

    /// With the call's room armed, reserve again what building the document
    /// takes ([`crate::combine::text_room`], counted once).
    fn reserve_rest(&mut self, nodes: u64, line: Option<u64>) -> Result<(), LoadError> {
        let text = self.text;
        let rest = &mut self.rest;
        if crate::combine::room::schema_fits(|| {
            Some(*rest.get_or_insert_with(|| crate::combine::text_room(text, nodes)))
        }) {
            return Ok(());
        }
        self.out_of_memory = true;
        Err(out_of_memory(self.rest.unwrap_or(0), line))
    }

    /// Build [`PyScan::chars`] (4 bytes a char of the whole text) if it is
    /// not built yet, before a flow collection is checked: while the call's
    /// room is armed ([`crate::combine::room::fallible_growth`]) fallibly,
    /// with the allocations `collect` makes (an initial capacity from the
    /// iterator's lower bound, then the growth `extend` makes), so a read
    /// that fits is laid out as before (Tools#336); otherwise as
    /// [`PyScan::chars`] builds it.
    fn try_chars(&mut self, line: Option<u64>) -> Result<(), LoadError> {
        if self.chars.is_some() || !crate::combine::room::fallible_growth() {
            return Ok(());
        }
        let refused = |scan: &mut Self, bytes: usize| {
            scan.out_of_memory = true;
            out_of_memory(bytes.saturating_mul(4), line)
        };
        let text = self.text;
        let mut iter = text.chars();
        let mut chars = Vec::new();
        if let Some(first) = iter.next() {
            let initial = iter.size_hint().0.saturating_add(1).max(4);
            if crate::yaml_flow::refuse::growth() || chars.try_reserve_exact(initial).is_err() {
                return Err(refused(self, initial));
            }
            chars.push(first);
            while let Some(c) = iter.next() {
                if chars.len() == chars.capacity() {
                    let more = iter.size_hint().0.saturating_add(1);
                    if crate::yaml_flow::refuse::growth() || chars.try_reserve(more).is_err() {
                        return Err(refused(self, chars.len().saturating_add(more)));
                    }
                }
                chars.push(c);
            }
        }
        self.chars = Some(chars);
        Ok(())
    }

    /// Record a scalar; for a block scalar that PyYAML reads differently,
    /// return PyYAML's value.
    fn scalar(
        &mut self,
        value: &str,
        style: ScalarStyle,
        span: &Span,
        starts: &[(usize, usize, bool)],
    ) -> Option<String> {
        let (start, end) = (span.start.index(), span.end.index());
        match style {
            ScalarStyle::Plain => {
                if self.has_tab {
                    self.regions.push(Region::Plain { start, end });
                }
                None
            }
            ScalarStyle::SingleQuoted | ScalarStyle::DoubleQuoted => {
                if self.has_tab {
                    // saphyr's span runs on over trailing white space; the
                    // scalar ends after its closing quote.
                    let end = closing_quote(self.chars(), start).unwrap_or(end);
                    self.regions.push(Region::Quoted { start, end });
                }
                None
            }
            ScalarStyle::Literal | ScalarStyle::Folded => {
                let unterminated = !self.text.is_empty() && !self.text.ends_with(is_break);
                let at_end = unterminated && end == self.chars().len();
                if !self.has_tab && !at_end {
                    return None;
                }
                let parent = self.parent_indent(starts);
                let column = span.start.col();
                let chars = self.chars();
                let read = pyyaml_block_scalar(chars, start, column, parent);
                if self.has_tab {
                    self.regions.push(match &read {
                        Ok(block) => Region::Block {
                            start,
                            indicators_end: block.indicators_end,
                            eol: block.eol,
                            content_end: block.content_end,
                        },
                        Err(indicators_end) => Region::Block {
                            start,
                            indicators_end: *indicators_end,
                            eol: usize::MAX,
                            content_end: usize::MAX,
                        },
                    });
                }
                match read {
                    Ok(block) if at_end && block.value != value => Some(block.value),
                    _ => None,
                }
            }
        }
    }

    /// PyYAML's `Scanner.indent` inside the open collections: the column of
    /// the innermost block collection, or -1. saphyr starts a collection's
    /// span at its first key or `-`, except an indentless sequence (a
    /// mapping value whose `-` is at the mapping's column), whose span starts
    /// at its first entry's content; its `-` is then found before the span
    /// on the same line. (Any other sequence inside a mapping starts its
    /// line.)
    fn parent_indent(&mut self, starts: &[(usize, usize, bool)]) -> isize {
        parent_indent(self.chars(), starts)
    }

    /// The start of the token after the one at `at` (approximated as the
    /// next run of non-blank chars).
    fn after_token(&mut self, at: usize) -> usize {
        let chars = self.chars();
        let mut i = at;
        while chars
            .get(i)
            .is_some_and(|&c| c != ' ' && c != '\t' && !is_break(c))
        {
            i += 1;
        }
        self.next_token(i)
    }

    /// The index of the line break ending the line that holds `at`.
    fn line_end(&mut self, at: usize) -> usize {
        let chars = self.chars();
        (at..chars.len())
            .find(|&i| is_break(chars[i]))
            .unwrap_or(chars.len())
    }

    /// PyYAML's message for a block-scalar header it refuses, the indicator
    /// at `at` (`scan_block_scalar_indicators` and `_ignored_line`).
    fn block_header_error(&mut self, at: usize) -> Option<String> {
        let chars = self.chars();
        if !matches!(chars.get(at), Some('|' | '>')) {
            return None;
        }
        let peek = |i: usize| chars.get(i).copied().unwrap_or('\0');
        let breakz = |c: char| c == '\0' || is_break(c);
        let mut i = at + 1;
        let zero = "expected indentation indicator in the range 1-9, but found 0";
        match peek(i) {
            '+' | '-' => {
                i += 1;
                if peek(i) == '0' {
                    return Some(zero.to_owned());
                }
                if peek(i).is_ascii_digit() {
                    i += 1;
                }
            }
            '0' => return Some(zero.to_owned()),
            c if c.is_ascii_digit() => {
                i += 1;
                if matches!(peek(i), '+' | '-') {
                    i += 1;
                }
            }
            _ => {}
        }
        let found = |c: char| py_repr(&c.to_string());
        if !(peek(i) == ' ' || breakz(peek(i))) {
            return Some(format!(
                "expected chomping or indentation indicators, but found {}",
                found(peek(i))
            ));
        }
        while peek(i) == ' ' {
            i += 1;
        }
        if peek(i) == '#' {
            while !breakz(peek(i)) {
                i += 1;
            }
        }
        if !breakz(peek(i)) {
            return Some(format!(
                "expected a comment or a line break, but found {}",
                found(peek(i))
            ));
        }
        None
    }

    /// The first char at or after `from` that starts a token: white space,
    /// line breaks and comments skipped.
    fn next_token(&mut self, from: usize) -> usize {
        if !self.has_tab {
            return from;
        }
        let chars = self.chars();
        let mut i = from;
        while let Some(&c) = chars.get(i) {
            if c == ' ' || c == '\t' || is_break(c) {
                i += 1;
            } else if c == '#' {
                while chars.get(i).is_some_and(|c| !is_break(*c)) {
                    i += 1;
                }
            } else {
                break;
            }
        }
        i
    }

    /// The error PyYAML raises for the first tab before `limit` that it
    /// refuses: one outside quoted scalars, block-scalar content and
    /// comments.
    fn tab_error(&mut self, limit: usize) -> Option<LoadError> {
        if !self.has_tab {
            return None;
        }
        self.chars();
        let chars = self.chars.as_deref().expect("built");
        let regions = &self.regions;
        let mut next = 0;
        let mut comment = false;
        let mut previous: Option<char> = None;
        let mut line: u64 = 1;
        for (i, &c) in chars.iter().enumerate().take(limit) {
            if is_break(c) {
                if !(c == '\r' && chars.get(i + 1) == Some(&'\n')) {
                    line += 1;
                }
                comment = false;
                previous = Some(c);
                continue;
            }
            while next < regions.len() && regions[next].end() <= i {
                next += 1;
            }
            let region = regions.get(next).filter(|r| r.start() <= i);
            if comment {
                previous = Some(c);
                continue;
            }
            let refused = |message: &str| Some(fail(Code::YamlSyntax, message, Some(line)));
            match region {
                None => {
                    if c == '#' {
                        comment = true;
                    } else if c == '\t' {
                        return refused("found character '\\t' that cannot start any token");
                    }
                }
                Some(Region::Plain { .. }) => {
                    if c == '\t' {
                        return refused("found character '\\t' that cannot start any token");
                    }
                }
                Some(Region::Quoted { .. }) => {}
                Some(&Region::Block {
                    indicators_end,
                    eol,
                    ..
                }) => {
                    if (indicators_end..eol).contains(&i) {
                        if c == '#' && previous == Some(' ') {
                            comment = true;
                        } else if c == '\t' {
                            return refused(if i == indicators_end {
                                "expected chomping or indentation indicators, but found '\\t'"
                            } else {
                                "expected a comment or a line break, but found '\\t'"
                            });
                        }
                    }
                }
            }
            previous = Some(c);
        }
        None
    }
}

/// PyYAML's `Scanner.indent` inside the open collections `starts` (each the
/// char index and column where saphyr starts it, and whether it is a
/// sequence inside a mapping): see `PyScan::parent_indent`.
pub(crate) fn parent_indent(chars: &[char], starts: &[(usize, usize, bool)]) -> isize {
    starts
        .iter()
        .map(|&(index, column, sequence_in_mapping)| {
            if !sequence_in_mapping {
                return column as isize;
            }
            let mut back = 1;
            while back <= column && chars[index - back] == ' ' {
                back += 1;
            }
            if back <= column && chars[index - back] == '-' {
                (column - back) as isize
            } else {
                column as isize
            }
        })
        .max()
        .unwrap_or(-1)
}

/// The index after the closing quote of the quoted scalar at `start`.
pub(crate) fn closing_quote(chars: &[char], start: usize) -> Option<usize> {
    let quote = *chars.get(start)?;
    let mut i = start + 1;
    while let Some(&c) = chars.get(i) {
        if quote == '"' && c == '\\' {
            i += 2;
        } else if c == quote {
            if quote == '\'' && chars.get(i + 1) == Some(&'\'') {
                i += 2;
            } else {
                return Some(i + 1);
            }
        } else {
            i += 1;
        }
    }
    None
}

/// A block scalar as PyYAML reads it.
pub(crate) struct BlockScalar {
    pub(crate) value: String,
    pub(crate) indicators_end: usize,
    pub(crate) eol: usize,
    pub(crate) content_end: usize,
}

/// A port of PyYAML 6.0.4's `Scanner.scan_block_scalar` (with
/// `scan_block_scalar_indicators`, `_ignored_line`, `_indentation`,
/// `_breaks` and `scan_line_break`), from the indicator at `at` (column
/// `column`) with the scanner's block indentation `parent`. A header PyYAML
/// refuses gives `Err` with the end of the indicators.
pub(crate) fn pyyaml_block_scalar(
    chars: &[char],
    at: usize,
    column: usize,
    parent: isize,
) -> Result<BlockScalar, usize> {
    struct Reader<'c> {
        chars: &'c [char],
        i: usize,
        column: usize,
    }
    impl Reader<'_> {
        fn peek(&self) -> char {
            self.chars.get(self.i).copied().unwrap_or('\0')
        }
        fn forward(&mut self) {
            let c = self.peek();
            self.i += 1;
            if c == '\n'
                || matches!(c, '\u{85}' | '\u{2028}' | '\u{2029}')
                || (c == '\r' && self.peek() != '\n')
            {
                self.column = 0;
            } else if c != '\u{feff}' {
                self.column += 1;
            }
        }
        fn line_break(&mut self) -> &'static str {
            match self.peek() {
                '\r' | '\n' | '\u{85}' => {
                    if self.peek() == '\r' && self.chars.get(self.i + 1) == Some(&'\n') {
                        self.forward();
                    }
                    self.forward();
                    "\n"
                }
                '\u{2028}' => {
                    self.forward();
                    "\u{2028}"
                }
                '\u{2029}' => {
                    self.forward();
                    "\u{2029}"
                }
                _ => "",
            }
        }
        fn breaks(&mut self, indent: usize) -> Vec<&'static str> {
            let mut chunks = Vec::new();
            while self.column < indent && self.peek() == ' ' {
                self.forward();
            }
            while is_break(self.peek()) {
                chunks.push(self.line_break());
                while self.column < indent && self.peek() == ' ' {
                    self.forward();
                }
            }
            chunks
        }
    }
    let breakz = |c: char| c == '\0' || is_break(c);
    let mut r = Reader {
        chars,
        i: at,
        column,
    };
    let folded = r.peek() == '>';
    r.forward();
    let mut chomping: Option<bool> = None;
    let mut increment: Option<usize> = None;
    let digit = |c: char| c.to_digit(10).map(|d| d as usize);
    match r.peek() {
        c @ ('+' | '-') => {
            chomping = Some(c == '+');
            r.forward();
            if let Some(d) = digit(r.peek()) {
                if d == 0 {
                    return Err(r.i);
                }
                increment = Some(d);
                r.forward();
            }
        }
        c if digit(c).is_some() => {
            let d = digit(c).expect("a digit");
            if d == 0 {
                return Err(r.i);
            }
            increment = Some(d);
            r.forward();
            if let c @ ('+' | '-') = r.peek() {
                chomping = Some(c == '+');
                r.forward();
            }
        }
        _ => {}
    }
    let indicators_end = r.i;
    if !(r.peek() == ' ' || breakz(r.peek())) {
        return Err(indicators_end);
    }
    while r.peek() == ' ' {
        r.forward();
    }
    if r.peek() == '#' {
        while !breakz(r.peek()) {
            r.forward();
        }
    }
    if !breakz(r.peek()) {
        return Err(indicators_end);
    }
    let eol = r.i;
    r.line_break();
    let min_indent = (parent + 1).max(1) as usize;
    let (mut breaks, indent) = match increment {
        Some(increment) => {
            let indent = min_indent + increment - 1;
            (r.breaks(indent), indent)
        }
        None => {
            let mut chunks = Vec::new();
            let mut max_indent = 0;
            while r.peek() == ' ' || is_break(r.peek()) {
                if r.peek() == ' ' {
                    r.forward();
                    max_indent = max_indent.max(r.column);
                } else {
                    chunks.push(r.line_break());
                }
            }
            (chunks, min_indent.max(max_indent))
        }
    };
    let mut value = String::new();
    let mut line_break = "";
    let mut content_end = eol;
    while r.column == indent && r.peek() != '\0' {
        value.extend(breaks.iter().copied());
        let leading_non_space = !matches!(r.peek(), ' ' | '\t');
        while !breakz(r.peek()) {
            value.push(r.peek());
            r.forward();
        }
        content_end = r.i;
        line_break = r.line_break();
        breaks = r.breaks(indent);
        if r.column == indent && r.peek() != '\0' {
            if folded && line_break == "\n" && leading_non_space && !matches!(r.peek(), ' ' | '\t')
            {
                if breaks.is_empty() {
                    value.push(' ');
                }
            } else {
                value.push_str(line_break);
            }
        } else {
            break;
        }
    }
    if chomping != Some(false) {
        value.push_str(line_break);
    }
    if chomping == Some(true) {
        value.extend(breaks.iter().copied());
    }
    Ok(BlockScalar {
        value,
        indicators_end,
        eol,
        content_end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_queue_room_counts_the_longest_collection_that_may_be_a_key() {
        let list = |n: usize| format!("[{}]", vec!["a"; n].join(","));
        let long = list(1000);
        // Where no key can start, or with no collection at all: nothing.
        let field = format!("a: {long}");
        for text in ["", "a: 1\nb: x[1]\n", "a: ['1', 2]\n", &field] {
            assert_eq!(queue_room(text), 0, "{text}");
        }
        // 1,000 items: 1,000 scalars and 1,001 delimiters.
        let room = queue_room(&long);
        assert!(room >= 2001 * QUEUED_TOKEN, "{room}");
        for before in [
            "  ",
            "- ",
            "- - ",
            "? ",
            "&a ",
            "!t ",
            "--- ",
            "a:\n  ",
            "[1]\n",
            "a: [1, ",
            "a: {b: [2], c: ",
            "a: &b [",
            "a: ['\"', ",
            "a: x\rb: [",
        ] {
            let text = format!("{before}{long}\n[1, 2]\n");
            let found = queue_room(&text);
            assert!(found >= room && found < room + 2000, "{before}: {found}");
        }
        // Many short ones cost as one; a quote may hide a bracket.
        assert!(queue_room(&"- [1, 2]\n".repeat(1000)) < 1 << 16);
        assert!(queue_room(&"a: [[1, 2]]\n".repeat(1000)) < 1 << 16);
        assert!(queue_room(&format!("[\"]\", {}", &long[1..])) >= room);
        assert!(queue_room(&format!("[{}", "a: b, ".repeat(1000))) >= 4000 * QUEUED_TOKEN);
    }

    const LIMITS: YamlLimits = YamlLimits {
        nodes: 20_000,
        depth: 64,
        scalar_bytes: 1 << 20,
    };

    fn ok(text: &str) -> Value {
        load(text, LIMITS).unwrap().value.unwrap()
    }

    fn err(text: &str) -> Code {
        load(text, LIMITS).unwrap_err().code
    }

    #[test]
    fn portable_types() {
        let v = ok("a: 1\nb: 1.10\nc: true\nd: ~\ne: 2024-01-01\nf: 0x1F\ng: hello\nh:\n");
        assert_eq!(
            v.get("a"),
            Some(&Value::Number(Number::parse_int("1").unwrap()))
        );
        match v.get("b") {
            Some(Value::Number(n)) => {
                assert_eq!((n.lexeme(), n.canonical().as_str()), ("1.10", "1.1"))
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(v.get("c"), Some(&Value::Bool(true)));
        assert_eq!(v.get("d"), Some(&Value::Null));
        assert_eq!(v.get("e"), Some(&Value::String("2024-01-01".into())));
        assert!(matches!(v.get("f"), Some(Value::Number(n)) if n.canonical() == "31"));
        assert_eq!(v.get("h"), Some(&Value::Null));
    }

    #[test]
    fn non_portable_scalars() {
        for text in [
            "a: yes", "a: on", "a: 012", "a: 1e5", "a: 1_000", "a: 0o17", "a: y", "a: =",
        ] {
            assert_eq!(err(text), Code::R12NonPortable, "{text}");
        }
    }

    // The public portable-classification API for language wrappers: the same
    // decisions the loader enforces, reachable per scalar without parsing a
    // document.
    #[test]
    fn portable_plain_tag_public_surface() {
        let tag = |t: &str| portable_plain_tag(t).map(|g| g.as_str());
        // agree under both versions -> the portable tag
        assert_eq!(tag("true"), Some("bool"));
        assert_eq!(tag("FALSE"), Some("bool"));
        assert_eq!(tag("null"), Some("null"));
        assert_eq!(tag("~"), Some("null"));
        assert_eq!(tag(""), Some("null"));
        assert_eq!(tag("10"), Some("int"));
        assert_eq!(tag("-41.5"), Some("float"));
        assert_eq!(tag("plain text"), Some("str"));
        assert_eq!(tag("2026-01-02"), Some("str")); // timestamps stay strings
        // 1.1 vs 1.2 disagree -> None (R12 refusal)
        assert_eq!(tag("yes"), None);
        assert_eq!(tag("on"), None);
        assert_eq!(tag("y"), None);
        assert_eq!(tag("n"), None);
        assert_eq!(tag("1e5"), None);
        assert_eq!(tag("1_000"), None);
        assert_eq!(tag("0o17"), None);
        assert_eq!(tag("="), None);
        assert_eq!(tag("<<"), None);
        // leading-zero integers: 1.1 reads octal -> None though 1.2 reads int
        assert_eq!(tag("012"), None);
        assert_eq!(tag("017"), None);
        assert_eq!(tag("-012"), None); // signed: the guard skips the sign
        assert_eq!(tag("+007"), None);
        assert_eq!(tag("00"), None);
        assert_eq!(tag("0"), Some("int")); // a lone zero is not octal
        // 0b is binary under 1.1 and a string under 1.2
        assert_eq!(tag("0b1"), None);
        // floats without a leading digit, and infinity, agree as float
        assert_eq!(tag(".5"), Some("float"));
        assert_eq!(tag(".inf"), Some("float"));
        // a hex scalar resolves the same under both versions (stays portable)
        assert_eq!(tag("0x1f"), Some("int"));
        // an upper-case 0X is not hex under either version: a string in both
        assert_eq!(tag("0X1f"), Some("str"));
    }

    #[test]
    fn r8_and_tags() {
        assert_eq!(err("a: 1\na: 2"), Code::R8DuplicateKey);
        assert_eq!(err("a: &x 1\nb: *x"), Code::R8AnchorAlias);
        assert_eq!(err("a: !!str 1"), Code::R12Tag);
        assert_eq!(err("<<: {a: 1}"), Code::R8MergeKey);
        assert_eq!(err("--- \na: 1"), Code::R12Directive);
        assert_eq!(err("%YAML 1.2\n---\na: 1"), Code::R12Directive);
        assert_eq!(err("1: a"), Code::InputNotObject);
    }

    #[test]
    fn non_finite_is_reported_with_path() {
        let loaded = load("a:\n  b: [1, .inf]\n", LIMITS).unwrap();
        assert_eq!(loaded.non_finite.unwrap().0, "a.b[1]");
        let loaded = load("x: 1.8e+308\n", LIMITS).unwrap();
        assert_eq!(loaded.non_finite.unwrap().0, "x");
    }

    #[test]
    fn limits() {
        let deep = format!("{}1{}", "[".repeat(64), "]".repeat(64));
        assert_eq!(err(&deep), Code::LimitYamlDepth);
        let ok_depth = format!("{}1{}", "[".repeat(63), "]".repeat(63));
        assert!(load(&ok_depth, LIMITS).is_ok());
        // The PyYAML flow check stops following nesting past its own bound
        // and refuses what it did not check (inexactly), rather than
        // overflowing the stack or reading it unchecked.
        let roomy = YamlLimits {
            depth: 2_000,
            ..LIMITS
        };
        let deepest = format!("a: {}{}", "[".repeat(100_000), "]".repeat(100_000));
        for limits in [LIMITS, roomy] {
            let e = load(&deepest, limits).unwrap_err();
            assert_eq!(
                (e.code, e.message.as_str()),
                (Code::YamlSyntax, FLOW_MESSAGE)
            );
        }
        let checked = format!("a: {}1{}", "[".repeat(250), "]".repeat(250));
        assert!(load(&checked, roomy).is_ok());
        let small = YamlLimits { nodes: 3, ..LIMITS };
        assert_eq!(
            load("a: 1\nb: 2", small).unwrap_err().code,
            Code::LimitYamlNodes
        );
    }

    fn value_of(text: &str) -> Value {
        match ok(text) {
            Value::Object(items) => items.into_iter().next().unwrap().1,
            other => other,
        }
    }

    /// PyYAML refuses a tab outside quoted scalars, block-scalar content and
    /// comments (Tools#214 W2 review).
    #[test]
    fn tabs_follow_pyyaml() {
        let token = "found character '\\t' that cannot start any token";
        for (text, message) in [
            ("version: 0.0.1\t", token),
            ("version: 0.0.1\t\n", token),
            ("x-adv: foo\t\n", token),
            ("key:\tvalue\n", token),
            ("x: a\tb\n", token),
            ("x: a \tb\n", token),
            ("x: \"a\"\t\n", token),
            ("x: 'a'\t\n", token),
            ("x: 1\t# c\n", token),
            ("x: [a,\tb]\n", token),
            ("x\t: 1\n", token),
            ("-\ta\n", token),
            ("x: 1\n\t", token),
            ("x: 1\n\t\ny: 2\n", token),
            ("x:\n\t- a\n", token),
            ("x: |\n\ta\n", token),
            ("x: a\n  \tb\n", token),
            // R12 would refuse `yes`, but PyYAML's scanner meets the tab first.
            ("x: yes\t\n", token),
            (
                "x: |\t\n  a\n",
                "expected chomping or indentation indicators, but found '\\t'",
            ),
            (
                "x: |-\t\n  a\n",
                "expected chomping or indentation indicators, but found '\\t'",
            ),
            (
                "x: | \t# c\n  a\n",
                "expected a comment or a line break, but found '\\t'",
            ),
        ] {
            let error = load(text, LIMITS).unwrap_err();
            assert_eq!(error.code, Code::YamlSyntax, "{text:?}");
            assert_eq!(error.message, message, "{text:?}");
        }
        for (text, expected) in [
            (
                "x: 1 #\tc\n",
                Value::Number(Number::parse_int("1").unwrap()),
            ),
            (
                "#\tc\nx: 1\n",
                Value::Number(Number::parse_int("1").unwrap()),
            ),
            ("x: \"a\tb\"\n", Value::String("a\tb".into())),
            ("x: 'a\tb'   \n", Value::String("a\tb".into())),
            ("x: |\n  a\tb\n", Value::String("a\tb\n".into())),
            ("x: |\n  \ta\n", Value::String("\ta\n".into())),
            ("x: | # \tc\n  a\n", Value::String("a\n".into())),
        ] {
            assert_eq!(value_of(text), expected, "{text:?}");
        }
    }

    /// A block scalar running to the end of a text without a final line
    /// break has none in PyYAML, as at the end of every FHR header.
    #[test]
    fn block_scalar_at_the_end_of_the_text() {
        for (text, expected) in [
            ("x-blk: |\n  line one\n  line two", "line one\nline two"),
            ("x-blk: |\n  line one\n  line two\n", "line one\nline two\n"),
            ("x-blk: >\n  line one\n  line two", "line one line two"),
            ("x-blk: >\n  line one\n  line two\n", "line one line two\n"),
            ("x-blk: |+\n  line one\n  line two", "line one\nline two"),
            ("x-blk: |+\n  a\n\n  ", "a\n\n"),
            ("x-blk: |-\n  line one\n  line two", "line one\nline two"),
            ("x-blk: |\n  a\n  ", "a\n"),
            ("x-blk: |+\n  a\n  ", "a\n"),
            ("x-blk: |\n  a\n     ", "a\n   "),
            ("x-blk: |2\n   a", " a"),
            ("x-blk: |\n  a\n  # not a comment", "a\n# not a comment"),
            ("x-blk: |", ""),
            ("x-blk: |+\n", ""),
        ] {
            assert_eq!(value_of(text), Value::String(expected.into()), "{text:?}");
        }
        // Nested: the indentation comes from the enclosing collections.
        let nested = ok("a:\n- k: |\n    v\n- - x\n- |\n  e\n  f");
        let Value::Object(items) = nested else {
            panic!()
        };
        let Value::Array(entries) = &items[0].1 else {
            panic!()
        };
        assert_eq!(entries[2], Value::String("e\nf".into()));
        assert_eq!(
            entries[0],
            Value::Object(vec![("k".into(), Value::String("v\n".into()))])
        );
    }

    /// The YAML 1.1 float pattern is PyYAML 6.0.4's `\.[0-9][0-9_]*`, so
    /// `._`, `.__`, `._1` and `._e+1` are strings, not non-portable.
    #[test]
    fn yaml11_float_is_pyyaml_6() {
        for text in ["._", ".__", "._1", "._e+1", "._5"] {
            assert_eq!(
                value_of(&format!("x: {text}\n")),
                Value::String(text.into()),
                "{text}"
            );
        }
        assert!(matches!(value_of("x: .5\n"), Value::Number(_)));
        assert_eq!(err("x: .5_\n"), Code::R12NonPortable);
    }

    #[test]
    fn duplicate_keys_compare_as_python_dict_keys() {
        // Each checked against the reference's loader (PyYAML 6.0).
        for duplicate in [
            "x: {0.99999999999999999999: 1, 1: 2}",
            "x: {.nan: 1, .nan: 2}",
            "x: {9007199254740993.0: 1, 9007199254740992.0: 2}",
            "x: {1.0e+400: 1, 2.0e+400: 2}",
            "x: {.inf: 1, 1.0e+400: 2}",
            "x: {0.0: 1, -0.0: 2}",
            "x: {true: 1, 1: 2}",
            "x: {1: 1, 1.0: 2}",
            "x: {0x10: 1, 16: 2}",
        ] {
            assert_eq!(err(duplicate), Code::R8DuplicateKey, "{duplicate:?}");
        }
        for distinct in [
            "x: {9007199254740993: 1, 9007199254740992.0: 2}",
            "x: {.inf: 1, -.inf: 2}",
            "x: {0.1: 1, 0.2: 2}",
        ] {
            assert_eq!(err(distinct), Code::InputNotObject, "{distinct:?}");
        }
    }

    /// Review of #280 (second round): the duplicate check is one hash lookup
    /// per key, not a comparison with every earlier key.
    #[test]
    fn duplicate_key_check_is_linear() {
        let roomy = YamlLimits {
            nodes: 1_000_000,
            depth: 16,
            scalar_bytes: 1 << 20,
        };
        let floats: String = (0..5_000).map(|i| format!("  {i}.5: 1\n")).collect();
        let strings: String = (0..20_000).map(|i| format!("  k{i}: 1\n")).collect();
        for (text, code) in [
            (format!("x:\n{floats}"), Code::InputNotObject),
            (format!("x:\n{strings}"), Code::InputNotObject),
            (format!("x:\n{floats}  4999.5: 2\n"), Code::R8DuplicateKey),
        ] {
            let started = std::time::Instant::now();
            let result = load(&text, roomy);
            let elapsed = started.elapsed();
            match result {
                Ok(_) => assert_eq!(code, Code::InputNotObject, "loaded"),
                Err(e) => assert_eq!(e.code, code),
            }
            // About 10 ms in a release build; quadratic took minutes.
            assert!(elapsed < std::time::Duration::from_secs(5), "{elapsed:?}");
        }
    }

    #[test]
    fn key_errors_follow_the_reference_order() {
        let message = |text: &str| {
            load(
                text,
                YamlLimits {
                    nodes: 100,
                    depth: 16,
                    scalar_bytes: 1000,
                },
            )
            .unwrap_err()
            .message
        };
        assert_eq!(
            message("x: {1: 2}\n1: w"),
            "FHR metadata must be an object with string keys"
        );
        assert_eq!(
            message("- {1: 2}"),
            "FHR metadata must be an object with string keys"
        );
        assert_eq!(
            message("x: {1: 2}\nz: w"),
            "Metadata object keys must be strings"
        );
    }

    #[test]
    fn flow_collections_pyyaml_reads() {
        for text in [
            "x:\n- []",
            "x:\n- {}",
            "x: [[], {}]",
            "x: {a: [], b: {}}",
            "x: [a, [b, {c: d}]]",
        ] {
            assert!(
                load(text, LIMITS).is_ok(),
                "{text:?}: {:?}",
                load(text, LIMITS).err()
            );
        }
    }

    #[test]
    fn pyyaml_reader_refusals() {
        for c in [
            '\u{1}', '\u{b}', '\u{1f}', '\u{7f}', '\u{80}', '\u{9f}', '\u{fffe}', '\u{ffff}',
        ] {
            let e = load(&format!("a: x{c}"), LIMITS).unwrap_err();
            assert_eq!(
                e.message,
                format!(
                    "unacceptable character #x{:04x}: special characters are not allowed",
                    u32::from(c)
                )
            );
        }
        for ok in ["a: \u{85}x", "a: \u{a0}", "a: \u{feff}"] {
            assert!(pyyaml_unprintable(ok).is_none(), "{ok:?}");
        }
        for text in [
            "...\na: b",
            "... \na: b",
            "... #c\na: b",
            "# c\n\n...\na: b",
        ] {
            let e = load(text, LIMITS).unwrap_err();
            assert_eq!(
                e.message, "expected the node content, but found '<document end>'",
                "{text:?}"
            );
        }
        assert!(load("a: b\n...\n", LIMITS).is_ok());
        assert!(load("....: b", LIMITS).is_ok());
        // Review of #280 (second round): a `:` after a block indicator has
        // no key either. Each checked against PyYAML 6.
        for text in [
            ": a",
            "a: 1\n: b",
            "x:\n- : a",
            "x:\n- :",
            "x:\n- - : a",
            "x:\n  ? a\n  : : b",
            "x: \n  k:\n  - : a",
        ] {
            let e = load(text, LIMITS).unwrap_err();
            assert_eq!(e.message, "expected <block end>, but found ':'", "{text:?}");
        }
        // A `:` at its `?`'s column is that key's value, and `- ` before a
        // key is an ordinary sequence entry.
        for text in ["x:\n  ? a\n  : b", "x:\n- a: b", "x:\n- ? a\n  : b"] {
            assert!(load(text, LIMITS).is_ok(), "{text:?}");
        }
        for text in ["a: : b", "a:\n  b: : c"] {
            let e = load(text, LIMITS).unwrap_err();
            assert_ne!(e.message, EMPTY_KEY_MESSAGE, "{text:?}");
        }
        // `? : a` makes a mapping key, refused (inexactly) as unhashable.
        for text in ["x:\n  ? : a", "x:\n- ? : a"] {
            assert!(load(text, LIMITS).is_err(), "{text:?}");
        }
        assert_eq!(
            load("~: a", LIMITS).unwrap_err().message,
            "FHR metadata must be an object with string keys"
        );
    }

    /// Tools#336: while the call's room is armed (Wasm), the check of a
    /// flow collection builds its char table and grows its own tables
    /// fallibly; each that cannot grow stops the load with a refusal and
    /// records the failure in the room (the call then reports its
    /// out-of-memory error), never an abort. With memory enough the load
    /// is unchanged, armed or not.
    /// After a failed growth nothing more is built (`PyScan::chars`
    /// asserts it in debug builds).
    #[test]
    fn a_flow_check_that_runs_out_of_memory_faults_the_armed_room() {
        use crate::combine::room;
        use crate::yaml_flow::refuse::refusing;
        // A small node limit keeps each refused growth's load short (every
        // scalar's text and copies grow fallibly too).
        const LIMITS: YamlLimits = YamlLimits {
            nodes: 300,
            ..self::LIMITS
        };
        for text in [
            format!("a: 1\nx: [{}1]\n", "1, ".repeat(600)),
            format!(
                "a: 1\nx: {{{}k: v}}\n",
                (0..400).map(|i| format!("k{i}: v, ")).collect::<String>()
            ),
            format!("a: [1, 2]\nx: [{}a]\n", "a: b, ".repeat(400)),
            // A tab: the load's error path checks tabs against the char
            // table, which it must not build after a growth failed (the
            // table may be what could not grow; review of #339).
            format!("a: 1 #\tc\nx: [{}1]\n", "1, ".repeat(600)),
        ] {
            let reference = format!("{:?}", load(&text, LIMITS));
            assert!(reference.contains("LimitYamlNodes"), "{reference}");
            let growths = {
                let armed = room::arm_for_test();
                let (got, growths) = refusing(0, || load(&text, LIMITS));
                assert_eq!(format!("{got:?}"), reference);
                assert_eq!(armed.fault(), None);
                // The char table, then each collection's tokens and events
                // (`[1, 2]` first in one), each by doubling.
                assert!(growths > 2 * 10, "{growths}");
                growths
            };
            for nth in 1..=growths {
                let armed = room::arm_for_test();
                let (got, _) = refusing(nth, || load(&text, LIMITS));
                let error = got.unwrap_err();
                assert_eq!(error.code, Code::YamlSyntax, "{nth}");
                assert!(
                    error.message.starts_with("memory ran out"),
                    "{nth}: {}",
                    error.message
                );
                assert!(armed.fault().is_some_and(|bytes| bytes > 0), "{nth}");
            }
            // Not armed (natively), nothing grows fallibly.
            let (got, growths) = refusing(0, || load(&text, LIMITS));
            assert_eq!(format!("{got:?}"), reference);
            assert_eq!(growths, 0);
        }
    }
}
