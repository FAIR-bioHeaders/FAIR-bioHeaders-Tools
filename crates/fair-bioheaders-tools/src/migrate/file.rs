// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Files and streams (specs/020 P9, task T055; contracts/migrate.md M2, M5
//! A5 to A7, M5.1, M5.3, M10, M12, M13.1).
//!
//! One push core serves the three entry points. **Pass 1** feeds every
//! chunk to the engine's `Verify` stream (the source report: every layer,
//! the stated checksum verified) and to a strip pipeline (`StripPump`, the
//! framing `strip` and `combine` share), whose stripped bytes are held
//! until the header block ends. Then the header block alone is read and
//! [`super::migrate_header_record`] gives the provisional working record;
//! when it migrates, its header is stamped through `combine`'s
//! [`Restamp`]: `lead + header (placeholder checksum) + body` is hashed as
//! the rest of the input passes (A6). At the end of pass 1 the status is
//! decided from the whole input's report ([`super::migrate_record`], M3.1
//! steps 2 to 8), the final header is written and checked, and step 9
//! (the returned ledger entry) is decided. **Pass 2** (only `migrated`,
//! not `check_only`) is `combine`'s write pass ([`CombineStream`]): it
//! writes `lead + header + body` from a second read, and a keyed digest and
//! the length of the stripped stream must equal pass 1's, and so must a
//! keyed digest and the length of the whole raw input as fed (header lines
//! included and before decompression: T054a item 28), else the input changed
//! (`MIGRATE.input-changed`). Every byte written is fed to a second
//! `Verify` stream: the output must verify under the target contract
//! (M10.1), or the call is an internal error.
//!
//! A metadata input is held whole (at most `metadata_bytes`), read with
//! `Validate` and written by the YAML or JSON writer (A7); pass 2 only
//! checks that the input did not change, and the document is released by
//! `finish`.

use super::style;
use super::{
    CallSteps, Change, ChangeKind, Compression, Ledger, MigrateError, MigrateOptions, MigratePaths,
    MigrateStatus, Migration, Prepared, UsageCode, every_step,
};
use crate::combine::{self, CombineError, CombineStream, FirstPass, Restamp};
use crate::diagnostics::Code;
use crate::engine::{Container, Engine, EngineError, LimitKind, Operation, Progress, VerifyError};
use crate::framing::Kind;
use crate::fsafe;
use crate::report::{Diagnostic, Layer, LayerStatus, Report, Severity};
use crate::room_mark::TryGrow;
use crate::strip::{StripError, StripPump};
use crate::value::Value;
use std::borrow::Cow;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};

/// The size of the pieces pass 1 feeds the source read and the strip
/// pipeline (the engine's feed chunk). While the header block is open, the
/// strip pipeline is fed in smaller pieces ([`header_piece`]).
const PIECE: usize = crate::engine::FEED_CHUNK;

/// The piece the strip pipeline is fed in while the header block is open:
/// small enough that what one piece inflates to (deflate expands at most
/// about 1032 times) stays under `header_bytes`, so the held lines are
/// checked against their limit between pieces, never only after a piece
/// that inflated far past it.
fn header_piece(header_bytes: u64) -> usize {
    usize::try_from(header_bytes / 1100)
        .unwrap_or(PIECE)
        .clamp(16, PIECE)
}

/// Room reserved (Wasm only) before a record is migrated: its working
/// copy, the operation values copied into it and its `changes[]` grow
/// infallibly (M12), so twice the record's check room is reserved and
/// released first.
fn reserve_record_room(record: &Value) -> Result<(), MigrateError> {
    combine::reserve_room(
        combine::check_room(record).saturating_mul(2),
        "migrate the record",
    )
    .map_err(from_combine)
}

pub(super) fn from_combine(error: CombineError) -> MigrateError {
    match error {
        CombineError::OutOfMemory(message) => MigrateError::out_of_memory(message),
        CombineError::Engine(e) => MigrateError::from(e),
        CombineError::Rejected(d) => bug(
            Bug::OutputRejected,
            format_args!(
                "the written output was rejected ({}: {})",
                d.code, d.message
            ),
        ),
    }
}

/// Room reserved (Wasm only) to write a metadata document: what the writer
/// holds beside its output, to count that, then both. The record may hold
/// edited values the input's own room does not cover.
fn reserve_document_room(record: &Value, json: bool) -> Result<(), MigrateError> {
    const WHAT: &str = "write the document";
    if !combine::room::RESERVED {
        return Ok(());
    }
    let working = crate::serialize::working_room(record);
    combine::reserve_room(working, WHAT).map_err(from_combine)?;
    // A document that cannot be written says so when it is.
    let Ok(size) = crate::serialize::document_size(record, json) else {
        return Ok(());
    };
    // It grows by doubling, and both blocks are held as it moves.
    let room = working.saturating_add(size.saturating_mul(3));
    combine::reserve_room(room, WHAT).map_err(from_combine)
}

fn from_verify(error: VerifyError) -> MigrateError {
    match error {
        VerifyError::OutOfMemory(message) => MigrateError::out_of_memory(message),
        VerifyError::Engine(e) => MigrateError::from(e),
    }
}

fn internal(message: String) -> MigrateError {
    MigrateError::engine(EngineError::Internal { message })
}

/// The internal errors that only a migrate bug can give, each with a tag
/// (`migrate bug [tag]`) a test or fuzz target can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bug {
    /// A file input migrated, but its report names no sequence container.
    NoSequenceContainer,
    /// The source verified and migrates, but the strip pipeline of the new
    /// side failed.
    StripFailed,
    /// The whole input migrates, but its header block alone did not.
    NoProvisional,
    /// The working record differs between the header block and the whole
    /// input.
    ProvisionalDiffers,
    /// The written output does not verify, select the target, carry the
    /// stamped checksum or read back as the working record (M10.1).
    OutputCheck,
    /// A metadata input read but does not decompress or decode again.
    MetadataReread,
    /// The written output was rejected by the combine checks.
    OutputRejected,
}

impl Bug {
    pub(crate) fn tag(self) -> &'static str {
        match self {
            Bug::NoSequenceContainer => "no-sequence-container",
            Bug::StripFailed => "strip-failed",
            Bug::NoProvisional => "no-provisional",
            Bug::ProvisionalDiffers => "provisional-differs",
            Bug::OutputCheck => "output-check",
            Bug::MetadataReread => "metadata-reread",
            Bug::OutputRejected => "output-rejected",
        }
    }
}

fn bug(which: Bug, message: impl std::fmt::Display) -> MigrateError {
    internal(format!(
        "migrate bug [{}]: {message}; nothing was written",
        which.tag()
    ))
}

fn state(message: &str) -> MigrateError {
    MigrateError::engine(EngineError::State {
        message: message.to_owned(),
    })
}

/// The compression of an input that starts with `head`.
fn compression_of(head: &[u8]) -> Compression {
    if !head.starts_with(&crate::gzip::MAGIC) {
        return Compression::Plain;
    }
    // BGZF: FEXTRA set, and the first extra subfield is `BC` (SAM spec 4.1).
    if head.len() >= 14 && head[3] & 0x04 != 0 && &head[12..14] == b"BC" {
        Compression::Bgzf
    } else {
        Compression::Gzip
    }
}

/// The stripped bytes of pass 1: held until the provisional record is
/// known, then pushed to the restamp.
#[derive(Default)]
struct Held {
    buffer: Vec<u8>,
    /// The most the buffer holds: past it the bytes are dropped and
    /// `overflow` set (the file is then refused `LIMIT.header-bytes`), so a
    /// piece that inflates is never held whole.
    cap: usize,
    overflow: bool,
    restamp: Option<Restamp>,
    /// No new header will be needed (the provisional record does not
    /// migrate, or the new side failed): bytes are dropped.
    off: bool,
    error: Option<CombineError>,
    out_of_memory: bool,
}

