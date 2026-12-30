// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Combine in chunks ([`CombineStream`]).

use super::*;

/// Where a [`CombineStream`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CombinePhase {
    /// Pass 1: the sequence is fed to [`CombineStream::hash`].
    Hashing,
    /// Pass 2: the sequence is fed again to [`CombineStream::write`].
    Writing,
    /// Finished, or failed: every call is [`EngineError::State`].
    Finished,
}

enum Phase {
    Hashing(Box<HashPass>),
    Writing(Box<(WritePass<OutputBuffer>, FirstPass)>),
    Finished,
}

/// Working room reserved and released (in Wasm only, where memory only
/// grows) before each call of a [`CombineStream`] once the checksum stream
/// has its header, and before each non-empty
/// [`MigrateStream::hash`](crate::migrate::MigrateStream::hash) and
/// [`MigrateStream::write`](crate::migrate::MigrateStream::write) call: for
/// what a call allocates infallibly (a gzip decoder, about 110 KiB, made at
/// the first push of a gzip input; the framer's few bytes of state; a
/// diagnostic; the binding's result). Migrate's pass 1 runs two decoders
/// (the source verifier's and the strip pipeline's) and a restamp, so
/// about 220 KiB of the room can go at its first gzip push; the P12 Wasm
/// memory tests must cover that call (specs/020 tasks.md T062).
pub const STREAM_ROOM: usize = 256 << 10;

/// A combine in push form: the host feeds the sequence twice, once to hash
/// it ([`CombineStream::hash`], then [`CombineStream::end_hash`]) and once
/// to write it ([`CombineStream::write`], then [`CombineStream::finish`]),
/// as [`Engine::combine_path`] reads its file twice. The output is
/// [`Engine::combine_path`]'s for the same sequence, however either pass is
/// split (the passes may be split differently): the header (and a GFF3
/// version line before it) comes out of the first write, the body after.
///
/// Pass 2 must feed the bytes pass 1 did: a keyed digest and the length of
/// the stripped stream are compared at [`CombineStream::finish`], which
/// fails with [`EngineError::InvalidArgument`] when they differ (the
/// output already released is then wrong; discard it). Likewise a pass-2
/// rejection (possible only when the input changed) follows released
/// output.
///
/// Memory does not grow with the sequence: the record and its two headers,
/// the header lines the framer holds (bounded by the header limits), at
/// most `header_bytes` of a GFF3 version line, the gzip decoder and one
/// call's output (a write stops once it has released its budget,
/// [`Stripper`](crate::Stripper)'s rule). Every buffer that grows does so
/// fallibly, and in Wasm working room is reserved before each call, so
/// memory that runs out is [`CombineError::OutOfMemory`]. After any error
/// the stream is finished: later calls are [`EngineError::State`].
pub struct CombineStream {
    phase: Phase,
    /// Wasm: the room for feeding the checksum stream its header, and for
    /// checking and validating the stamped header.
    header_room: usize,
    budget: usize,
}

fn stream_state(message: &str) -> CombineError {
    CombineError::Engine(EngineError::State {
        message: message.to_owned(),
    })
}

impl CombineStream {
    /// The default output budget of one [`CombineStream::write`] (1 MiB).
    pub const DEFAULT_OUTPUT_BUDGET: usize = crate::Stripper::DEFAULT_OUTPUT_BUDGET;

    /// The same stream, stopping each write once it has released `bytes`
    /// (at least 1) of output.
    pub fn with_output_budget(mut self, bytes: usize) -> CombineStream {
        self.budget = bytes.max(1);
        self
    }

    /// [`CombineStream::with_output_budget`] in place (specs/020 P9: a
    /// migrate stream's budget may be set after its first pass).
    pub(crate) fn set_output_budget(&mut self, bytes: usize) {
        self.budget = bytes.max(1);
    }

