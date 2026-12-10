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
struct StripPump<W> {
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
    writer: W,
}

impl<W: Write> StripPump<W> {
    fn new(engine: &Engine, container: Container, writer: W) -> Result<StripPump<W>, StripError> {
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
            writer,
        })
    }

    /// One compressed-domain chunk (or EOF via `None`).
    fn push_input(&mut self, chunk: Option<&[u8]>) -> Result<(), StripError> {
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
                    let mut decoder = gzip::Decoder::new();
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
    /// windows first.
    fn deliver(&mut self, piece: &[u8]) -> Result<(), StripError> {
        let Some((size, mut held)) = self.window.take() else {
            return self.deliver_now(piece);
        };
        held.extend_from_slice(piece);
        let mut start = 0;
        let mut outcome = Ok(());
        while held.len() - start >= size {
            outcome = self
                .deliver_now(&held[start..start + size])
                .and_then(|()| self.window_end());
            start += size;
            if outcome.is_err() {
                break;
            }
        }
        held.drain(..start);
        self.window = Some((size, held));
        outcome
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
            // copy was the input's size, beside the payload). Otherwise the
            // buffer stays under twice the sniff limit: a piece that does
            // not make it ready is shorter than that limit.
            if buffer.is_empty() && crate::engine::sniff_ready(piece, &mut self.sniffed) {
                self.detect = None;
                return self.exit_detect(piece);
            }
            buffer.extend_from_slice(piece);
            if !crate::engine::sniff_ready(buffer, &mut self.sniffed) {
                return Ok(());
            }
            let sniffed = std::mem::take(buffer);
            self.detect = None;
            return self.exit_detect(&sniffed);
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
        let kind = sniffed.kind().expect("checked above");
        self.framer = Some(framer_for(&self.engine, kind));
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
        let push = framer.push(chunk, &mut |part| match part {
            Part::Header(line, _number) => {
                summary.header_lines += 1;
                summary.header_bytes += line.len() as u64;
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
            Part::End => {}
        });
        if let Some(error) = self.io_error.take() {
            return Err(StripError::Engine(EngineError::io(&error)));
        }
        if let Err(error) = push {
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

    fn summary(&self) -> StripSummary {
        self.summary
    }

    fn into_writer(self) -> W {
        self.writer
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
        if self.bytes.try_reserve(data.len()).is_err() {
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
    /// that much without reallocating). With `exact`, the buffer is
    /// reserved once, at a bound of the payload plus `spare`: the input's
    /// size for a plain input, and for a gzip/BGZF input its decompressed
    /// size, counted by a first inflating pass that holds nothing (so the
    /// buffer never grows by doubling, which would hold up to three times
    /// the payload while it is copied). Without it, the first reservation
    /// is the input's size plus `spare` and the buffer grows as
    /// [`Engine::strip_bytes`]'s does (by doubling for a gzip input), each
    /// growth fallible: one pass, as natively, where memory is given back.
    /// Running out of memory is [`ReservingStripError::OutOfMemory`], never
    /// an abort. `fail` simulates it (fault injection).
    ///
    /// The container is checked before anything is reserved, so a
    /// metadata container is an invalid argument whatever the input's size.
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
        spare: usize,
        headroom: usize,
        exact: bool,
        fail: bool,
    ) -> Result<(Vec<u8>, StripSummary), ReservingStripError> {
        let writer = ReservingVec {
            bytes: Vec::new(),
            out_of_memory: false,
        };
        let mut pump =
            StripPump::new(self, container, writer).map_err(ReservingStripError::Strip)?;
        let payload_bound = if exact && input.starts_with(&gzip::MAGIC) {
            // What the main pass will decompress, at most: an invalid
            // stream stops both passes at the same byte, and the main pass
            // reports its error.
            let mut decoder = gzip::Decoder::new();
            let _ = decoder.push(input, &mut |_: &[u8]| Ok::<(), ()>(()));
            usize::try_from(decoder.decompressed()).unwrap_or(usize::MAX)
        } else {
            input.len()
        };
        let wanted = payload_bound.saturating_add(spare);
        if fail || pump.writer.bytes.try_reserve_exact(wanted).is_err() {
            drop(pump);
            return Err(ReservingStripError::OutOfMemory {
                output: wanted,
                room: 0,
            });
        }
        let mut room = Vec::<u8>::new();
        if room.try_reserve_exact(headroom).is_err() {
            drop(pump);
            return Err(ReservingStripError::OutOfMemory {
                output: wanted,
                room: headroom,
            });
        }
        drop(room);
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
    /// ([`StripBytesError::OutOfMemory`]) rather than an abort: the payload
    /// buffer is allocated fallibly, and the same payload, summary and
    /// diagnostics are returned otherwise. Where memory only grows (Wasm)
    /// the buffer is sized exactly, once (a gzip/BGZF input is counted by a
    /// first inflating pass), with room for the strip's other work reserved
    /// beside it, so a payload that does not fit is an error before the
    /// strip starts rather than a trap during it. Elsewhere it is one pass
    /// with the same allocations as [`Engine::strip_bytes`], each fallible.
    pub fn try_strip_bytes(
        &self,
        container: Container,
        input: &[u8],
    ) -> Result<(Vec<u8>, StripSummary), StripBytesError> {
        crate::engine::guard(|| {
            // Where memory only grows, the fixed room first, before the
            // passes that measure the input build their inflaters (review
            // of #305: a nearly full memory is an error, not a trap there).
            if crate::combine::room::RESERVED {
                let mut probe = Vec::<u8>::new();
                if probe
                    .try_reserve_exact(crate::combine::room::FIXED)
                    .is_err()
                {
                    return Err(StripBytesError::OutOfMemory(format!(
                        "memory ran out reserving room to strip the input ({} bytes); \
                         use a host with more memory",
                        crate::combine::room::FIXED
                    )));
                }
            }
            let room = self.strip_room(container, input);
            self.strip_bytes_reserving(
                container,
                input,
                0,
                room,
                crate::combine::room::RESERVED,
                fault::fails(),
            )
            .map_err(|e| match e {
                ReservingStripError::Strip(e) => StripBytesError::Strip(e),
                ReservingStripError::OutOfMemory { output, room } => {
                    StripBytesError::OutOfMemory(out_of_memory_message(output, room))
                }
            })
        })
    }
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
        StripBytesError::Strip(StripError::Engine(error))
    }
}

/// The message of [`StripBytesError::OutOfMemory`]: `bytes` is the
/// payload's size, at least; `room` the working room that did not fit
/// beside it (0 when the payload itself did not fit).
fn out_of_memory_message(bytes: usize, room: usize) -> String {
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
        reader: R,
        writer: W,
    ) -> Result<StripSummary, StripError> {
        self.strip_reader_windows(container, reader, writer, None)
    }

    /// [`Engine::strip_reader`], optionally framing the decompressed input
    /// in windows of `window` bytes, as the reference reads it
    /// (`read_chunks`, 1 MiB): the writer is flushed after each window
    /// frames cleanly, so a writer that only acts on flush never sees data
    /// from a window that holds a framing error (a late header line).
    pub(crate) fn strip_reader_windows<R: Read, W: Write>(
        &self,
        container: Container,
        mut reader: R,
        writer: W,
        window: Option<usize>,
    ) -> Result<StripSummary, StripError> {
        crate::engine::guard(|| {
            let mut pump = StripPump::new(self, container, writer)?;
            pump.window = window.map(|size| (size, Vec::new()));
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
                pump: Some(StripPump::new(self, container, Vec::new())?),
                budget: Stripper::DEFAULT_OUTPUT_BUDGET,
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
fn descriptor_number(path: &Path) -> Option<u32> {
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
    pump: Option<StripPump<Vec<u8>>>,
    budget: usize,
}

fn stripper_finished() -> StripError {
    StripError::Engine(EngineError::State {
        message: "the strip stream is finished".into(),
    })
}

/// Plain input per step: `strip_reader`'s read buffer.
const PLAIN_STEP: usize = 1 << 16;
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
    fn step(&self, rest: &[u8]) -> usize {
        let gzip = match &self.transport {
            Transport::Plain => false,
            Transport::Gzip(_) => true,
            Transport::Sniff(buffer) => {
                if buffer.len() + rest.len() < 2 {
                    return rest.len();
                }
                let head: Vec<u8> = buffer.iter().chain(rest).take(2).copied().collect();
                head == gzip::MAGIC
            }
        };
        rest.len().min(if gzip { GZIP_STEP } else { PLAIN_STEP })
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
            while consumed < chunk.len() && pump.writer.len() < budget {
                let end = consumed + pump.step(&chunk[consumed..]);
                pump.push_input(Some(&chunk[consumed..end]))?;
                consumed = end;
            }
            Ok(())
        });
        drain(&mut pump.writer, out);
        match result {
            Ok(()) => Ok(consumed),
            Err(e) => {
                self.pump = None;
                Err(e)
            }
        }
    }

    /// End of input: the remaining payload bytes are appended to `out`, and
    /// the summary is returned.
    pub fn finish(mut self, out: &mut Vec<u8>) -> Result<StripSummary, StripError> {
        let mut pump = self.pump.take().ok_or_else(stripper_finished)?;
        let result = crate::engine::guard(|| pump.push_input(None));
        drain(&mut pump.writer, out);
        result.map(|()| pump.summary())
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

    /// Spec 017 T013g: the fallible whole-input strip returns what
    /// `strip_bytes` returns (payload, summary, rejection), exact or not,
    /// for plain, gzip and BGZF inputs.
    #[test]
    fn reserving_strip_matches_strip_bytes() {
        let engine = Engine::new().unwrap();
        let plain = fasta(200_000);
        let late = b">s\nACGT\n;~schema: late\n".to_vec();
        let inputs = [
            plain.clone(),
            gzip(&plain),
            bgzf(&plain, 65_280),
            late.clone(),
            gzip(&late),
            b"".to_vec(),
            gzip(b""),
            // A truncated gzip stream: rejected (R1) by both.
            gzip(&plain)[..100].to_vec(),
        ];
        for (i, input) in inputs.iter().enumerate() {
            for container in [Container::Auto, Container::Fasta] {
                let expected = engine.strip_bytes(container, input);
                for exact in [true, false] {
                    let got =
                        engine.strip_bytes_reserving(container, input, 0, 1 << 20, exact, false);
                    match (&expected, got) {
                        (Ok((p, s)), Ok((q, t))) => {
                            assert_eq!(p, &q, "{i} {exact}");
                            assert_eq!(
                                (s.header_lines, s.header_bytes, s.payload_bytes),
                                (t.header_lines, t.header_bytes, t.payload_bytes)
                            );
                        }
                        (
                            Err(StripError::Framing { diagnostic: d, .. }),
                            Err(ReservingStripError::Strip(StripError::Framing {
                                diagnostic: e,
                                ..
                            })),
                        ) => assert_eq!((d.code, &d.message), (e.code, &e.message), "{i}"),
                        (expected, got) => panic!("{i} {exact}: {expected:?} vs {got:?}"),
                    }
                }
                let tried = engine.try_strip_bytes(container, input);
                match (&expected, tried) {
                    (Ok((p, _)), Ok((q, _))) => assert_eq!(p, &q, "{i}"),
                    (Err(StripError::Framing { .. }), Err(StripBytesError::Strip(_))) => {}
                    (expected, got) => panic!("{i}: {expected:?} vs {got:?}"),
                }
            }
        }
    }

    /// The exact buffer is reserved once at the payload's bound: the input
    /// for a plain input, the decompressed size for gzip and BGZF, so a
    /// gzip payload many times its input never grows by doubling (which
    /// holds up to three times the payload while it is copied). Without
    /// `exact` the buffer starts at the input's size and grows, as
    /// `strip_bytes`'s does.
    #[test]
    fn exact_buffer_is_sized_once_and_never_doubles() {
        let engine = Engine::new().unwrap();
        // No header: the payload is the whole decompressed input.
        let data = b">s\n"
            .iter()
            .copied()
            .chain(std::iter::repeat_n(b'A', 4 << 20))
            .collect::<Vec<u8>>();
        for input in [data.clone(), gzip(&data), bgzf(&data, 65_280)] {
            let (payload, _) = engine
                .strip_bytes_reserving(Container::Fasta, &input, 0, 0, true, false)
                .unwrap();
            assert_eq!(payload, data);
            assert_eq!(payload.capacity(), data.len());
        }
        // The doubling case: a gzip input far smaller than its payload.
        let compressed = gzip(&data);
        assert!(compressed.len() * 100 < data.len());
        let (payload, _) = engine
            .strip_bytes_reserving(Container::Fasta, &compressed, 0, 0, false, false)
            .unwrap();
        assert_eq!(payload, data);
        assert!(payload.capacity() > data.len(), "grew by doubling");
        // With spare room, and with a header stripped (the payload is
        // smaller than its bound).
        let plain = fasta(10_000);
        let (payload, _) = engine
            .strip_bytes_reserving(Container::Auto, &gzip(&plain), 7, 0, true, false)
            .unwrap();
        assert_eq!(payload.capacity(), plain.len() + 7);
        assert!(payload.len() < plain.len());
    }

    /// Memory that runs out is `OutOfMemory` (the payload, or the room
    /// beside it), never an abort; the container is checked first.
    #[test]
    fn out_of_memory_is_an_error() {
        let engine = Engine::new().unwrap();
        let plain = fasta(1000);
        let compressed = gzip(&plain);
        for (input, bound) in [(&plain, plain.len()), (&compressed, plain.len())] {
            match engine.strip_bytes_reserving(Container::Auto, input, 3, 0, true, true) {
                Err(ReservingStripError::OutOfMemory { output, room: 0 }) => {
                    assert_eq!(output, bound + 3)
                }
                _ => panic!("expected out of memory"),
            }
            // Room that cannot be had beside the payload.
            match engine.strip_bytes_reserving(Container::Auto, input, 0, usize::MAX, true, false) {
                Err(ReservingStripError::OutOfMemory { output, room }) => {
                    assert_eq!((output, room), (bound, usize::MAX))
                }
                _ => panic!("expected out of memory"),
            }
            // A payload that cannot be had at all.
            match engine.strip_bytes_reserving(Container::Auto, input, usize::MAX, 0, true, false) {
                Err(ReservingStripError::OutOfMemory { output, room: 0 }) => {
                    assert_eq!(output, usize::MAX)
                }
                _ => panic!("expected out of memory"),
            }
        }
        // A metadata container is an invalid argument, before anything is
        // reserved.
        assert!(matches!(
            engine.strip_bytes_reserving(Container::MetadataYaml, &plain, 0, 0, true, true),
            Err(ReservingStripError::Strip(StripError::Engine(
                EngineError::InvalidArgument { .. }
            )))
        ));
        assert!(matches!(
            engine.try_strip_bytes(Container::MetadataYaml, &plain),
            Err(StripBytesError::Strip(StripError::Engine(
                EngineError::InvalidArgument { .. }
            )))
        ));
        let message = out_of_memory_message(10, 0);
        assert_eq!(
            message,
            "memory ran out holding the stripped payload in memory (10 bytes or more); \
             use a host with more memory, or strip in chunks or file to file where the binding can"
        );
        assert!(
            out_of_memory_message(10, 5)
                .contains("(10 bytes or more, with 5 bytes of working room beside it)")
        );
    }
}
