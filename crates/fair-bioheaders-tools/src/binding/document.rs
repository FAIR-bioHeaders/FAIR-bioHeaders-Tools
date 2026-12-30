// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Documents as events (contract BL-3, research R-03). A document has one
//! walker ([`Walk`]) that emits it into a [`Sink`]: [`count`] measures the
//! text, [`write()`] puts it into one buffer of that size, and the PyO3
//! crate builds objects. No tree of the whole document is made.

use super::failure::{Failure, code};
use super::room::{Reserve, RoomPlan};
pub use crate::migrate::document::{ErrorDocument, LedgerDocument, MigrationDocument};
use crate::room_mark::TryGrow;
use crate::value::{Number, Value};
use std::fmt::Write as _;

/// How a document's own keys are written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyStyle {
    /// As the engine names them, `snake_case` (Wasm, PyO3).
    Snake,
    /// `camelCase` (the C ABI): `report_version` is `reportVersion`.
    Camel,
}

impl KeyStyle {
    /// The characters of `key` in this style, without building the text.
    fn each(self, key: &str, mut f: impl FnMut(char)) {
        let mut upper = false;
        for c in key.chars() {
            if self == KeyStyle::Snake {
                f(c);
            } else if c == '_' {
                upper = true;
            } else if upper {
                c.to_uppercase().for_each(&mut f);
                upper = false;
            } else {
                f(c);
            }
        }
    }
}

/// Where a walker's events go. Between `begin_object` and `end_object`
/// each value follows a `key` or a `content_key`.
pub trait Sink {
    /// Why an event could not be taken.
    type Error;
    /// `{`
    fn begin_object(&mut self) -> Result<(), Self::Error>;
    /// A key the document defines, `snake_case`: written in the sink's
    /// [`KeyStyle`].
    fn key(&mut self, key: &str) -> Result<(), Self::Error>;
    /// A key of record content (a value the caller or a file gave): never
    /// re-cased.
    fn content_key(&mut self, key: &str) -> Result<(), Self::Error>;
    /// `}`
    fn end_object(&mut self) -> Result<(), Self::Error>;
    /// `[`
    fn begin_array(&mut self) -> Result<(), Self::Error>;
    /// `]`
    fn end_array(&mut self) -> Result<(), Self::Error>;
    /// A string.
    fn string(&mut self, text: &str) -> Result<(), Self::Error>;
    /// A number, as its exact JSON text.
    fn number_text(&mut self, text: &str) -> Result<(), Self::Error>;
    /// A number of record content. Its text is built and dropped.
    fn number(&mut self, number: &Number) -> Result<(), Self::Error> {
        self.number_text(&number.json_text())
    }
    /// An integer the document states.
    fn unsigned(&mut self, n: u64) -> Result<(), Self::Error> {
        let mut digits = [0u8; 20];
        let mut left = n;
        let mut at = digits.len();
        loop {
            at -= 1;
            digits[at] = b'0' + (left % 10) as u8;
            left /= 10;
            if left == 0 {
                break;
            }
        }
        self.number_text(std::str::from_utf8(&digits[at..]).unwrap_or("0"))
    }
    /// A string, from a value's `Display`: in pieces where the sink can.
    fn string_of(&mut self, text: &dyn std::fmt::Display) -> Result<(), Self::Error> {
        self.string(&text.to_string())
    }
    /// `true` or `false`.
    fn bool(&mut self, value: bool) -> Result<(), Self::Error>;
    /// `null`.
    fn null(&mut self) -> Result<(), Self::Error>;
}

/// A document that emits the same events into every sink.
pub trait Walk {
    /// Emit the document.
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error>;
}

/// The compact JSON text of the events, `serde_json`'s byte for byte, given
/// piece by piece to `put`.
struct Writer<P> {
    put: P,
    style: KeyStyle,
    /// Whether the next key or value follows another in its container.
    comma: bool,
    /// Two-space indentation, as a file is written, at this depth.
    indent: Option<usize>,
    /// Whether a key was just written: its value stays on its line.
    keyed: bool,
}

impl<P> Writer<P> {
    fn new(form: Form, put: P) -> Writer<P> {
        Writer {
            put,
            style: form.style,
            comma: false,
            indent: form.file.then_some(0),
            keyed: false,
        }
    }
}

/// How a document's text is laid out.
#[derive(Clone, Copy)]
struct Form {
    style: KeyStyle,
    /// Indented, with a final line feed.
    file: bool,
}

const FILE: Form = Form {
    style: KeyStyle::Snake,
    file: true,
};

