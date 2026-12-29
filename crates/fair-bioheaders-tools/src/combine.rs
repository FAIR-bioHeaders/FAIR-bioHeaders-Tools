// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Combine and checksum stamp/restamp (Tools#214, W2 writer slice).
//!
//! A port of the reference `bioheaders combine` (Tools-Python
//! `bioheaders/cli.py` `_combine_from`, `combined_header`, `split_lead`):
//!
//! 1. read the metadata (YAML, JSON, or the header of a FASTA/GFA/GFF3 file,
//!    gzip/BGZF allowed) with the engine's own reader;
//! 2. require a header family the container carries (R17);
//! 3. strip the sequence's existing header block ([`crate::strip`], framing
//!    only, input decompressed);
//! 4. for GFF3, split off the `##gff-version` line, which stays first (G1);
//! 5. stamp: write the header with the placeholder checksum `A…A=`, compute
//!    SHA-512/256 over `lead + header + body` exactly as `verify` does (the
//!    one root checksum line excluded), and write the header again with that
//!    checksum;
//! 6. validate the stamped record (selection, schema, family), as the
//!    reference's `fhr_validate` does, by reading the written header back;
//! 7. output `lead + header + body`.
//!
//! Restamping is the same operation with the file's own header as the
//! metadata ([`Engine::restamp_bytes`]).
//!
//! The header bytes are [`crate::serialize::header`]'s: the reference's
//! PyYAML dump, byte for byte. Output is plain bytes. Like strip, compressed
//! sequence input is decompressed and the reference's BGZF re-encoding of
//! `.gz`/`.bgz` output paths is an application-layer step (`write_to`), not
//! done here. Default output names, `-` for standard streams and the
//! required-value warnings stay in the host CLI, as for `verify`.

mod estimate;
mod passes;
pub(crate) mod room;
mod stream;
#[cfg(test)]
mod tests;

pub(crate) use estimate::*;
pub(crate) use passes::*;
pub use stream::*;

use crate::Container;
use crate::diagnostics::Code;
use crate::engine::{Engine, EngineError, LimitKind, Operation};
use crate::framing::{Kind, is_gff3_version_line};
use crate::fsafe::{Destination, Opened, descriptor_path, same_file};
use crate::gzip::DecoderMemory;
use crate::report::{Diagnostic, Layer, Report, Severity};
use crate::room_mark::TryGrow;
use crate::serialize::{self, SerializeError};
use crate::strip::{ReservingStripError, StripError, StripPump};
use crate::strip::{grow_beside, small_room_beside};
use crate::value::Value;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;

/// The placeholder the reference stamps before hashing (`"A" * 43 + "="`).
const PLACEHOLDER: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

/// A combined file, in memory.
#[derive(Clone, Debug)]
pub struct Combined {
    /// The output: GFF3 version line (GFF3 only), header block, payload.
    pub output: Vec<u8>,
    /// The checksum stamped into the header.
    pub checksum: String,
    /// The header type of the stamped record (`FHR`, `FHP`, `FHGFF3`, `FHT`).
    pub header_type: String,
    /// Advisory diagnostics from validating the stamped record (V5–V7, R14).
    pub warnings: Vec<Diagnostic>,
}

/// What [`Engine::combine_path`] wrote.
#[derive(Clone, Debug)]
pub struct CombineSummary {
    /// The checksum stamped into the header.
    pub checksum: String,
    /// The header type of the stamped record.
    pub header_type: String,
    /// Bytes written.
    pub output_bytes: u64,
    /// Advisory diagnostics from validating the stamped record.
    pub warnings: Vec<Diagnostic>,
}

/// Why combine produced nothing.
#[derive(Clone, Debug)]
pub enum CombineError {
    /// The inputs were rejected: the metadata did not read, its family does
    /// not fit the container, the sequence's framing failed, or the stamped
    /// record is invalid. The diagnostic carries the registry code.
    Rejected(Box<Diagnostic>),
    /// Memory ran out holding the combined output in memory
    /// ([`Engine::combine_value`], [`Engine::combine_bytes`]): a condition
    /// of the host, not of the inputs (with more memory, or combined file
    /// to file, the same inputs may succeed). The bindings report it as a
    /// call failure (`FH_E_RANGE`, Python `MemoryError`) with this message.
    OutOfMemory(String),
    /// A call-level failure (I/O, invalid argument, internal).
    Engine(EngineError),
}

impl From<EngineError> for CombineError {
    fn from(error: EngineError) -> CombineError {
        match crate::gzip::decoder_memory(&error) {
            Some(message) => CombineError::OutOfMemory(message),
            None => CombineError::Engine(error),
        }
    }
}

impl From<std::io::Error> for CombineError {
    fn from(error: std::io::Error) -> CombineError {
        CombineError::Engine(EngineError::io(&error))
    }
}

impl From<StripError> for CombineError {
    fn from(error: StripError) -> CombineError {
        match error {
            StripError::Framing { diagnostic, .. } => CombineError::Rejected(diagnostic),
            StripError::Engine(e) => e.into(),
        }
    }
}

fn rejected(diagnostic: Diagnostic) -> CombineError {
    CombineError::Rejected(Box::new(diagnostic))
}