impl Write for Held {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.off || self.error.is_some() || self.overflow {
            return Ok(data.len());
        }
        if let Some(restamp) = &mut self.restamp {
            if let Err(e) = restamp.push(data) {
                self.error = Some(e);
            }
            return Ok(data.len());
        }
        if self.buffer.len().saturating_add(data.len()) > self.cap {
            self.overflow = true;
            self.buffer = Vec::new();
            return Ok(data.len());
        }
        if self.buffer.try_grow(data.len()).is_err() {
            self.out_of_memory = true;
            return Err(std::io::ErrorKind::OutOfMemory.into());
        }
        self.buffer.extend_from_slice(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Pass 1.
struct Hashing {
    /// The source read (`Verify`, or `Validate` for an explicit metadata
    /// input).
    verifier: Option<crate::engine::Verifier>,
    verifier_done: bool,
    /// The strip pipeline of the new side; `None` once it failed (the
    /// source report then refuses, or the call is an internal error).
    pump: Option<StripPump<Held>>,
    /// Whether the provisional record was decided.
    provisional_done: bool,
    /// The provisional working record, when it migrates.
    provisional: Option<Value>,
    /// The header lines read when the provisional record was decided
    /// before the header block ended (the lines after the last header line
    /// grew past `header_bytes`): a later header line is then among them.
    speculated: Option<usize>,
    /// Memory ran out deciding the provisional record: an `OutOfMemory`
    /// if the input turns out to migrate (M3.1: it never hides an answer
    /// the input decides).
    provisional_oom: Option<String>,
    /// The first bytes of the input (compression).
    head: Vec<u8>,
    /// A metadata input (or one not yet sniffed): its bytes; `None` once
    /// it is known to be a sequence file.
    raw: Option<Vec<u8>>,
    /// The keyed digest and length of the whole raw input, header lines
    /// included: pass 2 compares them, so a change anywhere in the input
    /// between the passes, a header-only change too, is
    /// `MIGRATE.input-changed` (T054a item 28, David 2026-12-23). SipHash's
    /// `write` is concatenative (it buffers partial words), so the digest
    /// does not depend on how the input is split.
    digest: std::collections::hash_map::DefaultHasher,
    length: u64,
    /// `LIMIT.header-bytes` for body bytes among the header lines (M12).
    limit: Option<Diagnostic>,
}

/// Pass 2.
enum Writing {
    Sequence {
        stream: Box<CombineStream>,
        check: Box<crate::engine::Verifier>,
        /// The input changed: everything else is ignored until `finish`.
        changed: bool,
        /// The keyed digest and length of the raw input read so far, and
        /// pass 1's (the whole input: a header-only change is caught here,
        /// the stripped stream's check catches the rest).
        digest: std::collections::hash_map::DefaultHasher,
        length: u64,
        expected: (u64, u64),
    },
    Metadata {
        output: Vec<u8>,
        digest: std::collections::hash_map::DefaultHasher,
        length: u64,
        expected: (u64, u64),
    },
}

enum Phase {
    Hashing(Box<Hashing>),
    Writing(Box<Writing>, Box<Migration>),
    Finished,
}

/// The push core of every entry point.
struct Core<'o> {
    engine: Engine,
    /// The container as given (`Auto` sniffs).
    container: Container,
    options: Cow<'o, MigrateOptions>,
    prepared: Prepared,
    keys: std::collections::hash_map::RandomState,
    budget: usize,
    /// `header_piece` of the engine's `header_bytes`.
    header_piece: usize,
    phase: Phase,
}

/// What [`MigrateStream::end_hash`] decided.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum MigratePhase {
    /// `migrated` and not `check_only`: feed the input again to
    /// [`MigrateStream::write`], then call [`MigrateStream::finish`].
    #[non_exhaustive]
    Write {
        /// The size of the output pass 2 writes.
        output_bytes: u64,
    },
    /// Every other result: the migration (no pass 2). Boxed: a
    /// `Migration` is large.
    Done(Box<Migration>),
}