impl From<KeyStyle> for Form {
    fn from(style: KeyStyle) -> Form {
        Form { style, file: false }
    }
}

impl<P: FnMut(&[u8])> Writer<P> {
    fn separate(&mut self) {
        if std::mem::take(&mut self.keyed) {
            return;
        }
        if self.comma {
            (self.put)(b",");
        }
        self.new_line();
    }

    /// In a file, each member and item starts a line (the document's own
    /// value, at depth 0, does not).
    fn new_line(&mut self) {
        if let Some(depth) = self.indent.filter(|&depth| depth > 0) {
            (self.put)(b"\n");
            (0..depth).for_each(|_| (self.put)(b"  "));
        }
    }

    fn token(&mut self, text: &[u8]) {
        self.separate();
        (self.put)(text);
        self.comma = true;
    }

    fn open(&mut self, bracket: &[u8]) {
        self.separate();
        (self.put)(bracket);
        self.comma = false;
        self.indent = self.indent.map(|depth| depth + 1);
    }

    fn close(&mut self, bracket: &[u8]) {
        self.indent = self.indent.map(|depth| depth.saturating_sub(1));
        // An empty container closes on its line.
        if self.comma {
            match self.indent {
                Some(0) => (self.put)(b"\n"),
                _ => self.new_line(),
            }
        }
        (self.put)(bracket);
        self.comma = true;
    }

    /// `text` escaped, without its quotes.
    fn escaped(&mut self, text: &str) {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let bytes = text.as_bytes();
        let mut from = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let unicode;
            let escape: &[u8] = match b {
                b'"' => b"\\\"",
                b'\\' => b"\\\\",
                b'\n' => b"\\n",
                b'\r' => b"\\r",
                b'\t' => b"\\t",
                8 => b"\\b",
                12 => b"\\f",
                0..=0x1f => {
                    let (high, low) = (HEX[usize::from(b >> 4)], HEX[usize::from(b & 15)]);
                    unicode = [b'\\', b'u', b'0', b'0', high, low];
                    &unicode
                }
                _ => continue,
            };
            (self.put)(&bytes[from..i]);
            (self.put)(escape);
            from = i + 1;
        }
        (self.put)(&bytes[from..]);
    }

    fn quoted_key(&mut self, key: &str, style: KeyStyle) {
        self.separate();
        (self.put)(b"\"");
        if style == KeyStyle::Snake {
            self.escaped(key);
        } else {
            let mut buffer = [0u8; 4];
            style.each(key, |c| self.escaped(c.encode_utf8(&mut buffer)));
        }
        (self.put)(if self.indent.is_some() {
            b"\": "
        } else {
            b"\":"
        });
        self.keyed = true;
    }
}

/// Text written into a [`Writer`]'s open string.
struct Escaped<'a, P>(&'a mut Writer<P>);

impl<P: FnMut(&[u8])> std::fmt::Write for Escaped<'_, P> {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.escaped(text);
        Ok(())
    }
}

impl<P: FnMut(&[u8])> Sink for Writer<P> {
    type Error = std::convert::Infallible;

    fn begin_object(&mut self) -> Result<(), Self::Error> {
        self.open(b"{");
        Ok(())
    }
    fn key(&mut self, key: &str) -> Result<(), Self::Error> {
        self.quoted_key(key, self.style);
        Ok(())
    }
    fn content_key(&mut self, key: &str) -> Result<(), Self::Error> {
        self.quoted_key(key, KeyStyle::Snake);
        Ok(())
    }
    fn end_object(&mut self) -> Result<(), Self::Error> {
        self.close(b"}");
        Ok(())
    }
    fn begin_array(&mut self) -> Result<(), Self::Error> {
        self.open(b"[");
        Ok(())
    }
    fn end_array(&mut self) -> Result<(), Self::Error> {
        self.close(b"]");
        Ok(())
    }
    fn string(&mut self, text: &str) -> Result<(), Self::Error> {
        self.separate();
        (self.put)(b"\"");
        self.escaped(text);
        (self.put)(b"\"");
        self.comma = true;
        Ok(())
    }
    fn string_of(&mut self, text: &dyn std::fmt::Display) -> Result<(), Self::Error> {
        self.separate();
        (self.put)(b"\"");
        // A `Display` that fails is a bug; what it wrote is still its text.
        let _ = write!(Escaped(self), "{text}");
        (self.put)(b"\"");
        self.comma = true;
        Ok(())
    }
    fn number_text(&mut self, text: &str) -> Result<(), Self::Error> {
        self.token(text.as_bytes());
        Ok(())
    }
    fn bool(&mut self, value: bool) -> Result<(), Self::Error> {
        self.token(if value { b"true" } else { b"false" });
        Ok(())
    }
    fn null(&mut self) -> Result<(), Self::Error> {
        self.token(b"null");
        Ok(())
    }
}

