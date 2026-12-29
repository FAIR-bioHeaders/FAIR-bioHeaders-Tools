// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The two passes over the sequence: hash it, then write it.

use super::*;

/// What pass 1 of a combine leaves for pass 2.
pub(crate) struct FirstPass {
    stamp: Arc<Stamp>,
    keys: std::collections::hash_map::RandomState,
    seen: (u64, u64),
    pub(super) checksum: String,
    pub(super) header: Vec<u8>,
    warnings: Vec<Diagnostic>,
}

impl FirstPass {
    pub(super) fn summary(self, output_bytes: u64) -> CombineSummary {
        CombineSummary {
            checksum: self.checksum,
            header_type: self.stamp.header_type.clone(),
            output_bytes,
            warnings: self.warnings,
        }
    }
}

pub(super) fn invalid(message: String) -> CombineError {
    CombineError::Engine(EngineError::InvalidArgument { message })
}

/// The failure of a [`CombineStream`] whose second pass differs from its
/// first ([`CombineError::is_sequence_changed`]).
const SEQUENCE_CHANGED: &str =
    "the sequence changed while combining (the second pass differs from the first)";

impl CombineError {
    /// Whether this is a [`CombineStream`]'s refusal of a second pass that
    /// differs from the first (an [`EngineError::InvalidArgument`], as
    /// [`Engine::combine_path`]'s for a file that changed): a binding can
    /// tell it from other argument errors without reading the message.
    pub fn is_sequence_changed(&self) -> bool {
        matches!(self, CombineError::Engine(EngineError::InvalidArgument { message })
            if message == SEQUENCE_CHANGED)
    }
}

/// The error when pass 2 did not read the bytes pass 1 hashed: `sequence`
/// is the path read twice, `None` for a [`CombineStream`] (whose host fed
/// both passes).
fn changed(sequence: Option<&Path>) -> CombineError {
    invalid(match sequence {
        Some(sequence) if descriptor_path(sequence) => format!(
            "input {} cannot be read twice (combine reads the sequence twice); \
             copy it to a file first",
            sequence.display()
        ),
        Some(sequence) => format!(
            "input {} changed while combining (it differs between the two \
             reads)",
            sequence.display()
        ),
        None => SEQUENCE_CHANGED.to_owned(),
    })
}

/// Read `reader` to its end in 64 KiB reads (`strip_reader`'s), handing
/// each read to `push`.
pub(super) fn read_chunks(
    mut reader: impl std::io::Read,
    mut push: impl FnMut(&[u8]) -> Result<(), CombineError>,
) -> Result<(), CombineError> {
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let read = reader.read(&mut buffer).map_err(|e| EngineError::io(&e))?;
        if read == 0 {
            return Ok(());
        }
        push(&buffer[..read])?;
    }
}

/// The message of [`CombineError::OutOfMemory`] from a chunked combine.
pub(super) fn stream_out_of_memory() -> CombineError {
    CombineError::OutOfMemory(
        "memory ran out combining in chunks (the header block, the GFF3 version line or the \
         output of one call); use a host with more memory"
            .to_owned(),
    )
}

/// The diagnostic of a GFF3 lead that is not a version line
/// ([`split_lead`]'s).
pub(super) fn bad_version_line() -> CombineError {
    rejected(Diagnostic::new(
        Code::G1BadVersionLine,
        "GFF3 must begin with ##gff-version 3, optionally with a .x.y version \
         (FAIR-bioHeaders-Specification docs/FHGFF3.md G1)",
    ))
}

/// What the dry run of an in-memory combine's strip measured
/// ([`Engine::measure_sequence`]; spec 017 T087).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Measured {
    /// The stripped payload's exact size.
    pub(super) payload: usize,
    /// The removed header lines' bytes.
    pub(super) header: usize,
    /// GFF3 only: the payload's line 1 (its lead), up to and including its
    /// first CR or LF, as [`Engine::lead_room`] counts a plain input's.
    pub(super) first_line: usize,
}