/// The error when the combined output cannot be held in memory (a Wasm
/// module whose memory is full, for instance, with both inputs held beside
/// it): an error, not an abort. `bytes` is the output's size, at least;
/// `room` the working room that did not fit beside it (0 when the output
/// itself did not fit).
fn out_of_memory(bytes: usize, room: usize) -> CombineError {
    let beside = if room > 0 {
        format!(", with {room} bytes of working room beside it")
    } else {
        String::new()
    };
    CombineError::OutOfMemory(format!(
        "memory ran out holding the combined output in memory ({bytes} bytes or more{beside}); \
         use a host with more memory, or combine file to file where the binding can"
    ))
}

/// Test-only fault injection: make the in-memory combine's output buffer
/// fail to allocate, as when memory runs out, so the bindings' mapping of
/// [`CombineError::OutOfMemory`] can be tested without exhausting memory.
/// Without the `fault-injection` feature it is never set, and the module
/// has nothing public.
#[doc(hidden)]
pub mod fault {
    #[cfg(feature = "fault-injection")]
    static FAIL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// Make every in-memory combine's output allocation fail (`true`) or
    /// not. Process-wide.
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

fn sequence_kind(container: Container) -> Result<Kind, CombineError> {
    match container {
        Container::Fasta | Container::FhpFasta | Container::Gfa | Container::Gff3 => {
            Ok(container.kind().expect("sequence container"))
        }
        other => Err(CombineError::Engine(EngineError::InvalidArgument {
            message: format!(
                "combine needs an explicit sequence container (fasta, fhp-fasta, gfa or gff3), not {}",
                other.as_str()
            ),
        })),
    }
}

/// The first error of `report` in `layers`, if any.
fn first_error(report: &Report, layers: &[Layer]) -> Option<Diagnostic> {
    report
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error && layers.contains(&d.layer))
        .cloned()
}

/// The GFF3 lead line (terminator included) and where the rest starts, as
/// the reference's `split_lead` finds it: up to the first CR or LF, a CRLF
/// pair kept together; the whole body when there is no line end.
fn split_lead(body: &[u8]) -> Result<usize, CombineError> {
    let end = match body.iter().position(|b| *b == b'\n' || *b == b'\r') {
        Some(i) if body[i] == b'\r' && body.get(i + 1) == Some(&b'\n') => i + 2,
        Some(i) => i + 1,
        None => body.len(),
    };
    if !is_gff3_version_line(&body[..end]) {
        return Err(bad_version_line());
    }
    Ok(end)
}

/// `record` with its root `checksum` set (in place when present, else last).
fn with_checksum(record: &Value, checksum: &str) -> Value {
    let Value::Object(items) = record else {
        unreachable!("records are objects")
    };
    let mut items = items.clone();
    match items.iter_mut().find(|(k, _)| k == "checksum") {
        Some((_, value)) => *value = Value::String(checksum.to_owned()),
        None => items.push(("checksum".to_owned(), Value::String(checksum.to_owned()))),
    }
    Value::Object(items)
}

/// A serializer failure as a rejection: R13 for a non-finite number, the
/// YAML depth limit for nesting past [`serialize::MAX_DEPTH`].
pub(crate) fn serialize_error(
    engine: &Engine,
    record: &Value,
    error: SerializeError,
) -> CombineError {
    let kind = engine.record_header_type(record);
    let code = match error {
        SerializeError::NonFinite { .. } => Code::R13NonFinite,
        SerializeError::TooDeep { .. } => Code::LimitYamlDepth,
    };
    rejected(Diagnostic::new(code, format!("{kind}: {error}")))
}

/// The record a metadata read returned, or its first framing/YAML error.
pub(crate) fn metadata_of(report: Report) -> Result<Value, CombineError> {
    if let Some(d) = first_error(&report, &[Layer::Framing, Layer::Yaml]) {
        return Err(rejected(d));
    }
    report.metadata.ok_or_else(|| {
        rejected(Diagnostic::new(
            Code::InputNotObject,
            "FHR metadata must be an object with string keys",
        ))
    })
}

/// The stamping state shared by the in-memory and path entry points.
struct Stamp {
    /// The engine (an `Arc` clone), so a [`CombineStream`] can own its stamp.
    engine: Engine,
    container: Container,
    kind: Kind,
    record: Value,
    header_type: String,
}

impl Stamp {
    fn new(engine: &Engine, record: &Value, container: Container) -> Result<Stamp, CombineError> {
        let kind = sequence_kind(container)?;
        if !matches!(record, Value::Object(_)) {
            return Err(rejected(Diagnostic::new(
                Code::InputNotObject,
                "FHR metadata must be an object with string keys",
            )));
        }
        let header_type = engine.record_header_type(record);
        if let Some(d) = crate::family::check_container(kind, &header_type, engine.fht_available())
        {
            return Err(rejected(d));
        }
        Ok(Stamp {
            engine: engine.clone(),
            container,
            kind,
            record: record.clone(),
            header_type,
        })
    }

    /// The header for `checksum`. Past the header limits only its start is
    /// written ([`serialize::header_within`]): the checksum pass then fails
    /// with the limit error the whole header would have, and writing it
    /// never needs more memory than the limits allow for.
    fn header(&self, checksum: &str) -> Result<Vec<u8>, CombineError> {
        let record = with_checksum(&self.record, checksum);
        serialize::header_within(
            &record,
            self.kind,
            self.engine.size_limit(LimitKind::HeaderBytes),
            self.engine.size_limit(LimitKind::HeaderLines),
        )
        .map(String::into_bytes)
        .map_err(|e| serialize_error(&self.engine, &record, e))
    }