impl<'o> Core<'o> {
    fn new(
        engine: &Engine,
        container: Container,
        options: Cow<'o, MigrateOptions>,
        step: CallSteps<'_>,
    ) -> Result<Core<'o>, MigrateError> {
        // M3.1 step 1: the options alone, before the input is opened.
        let prepared = super::prepare(engine, &options, step)?;
        let keys = std::collections::hash_map::RandomState::new();
        let metadata = matches!(container, Container::MetadataYaml | Container::MetadataJson);
        // The source read: `Validate` for a metadata input (M4), `Verify`
        // otherwise (every layer, the checksum included).
        let op = if metadata {
            Operation::Validate
        } else {
            Operation::Verify
        };
        let verifier = Some(engine.stream(op, container).bounded());
        let header_bytes = engine.limit(LimitKind::HeaderBytes).unwrap_or(u64::MAX);
        // The held lines are checked against `header_bytes` between
        // pieces (`push_pump`); one piece adds at most about `header_bytes`
        // more, so twice the limit plus a piece is never reached by a file
        // the checks accept.
        let held = Held {
            cap: usize::try_from(header_bytes)
                .unwrap_or(usize::MAX)
                .saturating_mul(2)
                .saturating_add(PIECE),
            ..Held::default()
        };
        let pump = if metadata {
            None
        } else {
            Some(
                StripPump::new(engine, container, held)
                    .map_err(strip_error)?
                    .fallible()
                    .keeping_header()
                    .tolerating_metadata(),
            )
        };
        let hashing = Hashing {
            verifier,
            verifier_done: false,
            pump,
            // A metadata input has no header block to hold.
            provisional_done: metadata,
            provisional: None,
            speculated: None,
            provisional_oom: None,
            head: Vec::new(),
            raw: (metadata || container == Container::Auto).then(Vec::new),
            digest: keys.build_hasher(),
            length: 0,
            limit: None,
        };
        Ok(Core {
            engine: engine.clone(),
            container,
            options,
            prepared,
            keys,
            budget: CombineStream::DEFAULT_OUTPUT_BUDGET,
            header_piece: header_piece(header_bytes),
            phase: Phase::Hashing(Box::new(hashing)),
        })
    }

    /// Pass 1: the next bytes (any size).
    fn hash(&mut self, chunk: &[u8]) -> Result<(), MigrateError> {
        if !matches!(self.phase, Phase::Hashing(_)) {
            return Err(state("the first pass is over"));
        }
        // Per call, as `CombineStream::hash` does (Wasm only; natively a
        // no-op): working room for what the call allocates infallibly
        // further down (the gzip decoder, the framers' state, the
        // `Restamp` pass and a diagnostic). Review thread #381
        // (combine.rs:2490): `Restamp::push` is reached only from here.
        if !chunk.is_empty() {
            combine::reserve_room(combine::STREAM_ROOM, "migrate in chunks")
                .map_err(from_combine)?;
        }
        let metadata_cap = self
            .engine
            .limit(LimitKind::MetadataBytes)
            .unwrap_or(u64::MAX);
        for piece in chunk.chunks(PIECE) {
            let Phase::Hashing(h) = &mut self.phase else {
                return Err(state("the first pass is over"));
            };
            if h.head.len() < 16 {
                let take = (16 - h.head.len()).min(piece.len());
                h.head.extend_from_slice(&piece[..take]);
            }
            h.digest.write(piece);
            h.length += piece.len() as u64;
            if let Some(raw) = &mut h.raw {
                if raw.len() as u64 + piece.len() as u64 > metadata_cap {
                    // Past the limit: the source read refuses it.
                    h.raw = None;
                } else if raw.try_grow(piece.len()).is_err() {
                    return Err(MigrateError::out_of_memory(
                        "memory ran out holding the metadata input",
                    ));
                } else {
                    raw.extend_from_slice(piece);
                }
            }
            if let (Some(verifier), false) = (&mut h.verifier, h.verifier_done) {
                // A Verify stream is Complete only once it has failed.
                if verifier.try_feed(piece).map_err(from_verify)? == Progress::Complete {
                    // The source is refused: the new side is not needed,
                    // nor a metadata copy (the pump may not have sniffed
                    // yet: a BOM-led FASTA fails in its first piece).
                    h.verifier_done = true;
                    h.pump = None;
                    h.provisional_done = true;
                    h.raw = None;
                }
            }
            let size = if h.provisional_done {
                PIECE
            } else {
                self.header_piece
            };
            for part in piece.chunks(size) {
                self.push_pump(Some(part))?;
            }
        }
        Ok(())
    }

    /// Feed the strip pipeline of the new side (`None`: the end).
    fn push_pump(&mut self, piece: Option<&[u8]>) -> Result<(), MigrateError> {
        let cap = self
            .engine
            .limit(LimitKind::HeaderBytes)
            .unwrap_or(u64::MAX);
        let Phase::Hashing(h) = &mut self.phase else {
            return Ok(());
        };
        let Some(pump) = &mut h.pump else {
            return Ok(());
        };
        if let Err(e) = pump.push_input(piece) {
            let out_of_memory = pump.out_of_memory() || pump.writer_mut().out_of_memory;
            h.pump = None;
            h.provisional_done = true;
            // A sequence file (or no file at all): no metadata copy.
            h.raw = None;
            if out_of_memory {
                return Err(MigrateError::out_of_memory(
                    "memory ran out holding the header block and the lines among it",
                ));
            }
            // A framing failure: the source read reports it.
            if let StripError::Engine(e) = e {
                if !matches!(e, EngineError::InvalidArgument { .. }) {
                    return Err(MigrateError::from(e));
                }
            }
            return Ok(());
        }
        if pump.container().is_some_and(|c| c.kind().is_some()) {
            // A sequence file: no metadata copy is needed.
            h.raw = None;
        }
        if pump.container().is_some_and(|c| c.kind().is_none()) {
            // Metadata (sniffed): no strip pipeline.
            h.pump = None;
            h.provisional_done = true;
            return Ok(());
        }
        // M5.3, M12: the lines before or among the header lines (the GFF3
        // lead too) are held, to be written after the new header, so they
        // count with the header against `header_bytes`. Lines after the
        // last header line are not among them: once the held bytes grow past
        // the limit, the provisional record is decided from the header lines
        // read so far and the held bytes go to the restamp (`speculated`).
        // A header line after that is among lines over the limit.
        let summary = pump.summary();
        let lines = pump.header_lines().len();
        let among = pump.payload_at_header();
        let late = h.speculated.is_some_and(|n| lines > n);
        let overflow = pump.writer_mut().overflow;
        if h.limit.is_none()
            && (summary.header_bytes.saturating_add(among) > cap || late || overflow)
        {
            h.limit = Some(
                Diagnostic::new(
                    Code::LimitHeaderBytes,
                    format!(
                        "the header lines and the comment or blank lines before or among them exceed \
                         {cap} bytes (migrate holds those lines to write them after the new header; \
                         raise the header_bytes limit to migrate this file)"
                    ),
                )
                .at_line(1),
            );
            pump.writer_mut().off = true;
            pump.writer_mut().buffer = Vec::new();
            h.provisional_done = true;
        }
        if h.provisional_done {
            return Ok(());
        }
        let held = pump.writer_mut().buffer.len() as u64;
        if pump.ended_at().is_none()
            && piece.is_some()
            && summary.header_bytes.saturating_add(held) > cap
        {
            h.speculated = Some(lines);
            h.provisional_done = true;
            return self.start_restamp();
        }
        // The block ends at the first record, or with the input (a file
        // that is only a header).
        if pump.ended_at().is_some() || piece.is_none() {
            h.provisional_done = true;
            self.start_restamp()?;
        }
        Ok(())
    }

    /// The header block has ended: read it, decide the provisional working
    /// record, and start hashing its header (or stop holding bytes).
    fn start_restamp(&mut self) -> Result<(), MigrateError> {
        let Phase::Hashing(h) = &mut self.phase else {
            return Ok(());
        };
        let Some(pump) = &mut h.pump else {
            return Ok(());
        };
        let container = match self.container {
            Container::Auto => pump.container().unwrap_or(Container::Auto),
            c => c,
        };
        let Some(kind) = container.kind() else {
            return Ok(());
        };
        let held = std::mem::take(&mut pump.writer_mut().buffer);
        let lead_len = if kind == Kind::Gff3 {
            match memchr::memchr2(b'\n', b'\r', &held) {
                Some(i) if held[i] == b'\r' && held.get(i + 1) == Some(&b'\n') => i + 2,
                Some(i) => i + 1,
                None => held.len(),
            }
        } else {
            0
        };
        let provisional = match provisional_record(
            &self.engine,
            &self.prepared,
            &self.options,
            container,
            &held[..lead_len],
            pump.header_lines(),
        ) {
            Ok(record) => record,
            Err(MigrateError::OutOfMemory { message, .. }) => {
                h.provisional_oom = Some(message);
                None
            }
            Err(e) => return Err(e.with_compression(Some(compression_of(&h.head)))),
        };
        let held_sink = pump.writer_mut();
        match provisional {
            Some(record) => match Restamp::new(&self.engine, &record, container) {
                Ok(mut restamp) => {
                    if let Err(e) = restamp.push(&held) {
                        held_sink.error = Some(e);
                        held_sink.off = true;
                    } else {
                        held_sink.restamp = Some(restamp);
                    }
                    h.provisional = Some(record);
                }
                Err(e) => {
                    held_sink.error = Some(e);
                    held_sink.off = true;
                    h.provisional = Some(record);
                }
            },
            None => held_sink.off = true,
        }
        Ok(())
    }

    /// End of pass 1: decide.
    fn end_hash(&mut self) -> Result<MigratePhase, MigrateError> {
        if !matches!(self.phase, Phase::Hashing(_)) {
            return Err(state("the first pass is over"));
        }
        self.push_pump(None)?;
        let Phase::Hashing(h) = std::mem::replace(&mut self.phase, Phase::Finished) else {
            unreachable!("checked above")
        };
        let mut h = *h;
        let compression = compression_of(&h.head);
        let schema = combine::room::SchemaRoom::arm();
        let mut seen: Option<Migration> = None;
        let decided = (|| {
            let verifier = h.verifier.take().expect("pass 1 reads the source");
            let report = verifier.try_finish().map_err(from_verify)?;
            seen = Migration::read_from(&report);
            if report.container.kind().is_none() {
                self.end_metadata(&mut h, report, compression)
            } else {
                self.end_sequence(&mut h, report, compression)
            }
        })();
        let decided = match schema.fault() {
            Some(bytes) => Err(MigrateError::out_of_memory(format!(
                "memory ran out reserving room to check the record ({bytes} bytes); use a host \
                 with more memory"
            ))),
            None => decided,
        };
        decided.map_err(|e| {
            let e = match &seen {
                Some(seen) => e.with_context(seen),
                None => e,
            };
            e.with_compression(Some(compression))
        })
    }

    /// The source report of a sequence input, decided; A5, A6.
    fn end_sequence(
        &mut self,
        h: &mut Hashing,
        report: Report,
        compression: Compression,
    ) -> Result<MigratePhase, MigrateError> {
        if let Some(record) = &report.metadata {
            reserve_record_room(record)?;
        }
        // M3.1, M12 (T054a item 21): the held lines are a hard resource
        // limit. They refuse whatever comes after the precondition (needs,
        // an unchanged or already-current record, a step-5 usage error),
        // unlike the written header's limits, which apply to a migrated
        // result only; a step-2 usage error and an M4 refusal come first.
        if let Some(limit) = h.limit.take() {
            let mut m = super::migrate_record_held(
                &self.engine,
                &self.prepared,
                &self.options,
                &report,
                limit,
            )?;
            m.compression = Some(compression);
            return Ok(MigratePhase::Done(Box::new(refused_file(m))));
        }
        let mut m = super::migrate_record(&self.engine, &self.prepared, &self.options, &report)?;
        m.compression = Some(compression);
        if m.status != MigrateStatus::Migrated {
            return Ok(MigratePhase::Done(Box::new(m)));
        }
        let Some(container) = m.container.filter(|c| c.kind().is_some()) else {
            return Err(bug(
                Bug::NoSequenceContainer,
                "a file input migrated without a sequence container",
            ));
        };
        let kind = container.kind().expect("a sequence container");
        let Some(mut pump) = h.pump.take() else {
            return Err(bug(
                Bug::StripFailed,
                "the source verified but its strip pipeline failed",
            ));
        };
        let held = std::mem::take(pump.writer_mut());
        if let Some(e) = held.error {
            return match e {
                CombineError::Rejected(d) if d.code.starts_with("LIMIT.") => {
                    Ok(MigratePhase::Done(Box::new(refused(m, vec![*d]))))
                }
                other => Err(from_combine(other)),
            };
        }
        let (Some(restamp), Some(provisional)) = (held.restamp, h.provisional.as_ref()) else {
            if let Some(message) = h.provisional_oom.take() {
                return Err(MigrateError::out_of_memory(message));
            }
            return Err(bug(
                Bug::NoProvisional,
                "the source migrates but its header block alone did not",
            ));
        };
        if m.record.as_ref() != Some(provisional) {
            return Err(bug(
                Bug::ProvisionalDiffers,
                "the working record differs between the header block and the whole input",
            ));
        }
        // A5, A6: the final header, checked as combine checks it.
        let first = match restamp.finish() {
            Ok(first) => first,
            Err(CombineError::Rejected(d)) if d.code.starts_with("LIMIT.") => {
                // M3.1 step 7: the written header is over a limit.
                return Ok(MigratePhase::Done(Box::new(refused(m, vec![*d]))));
            }
            Err(e) => return Err(from_combine(e)),
        };
        let source_record = report.metadata.as_ref();
        self.file_changes(&mut m, kind, pump.header_lines(), source_record, &first)?;
        m.checksum_after = Some(first.checksum().to_owned());
        m.output_bytes = first.output_bytes();
        // M3.1 step 9: the returned entry against the ledger.
        self.ledger_entry(&mut m)?;
        if self.options.check_only {
            return Ok(MigratePhase::Done(Box::new(m)));
        }
        let stream = CombineStream::writing(first)
            .map_err(from_combine)?
            .with_output_budget(self.budget);
        let check = self.engine.stream(Operation::Verify, container).bounded();
        let output_bytes = m.output_bytes;
        self.phase = Phase::Writing(
            Box::new(Writing::Sequence {
                stream: Box::new(stream),
                check: Box::new(check),
                changed: false,
                digest: self.keys.build_hasher(),
                length: 0,
                expected: (h.digest.finish(), h.length),
            }),
            Box::new(m),
        );
        Ok(MigratePhase::Write { output_bytes })
    }

    /// M3.1 step 9 and M8.3: the entry of a migrated file, merged into a
    /// copy of the ledger (`ledger-conflict`).
    fn ledger_entry(&self, m: &mut Migration) -> Result<(), MigrateError> {
        let (Some(old), Some(new), Some(target)) =
            (&m.checksum_before, &m.checksum_after, &m.target)
        else {
            return Ok(());
        };
        let entry = super::LedgerEntry::new(
            self.options.label.clone(),
            target.header_type.clone(),
            old.clone(),
            new.clone(),
        );
        let ledger: &Ledger = &self.prepared.ledger;
        ledger.check_insert(&entry).map_err(|e| e.with_context(m))?;
        m.ledger_entry = Some(entry);
        Ok(())
    }

    /// The M5.1 items, A5 (`header-rewritten`) and A6 (`checksum`) of a
    /// migrated file, after the record-level changes.
    fn file_changes(
        &self,
        m: &mut Migration,
        kind: Kind,
        lines: &[(Vec<u8>, u64)],
        source: Option<&Value>,
        first: &FirstPass,
    ) -> Result<(), MigrateError> {
        let record = m.record.as_ref().expect("a migrated record");
        let mut changes = Vec::new();
        if kind == Kind::Fasta {
            marker_changes(record, &mut String::new(), &mut changes);
        }
        let prefix = kind.prefix();
        let texts: Option<Vec<&str>> = lines
            .iter()
            .map(|(line, _)| {
                let mut body = &line[prefix.len().min(line.len())..];
                while let [rest @ .., b'\n' | b'\r'] = body {
                    body = rest;
                }
                std::str::from_utf8(body).ok()
            })
            .collect();
        if let Some(texts) = texts {
            let styles = style::scan(&texts.join("\n")).map_err(style_memory)?;
            let comments = styles.comments.len();
            block_changes(&styles, source, record, &mut changes);
            for (line, text) in styles.comments {
                let mut change = Change::new(ChangeKind::CommentRemoved);
                change.line = lines.get(line - 1).map(|(_, n)| *n);
                change.text = Some(text);
                changes.push(change);
            }
            if comments > 0 {
                m.warnings.push(comment_warning(comments));
            }
        }
        let header = first.header();
        let mut rewritten = Change::new(ChangeKind::HeaderRewritten);
        rewritten.lines_before = Some(lines.len() as u64);
        rewritten.bytes_before = Some(lines.iter().map(|(l, _)| l.len() as u64).sum());
        rewritten.lines_after = Some(memchr::memchr_iter(b'\n', header).count() as u64);
        rewritten.bytes_after = Some(header.len() as u64);
        changes.push(rewritten);
        changes.push(Change::value_change(
            ChangeKind::Checksum,
            "/checksum",
            m.checksum_before.clone().map(Value::String),
            Some(Value::String(first.checksum().to_owned())),
        ));
        m.changes.extend(changes);
        // Warnings of checking the written header that the working
        // record's check did not already give.
        let mut known: std::collections::HashSet<(String, Option<String>)> = m
            .warnings
            .iter()
            .map(|k| (k.code.to_string(), k.location.json_pointer.clone()))
            .collect();
        for w in first.warnings() {
            if known.insert((w.code.to_string(), w.location.json_pointer.clone())) {
                m.warnings.push(w.clone());
            }
        }
        Ok(())
    }

    /// The source report of a metadata input, decided; A7.
    fn end_metadata(
        &mut self,
        h: &mut Hashing,
        report: Report,
        compression: Compression,
    ) -> Result<MigratePhase, MigrateError> {
        let raw = h.raw.take();
        let report = match (&raw, self.container) {
            // A sniffed metadata input was read with `Verify`: read it as
            // `validate` does (M4).
            (Some(raw), Container::Auto) => self
                .engine
                .try_verify_bytes(Operation::Validate, report.container, raw)
                .map_err(from_verify)?,
            _ => report,
        };
        if let Some(record) = &report.metadata {
            reserve_record_room(record)?;
        }
        let mut m = super::migrate_record(&self.engine, &self.prepared, &self.options, &report)?;
        m.compression = Some(compression);
        if m.status != MigrateStatus::Migrated {
            return Ok(MigratePhase::Done(Box::new(m)));
        }
        let Some(raw) = raw else {
            return Err(bug(
                Bug::MetadataReread,
                "a metadata input over the metadata_bytes limit read",
            ));
        };
        let text = decompressed(&self.engine, &raw)?;
        let record = m.record.as_ref().expect("a migrated record");
        let json = report.container == Container::MetadataJson;
        reserve_document_room(record, json)?;
        let written = if json {
            crate::serialize::json(record)
        } else {
            crate::serialize::yaml(record)
        };
        let output = match written {
            Ok(text) => text.into_bytes(),
            Err(crate::serialize::SerializeError::TooDeep { .. }) => {
                return Ok(MigratePhase::Done(Box::new(refused(
                    m,
                    vec![Diagnostic::new(
                        Code::LimitYamlDepth,
                        "the migrated document is nested too deeply to write",
                    )],
                ))));
            }
            Err(e) => return Err(internal(format!("migrate: writing the document: {e}"))),
        };
        // M10.1 and M10.5: the document reads back as the working record,
        // valid under the target contract.
        let check = self
            .engine
            .try_verify_bytes(Operation::Validate, report.container, &output)
            .map_err(from_verify)?;
        check_output(&check, &m, record, false)?;
        let mut changes = Vec::new();
        let bom = text.starts_with("\u{feff}");
        let body = text.strip_prefix('\u{feff}').unwrap_or(&text);
        if !json {
            let styles = style::scan(body).map_err(style_memory)?;
            let comments = styles.comments.len();
            block_changes(&styles, report.metadata.as_ref(), record, &mut changes);
            for (line, text) in styles.comments {
                let mut change = Change::new(ChangeKind::CommentRemoved);
                change.line = Some(line as u64);
                change.text = Some(text);
                changes.push(change);
            }
            if comments > 0 {
                m.warnings.push(comment_warning(comments));
            }
        }
        if bom {
            changes.push(Change::new(ChangeKind::BomRemoved));
        }
        let mut rewritten = Change::new(ChangeKind::DocumentRewritten);
        rewritten.lines_before = Some(line_count(text.as_bytes()));
        rewritten.bytes_before = Some(text.len() as u64);
        rewritten.lines_after = Some(line_count(&output));
        rewritten.bytes_after = Some(output.len() as u64);
        changes.push(rewritten);
        m.changes.extend(changes);
        m.output_bytes = output.len() as u64;
        if self.options.check_only {
            return Ok(MigratePhase::Done(Box::new(m)));
        }
        let output_bytes = m.output_bytes;
        self.phase = Phase::Writing(
            Box::new(Writing::Metadata {
                output,
                digest: self.keys.build_hasher(),
                length: 0,
                expected: (h.digest.finish(), h.length),
            }),
            Box::new(m),
        );
        Ok(MigratePhase::Write { output_bytes })
    }

    /// Pass 2: feed `chunk`; returns the bytes consumed (at least one
    /// step of a non-empty chunk).
    fn write(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<usize, MigrateError> {
        let Phase::Writing(writing, m) = &mut self.phase else {
            return Err(state("the stream is not in its second pass"));
        };
        let m: &Migration = m;
        // Nothing to write: no output buffer is made for it.
        if chunk.is_empty() {
            return Ok(0);
        }
        // Per call, as `CombineStream::write` does (Wasm only), with the
        // output buffer that call takes.
        let buffer = match &mut **writing {
            Writing::Sequence {
                stream,
                changed: false,
                ..
            } => stream.write_buffer(chunk),
            _ => 0,
        };
        // Apart, not as one block: a later write's buffer fits where the
        // first one's was, which was longer by the header. That call
        // reserves its working room again, beside the buffer; the 256 bytes
        // are for its error when that cannot be had.
        for room in [combine::STREAM_ROOM, buffer.saturating_add(256)] {
            combine::reserve_room(room, "migrate in chunks")
                .map_err(|e| from_combine(e).with_context(m))?;
        }
        let written = (|| match &mut **writing {
            Writing::Sequence {
                stream,
                check,
                changed,
                digest,
                length,
                ..
            } => {
                if *changed {
                    return Ok(chunk.len());
                }
                let before = out.len();
                match stream.write(chunk, out) {
                    Ok(consumed) => {
                        digest.write(&chunk[..consumed]);
                        *length += consumed as u64;
                        check.try_feed(&out[before..]).map_err(from_verify)?;
                        Ok(consumed)
                    }
                    Err(CombineError::Rejected(_)) => {
                        // Only an input that changed is rejected in pass 2.
                        *changed = true;
                        Ok(chunk.len())
                    }
                    Err(e) if e.is_sequence_changed() => {
                        *changed = true;
                        Ok(chunk.len())
                    }
                    Err(e) => Err(from_combine(e)),
                }
            }
            Writing::Metadata { digest, length, .. } => {
                digest.write(chunk);
                *length += chunk.len() as u64;
                Ok(chunk.len())
            }
        })();
        written.map_err(|e| e.with_context(m))
    }

    /// End of pass 2.
    fn finish(&mut self, out: &mut Vec<u8>) -> Result<Migration, MigrateError> {
        if !matches!(self.phase, Phase::Writing(..)) {
            return Err(state("the stream is not in its second pass"));
        }
        let Phase::Writing(writing, m) = std::mem::replace(&mut self.phase, Phase::Finished) else {
            unreachable!("checked above")
        };
        let m = *m;
        let context = m.seen();
        let finished = (|| match *writing {
            Writing::Sequence {
                mut stream,
                check,
                changed,
                digest,
                length,
                expected,
            } => {
                if changed {
                    return Ok(input_changed(m));
                }
                let before = out.len();
                let mut check = *check;
                match stream.finish(out) {
                    Ok(_) => {}
                    Err(CombineError::Rejected(_)) => return Ok(input_changed(m)),
                    Err(e) if e.is_sequence_changed() => return Ok(input_changed(m)),
                    Err(e) => return Err(from_combine(e)),
                }
                // The whole input, header lines included (T054a item 28).
                if (digest.finish(), length) != expected {
                    return Ok(input_changed(m));
                }
                check.try_feed(&out[before..]).map_err(from_verify)?;
                let report = check.try_finish().map_err(from_verify)?;
                let record = m.record.as_ref().expect("a migrated record");
                check_output(&report, &m, record, true)?;
                Ok(m)
            }
            Writing::Metadata {
                output,
                digest,
                length,
                expected,
            } => {
                if (digest.finish(), length) != expected {
                    return Ok(input_changed(m));
                }
                if out.try_grow(output.len()).is_err() {
                    return Err(MigrateError::out_of_memory(
                        "memory ran out releasing the migrated document",
                    ));
                }
                out.extend_from_slice(&output);
                Ok(m)
            }
        })();
        finished.map_err(|e| match &context {
            Some(context) => e.with_context(context),
            None => e,
        })
    }
}