/// The dry run's sink: for GFF3 it follows the payload's line 1
/// ([`LeadCheck`]), and keeps it only while it is a version line that has
/// not ended (at most what the framer lets through: `header_bytes` + 2
/// bytes and one decoder piece), for the rejection of a payload that is
/// that one line ([`Engine::measure_sequence`]). It keeps nothing else.
pub(super) struct LeadSink {
    pub(super) lead: Option<LeadCheck>,
    pub(super) unended: Vec<u8>,
    /// Whether `unended` could not grow.
    pub(super) out_of_memory: bool,
}

impl Write for LeadSink {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if let Some(lead) = &mut self.lead {
            lead.feed(data);
            if lead.ended || lead.state == LeadState::No {
                self.unended = Vec::new();
            } else {
                // Still open: all of `data` is line 1.
                if !grow_beside(&mut self.unended, data.len()) {
                    self.out_of_memory = true;
                    return Err(std::io::ErrorKind::OutOfMemory.into());
                }
                self.unended.extend_from_slice(data);
            }
        }
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// [`is_gff3_version_line`] of the payload's line 1 (what [`split_lead`]
/// judges), decided as the bytes pass, holding none of them: the literal
/// `##gff-version 3`, then either nothing, spaces and tabs, or `.x.y` with
/// ASCII digits followed by spaces and tabs.
#[derive(Default)]
pub(super) struct LeadCheck {
    state: LeadState,
    /// Line 1's length so far, its CR or LF included once seen.
    pub(super) length: usize,
    pub(super) ended: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LeadState {
    /// This many bytes of the literal matched.
    Literal(usize),
    /// In `.x.y`: part 1 or 2, and the digits of that part so far.
    Version { part: u8, digits: usize },
    /// Spaces and tabs after the version.
    Blanks,
    /// Not a version line.
    No,
}

impl Default for LeadState {
    fn default() -> LeadState {
        LeadState::Literal(0)
    }
}

/// The literal a GFF3 version line starts with ([`is_gff3_version_line`]).
const VERSION_LITERAL: &[u8] = b"##gff-version 3";

impl LeadCheck {
    pub(super) fn feed(&mut self, data: &[u8]) {
        if self.ended {
            return;
        }
        let (text, end) = match memchr::memchr2(b'\n', b'\r', data) {
            Some(i) => (&data[..i], true),
            None => (data, false),
        };
        self.length = self.length.saturating_add(text.len() + usize::from(end));
        self.ended = end;
        for &b in text {
            if self.state == LeadState::No {
                break;
            }
            self.state = match self.state {
                LeadState::Literal(n) if n < VERSION_LITERAL.len() => {
                    if b == VERSION_LITERAL[n] {
                        LeadState::Literal(n + 1)
                    } else {
                        LeadState::No
                    }
                }
                LeadState::Literal(_) => match b {
                    b'.' => LeadState::Version { part: 1, digits: 0 },
                    b' ' | b'\t' => LeadState::Blanks,
                    _ => LeadState::No,
                },
                LeadState::Version { part, digits } => match b {
                    b'0'..=b'9' => LeadState::Version {
                        part,
                        digits: digits + 1,
                    },
                    b'.' if part == 1 && digits > 0 => LeadState::Version { part: 2, digits: 0 },
                    b' ' | b'\t' if part == 2 && digits > 0 => LeadState::Blanks,
                    _ => LeadState::No,
                },
                LeadState::Blanks => match b {
                    b' ' | b'\t' => LeadState::Blanks,
                    _ => LeadState::No,
                },
                LeadState::No => LeadState::No,
            };
        }
    }