/// The bytes `text` takes in a JSON string, without the quotes.
pub(super) fn escaped_len(text: &str) -> usize {
    let mut bytes = 0usize;
    let put = |piece: &[u8]| bytes = bytes.saturating_add(piece.len());
    Writer::new(KeyStyle::Snake.into(), put).escaped(text);
    bytes
}

/// The start of `text`, whole characters: at most `bytes` bytes, and at most
/// `escaped` in a JSON string.
pub fn start_of(text: &str, bytes: usize, escaped: usize) -> &str {
    let mut left = escaped;
    let mut buffer = [0u8; 4];
    let end = text
        .char_indices()
        .map(|(at, c)| (at + c.len_utf8(), escaped_len(c.encode_utf8(&mut buffer))))
        .take_while(|&(end, len)| {
            let fits = end <= bytes && len <= left;
            left = left.saturating_sub(len);
            fits
        })
        .last()
        .map_or(0, |(end, _)| end);
    &text[..end]
}

/// The bytes `doc`'s text takes in `style`, exactly: for a size limit
/// checked before anything is written (FR-017), and for [`write`].
pub fn count(doc: &impl Walk, style: KeyStyle) -> u64 {
    count_in(doc, style.into())
}

fn count_in(doc: &impl Walk, form: Form) -> u64 {
    let mut bytes = u64::from(form.file);
    let put = |piece: &[u8]| bytes = bytes.saturating_add(piece.len() as u64);
    let Ok(()) = doc.walk(&mut Writer::new(form, put));
    bytes
}

/// `doc`'s compact JSON text, given piece by piece to `put`: for a caller
/// that writes it into a buffer of its own.
pub fn each_piece(doc: &impl Walk, put: impl FnMut(&[u8])) {
    let Ok(()) = doc.walk(&mut Writer::new(KeyStyle::Snake.into(), put));
}

/// `doc`'s compact JSON text, for a caller that needs no refusal.
pub fn text(doc: &impl Walk) -> String {
    text_in(doc, KeyStyle::Snake.into())
}

/// [`text`], with the document's own keys in `camelCase`.
pub(crate) fn camel_text(doc: &impl Walk) -> String {
    text_in(doc, KeyStyle::Camel.into())
}

/// `doc` as a file's text: two-space indentation and a final line feed.
pub fn file_text(doc: &impl Walk) -> String {
    text_in(doc, FILE)
}

fn text_in(doc: &impl Walk, form: Form) -> String {
    let mut out = Vec::new();
    let put = |piece: &[u8]| out.extend_from_slice(piece);
    let Ok(()) = doc.walk(&mut Writer::new(form, put));
    if form.file {
        out.push(b'\n');
    }
    String::from_utf8(out).expect("a walker's text is UTF-8")
}

/// `doc`'s compact JSON text in `style`: counted, then written into one
/// buffer of exactly that size, allocated fallibly. `FH_E_RANGE` when it
/// does not fit; `FH_E_INTERNAL` if a walker emitted different events the
/// second time (a bug: the buffer never grows).
pub fn write(doc: &impl Walk, style: KeyStyle) -> Result<Vec<u8>, Failure> {
    let form = style.into();
    write_counted(doc, form, count_in(doc, form), 0)
}

/// [`write()`], with room left in the buffer for one more byte: the NUL that
/// ends a C text, which then cannot fail.
pub fn write_for_nul(doc: &impl Walk, style: KeyStyle) -> Result<Vec<u8>, Failure> {
    let form = style.into();
    write_counted(doc, form, count_in(doc, form), 1)
}

/// [`write()`], as a file's text ([`file_text`]).
pub fn write_file(doc: &impl Walk) -> Result<Vec<u8>, Failure> {
    write_counted(doc, FILE, count_in(doc, FILE), 0)
}

/// [`write_for_nul`], as a file's text ([`file_text`]).
pub fn write_file_for_nul(doc: &impl Walk) -> Result<Vec<u8>, Failure> {
    write_counted(doc, FILE, count_in(doc, FILE), 1)
}

/// Test-only: make a document's allocation fail, to test what a binding does
/// then. Per thread, so tests may run side by side.
#[cfg(feature = "fault-injection")]
#[doc(hidden)]
pub mod fault {
    use std::cell::Cell;

