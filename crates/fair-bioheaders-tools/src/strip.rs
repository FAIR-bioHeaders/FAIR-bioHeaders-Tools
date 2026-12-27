// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Byte-preserving strip (Tools#214, writer slice 1): remove the leading
//! header-block FHR lines and change nothing else.
//!
//! The output is *the input's bytes minus the leading header-block lines
//! that carry the FHR prefix* (`;~` FASTA, `#~` GFA and GFF3), each removed
//! unit being one complete line, prefix, content and terminator together
//! ([`crate::framing`]'s block model, shared with the reader — there is no
//! second header parser here). Everything else passes through verbatim:
//! line-terminator styles (LF, CRLF, CR), blank lines, ordinary comments
//! inside or after the block, the FHGFF3 `##gff-version 3` line (it is DATA,
//! never header), the final newline or its absence, and trailing bytes.
//!
//! Strip is FRAMING-ONLY, exactly like the reference: it validates nothing
//! else. A header whose checksum or metadata is garbage strips successfully;
//! composition with `verify` (which rejects such records) is the caller's
//! layer, as in the bridge CLI and the MP production chain. A file with no
//! header is the identity case (succeeds, all bytes preserved); a file that
//! is only a header yields empty output; a late prefix line after the block
//! ends fails with the framing rule's diagnostic (R10) and, on the atomic
//! path, nothing is returned.
//!
//! Compression: gzip/BGZF INPUT is decompressed by the engine (hosts never
//! decompress, matching the reader contract). The OUTPUT is always plain
//! decompressed bytes: strip RECOVERS THE PAYLOAD EXACTLY but does not
//! reproduce original compressed-container bytes, and this module writes no
//! compression at all (the reference CLI's `.gz`/`.bgz` output re-encoding is
//! an application-layer BGZF policy, out of this slice with `combine`).
//!
//! Streaming: [`Engine::strip_reader`] examines the first 16 decompressed
//! bytes for container detection, or more while they are all blank (up to
//! 64 KiB; one in-flight piece is buffered transiently until that is
//! decided, then released) and retains only the framer's
//! bounded header lines and decoder buffers — payload bytes flow through
//! without retention. On the
//! streaming path a late-header rejection can surface AFTER bytes were
//! written; the error reports `written_bytes` truthfully. Callers needing the
//! reference's all-or-nothing behavior compose `verify` first or write to a
//! temporary file and rename — exactly how the bridge CLI achieves atomicity
//! at the application layer; this is a documented difference in WHERE the
//! guarantee lives, not in which inputs succeed.
//!
//! Paths: [`Engine::strip_path`] streams one file into another with the
//! all-or-nothing guarantee of the reference CLI's `write_output`: the
//! payload goes to a temporary file beside the output, which replaces the
//! output only on success, so a rejection or failure leaves no partial or
//! stray file and an existing output untouched. A symbolic-link output is
//! followed to its target. It refuses an output that is the input itself
//! (same path, hard link or symbolic link), which would otherwise be
//! truncated before it is read, and a directory input. Two cases are written
//! in place and are not all-or-nothing: a non-regular output (device, FIFO),
//! and an existing output in a directory the caller cannot write.
//!
//! Out of scope, by design: `combine`, checksum restamping, metadata repair
//! of any kind and serializers.

use crate::Container;
use crate::diagnostics::Code;
use crate::engine::{Engine, EngineError, LimitKind};
use crate::framing::{Framer, FramingError, Kind, Part};
use crate::gzip;
use crate::report::Diagnostic;
use crate::room_mark::TryGrow;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

/// Counters for one strip run. Payload bytes are the bytes WRITTEN (or, for
/// the atomic path, returned): everything except the removed header lines.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StripSummary {
    /// FHR header lines removed.
    pub header_lines: u64,
    /// Bytes of those removed lines (prefix, content and terminators).
    pub header_bytes: u64,
    /// Payload bytes preserved and emitted.
    pub payload_bytes: u64,
}

/// Why a strip call did not produce a result.
#[derive(Clone, Debug)]
pub enum StripError {
    /// The input's header framing was rejected. The diagnostic carries the
    /// registry code (R10, R7, G1, R1 for compressed inputs, `LIMIT.*`).
    /// `written_bytes` counts payload bytes handed to the sink before the
    /// rejection: on the ATOMIC path they are discarded and never returned
    /// (the guarantee is no output, not a zero counter); on the streaming
    /// path it is the truth about what the writer already received.
    Framing {
        /// The framing diagnostic (boxed: `StripError` is returned from
        /// hot paths and this keeps it pointer-sized per clippy).
        diagnostic: Box<Diagnostic>,
        /// Bytes already handed to the writer when the rejection happened.
        written_bytes: u64,
    },
    /// A call-level failure: reader/writer I/O or an invalid container
    /// argument (metadata containers carry no header block to strip).
    Engine(EngineError),
}

impl From<EngineError> for StripError {
    fn from(error: EngineError) -> StripError {
        StripError::Engine(error)
    }
}

impl From<std::io::Error> for StripError {
    fn from(error: std::io::Error) -> StripError {
        StripError::Engine(EngineError::io(&error))
    }
}

impl StripError {
    fn from_gzip(written_bytes: u64, e: gzip::PushError<StripError>) -> StripError {
        match e {
            gzip::PushError::Gzip(ge) => StripError::Framing {
                diagnostic: Box::new(Diagnostic::new(ge.code, ge.message)),
                written_bytes,
            },
            gzip::PushError::Sink(e) => e,
        }
    }
}

/// A UTF-8 byte order mark before the header block: tolerated by container
/// sniffing, rejected by framing (R7), like the reference.
const BOM: &[u8] = b"\xef\xbb\xbf";

fn framer_for(engine: &Engine, kind: Kind) -> Framer {
    Framer::new(
        kind,
        engine.limit(LimitKind::HeaderBytes).unwrap_or(u64::MAX),
        engine.limit(LimitKind::HeaderLines).unwrap_or(u64::MAX),
    )
    .with_memory_limit(
        engine
            .limit(LimitKind::InMemoryDecompressedBytes)
            .unwrap_or(u64::MAX),
    )
}

enum Transport {
    /// Two bytes decide plain versus gzip by magic, like the reader pipeline.
    Sniff(Vec<u8>),
    Plain,
    Gzip(Box<gzip::Decoder>),
}

/// The strip pipeline: transport (plain/gzip) → container sniff (16
/// decompressed bytes, more while blank, when `Auto`) → framing; each byte
/// is delivered once.
pub(crate) struct StripPump<W> {
    /// The engine (an `Arc` clone), so a [`Stripper`] can own its pump.
    engine: Engine,
    #[allow(dead_code)] // recorded for diagnostics of the resolved container
    container: Container,
    transport: Transport,
    detect: Option<Vec<u8>>,
    /// Bytes of `detect` already found blank (sniffing).
    sniffed: usize,
    framer: Option<Framer>,
    summary: StripSummary,
    written_bytes: u64,
    io_error: Option<std::io::Error>,
    /// Windowed mode: the decompressed input is framed in windows of this
    /// many bytes (the last one shorter), and the writer is flushed after
    /// each window frames cleanly. Holds the incomplete window.
    window: Option<(usize, Vec<u8>)>,
    /// Whether the framer's buffers grow fallibly, and whether one could
    /// not ([`Framer::fallible_memory`]; the whole-input strip).
    fallible: bool,
    out_of_memory: bool,
    /// Kept header lines with their line numbers (`keeping_header`; specs/020
    /// P9 reads the record from them).
    kept: Option<Vec<(Vec<u8>, u64)>>,
    /// Payload bytes delivered before the header block ended, once it has.
    ended_at: Option<u64>,
    /// Payload bytes delivered before the latest header line (the lines
    /// before or among the header lines, specs/020 P9).
    payload_at_header: u64,
    /// A sniffed metadata container is recorded, not refused
    /// (`tolerating_metadata`): nothing is framed or written.
    tolerate_metadata: bool,
    /// Whether container sniffing has decided (always, for an explicit one).
    decided: bool,
    writer: W,
}