    pub(super) fn is_version_line(&self) -> bool {
        match self.state {
            LeadState::Literal(n) => n == VERSION_LITERAL.len(),
            LeadState::Version { part, digits } => part == 2 && digits > 0,
            LeadState::Blanks => true,
            LeadState::No => false,
        }
    }
}

/// A strip sink for one pass: it holds back the GFF3 lead line, then
/// writes (pass 2) lead, final header and body, and digests every stripped
/// byte with a keyed hash (both passes). Pass 1 also feeds the checksum
/// stream: lead, placeholder header and body. Pass 2 does not hash with
/// SHA-512/256 again; its digest and length must equal pass 1's.
///
/// The lead is kept up to [`Pass::lead_cap`] bytes. A longer one is never a
/// version line: the framer refuses a line 1 that could still be one once
/// it is longer than the `header_bytes` limit (G1, "too long"), so a lead
/// past the cap is refused as [`split_lead`] would refuse it, when it ends,
/// without holding it (its bytes are still digested, hashed and written as
/// before).
pub(super) struct Pass<W> {
    stamp: Arc<Stamp>,
    pub(super) lead: Vec<u8>,
    /// The most lead bytes kept, whether more came, and whether the last
    /// lead byte was a CR (whose LF may follow in the next piece).
    lead_cap: usize,
    lead_overlong: bool,
    lead_cr: bool,
    pub(super) lead_done: bool,
    /// Pass 1: the placeholder header (written when the pass starts; its
    /// error is reported where the reference reports it, once the lead is
    /// known), and the checksum stream.
    placeholder: Option<Result<Vec<u8>, CombineError>>,
    hasher: Option<crate::Verifier>,
    digest: std::collections::hash_map::DefaultHasher,
    length: u64,
    /// Pass 2: the writer and the final header.
    writer: Option<(W, Vec<u8>)>,
    written: u64,
    error: Option<CombineError>,
    /// Whether the lead grows fallibly, and whether it could not.
    fallible: bool,
    out_of_memory: bool,
}

impl<W: Write> Pass<W> {
    fn new(
        stamp: Arc<Stamp>,
        placeholder: Option<Result<Vec<u8>, CombineError>>,
        writer: Option<(W, Vec<u8>)>,
        keys: &std::collections::hash_map::RandomState,
        fallible: bool,
    ) -> Pass<W> {
        use std::hash::BuildHasher;
        let lead_cap = stamp
            .engine
            .size_limit(LimitKind::HeaderBytes)
            .saturating_add(16);
        Pass {
            stamp,
            lead: Vec::new(),
            lead_cap,
            lead_overlong: false,
            lead_cr: false,
            lead_done: false,
            placeholder,
            hasher: None,
            digest: keys.build_hasher(),
            length: 0,
            writer,
            written: 0,
            error: None,
            fallible,
            out_of_memory: false,
        }
    }

    /// The keyed digest and length of every stripped byte seen.
    fn seen(&self) -> (u64, u64) {
        use std::hash::Hasher;
        (self.digest.finish(), self.length)
    }

    /// Start the body: the lead is complete (or there is none).
    fn start(&mut self) -> Result<(), CombineError> {
        if self.stamp.kind == Kind::Gff3 {
            if self.lead_overlong {
                return Err(bad_version_line());
            }
            split_lead(&self.lead)?;
        }
        if let Some((writer, header)) = &mut self.writer {
            writer.write_all(&self.lead)?;
            writer.write_all(header)?;
            self.written += (self.lead.len() + header.len()) as u64;
        }
        if let Some(placeholder) = self.placeholder.take() {
            let placeholder = placeholder?;
            if self.fallible {
                // The checksum stream's framer copies the lead, beside what
                // it takes for the header after it: a long lead's copies
                // alone use up the room the call reserved.
                let lead = self.lead.len().saturating_mul(room::PER_LEAD_BYTE);
                let header = placeholder.len().saturating_mul(room::PER_HEADER_BYTE);
                reserve_room(
                    lead.saturating_add(header).saturating_add(STREAM_ROOM),
                    "hash the GFF3 version line",
                )?;
            }
            self.hasher = Some(self.stamp.hasher_with(&self.lead, &placeholder)?);
        }
        self.lead_done = true;
        Ok(())
    }

    /// Keep `bytes` of the lead (up to the cap).
    fn keep(&mut self, bytes: &[u8]) -> Result<(), CombineError> {
        if let Some(&last) = bytes.last() {
            self.lead_cr = last == b'\r';
        }
        if self.lead_overlong {
            return Ok(());
        }
        if self.lead.len().saturating_add(bytes.len()) > self.lead_cap {
            self.lead_overlong = true;
            self.lead = Vec::new();
            return Ok(());
        }
        if self.fallible && !grow_beside(&mut self.lead, bytes.len()) {
            self.out_of_memory = true;
            return Err(stream_out_of_memory());
        }
        self.lead.extend_from_slice(bytes);
        Ok(())
    }