/// M10.1 and M10.5: the written output verifies under the target contract
/// (every layer; for a file the checksum too, equal to the stamped one) and
/// reads back as the working record. Anything else is a migrate bug.
fn check_output(
    report: &Report,
    m: &Migration,
    record: &Value,
    file: bool,
) -> Result<(), MigrateError> {
    let bug = |what: String| bug(Bug::OutputCheck, format_args!("the written output {what}"));
    if let Some(d) = report
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error)
    {
        return Err(bug(format!("does not verify ({}: {})", d.code, d.message)));
    }
    let target = m.target.as_ref().expect("a migrated target");
    let selected = report.selection.as_ref();
    if selected.map(|s| (s.header_type.as_str(), s.release.as_str()))
        != Some((target.header_type.as_str(), target.release.as_str()))
    {
        return Err(bug("does not select the target contract".into()));
    }
    if file {
        let checksum = report.checksum.as_ref();
        if report.layer(Layer::Checksum).status != LayerStatus::Pass
            || checksum.and_then(|c| c.computed.as_deref()) != m.checksum_after.as_deref()
        {
            return Err(bug("does not carry the stamped checksum".into()));
        }
    }
    let read = report.metadata.as_ref();
    let same = match (read, record) {
        (Some(Value::Object(read)), Value::Object(record)) if file => {
            // The root checksum is the stamped one (A6).
            read.len() == record.len()
                && read
                    .iter()
                    .zip(record)
                    .all(|((rk, rv), (k, v))| rk == k && (k == "checksum" || rv == v))
        }
        (Some(read), record) => read == record,
        _ => false,
    };
    if !same {
        return Err(bug("does not read back as the working record".into()));
    }
    Ok(())
}