impl<W: Write> StripPump<W> {
    pub(crate) fn new(
        engine: &Engine,
        container: Container,
        writer: W,
    ) -> Result<StripPump<W>, StripError> {
        if !matches!(container, Container::Auto) && container.kind().is_none() {
            return Err(StripError::Engine(EngineError::InvalidArgument {
                message: format!(
                    "container {} has no FAIR-bioHeaders header block to strip",
                    container.as_str()
                ),
            }));
        }
        let explicit = container.kind();
        Ok(StripPump {
            engine: engine.clone(),
            container,
            transport: Transport::Sniff(Vec::new()),
            detect: if explicit.is_some() {
                None
            } else {
                Some(Vec::new())
            },
            sniffed: 0,
            framer: explicit.map(|kind| framer_for(engine, kind)),
            summary: StripSummary::default(),
            written_bytes: 0,
            io_error: None,
            window: None,
            fallible: false,
            out_of_memory: false,
            kept: None,
            ended_at: None,
            payload_at_header: 0,
            tolerate_metadata: false,
            decided: explicit.is_some(),
            writer,
        })
    }

    /// Keep the header lines (with their line numbers) as they are framed,
    /// fallibly when the pump is [`StripPump::fallible`]
    /// ([`StripPump::header_lines`]).
    pub(crate) fn keeping_header(mut self) -> StripPump<W> {
        self.kept = Some(Vec::new());
        self
    }

    /// Record a sniffed metadata container instead of refusing it: then
    /// nothing is framed or written ([`StripPump::container`]).
    pub(crate) fn tolerating_metadata(mut self) -> StripPump<W> {
        self.tolerate_metadata = true;
        self
    }

    /// The header lines kept so far ([`StripPump::keeping_header`]).
    pub(crate) fn header_lines(&self) -> &[(Vec<u8>, u64)] {
        self.kept.as_deref().unwrap_or(&[])
    }

    /// The payload bytes delivered before the header block ended, once it
    /// has ended.
    pub(crate) fn ended_at(&self) -> Option<u64> {
        self.ended_at
    }

    /// The payload bytes delivered before the latest header line.
    pub(crate) fn payload_at_header(&self) -> u64 {
        self.payload_at_header
    }

    /// The container, once sniffing has decided it.
    pub(crate) fn container(&self) -> Option<Container> {
        self.decided.then_some(self.container)
    }

    /// The framer's buffers grow fallibly: memory that runs out sets
    /// `out_of_memory` and fails the push, rather than aborting.
    pub(crate) fn fallible(mut self) -> StripPump<W> {
        self.fallible = true;
        self.framer = self.framer.take().map(Framer::fallible_memory);
        self
    }

    /// One compressed-domain chunk (or EOF via `None`).
    pub(crate) fn push_input(&mut self, chunk: Option<&[u8]>) -> Result<(), StripError> {
        if self.io_error.is_some() {
            return Ok(());
        }
        match &mut self.transport {
            Transport::Sniff(buffer) => {
                // Sniff the chunk in place when nothing is buffered yet, so a
                // whole input (`strip_bytes`) is not copied first; only a
                // first chunk shorter than the magic is buffered.
                let buffered;
                let data: &[u8] = match chunk {
                    Some(c) if buffer.is_empty() && c.len() >= 2 => c,
                    _ => {
                        if let Some(c) = chunk {
                            buffer.extend_from_slice(c);
                        }
                        if chunk.is_some() && buffer.len() < 2 {
                            return Ok(());
                        }
                        buffered = std::mem::take(buffer);
                        &buffered
                    }
                };
                if data.starts_with(&gzip::MAGIC[..]) {
                    // The decoder's memory is fallible (Tools#310): running
                    // out is not a verdict, the caller reports it.
                    let mut decoder = match gzip::Decoder::try_new() {
                        Ok(decoder) => decoder,
                        Err(e) => {
                            self.out_of_memory = true;
                            return Err(StripError::Engine(EngineError::DecoderMemory(e)));
                        }
                    };
                    let outcome = {
                        let this = &mut *self;
                        decoder.push(data, &mut |piece: &[u8]| this.deliver(piece))
                    };
                    self.transport = Transport::Gzip(Box::new(decoder));
                    if let Err(e) = outcome {
                        return Err(StripError::from_gzip(self.written_bytes, e));
                    }
                } else {
                    self.transport = Transport::Plain;
                    self.deliver(data)?;
                }
            }
            Transport::Plain => {
                if let Some(c) = chunk {
                    self.deliver(c)?;
                }
            }
            Transport::Gzip(_) => {
                let Transport::Gzip(mut decoder) =
                    std::mem::replace(&mut self.transport, Transport::Plain)
                else {
                    unreachable!("matched above")
                };
                let outcome = decoder.push(chunk.unwrap_or(&[]), &mut |piece: &[u8]| {
                    self.deliver(piece)
                });
                self.transport = Transport::Gzip(decoder);
                if let Err(e) = outcome {
                    return Err(StripError::from_gzip(self.written_bytes, e));
                }
            }
        }
        if chunk.is_none() {
            self.finish()?;
        }
        Ok(())
    }

    /// One decompressed piece; in windowed mode, gathered into whole
    /// windows first. The windows are the consecutive `size`-byte slices
    /// of the decompressed input (the last one shorter, at the end), however
    /// the input arrives: a window wholly inside the piece is framed where it
    /// lies, and only a partial window is held (in a buffer of at most
    /// `size` bytes, grown fallibly), so memory does not grow with the piece.
    fn deliver(&mut self, piece: &[u8]) -> Result<(), StripError> {
        let Some((size, mut held)) = self.window.take() else {
            return self.deliver_now(piece);
        };
        let outcome = self.windows(size, &mut held, piece);
        self.window = Some((size, held));
        outcome
    }

    fn windows(
        &mut self,
        size: usize,
        held: &mut Vec<u8>,
        mut piece: &[u8],
    ) -> Result<(), StripError> {
        if !held.is_empty() {
            let take = (size - held.len()).min(piece.len());
            self.hold(held, &piece[..take], size)?;
            piece = &piece[take..];
            if held.len() < size {
                return Ok(());
            }
            self.deliver_now(held)?;
            self.window_end()?;
            held.clear();
        }
        while piece.len() >= size {
            let (window, rest) = piece.split_at(size);
            self.deliver_now(window)?;
            self.window_end()?;
            piece = rest;
        }
        self.hold(held, piece, size)
    }

    /// Append `bytes` to the partial window `held` (never past `size`
    /// bytes), growing it fallibly by doubling up to `size`: memory that
    /// runs out sets `out_of_memory` and fails the push.
    fn hold(&mut self, held: &mut Vec<u8>, bytes: &[u8], size: usize) -> Result<(), StripError> {
        let needed = held.len() + bytes.len();
        if needed > held.capacity() {
            let target = held.capacity().saturating_mul(2).min(size).max(needed);
            if held.try_grow_exact(target - held.len()).is_err() || !small_room_beside(held) {
                self.out_of_memory = true;
                return Err(StripError::Engine(EngineError::Internal {
                    message: "memory ran out holding a window of the input".to_owned(),
                }));
            }
        }
        held.extend_from_slice(bytes);
        Ok(())
    }

    /// A window framed cleanly: the writer may use what it received.
    fn window_end(&mut self) -> Result<(), StripError> {
        self.writer
            .flush()
            .map_err(|e| StripError::Engine(EngineError::io(&e)))
    }

    /// One decompressed piece: the sniff buffer first, then framing.
    fn deliver_now(&mut self, piece: &[u8]) -> Result<(), StripError> {
        if let Some(buffer) = &mut self.detect {
            // Sniffed in place when nothing is buffered yet, so a whole
            // input (`strip_bytes`) is not copied first (spec 017 T013g: the
            // copy was the input's size, beside the payload).
            if buffer.is_empty() && crate::engine::sniff_ready(piece, &mut self.sniffed) {
                self.detect = None;
                return self.exit_detect(piece);
            }
            // Otherwise at most what sniffing reads is buffered ([`SNIFF_LIMIT`]
            // in all); the rest of the piece is framed in place after it
            // (review of #313: a short first chunk followed by a large one
            // copied the large one whole).
            let room = crate::engine::SNIFF_LIMIT.saturating_sub(buffer.len());
            let (head, rest) = piece.split_at(piece.len().min(room));
            buffer.extend_from_slice(head);
            if !crate::engine::sniff_ready(buffer, &mut self.sniffed) {
                return Ok(());
            }
            let sniffed = std::mem::take(buffer);
            self.detect = None;
            self.exit_detect(&sniffed)?;
            if rest.is_empty() {
                return Ok(());
            }
            return self.framing(Some(rest));
        }
        self.framing(Some(piece))
    }

