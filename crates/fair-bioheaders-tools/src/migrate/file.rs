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
//! the length of the stripped stream must equal pass 1's, else the input
//! changed (`MIGRATE.input-changed`). Every byte written is fed to a second
//! `Verify` stream: the output must verify under the target contract
//! (M10.1), or the call is an internal error.
//!
//! A metadata input is held whole (at most `metadata_bytes`), read with
//! `Validate` and written by the YAML or JSON writer (A7); pass 2 only
//! checks that the input did not change, and the document is released by
//! `finish`.

use super::style;
use super::{
    Change, ChangeKind, Compression, Ledger, MigrateError, MigrateOptions, MigratePaths,
    MigrateStatus, Migration, Prepared, UsageCode, check_paths, paths, pointer,
};
use crate::combine::{self, CombineError, CombineStream, FirstPass, Restamp};
use crate::diagnostics::Code;
use crate::engine::{Container, Engine, EngineError, LimitKind, Operation, Progress, VerifyError};
use crate::framing::Kind;
use crate::report::{Diagnostic, Layer, LayerStatus, Report, Severity};
use crate::strip::{StripError, StripPump};
use crate::value::Value;
use std::borrow::Cow;
use std::hash::{BuildHasher, Hasher};
use std::io::{Read, Write};

/// The size of the pieces pass 1 is fed in: what the held buffer can hold
/// beyond the header block at most.
const PIECE: usize = crate::engine::FEED_CHUNK;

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

fn from_combine(error: CombineError) -> MigrateError {
    match error {
        CombineError::OutOfMemory(message) => MigrateError::OutOfMemory(message),
        CombineError::Engine(e) => MigrateError::from(e),
        CombineError::Rejected(d) => internal(format!(
            "migrate: the written output was rejected ({}: {}); this is a migrate bug",
            d.code, d.message
        )),
    }
}

fn from_verify(error: VerifyError) -> MigrateError {
    match error {
        VerifyError::OutOfMemory(message) => MigrateError::OutOfMemory(message),
        VerifyError::Engine(e) => MigrateError::from(e),
    }
}

fn internal(message: String) -> MigrateError {
    MigrateError::Engine(EngineError::Internal { message })
}

