// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Documents as events (contract BL-3, research R-03). A document has one
//! walker ([`Walk`]) that emits it into a [`Sink`]: [`count`] measures the
//! text, [`write()`] puts it into one buffer of that size, and the PyO3
//! crate builds objects. No tree of the whole document is made.

use super::failure::{Failure, code};
use crate::value::Value;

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
}

impl<P: FnMut(&[u8])> Writer<P> {
    fn separate(&mut self) {
        if self.comma {
            (self.put)(b",");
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
    }

    fn close(&mut self, bracket: &[u8]) {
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
        (self.put)(b"\":");
        self.comma = false;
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
    Writer {
        put: |piece: &[u8]| bytes = bytes.saturating_add(piece.len()),
        style: KeyStyle::Snake,
        comma: false,
    }
    .escaped(text);
    bytes
}

/// The bytes `doc`'s text takes in `style`, exactly: for a size limit
/// checked before anything is written (FR-017), and for [`write`].
pub fn count(doc: &impl Walk, style: KeyStyle) -> u64 {
    let mut bytes = 0u64;
    let mut sink = Writer {
        put: |piece: &[u8]| bytes = bytes.saturating_add(piece.len() as u64),
        style,
        comma: false,
    };
    let Ok(()) = doc.walk(&mut sink);
    bytes
}

/// `doc`'s compact JSON text in `style`: counted, then written into one
/// buffer of exactly that size, allocated fallibly. `FH_E_RANGE` when it
/// does not fit; `FH_E_INTERNAL` if a walker emitted different events the
/// second time (a bug: the buffer never grows).
pub fn write(doc: &impl Walk, style: KeyStyle) -> Result<Vec<u8>, Failure> {
    let bytes = count(doc, style);
    let mut out: Vec<u8> = Vec::new();
    let fits = usize::try_from(bytes)
        .ok()
        .filter(|&n| out.try_reserve_exact(n).is_ok());
    let Some(size) = fits else {
        return Err(Failure::new(
            code::RANGE,
            format!(
                "the document of {bytes} bytes does not fit in memory; use a host with more memory"
            ),
        ));
    };
    let mut over = false;
    let mut sink = Writer {
        put: |piece: &[u8]| {
            if piece.len() <= size - out.len() {
                out.extend_from_slice(piece);
            } else {
                over = true;
            }
        },
        style,
        comma: false,
    };
    let Ok(()) = doc.walk(&mut sink);
    if over || out.len() != size {
        debug_assert!(false, "a walker's two passes differ");
        return Err(Failure::new(
            code::INTERNAL,
            "internal error: a document's size changed while it was written",
        ));
    }
    Ok(out)
}

/// Record content: its keys are never re-cased. Each number's text is built
/// for its event and dropped: a binding that reserves room adds the longest.
impl Walk for Value {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        match self {
            Value::Null => sink.null(),
            Value::Bool(b) => sink.bool(*b),
            Value::Number(n) => sink.number_text(&n.json_text()),
            Value::String(s) => sink.string(s),
            Value::Array(items) => {
                sink.begin_array()?;
                for item in items {
                    item.walk(sink)?;
                }
                sink.end_array()
            }
            Value::Object(items) => {
                sink.begin_object()?;
                for (key, item) in items {
                    sink.content_key(key)?;
                    item.walk(sink)?;
                }
                sink.end_object()
            }
        }
    }
}