    fn exit_detect(&mut self, bytes: &[u8]) -> Result<(), StripError> {
        // An empty input has no container to sniff; the identity strip (no
        // lines, no payload) is modeled by FASTA framing of nothing.
        let sniffed = if bytes.is_empty() {
            Container::Fasta
        } else {
            let sniffed = Engine::sniff_container(bytes);
            if sniffed.kind().is_none() && self.tolerate_metadata {
                self.container = sniffed;
                self.decided = true;
                return Ok(());
            }
            if sniffed.kind().is_none() {
                return Err(StripError::Engine(EngineError::InvalidArgument {
                    message: format!(
                        "sniffed container {} has no FAIR-bioHeaders header block to strip",
                        sniffed.as_str()
                    ),
                }));
            }
            sniffed
        };
        self.container = sniffed;
        self.decided = true;
        let kind = sniffed.kind().expect("checked above");
        let framer = framer_for(&self.engine, kind);
        self.framer = Some(if self.fallible {
            framer.fallible_memory()
        } else {
            framer
        });
        // A UTF-8 BOM before the block is rejected (R7), like the reference:
        // sniff tolerated it for detection only.
        if bytes.starts_with(BOM) {
            return Err(StripError::Framing {
                diagnostic: Box::new(Diagnostic::new(
                    Code::R7ByteOrderMark,
                    "FASTA/GFA files must not begin with a UTF-8 byte order mark",
                )),
                written_bytes: self.written_bytes,
            });
        }
        self.framing(Some(bytes))
    }

    fn framing(&mut self, chunk: Option<&[u8]>) -> Result<(), StripError> {
        if chunk.is_none() {
            if let Some(buffered) = self.detect.take() {
                // EOF before sniffing was decided.
                return self
                    .exit_detect(&buffered)
                    .and_then(|()| self.framing(None));
            }
        }
        let Some(framer) = self.framer.as_mut() else {
            return Ok(());
        };
        let writer = &mut self.writer;
        let summary = &mut self.summary;
        let written = &mut self.written_bytes;
        let io_error = &mut self.io_error;
        let kept = &mut self.kept;
        let ended_at = &mut self.ended_at;
        let payload_at_header = &mut self.payload_at_header;
        let fallible = self.fallible;
        let mut kept_out_of_memory = false;
        let push = framer.push(chunk, &mut |part| match part {
            Part::Header(line, number) => {
                summary.header_lines += 1;
                summary.header_bytes += line.len() as u64;
                *payload_at_header = summary.payload_bytes;
                if let Some(lines) = kept {
                    let mut copy = Vec::new();
                    if fallible
                        && (copy.try_grow_exact(line.len()).is_err() || lines.try_grow(1).is_err())
                    {
                        kept_out_of_memory = true;
                        *kept = None;
                        return;
                    }
                    copy.extend_from_slice(line);
                    lines.push((copy, number));
                }
            }
            Part::Data(bytes) => {
                if io_error.is_none() {
                    if let Err(e) = writer.write_all(bytes) {
                        *io_error = Some(e);
                    } else {
                        *written += bytes.len() as u64;
                    }
                }
                summary.payload_bytes += bytes.len() as u64;
            }
            Part::End => *ended_at = Some(summary.payload_bytes),
        });
        if kept_out_of_memory {
            self.out_of_memory = true;
            return Err(StripError::Engine(EngineError::Internal {
                message: "memory ran out keeping the header block".to_owned(),
            }));
        }
        if let Some(error) = self.io_error.take() {
            return Err(StripError::Engine(EngineError::io(&error)));
        }
        if let Err(error) = push {
            if self.framer.as_ref().is_some_and(Framer::out_of_memory) {
                // Not a verdict: the caller reports running out of memory.
                self.out_of_memory = true;
                return Err(StripError::Engine(EngineError::Internal {
                    message: "memory ran out holding the header block".to_owned(),
                }));
            }
            let FramingError {
                code,
                message,
                line,
            } = error;
            let mut diagnostic = Diagnostic::new(code, message);
            if let Some(line) = line {
                diagnostic = diagnostic.at_line(line);
            }
            return Err(StripError::Framing {
                diagnostic: Box::new(diagnostic),
                written_bytes: self.written_bytes,
            });
        }
        Ok(())
    }

    fn finish(&mut self) -> Result<(), StripError> {
        if let Transport::Gzip(decoder) = &mut self.transport {
            if let Err(ge) = decoder.finish() {
                return Err(StripError::Framing {
                    diagnostic: Box::new(Diagnostic::new(ge.code, ge.message)),
                    written_bytes: self.written_bytes,
                });
            }
        }
        if let Some((_, held)) = self.window.take() {
            self.deliver_now(&held)?;
            self.framing(None)?;
            return self.window_end();
        }
        self.framing(None)
    }

    pub(crate) fn summary(&self) -> StripSummary {
        self.summary
    }

    pub(crate) fn into_writer(self) -> W {
        self.writer
    }

    /// Windowed mode: the decompressed input is framed in windows of `size`
    /// bytes (at least 1), and the writer is flushed after each window
    /// frames cleanly ([`StripPump::deliver`]).
    pub(crate) fn windowed(mut self, size: usize) -> StripPump<W> {
        self.window = Some((size.max(1), Vec::new()));
        self
    }

    /// Whether the transport is still undecided (fewer than two bytes seen).
    pub(crate) fn sniffing(&self) -> bool {
        matches!(self.transport, Transport::Sniff(_))
    }

    /// Whether a buffer the pump grows fallibly could not grow (the
    /// framer's, with [`StripPump::fallible`], or a window's).
    pub(crate) fn out_of_memory(&self) -> bool {
        self.out_of_memory
    }

    pub(crate) fn writer_mut(&mut self) -> &mut W {
        &mut self.writer
    }
}

/// A `Vec` writer that grows fallibly: when memory cannot be reserved it
/// records that and fails the write, so an in-memory strip can report
/// running out of memory instead of aborting.
struct ReservingVec {
    bytes: Vec<u8>,
    out_of_memory: bool,
}

impl Write for ReservingVec {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.bytes.try_grow(data.len()).is_err() {
            self.out_of_memory = true;
            return Err(std::io::ErrorKind::OutOfMemory.into());
        }
        self.bytes.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Why [`Engine::strip_bytes_reserving`] returned no payload.
#[derive(Debug)]
pub(crate) enum ReservingStripError {
    /// The strip failed (a rejection or a call failure).
    Strip(StripError),
    /// Memory ran out holding the payload: at least `output` bytes were
    /// needed for it, and `room` more of headroom beside it when the
    /// headroom is what did not fit (0 otherwise).
    OutOfMemory { output: usize, room: usize },
}

impl Engine {
    /// [`Engine::strip_bytes`] into one buffer allocated fallibly, with
    /// `spare` bytes of room beyond the payload (so a caller can insert
    /// that much without reallocating). The buffer is reserved once, at
    /// `payload_bound` (the payload's size or more: the input's size for a
    /// plain input; for a gzip/BGZF input the caller measures it, combine
    /// by a dry run of this strip, spec 017 T087) plus `spare`, so it never
    /// grows by doubling, which would hold up to three times the payload
    /// while it is copied. Running out of memory is
    /// [`ReservingStripError::OutOfMemory`], never an abort. `fail`
    /// simulates it (fault injection).
    ///
    /// `headroom` more bytes are reserved with the buffer and released at
    /// once, before the strip: a host whose memory only grows (Wasm) keeps
    /// them free, so the smaller allocations that follow (the inflater,
    /// the caller's work after the strip) find room where the buffer only
    /// just fitted, instead of running out where they cannot fail
    /// gracefully (review of #305).
    pub(crate) fn strip_bytes_reserving(
        &self,
        container: Container,
        input: &[u8],
        payload_bound: usize,
        spare: usize,
        headroom: usize,
        fail: bool,
    ) -> Result<(Vec<u8>, StripSummary), ReservingStripError> {
        let wanted = payload_bound.saturating_add(spare);
        let mut bytes = Vec::new();
        if fail || bytes.try_grow_exact(wanted).is_err() {
            return Err(ReservingStripError::OutOfMemory {
                output: wanted,
                room: 0,
            });
        }
        let mut room = Vec::<u8>::new();
        if room.try_reserve_exact(headroom).is_err() {
            drop(bytes);
            return Err(ReservingStripError::OutOfMemory {
                output: wanted,
                room: headroom,
            });
        }
        crate::room_mark::reserved(headroom);
        drop(room);
        let writer = ReservingVec {
            bytes,
            out_of_memory: false,
        };
        let mut pump =
            StripPump::new(self, container, writer).map_err(ReservingStripError::Strip)?;
        let pushed = pump
            .push_input(Some(input))
            .and_then(|()| pump.push_input(None));
        if pump.writer.out_of_memory {
            // The payload so far is dropped with the pump before the caller
            // builds its error.
            let needed = pump.writer.bytes.len().saturating_add(1);
            drop(pump);
            return Err(ReservingStripError::OutOfMemory {
                output: needed,
                room: 0,
            });
        }
        pushed.map_err(ReservingStripError::Strip)?;
        let summary = pump.summary();
        Ok((pump.into_writer().bytes, summary))
    }