    /// A checksum stream already fed `lead` and the placeholder header
    /// (`self.header(PLACEHOLDER)`).
    fn hasher_with(
        &self,
        lead: &[u8],
        placeholder: &[u8],
    ) -> Result<crate::Verifier, CombineError> {
        let mut verifier = self.engine.stream(Operation::Verify, self.container);
        verifier.feed(lead)?;
        verifier.feed(placeholder)?;
        Ok(verifier)
    }

    /// The computed checksum of a finished checksum stream.
    fn checksum(&self, verifier: crate::Verifier) -> Result<String, CombineError> {
        let report = verifier.finish()?;
        if let Some(computed) = report.checksum.as_ref().and_then(|c| c.computed.clone()) {
            return Ok(computed);
        }
        Err(rejected(
            first_error(&report, &[Layer::Framing, Layer::Checksum]).unwrap_or_else(|| {
                Diagnostic::new(
                    Code::R2ChecksumLines,
                    "Expected exactly one scalar checksum header line",
                )
            }),
        ))
    }

    /// The final header for `checksum`, validated like `fhr_validate`.
    fn finish(
        &self,
        lead: &[u8],
        checksum: &str,
    ) -> Result<(Vec<u8>, Vec<Diagnostic>), CombineError> {
        let header = self.header(checksum)?;
        let mut check = Vec::new();
        if check
            .try_grow_exact(lead.len().saturating_add(header.len()))
            .is_err()
        {
            return Err(CombineError::OutOfMemory(format!(
                "memory ran out checking the header ({} bytes with the GFF3 version line); \
                 use a host with more memory",
                lead.len().saturating_add(header.len())
            )));
        }
        check.extend_from_slice(lead);
        check.extend_from_slice(&header);
        let report = self
            .engine
            .verify_bytes(Operation::Validate, self.container, &check)?;
        if let Some(d) = report
            .diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
        {
            return Err(rejected(d.clone()));
        }
        let warnings = report
            .diagnostics
            .into_iter()
            .filter(|d| d.severity == Severity::Warning)
            .collect();
        Ok((header, warnings))
    }
}

impl Engine {
    /// Read a metadata record the way the reference's `read_metadata` does:
    /// a YAML or JSON file, or the header of a FASTA/GFA/GFF3 file (which is
    /// read to its end, so framing errors anywhere count). Only reading has
    /// to succeed; the record is validated after stamping.
    pub fn read_metadata(&self, container: Container, input: &[u8]) -> Result<Value, CombineError> {
        let op = if container.kind().is_some() {
            Operation::Verify
        } else {
            Operation::Validate
        };
        let report = self.verify_bytes(op, container, input)?;
        metadata_of(report)
    }

    /// Combine `record` with `sequence` (any existing header is replaced),
    /// stamping the checksum. `sequence` may be gzip/BGZF; the output is
    /// plain. `container` is the sequence's: `Fasta`, `FhpFasta`, `Gfa` or
    /// `Gff3` (no sniffing: the reference takes it from the command).
    ///
    /// Memory: the output is built in one buffer, allocated once, the
    /// stripped sequence with room for the header (whose length the
    /// placeholder checksum fixes), and the header is inserted in place; so
    /// beside the input the call holds about the output (for a gzip/BGZF
    /// sequence, its payload's exact size plus the header, measured by a
    /// dry run of the strip into a sink that keeps nothing). That
    /// allocation is fallible, together with working room for what follows
    /// it (released at once, so it stays free): when memory runs out there
    /// the call returns [`CombineError::OutOfMemory`] instead of aborting.
    /// What comes before it is not fallible: reading the record and writing
    /// its header (several times the metadata's size, bounded by the
    /// engine's metadata limits).
    ///
    /// Errors keep the reference's order: the sequence's (its framing and,
    /// for GFF3, its version line) before the header's. They also come
    /// before the output buffer's [`CombineError::OutOfMemory`] (spec 017
    /// T087, Tools#314): a gzip/BGZF sequence's dry run returns them before
    /// anything its size is reserved (and stops at the first rejected byte,
    /// rather than inflating the whole input first), and a plain sequence
    /// whose buffer does not fit gets the same dry run before the error.
    pub fn combine_value(
        &self,
        record: &Value,
        sequence: &[u8],
        container: Container,
    ) -> Result<Combined, CombineError> {
        self.combine_value_failing(record, sequence, container, fault::fails())
    }