fn refused(mut m: Migration, diagnostics: Vec<Diagnostic>) -> Migration {
    m = super::refused(m, diagnostics);
    m.needs.clear();
    m.record = None;
    m.ledger_entry = None;
    m.checksum_after = None;
    m.output_bytes = 0;
    m.output = None;
    m
}

/// A refused file result, its diagnostics kept: no record, entry or output.
fn refused_file(mut m: Migration) -> Migration {
    debug_assert_eq!(m.status, MigrateStatus::Refused);
    m.needs.clear();
    m.record = None;
    m.ledger_entry = None;
    m.checksum_after = None;
    m.output_bytes = 0;
    m.output = None;
    m
}

/// M12: the input differed between the two passes.
fn input_changed(m: Migration) -> Migration {
    refused(
        m,
        vec![Diagnostic::new(
            Code::MigrateInputChanged,
            "the input changed between the two passes (the second read differs from the first): \
             nothing was migrated; rerun on a stable input",
        )],
    )
}

fn comment_warning(count: usize) -> Diagnostic {
    Diagnostic::new(
        Code::MigrateCommentRemoved,
        format!(
            "{count} YAML comment{} removed: the writer has no comments, and comments are not part \
             of the record (contracts/migrate.md M5.1)",
            if count == 1 { " was" } else { "s were" }
        ),
    )
}

/// Lines of a text: line breaks, plus a last line without one.
fn line_count(text: &[u8]) -> u64 {
    crate::framing::count_lines(text, false)
}

/// M5.1 `marker-escaped`: every member name and string value holding a
/// FASTA record marker, with the markers it holds (the writer escapes each).
fn marker_changes(value: &Value, at: &mut String, changes: &mut Vec<Change>) {
    let markers = |s: &str| s.bytes().filter(|b| matches!(b, b'>' | b'@')).count() as u64;
    let push = |changes: &mut Vec<Change>, pointer: &str, count: u64| {
        if count > 0 {
            let mut change = Change::new(ChangeKind::MarkerEscaped);
            change.pointer = Some(pointer.to_owned());
            change.count = Some(count);
            changes.push(change);
        }
    };
    // Depth is bounded by `yaml_depth` (the working record passed it).
    match value {
        Value::Object(members) => {
            for (key, member) in members {
                let len = at.len();
                at.push('/');
                at.push_str(&key.replace('~', "~0").replace('/', "~1"));
                let own = markers(key)
                    + match member {
                        Value::String(s) => markers(s),
                        _ => 0,
                    };
                push(changes, at, own);
                if matches!(member, Value::Object(_) | Value::Array(_)) {
                    marker_changes(member, at, changes);
                }
                at.truncate(len);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                let len = at.len();
                at.push('/');
                at.push_str(&i.to_string());
                match item {
                    Value::String(s) => push(changes, at, markers(s)),
                    Value::Object(_) | Value::Array(_) => marker_changes(item, at, changes),
                    _ => {}
                }
                at.truncate(len);
            }
        }
        _ => {}
    }
}

/// M5.1 `block-scalar-requoted`: each block scalar of the source whose
/// value is still the working record's at its pointer. Both records are
/// walked once for the pointers wanted (a lookup per block would scan
/// each object's members again).
fn block_changes(
    styles: &style::Styles,
    source: Option<&Value>,
    working: &Value,
    changes: &mut Vec<Change>,
) {
    if styles.blocks.is_empty() {
        return;
    }
    // Every pointer wanted and each of its ancestors: the walk enters only
    // those.
    let mut wanted: std::collections::HashSet<&str> = std::collections::HashSet::new();
    for (at, _) in &styles.blocks {
        wanted.insert(at.as_str());
        for (i, _) in at.match_indices('/').skip(1) {
            wanted.insert(&at[..i]);
        }
    }
    let mut before = std::collections::HashMap::new();
    if let Some(source) = source {
        values_at(source, &wanted, &mut String::new(), &mut before);
    }
    let mut after = std::collections::HashMap::new();
    values_at(working, &wanted, &mut String::new(), &mut after);
    for (at, indicator) in &styles.blocks {
        let before = before.get(at.as_str());
        if before.is_some() && before == after.get(at.as_str()) {
            let mut change = Change::new(ChangeKind::BlockScalarRequoted);
            change.pointer = Some(at.clone());
            change.indicator = Some(indicator.clone());
            changes.push(change);
        }
    }
}