    thread_local!(static FAIL: Cell<u64> = const { Cell::new(0) });

    /// Fail the documents written next on this thread by the bits of `which`:
    /// bit 0 the first, bit 1 the second; 0 fails none.
    pub fn fail_writes(which: u64) {
        FAIL.set(which);
    }

    pub(super) fn next_fails() -> bool {
        FAIL.replace(FAIL.get() >> 1) & 1 == 1
    }
}

#[cfg(not(feature = "fault-injection"))]
mod fault {
    #[inline(always)]
    pub(super) fn next_fails() -> bool {
        false
    }
}

/// Write `doc`, which was counted to take `bytes`, leaving room for `spare`
/// more.
fn write_counted(
    doc: &impl Walk,
    form: Form,
    bytes: u64,
    spare: usize,
) -> Result<Vec<u8>, Failure> {
    let mut out: Vec<u8> = Vec::new();
    let fits = usize::try_from(bytes).ok().filter(|&n| {
        !fault::next_fails()
            && n.checked_add(spare)
                .is_some_and(|n| out.try_grow_exact(n).is_ok())
    });
    let Some(size) = fits else {
        return Err(Failure::new(
            code::RANGE,
            format!(
                "the document of {bytes} bytes does not fit in memory; use a host with more memory"
            ),
        ));
    };
    let mut over = false;
    let mut put = |piece: &[u8]| {
        if piece.len() <= size - out.len() {
            out.extend_from_slice(piece);
        } else {
            over = true;
        }
    };
    let Ok(()) = doc.walk(&mut Writer::new(form, &mut put));
    if form.file {
        put(b"\n");
    }
    if over || out.len() != size {
        debug_assert!(false, "a walker's two passes differ");
        return Err(Failure::new(
            code::INTERNAL,
            "internal error: a document's size changed while it was written",
        ));
    }
    Ok(out)
}

/// [`write()`] for a binding that reserves room: first for the longest number,
/// whose text each pass builds, found without building it; then for the
/// document, once it is counted.
pub fn write_in_room(
    doc: &impl Walk,
    style: KeyStyle,
    what: &'static str,
    reserve: Reserve<'_>,
) -> Result<Vec<u8>, Failure> {
    write_form_in_room(doc, style.into(), what, reserve)
}

/// [`write_in_room`], as a file's text ([`file_text`]).
pub fn write_file_in_room(
    doc: &impl Walk,
    what: &'static str,
    reserve: Reserve<'_>,
) -> Result<Vec<u8>, Failure> {
    write_form_in_room(doc, FILE, what, reserve)
}

fn write_form_in_room(
    doc: &impl Walk,
    form: Form,
    what: &'static str,
    reserve: Reserve<'_>,
) -> Result<Vec<u8>, Failure> {
    let mut longest = Longest(0);
    let Ok(()) = doc.walk(&mut longest);
    let numbers = RoomPlan::number_text(what, longest.0);
    reserve(&numbers)?;
    let bytes = count_in(doc, form);
    reserve(&RoomPlan::counted(what, bytes, &numbers))?;
    write_counted(doc, form, bytes, 0)
}

/// The longest number's bytes, from its bound: nothing is built.
struct Longest(usize);

impl Sink for Longest {
    type Error = std::convert::Infallible;