fn state(message: &str) -> MigrateError {
    MigrateError::Engine(EngineError::State {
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
    restamp: Option<Restamp>,
    /// No new header will be needed (the provisional record does not
    /// migrate, or the new side failed): bytes are dropped.
    off: bool,
    error: Option<CombineError>,
    out_of_memory: bool,
}

impl Write for Held {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.off || self.error.is_some() {
            return Ok(data.len());
        }
        if let Some(restamp) = &mut self.restamp {
            if let Err(e) = restamp.push(data) {
                self.error = Some(e);
            }
            return Ok(data.len());
        }
        if self.buffer.try_reserve(data.len()).is_err() {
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
    /// The first bytes of the input (compression).
    head: Vec<u8>,
    /// A metadata input (or one not yet sniffed): its bytes; `None` once
    /// it is known to be a sequence file.
    raw: Option<Vec<u8>>,
    /// The keyed digest and length of the raw input (a metadata input's
    /// pass 2 compares them).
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
    phase: Phase,
}

/// What [`MigrateStream::end_hash`] decided.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum MigratePhase {
    /// `migrated` and not `check_only`: feed the input again to
    /// [`MigrateStream::write`], then call [`MigrateStream::finish`].
    Write,
    /// Every other result: the migration (no pass 2).
    Done(Box<Migration>),
}

impl<'o> Core<'o> {
    fn new(
        engine: &Engine,
        container: Container,
        options: Cow<'o, MigrateOptions>,
    ) -> Result<Core<'o>, MigrateError> {
        // M3.1 step 1: the options alone, before the input is opened.
        let prepared = super::prepare(engine, &options)?;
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
        let pump = if metadata {
            None
        } else {
            Some(
                StripPump::new(engine, container, Held::default())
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
            provisional_done: false,
            provisional: None,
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
            phase: Phase::Hashing(Box::new(hashing)),
        })
    }

    /// Pass 1: the next bytes (any size).
    fn hash(&mut self, chunk: &[u8]) -> Result<(), MigrateError> {
        if !matches!(self.phase, Phase::Hashing(_)) {
            return Err(state("the first pass is over"));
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
                } else if raw.try_reserve(piece.len()).is_err() {
                    return Err(MigrateError::OutOfMemory(
                        "memory ran out holding the metadata input".into(),
                    ));
                } else {
                    raw.extend_from_slice(piece);
                }
            }
            if let (Some(verifier), false) = (&mut h.verifier, h.verifier_done) {
                // A Verify stream is Complete only once it has failed.
                if verifier.try_feed(piece).map_err(from_verify)? == Progress::Complete {
                    h.verifier_done = true;
                }
            }
            self.push_pump(Some(piece))?;
        }
        Ok(())
    }

    /// Feed the strip pipeline of the new side (`None`: the end).
    fn push_pump(&mut self, piece: Option<&[u8]>) -> Result<(), MigrateError> {
        let Phase::Hashing(h) = &mut self.phase else {
            return Ok(());
        };
        let Some(pump) = &mut h.pump else {
            return Ok(());
        };
        if let Err(e) = pump.push_input(piece) {
            let out_of_memory = pump.out_of_memory() || pump.writer_mut().out_of_memory;
            h.pump = None;
            if out_of_memory {
                return Err(MigrateError::OutOfMemory(
                    "memory ran out holding the header block and the lines among it".into(),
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
            return Ok(());
        }
        // M12: body bytes among the header lines count with them against
        // `header_bytes`.
        let summary = pump.summary();
        let before_end = pump.ended_at().unwrap_or(summary.payload_bytes);
        let cap = self
            .engine
            .limit(LimitKind::HeaderBytes)
            .unwrap_or(u64::MAX);
        if h.limit.is_none() && summary.header_bytes.saturating_add(before_end) > cap {
            h.limit = Some(
                Diagnostic::new(
                    Code::LimitHeaderBytes,
                    format!(
                        "the header lines and the comment or blank lines among them exceed {cap} bytes \
                         (migrate holds the lines among the header lines until the header block ends; \
                         raise the header_bytes limit to migrate this file)"
                    ),
                )
                .at_line(1),
            );
            pump.writer_mut().off = true;
            pump.writer_mut().buffer = Vec::new();
            h.provisional_done = true;
        }
        // The block ends at the first record, or with the input (a file
        // that is only a header).
        if (pump.ended_at().is_some() || piece.is_none()) && !h.provisional_done {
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
        let lines = pump.header_lines();
        let size = lines.iter().map(|(l, _)| l.len()).sum::<usize>() + lead_len;
        let mut block = Vec::new();
        if block.try_reserve_exact(size).is_err() {
            return Err(MigrateError::OutOfMemory(
                "memory ran out reading the header block".into(),
            ));
        }
        block.extend_from_slice(&held[..lead_len]);
        for (line, _) in lines {
            block.extend_from_slice(line);
        }
        let report = self
            .engine
            .try_verify_bytes(Operation::Validate, container, &block)
            .map_err(from_verify)?;
        drop(block);
        let provisional = match &report.metadata {
            Some(record) => {
                reserve_record_room(record)?;
                super::migrate_header_record(&self.engine, &self.prepared, &self.options, &report)
                    .ok()
                    .filter(|m| m.status == MigrateStatus::Migrated)
                    .and_then(|m| m.record)
            }
            None => None,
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
        let decided = (|| {
            let verifier = h.verifier.take().expect("pass 1 reads the source");
            let report = verifier.try_finish().map_err(from_verify)?;
            if report.container.kind().is_none() {
                self.end_metadata(&mut h, report, compression)
            } else {
                self.end_sequence(&mut h, report, compression)
            }
        })();
        if let Some(bytes) = schema.fault() {
            return Err(MigrateError::OutOfMemory(format!(
                "memory ran out reserving room to check the record ({bytes} bytes); use a host \
                 with more memory"
            )));
        }
        decided.map_err(|e| e.with_compression(Some(compression)))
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
        let mut m = super::migrate_record(&self.engine, &self.prepared, &self.options, &report)?;
        m.compression = Some(compression);
        if m.status != MigrateStatus::Migrated {
            return Ok(MigratePhase::Done(Box::new(m)));
        }
        let Some(container) = m.container.filter(|c| c.kind().is_some()) else {
            return Err(internal(
                "migrate: a file input migrated without a sequence container".into(),
            ));
        };
        let kind = container.kind().expect("a sequence container");
        if let Some(limit) = h.limit.take() {
            return Ok(MigratePhase::Done(Box::new(refused(m, vec![limit]))));
        }
        let Some(mut pump) = h.pump.take() else {
            return Err(internal(
                "migrate: the source verified but its strip pipeline failed".into(),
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
            return Err(internal(
                "migrate: the source migrates but its header block alone did not".into(),
            ));
        };
        if m.record.as_ref() != Some(provisional) {
            return Err(internal(
                "migrate: the working record differs between the header block and the whole input"
                    .into(),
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
        self.file_changes(&mut m, kind, pump.header_lines(), source_record, &first);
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
        self.phase = Phase::Writing(
            Box::new(Writing::Sequence {
                stream: Box::new(stream),
                check: Box::new(check),
                changed: false,
            }),
            Box::new(m),
        );
        Ok(MigratePhase::Write)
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
        let mut ledger: Ledger = self.prepared.ledger.clone();
        ledger
            .insert(entry.clone())
            .map_err(|e| e.with_context(m))?;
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
    ) {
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
            let styles = style::scan(&texts.join("\n"));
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
        for w in first.warnings() {
            let known = m
                .warnings
                .iter()
                .any(|k| k.code == w.code && k.location.json_pointer == w.location.json_pointer);
            if !known {
                m.warnings.push(w.clone());
            }
        }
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
            return Err(internal(
                "migrate: a metadata input over the metadata_bytes limit read".into(),
            ));
        };
        let text = decompressed(&self.engine, &raw)?;
        let record = m.record.as_ref().expect("a migrated record");
        let json = report.container == Container::MetadataJson;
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
            let styles = style::scan(body);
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
        self.phase = Phase::Writing(
            Box::new(Writing::Metadata {
                output,
                digest: self.keys.build_hasher(),
                length: 0,
                expected: (h.digest.finish(), h.length),
            }),
            Box::new(m),
        );
        Ok(MigratePhase::Write)
    }

    /// Pass 2: feed `chunk`; returns the bytes consumed (at least one
    /// step of a non-empty chunk).
    fn write(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<usize, MigrateError> {
        let Phase::Writing(writing, _) = &mut self.phase else {
            return Err(state("the stream is not in its second pass"));
        };
        match &mut **writing {
            Writing::Sequence {
                stream,
                check,
                changed,
            } => {
                if *changed {
                    return Ok(chunk.len());
                }
                let before = out.len();
                match stream.write(chunk, out) {
                    Ok(consumed) => {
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
        }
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
        match *writing {
            Writing::Sequence {
                mut stream,
                check,
                changed,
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
                if out.try_reserve(output.len()).is_err() {
                    return Err(MigrateError::OutOfMemory(
                        "memory ran out releasing the migrated document".into(),
                    ));
                }
                out.extend_from_slice(&output);
                Ok(m)
            }
        }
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
    let bug = |what: String| {
        internal(format!(
            "migrate: the written output {what}; this is a migrate bug, nothing was written"
        ))
    };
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
/// value is still the working record's at its pointer.
fn block_changes(
    styles: &style::Styles,
    source: Option<&Value>,
    working: &Value,
    changes: &mut Vec<Change>,
) {
    for (at, indicator) in &styles.blocks {
        let Some(path) = super::Pointer::parse(at) else {
            continue;
        };
        let before = source.and_then(|s| pointer::get(s, &path));
        let after = pointer::get(working, &path);
        if before.is_some() && before == after {
            let mut change = Change::new(ChangeKind::BlockScalarRequoted);
            change.pointer = Some(at.clone());
            change.indicator = Some(indicator.clone());
            changes.push(change);
        }
    }
}

/// A metadata input's text, decompressed when it is gzip (it read, so it is
/// within `metadata_bytes` and valid UTF-8).
fn decompressed(engine: &Engine, raw: &[u8]) -> Result<String, MigrateError> {
    let bytes = if raw.starts_with(&crate::gzip::MAGIC) {
        let cap = engine.limit(LimitKind::MetadataBytes).unwrap_or(u64::MAX);
        let mut decoder = crate::gzip::Decoder::try_new()
            .map_err(|e| MigrateError::OutOfMemory(e.out_of_memory_message()))?;
        let mut out: Vec<u8> = Vec::new();
        let pushed = decoder.push(raw, &mut |piece: &[u8]| {
            if out.len() as u64 + piece.len() as u64 > cap || out.try_reserve(piece.len()).is_err()
            {
                return Err(());
            }
            out.extend_from_slice(piece);
            Ok(())
        });
        if pushed.is_err() || decoder.finish().is_err() {
            return Err(internal(
                "migrate: the metadata input read but does not decompress again".into(),
            ));
        }
        out
    } else {
        raw.to_vec()
    };
    String::from_utf8(bytes)
        .map_err(|_| internal("migrate: the metadata input read but is not UTF-8".into()))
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
/// output already released is wrong (discard it). After an error every
/// call is [`EngineError::State`]. Every call runs under the engine's panic
/// guard.
pub struct MigrateStream {
    core: Core<'static>,
}

impl MigrateStream {
    /// The same stream, stopping each write once it has released `bytes`
    /// (at least 1) of output (as [`CombineStream::with_output_budget`]).
    pub fn with_output_budget(mut self, bytes: usize) -> MigrateStream {
        self.core.budget = bytes.max(1);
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
    /// [`MigratePhase::Done`] with the migration.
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
/// deletes it.
#[derive(Debug)]
#[non_exhaustive]
#[must_use = "a migrated output is in place only after commit"]
pub struct PathMigration {
    /// The result (M9).
    pub migration: Migration,
    pending: Option<super::AtomicOutput>,
}

impl PathMigration {
    /// Rename the output into place (M10.6) and return the migration. On a
    /// result that is not `migrated` (or a `check_only` run) there is no
    /// output, and this only returns the migration. Runs under the engine's
    /// panic guard.
    pub fn commit(self) -> Result<Migration, MigrateError> {
        let PathMigration { migration, pending } = self;
        if let Some(output) = pending {
            output.commit()?;
        }
        Ok(migration)
    }
}

/// Read `file` to its end in 64 KiB reads.
fn read_all(
    mut file: std::fs::File,
    path: &std::path::Path,
    mut each: impl FnMut(&[u8]) -> Result<(), MigrateError>,
) -> Result<(), MigrateError> {
    let mut buffer = vec![0u8; PIECE];
    loop {
        let n = match file.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(MigrateError::Engine(EngineError::io_at(path, &e))),
        };
        each(&buffer[..n])?;
    }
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
        crate::engine::guard(|| {
            let mut core = Core::new(self, container, Cow::Borrowed(options))?;
            core.hash(input)?;
            match core.end_hash()? {
                MigratePhase::Done(m) => Ok(*m),
                MigratePhase::Write => {
                    let size = match &core.phase {
                        Phase::Writing(_, m) => m.output_bytes,
                        _ => 0,
                    };
                    let mut output = Vec::new();
                    if output
                        .try_reserve_exact(usize::try_from(size).unwrap_or(usize::MAX))
                        .is_err()
                    {
                        return Err(MigrateError::OutOfMemory(format!(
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
            check_paths(paths)?;
            let input = paths.input.as_path();
            let seen = paths::path_identity(input);
            let open = || -> Result<std::fs::File, MigrateError> {
                let file = std::fs::File::open(input)
                    .map_err(|e| MigrateError::Engine(EngineError::io_at(input, &e)))?;
                if file.metadata().is_ok_and(|m| m.is_dir()) {
                    return Err(MigrateError::Engine(EngineError::InvalidArgument {
                        message: format!("input {} is a directory", input.display()),
                    }));
                }
                if seen.is_some() && paths::opened_identity(&file) != seen {
                    return Err(MigrateError::usage(
                        UsageCode::SameFile,
                        None,
                        format!(
                            "the input {} changed identity between the path check and its opening",
                            input.display()
                        ),
                    ));
                }
                Ok(file)
            };
            let mut core = Core::new(self, container, Cow::Borrowed(options))?;
            read_all(open()?, input, |chunk| core.hash(chunk))?;
            #[cfg(test)]
            tests_hook::between_passes(input);
            if let MigratePhase::Done(m) = core.end_hash()? {
                return Ok(PathMigration {
                    migration: *m,
                    pending: None,
                });
            }
            let target = paths.output.as_deref().expect("checked above");
            let mut output = super::AtomicOutput::create(target)?;
            let mut piece = Vec::new();
            read_all(open()?, input, |chunk| {
                let mut rest = chunk;
                while !rest.is_empty() {
                    let consumed = core.write(rest, &mut piece)?;
                    output.write_all(&piece)?;
                    piece.clear();
                    rest = &rest[consumed.min(rest.len())..];
                }
                Ok(())
            })?;
            let migration = core.finish(&mut piece)?;
            output.write_all(&piece)?;
            let pending = (migration.status == MigrateStatus::Migrated).then_some(output);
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
        crate::engine::guard(|| {
            Ok(MigrateStream {
                core: Core::new(self, container, Cow::Owned(options))?,
            })
        })
    }
}

/// Append `piece` to `output` (presized; grown fallibly past that), then
/// clear it.
fn extend(output: &mut Vec<u8>, piece: &mut Vec<u8>) -> Result<(), MigrateError> {
    if output.try_reserve(piece.len()).is_err() {
        return Err(MigrateError::OutOfMemory(
            "memory ran out holding the migrated output in memory".into(),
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

    thread_local! {
        static BETWEEN: RefCell<Option<(PathBuf, Vec<u8>)>> = const { RefCell::new(None) };
    }

    /// Replace `path`'s bytes with `bytes` between the two passes of the
    /// next `migrate_path` of `path` on this thread.
    pub(crate) fn change_between_passes(path: &Path, bytes: Vec<u8>) {
        BETWEEN.with(|b| *b.borrow_mut() = Some((path.to_path_buf(), bytes)));
    }

    pub(super) fn between_passes(path: &Path) {
        BETWEEN.with(|b| {
            if let Some((target, bytes)) = b.borrow_mut().take() {
                if target == path {
                    std::fs::write(path, bytes).unwrap();
                }
            }
        });
    }
}