    /// [`Engine::strip_bytes`], with running out of memory an error
    /// ([`StripBytesError::OutOfMemory`]) rather than an abort or a trap:
    /// the payload buffer and the framer's buffers are allocated fallibly.
    /// Whenever memory suffices the payload, summary, rejection and call
    /// failure are [`Engine::strip_bytes`]'s.
    ///
    /// Where memory only grows (Wasm) the strip runs twice: first a dry run
    /// of the same pipeline into a sink that only counts, which returns a
    /// rejection or an invalid argument exactly as [`Engine::strip_bytes`]
    /// would (before anything input-sized is reserved) and otherwise gives
    /// the payload's exact size; then the buffer is reserved once at that
    /// size, with room for the rest of the call reserved and released
    /// beside it (512 KiB for a gzip/BGZF input; for a plain one 16 KiB,
    /// plus the input up to 64 KiB when the container is sniffed), and the
    /// strip runs into it. A gzip/BGZF input is first preceded by a 512 KiB
    /// reservation, released at once, before the dry run builds its
    /// inflater. The dry run costs time: about 1.65 times a single pass for
    /// gzip, 15-30% more for plain input. Elsewhere it is one pass with
    /// [`Engine::strip_bytes`]'s allocations, each fallible (a dry run would
    /// cost a second inflating pass, and a freed block goes back to the
    /// system, so reserving room proves nothing there).
    pub fn try_strip_bytes(
        &self,
        container: Container,
        input: &[u8],
    ) -> Result<(Vec<u8>, StripSummary), StripBytesError> {
        crate::engine::guard(|| {
            self.strip_bytes_fallible(
                container,
                input,
                crate::combine::room::RESERVED,
                fault::fails(),
            )
        })
    }

    /// [`Engine::try_strip_bytes`], with a dry run first when `exact` (see
    /// there); `fail` makes the payload's allocation fail (fault injection).
    pub(crate) fn strip_bytes_fallible(
        &self,
        container: Container,
        input: &[u8],
        exact: bool,
        fail: bool,
    ) -> Result<(Vec<u8>, StripSummary), StripBytesError> {
        let gzip_input = input.starts_with(&gzip::MAGIC);
        // The room beside the payload for the rest of the call. A gzip
        // input builds an inflater (its state, window and 64 KiB output
        // buffer: the 512 KiB allowance combine measured). A plain input
        // builds none: what the call still allocates infallibly is the
        // sniffing buffer, only when the whole input is too short or too
        // blank to sniff in place (then the input, under 64 KiB), the
        // framer's state, and the result document and its table entry (well
        // under 16 KiB), so it is not charged 512 KiB (review of #313: a
        // small plain strip that main gave with little memory free was
        // FH_E_RANGE).
        let room = match (exact, gzip_input) {
            (false, _) => 0,
            (true, true) => crate::combine::room::FIXED,
            (true, false) => {
                let sniff = if container == Container::Auto {
                    input.len().min(crate::engine::SNIFF_LIMIT)
                } else {
                    0
                };
                PLAIN_ROOM + sniff
            }
        };
        let bound = if exact {
            // The dry run's inflater, and the small allocations beside it,
            // are not fallible: room for them first (Tools#310). A plain
            // input builds none, so a cheap rejection needs no room.
            if gzip_input && !reserve_and_release(room) {
                return Err(StripBytesError::OutOfMemory(format!(
                    "memory ran out reserving room to strip the input ({room} bytes); \
                     use a host with more memory"
                )));
            }
            let mut dry = StripPump::new(self, container, std::io::sink())
                .map_err(StripBytesError::Strip)?
                .fallible();
            let pushed = dry
                .push_input(Some(input))
                .and_then(|()| dry.push_input(None));
            if dry.out_of_memory {
                drop(dry);
                return Err(StripBytesError::OutOfMemory(
                    decoder_memory_of(&pushed).unwrap_or_else(header_out_of_memory_message),
                ));
            }
            pushed.map_err(StripBytesError::Strip)?;
            usize::try_from(dry.summary().payload_bytes).unwrap_or(usize::MAX)
        } else {
            input.len()
        };
        let mut pump = StripPump::new(
            self,
            container,
            ReservingVec {
                bytes: Vec::new(),
                out_of_memory: false,
            },
        )
        .map_err(StripBytesError::Strip)?
        .fallible();
        if fail || pump.writer.bytes.try_grow_exact(bound).is_err() {
            drop(pump);
            return Err(StripBytesError::OutOfMemory(payload_out_of_memory_message(
                bound, 0,
            )));
        }
        if !reserve_and_release(room) {
            drop(pump);
            return Err(StripBytesError::OutOfMemory(payload_out_of_memory_message(
                bound, room,
            )));
        }
        let pushed = pump
            .push_input(Some(input))
            .and_then(|()| pump.push_input(None));
        if pump.writer.out_of_memory {
            let needed = pump.writer.bytes.len().saturating_add(1);
            drop(pump);
            return Err(StripBytesError::OutOfMemory(payload_out_of_memory_message(
                needed, 0,
            )));
        }
        if pump.out_of_memory {
            drop(pump);
            return Err(StripBytesError::OutOfMemory(
                decoder_memory_of(&pushed).unwrap_or_else(header_out_of_memory_message),
            ));
        }
        pushed.map_err(StripBytesError::Strip)?;
        let summary = pump.summary();
        Ok((pump.into_writer().bytes, summary))
    }
}

/// The room beside a plain input's payload for what the whole-input strip
/// still allocates infallibly besides the sniffing buffer: the framer's
/// state, the result document and its table entry
/// ([`Engine::strip_bytes_fallible`]).
const PLAIN_ROOM: usize = 16 << 10;

/// When the strip stage failed because the gzip decoder's memory ran out
/// (Tools#310), its message.
pub(crate) fn decoder_memory_of<T>(result: &Result<T, StripError>) -> Option<String> {
    match result {
        Err(StripError::Engine(e)) => gzip::decoder_memory(e),
        _ => None,
    }
}

/// Reserve `bytes` and release them at once: whether they could be had.
pub(crate) fn reserve_and_release(bytes: usize) -> bool {
    let mut room = Vec::<u8>::new();
    let had = room.try_reserve_exact(bytes).is_ok();
    if had {
        crate::room_mark::reserved(bytes);
    }
    had
}

/// What must still be free after a buffer that grows with the input took its
/// memory (Wasm only, where memory only grows): the framer's few bytes, an
/// error's message and its box. The growth may have taken what the call
/// reserved for them.
pub(crate) const SMALL_ROOM: usize = 8 << 10;

/// Whether [`SMALL_ROOM`] is free (always, natively).
pub(crate) fn small_room() -> bool {
    !crate::combine::room::RESERVED || reserve_and_release(SMALL_ROOM)
}

/// [`small_room`] beside `buffer`, which just grew. Without it the buffer is
/// given back, contents and all (the call fails, and its stream with it), so
/// the error has the memory it took.
pub(crate) fn small_room_beside<T>(buffer: &mut Vec<T>) -> bool {
    let had = small_room();
    if !had {
        *buffer = Vec::new();
    }
    had
}

/// `try_reserve`, amortized, with [`small_room_beside`] after a growth:
/// whether `buffer` has room for `additional` more.
pub(crate) fn grow_beside<T>(buffer: &mut Vec<T>, additional: usize) -> bool {
    let had = buffer.capacity();
    buffer.try_grow(additional).is_ok() && (buffer.capacity() == had || small_room_beside(buffer))
}

/// Why [`Engine::try_strip_bytes`] returned no payload.
#[derive(Clone, Debug)]
pub enum StripBytesError {
    /// The strip failed as [`Engine::strip_bytes`] fails: a framing
    /// rejection (a verdict) or a call failure.
    Strip(StripError),
    /// Memory ran out holding the payload in memory: a condition of the
    /// host, not of the input (with more memory, or stripped in chunks or
    /// file to file, the same input may succeed). The bindings report it as
    /// a call failure (`FH_E_RANGE`, Python `MemoryError`) with this
    /// message.
    OutOfMemory(String),
}

impl From<EngineError> for StripBytesError {
    fn from(error: EngineError) -> StripBytesError {
        match crate::gzip::decoder_memory(&error) {
            Some(message) => StripBytesError::OutOfMemory(message),
            None => StripBytesError::Strip(StripError::Engine(error)),
        }
    }
}

/// The message of [`StripBytesError::OutOfMemory`] for the payload:
/// `bytes` is the payload's size, at least; `room` the working room that
/// did not fit beside it (0 when the payload itself did not fit). A payload
/// larger than one buffer can be (2^31 - 1 bytes in Wasm) says so instead:
/// more memory would not help.
fn payload_out_of_memory_message(bytes: usize, room: usize) -> String {
    if bytes > isize::MAX as usize {
        return format!(
            "the stripped payload ({bytes} bytes) is larger than one buffer can be here \
             ({} bytes); strip in chunks or file to file where the binding can",
            isize::MAX
        );
    }
    let beside = if room > 0 {
        format!(", with {room} bytes of working room beside it")
    } else {
        String::new()
    };
    format!(
        "memory ran out holding the stripped payload in memory ({bytes} bytes or more{beside}); \
         use a host with more memory, or strip in chunks or file to file where the binding can"
    )
}

/// The message of [`StripBytesError::OutOfMemory`] when the header block's
/// buffers could not grow.
fn header_out_of_memory_message() -> String {
    "memory ran out holding the header block while stripping in memory; \
     use a host with more memory, or strip in chunks or file to file where the binding can"
        .to_owned()
}

/// Test-only fault injection: make the whole-input strip's payload buffer
/// ([`Engine::try_strip_bytes`]) fail to allocate, as when memory runs out,
/// so the bindings' mapping of [`StripBytesError::OutOfMemory`] can be
/// tested without exhausting memory. Without the `fault-injection` feature
/// it is never set, and the module has nothing public.
#[doc(hidden)]
pub mod fault {
    #[cfg(feature = "fault-injection")]
    static FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Make every [`crate::Engine::try_strip_bytes`] payload allocation
    /// fail (`true`) or not. Process-wide.
    #[cfg(feature = "fault-injection")]
    pub fn fail_output_allocation(fail: bool) {
        FAIL.store(fail, std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(feature = "fault-injection")]
    pub(super) fn fails() -> bool {
        FAIL.load(std::sync::atomic::Ordering::SeqCst)
    }

    #[cfg(not(feature = "fault-injection"))]
    #[inline(always)]
    pub(super) fn fails() -> bool {
        false
    }
}

impl Engine {
    /// Strip the header block from `input`, all-or-nothing: on framing
    /// rejection no payload is returned. The input may be gzip/BGZF; the
    /// result is the plain decompressed payload minus header lines.
    ///
    /// `Container::Auto` sniffs content (never a file name); explicit
    /// `Fasta`/`Gfa`/`Gff3`/`FhpFasta` are honored; metadata containers are
    /// an invalid argument. Never panics across FFI.
    pub fn strip_bytes(
        &self,
        container: Container,
        input: &[u8],
    ) -> Result<(Vec<u8>, StripSummary), StripError> {
        crate::engine::guard(|| {
            // Sized for the payload up front: a plain input's payload is at
            // most the input, so the output is never reallocated (peak memory
            // is input + payload, not input + up to 3x while doubling).
            let mut pump = StripPump::new(self, container, Vec::with_capacity(input.len()))?;
            pump.push_input(Some(input))?;
            pump.push_input(None)?;
            let summary = pump.summary();
            Ok((pump.into_writer(), summary))
        })
    }