    fn body(&mut self, data: &[u8]) -> Result<(), CombineError> {
        if data.is_empty() {
            return Ok(());
        }
        // A framing failure stops the stream; the checksum reports it.
        if let Some(hasher) = self.hasher.as_mut() {
            hasher.feed(data)?;
        }
        if let Some((writer, _)) = &mut self.writer {
            writer.write_all(data)?;
            self.written += data.len() as u64;
        }
        Ok(())
    }

    fn push(&mut self, mut data: &[u8]) -> Result<(), CombineError> {
        {
            use std::hash::Hasher;
            self.digest.write(data);
            self.length += data.len() as u64;
        }
        if !self.lead_done && self.stamp.kind != Kind::Gff3 {
            self.start()?;
        }
        if !self.lead_done && !data.is_empty() {
            // The lead ends at the first CR or LF; a CR needs one more byte
            // to know whether an LF follows.
            if self.lead_cr {
                if data[0] == b'\n' {
                    self.keep(b"\n")?;
                    data = &data[1..];
                }
                self.start()?;
            } else {
                match memchr::memchr2(b'\n', b'\r', data) {
                    None => {
                        self.keep(data)?;
                        data = &[];
                    }
                    Some(i) if data[i] == b'\n' => {
                        self.keep(&data[..=i])?;
                        data = &data[i + 1..];
                        self.start()?;
                    }
                    Some(i) => {
                        self.keep(&data[..=i])?;
                        data = &data[i + 1..];
                        if let Some(&next) = data.first() {
                            if next == b'\n' {
                                self.keep(b"\n")?;
                                data = &data[1..];
                            }
                            self.start()?;
                        }
                    }
                }
            }
        }
        if self.lead_done {
            self.body(data)?;
        }
        Ok(())
    }

    fn end(&mut self) -> Result<(), CombineError> {
        if !self.lead_done {
            self.start()?;
        }
        Ok(())
    }

    fn take_hasher(&mut self) -> Result<crate::Verifier, CombineError> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        self.end()?;
        Ok(self.hasher.take().expect("started"))
    }

    /// Bytes written (lead, header and body).
    fn finish_writing(&mut self) -> Result<u64, CombineError> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        self.end()?;
        if let Some((writer, _)) = &mut self.writer {
            writer.flush()?;
        }
        Ok(self.written)
    }
}

