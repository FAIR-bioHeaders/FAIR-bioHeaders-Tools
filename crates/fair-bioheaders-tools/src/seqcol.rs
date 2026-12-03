// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! GA4GH sequence collection (SeqCol) digests of a FASTA (Tools#214, W6
//! slice A, inventory row 17).
//!
//! The reference is the chain pinned by the 2026-11-27 maintainer ruling
//! (FAIR-bioHeaders-Specification#296, comment 7219639426):
//! `refget.utils.seqcol_digest(fasta_to_seqcol_dict(path))` with refget
//! 0.14.0 and gtars 0.12.0. This module reproduces it:
//!
//! * **Records** are read as gtars 0.12.0 `gtars_refget::fasta::digest_fasta`
//!   reads them. Lines end at LF only. A line starting with `>` starts a
//!   record; its name is the header after `>` with surrounding whitespace
//!   removed, up to the first whitespace character (the description is not
//!   used). Lines before the first record are ignored. Every other line of a
//!   record is sequence: the line with its trailing whitespace removed,
//!   ASCII letters uppercased, every other byte kept (leading and inner
//!   whitespace, digits, `*`, `-`, `;` comment lines and a CR before the end
//!   of a line all count). "Whitespace" is Unicode `White_Space`
//!   (Rust's `char::is_whitespace`), as in gtars. A record's length is the
//!   number of bytes of its sequence, and its sequence digest is
//!   `SQ.` + sha512t24u of those bytes. Empty records and repeated names are
//!   kept. The input must be UTF-8: any other byte sequence is an error, as
//!   in gtars, which reads each line into a Rust `String`.
//! * **Digests** follow the GA4GH SeqCol specification and refget 0.14.0:
//!   sha512t24u is the first 24 bytes of SHA-512, base64url-encoded
//!   (32 characters). Each level-1 attribute is the sha512t24u of the
//!   canonical JSON of its array, and the level-0 digest is the sha512t24u
//!   of the canonical JSON of the object holding the level-1 digests of the
//!   *inherent* attributes `names` and `sequences` (`lengths` has a level-1
//!   digest but does not enter level 0). The canonical JSON is refget's
//!   `json.dumps(..., separators=(",", ":"), ensure_ascii=False,
//!   sort_keys=True)`, which equals RFC 8785 for strings and integers.
//!
//! The FASTA's FHR header is skipped and gzip/BGZF input decoded by the
//! strip stage ([`Engine::strip_reader`]); a header the strip stage refuses
//! (a late `;~` line, a leading byte order mark, bad gzip) is a
//! [`SeqColError::Framing`] error, where the reference, which knows no FHR
//! framing, reads such a line as data. A line ending of CR alone in what
//! follows the header gives the [`LONE_CR`] warning in [`SeqCol::warnings`]
//! (see `specs/012-w6-seqcol-digest/research.md` R3). The whole input is
//! framed even after a data error, so a framing error anywhere wins over
//! bytes that are not UTF-8. Memory grows with the number of
//! records and the length of their names, and with the longest run of
//! whitespace inside a sequence line, never with the sequence.

use crate::Container;
use crate::engine::Engine;
use crate::report::Diagnostic;
use crate::strip::StripError;
use data_encoding::BASE64URL_NOPAD;
use sha2::{Digest, Sha512};
use std::io::{Read, Write};

/// The level-2 arrays of a collection, in file order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeqCol {
    /// Record names.
    pub names: Vec<String>,
    /// Record lengths, in bytes of sequence.
    pub lengths: Vec<u64>,
    /// Refget sequence identifiers, `SQ.` + sha512t24u of the sequence.
    pub sequences: Vec<String>,
    /// Warnings about the reading, not part of the collection: see
    /// [`LONE_CR`].
    pub warnings: Vec<String>,
}

/// The level-1 digests of the [`SeqCol`] attributes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeqColLevel1 {
    /// Digest of the `names` array.
    pub names: String,
    /// Digest of the `lengths` array.
    pub lengths: String,
    /// Digest of the `sequences` array.
    pub sequences: String,
}