    /// Streaming strip: reads `reader` to end and writes the payload to
    /// `writer` without retaining it. Framing rejection mid-payload reports
    /// [`StripError::Framing`] with the bytes already written — see the
    /// module documentation for the atomicity contract split.
    pub fn strip_reader<R: Read, W: Write>(
        &self,
        container: Container,
        mut reader: R,
        writer: W,
    ) -> Result<StripSummary, StripError> {
        crate::engine::guard(|| {
            let mut pump = StripPump::new(self, container, writer)?;
            let mut buffer = vec![0u8; 1 << 16];
            loop {
                let read = reader.read(&mut buffer).map_err(|e| EngineError::io(&e))?;
                if read == 0 {
                    break;
                }
                pump.push_input(Some(&buffer[..read]))?;
            }
            pump.push_input(None)?;
            let summary = pump.summary();
            pump.into_writer().flush()?;
            Ok(summary)
        })
    }

    /// A push-mode strip ([`Stripper`]): the streaming strip for callers that
    /// hold chunks rather than a reader. A metadata container is
    /// [`EngineError::InvalidArgument`], as for the other strip calls.
    pub fn stripper(&self, container: Container) -> Result<Stripper, StripError> {
        crate::engine::guard(|| {
            Ok(Stripper {
                pump: Some(StripPump::new(
                    self,
                    container,
                    ReservingVec {
                        bytes: Vec::new(),
                        out_of_memory: false,
                    },
                )?),
                budget: Stripper::DEFAULT_OUTPUT_BUDGET,
                out_of_memory: false,
            })
        })
    }

    /// Strip the file at `input` into the file at `output`, all-or-nothing.
    ///
    /// A symbolic-link `output` (even a dangling one) is followed to its
    /// final target, which is what gets written; the link is kept. The
    /// payload is streamed into a temporary file in that target's directory
    /// that replaces it (keeping an existing output's permissions, not its
    /// owner) only on success, so writing needs write access to that
    /// directory; other hard links to an existing output keep the old
    /// content. On a framing rejection or any failure the temporary file is
    /// removed and the output is untouched; a rejection then reports
    /// `written_bytes == 0`.
    ///
    /// Written in place instead, and therefore NOT all-or-nothing (a
    /// rejection reports the bytes already written): an existing output that
    /// is not a regular file (a device or FIFO, such as `/dev/null`, as the
    /// reference does; a FIFO with no reader blocks until one opens it), and
    /// an existing regular output whose directory is not writable. Refused before anything is created, as
    /// [`EngineError::InvalidArgument`]: an output that is the input itself
    /// (same path, hard link or symbolic link), a directory input, and a
    /// metadata container.
    pub fn strip_path(
        &self,
        container: Container,
        input: &Path,
        output: &Path,
    ) -> Result<StripSummary, StripError> {
        crate::engine::guard(|| self.strip_path_inner(container, input, output))
    }