    /// A stream already in pass 2, from a pass 1 run elsewhere
    /// ([`Restamp`]): [`CombineStream::write`] and
    /// [`CombineStream::finish`] write `lead + header + body` and check
    /// that the stripped stream is the one pass 1 hashed.
    pub(crate) fn writing(first: FirstPass) -> Result<CombineStream, CombineError> {
        let write = WritePass::new(&first, OutputBuffer::default(), true)?;
        Ok(CombineStream {
            phase: Phase::Writing(Box::new((write, first))),
            header_room: 0,
            budget: CombineStream::DEFAULT_OUTPUT_BUDGET,
        })
    }

    /// Where the stream is.
    pub fn phase(&self) -> CombinePhase {
        match self.phase {
            Phase::Hashing(_) => CombinePhase::Hashing,
            Phase::Writing(_) => CombinePhase::Writing,
            Phase::Finished => CombinePhase::Finished,
        }
    }

    /// Run `f`, finishing the stream when it fails.
    fn run<T>(
        &mut self,
        f: impl FnOnce(&mut Phase, usize, usize) -> Result<T, CombineError>,
    ) -> Result<T, CombineError> {
        let (room, budget) = (self.header_room, self.budget);
        let result = crate::engine::guard(|| f(&mut self.phase, room, budget));
        if result.is_err() {
            self.phase = Phase::Finished;
        }
        result
    }

    /// Pass 1: the next bytes of the sequence (any size, empty too), all
    /// consumed.
    pub fn hash(&mut self, chunk: &[u8]) -> Result<(), CombineError> {
        self.run(|phase, header_room, _| {
            let pass = match phase {
                Phase::Hashing(pass) => pass,
                Phase::Writing(_) => return Err(stream_state("the first pass is over")),
                Phase::Finished => return Err(stream_state("the combine stream is finished")),
            };
            if chunk.is_empty() {
                return Ok(());
            }
            let room = if pass.started() {
                STREAM_ROOM
            } else {
                header_room
            };
            reserve_room(room, "combine in chunks")?;
            // While the transport is undecided its first bytes are
            // buffered: one byte at a time then, so a large chunk after a
            // one-byte one is not copied into that buffer.
            let mut rest = chunk;
            while pass.pump.sniffing() && !rest.is_empty() {
                pass.push(Some(&rest[..1]))?;
                rest = &rest[1..];
            }
            if !rest.is_empty() {
                pass.push(Some(rest))?;
            }
            Ok(())
        })
    }

    /// End of pass 1: the checksum is computed and the stamped header
    /// built and validated (a rejection here is the record's or the end
    /// of the sequence's). Pass 2 follows.
    pub fn end_hash(&mut self) -> Result<(), CombineError> {
        self.run(|phase, header_room, _| {
            match phase {
                Phase::Hashing(_) => {}
                Phase::Writing(_) => return Err(stream_state("the first pass is over")),
                Phase::Finished => return Err(stream_state("the combine stream is finished")),
            }
            let Phase::Hashing(mut pass) = std::mem::replace(phase, Phase::Finished) else {
                unreachable!("matched above")
            };
            let schema = room::SchemaRoom::arm();
            // The header's room, and the header check's copies of a GFF3
            // version line.
            let lead = pass.lead_len().saturating_mul(room::PER_LEAD_BYTE);
            reserve_room(header_room.saturating_add(lead), "combine in chunks")?;
            let first = pass.finish();
            if let Some(bytes) = schema.fault() {
                return Err(schema_out_of_memory(bytes, "the header"));
            }
            let first = first?;
            let write = WritePass::new(&first, OutputBuffer::default(), true)?;
            *phase = Phase::Writing(Box::new((write, first)));
            Ok(())
        })
    }

    /// The stamped checksum, once pass 1 has ended.
    pub fn checksum(&self) -> Option<&str> {
        match &self.phase {
            Phase::Writing(w) => Some(&w.1.checksum),
            _ => None,
        }
    }