/// The values of `value` at the `wanted` pointers (RFC 6901 escaped; the
/// set holds each pointer's ancestors too, and the walk enters only
/// those), by one walk. Depth is bounded by `yaml_depth` (the record
/// passed it). Ancestors are found too; the caller looks up only the
/// pointers it wants.
fn values_at<'v>(
    value: &'v Value,
    wanted: &std::collections::HashSet<&str>,
    at: &mut String,
    found: &mut std::collections::HashMap<String, &'v Value>,
) {
    if wanted.contains(at.as_str()) {
        found.insert(at.clone(), value);
    }
    let prefix = |at: &str| wanted.contains(at);
    match value {
        Value::Object(members) => {
            for (key, member) in members {
                let len = at.len();
                at.push('/');
                at.push_str(&key.replace('~', "~0").replace('/', "~1"));
                if prefix(at) {
                    values_at(member, wanted, at, found);
                }
                at.truncate(len);
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                let len = at.len();
                at.push('/');
                at.push_str(&i.to_string());
                if prefix(at) {
                    values_at(item, wanted, at, found);
                }
                at.truncate(len);
            }
        }
        _ => {}
    }
}

/// A metadata input's text, decompressed when it is gzip (it read, so it is
/// within `metadata_bytes` and valid UTF-8). A plain input is borrowed.
fn decompressed<'r>(engine: &Engine, raw: &'r [u8]) -> Result<Cow<'r, str>, MigrateError> {
    if !raw.starts_with(&crate::gzip::MAGIC) {
        return std::str::from_utf8(raw).map(Cow::Borrowed).map_err(|_| {
            bug(
                Bug::MetadataReread,
                "the metadata input read but is not UTF-8",
            )
        });
    }
    let bytes = {
        let cap = engine.limit(LimitKind::MetadataBytes).unwrap_or(u64::MAX);
        let mut decoder = crate::gzip::Decoder::try_new()
            .map_err(|e| MigrateError::out_of_memory(e.out_of_memory_message()))?;
        let mut out: Vec<u8> = Vec::new();
        let pushed = decoder.push(raw, &mut |piece: &[u8]| {
            if out.len() as u64 + piece.len() as u64 > cap || out.try_grow(piece.len()).is_err() {
                return Err(());
            }
            out.extend_from_slice(piece);
            Ok(())
        });
        if pushed.is_err() || decoder.finish().is_err() {
            return Err(bug(
                Bug::MetadataReread,
                "the metadata input read but does not decompress again",
            ));
        }
        out
    };
    String::from_utf8(bytes).map(Cow::Owned).map_err(|_| {
        bug(
            Bug::MetadataReread,
            "the metadata input read but is not UTF-8",
        )
    })
}

/// The provisional working record of a file input: its header block alone
/// (`lead` and the header `lines`), read with `Validate` and migrated with
/// its checksum taken as verified ([`super::migrate_header_record`]),
/// under the Wasm room as the whole input's record is. `None` when it does
/// not migrate. M3.1 step 2 (`no-target`, `reserved-pointer`) is decided
/// here, from the header, before the payload is read; every other answer
/// is decided again from the whole input. Memory that runs out is
/// `OutOfMemory`, which the caller holds until the input is decided.
fn provisional_record(
    engine: &Engine,
    prepared: &Prepared,
    options: &MigrateOptions,
    container: Container,
    lead: &[u8],
    lines: &[(Vec<u8>, u64)],
) -> Result<Option<Value>, MigrateError> {
    let size = lines.iter().map(|(l, _)| l.len()).sum::<usize>() + lead.len();
    let mut block = Vec::new();
    if block.try_grow_exact(size).is_err() {
        return Err(MigrateError::out_of_memory(
            "memory ran out reading the header block",
        ));
    }
    block.extend_from_slice(lead);
    for (line, _) in lines {
        block.extend_from_slice(line);
    }
    let report = engine
        .try_verify_bytes(Operation::Validate, container, &block)
        .map_err(from_verify)?;
    drop(block);
    let Some(record) = &report.metadata else {
        return Ok(None);
    };
    reserve_record_room(record)?;
    let schema = combine::room::SchemaRoom::arm();
    let result = super::migrate_header_record(engine, prepared, options, &report);
    if let Some(bytes) = schema.fault() {
        return Err(MigrateError::out_of_memory(format!(
            "memory ran out reserving room to check the header block ({bytes} bytes)"
        )));
    }
    drop(schema);
    match result {
        Ok(m) if m.status == MigrateStatus::Migrated => Ok(m.record),
        Ok(_) => Ok(None),
        Err(e)
            if matches!(
                e.usage_code(),
                Some(UsageCode::NoTarget | UsageCode::ReservedPointer)
            ) =>
        {
            Err(e)
        }
        Err(e @ MigrateError::OutOfMemory { .. }) => Err(e),
        // Decided again from the whole input's report.
        Err(_) => Ok(None),
    }
}

fn style_memory(_: style::OutOfMemory) -> MigrateError {
    MigrateError::out_of_memory("memory ran out listing the comments and block scalars")
}

fn strip_error(error: StripError) -> MigrateError {
    match error {
        StripError::Engine(e) => MigrateError::from(e),
        StripError::Framing { diagnostic, .. } => internal(format!(
            "migrate: {}: {}",
            diagnostic.code, diagnostic.message
        )),
    }
}

/// A migration in push form (M12, M13.1): the host feeds the whole input
/// twice, once to [`MigrateStream::hash`] (then [`MigrateStream::end_hash`])
/// and, when that says [`MigratePhase::Write`], once to
/// [`MigrateStream::write`] (then [`MigrateStream::finish`]). The output is
/// [`Engine::migrate_bytes`]'s for the same input, however either pass is
/// split. Pass 2 must feed the bytes pass 1 did: when it does not, `finish`
/// returns a `refused` migration with `MIGRATE.input-changed`, and the
/// output already released is wrong (discard it). The whole input is
/// compared as the raw bytes fed, header lines included and before any
/// decompression: a change to the header lines alone is
/// `MIGRATE.input-changed` (T054a item 28), and so is the same content
/// under a different compression in pass 2. A file's output is
/// provisional until `finish` succeeds; a metadata output is released
/// whole by `finish` (T054a item 27). After an error every call is
/// [`EngineError::State`]. Every call runs under the engine's panic guard.
pub struct MigrateStream {
    core: Core<'static>,
}

impl std::fmt::Debug for MigrateStream {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let phase = match self.core.phase {
            Phase::Hashing(_) => "hashing",
            Phase::Writing(..) => "writing",
            Phase::Finished => "finished",
        };
        f.debug_struct("MigrateStream")
            .field("container", &self.core.container)
            .field("phase", &phase)
            .field("output_budget", &self.core.budget)
            .finish_non_exhaustive()
    }
}

impl MigrateStream {
    /// Whether pass 1 still holds a copy of the raw input (tests).
    #[cfg(test)]
    pub(crate) fn holds_raw(&self) -> bool {
        matches!(&self.core.phase, Phase::Hashing(h) if h.raw.is_some())
    }

    /// The same stream, stopping each write once it has released `bytes`
    /// (at least 1) of output (as [`CombineStream::with_output_budget`]).
    /// It may be set at any point and applies from the next
    /// [`MigrateStream::write`]. A metadata output is released whole by
    /// [`MigrateStream::finish`] (it is held, at most `metadata_bytes`, until
    /// the second read is checked), so the budget does not apply to it.
    #[must_use]
    pub fn with_output_budget(mut self, bytes: usize) -> MigrateStream {
        self.core.budget = bytes.max(1);
        if let Phase::Writing(writing, _) = &mut self.core.phase {
            if let Writing::Sequence { stream, .. } = &mut **writing {
                stream.set_output_budget(self.core.budget);
            }
        }
        self
    }