    /// [`Engine::combine_value`]; `fail` makes the output buffer's
    /// allocation fail, as when memory runs out (fault injection).
    fn combine_value_failing(
        &self,
        record: &Value,
        sequence: &[u8],
        container: Container,
        fail: bool,
    ) -> Result<Combined, CombineError> {
        crate::engine::guard(|| {
            let stamp = Stamp::new(self, record, container)?;
            self.reserve_header_room(&stamp)?;
            // The header's length, fixed by the placeholder checksum, sizes
            // the buffer. If it cannot be written, the sequence's errors
            // still come first, as in the reference (which strips first).
            let placeholder = stamp.header(PLACEHOLDER);
            let header_len = placeholder.as_ref().map_or(0, Vec::len);
            let header_lines = placeholder
                .as_ref()
                .map_or(0, |h| memchr::memchr_iter(b'\n', h).count());
            // A gzip/BGZF sequence is measured first, by a dry run of the
            // strip: its rejections come before anything its size is
            // reserved, and it gives the payload's exact size (spec 017
            // T087, Tools#314). A plain sequence's payload is at most the
            // input, so it needs no measuring.
            let measured = if sequence.starts_with(&crate::gzip::MAGIC) {
                Some(self.measure_sequence(&stamp, sequence, &placeholder)?)
            } else {
                None
            };
            let (mut output, _) = match self.strip_bytes_reserving(
                container,
                sequence,
                measured.map_or(sequence.len(), |m| m.payload),
                header_len,
                self.working_room(&stamp, header_len, header_lines, sequence, measured),
                fail,
            ) {
                Ok(stripped) => stripped,
                Err(ReservingStripError::Strip(e)) => return Err(CombineError::from(e)),
                Err(ReservingStripError::OutOfMemory { output, room }) => {
                    // A plain sequence that does not fit is measured now,
                    // so that its rejection, not the memory, is the answer
                    // when it has one; its OOM otherwise.
                    if measured.is_none() {
                        match self.measure_sequence(&stamp, sequence, &placeholder) {
                            Ok(_) | Err(CombineError::OutOfMemory(_)) => {}
                            Err(e) => return Err(e),
                        }
                    }
                    return Err(out_of_memory(output, room));
                }
            };
            let split = if stamp.kind == Kind::Gff3 {
                split_lead(&output)?
            } else {
                0
            };
            let placeholder = placeholder?;
            let (lead, rest) = output.split_at(split);
            let mut hasher = stamp.hasher_with(lead, &placeholder)?;
            hasher.feed(rest)?;
            let checksum = stamp.checksum(hasher)?;
            let (header, warnings) = stamp.finish(lead, &checksum)?;
            // The header goes in after the lead. The room was reserved for
            // the placeholder header, the same length, so this reserves
            // nothing unless the lengths differ.
            let end = output.len();
            if output.try_grow_exact(header.len()).is_err() {
                let needed = end.saturating_add(header.len());
                drop(output);
                return Err(out_of_memory(needed, 0));
            }
            output.resize(end + header.len(), 0);
            output.copy_within(split..end, split + header.len());
            output[split..split + header.len()].copy_from_slice(&header);
            Ok(Combined {
                output,
                checksum,
                header_type: stamp.header_type,
                warnings,
            })
        })
    }

    /// `bioheaders combine METADATA SEQUENCE` in memory: `metadata` is read
    /// with [`Engine::read_metadata`] from `metadata_container`.
    pub fn combine_bytes(
        &self,
        metadata: &[u8],
        metadata_container: Container,
        sequence: &[u8],
        container: Container,
    ) -> Result<Combined, CombineError> {
        let schema = room::SchemaRoom::arm();
        let record = crate::engine::guard(|| {
            self.reserve_metadata_room(metadata_container, metadata)?;
            self.read_metadata(metadata_container, metadata)
        });
        if let Some(bytes) = schema.fault() {
            return Err(schema_out_of_memory(bytes, "the metadata"));
        }
        let combined = self.combine_value(&record?, sequence, container);
        if let Some(bytes) = schema.fault() {
            return Err(schema_out_of_memory(bytes, "the header"));
        }
        combined
    }

    /// Reserve and release at once room for writing the header (see
    /// [`room`]), by its size, counted without writing it, up to the
    /// header limits. A record the writer refuses reserves nothing: the
    /// error comes when the header is written.
    fn reserve_header_room(&self, stamp: &Stamp) -> Result<(), CombineError> {
        if !room::RESERVED {
            return Ok(());
        }
        let Ok(size) = serialize::header_size_within(
            &stamp.record,
            stamp.kind,
            self.size_limit(LimitKind::HeaderBytes),
            self.size_limit(LimitKind::HeaderLines),
        ) else {
            return Ok(());
        };
        // The checksum line the record may not have yet.
        let size = size.saturating_add(128);
        reserve_room(
            room::FIXED.saturating_add(size.saturating_mul(room::PER_WRITTEN_HEADER_BYTE)),
            "write the header",
        )
    }

    /// A limit as a size (`usize::MAX` when there is none).
    fn size_limit(&self, kind: LimitKind) -> usize {
        self.limit(kind)
            .map_or(usize::MAX, |l| usize::try_from(l).unwrap_or(usize::MAX))
    }

    /// Memory a framer holds for a sequence file of `kind` (`input`, plain
    /// or gzip): one header line at a time, grown by doubling (up to three
    /// times the header block), and GFF3's line 1, charged twice (kept up
    /// to the header limit). A plain input reaches the framer in one piece,
    /// so its line 1 is never grown. A gzip input's may span decoder pieces
    /// and grow by doubling (review of #313), which peaks at up to three
    /// times what is kept, but never past twice the cap (each step is
    /// capped there: the old block below the cap plus the new one at it),
    /// and a gzip input is charged the cap. A plain input is scanned for
    /// both without allocating; a gzip input is charged the limit.
    fn framer_room(&self, kind: Kind, input: &[u8]) -> usize {
        if input.starts_with(&crate::gzip::MAGIC) {
            let cap = self.size_limit(LimitKind::HeaderBytes).saturating_add(2);
            let first = if kind == Kind::Gff3 { cap } else { 0 };
            return cap
                .saturating_mul(3)
                .saturating_add(first.saturating_mul(2));
        }
        self.plain_framer_room(kind, input)
    }

