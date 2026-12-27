// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Header-block framing of FASTA, GFA and GFF3 bytes (FORMAT.md R1, R7, R10;
//! FHGFF3.md G1), as an incremental push parser.
//!
//! This is a port of `sequence_parts` in the Python reference
//! (`bioheaders/__init__.py`, toolkit 0.13.1): lines are split exactly as
//! `bytes.splitlines(keepends=True)` would split the whole input (a line ends at
//! LF, CRLF or a CR not followed by LF), each FHR line of the leading header
//! block is one header part, every other byte is data, and an end marker is
//! emitted at the first record. Later FHR lines are rejected.

use crate::diagnostics::Code;
use crate::room_mark::TryGrow;

const BOM: &[u8] = b"\xef\xbb\xbf";
const GFF3_FASTA: &[u8] = b"##FASTA";
const VERSION_PREFIX: &[u8] = b"##gff-version";

/// The sequence container family being framed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// FASTA (FHR, FHP and FHT headers), prefix `;~`.
    Fasta,
    /// GFA, prefix `#~`.
    Gfa,
    /// GFF3 (FHGFF3 headers), prefix `#~` after a `##gff-version 3` line.
    Gff3,
}

impl Kind {
    /// The header line prefix.
    pub fn prefix(self) -> &'static [u8] {
        match self {
            Kind::Fasta => b";~",
            Kind::Gfa | Kind::Gff3 => b"#~",
        }
    }
}

/// A framed part of the input.
#[derive(Debug, PartialEq, Eq)]
pub enum Part<'a> {
    /// One complete header line (prefix and terminator included), with its
    /// 1-based line number.
    Header(&'a [u8], u64),
    /// Other bytes, in order; pieces may split lines.
    Data(&'a [u8]),
    /// The header block ended (first record); emitted once.
    End,
}

/// A framing failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FramingError {
    /// Registry code.
    pub code: Code,
    /// Python-compatible message.
    pub message: String,
    /// 1-based line, when known.
    pub line: Option<u64>,
}