    fn strip_path_inner(
        &self,
        container: Container,
        input: &Path,
        output: &Path,
    ) -> Result<StripSummary, StripError> {
        if !matches!(container, Container::Auto) && container.kind().is_none() {
            return Err(StripError::Engine(EngineError::InvalidArgument {
                message: format!(
                    "container {} has no FAIR-bioHeaders header block to strip",
                    container.as_str()
                ),
            }));
        }
        let source = std::fs::metadata(input).map_err(|e| EngineError::io_at(input, &e))?;
        if source.is_dir() {
            return Err(invalid(format!("input {} is a directory", input.display())));
        }
        // A descriptor path (/dev/stdout, /dev/fd/N, /proc/self/fd/N) is
        // written in place in append mode even when it resolves to a
        // regular file (a redirected stream): replacing that file would drop
        // what was already written to it and break `>>`.
        if descriptor_path(output) {
            if let Ok(meta) = std::fs::metadata(output) {
                if same_file(input, &source, output, &meta) {
                    return Err(invalid(format!(
                        "output {} is the input file; it would be truncated before it is read",
                        output.display()
                    )));
                }
            }
            let writer = open_descriptor(output).map_err(StripError::Engine)?;
            let reader = std::fs::File::open(input).map_err(|e| EngineError::io_at(input, &e))?;
            return self.strip_reader(container, reader, std::io::BufWriter::new(writer));
        }
        // Stat the path as given first, following links like open() does.
        // An existing non-regular file (a device, FIFO or pipe, including
        // "magic" links such as /dev/stdout or /proc/self/fd/N whose link
        // text names no real path) is written through the original path.
        match std::fs::metadata(output) {
            Ok(meta) => {
                if same_file(input, &source, output, &meta) {
                    return Err(invalid(format!(
                        "output {} is the input file; it would be truncated before it is read",
                        output.display()
                    )));
                }
                if !meta.is_file() {
                    let reader =
                        std::fs::File::open(input).map_err(|e| EngineError::io_at(input, &e))?;
                    let writer = std::fs::OpenOptions::new()
                        .write(true)
                        .open(output)
                        .map_err(|e| EngineError::io_at(output, &e))?;
                    return self.strip_reader(container, reader, std::io::BufWriter::new(writer));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        // A regular or missing target: follow a symbolic-link output (even a
        // dangling one) to its final target, so the link is kept and its
        // target is what gets replaced.
        let resolved = resolve_symlinks(output)?;
        let output = resolved.as_path();
        let existing = match std::fs::metadata(output) {
            Ok(meta) => Some(meta),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        };
        if let Some(meta) = &existing {
            if same_file(input, &source, output, meta) {
                return Err(invalid(format!(
                    "output {} is the input file; it would be truncated before it is read",
                    output.display()
                )));
            }
            if !meta.is_file() {
                // A device or FIFO: written directly, like the reference.
                let reader =
                    std::fs::File::open(input).map_err(|e| EngineError::io_at(input, &e))?;
                let writer = std::fs::OpenOptions::new()
                    .write(true)
                    .open(output)
                    .map_err(|e| EngineError::io_at(output, &e))?;
                return self.strip_reader(container, reader, std::io::BufWriter::new(writer));
            }
        }
        let reader = std::fs::File::open(input).map_err(|e| EngineError::io_at(input, &e))?;
        let (temporary, file) = match temporary_beside(output) {
            Ok(created) => created,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && existing.is_some() => {
                // The directory is not writable but the existing output may
                // be: write it in place. This one case is NOT all-or-nothing
                // (a rejection leaves the bytes written, counted in
                // written_bytes).
                let writer = std::fs::OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(output)
                    .map_err(|e| EngineError::io_at(output, &e))?;
                return self.strip_reader(container, reader, std::io::BufWriter::new(writer));
            }
            Err(e) => return Err(e.into()),
        };
        let cleanup = Cleanup(Some(temporary.clone()));
        if let Some(meta) = &existing {
            file.set_permissions(meta.permissions())?;
        }
        let mut writer = std::io::BufWriter::new(file);
        let result = self.strip_reader(container, reader, &mut writer);
        let summary = match result {
            Ok(summary) => summary,
            Err(StripError::Framing { diagnostic, .. }) => {
                return Err(StripError::Framing {
                    diagnostic,
                    written_bytes: 0,
                });
            }
            Err(e) => return Err(e),
        };
        let file = writer.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, output)?;
        cleanup.disarm();
        Ok(summary)
    }
}

/// The descriptor number `path` names on Unix: `/dev/stdout` (1),
/// `/dev/stderr` (2), `/dev/fd/N` and `/proc/self/fd/N`; None otherwise.
pub(crate) fn descriptor_number(path: &Path) -> Option<u32> {
    if !cfg!(unix) {
        return None;
    }
    let text = path.to_str()?;
    match text {
        "/dev/stdout" => return Some(1),
        "/dev/stderr" => return Some(2),
        _ => {}
    }
    let rest = text
        .strip_prefix("/dev/fd/")
        .or_else(|| text.strip_prefix("/proc/self/fd/"))?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse().ok()
}

/// Whether `path` names an already-open descriptor or standard stream
/// (`/dev/stdout`, `/dev/stderr`, `/dev/fd/N`, `/proc/self/fd/N`) on Unix.
/// Such an output is never resolved and replaced, even when it is a
/// redirected regular file (`cmd > file` or `cmd >> file`).
///
/// For a number other than standard output (1) or error (2) this holds only
/// when the descriptor is a regular file, which is where a file position
/// matters (and the write is refused, see [`open_descriptor`]); a pipe,
/// terminal or device behind it is an ordinary non-regular output, written
/// in place through the path.
pub(crate) fn descriptor_path(path: &Path) -> bool {
    match descriptor_number(path) {
        Some(1 | 2) => true,
        Some(_) => std::fs::metadata(path).is_ok_and(|m| m.is_file()),
        None => false,
    }
}

/// Open a [`descriptor_path`] for writing. Standard output (1) and
/// standard error (2) are written through a duplicate of the process's own
/// descriptor, so the bytes land at its current position with its flags
/// (`>` and `>>` alike) and later writes to it continue after them. Any
/// other descriptor naming a regular file is refused: duplicating an arbitrary descriptor number
/// needs `unsafe` (forbidden in this crate), and reopening the path would
/// give a new file position that the caller's descriptor does not see, so
/// its next write would overwrite the output. Hosts pass a file object or
/// the file's own path instead (the Python binding duplicates the
/// descriptor itself).
pub(crate) fn open_descriptor(path: &Path) -> Result<std::fs::File, EngineError> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        let dup = |r: std::io::Result<std::os::fd::OwnedFd>| {
            r.map(std::fs::File::from)
                .map_err(|e| EngineError::io_at(path, &e))
        };
        match descriptor_number(path) {
            Some(1) => return dup(std::io::stdout().as_fd().try_clone_to_owned()),
            Some(2) => return dup(std::io::stderr().as_fd().try_clone_to_owned()),
            _ => {}
        }
    }
    Err(EngineError::InvalidArgument {
        message: format!(
            "output {} names a descriptor other than standard output or error \
             that is a regular file; the engine cannot write through it without \
             losing its file position (give the file's own path, or a file object)",
            path.display()
        ),
    })
}

/// `path` with every symbolic link in its final component followed, even
/// when the last target does not exist yet (at most 40 links, like the
/// kernel's limit), mirroring Python's `os.path.realpath` for that component.
pub(crate) fn resolve_symlinks(path: &Path) -> std::io::Result<PathBuf> {
    let mut current = path.to_path_buf();
    for _ in 0..40 {
        match std::fs::symlink_metadata(&current) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let target = std::fs::read_link(&current)?;
                current = match current.parent() {
                    Some(parent) if target.is_relative() => parent.join(target),
                    _ => target,
                };
            }
            _ => return Ok(current),
        }
    }
    Err(std::io::Error::other(format!(
        "too many levels of symbolic links: {}",
        path.display()
    )))
}

fn invalid(message: String) -> StripError {
    StripError::Engine(EngineError::InvalidArgument { message })
}

/// Whether `output` names the same file as `input` (also through a hard or
/// symbolic link). Unix compares device and inode. Elsewhere the canonical
/// paths are compared, and, for hard links that canonicalization cannot see,
/// size and timestamps (a false match refuses a distinct file, never the
/// reverse).
pub(crate) fn same_file(
    input: &Path,
    a: &std::fs::Metadata,
    output: &Path,
    b: &std::fs::Metadata,
) -> bool {
    #[cfg(unix)]
    {
        let _ = (input, output);
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        if let (Ok(x), Ok(y)) = (input.canonicalize(), output.canonicalize()) {
            if x == y {
                return true;
            }
        }
        a.is_file()
            && b.is_file()
            && a.len() == b.len()
            && a.modified().ok() == b.modified().ok()
            && a.created().ok() == b.created().ok()
    }
}

/// A new, exclusively created temporary file in `output`'s directory.
pub(crate) fn temporary_beside(output: &Path) -> std::io::Result<(PathBuf, std::fs::File)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let directory = match output.parent() {
        Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
        _ => PathBuf::from("."),
    };
    // Keep the temporary name well inside NAME_MAX (255 bytes) whatever the
    // output's name: at most 64 characters of it (up to 256 bytes of UTF-8 is
    // too much, so also cap the bytes at a character boundary).
    let full = output
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "output".into());
    let mut name = String::new();
    for ch in full.chars().take(64) {
        if name.len() + ch.len_utf8() > 128 {
            break;
        }
        name.push(ch);
    }
    loop {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = directory.join(format!(".{name}.{}.{n}.fhstrip.tmp", std::process::id()));
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(file) => return Ok((path, file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            // Name the output (what the caller asked for), not the
            // temporary file; the kind is kept for the callers' fallbacks.
            Err(e) => {
                return Err(std::io::Error::new(
                    e.kind(),
                    format!("{}: {e}", output.display()),
                ));
            }
        }
    }
}

/// Removes the temporary file unless disarmed (also on panic unwinding).
pub(crate) struct Cleanup(pub(crate) Option<PathBuf>);

impl Cleanup {
    pub(crate) fn disarm(mut self) {
        self.0 = None;
    }
}