impl<W: Write> Write for Pass<W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.error.is_some() {
            return Err(std::io::Error::other("combine failed"));
        }
        match self.push(data) {
            Ok(()) => Ok(data.len()),
            Err(e) => {
                self.error = Some(e);
                Err(std::io::Error::other("combine failed"))
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A pass's failure from the strip stage's error: memory that ran out
/// first (a chunked combine's fallible buffers), then the sink's own error,
/// then the strip stage's.
fn classify<W: Write>(pump: &mut StripPump<Pass<W>>, error: StripError) -> CombineError {
    let out_of_memory = pump.out_of_memory();
    let pass = pump.writer_mut();
    if out_of_memory || pass.out_of_memory {
        return match crate::strip::decoder_memory_of(&Err::<(), _>(error)) {
            Some(message) => CombineError::OutOfMemory(message),
            None => stream_out_of_memory(),
        };
    }
    if let Some(e) = pass.error.take() {
        return e;
    }
    CombineError::from(error)
}

/// Pass 1 in push form: the strip pipeline into a [`Pass`] that hashes.
pub(super) struct HashPass {
    pub(super) pump: StripPump<Pass<std::io::Sink>>,
    keys: std::collections::hash_map::RandomState,
}

impl HashPass {
    pub(super) fn new(stamp: Arc<Stamp>, fallible: bool) -> Result<HashPass, CombineError> {
        let keys = std::collections::hash_map::RandomState::new();
        let placeholder = stamp.header(PLACEHOLDER);
        let engine = stamp.engine.clone();
        let container = stamp.container;
        let pass = Pass::new(stamp, Some(placeholder), None, &keys, fallible);
        let pump = StripPump::new(&engine, container, pass)?;
        let pump = if fallible { pump.fallible() } else { pump };
        Ok(HashPass { pump, keys })
    }

    /// The next input (`None`: the end).
    pub(super) fn push(&mut self, chunk: Option<&[u8]>) -> Result<(), CombineError> {
        self.pump
            .push_input(chunk)
            .map_err(|e| classify(&mut self.pump, e))
    }

    /// The lead kept so far.
    pub(super) fn lead_len(&mut self) -> usize {
        self.pump.writer_mut().lead.len()
    }

    /// Whether the checksum stream has its header (the lead is known).
    pub(super) fn started(&mut self) -> bool {
        self.pump.writer_mut().lead_done
    }

    /// End of input: the checksum, the final header and its validation.
    pub(super) fn finish(mut self) -> Result<FirstPass, CombineError> {
        self.push(None)?;
        let mut pass = self.pump.into_writer();
        let hasher = pass.take_hasher()?;
        let seen = pass.seen();
        let stamp = pass.stamp.clone();
        let checksum = stamp.checksum(hasher)?;
        let (header, warnings) = stamp.finish(&pass.lead, &checksum)?;
        Ok(FirstPass {
            stamp,
            keys: self.keys,
            seen,
            checksum,
            header,
            warnings,
        })
    }
}

/// Pass 1 of a restamp whose record is known only once the input's header
/// block has ended (specs/020 P9, `migrate`): the caller runs its own strip
/// pipeline, holds the stripped bytes until it knows the record, then
/// pushes every stripped byte here in order, the GFF3 version line first.
/// It hashes `lead + placeholder header + body` and digests the stripped
/// stream exactly as [`HashPass`] does, so [`CombineStream::writing`] can
/// write and check pass 2.
pub(crate) struct Restamp {
    pass: Pass<std::io::Sink>,
    keys: std::collections::hash_map::RandomState,
    /// The stream's header working room (see `Engine::stream_header_room`
    /// and [`CombineStream::hash`], whose per-call reservation this mirrors):
    /// reserved before a push while the lead is still held, `STREAM_ROOM`
    /// once it is not.
    header_room: usize,
}

impl Restamp {
    /// A restamp of `record` for a sequence of `container` (explicit).
    pub(crate) fn new(
        engine: &Engine,
        record: &Value,
        container: Container,
    ) -> Result<Restamp, CombineError> {
        let stamp = Stamp::new(engine, record, container)?;
        // Counting the header takes the writer's memory beside its output;
        // a migration's record holds edited values no metadata room covers.
        reserve_room(serialize::working_room(&stamp.record), "write the header")?;
        engine.reserve_header_room(&stamp)?;
        let header_room = engine.stream_header_room(&stamp);
        let keys = std::collections::hash_map::RandomState::new();
        let placeholder = stamp.header(PLACEHOLDER);
        let pass = Pass::new(Arc::new(stamp), Some(placeholder), None, &keys, true);
        Ok(Restamp {
            pass,
            keys,
            header_room,
        })
    }

    /// The next stripped bytes. Like [`CombineStream::hash`], each call
    /// reserves its working room first (on Wasm only, see [`room`]), so a
    /// memory-exhausted migration fails with the documented clean
    /// [`CombineError::OutOfMemory`] instead of trapping inside the pass.
    pub(crate) fn push(&mut self, data: &[u8]) -> Result<(), CombineError> {
        if self.pass.out_of_memory {
            return Err(stream_out_of_memory());
        }
        if !data.is_empty() {
            let room = if self.pass.lead_done {
                STREAM_ROOM
            } else {
                self.header_room
            };
            reserve_room(room, "restamp in chunks")?;
        }
        self.pass.push(data)
    }

    /// End of pass 1: the checksum, and the final header checked as
    /// [`HashPass::finish`] checks it.
    pub(crate) fn finish(mut self) -> Result<FirstPass, CombineError> {
        // Again the room the header took in the pass: the migration made
        // since holds the record's values too.
        let lead = self.pass.lead.len().saturating_mul(room::PER_LEAD_BYTE);
        let room = self.header_room.saturating_add(lead);
        reserve_room(room, "restamp the header")?;
        let hasher = self.pass.take_hasher()?;
        let seen = self.pass.seen();
        let stamp = self.pass.stamp.clone();
        let checksum = stamp.checksum(hasher)?;
        let (header, warnings) = stamp.finish(&self.pass.lead, &checksum)?;
        Ok(FirstPass {
            stamp,
            keys: self.keys,
            seen,
            checksum,
            header,
            warnings,
        })
    }
}

impl FirstPass {
    /// The stamped checksum.
    pub(crate) fn checksum(&self) -> &str {
        &self.checksum
    }

    /// The final header (without the GFF3 version line).
    pub(crate) fn header(&self) -> &[u8] {
        &self.header
    }

    /// Advisory diagnostics from validating the stamped header.
    pub(crate) fn warnings(&self) -> &[Diagnostic] {
        &self.warnings
    }

    /// The bytes pass 2 writes: the stripped stream plus the header.
    pub(crate) fn output_bytes(&self) -> u64 {
        self.seen.1.saturating_add(self.header.len() as u64)
    }
}

/// Pass 2 in push form: the strip pipeline into a [`Pass`] that writes.
pub(super) struct WritePass<W: Write> {
    pub(super) pump: StripPump<Pass<W>>,
}

impl<W: Write> WritePass<W> {
    pub(super) fn new(
        first: &FirstPass,
        writer: W,
        fallible: bool,
    ) -> Result<WritePass<W>, CombineError> {
        let pass = Pass::new(
            first.stamp.clone(),
            None,
            Some((writer, first.header.clone())),
            &first.keys,
            fallible,
        );
        let pump = StripPump::new(&first.stamp.engine, first.stamp.container, pass)?;
        let pump = if fallible { pump.fallible() } else { pump };
        Ok(WritePass { pump })
    }

    pub(super) fn push(&mut self, chunk: Option<&[u8]>) -> Result<(), CombineError> {
        self.pump
            .push_input(chunk)
            .map_err(|e| classify(&mut self.pump, e))
    }

    /// End of input: the bytes written, once the stripped stream is known
    /// to be pass 1's (`sequence` names it in the error).
    pub(super) fn finish(
        &mut self,
        first: &FirstPass,
        sequence: Option<&Path>,
    ) -> Result<u64, CombineError> {
        self.push(None)?;
        let pass = self.pump.writer_mut();
        let written = pass.finish_writing()?;
        if pass.seen() != first.seen {
            return Err(changed(sequence));
        }
        Ok(written)
    }

    pub(super) fn writer(&mut self) -> &mut W {
        &mut self
            .pump
            .writer_mut()
            .writer
            .as_mut()
            .expect("pass 2 writes")
            .0
    }
}

impl WritePass<OutputBuffer> {
    /// [`WritePass::push`], an output buffer that could not grow being
    /// memory running out (not the I/O error the pass reports for its
    /// writer).
    pub(super) fn push_out(&mut self, chunk: Option<&[u8]>) -> Result<(), CombineError> {
        let pushed = self.push(chunk);
        self.out_of_memory(pushed)
    }

    /// [`WritePass::finish`], as [`WritePass::push_out`].
    pub(super) fn finish_out(&mut self, first: &FirstPass) -> Result<u64, CombineError> {
        let written = self.finish(first, None);
        self.out_of_memory(written)
    }

    fn out_of_memory<T>(&mut self, result: Result<T, CombineError>) -> Result<T, CombineError> {
        match result {
            Err(_) if self.writer().out_of_memory => Err(stream_out_of_memory()),
            other => other,
        }
    }
}

/// The output of a [`CombineStream`] call: a buffer grown fallibly.
#[derive(Default)]
pub(super) struct OutputBuffer {
    pub(super) bytes: Vec<u8>,
    pub(super) out_of_memory: bool,
}

impl Write for OutputBuffer {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        // Beyond the presized room (rare): amortized growth, or exactly
        // what is needed when that does not fit.
        let had = self.bytes.capacity();
        if (self.bytes.try_grow(data.len()).is_err()
            && self.bytes.try_grow_exact(data.len()).is_err())
            || (self.bytes.capacity() != had && !small_room_beside(&mut self.bytes))
        {
            self.out_of_memory = true;
            return Err(std::io::Error::other("out of memory"));
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