    /// [`Engine::framer_room`] of `input` framed as it is (never inflated).
    fn plain_framer_room(&self, kind: Kind, input: &[u8]) -> usize {
        let cap = self.size_limit(LimitKind::HeaderBytes).saturating_add(2);
        let first = memchr::memchr2(b'\n', b'\r', input).map_or(input.len(), |i| i + 1);
        let header = header_estimate(kind, input, cap, 0).0;
        let first = if kind == Kind::Gff3 {
            first.min(cap)
        } else {
            0
        };
        header
            .saturating_mul(3)
            .saturating_add(first.saturating_mul(2))
    }

    /// The working room for reading the header block of `input`, a
    /// sequence file of `kind` framed as it is (never inflated: the FHGM
    /// lane reads a carrier's exact bytes, spec 017 T013d), and holding the
    /// record it gives: [`Engine::metadata_room`]'s allowances for a plain
    /// sequence file.
    pub(crate) fn plain_header_room(&self, kind: Kind, input: &[u8]) -> usize {
        let node_limit = self.size_limit(LimitKind::YamlNodes);
        let cap = self.size_limit(LimitKind::HeaderBytes);
        let (read, nodes, expansion) = header_estimate(kind, input, cap, node_limit);
        room::FIXED
            .saturating_add(read.saturating_mul(room::PER_METADATA_BYTE))
            .saturating_add(nodes.saturating_mul(room::PER_NODE))
            .saturating_add(expansion.saturating_mul(room::PER_EXPONENT_DIGIT))
            .saturating_add(self.plain_framer_room(kind, input))
    }

    /// The room for converting `record` ([`Engine::convert_value`], in a
    /// convert stream; see [`room`]): its YAML, read back and checked, and
    /// the output written from it, each sized as the record's FASTA header
    /// (counted without writing it; the YAML is that header without its
    /// prefixes, and JSON about as long), with the allowances for reading
    /// metadata and writing a header; and its nodes and exponents' digits.
    /// A record the writer refuses is charged the fixed room only: the
    /// error comes when it is written.
    pub(crate) fn convert_room(&self, record: &Value) -> usize {
        let (nodes, expansion) = count_nodes(record);
        let nodes = nodes.min(self.size_limit(LimitKind::YamlNodes));
        let size =
            serialize::header_size_within(record, Kind::Fasta, usize::MAX, usize::MAX).unwrap_or(0);
        room::FIXED
            .saturating_add(
                size.saturating_mul(room::PER_METADATA_BYTE + room::PER_WRITTEN_HEADER_BYTE),
            )
            .saturating_add(nodes.saturating_mul(room::PER_NODE))
            .saturating_add(expansion.saturating_mul(room::PER_EXPONENT_DIGIT))
    }

    /// The room for evaluating the header block a bounded verify read
    /// holds (`Verifier::try_finish`, spec 017 T013h): the header lines of a
    /// sequence of `kind` as its scan keeps them (prefix, text and line
    /// end), with [`Engine::metadata_room`]'s allowances for the text read,
    /// its YAML nodes and its exponents' digits, counted without
    /// allocating. The framer's room is not charged: the block is framed.
    pub(crate) fn held_header_room(&self, kind: Kind, lines: &[(Vec<u8>, u64)]) -> usize {
        let node_limit = self.size_limit(LimitKind::YamlNodes);
        let cap = self.size_limit(LimitKind::HeaderBytes);
        let mut scan = HeaderScan::new(kind, cap, node_limit, None);
        for (line, _) in lines {
            scan.feed(line);
            if !line.ends_with(b"\n") && !line.ends_with(b"\r") {
                scan.feed(b"\n");
            }
        }
        let (read, nodes, expansion) = scan.finish();
        room::FIXED
            .saturating_add(read.saturating_mul(room::PER_METADATA_BYTE))
            .saturating_add(nodes.saturating_mul(room::PER_NODE))
            .saturating_add(expansion.saturating_mul(room::PER_EXPONENT_DIGIT))
    }

    /// [`Engine::held_header_room`] for a metadata file a bounded verify
    /// read holds whole (decoded, at most `metadata_bytes`).
    pub(crate) fn held_metadata_room(&self, text: &[u8]) -> usize {
        metadata_text_room(text, self.size_limit(LimitKind::YamlNodes))
    }

    /// The room beside the output buffer (see [`room`]): the header (at most
    /// its limit; past it the record is rejected), the record's nodes, the
    /// strip's framer.
    fn working_room(
        &self,
        stamp: &Stamp,
        header_len: usize,
        header_lines: usize,
        sequence: &[u8],
        measured: Option<Measured>,
    ) -> usize {
        if !room::RESERVED {
            return 0;
        }
        let header = header_len.min(self.size_limit(LimitKind::HeaderBytes));
        let lines = header_lines.min(self.size_limit(LimitKind::HeaderLines).saturating_add(1));
        let (nodes, expansion) = count_nodes(&stamp.record);
        let nodes = nodes.min(self.size_limit(LimitKind::YamlNodes));
        room::FIXED
            .saturating_add(header.saturating_mul(room::PER_HEADER_BYTE))
            .saturating_add(lines.saturating_mul(room::PER_HEADER_LINE))
            .saturating_add(nodes.saturating_mul(room::PER_NODE))
            .saturating_add(expansion.saturating_mul(room::PER_EXPONENT_DIGIT))
            .saturating_add(match measured {
                Some(m) => self.measured_framer_room(stamp.kind, m),
                None => self.framer_room(stamp.kind, sequence),
            })
            .saturating_add(self.lead_room(stamp.kind, sequence, measured))
    }