impl SeqCol {
    /// The level-1 digests.
    pub fn level1(&self) -> SeqColLevel1 {
        SeqColLevel1 {
            names: sha512t24u(&canonical_strings(&self.names)),
            lengths: sha512t24u(&canonical_integers(&self.lengths)),
            sequences: sha512t24u(&canonical_strings(&self.sequences)),
        }
    }

    /// The level-0 (top-level) digest.
    pub fn digest(&self) -> String {
        self.level1().digest()
    }
}

impl SeqColLevel1 {
    /// The level-0 digest of these level-1 digests: over the inherent
    /// attributes `names` and `sequences` only.
    ///
    /// The field values are emitted as canonical JSON string literals
    /// (Tools #274). They are usually the 32-character base64url digests
    /// this module computes, for which escaping is the identity and the
    /// hashed bytes are exactly the historical interpolation; but the
    /// fields are public and caller-writable, and raw interpolation let two
    /// different malformed values (e.g. names=`a`,
    /// sequences=`b","sequences":"c` versus names=`a","sequences":"b`,
    /// sequences=`c`) produce identical object bytes — and therefore the
    /// same digest — because an embedded quote could close one string and
    /// inject a duplicate key. Canonical escaping is injective on all
    /// strings, so distinct field values now always hash distinct bytes.
    pub fn digest(&self) -> String {
        // Keys sorted; each value canonical.
        // Fixed overhead: `{"names":` 9 + two quoted-value quote pairs 4 +
        // `,\"sequences\":` 13 + closing brace 1 = 27 bytes.
        let mut object = Vec::with_capacity(27 + self.names.len() + self.sequences.len());
        object.extend_from_slice(b"{\"names\":");
        canonical_json_string(&self.names, &mut object);
        object.extend_from_slice(b",\"sequences\":");
        canonical_json_string(&self.sequences, &mut object);
        object.push(b'}');
        sha512t24u(&object)
    }
}

/// The GA4GH sha512t24u digest: SHA-512, first 24 bytes, base64url.
pub fn sha512t24u(data: &[u8]) -> String {
    let hash = Sha512::digest(data);
    BASE64URL_NOPAD.encode(&hash[..24])
}

/// Canonical JSON of an array of strings: Python's `json.dumps` with
/// `ensure_ascii=False` (RFC 8785 for strings): `"` and `\` escaped, the
/// controls U+0000..U+001F as `\b \t \n \f \r` or `\u00xx`, every other
/// character as itself in UTF-8.
pub fn canonical_strings(items: &[String]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + items.iter().map(|s| s.len() + 3).sum::<usize>());
    out.push(b'[');
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.push(b',');
        }
        canonical_json_string(item, &mut out);
    }
    out.push(b']');
    out
}