impl Drop for Cleanup {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A push-mode strip: [`Engine::strip_reader`] for callers that hold chunks
/// rather than a reader (a WebAssembly host, an event loop).
///
/// [`Stripper::feed`] takes input from a chunk and appends the payload bytes
/// it releases to `out`, and [`Stripper::finish`] appends the rest and
/// returns the summary. The payload is never retained: what a feed releases
/// is bounded, because a feed stops once it has released its output budget
/// ([`Stripper::with_output_budget`], 1 MiB by default) and returns how many
/// input bytes it consumed; the caller feeds the rest again. Input is
/// consumed in steps of at most 64 KiB (plain) or 1 KiB (gzip, which
/// deflate expands at most 1032:1), and the budget is checked between steps,
/// so one feed releases less than the budget plus [`Stripper::MAX_STEP_OUTPUT`]
/// whatever the compression ratio. The rest of the state is the framer's
/// header lines, the sniffing bytes (16, or up to 64 KiB while they are all
/// blank; such an input sniffs as metadata and is refused, so they are never
/// released as payload) and the gzip decoder's buffers.
///
/// The results are `strip_reader`'s when its reader returns the same steps
/// (a reader returning whole chunks of a plain input, as its buffer is
/// 64 KiB): the same payload bytes and summary, and on a rejection a
/// [`StripError::Framing`] whose `written_bytes` counts every payload byte
/// already released, including bytes the rejecting feed released before
/// the rejection (they are in `out`). So, as on every streaming path, a
/// rejection (a late header line, or a truncated or corrupt gzip member,
/// which can surface only at `finish`) can follow released payload;
/// callers that need all-or-nothing hold the payload, or write it to a
/// temporary file, until `finish` succeeds.
///
/// After an error the stripper is finished: later calls are
/// [`EngineError::State`].
pub struct Stripper {
    pump: Option<StripPump<ReservingVec>>,
    budget: usize,
    out_of_memory: bool,
}

fn stripper_finished() -> StripError {
    StripError::Engine(EngineError::State {
        message: "the strip stream is finished".into(),
    })
}

/// Plain input per step: `strip_reader`'s read buffer.
pub(crate) const PLAIN_STEP: usize = 1 << 16;
/// Compressed input per step.
const GZIP_STEP: usize = 1 << 10;

/// Move what the pump released into `out`. When `out` is empty the two
/// buffers are swapped: the pump keeps `out`'s capacity and no more (none
/// for a new `Vec`, so a large release is not retained), and a caller that
/// passes the same reserved buffers in turn makes a feed allocate nothing.
fn drain(released: &mut Vec<u8>, out: &mut Vec<u8>) {
    if out.is_empty() {
        std::mem::swap(released, out);
        released.clear();
    } else {
        out.extend_from_slice(released);
        *released = Vec::new();
    }
}

impl<W: Write> StripPump<W> {
    /// The next step of `rest`: plain input in `strip_reader`-sized steps,
    /// compressed input in small ones.
    pub(crate) fn step(&self, rest: &[u8]) -> usize {
        if let Transport::Sniff(buffer) = &self.transport {
            if buffer.len() + rest.len() < 2 {
                return rest.len();
            }
        }
        rest.len().min(if self.compressed_with(rest) {
            GZIP_STEP
        } else {
            PLAIN_STEP
        })
    }

    /// Whether the input is gzip/BGZF, or will be once `rest` is sniffed
    /// (false while fewer than two bytes are known).
    pub(crate) fn compressed_with(&self, rest: &[u8]) -> bool {
        match &self.transport {
            Transport::Plain => false,
            Transport::Gzip(_) => true,
            Transport::Sniff(buffer) => {
                buffer.len() + rest.len() >= 2
                    && buffer.iter().chain(rest).take(2).eq(gzip::MAGIC.iter())
            }
        }
    }
}

/// The payload buffer sized before a feed of `rest` (a plain input releases
/// about what it consumes, up to the budget and one step; a compressed one
/// up to the budget and [`Stripper::MAX_STEP_OUTPUT`]). A budget above the
/// default sizes it as the default does, so a huge budget does not reserve
/// itself up front: past the presize the buffer grows fallibly.
pub(crate) fn presize_bound(compressed: bool, budget: usize, rest: usize) -> usize {
    if compressed {
        budget
            .min(Stripper::DEFAULT_OUTPUT_BUDGET)
            .saturating_add(Stripper::MAX_STEP_OUTPUT)
    } else {
        rest.min(budget.saturating_add(PLAIN_STEP))
    }
}

impl Stripper {
    /// The default output budget of one feed (1 MiB).
    pub const DEFAULT_OUTPUT_BUDGET: usize = 1 << 20;

    /// The most payload one input step can release beyond the budget: a
    /// 64 KiB plain step (plus at most 16 sniffed bytes: a longer sniff is
    /// all blank, which sniffs as metadata and is refused), or a 1 KiB gzip step at
    /// deflate's maximum ratio plus the decoder's 64 KiB output buffer.
    pub const MAX_STEP_OUTPUT: usize = 1032 * GZIP_STEP + (64 << 10);

    /// The same stripper, stopping each feed once it has released `bytes`
    /// (at least 1) of payload.
    pub fn with_output_budget(mut self, bytes: usize) -> Stripper {
        self.budget = bytes.max(1);
        self
    }