impl FramingError {
    fn new(code: Code, message: impl Into<String>, line: Option<u64>) -> FramingError {
        FramingError {
            code,
            message: message.into(),
            line,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LineKind {
    Header,
    Data,
    MaybeBlank,
}

/// Whether `line` (terminator ignored) is a G1 `##gff-version` line.
pub fn is_gff3_version_line(line: &[u8]) -> bool {
    let text = rstrip(line, b"\r\n");
    let Some(rest) = text.strip_prefix(b"##gff-version 3") else {
        return false;
    };
    let mut rest = rest;
    if rest.first() == Some(&b'.') {
        // .x.y with ASCII digits.
        let mut parts = 0;
        while rest.first() == Some(&b'.') && parts < 2 {
            let digits = rest[1..].iter().take_while(|b| b.is_ascii_digit()).count();
            if digits == 0 {
                return false;
            }
            rest = &rest[1 + digits..];
            parts += 1;
        }
        if parts != 2 {
            return false;
        }
    }
    rest.iter().all(|b| *b == b' ' || *b == b'\t')
}

fn rstrip<'a>(data: &'a [u8], chars: &[u8]) -> &'a [u8] {
    let mut end = data.len();
    while end > 0 && chars.contains(&data[end - 1]) {
        end -= 1;
    }
    &data[..end]
}

/// Python `bytes.strip()` whitespace: space, \t, \n, \r, \x0b, \x0c.
pub(crate) fn is_py_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

/// Count line terminators in `data`, given whether the previous byte was CR
/// (LF, CRLF and a CR not followed by LF each end one line).
pub fn count_lines(data: &[u8], after_cr: bool) -> u64 {
    let mut count = bytecount::count(data, b'\n') as u64;
    if after_cr && data.first() == Some(&b'\n') {
        count -= 1; // the second byte of a CRLF split between chunks
    }
    if memchr::memchr(b'\r', data).is_some() {
        let cr = bytecount::count(data, b'\r') as u64;
        let crlf = memchr::memmem::find_iter(data, b"\r\n").count() as u64;
        count += cr - crlf;
    }
    count
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    memchr::memmem::find(haystack, needle)
}

/// How many copies of the header-line bytes a sequence read holds at its
/// peak: the retained lines (checksum scan), their decoded metadata texts and
/// the joined YAML document parsed from them.
pub const HEADER_COPIES: u64 = 3;

/// The 1-based header byte (prefixes and line breaks counted, from the start
/// of the header block) at which the header block crosses `header_bytes`:
/// the first byte past the limit.
pub(crate) fn header_bytes_crossed_at(header_bytes: u64) -> u64 {
    header_bytes.saturating_add(1)
}

/// The 1-based header byte at which the header block crosses
/// `in_memory_decompressed_bytes`: each header byte is charged
/// [`HEADER_COPIES`] bytes as it is framed, so the limit is crossed at the
/// first byte whose charge, with every header byte before it, is over the
/// limit (`HEADER_COPIES * n > limit`, so `n = limit / HEADER_COPIES + 1`).
///
/// When a header byte crosses both limits at once (the same byte), the
/// header-bytes limit is reported; otherwise the one crossed at the earlier
/// byte is, however the input is split (Tools#319).
pub(crate) fn memory_crossed_at(in_memory_decompressed_bytes: u64) -> u64 {
    in_memory_decompressed_bytes / HEADER_COPIES + 1
}

/// The incremental framer.
pub struct Framer {
    kind: Kind,
    prefix: &'static [u8],
    versioned: Option<bool>,
    pending: Vec<u8>,
    started: bool,
    in_header: bool,
    line: Option<LineKind>,
    first_line: Vec<u8>,
    /// Whether line 1 so far has a byte that is not blank.
    first_line_text: bool,
    /// Leading spaces and tabs of line 1 counted so far.
    first_blank: usize,
    parts: Vec<u8>,
    header_line_number: u64,
    header_size: u64,
    header_count: u64,
    lines: u64,
    tail: Vec<u8>,
    after_cr: bool,
    max_header_bytes: u64,
    max_header_lines: u64,
    max_retained_bytes: u64,
    total: u64,
    ended: bool,
    header_only: bool,
    /// Whether the buffers grow fallibly ([`Framer::fallible_memory`]),
    /// and whether one could not.
    fallible: bool,
    out_of_memory: bool,
}

/// Grow `buffer` by `extra` bytes (amortized, or exactly), fallibly when
/// `fallible`: `Err` when memory ran out, or when the growth left too little
/// for an error's message (`strip::small_room_beside`: `buffer` is then empty).
fn grow(buffer: &mut Vec<u8>, extra: usize, exact: bool, fallible: bool) -> Result<(), ()> {
    let had = buffer.capacity();
    match (fallible, exact) {
        (true, true) => buffer.try_grow_exact(extra).map_err(|_| ())?,
        (true, false) => buffer.try_grow(extra).map_err(|_| ())?,
        (false, true) => buffer.reserve_exact(extra),
        (false, false) => buffer.reserve(extra),
    }
    if fallible && buffer.capacity() != had && !crate::strip::small_room_beside(buffer) {
        return Err(());
    }
    Ok(())
}

impl Framer {
    /// A framer for `kind` with the header byte and line limits.
    pub fn new(kind: Kind, max_header_bytes: u64, max_header_lines: u64) -> Framer {
        Framer {
            kind,
            prefix: kind.prefix(),
            versioned: None,
            pending: Vec::new(),
            started: false,
            in_header: true,
            line: None,
            first_line: Vec::new(),
            first_line_text: false,
            first_blank: 0,
            parts: Vec::new(),
            header_line_number: 0,
            header_size: 0,
            header_count: 0,
            lines: 0,
            tail: Vec::new(),
            after_cr: false,
            max_header_bytes,
            max_header_lines,
            max_retained_bytes: u64::MAX,
            total: 0,
            ended: false,
            header_only: false,
            fallible: false,
            out_of_memory: false,
        }
    }

    /// Grow the buffers the header phase holds (the line being framed, a
    /// held piece, GFF3's line 1) fallibly: when memory runs out, `push`
    /// fails and [`Framer::out_of_memory`] is true, so an in-memory strip
    /// can report it rather than abort or trap (spec 017 T013g). The error
    /// `push` returns then is not a verdict; callers that set this must
    /// check [`Framer::out_of_memory`] first.
    pub(crate) fn fallible_memory(mut self) -> Framer {
        self.fallible = true;
        self
    }