    /// [`Engine::framer_room`] of a sequence its dry run measured
    /// ([`Measured`]; a gzip/BGZF one, spec 017 T087): three times its
    /// header block, as for a plain input, and for GFF3 its line 1, which
    /// can span decoder pieces and grow by doubling: under three times what
    /// is kept, and never past twice the cap (review of #313). Before, a
    /// gzip sequence was charged the header limit for both, whatever it
    /// held.
    fn measured_framer_room(&self, kind: Kind, measured: Measured) -> usize {
        let cap = self.size_limit(LimitKind::HeaderBytes).saturating_add(2);
        let first = if kind == Kind::Gff3 {
            measured
                .first_line
                .min(cap)
                .saturating_mul(3)
                .min(cap.saturating_mul(2))
        } else {
            0
        };
        measured.header.saturating_mul(3).saturating_add(first)
    }

    /// The room for the stamp's copies of a GFF3 sequence's line 1
    /// ([`room::PER_LEAD_BYTE`]): line 1 of a plain input, or as a gzip
    /// one's dry run measured it ([`Measured`]), up to the header limit.
    fn lead_room(&self, kind: Kind, sequence: &[u8], measured: Option<Measured>) -> usize {
        if kind != Kind::Gff3 {
            return 0;
        }
        let cap = self.size_limit(LimitKind::HeaderBytes).saturating_add(16);
        let first = match measured {
            Some(m) => m.first_line,
            None => memchr::memchr2(b'\n', b'\r', sequence).map_or(sequence.len(), |i| i + 1),
        };
        first.min(cap).saturating_mul(room::PER_LEAD_BYTE)
    }

    /// The dry run of a combine's strip of `sequence` (spec 017 T087,
    /// Tools#314): the strip's own pipeline into a sink that keeps nothing,
    /// so it returns what the single pass returns first, in its order: the
    /// strip's rejection or call failure, then for GFF3 a line 1 that is
    /// not a version line ([`split_lead`]'s verdict, followed as the
    /// payload passes), then the placeholder header's error, then for a
    /// GFF3 payload that is one version line with no line end the
    /// rejection the checksum step gives once the header is stamped onto
    /// it (review of #328). Otherwise it measures the sequence
    /// ([`Measured`]). The framer's buffers grow
    /// fallibly here: memory that runs out is [`CombineError::OutOfMemory`].
    /// A gzip/BGZF sequence first reserves room for the inflater (in Wasm,
    /// as [`reserve_room`]).
    fn measure_sequence(
        &self,
        stamp: &Stamp,
        sequence: &[u8],
        placeholder: &Result<Vec<u8>, CombineError>,
    ) -> Result<Measured, CombineError> {
        if sequence.starts_with(&crate::gzip::MAGIC) {
            reserve_room(room::FIXED, "inflate the sequence")?;
        }
        let sink = LeadSink {
            lead: (stamp.kind == Kind::Gff3).then(LeadCheck::default),
            unended: Vec::new(),
            out_of_memory: false,
        };
        let mut dry = StripPump::new(self, stamp.container, sink)?.fallible();
        let pushed = dry
            .push_input(Some(sequence))
            .and_then(|()| dry.push_input(None));
        if dry.out_of_memory() || dry.writer_mut().out_of_memory {
            drop(dry);
            return Err(CombineError::OutOfMemory(
                crate::strip::decoder_memory_of(&pushed).unwrap_or_else(|| {
                    "memory ran out holding the sequence's header block while combining in \
                     memory; use a host with more memory, or combine file to file where the \
                     binding can"
                        .to_owned()
                }),
            ));
        }
        pushed?;
        let summary = dry.summary();
        let sink = dry.into_writer();
        if sink
            .lead
            .as_ref()
            .is_some_and(|lead| !lead.is_version_line())
        {
            return Err(bad_version_line());
        }
        let placeholder = match placeholder {
            Ok(placeholder) => placeholder,
            Err(e) => return Err(e.clone()),
        };
        let size = |n: u64| usize::try_from(n).unwrap_or(usize::MAX);
        let measured = Measured {
            payload: size(summary.payload_bytes),
            header: size(summary.header_bytes),
            first_line: sink.lead.as_ref().map_or(0, |lead| lead.length),
        };
        if sink.lead.as_ref().is_some_and(|lead| !lead.ended) {
            // A GFF3 payload that is one version line with no line end
            // (review of #328): the header is stamped onto that line, and
            // the single pass rejects it when it computes the checksum. The
            // payload is that line, kept by the sink; the same computation
            // on it gives the same rejection here, before the buffer.
            debug_assert_eq!(sink.unended.len(), measured.payload);
            let lines = memchr::memchr_iter(b'\n', placeholder).count();
            reserve_room(
                self.working_room(stamp, placeholder.len(), lines, sequence, Some(measured)),
                "stamp the header",
            )?;
            let mut hasher = stamp.hasher_with(&sink.unended, placeholder)?;
            hasher.feed(&[])?;
            stamp.checksum(hasher)?;
        }
        Ok(measured)
    }