    fn run<T>(
        &mut self,
        f: impl FnOnce(&mut Core<'static>) -> Result<T, MigrateError>,
    ) -> Result<T, MigrateError> {
        if matches!(self.core.phase, Phase::Finished) {
            return Err(state("the migrate stream is finished"));
        }
        let core = &mut self.core;
        let result = crate::engine::guard(|| f(core));
        if result.is_err() {
            self.core.phase = Phase::Finished;
        }
        result
    }

    /// Pass 1: the next bytes of the input (any size, empty too).
    pub fn hash(&mut self, chunk: &[u8]) -> Result<(), MigrateError> {
        self.run(|core| core.hash(chunk))
    }

    /// End of pass 1: the status is decided. [`MigratePhase::Write`] when
    /// the input migrates and the options are not `check_only`; otherwise
    /// [`MigratePhase::Done`] with the migration. (`no-target` and
    /// `reserved-pointer`, M3.1 step 2, are returned by [`MigrateStream::hash`]
    /// as soon as the header block has ended.)
    pub fn end_hash(&mut self) -> Result<MigratePhase, MigrateError> {
        self.run(|core| core.end_hash())
    }

    /// Pass 2: feed `chunk` until all of it is consumed or this call has
    /// released its output budget; the output is appended to `out` (the
    /// header first). Returns the bytes of `chunk` consumed: the caller
    /// feeds the rest again.
    pub fn write(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<usize, MigrateError> {
        self.run(|core| core.write(chunk, out))
    }

    /// End of pass 2: the rest of the output is appended to `out`, and the
    /// migration returned (`refused` with `MIGRATE.input-changed` when the
    /// second pass differs from the first).
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<Migration, MigrateError> {
        self.run(|core| core.finish(out))
    }
}

/// A [`Engine::migrate_path`] result. For `migrated` (not `check_only`)
/// the output is written to a temporary file beside the target and not yet
/// renamed: [`PathMigration::commit`] puts it in place; dropping the value
/// deletes it. On Windows the input stays open until then (commit checks
/// that the output has not become it), so nothing can be renamed over it.
#[derive(Debug)]
#[non_exhaustive]
#[must_use = "a migrated output is in place only after commit"]
pub struct PathMigration {
    /// The result (M9).
    pub migration: Migration,
    pending: Option<Pending>,
}

/// A written output not yet renamed, with what `commit` checks again.
#[derive(Debug)]
struct Pending {
    output: super::AtomicOutput,
    target: std::path::PathBuf,
    /// The identity of the input as opened. On Windows it holds the input
    /// open, which keeps the index valid.
    input: Option<fsafe::Identity>,
    /// The input as named, for the test hook.
    #[cfg(test)]
    named: std::path::PathBuf,
}

impl PathMigration {
    /// Rename the output into place (M10.6) and return the migration. On a
    /// result that is not `migrated` (or a `check_only` run) there is no
    /// output, and this only returns the migration. The output target is
    /// checked again first: when it has become the input (a symbolic link
    /// swapped in, say), the result is `same-file` and nothing is renamed.
    /// Runs under the engine's panic guard.
    pub fn commit(self) -> Result<Migration, MigrateError> {
        let PathMigration { migration, pending } = self;
        if let Some(pending) = pending {
            #[cfg(test)]
            tests_hook::at(
                tests_hook::Moment::BeforeCommit,
                &pending.named,
                Some(&pending.target),
            );
            crate::engine::guard(|| target_is_not_input(&pending.target, pending.input.as_ref()))
                .map_err(|e| e.with_context(&migration))?;
            pending
                .output
                .commit()
                .map_err(|e| e.with_context(&migration))?;
        }
        Ok(migration)
    }
}

/// M13.1: the output target, as it is now, is not the input that was read.
fn target_is_not_input(
    target: &std::path::Path,
    input: Option<&fsafe::Identity>,
) -> Result<(), MigrateError> {
    if input.is_some() && fsafe::path_identity(target).as_ref() == input {
        return Err(MigrateError::usage(
            UsageCode::SameFile,
            None,
            format!(
                "the output {} has become the input since the paths were checked: nothing was \
                 written; migrate never replaces its input",
                target.display()
            ),
        ));
    }
    Ok(())
}

/// Read `file` to its end in 64 KiB reads.
fn read_all(
    file: &mut std::fs::File,
    path: &std::path::Path,
    mut each: impl FnMut(&[u8]) -> Result<(), MigrateError>,
) -> Result<(), MigrateError> {
    let mut buffer = vec![0u8; PIECE];
    loop {
        let n = match file.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(MigrateError::engine(EngineError::io_at(path, &e))),
        };
        each(&buffer[..n])?;
    }
}

/// The error when the input cannot be read a second time: an input that has
/// no position to return to is the caller's to spool first; any other failure
/// is the file system's.
fn not_rewound(input: &std::path::Path, e: &std::io::Error) -> MigrateError {
    if e.kind() == std::io::ErrorKind::NotSeekable {
        return MigrateError::bad_options(format!(
            "input {} is not seekable ({e}): migrate reads it twice; copy it to another \
             file system first, or use migrate_stream",
            input.display()
        ));
    }
    MigrateError::engine(EngineError::io_at(input, e))
}

impl Engine {
    /// Migrate an input held in memory (contracts/migrate.md M2, M3). A
    /// file input may be plain, gzip or BGZF; the output is plain. Both
    /// passes run over the buffer; `check_only` runs pass 1 only. For
    /// `migrated` without `check_only`, `output` holds the migrated bytes.
    /// Usage errors, out of memory (never an abort, M12) and internal
    /// errors are `Err`. Runs under the engine's panic guard.
    pub fn migrate_bytes(
        &self,
        container: Container,
        input: &[u8],
        options: &MigrateOptions,
    ) -> Result<Migration, MigrateError> {
        self.migrate_bytes_in_steps(container, input, options, &mut every_step)
    }

    /// [`Engine::migrate_bytes`], telling `step` each step of
    /// [`prepare`](super::prepare).
    pub(crate) fn migrate_bytes_in_steps(
        &self,
        container: Container,
        input: &[u8],
        options: &MigrateOptions,
        step: CallSteps<'_>,
    ) -> Result<Migration, MigrateError> {
        crate::engine::guard(|| {
            let mut core = Core::new(self, container, Cow::Borrowed(options), step)?;
            core.hash(input)?;
            match core.end_hash()? {
                MigratePhase::Done(m) => Ok(*m),
                MigratePhase::Write { output_bytes: size } => {
                    // One spare byte: a binding that hands the output on
                    // with a trailing NUL (the C ABI) does not copy it.
                    let mut output = Vec::new();
                    if output
                        .try_grow_exact(
                            usize::try_from(size)
                                .unwrap_or(usize::MAX)
                                .saturating_add(1),
                        )
                        .is_err()
                    {
                        return Err(MigrateError::out_of_memory(format!(
                            "memory ran out holding the migrated output in memory ({size} bytes); \
                             use a host with more memory, or migrate file to file"
                        )));
                    }
                    let mut piece = Vec::new();
                    let mut rest = input;
                    while !rest.is_empty() {
                        let consumed = core.write(rest, &mut piece)?;
                        extend(&mut output, &mut piece)?;
                        rest = &rest[consumed.min(rest.len())..];
                    }
                    let mut m = core.finish(&mut piece)?;
                    extend(&mut output, &mut piece)?;
                    if m.status == MigrateStatus::Migrated {
                        m.output = Some(output);
                    }
                    Ok(m)
                }
            }
        })
    }