    /// Whether a fallible buffer could not grow ([`Framer::fallible_memory`]).
    pub(crate) fn out_of_memory(&self) -> bool {
        self.out_of_memory
    }

    /// The error `push` returns when memory ran out (only with
    /// [`Framer::fallible_memory`]).
    fn ran_out(&mut self) -> FramingError {
        self.out_of_memory = true;
        FramingError::new(
            Code::LimitDecompressed,
            "memory ran out holding the header block",
            None,
        )
    }

    /// Frame the header block only (Validate): bytes after the block's end are
    /// neither scanned nor emitted, so the verdict never depends on how much of
    /// the body was read. A late FHR line (R10) is a whole-input check, made
    /// only when the whole input is framed (Verify).
    pub fn header_only(mut self) -> Framer {
        self.header_only = true;
        self
    }

    /// Bound the memory retained for header lines to `limit` bytes
    /// (`in_memory_decompressed_bytes`, FR-031). Each header byte is held
    /// [`HEADER_COPIES`] times before evaluation, so the check is made on that
    /// multiple, before the line buffer grows. Body bytes are never retained
    /// and stay unbounded in total. Of this limit and `header_bytes`, the
    /// one crossed at the earlier header byte is reported
    /// ([`memory_crossed_at`], [`header_bytes_crossed_at`]).
    pub fn with_memory_limit(mut self, limit: u64) -> Framer {
        self.max_retained_bytes = limit;
        self
    }

    /// Whether the header block has ended.
    pub fn header_done(&self) -> bool {
        !self.in_header
    }

    /// Total bytes pushed so far.
    pub fn total_bytes(&self) -> u64 {
        self.total
    }

    /// Feed one chunk (`None` marks the end of input).
    pub fn push(
        &mut self,
        chunk: Option<&[u8]>,
        out: &mut dyn FnMut(Part<'_>),
    ) -> Result<(), FramingError> {
        if self.out_of_memory {
            // A buffer that could not grow was given back.
            return Err(self.ran_out());
        }
        if let Some(c) = chunk {
            self.total += c.len() as u64;
        }
        let is_final = chunk.is_none();
        if self.in_header {
            // Borrow the chunk when nothing is pending: a whole input held in
            // memory is not copied just to frame its header block.
            let data: std::borrow::Cow<'_, [u8]> = match chunk {
                None => std::mem::take(&mut self.pending).into(),
                Some(c) if !self.pending.is_empty() => {
                    let mut d = std::mem::take(&mut self.pending);
                    if grow(&mut d, c.len(), false, self.fallible).is_err() {
                        return Err(self.ran_out());
                    }
                    d.extend_from_slice(c);
                    d.into()
                }
                Some(c) => c.into(),
            };
            let position = self.header_phase(&data, is_final, out)?;
            if self.in_header {
                let rest = &data[position..];
                let mut pending = Vec::new();
                if grow(&mut pending, rest.len(), true, self.fallible).is_err() {
                    return Err(self.ran_out());
                }
                pending.extend_from_slice(rest);
                self.pending = pending;
                if is_final && self.line == Some(LineKind::Header) {
                    let line = self.header_line_number;
                    out(Part::Header(&self.parts, line));
                    self.parts.clear();
                }
                return Ok(());
            }
            self.ended = true;
            out(Part::End);
            if self.header_only {
                return Ok(());
            }
            let rest = &data[position..];
            if !rest.is_empty() {
                self.data_phase(rest, out)?;
            }
            return Ok(());
        }
        match chunk {
            None => Ok(()),
            Some([]) => Ok(()),
            Some(_) if self.header_only => Ok(()),
            Some(c) => self.data_phase(c, out),
        }
    }