    /// Reserve and release at once room for reading `metadata` and writing
    /// its header (see [`room`]), before they start. What is read is the
    /// file, decompressed (up to `metadata_bytes`), or a sequence file's
    /// header block (up to `header_bytes`); its nodes are estimated from its
    /// delimiters ([`text_estimate`]), up to `yaml_nodes`, and its numbers'
    /// exponents from their digits ([`NodeCount`]). A plain file is
    /// scanned without allocating, a gzip one by an inflating pass that
    /// keeps nothing (room for the inflater is reserved first; review of
    /// #305: the compressed bytes say nothing of the text). A metadata file past `metadata_bytes` is rejected once that
    /// many bytes are read, so it is charged only the reader's buffer at the
    /// limit (review of #305).
    fn reserve_metadata_room(
        &self,
        container: Container,
        metadata: &[u8],
    ) -> Result<(), CombineError> {
        if !room::RESERVED {
            return Ok(());
        }
        if metadata.starts_with(&crate::gzip::MAGIC) {
            // The inflating pass of `metadata_room` holds an inflater.
            reserve_room(room::FIXED, "read the metadata")?;
        }
        let room = self
            .metadata_room(container, metadata)
            .map_err(|e| CombineError::OutOfMemory(e.out_of_memory_message()))?;
        reserve_room(room, "read the metadata")
    }

    /// The working room for reading `input` as `container` (a metadata
    /// container, or a sequence container whose header is read) through an
    /// `Operation::Verify` read and holding the record it gives: the
    /// allowances of [`room`] for the text read (the header block, at most
    /// `header_bytes`, or the metadata, at most `metadata_bytes`), its YAML
    /// nodes and its exponents' digits, plus the framer's room. Counted
    /// without allocating (a gzip input by an inflating pass that keeps
    /// nothing). Also the parent-link call's room for each input it reads
    /// (`Engine::try_verify_parent_links`). Fails when the gzip decoder of
    /// that pass cannot be had (Tools#310).
    pub(crate) fn metadata_room(
        &self,
        container: Container,
        metadata: &[u8],
    ) -> Result<usize, DecoderMemory> {
        let node_limit = self.size_limit(LimitKind::YamlNodes);
        let gzip = metadata.starts_with(&crate::gzip::MAGIC);
        let (read, nodes, expansion, framer) = match container.kind() {
            Some(kind) => {
                let cap = self.size_limit(LimitKind::HeaderBytes);
                let (header, nodes, expansion) = if gzip {
                    inflated_header_estimate(kind, metadata, cap, node_limit)?
                } else {
                    header_estimate(kind, metadata, cap, node_limit)
                };
                (header, nodes, expansion, self.framer_room(kind, metadata))
            }
            None => {
                let limit = self.size_limit(LimitKind::MetadataBytes);
                let (size, nodes, expansion) = if gzip {
                    inflated_estimate(metadata, limit, node_limit)?
                } else if metadata.len() > limit {
                    (metadata.len(), 0, 0)
                } else {
                    let (nodes, expansion) = text_estimate(metadata, node_limit);
                    (metadata.len(), nodes, expansion)
                };
                if size > limit {
                    // The buffer grows by doubling past the limit: the old
                    // block and the new one, twice its size, at once.
                    let buffer = limit.saturating_add(crate::engine::FEED_CHUNK);
                    return Ok(room::FIXED.saturating_add(buffer.saturating_mul(3)));
                }
                (size, nodes, expansion, 0)
            }
        };
        Ok(room::FIXED
            .saturating_add(read.saturating_mul(room::PER_METADATA_BYTE))
            .saturating_add(nodes.saturating_mul(room::PER_NODE))
            .saturating_add(expansion.saturating_mul(room::PER_EXPONENT_DIGIT))
            .saturating_add(framer))
    }

    /// Restamp a file: its own header is the metadata (checksum replaced).
    pub fn restamp_bytes(
        &self,
        container: Container,
        input: &[u8],
    ) -> Result<Combined, CombineError> {
        self.combine_bytes(input, container, input, container)
    }

    /// [`Engine::read_metadata`] from a file, streamed: a metadata file, or
    /// a FASTA/GFA/GFF3 file read to its end for its header.
    pub fn read_metadata_path(
        &self,
        container: Container,
        path: &Path,
    ) -> Result<Value, CombineError> {
        crate::engine::guard(|| {
            let op = if container.kind().is_some() {
                Operation::Verify
            } else {
                Operation::Validate
            };
            if std::fs::metadata(path)
                .map_err(|e| EngineError::io_at(path, &e))?
                .is_dir()
            {
                return Err(invalid(format!("input {} is a directory", path.display())));
            }
            let report = self.verify_path(op, container, path)?;
            metadata_of(report)
        })
    }

    /// Combine into a file, streaming the sequence twice
    /// (hash, then write), as the reference does. Pass 1 computes the
    /// checksum and a keyed digest of the stripped stream; pass 2 recomputes
    /// only that digest while writing and fails when it or the length
    /// differs (the input changed between the passes).
    /// The output is written to a temporary file beside it that replaces it
    /// only on success; a symbolic-link output is followed and kept; an
    /// output that is one of the inputs is refused (as the reference's
    /// "Output must differ from the input files"); an existing non-regular
    /// output (a device or FIFO) is written in place, like the reference.
    /// Also written in place, and NOT all-or-nothing (a failure after the
    /// header is validated leaves partial output): an existing output whose
    /// directory is not writable, and standard output or error named as
    /// `/dev/stdout`, `/dev/stderr`, `/dev/fd/1|2` or `/proc/self/fd/1|2`
    /// (written through a duplicate of the descriptor). Other descriptor
    /// paths naming a regular file are refused before anything is read.
    pub fn combine_path(
        &self,
        record: &Value,
        sequence: &Path,
        container: Container,
        output: &Path,
        inputs: &[&Path],
    ) -> Result<CombineSummary, CombineError> {
        crate::engine::guard(|| {
            self.combine_path_inner(record, sequence, container, output, inputs)
        })
    }