    fn begin_object(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn key(&mut self, _: &str) -> Result<(), Self::Error> {
        Ok(())
    }
    fn content_key(&mut self, _: &str) -> Result<(), Self::Error> {
        Ok(())
    }
    fn end_object(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn begin_array(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn end_array(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
    fn string(&mut self, _: &str) -> Result<(), Self::Error> {
        Ok(())
    }
    fn string_of(&mut self, _: &dyn std::fmt::Display) -> Result<(), Self::Error> {
        Ok(())
    }
    fn number(&mut self, number: &Number) -> Result<(), Self::Error> {
        self.0 = self.0.max(number.text_bytes_bound());
        Ok(())
    }
    fn number_text(&mut self, _: &str) -> Result<(), Self::Error> {
        Ok(())
    }
    fn bool(&mut self, _: bool) -> Result<(), Self::Error> {
        Ok(())
    }
    fn null(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// `doc` as a JSON value, for a binding that still works on one (the C ABI
/// until specs/021 PR-12, PyO3 until PR-13). Its keys are `snake_case`.
pub fn tree(doc: &impl Walk) -> serde_json::Value {
    let mut tree = Tree::default();
    let Ok(()) = doc.walk(&mut tree);
    tree.done
}

/// Builds [`tree`].
#[derive(Default)]
struct Tree {
    /// The containers that are open, each with the key it goes under.
    open: Vec<(Option<String>, serde_json::Value)>,
    /// The key the next value goes under.
    key: Option<String>,
    done: serde_json::Value,
}

impl Tree {
    fn put(&mut self, value: serde_json::Value) {
        match self.open.last_mut() {
            Some((_, serde_json::Value::Object(members))) => {
                members.insert(self.key.take().unwrap_or_default(), value);
            }
            Some((_, serde_json::Value::Array(items))) => items.push(value),
            _ => self.done = value,
        }
    }

    fn begin(&mut self, container: serde_json::Value) {
        self.open.push((self.key.take(), container));
    }

    fn end(&mut self) {
        if let Some((key, container)) = self.open.pop() {
            self.key = key;
            self.put(container);
        }
    }
}

impl Sink for Tree {
    type Error = std::convert::Infallible;

    fn begin_object(&mut self) -> Result<(), Self::Error> {
        self.begin(serde_json::Map::new().into());
        Ok(())
    }
    fn key(&mut self, key: &str) -> Result<(), Self::Error> {
        self.key = Some(key.to_owned());
        Ok(())
    }
    fn content_key(&mut self, key: &str) -> Result<(), Self::Error> {
        self.key(key)
    }
    fn end_object(&mut self) -> Result<(), Self::Error> {
        self.end();
        Ok(())
    }
    fn begin_array(&mut self) -> Result<(), Self::Error> {
        self.begin(Vec::<serde_json::Value>::new().into());
        Ok(())
    }
    fn end_array(&mut self) -> Result<(), Self::Error> {
        self.end();
        Ok(())
    }
    fn string(&mut self, text: &str) -> Result<(), Self::Error> {
        self.put(text.into());
        Ok(())
    }
    fn number_text(&mut self, text: &str) -> Result<(), Self::Error> {
        let number: serde_json::Number = text.parse().expect("a walker gives JSON numbers");
        self.put(number.into());
        Ok(())
    }
    fn unsigned(&mut self, n: u64) -> Result<(), Self::Error> {
        self.put(n.into());
        Ok(())
    }
    fn bool(&mut self, value: bool) -> Result<(), Self::Error> {
        self.put(value.into());
        Ok(())
    }
    fn null(&mut self) -> Result<(), Self::Error> {
        self.put(serde_json::Value::Null);
        Ok(())
    }
}

/// Record content: its keys are never re-cased.
impl Walk for Value {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        walk_value(self, sink, S::number)
    }
}

/// A [`Value`] whose decimal negative zeros are written `-0.0`, as the
/// migrated record has them. `Value` itself writes `0.0`, the exact value.
pub(crate) struct Signed<'a>(pub(crate) &'a Value);

impl Walk for Signed<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        walk_value(self.0, sink, |sink, n| {
            if n.is_negative_zero() {
                sink.number_text("-0.0")
            } else {
                sink.number(n)
            }
        })
    }
}

fn walk_value<S: Sink>(
    value: &Value,
    sink: &mut S,
    number: fn(&mut S, &Number) -> Result<(), S::Error>,
) -> Result<(), S::Error> {
    match value {
        Value::Null => sink.null(),
        Value::Bool(b) => sink.bool(*b),
        Value::Number(n) => number(sink, n),
        Value::String(s) => sink.string(s),
        Value::Array(items) => {
            sink.begin_array()?;
            for item in items {
                walk_value(item, sink, number)?;
            }
            sink.end_array()
        }
        Value::Object(items) => {
            sink.begin_object()?;
            for (key, item) in items {
                sink.content_key(key)?;
                walk_value(item, sink, number)?;
            }
            sink.end_object()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review of #309 (P1): a document over the largest allocation (2^31 - 1
    /// bytes on wasm32, where the count once wrapped at 2^32) is
    /// `FH_E_RANGE`, never a panic.
    #[test]
    fn a_document_over_the_largest_allocation_is_range() {
        struct Huge;
        impl Walk for Huge {
            fn walk<S: Sink>(&self, _: &mut S) -> Result<(), S::Error> {
                unreachable!("nothing is written")
            }
        }
        for bytes in [isize::MAX as u64, isize::MAX as u64 + 1, u64::MAX] {
            let failure = write_counted(&Huge, KeyStyle::Snake.into(), bytes, 0).unwrap_err();
            assert_eq!(failure.code, code::RANGE, "{bytes}");
            let said = format!("the document of {bytes} bytes does not fit");
            assert!(failure.message.contains(&said), "{}", failure.message);
        }
    }
}
