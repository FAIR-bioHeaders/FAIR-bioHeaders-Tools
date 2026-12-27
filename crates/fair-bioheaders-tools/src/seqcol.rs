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
//! records and the length of their names, never with the sequence (a run of
//! whitespace inside a sequence line is hashed as it is read, not held).
//! What the collection holds is bounded by the engine's own SeqCol limit,
//! `seqcol_memory_bytes` (default 2 GiB, 2^31 bytes; separate from
//! `in_memory_decompressed_bytes`, which bounds buffered input and the FHR
//! header lines the strip stage holds, never the collection; specs/019):
//! each record counts
//! [`RECORD_BYTES`] plus twice its name's bytes as JSON writes them (the
//! collection and the result), and while a name's buffer grows the old and
//! the new buffer count too; a finished name keeps no spare capacity, and
//! the level-1 digests stream their canonical JSON into the hasher. A
//! collection that would hold more stops with [`SeqColError::Limit`]
//! (diagnostic `LIMIT.seqcol-memory-bytes`), so a small gzip of one
//! huge name, of many long names or of millions of records fails cleanly
//! instead of exhausting memory. Measured at the largest record count the
//! limit accepts (`tests/seqcol_memory.rs`, the Wasm hosts' API tests),
//! the heap requested natively is about 0.36-0.5 of the limit; a Wasm
//! module, with its result document, grows to about the limit, plus up to
//! about 20% for its allocator's fragmentation, plus the input when the
//! input is passed whole. A name's buffer and the arrays grow with fallible
//! allocations (and a sequence run is upper-cased on the stack), so memory
//! that runs out below the limit stops the reading with
//! [`SeqColError::OutOfMemory`], a call failure in the bindings rather than
//! a verdict about the file, not an abort. The default 2 GiB holds about
//! 8.3 million records with 1-character names and about 7 million with
//! 16-25-byte names (1 GiB, the bound before `seqcol_memory_bytes`, held about
//! 4.16 and 3.6 million). The limit's rejection (and running out of memory) is
//! reported once the whole input was read, because a framing error later
//! in the input still wins.