    /// [`Engine::combine_path`] into a writer (standard output, say): the
    /// header is computed and validated from the first read before anything
    /// is written, then the second read is streamed into `writer`. If the
    /// input changed between the reads, the call fails after writing (the
    /// writer cannot be rolled back); a host that needs all-or-nothing
    /// output buffers or uses [`Engine::combine_path`].
    pub fn combine_path_writer(
        &self,
        record: &Value,
        sequence: &Path,
        container: Container,
        writer: &mut dyn Write,
    ) -> Result<CombineSummary, CombineError> {
        crate::engine::guard(|| {
            let first = self.combine_first_pass(record, sequence, container)?;
            let output_bytes = self.combine_second_pass(&first, sequence, writer)?;
            Ok(first.summary(output_bytes))
        })
    }

    /// Pass 1: hash lead + placeholder header + stripped body, and digest
    /// the stripped stream; build and validate the final header. The file
    /// is read 64 KiB at a time into the push form ([`HashPass`]), which
    /// [`CombineStream`] feeds from the host's chunks.
    fn combine_first_pass(
        &self,
        record: &Value,
        sequence: &Path,
        container: Container,
    ) -> Result<FirstPass, CombineError> {
        let stamp = Stamp::new(self, record, container)?;
        check_sequence(sequence)?;
        let mut pass = HashPass::new(Arc::new(stamp), false)?;
        let file = std::fs::File::open(sequence).map_err(|e| EngineError::io_at(sequence, &e))?;
        read_chunks(file, |chunk| pass.push(Some(chunk)))?;
        let first = pass.finish()?;
        #[cfg(test)]
        tests::between_passes();
        Ok(first)
    }

    /// Pass 2: write lead + header + stripped body, checking that the
    /// stripped stream is the one pass 1 hashed ([`WritePass`]).
    fn combine_second_pass(
        &self,
        first: &FirstPass,
        sequence: &Path,
        writer: &mut dyn Write,
    ) -> Result<u64, CombineError> {
        let mut pass = WritePass::new(first, writer, false)?;
        let file = std::fs::File::open(sequence).map_err(|e| EngineError::io_at(sequence, &e))?;
        read_chunks(file, |chunk| pass.push(Some(chunk)))?;
        pass.finish(first, Some(sequence))
    }
    fn combine_path_inner(
        &self,
        record: &Value,
        sequence: &Path,
        container: Container,
        output: &Path,
        inputs: &[&Path],
    ) -> Result<CombineSummary, CombineError> {
        // Everything about the output is decided before the sequence is
        // read: an output that is an input is refused without a full read.
        Stamp::new(self, record, container)?;
        let source = check_sequence(sequence)?;
        let mut sources = vec![(sequence, source)];
        for path in inputs {
            if let Ok(meta) = std::fs::metadata(path) {
                sources.push((path, meta));
            }
        }
        let output = Destination::of(output, |target, meta| {
            if sources.iter().any(|(p, m)| same_file(p, m, target, meta)) {
                return Err(invalid(
                    "Output must differ from the input files".to_owned(),
                ));
            }
            Ok(())
        })?;
        let first = self.combine_first_pass(record, sequence, container)?;
        let output_bytes = match output.open()? {
            Opened::Through(mut file) => self.combine_second_pass(&first, sequence, &mut file)?,
            // Not all-or-nothing, as in `strip_path`.
            Opened::InPlace(file) => {
                let written = self.combine_into(&first, sequence, &file)?;
                file.sync_all()?;
                written
            }
            Opened::Replacing(temporary) => {
                let written = self.combine_into(&first, sequence, temporary.file())?;
                temporary.commit().map_err(|(_, e)| e)?;
                written
            }
        };
        Ok(first.summary(output_bytes))
    }

    /// The second pass through a buffer, flushed.
    fn combine_into(
        &self,
        first: &FirstPass,
        sequence: &Path,
        file: &std::fs::File,
    ) -> Result<u64, CombineError> {
        let mut writer = std::io::BufWriter::new(file);
        let written = self.combine_second_pass(first, sequence, &mut writer)?;
        writer.flush()?;
        Ok(written)
    }
}

/// The sequence's metadata, refusing what cannot be read twice by path: a
/// directory, and a pipe, FIFO or device (copy it to a file first).
fn check_sequence(sequence: &Path) -> Result<std::fs::Metadata, CombineError> {
    let meta = std::fs::metadata(sequence).map_err(|e| EngineError::io_at(sequence, &e))?;
    if meta.is_dir() {
        return Err(invalid(format!(
            "input {} is a directory",
            sequence.display()
        )));
    }
    if !meta.is_file() {
        return Err(invalid(format!(
            "input {} is not a regular file and cannot be read twice (combine reads \
             the sequence twice); copy it to a file first",
            sequence.display()
        )));
    }
    Ok(meta)
}