    /// Migrate a file (M13.1): `check_paths` first, then two passes over
    /// `paths.input` in bounded memory; unless `check_only`, a `migrated`
    /// output is written to a temporary file beside `paths.output`, which
    /// [`PathMigration::commit`] renames into place. `paths.output` is
    /// `None` exactly with `check_only` (else `bad-options`). The input is
    /// never written. Runs under the engine's panic guard.
    pub fn migrate_path(
        &self,
        container: Container,
        paths: &MigratePaths,
        options: &MigrateOptions,
    ) -> Result<PathMigration, MigrateError> {
        crate::engine::guard(|| {
            match (&paths.output, options.check_only) {
                (Some(_), true) => {
                    return Err(MigrateError::usage(
                        UsageCode::BadOptions,
                        None,
                        "check_only writes no output: give no output path with it",
                    ));
                }
                (None, false) => {
                    return Err(MigrateError::usage(
                        UsageCode::BadOptions,
                        None,
                        "an output path is needed unless check_only is set (standard output goes \
                         through migrate_stream)",
                    ));
                }
                _ => {}
            }
            let seen = fsafe::check_paths_identity(paths)?;
            #[cfg(test)]
            tests_hook::at(
                tests_hook::Moment::AfterCheck,
                &paths.input,
                paths.output.as_deref(),
            );
            let input = paths.input.as_path();
            // One handle serves both passes (rewound for pass 2): the
            // second read is of the file the first read.
            let kind = |m: &std::fs::Metadata| match m.is_file() {
                true => Ok(()),
                false if m.is_dir() => Err(MigrateError::bad_options(format!(
                    "input {} is a directory",
                    input.display()
                ))),
                false => Err(MigrateError::bad_options(format!(
                    "input {} is not a regular file: migrate reads it twice; spool standard input \
                     or a pipe to a file first, or use migrate_stream",
                    input.display()
                ))),
            };
            let unreadable = |e| MigrateError::engine(EngineError::io_at(input, &e));
            // Before it is opened: a FIFO nobody writes to would hold the
            // open for ever, and Windows cannot open a directory.
            kind(&std::fs::metadata(input).map_err(unreadable)?)?;
            let mut file = std::fs::File::open(input).map_err(unreadable)?;
            kind(&file.metadata().map_err(unreadable)?)?;
            let opened = fsafe::opened_identity(&file);
            if seen.is_some() && opened != seen {
                return Err(MigrateError::usage(
                    UsageCode::SameFile,
                    None,
                    format!(
                        "the input {} changed identity between the path check and its opening",
                        input.display()
                    ),
                ));
            }
            let mut core = Core::new(self, container, Cow::Borrowed(options), &mut every_step)?;
            read_all(&mut file, input, |chunk| core.hash(chunk))?;
            #[cfg(test)]
            tests_hook::at(
                tests_hook::Moment::BetweenPasses,
                &paths.input,
                paths.output.as_deref(),
            );
            let phase = core.end_hash()?;
            let MigratePhase::Write { .. } = phase else {
                let MigratePhase::Done(m) = phase else {
                    unreachable!("two phases")
                };
                return Ok(PathMigration {
                    migration: *m,
                    pending: None,
                });
            };
            // The input path now names another file (replaced by a rename):
            // the input changed (M12), whatever the handle still reads.
            if opened.is_some() && fsafe::path_identity(input) != opened {
                let Phase::Writing(_, decided) =
                    std::mem::replace(&mut core.phase, Phase::Finished)
                else {
                    unreachable!("end_hash said Write")
                };
                return Ok(PathMigration {
                    migration: input_changed(*decided),
                    pending: None,
                });
            }
            let target = paths.output.as_deref().expect("checked above");
            if let Err(e) = target_is_not_input(target, opened.as_ref()) {
                let Phase::Writing(_, decided) = &core.phase else {
                    unreachable!("end_hash said Write")
                };
                return Err(e.with_context(decided));
            }
            let mut output = super::AtomicOutput::create(target)?;
            let mut piece = Vec::new();
            std::io::Seek::rewind(&mut file).map_err(|e| not_rewound(input, &e))?;
            read_all(&mut file, input, |chunk| {
                let mut rest = chunk;
                while !rest.is_empty() {
                    let consumed = core.write(rest, &mut piece)?;
                    output.write_all(&piece)?;
                    piece.clear();
                    rest = &rest[consumed.min(rest.len())..];
                }
                Ok(())
            })?;
            let mut migration = core.finish(&mut piece)?;
            output.write_all(&piece)?;
            if migration.status == MigrateStatus::Migrated
                && opened.is_some()
                && fsafe::path_identity(input) != opened
            {
                migration = input_changed(migration);
            }
            let pending = (migration.status == MigrateStatus::Migrated).then(|| Pending {
                output,
                target: target.to_path_buf(),
                input: opened,
                #[cfg(test)]
                named: input.to_path_buf(),
            });
            Ok(PathMigration { migration, pending })
        })
    }

    /// A migration in push form ([`MigrateStream`], M12): M3.1 step 1 (the
    /// options alone) is decided here. Runs under the engine's panic guard.
    pub fn migrate_stream(
        &self,
        container: Container,
        options: MigrateOptions,
    ) -> Result<MigrateStream, MigrateError> {
        self.migrate_stream_in_steps(container, options, &mut every_step)
    }

    /// [`Engine::migrate_stream`], telling `step` each step of
    /// [`prepare`](super::prepare).
    pub(crate) fn migrate_stream_in_steps(
        &self,
        container: Container,
        options: MigrateOptions,
        step: CallSteps<'_>,
    ) -> Result<MigrateStream, MigrateError> {
        crate::engine::guard(|| {
            Ok(MigrateStream {
                core: Core::new(self, container, Cow::Owned(options), step)?,
            })
        })
    }
}

/// Append `piece` to `output` (presized; grown fallibly past that), then
/// clear it.
fn extend(output: &mut Vec<u8>, piece: &mut Vec<u8>) -> Result<(), MigrateError> {
    if output.try_grow(piece.len()).is_err() {
        return Err(MigrateError::out_of_memory(
            "memory ran out holding the migrated output in memory",
        ));
    }
    output.extend_from_slice(piece);
    piece.clear();
    Ok(())
}

/// Test hooks of the path variant.
#[cfg(test)]
pub(crate) mod tests_hook {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};

    /// When it happens (specs/021 contracts/host-file-safety.md FS-7).
    #[derive(Clone, Copy, PartialEq, Eq)]
    pub(crate) enum Moment {
        /// After the path check, before the input is opened.
        AfterCheck,
        /// After pass 1.
        BetweenPasses,
        /// In `commit`, before the output is checked again.
        BeforeCommit,
    }

    /// What happens.
    pub(crate) enum Change {
        /// The input's bytes are rewritten in place.
        Rewrite(Vec<u8>),
        /// The input is replaced by a new file, renamed over it.
        Replace(Vec<u8>),
        /// The output target becomes a symbolic link to the input.
        LinkOutputToInput,
    }

    /// A symbolic link at `at` to the file `to`. `false` only on Windows,
    /// for a user without the privilege to make one.
    #[must_use]
    pub(crate) fn symlink(to: &Path, at: &Path) -> bool {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, at).unwrap();
        #[cfg(windows)]
        if let Err(e) = std::os::windows::fs::symlink_file(to, at) {
            // ERROR_PRIVILEGE_NOT_HELD
            assert_eq!(e.raw_os_error(), Some(1314), "{e}");
            // CI's user has it: nothing may pass there unchecked.
            assert!(std::env::var_os("CI").is_none(), "{e}");
            return false;
        }
        #[cfg(any(unix, windows))]
        return true;
        #[cfg(not(any(unix, windows)))]
        panic!("no link from {at:?} to {to:?} on this host");
    }

    thread_local! {
        static NEXT: RefCell<Option<(Moment, PathBuf, Change)>> = const { RefCell::new(None) };
    }

    /// Replace `path`'s bytes with `bytes` between the two passes of the
    /// next `migrate_path` of `path` on this thread.
    pub(crate) fn change_between_passes(path: &Path, bytes: Vec<u8>) {
        set(Moment::BetweenPasses, path, Change::Rewrite(bytes));
    }

    /// Do `what` at `moment` of the next `migrate_path` of `input` on this
    /// thread (and of its commit). One change at a time: setting another
    /// before the first has happened is a mistake in the test.
    pub(crate) fn set(moment: Moment, input: &Path, what: Change) {
        NEXT.with(|n| {
            let mut next = n.borrow_mut();
            if let Some((_, input, _)) = next.as_ref() {
                panic!("the change set for {input:?} has not happened");
            }
            *next = Some((moment, input.to_path_buf(), what));
        });
    }

    /// Whether what was set has been done.
    pub(crate) fn done() -> bool {
        NEXT.with(|n| n.borrow().is_none())
    }

    pub(super) fn at(moment: Moment, input: &Path, output: Option<&Path>) {
        let next = NEXT.with(|n| {
            n.borrow_mut()
                .take_if(|(when, of, _)| *when == moment && of == input)
        });
        let Some((_, input, what)) = next else {
            return;
        };
        match what {
            Change::Rewrite(bytes) => std::fs::write(&input, bytes).unwrap(),
            Change::Replace(bytes) => {
                let new = input.with_extension("replacement");
                std::fs::write(&new, bytes).unwrap();
                std::fs::rename(&new, &input).unwrap();
            }
            Change::LinkOutputToInput => {
                if let Some(output) = output {
                    let _ = std::fs::remove_file(output);
                    assert!(symlink(&input, output));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Error, ErrorKind};

    #[test]
    fn only_an_input_without_a_position_is_the_callers_to_spool() {
        let input = std::path::Path::new("in.fa");
        assert!(matches!(
            not_rewound(input, &Error::from(ErrorKind::NotSeekable)),
            MigrateError::Usage {
                code: UsageCode::BadOptions,
                ..
            }
        ));
        assert!(matches!(
            not_rewound(input, &Error::other("disk")),
            MigrateError::Engine { .. }
        ));
    }
}