    /// Feed input from `chunk` (any size, including empty) until all of it
    /// is consumed or this feed has released its output budget; the payload
    /// bytes released are appended to `out`. Returns the number of input
    /// bytes consumed: at least one step of a non-empty chunk, so a caller
    /// feeding the unconsumed rest again always progresses.
    pub fn feed(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<usize, StripError> {
        let budget = self.budget;
        let pump = self.pump.as_mut().ok_or_else(stripper_finished)?;
        let mut consumed = 0;
        let result = crate::engine::guard(|| {
            while consumed < chunk.len() && pump.writer.bytes.len() < budget {
                let end = consumed + pump.step(&chunk[consumed..]);
                pump.push_input(Some(&chunk[consumed..end]))?;
                consumed = end;
            }
            Ok(())
        });
        drain(&mut pump.writer.bytes, out);
        match result {
            Ok(()) => Ok(consumed),
            Err(e) => {
                self.out_of_memory = pump.writer.out_of_memory || pump.out_of_memory();
                self.pump = None;
                Err(e)
            }
        }
    }

    /// End of input: the remaining payload bytes are appended to `out`, and
    /// the summary is returned.
    pub fn finish(mut self, out: &mut Vec<u8>) -> Result<StripSummary, StripError> {
        self.end(out)
    }

    /// [`Stripper::finish`] in place, so that [`Stripper::out_of_memory`]
    /// can be asked after it fails; the stripper is then finished.
    pub fn end(&mut self, out: &mut Vec<u8>) -> Result<StripSummary, StripError> {
        let mut pump = self.pump.take().ok_or_else(stripper_finished)?;
        let result = crate::engine::guard(|| pump.push_input(None));
        drain(&mut pump.writer.bytes, out);
        if result.is_err() {
            self.out_of_memory = pump.writer.out_of_memory || pump.out_of_memory();
        }
        result.map(|()| pump.summary())
    }

    /// The same stripper with the framer's buffers grown fallibly: memory
    /// that runs out holding the header block fails the call, and
    /// [`Stripper::out_of_memory`] says so (its error is then not a
    /// verdict). The payload buffer always grows fallibly.
    pub fn fallible(mut self) -> Stripper {
        self.pump = self.pump.map(StripPump::fallible);
        self
    }

    /// Whether the call that failed ran out of memory (growing the payload
    /// buffer, or with [`Stripper::fallible`] the framer's): its error is
    /// then the host's condition, not a verdict about the input.
    pub fn out_of_memory(&self) -> bool {
        self.out_of_memory
    }

    /// Reserve, fallibly, the payload buffer the next feed of `chunk` fills
    /// (`presize_bound`, plus the 16 sniffed bytes); false when it does not
    /// fit. Past it the buffer still grows fallibly. Nothing to do once finished.
    pub fn reserve_feed(&mut self, chunk: &[u8]) -> bool {
        let budget = self.budget;
        let Some(pump) = self.pump.as_mut() else {
            return true;
        };
        let bound =
            presize_bound(pump.compressed_with(chunk), budget, chunk.len()).saturating_add(16);
        let more = bound.saturating_sub(pump.writer.bytes.len());
        pump.writer.bytes.try_grow_exact(more).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    /// BGZF-style: one gzip member per `block` bytes, and an empty last one.
    fn bgzf(data: &[u8], block: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for piece in data.chunks(block) {
            out.extend(gzip(piece));
        }
        out.extend(gzip(b""));
        out
    }

    /// A FASTA with a header block and `size` bytes of sequence lines.
    fn fasta(size: usize) -> Vec<u8> {
        let mut out = b";~schema: x\n;~checksum: y\n>s\n".to_vec();
        let line = [b"ACGT".repeat(20), b"\n".to_vec()].concat();
        while out.len() < size {
            out.extend_from_slice(&line);
        }
        out
    }

    /// A comparable form of a strip's outcome: the payload and summary, or
    /// the rejection's diagnostic, or the call failure.
    fn outcome(result: Result<(Vec<u8>, StripSummary), StripError>) -> String {
        match result {
            Ok((p, s)) => format!(
                "ok {} {} {} {:?}",
                s.header_lines,
                s.header_bytes,
                s.payload_bytes,
                Sha::digest(&p)
            ),
            Err(StripError::Framing {
                diagnostic,
                written_bytes,
            }) => format!("rejected {diagnostic:?} {written_bytes}"),
            Err(StripError::Engine(e)) => format!("failed {e:?}"),
        }
    }

    use sha2::Digest as _;
    type Sha = sha2::Sha256;

    /// Inputs whose strips succeed, are rejected (late header, BOM, a GFF3
    /// header before its version line, the header limit, truncated gzip) or
    /// fail (a sniffed metadata document), plain and gzip.
    fn inputs() -> Vec<(Container, Vec<u8>)> {
        let plain = fasta(200_000);
        let late = b">s\nACGT\n;~schema: late\n".to_vec();
        let bom = [b"\xef\xbb\xbf".to_vec(), plain.clone()].concat();
        let gff3 = b"#~schema: x\n##gff-version 3\nchr1\t.\tgene\n".to_vec();
        let mut big_header = b";~x: ".to_vec();
        big_header.extend(std::iter::repeat_n(b'a', 2 << 20));
        big_header.extend_from_slice(b"\n>s\nACGT\n");
        let mut out = Vec::new();
        for data in [
            plain.clone(),
            late,
            bom,
            big_header,
            b"".to_vec(),
            b"schema: x\n".to_vec(),
        ] {
            for container in [Container::Auto, Container::Fasta] {
                out.push((container, data.clone()));
                out.push((container, gzip(&data)));
            }
        }
        out.push((Container::Fasta, bgzf(&plain, 65_280)));
        out.push((Container::Fasta, gzip(&plain)[..100].to_vec()));
        out.push((Container::Gff3, gff3.clone()));
        out.push((Container::Gff3, gzip(&gff3)));
        out.push((Container::MetadataYaml, plain));
        out
    }

    /// Spec 017 T013g: the fallible whole-input strip gives exactly what
    /// `strip_bytes` gives (payload, summary, rejection with its written
    /// bytes, call failure), with the dry run (Wasm) and without (native).
    #[test]
    fn fallible_strip_matches_strip_bytes() {
        let engine = Engine::new().unwrap();
        for (i, (container, input)) in inputs().iter().enumerate() {
            let expected = outcome(engine.strip_bytes(*container, input));
            for exact in [true, false] {
                let got = match engine.strip_bytes_fallible(*container, input, exact, false) {
                    Ok(r) => outcome(Ok(r)),
                    Err(StripBytesError::Strip(e)) => outcome(Err(e)),
                    Err(e) => panic!("{i} {exact}: {e:?}"),
                };
                assert_eq!(got, expected, "{i} {container:?} {exact}");
            }
            let got = match engine.try_strip_bytes(*container, input) {
                Ok(r) => outcome(Ok(r)),
                Err(StripBytesError::Strip(e)) => outcome(Err(e)),
                Err(e) => panic!("{i}: {e:?}"),
            };
            assert_eq!(got, expected, "{i}");
        }
    }

    /// Review of #313 (F3): with the dry run, a rejection or a call failure
    /// comes before anything input-sized is reserved, as `strip_bytes`
    /// gives it: a payload that could never be held does not turn a cheap
    /// rejection into out of memory.
    #[test]
    fn a_rejection_comes_before_the_payload_is_reserved() {
        let engine = Engine::new().unwrap();
        let mut rejected = 0;
        for (i, (container, input)) in inputs().iter().enumerate() {
            let expected = engine.strip_bytes(*container, input);
            if expected.is_ok() {
                assert!(matches!(
                    engine.strip_bytes_fallible(*container, input, true, true),
                    Err(StripBytesError::OutOfMemory(_))
                ));
                continue;
            }
            rejected += 1;
            match engine.strip_bytes_fallible(*container, input, true, true) {
                Err(StripBytesError::Strip(e)) => {
                    assert_eq!(outcome(Err(e)), outcome(expected), "{i}")
                }
                other => panic!("{i}: {other:?}"),
            }
        }
        assert!(rejected >= 10, "{rejected}");
    }

    /// The exact buffer is reserved once at the payload's size, found by
    /// the dry run (plain, gzip, BGZF), so a gzip payload many times its
    /// input never grows by doubling (which holds up to three times the
    /// payload while it is copied). Without the dry run the buffer starts
    /// at the input's size and grows, as `strip_bytes`'s does.
    #[test]
    fn exact_buffer_is_sized_once_and_never_doubles() {
        let engine = Engine::new().unwrap();
        let data = fasta(4 << 20);
        let compressed = gzip(&data);
        assert!(compressed.len() * 100 < data.len());
        for input in [data.clone(), compressed.clone(), bgzf(&data, 65_280)] {
            let (payload, _) = engine
                .strip_bytes_fallible(Container::Auto, &input, true, false)
                .unwrap();
            assert!(payload.len() < data.len(), "the header is stripped");
            assert_eq!(payload.capacity(), payload.len());
        }
        // The doubling case, without the dry run.
        let (payload, _) = engine
            .strip_bytes_fallible(Container::Fasta, &compressed, false, false)
            .unwrap();
        assert!(payload.capacity() > payload.len(), "grew by doubling");
    }

    /// Memory that runs out is `OutOfMemory`, never an abort, and the
    /// messages say what did not fit.
    #[test]
    fn out_of_memory_is_an_error() {
        let engine = Engine::new().unwrap();
        let plain = fasta(1000);
        for input in [plain.clone(), gzip(&plain)] {
            for exact in [true, false] {
                match engine.strip_bytes_fallible(Container::Auto, &input, exact, true) {
                    Err(StripBytesError::OutOfMemory(m)) => assert!(
                        m.starts_with("memory ran out holding the stripped payload in memory ("),
                        "{m}"
                    ),
                    other => panic!("{other:?}"),
                }
            }
        }
        assert_eq!(
            payload_out_of_memory_message(10, 0),
            "memory ran out holding the stripped payload in memory (10 bytes or more); \
             use a host with more memory, or strip in chunks or file to file where the binding can"
        );
        assert!(
            payload_out_of_memory_message(10, 5)
                .contains("(10 bytes or more, with 5 bytes of working room beside it)")
        );
        // Larger than one buffer can be: more memory would not help.
        let m = payload_out_of_memory_message(isize::MAX as usize + 1, 0);
        assert!(m.contains("is larger than one buffer can be here"), "{m}");
        assert!(!m.contains("more memory"), "{m}");
        assert!(
            header_out_of_memory_message().starts_with("memory ran out holding the header block")
        );
    }

    /// Review of #313 (L1): a sniffed container buffers at most what
    /// sniffing reads, whatever the chunks: a short first chunk and then a
    /// large one strip as the whole input does.
    #[test]
    fn sniffing_buffers_at_most_the_sniff_limit() {
        let engine = Engine::new().unwrap();
        let data = fasta(1 << 20);
        let blank_led = [vec![b'\n'; 70_000], data.clone()].concat();
        for input in [&data, &blank_led] {
            let expected = outcome(engine.strip_bytes(Container::Auto, input));
            for first in [1usize, 5, 15, 16, 17, 65_535, 70_000] {
                let mut pump = StripPump::new(&engine, Container::Auto, Vec::new()).unwrap();
                let got = pump
                    .push_input(Some(&input[..first]))
                    .and_then(|()| pump.push_input(Some(&input[first..])))
                    .and_then(|()| pump.push_input(None))
                    .map(|()| {
                        let summary = pump.summary();
                        (pump.into_writer(), summary)
                    });
                assert_eq!(outcome(got), expected, "{first}");
            }
        }
    }
}