    /// Process header-block bytes; returns the position of unprocessed bytes.
    fn header_phase(
        &mut self,
        data: &[u8],
        is_final: bool,
        out: &mut dyn FnMut(Part<'_>),
    ) -> Result<usize, FramingError> {
        let prefix = self.prefix;
        let fasta = self.kind == Kind::Fasta;
        let gff3 = self.kind == Kind::Gff3;
        if !self.started {
            if data.len() < BOM.len() && !is_final {
                return Ok(0);
            }
            if data.starts_with(BOM) {
                return Err(FramingError::new(
                    Code::R7ByteOrderMark,
                    "FASTA/GFA files must not begin with a UTF-8 byte order mark",
                    Some(1),
                ));
            }
            self.started = true;
        }
        let size = data.len();
        let mut position = 0usize;
        while position < size {
            if self.line.is_none() {
                let rest = &data[position..];
                if rest.len() < prefix.len() && !is_final {
                    break;
                }
                if gff3 && self.lines > 0 {
                    if rest.len() < GFF3_FASTA.len() && !is_final {
                        break;
                    }
                    if rest.starts_with(GFF3_FASTA) {
                        self.in_header = false;
                        break;
                    }
                }
                if rest.starts_with(prefix) {
                    if gff3 && self.versioned != Some(true) {
                        return Err(FramingError::new(
                            Code::G1HeaderBeforeVersion,
                            "FHGFF3 header lines must follow ##gff-version 3 on line 1",
                            Some(self.lines + 1),
                        ));
                    }
                    self.line = Some(LineKind::Header);
                    self.header_line_number = self.lines + 1;
                } else if fasta && rest.starts_with(b">") {
                    self.in_header = false;
                    break;
                } else if fasta || rest.starts_with(b"#") {
                    self.line = Some(LineKind::Data);
                } else {
                    self.line = Some(LineKind::MaybeBlank);
                }
            }
            let next = memchr::memchr2(b'\n', b'\r', &data[position..]).map(|i| i + position);
            let (mut end, mut complete) = match next {
                Some(index) => (index + 1, true),
                None => (size, false),
            };
            if complete && data[end - 1] == b'\r' {
                if end < size {
                    if data[end] == b'\n' {
                        end += 1;
                    }
                } else if !is_final {
                    end -= 1;
                    complete = false;
                }
            }
            let piece = &data[position..end];
            let held_cr = !complete && !is_final && data.get(end) == Some(&b'\r');
            if gff3 && self.lines == 0 && self.versioned.is_none() {
                if self.line == Some(LineKind::Header) {
                    return Err(FramingError::new(
                        Code::G1HeaderBeforeVersion,
                        "FHGFF3 header lines must follow ##gff-version 3 on line 1",
                        Some(1),
                    ));
                }
                // Line 1 is too long only when its first `max_header_bytes + 1`
                // bytes cannot settle whether it is a version line: judged
                // by position, never by how much one piece holds, so a long
                // line that is plainly data passes for every split (review
                // of #291).
                let limit = usize::try_from(self.max_header_bytes)
                    .unwrap_or(usize::MAX)
                    .saturating_add(1);
                // Only the first `limit + 1` bytes are kept: they settle it
                // (one past the limit tells a line longer than the limit from
                // one exactly at it), and the rest of the line only counts
                // for whether it holds text. Copying it all would hold a
                // second copy of an input that is one long line (review of
                // #305).
                let cap = limit.saturating_add(1);
                let take = &piece[..piece.len().min(cap.saturating_sub(self.first_line.len()))];
                // Grown by doubling up to the cap when a later piece does not
                // fit, not straight to the cap: a raised header limit would
                // reserve it whole for a short line split across pieces
                // (review of #313: a gzip `##gff` / `-version 3` split
                // reserved 1 GiB). Each step leaves the old block behind, so
                // the peak is three times the line kept (`framer_room`).
                let needed = self.first_line.len() + take.len();
                if needed > self.first_line.capacity() {
                    let target = if self.first_line.is_empty() {
                        needed
                    } else {
                        needed
                            .max(self.first_line.capacity().saturating_mul(2))
                            .min(cap)
                    };
                    let extra = target - self.first_line.len();
                    if grow(&mut self.first_line, extra, true, self.fallible).is_err() {
                        return Err(self.ran_out());
                    }
                }
                self.first_line.extend_from_slice(take);
                self.first_line_text |= piece.iter().any(|b| !is_py_space(*b));
                // Leading blanks, counted once as line 1 grows.
                self.first_blank += self.first_line[self.first_blank..]
                    .iter()
                    .take_while(|b| matches!(b, b' ' | b'\t'))
                    .count();
                // A CR held at the end of a piece does not end line 1 here:
                // it is presented again with the next piece, which says
                // whether an LF follows, and line 1 is judged then with its
                // line break counted as when it is read whole (review of
                // #318: a line 1 at or one byte over the limit, split just
                // after its CR, passed where the whole line is G1).
                let line_done = complete || is_final;
                let len = self.first_line.len();
                if len >= limit && !(len == limit && (line_done || held_cr)) {
                    let text = rstrip(&self.first_line[..limit], b"\r\n");
                    let stripped = &text[self.first_blank.min(text.len())..];
                    if stripped.starts_with(VERSION_PREFIX) || VERSION_PREFIX.starts_with(stripped)
                    {
                        return Err(FramingError::new(
                            Code::G1BadVersionLine,
                            "GFF3 line 1 is too long to be a ##gff-version line",
                            Some(1),
                        ));
                    }
                }
                let text = rstrip(&self.first_line, b"\r\n");
                let stripped = &text[self.first_blank.min(text.len())..];
                let looks_version = stripped.starts_with(VERSION_PREFIX);
                if looks_version && line_done {
                    if !is_gff3_version_line(text) {
                        return Err(FramingError::new(
                            Code::G1BadVersionLine,
                            "GFF3 line 1 must be '##gff-version 3' with an optional .x.y version \
                             (FAIR-bioHeaders-Specification docs/FHGFF3.md G1)",
                            Some(1),
                        ));
                    }
                    self.versioned = Some(true);
                } else if looks_version || (!line_done && VERSION_PREFIX.starts_with(stripped)) {
                    // An unfinished first line may still become a version line.
                } else {
                    self.versioned = Some(false);
                }
            }
            // GFF3 line 1 is judged whole (G1): while it may still become a
            // version line, the header phase does not end, however the input
            // is split (review of #289; a blank-led `##gff-version 3x` is
            // G1 read whole and must be in pieces too).
            let line_one_open = gff3 && self.lines == 0 && self.versioned.is_none();
            // Line 1's earlier pieces count too: they were passed on while
            // it was open, so a blank last piece must not hide them (review
            // of #291).
            let text = piece.iter().any(|b| !is_py_space(*b))
                || (gff3 && self.lines == 0 && self.first_line_text);
            if self.line == Some(LineKind::MaybeBlank) && !line_one_open && text {
                self.in_header = false;
                break;
            }
            if self.line == Some(LineKind::Header) {
                self.header_size += piece.len() as u64;
                // Both limits count header bytes from the start of the block,
                // so each is crossed at a fixed header byte, whatever the
                // pieces: the one crossed first in byte order is reported
                // (decided 2026-12-13; Tools#319), not the one checked first
                // on the piece that crossed both.
                let over_bytes = self.header_size > self.max_header_bytes;
                let over_memory = self.header_size > self.max_retained_bytes / HEADER_COPIES;
                if over_bytes
                    && (!over_memory
                        || header_bytes_crossed_at(self.max_header_bytes)
                            <= memory_crossed_at(self.max_retained_bytes))
                {
                    return Err(FramingError::new(
                        Code::LimitHeaderBytes,
                        format!(
                            "FHR header lines exceed the {} MiB size limit",
                            mib(self.max_header_bytes)
                        ),
                        Some(self.header_line_number),
                    ));
                }
                if over_memory {
                    return Err(FramingError::new(
                        Code::LimitDecompressed,
                        // The limit, not the bytes counted so far: those depend
                        // on where the input was split when the check failed.
                        format!(
                            "FHR header lines held in memory ({HEADER_COPIES} copies) \
                             exceed the in-memory limit of {} bytes",
                            self.max_retained_bytes
                        ),
                        Some(self.header_line_number),
                    ));
                }
                if grow(&mut self.parts, piece.len(), false, self.fallible).is_err() {
                    return Err(self.ran_out());
                }
                self.parts.extend_from_slice(piece);
            } else if !piece.is_empty() {
                out(Part::Data(piece));
            }
            position = end;
            if !complete {
                break;
            }
            self.lines += 1;
            if self.line == Some(LineKind::Header) {
                self.header_count += 1;
                if self.header_count > self.max_header_lines {
                    return Err(FramingError::new(
                        Code::LimitHeaderLines,
                        format!(
                            "FHR header lines exceed the {} line limit",
                            self.max_header_lines
                        ),
                        Some(self.header_line_number),
                    ));
                }
                out(Part::Header(&self.parts, self.header_line_number));
                self.parts.clear();
            }
            self.line = None;
        }
        Ok(position)
    }

    fn data_phase(
        &mut self,
        chunk: &[u8],
        out: &mut dyn FnMut(Part<'_>),
    ) -> Result<(), FramingError> {
        let prefix = self.prefix;
        let mut late: Option<i64> = None;
        let mut consider = |start: i64| {
            late = Some(match late {
                Some(current) => current.min(start),
                None => start,
            });
        };
        if !self.tail.is_empty() {
            let mut joined = self.tail.clone();
            joined.extend_from_slice(&chunk[..chunk.len().min(prefix.len())]);
            for terminator in *b"\n\r" {
                let mut needle = vec![terminator];
                needle.extend_from_slice(prefix);
                if let Some(found) = find(&joined, &needle) {
                    if found < self.tail.len() {
                        consider(found as i64 - self.tail.len() as i64 + 1);
                    }
                }
            }
        }
        let last = prefix[prefix.len() - 1];
        if chunk.contains(&last) {
            for terminator in *b"\n\r" {
                let mut needle = vec![terminator];
                needle.extend_from_slice(prefix);
                if let Some(found) = find(chunk, &needle) {
                    consider(found as i64 + 1);
                }
            }
        }
        if let Some(start) = late {
            if start > 0 {
                self.lines += count_lines(&chunk[..start as usize], self.after_cr);
            }
            return Err(FramingError::new(
                Code::R10LateHeader,
                format!(
                    "FHR header line after sequence data at line {}",
                    self.lines + 1
                ),
                Some(self.lines + 1),
            ));
        }
        self.lines += count_lines(chunk, self.after_cr);
        self.after_cr = chunk.last() == Some(&b'\r');
        let keep = prefix.len();
        let mut tail = std::mem::take(&mut self.tail);
        tail.extend_from_slice(&chunk[chunk.len().saturating_sub(keep)..]);
        let cut = tail.len().saturating_sub(keep);
        self.tail = tail[cut..].to_vec();
        out(Part::Data(chunk));
        Ok(())
    }
}

fn mib(bytes: u64) -> u64 {
    bytes / (1 << 20)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tools#319: the header byte at which each limit is crossed.
    #[test]
    fn the_crossing_points() {
        assert_eq!(HEADER_COPIES, 3);
        assert_eq!(header_bytes_crossed_at(300), 301);
        assert_eq!(memory_crossed_at(900), 301);
        assert_eq!(memory_crossed_at(902), 301);
        assert_eq!(memory_crossed_at(903), 302);
        assert_eq!(memory_crossed_at(899), 300);
        assert_eq!(header_bytes_crossed_at(u64::MAX), u64::MAX);
        assert_eq!(memory_crossed_at(u64::MAX), u64::MAX / 3 + 1);
    }

    type Framed = (Vec<(Vec<u8>, u64)>, Vec<u8>, bool);

    /// Review of #313 (F1): GFF3's line 1 split across pieces grows by
    /// doubling up to what is kept, not straight to the header limit: under
    /// a raised limit a short version line reserved the limit whole (1 GiB
    /// here).
    #[test]
    fn gff3_line_one_grows_by_doubling_not_to_the_limit() {
        for fallible in [false, true] {
            let mut framer = Framer::new(Kind::Gff3, 1 << 30, 10_000);
            if fallible {
                framer = framer.fallible_memory();
            }
            let mut sink = |_: Part<'_>| {};
            framer.push(Some(b"##gff"), &mut sink).unwrap();
            framer.push(Some(b"-vers"), &mut sink).unwrap();
            framer.push(Some(b"ion 3"), &mut sink).unwrap();
            assert!(
                framer.first_line.capacity() <= 64,
                "{}",
                framer.first_line.capacity()
            );
            framer
                .push(Some(b"\n#~schema: x\nchr1\t.\tgene\n"), &mut sink)
                .unwrap();
            framer.push(None, &mut sink).unwrap();
            assert!(!framer.out_of_memory());
        }
    }

    fn frame(kind: Kind, input: &[u8], chunk: usize) -> Result<Framed, FramingError> {
        let mut framer = Framer::new(kind, 1 << 20, 10_000);
        let mut headers = Vec::new();
        let mut data = Vec::new();
        let mut ended = false;
        let mut sink = |part: Part<'_>| match part {
            Part::Header(line, number) => headers.push((line.to_vec(), number)),
            Part::Data(bytes) => data.extend_from_slice(bytes),
            Part::End => ended = true,
        };
        for piece in input.chunks(chunk.max(1)) {
            framer.push(Some(piece), &mut sink)?;
        }
        framer.push(None, &mut sink)?;
        Ok((headers, data, ended))
    }

    #[test]
    fn fasta_header_block_any_chunking() {
        let input = b";~schema: x\r\n; comment\n;~genome: g\r>seq\nACGT\n";
        for size in 1..input.len() + 1 {
            let (headers, data, ended) = frame(Kind::Fasta, input, size).unwrap();
            assert_eq!(headers.len(), 2, "chunk {size}");
            assert_eq!(headers[0].0, b";~schema: x\r\n");
            assert_eq!(headers[1], (b";~genome: g\r".to_vec(), 3));
            assert_eq!(data, b"; comment\n>seq\nACGT\n");
            assert!(ended);
        }
    }

    #[test]
    fn late_header_is_rejected_with_line() {
        let input = b";~a: 1\n>s\nAC\n;~b: 2\n";
        for size in 1..input.len() + 1 {
            let error = frame(Kind::Fasta, input, size).unwrap_err();
            assert_eq!(error.code, Code::R10LateHeader, "chunk {size}");
            assert_eq!(error.line, Some(4), "chunk {size}");
        }
    }

    #[test]
    fn bom_is_rejected() {
        let error = frame(Kind::Fasta, b"\xef\xbb\xbf;~a: 1\n", 1).unwrap_err();
        assert_eq!(error.code, Code::R7ByteOrderMark);
    }

    #[test]
    fn gfa_blank_lines_and_comments() {
        let (headers, data, _) =
            frame(Kind::Gfa, b"#~a: 1\n\n# c\n#~b: 2\nH\tVN:Z:1.0\n", 4).unwrap();
        assert_eq!(headers.len(), 2);
        assert_eq!(data, b"\n# c\nH\tVN:Z:1.0\n");
    }

    #[test]
    fn gff3_version_line_rules() {
        assert!(is_gff3_version_line(b"##gff-version 3\n"));
        assert!(is_gff3_version_line(b"##gff-version 3.1.26 \t\r\n"));
        assert!(!is_gff3_version_line(b"##gff-version 3.1\n"));
        assert!(!is_gff3_version_line(b"##gff-version 2\n"));
        for size in 1..10 {
            let (headers, _, ended) =
                frame(Kind::Gff3, b"##gff-version 3\n#~a: 1\nchr1\t.\n", size).unwrap();
            assert_eq!(headers.len(), 1);
            assert!(ended);
            assert_eq!(
                frame(Kind::Gff3, b"#~a: 1\n", size).unwrap_err().code,
                Code::G1HeaderBeforeVersion
            );
            assert_eq!(
                frame(Kind::Gff3, b"##gff-version 2\n#~a: 1\n", size)
                    .unwrap_err()
                    .code,
                Code::G1BadVersionLine
            );
        }
    }

    /// Review of #289 (5a): a GFF3 line 1 that starts with blanks is judged
    /// whole, so every split frames it as the whole input does (G1 for a
    /// bad version line, which the reference reports too).
    #[test]
    fn gff3_blank_led_line_one_is_split_independent() {
        let inputs: [&[u8]; 8] = [
            // Review of #291: line 1 settled by a blank last piece.
            b" \t ##\n#~a: 1\n",
            b"  ##\n#~aaaaaa",
            b"\t\t\t\t##gff-version 3x\n##sequence-region\n",
            b"  ##gff-version 3\n#~a: 1\nchr1\t.\n",
            b" \t##gff\tx\n#~a: 1\n",
            b"\t\t##gff-version 3\r\nchr1\n",
            b"\t##gff-versio",
            b"\t##gff-version 2",
        ];
        for input in inputs {
            let whole = frame(Kind::Gff3, input, input.len());
            for size in 1..input.len() {
                let split = frame(Kind::Gff3, input, size);
                match (&whole, &split) {
                    (Ok(a), Ok(b)) => assert_eq!(a, b, "{input:?} chunk {size}"),
                    (Err(a), Err(b)) => assert_eq!(a.code, b.code, "{input:?} chunk {size}"),
                    _ => panic!("{input:?} chunk {size}: {whole:?} vs {split:?}"),
                }
            }
        }
        assert_eq!(
            frame(Kind::Gff3, inputs[2], 3).unwrap_err().code,
            Code::G1BadVersionLine
        );
    }

    /// Review of #291 (finding 2): "too long" is judged by position. A line
    /// 1 longer than the limit that is plainly data passes for every split;
    /// one whose first limit + 1 bytes cannot settle it (blanks, or a
    /// version line still running) is G1 for every split.
    #[test]
    fn gff3_long_line_one_is_judged_by_position() {
        let limit = 64u64;
        let frame_at = |input: &[u8], chunk: usize| {
            let mut framer = Framer::new(Kind::Gff3, limit, 10_000);
            let mut sink = |_part: Part<'_>| {};
            for piece in input.chunks(chunk) {
                framer.push(Some(piece), &mut sink)?;
            }
            framer.push(None, &mut sink)
        };
        let data_line = [b"chr1\t".as_slice(), &[b'A'; 200], b"\nchr2\n"].concat();
        let blanks = [&[b' '; 100][..], b"##gff-version 3\n"].concat();
        let version = [b"##gff-version 3".as_slice(), &[b' '; 100], b"\n"].concat();
        let exact = [&[b' '; 49][..], b"##gff-version 3"].concat(); // 64 bytes, unended
        for size in [1, 2, 7, 64, 65, 1000] {
            assert!(frame_at(&data_line, size).is_ok(), "data chunk {size}");
            for long in [&blanks, &version] {
                assert_eq!(
                    frame_at(long, size).unwrap_err().code,
                    Code::G1BadVersionLine,
                    "chunk {size}"
                );
            }
            assert!(frame_at(&exact, size).is_ok(), "exact chunk {size}");
        }
    }

    /// Review of #305 (M2): a line 1 far longer than the limit is judged
    /// from its first `limit + 1` bytes, and only those are kept: a whole
    /// input that is one long line is not copied.
    #[test]
    fn gff3_long_line_one_keeps_only_what_settles_it() {
        let limit = 64u64;
        let long = 1 << 20;
        for (head, ok) in [
            (b"chr1\t".as_slice(), true),
            (b"##gff-version 3", false),
            (b"  ", true),
        ] {
            for size in [1000, long + head.len()] {
                let input = [head, &vec![b'A'; long][..]].concat();
                let mut framer = Framer::new(Kind::Gff3, limit, 10_000);
                let mut sink = |_part: Part<'_>| {};
                let mut result = Ok(());
                for piece in input.chunks(size) {
                    result = framer.push(Some(piece), &mut sink);
                    if result.is_err() {
                        break;
                    }
                }
                if result.is_ok() {
                    result = framer.push(None, &mut sink);
                }
                assert!(
                    framer.first_line.capacity() <= 4 * (limit as usize + 2),
                    "{head:?} chunk {size}: kept {}",
                    framer.first_line.capacity()
                );
                match result {
                    Ok(()) => assert!(ok, "{head:?} chunk {size}"),
                    Err(e) => {
                        assert!(!ok, "{head:?} chunk {size}: {e:?}");
                        assert_eq!(e.code, Code::G1BadVersionLine);
                    }
                }
            }
        }
    }

    #[test]
    fn count_lines_handles_split_crlf() {
        assert_eq!(count_lines(b"a\r\nb\rc\n", false), 3);
        assert_eq!(count_lines(b"\nx", true), 0);
    }
}