    /// Pass 2: feed `chunk` until all of it is consumed or this call has
    /// released its output budget; the output released is appended to
    /// `out` (the header first, with the first byte of the body). Returns
    /// the input bytes consumed, at least one step of a non-empty chunk (64
    /// KiB plain, 1 KiB compressed): the caller feeds the rest again. One
    /// call releases less than the budget plus
    /// [`Stripper::MAX_STEP_OUTPUT`](crate::Stripper::MAX_STEP_OUTPUT) (and
    /// the header, the first time).
    pub fn write(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<usize, CombineError> {
        let mut consumed = 0;
        let result = self.run(|phase, _, budget| {
            let pair = match phase {
                Phase::Writing(pair) => pair,
                Phase::Hashing(_) => return Err(stream_state("the first pass is not over")),
                Phase::Finished => return Err(stream_state("the combine stream is finished")),
            };
            let (pass, first) = &mut **pair;
            // The output buffer first, then the room beside it.
            presize(pass, first, chunk, budget)?;
            reserve_room(STREAM_ROOM, "combine in chunks")?;
            let pushed = (|| {
                while consumed < chunk.len() && pass.writer().bytes.len() < budget {
                    let step = if pass.pump.sniffing() {
                        1
                    } else {
                        pass.pump.step(&chunk[consumed..])
                    };
                    pass.push_out(Some(&chunk[consumed..consumed + step]))?;
                    consumed += step;
                }
                Ok(())
            })();
            let drained = drain(&mut pass.writer().bytes, out);
            pushed.and(drained)
        });
        result.map(|()| consumed)
    }

    /// The output buffer a [`CombineStream::write`] of `chunk` takes beside
    /// its working room, for a caller that reserves room for the whole call.
    pub(crate) fn write_buffer(&mut self, chunk: &[u8]) -> usize {
        let Phase::Writing(pair) = &mut self.phase else {
            return 0;
        };
        let (pass, first) = &mut **pair;
        output_bound(pass, first, chunk, self.budget)
    }

    /// End of pass 2: the rest of the output is appended to `out`, and the
    /// summary returned once the second pass is known to be the first's.
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<CombineSummary, CombineError> {
        self.run(|phase, _, _| {
            match phase {
                Phase::Writing(_) => {}
                Phase::Hashing(_) => return Err(stream_state("the first pass is not over")),
                Phase::Finished => return Err(stream_state("the combine stream is finished")),
            }
            let Phase::Writing(pair) = std::mem::replace(phase, Phase::Finished) else {
                unreachable!("matched above")
            };
            let (mut pass, first) = *pair;
            reserve_room(STREAM_ROOM, "combine in chunks")?;
            let written = pass.finish_out(&first);
            let drained = drain(&mut pass.writer().bytes, out);
            let written = written?;
            drained?;
            Ok(first.summary(written))
        })
    }
}

/// Size a write's output buffer before it starts: the header the first
/// write releases, and the most the call can release (a plain input
/// releases at most what it consumes beyond what the framer held; a
/// compressed one up to the budget, capped at the default, plus one step's
/// expansion, so a huge budget is not reserved up front). Beyond it
/// the buffer still grows, fallibly.
fn presize(
    pass: &mut WritePass<OutputBuffer>,
    first: &FirstPass,
    rest: &[u8],
    budget: usize,
) -> Result<(), CombineError> {
    let bytes = output_bound(pass, first, rest, budget);
    let output = &mut pass.writer().bytes;
    let had = output.capacity();
    if output.try_grow_exact(bytes).is_err()
        || (output.capacity() != had && !small_room_beside(output))
    {
        pass.writer().out_of_memory = true;
        return Err(stream_out_of_memory());
    }
    Ok(())
}

/// The size [`presize`] gives.
fn output_bound(
    pass: &mut WritePass<OutputBuffer>,
    first: &FirstPass,
    rest: &[u8],
    budget: usize,
) -> usize {
    let header = if pass.pump.writer_mut().lead_done {
        0
    } else {
        first
            .header
            .len()
            .saturating_add(pass.pump.writer_mut().lead.len())
    };
    let body = crate::strip::presize_bound(pass.pump.compressed_with(rest), budget, rest.len());
    header.saturating_add(body)
}

/// Move what a call released into `out` (the buffers are swapped when `out`
/// is empty, so the stream keeps nothing; else `out` grows fallibly).
fn drain(released: &mut Vec<u8>, out: &mut Vec<u8>) -> Result<(), CombineError> {
    let released = std::mem::take(released);
    if out.is_empty() {
        *out = released;
    } else {
        if !grow_beside(out, released.len()) {
            return Err(stream_out_of_memory());
        }
        out.extend_from_slice(&released);
    }
    Ok(())
}

impl Engine {
    /// A chunked combine ([`CombineStream`]) of `record` with a sequence of
    /// `container` (`Fasta`, `FhpFasta`, `Gfa` or `Gff3`; the sequence may
    /// be gzip/BGZF, the output is plain). The record's rejections (not an
    /// object, a family the container does not carry) come here, as at the
    /// start of [`Engine::combine_path`].
    pub fn combine_stream(
        &self,
        record: &Value,
        container: Container,
    ) -> Result<CombineStream, CombineError> {
        crate::engine::guard(|| {
            let stamp = Stamp::new(self, record, container)?;
            self.reserve_header_room(&stamp)?;
            let header_room = self.stream_header_room(&stamp);
            let pass = HashPass::new(Arc::new(stamp), true)?;
            Ok(CombineStream {
                phase: Phase::Hashing(Box::new(pass)),
                header_room,
                budget: CombineStream::DEFAULT_OUTPUT_BUDGET,
            })
        })
    }