use crate::Container;
use crate::diagnostics::Code;
use crate::engine::{Engine, LimitKind};
use crate::report::Diagnostic;
use crate::room_mark::TryGrow;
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
    ///
    /// Each canonical JSON array is streamed into the hasher, never held:
    /// the same bytes as [`canonical_strings`] and [`canonical_integers`]
    /// give, without a copy of the collection.
    pub fn level1(&self) -> SeqColLevel1 {
        let digest = |write: &dyn Fn(&mut Sha512)| {
            let mut hasher = Sha512::new();
            write(&mut hasher);
            BASE64URL_NOPAD.encode(&hasher.finalize()[..24])
        };
        SeqColLevel1 {
            names: digest(&|h| write_strings(&self.names, h)),
            lengths: digest(&|h| write_integers(&self.lengths, h)),
            sequences: digest(&|h| write_strings(&self.sequences, h)),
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

/// Where canonical JSON is written: a buffer, or a hasher (the level-1
/// digests stream it, so the bytes hashed are exactly the bytes a buffer
/// would hold).
trait Out {
    fn put(&mut self, bytes: &[u8]);
}

impl Out for Vec<u8> {
    fn put(&mut self, bytes: &[u8]) {
        self.extend_from_slice(bytes);
    }
}

impl Out for Sha512 {
    fn put(&mut self, bytes: &[u8]) {
        self.update(bytes);
    }
}

/// Canonical JSON of an array of strings: Python's `json.dumps` with
/// `ensure_ascii=False` (RFC 8785 for strings): `"` and `\` escaped, the
/// controls U+0000..U+001F as `\b \t \n \f \r` or `\u00xx`, every other
/// character as itself in UTF-8.
pub fn canonical_strings(items: &[String]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + items.iter().map(|s| s.len() + 3).sum::<usize>());
    write_strings(items, &mut out);
    out
}

fn write_strings(items: &[String], out: &mut impl Out) {
    out.put(b"[");
    for (index, item) in items.iter().enumerate() {
        if index > 0 {
            out.put(b",");
        }
        canonical_json_string(item, out);
    }
    out.put(b"]");
}

/// One canonical JSON string literal written to `out`: `"` and `\`
/// escaped, the controls U+0000..U+001F as `\b \t \n \f \r` or
/// `\u00xx`, every other byte as itself (refget's `ensure_ascii=False`,
/// RFC 8785 for these characters). Reused by [`SeqColLevel1::digest`]
/// (Tools #274); the encoding is injective, so distinct inputs never share
/// literal bytes. Runs of bytes that need no escape are written whole.
fn canonical_json_string(item: &str, out: &mut impl Out) {
    out.put(b"\"");
    let bytes = item.as_bytes();
    let mut start = 0;
    for (i, &byte) in bytes.iter().enumerate() {
        let escaped: &[u8] = match byte {
            b'"' => b"\\\"",
            b'\\' => b"\\\\",
            0x08 => b"\\b",
            b'\t' => b"\\t",
            b'\n' => b"\\n",
            0x0c => b"\\f",
            b'\r' => b"\\r",
            0x00..=0x1f => {
                out.put(&bytes[start..i]);
                out.put(format!("\\u{byte:04x}").as_bytes());
                start = i + 1;
                continue;
            }
            _ => continue,
        };
        out.put(&bytes[start..i]);
        out.put(escaped);
        start = i + 1;
    }
    out.put(&bytes[start..]);
    out.put(b"\"");
}

/// Canonical JSON of an array of non-negative integers.
pub fn canonical_integers(items: &[u64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(2 + items.len() * 8);
    write_integers(items, &mut out);
    out
}

fn write_integers(items: &[u64], out: &mut impl Out) {
    out.put(b"[");
    let mut digits = [0u8; 20];
    for (index, &item) in items.iter().enumerate() {
        if index > 0 {
            out.put(b",");
        }
        // The decimal digits, most significant first.
        let mut at = digits.len();
        let mut n = item;
        loop {
            at -= 1;
            digits[at] = b'0' + (n % 10) as u8;
            n /= 10;
            if n == 0 {
                break;
            }
        }
        out.put(&digits[at..]);
    }
    out.put(b"]");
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
    /// The collection would hold more than the engine's `seqcol_memory_bytes`
    /// limit (see [`RECORD_BYTES`]). The
    /// bindings report it as a rejection with this diagnostic.
    Limit(Box<Diagnostic>),
    /// Memory ran out below the limit: a condition of the host, not of the
    /// FASTA (read in chunks, or with more memory, the same input may be
    /// computed). The bindings report it as a call failure (`FH_E_RANGE`,
    /// Python `MemoryError`) with this message.
    OutOfMemory(String),
    /// A call-level failure.
    Engine(crate::EngineError),
}

impl From<StripError> for SeqColError {
    fn from(error: StripError) -> SeqColError {
        match error {
            StripError::Framing { diagnostic, .. } => SeqColError::Framing(diagnostic),
            StripError::Engine(e) => e.into(),
        }
    }
}

impl From<crate::EngineError> for SeqColError {
    fn from(error: crate::EngineError) -> SeqColError {
        match crate::gzip::decoder_memory(&error) {
            Some(message) => SeqColError::OutOfMemory(message),
            None => SeqColError::Engine(error),
        }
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

/// The bytes each record is counted as holding besides its name, against
/// the `seqcol_memory_bytes` limit: its sequence identifier and
/// length with their allocations, the three arrays' slots (which double as
/// they grow, the old and the new array held while they are copied) and
/// its share of the result document (the Wasm module's JSON). Measured
/// natively and in the module (`tests/seqcol_memory.rs`, the hosts' API
/// tests). A name counts twice its bytes as JSON: once in the collection,
/// once in the result.
pub const RECORD_BYTES: u64 = 256;

/// The bytes a collection is counted as holding before its first record:
/// the result document's fixed part (its keys, the digests and a warning)
/// with room to spare. With each name and record counted at least twice
/// their share of the document, the document is at most about half the
/// limit: a collection within 1 GiB always has a document within the Wasm
/// hosts' result bound (2^29 - 24 bytes). Above that (the default
/// `seqcol_memory_bytes` is 2 GiB) a Wasm host may refuse the document with
/// `FH_E_RANGE`; the native bindings have no such bound.
pub const DOCUMENT_BYTES: u64 = 1024;

/// The bytes of a name's characters as JSON writes them (`"` and `\\` as
/// two bytes, the other controls as up to six), so the limit also bounds the
/// result document.
fn json_bytes(bytes: &[u8]) -> u64 {
    bytes
        .iter()
        .map(|&b| match b {
            b'"' | b'\\' => 2,
            0x00..=0x1f => 6,
            _ => 1,
        })
        .sum()
}

/// The error when the host could not allocate what the collection needs
/// although the limit allowed it (a Wasm module whose memory is full, for
/// instance with the whole input held beside it): an error, not an abort.
fn allocation_error(max: u64, records: usize) -> SeqColError {
    SeqColError::OutOfMemory(format!(
        "memory ran out computing the sequence collection at record {records}, below the \
         seqcol_memory_bytes limit of {max} bytes; use a host with more memory, or read the input in \
         chunks if it was passed whole"
    ))
}

/// Test-only fault injection: make the collection's allocation fail at a
/// given record, as when memory runs out, so the bindings' mapping of
/// [`SeqColError::OutOfMemory`] can be tested without exhausting memory.
/// Without the `fault-injection` feature it is never set, and the module
/// has nothing public.
#[doc(hidden)]
pub mod fault {
    #[cfg(feature = "fault-injection")]
    static FAIL_AT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    /// Make every digester's allocation fail when it ends record `record`
    /// (counted from 1; 0 turns it off). Process-wide.
    #[cfg(feature = "fault-injection")]
    pub fn fail_allocation_at_record(record: usize) {
        FAIL_AT.store(record, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(feature = "fault-injection")]
    pub(super) fn fails_at(record: usize) -> bool {
        record == FAIL_AT.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(not(feature = "fault-injection"))]
    #[inline(always)]
    pub(super) fn fails_at(_: usize) -> bool {
        false
    }
}

/// The limit diagnostic: the limit, the records read when it was reached
/// (the same however the input is split) and the remedy.
fn limit_error(max: u64, records: usize) -> SeqColError {
    SeqColError::Limit(Box::new(Diagnostic::new(
        Code::LimitSeqColMemoryBytes,
        format!(
            "the sequence collection needs more than the seqcol_memory_bytes limit of {max} bytes \
             at record {records} (each record counts {RECORD_BYTES} bytes and twice its \
             name's bytes as JSON); raise the seqcol_memory_bytes limit to compute it"
        ),
    )))
}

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
    /// Whitespace seen in a sequence line since its last other character is
    /// part of the sequence only if another character follows on the line.
    /// It is hashed as it comes; this is the hasher and length from before
    /// it, restored if the line ends first. Nothing is buffered.
    pending: Option<(Sha512, u64)>,
    /// An incomplete multi-byte character and its expected length.
    partial: [u8; 4],
    partial_len: usize,
    partial_need: usize,
    /// The error that stopped the reading (not UTF-8, or the limit).
    failed: Option<SeqColError>,
    /// What the collection holds, as the limit counts it, and the limit.
    held: u64,
    max_held: u64,
    /// The last character was CR (a lone CR if the next is not LF).
    after_cr: bool,
    lone_cr: bool,
    /// Whether the name or the collection took memory in this feed.
    grew: bool,
}

impl Default for SeqColDigester {
    fn default() -> Self {
        SeqColDigester::new()
    }
}

impl SeqColDigester {
    /// A computer with no input yet, under the default `seqcol_memory_bytes`
    /// limit (2 GiB).
    pub fn new() -> SeqColDigester {
        SeqColDigester::with_memory_limit(
            LimitKind::SeqColMemoryBytes
                .default_value()
                .unwrap_or(u64::MAX),
        )
    }

    /// A computer whose collection may hold at most `max` bytes, as
    /// [`RECORD_BYTES`] counts them.
    pub fn with_memory_limit(max: u64) -> SeqColDigester {
        SeqColDigester {
            collection: SeqCol::default(),
            line: Line::Start,
            in_record: false,
            name: Vec::new(),
            hasher: Sha512::new(),
            length: 0,
            pending: None,
            partial: [0; 4],
            partial_len: 0,
            grew: false,
            partial_need: 0,
            failed: None,
            held: DOCUMENT_BYTES,
            max_held: max,
            after_cr: false,
            lone_cr: false,
        }
    }

    /// The input is not UTF-8. The collection is dropped first (nothing
    /// reads it after a data error): building the error allocates, and the
    /// collection may have taken the last free memory (review of #327).
    fn fail(&mut self) -> Result<(), SeqColError> {
        self.drop_collection();
        self.stop(SeqColError::Data(NOT_UTF8.to_owned()))
    }

    /// Release what the collection holds.
    fn drop_collection(&mut self) {
        self.collection = SeqCol::default();
        self.name = Vec::new();
    }

    fn stop(&mut self, error: SeqColError) -> Result<(), SeqColError> {
        self.failed = Some(error.clone());
        Err(error)
    }

    /// Count `bytes` more against the limit.
    fn hold(&mut self, bytes: u64) -> Result<(), SeqColError> {
        self.held = self.held.saturating_add(bytes);
        if self.held > self.max_held {
            return self.over();
        }
        Ok(())
    }

    /// The records read, counting the current one.
    fn records(&self) -> usize {
        self.collection.names.len() + usize::from(self.in_record)
    }

    /// Stop with the error `make` builds from the records read, dropping
    /// the collection first (nothing reads it again): when memory ran out,
    /// building the error's message needs memory too.
    fn stop_holding(&mut self, make: fn(u64, usize) -> SeqColError) -> Result<(), SeqColError> {
        let records = self.records();
        self.drop_collection();
        self.stop(make(self.max_held, records))
    }

    /// The limit is reached in the current record.
    fn over(&mut self) -> Result<(), SeqColError> {
        self.stop_holding(limit_error)
    }

    /// Memory ran out before the limit was reached.
    fn out_of_memory(&mut self) -> Result<(), SeqColError> {
        self.stop_holding(allocation_error)
    }

    /// Stop the reading as out of memory, as when one of the collection's
    /// allocations fails: the collection is dropped, and this call and every
    /// later one return [`SeqColError::OutOfMemory`] (or, with the collection
    /// dropped too, the error that stopped the reading before). For a binding
    /// that finds too little memory left beside the collection to finish its
    /// call safely: the Wasm module, when its emergency block was spent and
    /// cannot be taken back (Tools#320).
    pub fn fail_out_of_memory(&mut self) -> SeqColError {
        if self.failed.is_some() {
            self.drop_collection();
            return self.failed.clone().expect("checked above");
        }
        match self.out_of_memory() {
            Err(error) => error,
            Ok(()) => unreachable!("out_of_memory always stops"),
        }
    }

    /// Feed the next bytes. After an error every call returns it again.
    pub fn feed(&mut self, data: &[u8]) -> Result<(), SeqColError> {
        self.grew = false;
        self.read(data)?;
        // What the collection took may have been all that was left. A feed
        // that took nothing (sequence only) leaves it as it was.
        if self.grew && !crate::strip::small_room() {
            return self.out_of_memory();
        }
        Ok(())
    }

    fn read(&mut self, mut data: &[u8]) -> Result<(), SeqColError> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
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
        // The whitespace before is sequence after all: it is hashed already.
        self.pending = None;
        // Upper-cased through a buffer on the stack: no allocation, however
        // long the run.
        let mut upper = [0u8; 4096];
        for piece in bytes.chunks(upper.len()) {
            let upper = &mut upper[..piece.len()];
            upper.copy_from_slice(piece);
            upper.make_ascii_uppercase();
            self.hasher.update(&*upper);
        }
        self.length += bytes.len() as u64;
    }

    /// One complete character, `bytes` its UTF-8 encoding (validated here).
    fn character(&mut self, bytes: &[u8]) -> Result<(), SeqColError> {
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
                self.drop_pending();
            }
            self.line = Line::Start;
            return Ok(());
        }
        if self.line == Line::Start {
            self.line = if character == '>' {
                self.end_record()?;
                self.in_record = true;
                self.hold(RECORD_BYTES)?;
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
                self.hold(2 * json_bytes(bytes))?;
                self.push_name(bytes)?;
                self.line = Line::Name;
            }
            Line::Name if whitespace => self.line = Line::AfterName,
            Line::Name => {
                self.hold(2 * json_bytes(bytes))?;
                self.push_name(bytes)?;
            }
            Line::BeforeName | Line::AfterName | Line::Ignored => {}
            Line::Sequence if whitespace => {
                if self.pending.is_none() {
                    self.pending = Some((self.hasher.clone(), self.length));
                }
                self.hasher.update(bytes);
                self.length += bytes.len() as u64;
            }
            Line::Sequence => self.sequence_bytes(bytes),
        }
        Ok(())
    }

    /// Append to the name. Growing its buffer allocates the new capacity
    /// while the old one is still held, so the growth itself must fit the
    /// limit too (with what is held already): otherwise one huge name would
    /// need about twice the limit (a trap on a 2 GiB Wasm host). The growth
    /// steps depend only on the bytes, so the error does not depend on the
    /// split. The check counts the name's bytes twice (as `held` charges
    /// them) and its old and new buffers as well, so one name can be at most
    /// about 0.4 of the limit when its length is a power of 2, and only
    /// about 0.2 of it just past a power of 2 (the step to the next power
    /// needs 5 times the old capacity).
    fn push_name(&mut self, bytes: &[u8]) -> Result<(), SeqColError> {
        let needed = self.name.len() + bytes.len();
        let capacity = self.name.capacity();
        if needed > capacity {
            let target = needed.max(capacity.saturating_mul(2)).max(8);
            let peak = self
                .held
                .saturating_add(capacity as u64)
                .saturating_add(target as u64);
            if peak > self.max_held {
                return self.over();
            }
            self.grew = true;
            if self.name.try_grow_exact(target - self.name.len()).is_err() {
                return self.out_of_memory();
            }
        }
        self.name.extend_from_slice(bytes);
        Ok(())
    }

    /// Undo the whitespace hashed since the line's last other character.
    fn drop_pending(&mut self) {
        if let Some((hasher, length)) = self.pending.take() {
            self.hasher = hasher;
            self.length = length;
        }
    }

    /// Add the current record to the collection. The arrays grow with
    /// fallible allocations, so a host whose memory runs out below the limit
    /// gets an error, not an abort.
    fn end_record(&mut self) -> Result<(), SeqColError> {
        self.drop_pending();
        if !self.in_record {
            return Ok(());
        }
        self.grew = true;
        let c = &mut self.collection;
        let mut sequence = String::new();
        if fault::fails_at(c.names.len() + 1)
            || c.names.try_grow(1).is_err()
            || c.lengths.try_grow(1).is_err()
            || c.sequences.try_grow(1).is_err()
            || sequence.try_grow_exact(35).is_err()
        {
            return self.out_of_memory();
        }
        let mut name = String::from_utf8(std::mem::take(&mut self.name))
            .expect("name bytes are validated UTF-8 characters");
        // The buffer doubled as the name grew: keep only the name.
        name.shrink_to_fit();
        let hash = std::mem::replace(&mut self.hasher, Sha512::new()).finalize();
        sequence.push_str("SQ.");
        BASE64URL_NOPAD.encode_append(&hash[..24], &mut sequence);
        let c = &mut self.collection;
        c.names.push(name);
        c.lengths.push(self.length);
        c.sequences.push(sequence);
        self.length = 0;
        Ok(())
    }

    /// The collection after the last chunk.
    pub fn finish(mut self) -> Result<SeqCol, SeqColError> {
        if let Some(error) = self.failed.take() {
            return Err(error);
        }
        if self.partial_need > 0 {
            self.drop_collection();
            return Err(SeqColError::Data(NOT_UTF8.to_owned()));
        }
        self.end_record()?;
        if self.lone_cr || self.after_cr {
            // Fallible too: the last record may have taken the last free
            // memory (review of #327).
            let mut warning = String::new();
            if self.collection.warnings.try_grow(1).is_err()
                || warning.try_grow_exact(LONE_CR.len()).is_err()
            {
                self.out_of_memory()?;
            }
            warning.push_str(LONE_CR);
            self.collection.warnings.push(warning);
        }
        Ok(self.collection)
    }
}

/// A strip sink feeding the digester. After a data error it discards what
/// follows, so the strip stage still frames the whole input and a framing
/// error anywhere wins, however the input is read.
struct Sink {
    digester: SeqColDigester,
    error: Option<SeqColError>,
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
                digester: self.seqcol_digester(),
                error: None,
            };
            // Framing (and call) errors first, wherever they are; then the
            // first data or limit error.
            self.strip_reader(Container::Fasta, reader, &mut sink)?;
            if let Some(e) = sink.error.take() {
                return Err(e);
            }
            sink.digester.finish()
        })
    }

    /// A [`SeqColDigester`] under this engine's `seqcol_memory_bytes` limit (not
    /// `in_memory_decompressed_bytes`, which only bounds the FHR header
    /// lines the strip stage holds before the collection starts).
    pub fn seqcol_digester(&self) -> SeqColDigester {
        SeqColDigester::with_memory_limit(
            self.limit(LimitKind::SeqColMemoryBytes).unwrap_or(u64::MAX),
        )
    }

    /// [`Engine::seqcol_reader`] over bytes.
    pub fn seqcol_bytes(&self, input: &[u8]) -> Result<SeqCol, SeqColError> {
        self.seqcol_reader(input)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(error: SeqColError) -> String {
        match error {
            SeqColError::Data(m) | SeqColError::OutOfMemory(m) => m,
            SeqColError::Limit(d) | SeqColError::Framing(d) => d.code.to_owned(),
            SeqColError::Engine(e) => e.to_string(),
        }
    }

    fn collect(data: &[u8]) -> Result<SeqCol, String> {
        let mut digester = SeqColDigester::new();
        digester.feed(data).map_err(message)?;
        digester.finish().map_err(message)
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
    fn whitespace_runs_are_hashed_not_held() {
        // Inner whitespace is sequence, trailing whitespace is not, however
        // the line is split; the digester holds no copy of either.
        let run = " \t".repeat(50_000);
        let data = format!(">a\nA{run}C{run}\n>b\n{run}G{run}");
        let c = collect(data.as_bytes()).unwrap();
        let inner = format!("A{run}C");
        assert_eq!(c.lengths, [inner.len() as u64, run.len() as u64 + 1]);
        assert_eq!(
            c.sequences[0],
            format!("SQ.{}", sha512t24u(inner.as_bytes()))
        );
        assert_eq!(
            c.sequences[1],
            format!("SQ.{}", sha512t24u(format!("{run}G").as_bytes()))
        );
        for size in [1, 7, 4096] {
            let mut d = SeqColDigester::new();
            for chunk in data.as_bytes().chunks(size) {
                d.feed(chunk).unwrap();
            }
            assert_eq!(d.finish().unwrap(), c, "chunks of {size}");
        }
    }

    fn limited(data: &[u8], max: u64, size: usize) -> Result<SeqCol, SeqColError> {
        let mut d = SeqColDigester::with_memory_limit(max);
        for chunk in data.chunks(size) {
            if let Err(e) = d.feed(chunk) {
                // Every later call repeats the error.
                assert!(matches!(d.feed(b">x\n"), Err(SeqColError::Limit(_))));
                return Err(e);
            }
        }
        d.finish()
    }

    #[test]
    fn the_collection_is_bounded_by_the_limit() {
        // One huge name.
        let name = [b">".as_slice(), &[b'a'; 10_000], b"\nACGT\n"].concat();
        // Many records.
        let records = b">r\nA\n".repeat(1_000);
        for size in [1, 61, 1 << 20] {
            for (data, max) in [(&name, 5_000), (&records, 1_000 * RECORD_BYTES)] {
                match limited(data, max, size) {
                    Err(SeqColError::Limit(d)) => {
                        assert_eq!(d.code, "LIMIT.seqcol-memory-bytes");
                        assert!(
                            d.message
                                .contains(&format!("seqcol_memory_bytes limit of {max} bytes"))
                        );
                        assert!(d.message.contains("raise the seqcol_memory_bytes limit"));
                    }
                    other => panic!("{size}: {other:?}"),
                }
            }
            // Exactly within the limit (the document's fixed part, each
            // 1-byte name counted twice, and room for the last name's 8-byte
            // buffer): computed; one byte less is over.
            let fits = DOCUMENT_BYTES + 1_000 * (RECORD_BYTES + 2) + 8;
            assert_eq!(limited(&records, fits, size).unwrap().names.len(), 1_000);
            assert!(matches!(
                limited(&records, fits - 1, size),
                Err(SeqColError::Limit(_))
            ));
            // A name counts twice, and its buffer's last step (8,192 to
            // 16,384 bytes, at the 8,193rd byte) needs both buffers.
            let fits = DOCUMENT_BYTES + RECORD_BYTES + 2 * 8_193 + 8_192 + 16_384;
            assert!(limited(&name, fits, size).is_ok());
            assert!(matches!(
                limited(&name, fits - 1, size),
                Err(SeqColError::Limit(_))
            ));
        }
    }

    #[test]
    fn the_default_limit_is_seqcol_memory_bytes() {
        // 2 GiB, the seqcol_memory_bytes default, not the 1 GiB of
        // in_memory_decompressed_bytes (specs/019).
        assert_eq!(SeqColDigester::new().max_held, 1 << 31);
        assert_eq!(SeqColDigester::default().max_held, 1 << 31);
        let engine = Engine::new().unwrap();
        assert_eq!(engine.seqcol_digester().max_held, 1 << 31);
        // Each limit bounds only its own stage.
        let engine = crate::EngineBuilder::new()
            .limit(LimitKind::InMemoryDecompressedBytes, 4096)
            .build()
            .unwrap();
        assert_eq!(engine.seqcol_digester().max_held, 1 << 31);
        let engine = crate::EngineBuilder::new()
            .limit(LimitKind::SeqColMemoryBytes, 4096)
            .build()
            .unwrap();
        assert_eq!(engine.seqcol_digester().max_held, 4096);
        let engine = crate::EngineBuilder::new()
            .raise_limit(LimitKind::SeqColMemoryBytes, 3 << 30)
            .build()
            .unwrap();
        assert_eq!(engine.seqcol_digester().max_held, 3 << 30);
    }

    #[test]
    fn a_binding_can_stop_the_reading_as_out_of_memory() {
        // Tools#320: the Wasm module stops a stream whose memory ran too low.
        let mut d = SeqColDigester::new();
        d.feed(b">a\nAC\n>bb\nG").unwrap();
        let e = d.fail_out_of_memory();
        let SeqColError::OutOfMemory(m) = &e else {
            panic!("{e:?}");
        };
        assert!(
            m.starts_with("memory ran out computing the sequence collection at record 2,"),
            "{m}"
        );
        assert!(d.collection.names.is_empty() && d.name.capacity() == 0);
        assert!(matches!(d.feed(b"T\n"), Err(SeqColError::OutOfMemory(n)) if &n == m));
        assert!(matches!(d.fail_out_of_memory(), SeqColError::OutOfMemory(n) if &n == m));
        assert!(matches!(d.finish(), Err(SeqColError::OutOfMemory(n)) if &n == m));
        // An earlier error stays, and the collection is dropped all the same.
        let mut d = SeqColDigester::new();
        assert!(matches!(
            d.feed(b">a\nA\n>b\n\xff"),
            Err(SeqColError::Data(_))
        ));
        assert!(matches!(d.fail_out_of_memory(), SeqColError::Data(_)));
        assert!(d.collection.names.is_empty());
        assert!(matches!(d.finish(), Err(SeqColError::Data(_))));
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