/// One canonical JSON string literal appended to `out`: `"` and `\`
/// escaped, the controls U+0000..U+001F as `\b \t \n \f \r` or
/// `\u00xx`, every other byte as itself (refget's `ensure_ascii=False`,
/// RFC 8785 for these characters). Extracted from [`canonical_strings`]
/// and reused by [`SeqColLevel1::digest`] (Tools #274); the encoding is
/// injective, so distinct inputs never share literal bytes.
fn canonical_json_string(item: &str, out: &mut Vec<u8>) {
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

/// Canonical JSON of an array of non-negative integers.
pub fn canonical_integers(items: &[u64]) -> Vec<u8> {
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

/// Why a collection could not be computed.
#[derive(Clone, Debug)]
pub enum SeqColError {
    /// The FASTA's header framing (or gzip stream) was rejected: the strip
    /// stage's diagnostic.
    Framing(Box<Diagnostic>),
    /// The FASTA is not UTF-8 (the reference's `stream did not contain
    /// valid UTF-8`).
    Data(String),
    /// A call-level failure.
    Engine(crate::EngineError),
}

impl From<StripError> for SeqColError {
    fn from(error: StripError) -> SeqColError {
        match error {
            StripError::Framing { diagnostic, .. } => SeqColError::Framing(diagnostic),
            StripError::Engine(e) => SeqColError::Engine(e),
        }
    }
}

impl From<crate::EngineError> for SeqColError {
    fn from(error: crate::EngineError) -> SeqColError {
        SeqColError::Engine(error)
    }
}

/// The warning for a FASTA (after its FHR header) with a line ending of CR
/// alone. gtars, the reference, ends lines at LF only, so such a CR is not a
/// line end in the digest (it is trailing whitespace or, inside a line, a
/// sequence byte), while FHR framing ends the header's lines at it. The
/// digest is then the reference's for the FASTA without its header, which
/// may hold different records than a reader that splits lines at CR sees.
pub const LONE_CR: &str = "line endings of CR alone: the SeqCol reference (gtars) ends lines at LF only, so records split by CR alone are read as one line";

/// The message for input that is not UTF-8: the text of the I/O error
/// gtars's `read_line` reports.
pub const NOT_UTF8: &str = "stream did not contain valid UTF-8";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line {
    /// At the start of a line.
    Start,
    /// In a header line, before the name.
    BeforeName,
    /// In a header line, in the name.
    Name,
    /// In a header line, after the name.
    AfterName,
    /// In a sequence line.
    Sequence,
    /// In a line before the first record.
    Ignored,
}

fn ascii_whitespace(byte: u8) -> bool {
    // The ASCII characters with the Unicode White_Space property.
    matches!(byte, b'\t' | b'\n' | 0x0b | 0x0c | b'\r' | b' ')
}

/// The streaming computer. Feed the FASTA without its header (decompressed)
/// in chunks of any size, then call [`SeqColDigester::finish`].
#[derive(Clone, Debug)]
pub struct SeqColDigester {
    collection: SeqCol,
    line: Line,
    in_record: bool,
    name: Vec<u8>,
    hasher: Sha512,
    length: u64,
    /// Whitespace seen in a sequence line since its last other character:
    /// part of the sequence only if another character follows on the line.
    pending: Vec<u8>,
    /// An incomplete multi-byte character and its expected length.
    partial: [u8; 4],
    partial_len: usize,
    partial_need: usize,
    failed: bool,
    /// The last character was CR (a lone CR if the next is not LF).
    after_cr: bool,
    lone_cr: bool,
    upper: Vec<u8>,
}

impl Default for SeqColDigester {
    fn default() -> Self {
        SeqColDigester::new()
    }
}

impl SeqColDigester {
    /// A computer with no input yet.
    pub fn new() -> SeqColDigester {
        SeqColDigester {
            collection: SeqCol::default(),
            line: Line::Start,
            in_record: false,
            name: Vec::new(),
            hasher: Sha512::new(),
            length: 0,
            pending: Vec::new(),
            partial: [0; 4],
            partial_len: 0,
            partial_need: 0,
            failed: false,
            after_cr: false,
            lone_cr: false,
            upper: Vec::new(),
        }
    }

    fn fail(&mut self) -> Result<(), String> {
        self.failed = true;
        Err(NOT_UTF8.to_owned())
    }

    /// Feed the next bytes.
    pub fn feed(&mut self, mut data: &[u8]) -> Result<(), String> {
        if self.failed {
            return Err(NOT_UTF8.to_owned());
        }
        // Complete a character split by the previous chunk.
        while self.partial_need > 0 && !data.is_empty() {
            self.partial[self.partial_len] = data[0];
            self.partial_len += 1;
            data = &data[1..];
            if self.partial_len == self.partial_need {
                let bytes = self.partial;
                let len = self.partial_len;
                self.partial_need = 0;
                self.partial_len = 0;
                self.character(&bytes[..len])?;
            }
        }
        while !data.is_empty() {
            let byte = data[0];
            if byte >= 0x80 {
                let need = match byte {
                    0xc2..=0xdf => 2,
                    0xe0..=0xef => 3,
                    0xf0..=0xf4 => 4,
                    _ => return self.fail(),
                };
                if data.len() < need {
                    self.partial[..data.len()].copy_from_slice(data);
                    self.partial_len = data.len();
                    self.partial_need = need;
                    // Reject a bad continuation byte now rather than later.
                    if data[1..].iter().any(|b| b & 0xc0 != 0x80) {
                        return self.fail();
                    }
                    return Ok(());
                }
                let (character, rest) = data.split_at(need);
                self.character(character)?;
                data = rest;
                continue;
            }
            if self.line == Line::Sequence && !ascii_whitespace(byte) {
                if self.after_cr {
                    self.lone_cr = true;
                    self.after_cr = false;
                }
                // The common case: a run of ASCII sequence characters.
                let run = data
                    .iter()
                    .position(|&b| b >= 0x80 || ascii_whitespace(b))
                    .unwrap_or(data.len());
                self.sequence_bytes(&data[..run]);
                data = &data[run..];
                continue;
            }
            self.character(&data[..1])?;
            data = &data[1..];
        }
        Ok(())
    }

    fn sequence_bytes(&mut self, bytes: &[u8]) {
        if !self.pending.is_empty() {
            self.hasher.update(&self.pending);
            self.length += self.pending.len() as u64;
            self.pending.clear();
        }
        self.upper.clear();
        self.upper.extend_from_slice(bytes);
        self.upper.make_ascii_uppercase();
        self.hasher.update(&self.upper);
        self.length += bytes.len() as u64;
    }

    /// One complete character, `bytes` its UTF-8 encoding (validated here).
    fn character(&mut self, bytes: &[u8]) -> Result<(), String> {
        let Some(character) = std::str::from_utf8(bytes)
            .ok()
            .and_then(|s| s.chars().next())
        else {
            return self.fail();
        };
        let whitespace = character.is_whitespace();
        if self.after_cr && character != '\n' {
            self.lone_cr = true;
        }
        self.after_cr = character == '\r';
        if character == '\n' {
            if self.line == Line::Sequence {
                // Trailing whitespace is not sequence.
                self.pending.clear();
            }
            self.line = Line::Start;
            return Ok(());
        }
        if self.line == Line::Start {
            self.line = if character == '>' {
                self.end_record();
                self.in_record = true;
                Line::BeforeName
            } else if self.in_record {
                Line::Sequence
            } else {
                Line::Ignored
            };
            if character == '>' {
                return Ok(());
            }
        }
        match self.line {
            Line::Start => unreachable!("handled above"),
            Line::BeforeName if !whitespace => {
                self.name.extend_from_slice(bytes);
                self.line = Line::Name;
            }
            Line::Name if whitespace => self.line = Line::AfterName,
            Line::Name => self.name.extend_from_slice(bytes),
            Line::BeforeName | Line::AfterName | Line::Ignored => {}
            Line::Sequence if whitespace => self.pending.extend_from_slice(bytes),
            Line::Sequence => self.sequence_bytes(bytes),
        }
        Ok(())
    }

    fn end_record(&mut self) {
        if !self.in_record {
            return;
        }
        let name = String::from_utf8(std::mem::take(&mut self.name))
            .expect("name bytes are validated UTF-8 characters");
        let hash = std::mem::replace(&mut self.hasher, Sha512::new()).finalize();
        self.collection.names.push(name);
        self.collection.lengths.push(self.length);
        self.collection
            .sequences
            .push(format!("SQ.{}", BASE64URL_NOPAD.encode(&hash[..24])));
        self.length = 0;
        self.pending.clear();
    }

    /// The collection after the last chunk.
    pub fn finish(mut self) -> Result<SeqCol, String> {
        if self.failed || self.partial_need > 0 {
            return Err(NOT_UTF8.to_owned());
        }
        self.end_record();
        if self.lone_cr || self.after_cr {
            self.collection.warnings.push(LONE_CR.to_owned());
        }
        Ok(self.collection)
    }
}

/// A strip sink feeding the digester. After a data error it discards what
/// follows, so the strip stage still frames the whole input and a framing
/// error anywhere wins, however the input is read.
struct Sink {
    digester: SeqColDigester,
    error: Option<String>,
}

impl Write for Sink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.error.is_none() {
            if let Err(e) = self.digester.feed(data) {
                self.error = Some(e);
            }
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Engine {
    /// The sequence collection of a FASTA (its FHR header skipped,
    /// gzip/BGZF decoded), streamed. See the [module](crate::seqcol)
    /// documentation for the reading rules.
    pub fn seqcol_reader<R: Read>(&self, reader: R) -> Result<SeqCol, SeqColError> {
        crate::engine::guard(|| {
            let mut sink = Sink {
                digester: SeqColDigester::new(),
                error: None,
            };
            // Framing (and call) errors first, wherever they are; then data.
            self.strip_reader(Container::Fasta, reader, &mut sink)?;
            if let Some(e) = sink.error.take() {
                return Err(SeqColError::Data(e));
            }
            sink.digester.finish().map_err(SeqColError::Data)
        })
    }

    /// [`Engine::seqcol_reader`] over bytes.
    pub fn seqcol_bytes(&self, input: &[u8]) -> Result<SeqCol, SeqColError> {
        self.seqcol_reader(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect(data: &[u8]) -> Result<SeqCol, String> {
        let mut digester = SeqColDigester::new();
        digester.feed(data)?;
        digester.finish()
    }

    #[test]
    fn empty_sequence_digest() {
        // The refget digest of the empty sequence.
        assert_eq!(sha512t24u(b""), "z4PhNX7vuL3xVChQ1m2AB9Yg5AULVxXc");
    }

    #[test]
    fn names_and_trimming() {
        let c = collect(b"junk\n>  a b\n acgt \r\n>\n>c\tx\nN").unwrap();
        assert_eq!(c.names, ["a", "", "c"]);
        assert_eq!(c.lengths, [5, 0, 1]);
        assert_eq!(c.sequences[0], format!("SQ.{}", sha512t24u(b" ACGT")));
    }

    #[test]
    fn unicode_whitespace_and_validation() {
        let c = collect(">n\u{a0}x\nac\u{a0}gt\u{2028}\n".as_bytes()).unwrap();
        assert_eq!(c.names, ["n"]);
        assert_eq!(c.lengths, [6]);
        assert_eq!(collect(b">a\nAC\xff\n").unwrap_err(), NOT_UTF8);
        assert_eq!(collect(b">a\nAC\xc3").unwrap_err(), NOT_UTF8);
        assert_eq!(collect(b"\xed\xa0\x80\n>a\n").unwrap_err(), NOT_UTF8);
    }

    #[test]
    fn lone_cr_is_reported() {
        assert!(collect(b">a\r\nAC\r\n").unwrap().warnings.is_empty());
        for data in [
            &b">a\rAC\r"[..],
            b"\r>a\nAC\n",
            b">a\nAC\rGT\n",
            b">a\nAC\r",
        ] {
            let c = collect(data).unwrap();
            assert_eq!(c.warnings, [LONE_CR], "{data:?}");
        }
        // Split across chunks.
        let mut d = SeqColDigester::new();
        d.feed(b">a\nAC\r").unwrap();
        d.feed(b"\nGT\r").unwrap();
        d.feed(b"T\n").unwrap();
        assert_eq!(d.finish().unwrap().warnings, [LONE_CR]);
        let mut d = SeqColDigester::new();
        d.feed(b">a\nAC\r").unwrap();
        d.feed(b"\n").unwrap();
        assert!(d.finish().unwrap().warnings.is_empty());
    }

    #[test]
    fn canonical_escapes() {
        let names = ["a\"\\\u{1}\u{7f}é".to_owned()];
        assert_eq!(
            canonical_strings(&names),
            "[\"a\\\"\\\\\\u0001\u{7f}é\"]".as_bytes()
        );
        assert_eq!(canonical_integers(&[0, 12]), b"[0,12]");
    }
}