    /// [`Engine::combine_stream`] with `metadata` read from
    /// `metadata_container` ([`Engine::read_metadata`]), as
    /// [`Engine::combine_bytes`] reads it (in Wasm with the same working
    /// room).
    pub fn combine_stream_bytes(
        &self,
        metadata: &[u8],
        metadata_container: Container,
        container: Container,
    ) -> Result<CombineStream, CombineError> {
        let schema = room::SchemaRoom::arm();
        let record = crate::engine::guard(|| {
            self.reserve_metadata_room(metadata_container, metadata)?;
            self.read_metadata(metadata_container, metadata)
        });
        if let Some(bytes) = schema.fault() {
            return Err(schema_out_of_memory(bytes, "the metadata"));
        }
        let stream = self.combine_stream(&record?, container);
        if let Some(bytes) = schema.fault() {
            return Err(schema_out_of_memory(bytes, "the header"));
        }
        stream
    }

    /// The room a [`CombineStream`] reserves (in Wasm) before the checksum
    /// stream is fed its header and before the stamped header is checked:
    /// [`Engine::working_room`]'s allowances for the header and the record,
    /// without the sequence's (whose framer grows fallibly here).
    pub(super) fn stream_header_room(&self, stamp: &Stamp) -> usize {
        if !room::RESERVED {
            return 0;
        }
        let (size, lines) = match stamp.header(PLACEHOLDER) {
            Ok(header) => (header.len(), memchr::memchr_iter(b'\n', &header).count()),
            Err(_) => (0, 0),
        };
        let header = size.min(self.size_limit(LimitKind::HeaderBytes));
        let lines = lines.min(self.size_limit(LimitKind::HeaderLines).saturating_add(1));
        let (nodes, expansion) = count_nodes(&stamp.record);
        let nodes = nodes.min(self.size_limit(LimitKind::YamlNodes));
        room::FIXED
            .saturating_add(header.saturating_mul(room::PER_HEADER_BYTE))
            .saturating_add(lines.saturating_mul(room::PER_HEADER_LINE))
            .saturating_add(nodes.saturating_mul(room::PER_NODE))
            .saturating_add(expansion.saturating_mul(room::PER_EXPONENT_DIGIT))
    }
}
