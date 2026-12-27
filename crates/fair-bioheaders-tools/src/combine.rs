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

use crate::Container;
use crate::diagnostics::Code;
use crate::engine::{Engine, EngineError, LimitKind, Operation};
use crate::framing::{Kind, is_gff3_version_line};
use crate::gzip::DecoderMemory;
use crate::report::{Diagnostic, Layer, Report, Severity};
use crate::room_mark::TryGrow;
use crate::serialize::{self, SerializeError};
use crate::strip::{
    Cleanup, ReservingStripError, StripError, StripPump, descriptor_path, open_descriptor,
    resolve_symlinks, same_file, temporary_beside,
};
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

/// Working room for the parts of an in-memory combine that do not
/// allocate fallibly (reading the metadata, writing and validating the
/// header, framing and inflating the sequence, hashing, the binding's
/// result). It is reserved and released at once: where memory only grows
/// (Wasm), what was released stays free for that work, so a combine that
/// cannot have it returns [`CombineError::OutOfMemory`] instead of running
/// out where it cannot recover (review of #305). Natively a freed large
/// block goes back to the system and a reservation proves nothing (it could
/// only fail a combine that fits), so none is made there.
///
/// The allowances are measured, not bounds: metadata of a shape the
/// measurements did not cover can need more.
pub(crate) mod room {
    /// Whether the room is reserved at all: only where memory only grows.
    pub(crate) const RESERVED: bool = cfg!(target_arch = "wasm32");
    /// Fixed allowance (the inflater, the hasher, small buffers, the
    /// binding's result).
    pub(crate) const FIXED: usize = 512 << 10;
    /// Per byte of metadata read (its text, the decoded scalars, the record,
    /// the header written from it); measured at up to about 14 times for
    /// long scalars, with the input itself counted.
    pub(crate) const PER_METADATA_BYTE: usize = 12;
    /// Per byte of the header, for its copies, its validation and its parse.
    pub(super) const PER_HEADER_BYTE: usize = 16;
    /// Per byte of a GFF3 sequence's line 1 (the lead before the header),
    /// for the stamp's copies of it: the checksum stream's framer, the
    /// header check's buffer and its framer (review of #318: a line 1 of
    /// 600 KB trapped there).
    pub(super) const PER_LEAD_BYTE: usize = 3;
    /// Per YAML node of the record (its tree, the parser's events, the
    /// validator's state); measured at up to about 400 bytes for a flow
    /// list of small mappings.
    pub(super) const PER_NODE: usize = 512;
    /// Per digit a number's exponent expands to: the record is checked
    /// against the schema with each number in exact positional notation
    /// (up to 1,000 digits); measured at about 1.7 bytes per digit for many
    /// numbers like `1.5e300` (review of #305).
    pub(super) const PER_EXPONENT_DIGIT: usize = 3;
    /// Per byte of the header, while it is written (the emitter's output
    /// as it grows, FASTA's escaping, the framing); reserved by its size,
    /// counted first, before it is written (review of #308: with raised
    /// header limits the header can be far larger than the metadata).
    pub(super) const PER_WRITTEN_HEADER_BYTE: usize = 6;
    /// Per line of the header, for its validation and parse: a table of
    /// 24-byte entries per line grows by doubling (up to 72 bytes a line
    /// while it is copied). Raised header limits allow hundreds of
    /// thousands of short lines (review of #308: 300,000 lines needed a
    /// 12 MiB block after the room).
    pub(super) const PER_HEADER_LINE: usize = 128;
    /// Per node of a record that fails its schema, while it is checked:
    /// the validator builds every error before the first is reported (each
    /// with its paths, and for `anyOf` the errors of every branch), and
    /// each becomes a diagnostic. Measured natively (64-bit, so more than
    /// in Wasm) at up to about 4,070 bytes a node, for a list of empty
    /// mappings where FHT `derivedFrom` claims are expected (four errors
    /// each; review of #315).
    pub(crate) const PER_SCHEMA_NODE: usize = 4 << 10;
    /// Per byte of the record's text (its strings, keys and numbers'
    /// digits) while it fails its schema: the validator's copy of the
    /// record and the values its messages quote; measured at about 1.1.
    pub(crate) const PER_SCHEMA_TEXT_BYTE: usize = 4;
    /// Per node of any record, while it is checked (its selection, its
    /// family's checks, the diagnostics they keep): a list of links each
    /// warned about (R14) keeps a diagnostic a node, measured natively at
    /// about 610 bytes a node (review of #315).
    pub(crate) const PER_CHECK_NODE: usize = 1 << 10;
    /// Per byte of the record's text while it is checked.
    pub(crate) const PER_CHECK_TEXT_BYTE: usize = 2;
    /// Per byte that quoting the record's text adds to it (`\x7f` is three
    /// more than the byte it stands for), while it is checked: a message
    /// that grows by doubling, its copies, and the other messages that quote
    /// the same text (a `taxon.uri` fails two rules, a checksum three). A
    /// refused `version` of 50,000 DEL trapped (review of PR-10).
    pub(crate) const PER_ESCAPED_BYTE: usize = 12;

    use std::cell::Cell;

    /// Whether a record about to be checked against its schema first
    /// reserves room for the check ([`SchemaRoom`]).
    #[derive(Clone, Copy)]
    enum Schema {
        Off,
        Armed,
        /// The room for a check did not fit (its size): later checks are
        /// skipped, and the call that armed it reports the failure.
        Faulted(usize),
    }

    thread_local! {
        static SCHEMA: Cell<Schema> = const { Cell::new(Schema::Off) };
    }

    /// Room for checking records, while this is alive (Wasm only;
    /// natively it does nothing). Checking a record is the step of a read
    /// whose memory scales with what the record gets wrong, not with its
    /// text: a record that fails its schema item by item has several errors
    /// a node, all built at once, and a list of links can keep a warning a
    /// node (review of #315). The read's room ([`super::Engine::metadata_room`])
    /// is estimated before the record exists; so, armed, each record, once
    /// read, first reserves and releases room for its checks by its nodes
    /// and text counted exactly ([`super::check_room`]), and one that fails
    /// its schema more ([`super::schema_room`]). When the room does not fit, that check and every later one is
    /// skipped and [`SchemaRoom::fault`] gives its size: the report is
    /// incomplete, and the caller returns its out-of-memory error instead.
    pub(crate) struct SchemaRoom {
        previous: Schema,
    }

    impl SchemaRoom {
        pub(crate) fn arm() -> SchemaRoom {
            let state = if RESERVED || armed_everywhere_now() {
                Schema::Armed
            } else {
                Schema::Off
            };
            SchemaRoom {
                previous: SCHEMA.with(|s| s.replace(state)),
            }
        }

        /// The room that did not fit, if a check was skipped.
        pub(crate) fn fault(&self) -> Option<usize> {
            match SCHEMA.with(Cell::get) {
                Schema::Faulted(bytes) => Some(bytes),
                _ => None,
            }
        }
    }

    impl Drop for SchemaRoom {
        fn drop(&mut self) {
            SCHEMA.with(|s| s.set(self.previous));
        }
    }

    /// Whether a schema check was skipped for want of room (see
    /// [`SchemaRoom`]); later checks are skipped too.
    pub(crate) fn schema_skipped() -> bool {
        matches!(SCHEMA.with(Cell::get), Schema::Faulted(_))
    }

    /// Whether the tables a read builds that grow with its text, not its
    /// nodes, grow fallibly: while room is armed ([`SchemaRoom`], so in
    /// Wasm only). The YAML reader's check of an outermost flow collection
    /// against PyYAML's reading (`yaml_flow`) scans the whole collection
    /// before its first node is read, so its tables grow with every item,
    /// past `yaml_nodes` too, which the read's room (charged by nodes up to
    /// `yaml_nodes`) does not cover (Tools#336). Natively they grow as any
    /// table does.
    pub(crate) fn fallible_growth() -> bool {
        !matches!(SCHEMA.with(Cell::get), Schema::Off)
    }

    /// A fallible growth of about `bytes` failed while room is armed
    /// ([`fallible_growth`]): the read stops, its report is incomplete, and
    /// [`SchemaRoom::fault`] gives the call its out-of-memory error, as for
    /// a check whose room did not fit (an earlier fault is kept).
    pub(crate) fn growth_failed(bytes: usize) {
        SCHEMA.with(|s| {
            if matches!(s.get(), Schema::Armed) {
                s.set(Schema::Faulted(bytes));
            }
        });
    }

    #[cfg(test)]
    thread_local! {
        /// Test-only: whether [`SchemaRoom::arm`] arms natively too.
        static ARM_EVERYWHERE: Cell<bool> = const { Cell::new(false) };
    }

    #[cfg(test)]
    fn armed_everywhere_now() -> bool {
        ARM_EVERYWHERE.with(Cell::get)
    }

    #[cfg(not(test))]
    #[inline(always)]
    const fn armed_everywhere_now() -> bool {
        false
    }

    /// Test-only: `f` with every [`SchemaRoom::arm`] on this thread arming
    /// room natively too (as in Wasm), so a whole call's fallible paths can
    /// be refused in turn ([`arm_for_test`] alone is overwritten by the
    /// call's own `arm`). Native builds outside tests are unchanged.
    #[cfg(test)]
    pub(crate) fn armed_everywhere<T>(f: impl FnOnce() -> T) -> T {
        let before = ARM_EVERYWHERE.with(|a| a.replace(true));
        let out = f();
        ARM_EVERYWHERE.with(|a| a.set(before));
        out
    }

    /// Room armed whatever the target, for tests of the fallible paths
    /// natively (where [`SchemaRoom::arm`] arms nothing).
    #[cfg(test)]
    pub(crate) fn arm_for_test() -> SchemaRoom {
        SchemaRoom {
            previous: SCHEMA.with(|s| s.replace(Schema::Armed)),
        }
    }

    /// Before a record is checked against its schema: with room armed,
    /// reserve and release `needed()` (`None`: nothing more is needed).
    /// False when it does not fit: skip the check.
    pub(crate) fn schema_fits(needed: impl FnOnce() -> Option<usize>) -> bool {
        match SCHEMA.with(Cell::get) {
            Schema::Off => true,
            Schema::Faulted(_) => false,
            Schema::Armed => {
                let Some(bytes) = needed() else {
                    return true;
                };
                let mut reserved = Vec::<u8>::new();
                if reserved.try_reserve_exact(bytes).is_ok() {
                    crate::room_mark::reserved(bytes);
                    true
                } else {
                    SCHEMA.with(|s| s.set(Schema::Faulted(bytes)));
                    false
                }
            }
        }
    }
}

/// The room for checking `record` ([`room::SchemaRoom`]): for any record,
/// [`room::PER_CHECK_NODE`] a node; for one that fails its schema,
/// [`room::PER_SCHEMA_NODE`] more.
pub(crate) fn check_room(record: &Value) -> usize {
    let (nodes, text) = record_size(record);
    room::FIXED
        .saturating_add(nodes.saturating_mul(room::PER_CHECK_NODE))
        .saturating_add(text.saturating_mul(room::PER_CHECK_TEXT_BYTE))
        .saturating_add(escaped_room(record))
}

/// The room for what a message that quotes `record`'s texts escapes: each
/// byte a `repr` adds to a text ([`room::PER_ESCAPED_BYTE`]). Nothing for
/// a text that is quoted as it is, whose own bytes the caller charges.
pub(crate) fn escaped_room(record: &Value) -> usize {
    fn added(value: &Value) -> usize {
        let of = |items: &mut dyn Iterator<Item = usize>| items.fold(0, usize::saturating_add);
        match value {
            Value::String(s) => crate::yaml::escapes_len(s),
            Value::Array(items) => of(&mut items.iter().map(added)),
            Value::Object(entries) => of(&mut entries
                .iter()
                .map(|(key, v)| crate::yaml::escapes_len(key).saturating_add(added(v)))),
            Value::Number(_) | Value::Null | Value::Bool(_) => 0,
        }
    }
    added(record).saturating_mul(room::PER_ESCAPED_BYTE)
}

/// The room for checking a record against its schema when it fails it
/// ([`room::SchemaRoom`]), by the nodes the schema checks and the record's
/// text (`schema::validate_record` counts them).
pub(crate) fn schema_room(nodes: usize, text: usize) -> usize {
    room::FIXED
        .saturating_add(nodes.saturating_mul(room::PER_SCHEMA_NODE))
        .saturating_add(text.saturating_mul(room::PER_SCHEMA_TEXT_BYTE))
}

/// The nodes of `record`, counted as [`count_nodes`] counts them, and its
/// text (strings, keys and the digits numbers are written out with).
/// Counted by recursion (no allocation; the depth is bounded by
/// `yaml_depth`, as the parser's own).
pub(crate) fn record_size(record: &Value) -> (usize, usize) {
    fn count(value: &Value, nodes: &mut usize, text: &mut usize) {
        *nodes = nodes.saturating_add(1);
        match value {
            Value::String(s) => *text = text.saturating_add(s.len()),
            Value::Number(n) => {
                // The mantissa too: nothing else charges its digits.
                *text = text.saturating_add(n.text_bytes_bound().saturating_add(32));
            }
            Value::Array(items) => items.iter().for_each(|v| count(v, nodes, text)),
            Value::Object(entries) => {
                for (key, v) in entries {
                    *nodes = nodes.saturating_add(1);
                    *text = text.saturating_add(key.len());
                    count(v, nodes, text);
                }
            }
            Value::Null | Value::Bool(_) => {}
        }
    }
    let (mut nodes, mut text) = (0usize, 0usize);
    count(record, &mut nodes, &mut text);
    (nodes, text)
}

/// The number of YAML nodes in `value` (each scalar, sequence and mapping,
/// and each mapping key), and the zeros its numbers' exponents expand to
/// ([`room::PER_EXPONENT_DIGIT`]; the callers charge the mantissas with the
/// header's or the metadata's bytes).
fn count_nodes(value: &Value) -> (usize, usize) {
    let mut count = 0usize;
    let mut expansion = 0usize;
    let mut stack = vec![value];
    while let Some(v) = stack.pop() {
        count += 1;
        match v {
            Value::Number(n) => expansion = expansion.saturating_add(n.canonical_zeros()),
            Value::Array(items) => stack.extend(items.iter()),
            Value::Object(entries) => {
                count += entries.len();
                stack.extend(entries.iter().map(|(_, v)| v));
            }
            _ => {}
        }
    }
    (count, expansion)
}

/// An upper estimate of the YAML nodes in `text`, without parsing: each
/// node but the first is introduced by a line break, `,`, `:`, `-`, `?`,
/// `[` or `{` (a mapping key and its value by one `:`), so at most twice
/// their count plus two. An alias can repeat a subtree, so text with one
/// is charged `limit`: an alias is a `*` and an anchor a `&` where a token
/// starts (at the text's or a line's start, or after a blank, `,`, `:`,
/// `[`, `{`, `-` or `?`) followed by a name character, and text is charged
/// only when it has both (review of #315: a `*` in a description, such as
/// `*E. coli*`, charged a small header the whole limit).
///
/// Also the digits its numbers' exponents expand to ([`NodeCount`]).
fn text_estimate(text: &[u8], limit: usize) -> (usize, usize) {
    let mut count = NodeCount::default();
    count.feed(text);
    (count.estimate(limit), count.expansion(limit))
}

/// The room for reading metadata `text` whole, and holding its record.
fn metadata_text_room(text: &[u8], node_limit: usize) -> usize {
    let (nodes, expansion) = text_estimate(text, node_limit);
    room::FIXED
        .saturating_add(text.len().saturating_mul(room::PER_METADATA_BYTE))
        .saturating_add(nodes.saturating_mul(room::PER_NODE))
        .saturating_add(expansion.saturating_mul(room::PER_EXPONENT_DIGIT))
}

/// [`metadata_text_room`] for the YAML reader.
pub(crate) fn text_room(text: &str, node_limit: u64) -> usize {
    metadata_text_room(
        text.as_bytes(),
        usize::try_from(node_limit).unwrap_or(usize::MAX),
    )
}

/// [`text_estimate`] over text that arrives in pieces (an inflating pass),
/// and the expansion of exponent numbers: a number written with an
/// exponent (`1.5e300`) is held in exact positional notation while the
/// record is checked against the schema (up to 1,000 digits), so it is
/// charged for those digits ([`room::PER_EXPONENT_DIGIT`] each), however
/// short its text (review of #305).
///
/// Only a whole token that reads as a number counts (YAML 1.2 core and
/// JSON: `[-+]?(\.[0-9]+|[0-9]+(\.[0-9]*)?)[eE][-+]?[0-9]+`, so `1.e+300`
/// too; review of #308), and only where a value can start: at the text's
/// or a line's start or after `:`, `,`, `[`, `{`, `-` or `?` (blanks
/// between). So text in a quoted scalar or a comment (`"1e999x"`,
/// `# 1e999 1e999`) and tokens such as `1e999x` or `0x1e5` cost nothing,
/// with no quote tracking that a stray quote could throw off. The number
/// is normalized (its fraction's length taken from the exponent, trailing
/// zeros stripped), which moves the exponent by at most the token's
/// mantissa digits. So a number is charged its written exponent's size
/// plus those digits, at most 1,000 (all `Number::canonical` writes out),
/// and costs nothing only when the written exponent is past 1,000 by more
/// than those digits: `10000e-1004`, held as `1e-1000`, is charged
/// (re-review of #308). Each number is a node, so the expansion is at most 1,000 digits
/// per node of [`NodeCount::estimate`].
#[derive(Default)]
struct NodeCount {
    delimiters: usize,
    /// Whether an anchor (`&name`) and an alias (`*name`) were seen where
    /// a token starts.
    anchor: bool,
    alias: bool,
    /// The byte before the current one, if any, and a `&` or `*` that
    /// started a token, until the next byte says whether a name follows.
    prev: Option<u8>,
    pending: Option<u8>,
    /// Digits that exponents expand to.
    expansion: usize,
    token: Token,
    /// The current token's mantissa digits (integer and fraction).
    mantissa: usize,
    /// The last byte other than a blank (space or tab), if any.
    last: Option<u8>,
}

/// Where the scan is in the current token.
#[derive(Default, Clone, Copy, PartialEq)]
enum Token {
    /// Between tokens.
    #[default]
    Between,
    /// A number so far: its sign, integer digits, point (after digits or
    /// alone), fraction digits, exponent marker, exponent sign, exponent
    /// value (saturating).
    Sign,
    Integer,
    Point,
    PointOnly,
    Fraction,
    Marker,
    ExponentSign,
    Exponent(usize),
    /// A token that is not a number, or not where a value starts.
    Other,
}

/// The most digits a number's exact text is written with (`Number::canonical`).
const CANONICAL_DIGITS: usize = 1000;

/// Bytes that end a token.
fn ends_token(b: u8) -> bool {
    matches!(
        b,
        b' ' | b'\t' | b'\n' | b'\r' | b',' | b':' | b'[' | b']' | b'{' | b'}'
    )
}

impl NodeCount {
    fn feed(&mut self, text: &[u8]) {
        for &b in text {
            self.token = self.step(b);
            if !matches!(b, b' ' | b'\t') {
                self.last = Some(b);
            }
            match b {
                b'\n' | b'\r' | b',' | b':' | b'-' | b'?' | b'[' | b'{' => self.delimiters += 1,
                _ => {}
            }
            if let Some(sigil) = self.pending.take() {
                let name = !matches!(
                    b,
                    b' ' | b'\t' | b'\n' | b'\r' | b',' | b'[' | b']' | b'{' | b'}'
                );
                if name && sigil == b'&' {
                    self.anchor = true;
                } else if name {
                    self.alias = true;
                }
            }
            let token_start = matches!(
                self.prev,
                None | Some(b' ' | b'\t' | b'\n' | b'\r' | b',' | b':' | b'[' | b'{' | b'-' | b'?')
            );
            if token_start && matches!(b, b'&' | b'*') {
                self.pending = Some(b);
            }
            self.prev = Some(b);
        }
    }

    /// Whether the text has both an anchor and an alias.
    fn aliased(&self) -> bool {
        self.anchor && self.alias
    }

    /// The token state after `b`.
    fn step(&mut self, b: u8) -> Token {
        let digit = b.is_ascii_digit();
        if ends_token(b) {
            if let Token::Exponent(e) = self.token {
                self.charge(e);
            }
            self.mantissa = 0;
            return Token::Between;
        }
        let next = match (self.token, b) {
            (Token::Between, _)
                if !matches!(
                    self.last,
                    None | Some(b'\n' | b'\r' | b':' | b',' | b'[' | b'{' | b'-' | b'?')
                ) =>
            {
                Token::Other
            }
            (Token::Between, b'-' | b'+') => Token::Sign,
            (Token::Between | Token::Sign, b'.') => Token::PointOnly,
            (Token::Between | Token::Sign | Token::Integer, _) if digit => Token::Integer,
            (Token::Integer, b'.') => Token::Point,
            (Token::Point | Token::Fraction | Token::PointOnly, _) if digit => Token::Fraction,
            (Token::Integer | Token::Point | Token::Fraction, b'e' | b'E') => Token::Marker,
            (Token::Marker, b'-' | b'+') => Token::ExponentSign,
            (Token::Marker | Token::ExponentSign, _) if digit => {
                Token::Exponent(usize::from(b - b'0'))
            }
            (Token::Exponent(e), _) if digit => {
                Token::Exponent(e.saturating_mul(10).saturating_add(usize::from(b - b'0')))
            }
            _ => Token::Other,
        };
        if digit && matches!(next, Token::Integer | Token::Fraction) {
            self.mantissa = self.mantissa.saturating_add(1);
        }
        next
    }

    /// The digits a number with this written exponent may expand to.
    fn digits(&self, exponent: usize) -> usize {
        if exponent > CANONICAL_DIGITS.saturating_add(self.mantissa) {
            0
        } else {
            exponent.saturating_add(self.mantissa).min(CANONICAL_DIGITS)
        }
    }

    fn charge(&mut self, exponent: usize) {
        self.expansion = self.expansion.saturating_add(self.digits(exponent));
    }

    fn estimate(&self, limit: usize) -> usize {
        if self.aliased() {
            return limit;
        }
        self.delimiters
            .saturating_mul(2)
            .saturating_add(2)
            .min(limit)
    }

    /// The exponents' digits (the token the text may end in included), at
    /// most 1,000 per node of [`NodeCount::estimate`] up to `limit`.
    fn expansion(&self, limit: usize) -> usize {
        let pending = match self.token {
            Token::Exponent(e) => self.digits(e),
            _ => 0,
        };
        self.expansion
            .saturating_add(pending)
            .min(self.estimate(limit).saturating_mul(CANONICAL_DIGITS))
    }
}

/// The size of gzip `input` decompressed, counted up to one byte past
/// `limit`, and the [`text_estimate`] and exponent expansion
/// ([`NodeCount`]) of the text up to `limit`, by an
/// inflating pass that keeps nothing (review of #305: the compressed bytes
/// say nothing of either). An invalid stream is counted to where it fails,
/// where reading it fails too.
/// Fails when the decoder's memory cannot be had (Tools#310).
fn inflated_estimate(
    input: &[u8],
    limit: usize,
    node_limit: usize,
) -> Result<(usize, usize, usize), DecoderMemory> {
    let mut seen = 0usize;
    let mut count = NodeCount::default();
    let mut decoder = crate::gzip::Decoder::try_new()?;
    let _ = decoder.push(input, &mut |piece: &[u8]| {
        let within = piece.len().min(limit.saturating_sub(seen));
        count.feed(&piece[..within]);
        seen = seen.saturating_add(piece.len());
        if seen > limit {
            // Past the limit, reading stops: no need to inflate the rest.
            return Err(());
        }
        Ok(())
    });
    Ok((
        seen,
        count.estimate(node_limit),
        count.expansion(node_limit),
    ))
}

/// An upper estimate of the FHR header block in a plain sequence file,
/// without allocating: the prefixed lines in the framer's header phase, up
/// to `cap` bytes; their size, their [`text_estimate`] and their exponent
/// expansion ([`NodeCount`]). See [`HeaderScan`].
fn header_estimate(
    kind: Kind,
    input: &[u8],
    cap: usize,
    node_limit: usize,
) -> (usize, usize, usize) {
    let mut scan = HeaderScan::new(kind, cap, node_limit, None);
    scan.feed(input);
    scan.finish()
}

/// [`header_estimate`] of a gzip sequence file, by an inflating pass that
/// keeps nothing and stops where the header phase ends, or past
/// [`INFLATED_SCAN_BOUND`] bytes of other lines in it. Fails when the
/// decoder's memory cannot be had (Tools#310).
fn inflated_header_estimate(
    kind: Kind,
    input: &[u8],
    cap: usize,
    node_limit: usize,
) -> Result<(usize, usize, usize), DecoderMemory> {
    let mut scan = HeaderScan::new(kind, cap, node_limit, Some(INFLATED_SCAN_BOUND));
    let mut decoder = crate::gzip::Decoder::try_new()?;
    let _ = decoder.push(input, &mut |piece: &[u8]| {
        if scan.feed(piece) { Ok(()) } else { Err(()) }
    });
    Ok(scan.finish())
}

/// The scan of [`header_estimate`], fed in pieces. The phase ends as the
/// framer ends it: in FASTA at the first `>` line (any other line, a stray
/// first line included, keeps it open; review of #305), in GFA and GFF3 at
/// the first line that is neither a comment nor blank (GFF3's line 1
/// aside; a blank line is one of Python's whitespace bytes only, as the
/// framer judges it). Lines end at a CR or an LF.
///
/// An inflating pass stops after `bound` bytes of lines in the header phase
/// that are not header lines (comments, pragmas, a FASTA's stray lines,
/// which can go on without end), so that it does not decompress the rest
/// of a large file (review of #308). Then what is past it is unknown, and
/// both limits and the most exponent expansion are charged. A plain scan
/// keeps nothing and has no bound (re-review of #308: comments do not
/// raise its cost).
struct HeaderScan {
    kind: Kind,
    cap: usize,
    node_limit: usize,
    total: usize,
    nodes: usize,
    expansion: usize,
    /// Lines ended so far.
    lines: usize,
    /// The current line's first bytes (up to the prefix's length).
    head: [u8; 2],
    head_len: usize,
    /// The current line's length so far.
    length: usize,
    /// Whether the current line holds anything but ASCII whitespace.
    text: bool,
    /// The current line's count, from after its prefix, when it is a
    /// header line.
    count: NodeCount,
    /// Whether a header line so far had an anchor, and one an alias: the
    /// header is one YAML text, so they may be on different lines.
    anchor: bool,
    alias: bool,
    done: bool,
    /// The most bytes of other lines to scan, the bytes of other lines
    /// scanned, and whether the scan stopped at the bound.
    bound: Option<usize>,
    other: usize,
    bounded: bool,
}

/// The bytes of lines other than header lines that an inflating header
/// scan reads in the header phase before it stops ([`HeaderScan`]).
const INFLATED_SCAN_BOUND: usize = 64 << 20;

impl HeaderScan {
    fn new(kind: Kind, cap: usize, node_limit: usize, bound: Option<usize>) -> HeaderScan {
        HeaderScan {
            kind,
            cap,
            node_limit,
            total: 0,
            nodes: 0,
            expansion: 0,
            lines: 0,
            head: [0; 2],
            head_len: 0,
            length: 0,
            text: false,
            count: NodeCount::default(),
            anchor: false,
            alias: false,
            done: false,
            bound,
            other: 0,
            bounded: false,
        }
    }

    /// Whether the line so far starts with the prefix.
    fn is_header(&self) -> bool {
        self.head_len == 2 && self.head == *self.kind.prefix()
    }

    /// Feed `data`; false once the scan has ended.
    fn feed(&mut self, data: &[u8]) -> bool {
        for &b in data {
            if self.done {
                return false;
            }
            if let Some(bound) = self.bound {
                // A line is counted as other until its prefix is seen.
                if !self.is_header() {
                    self.other += 1;
                    if self.other > bound {
                        self.bounded = true;
                        self.done = true;
                        return false;
                    }
                }
            }
            if self.head_len < 2 && b != b'\n' && b != b'\r' {
                self.head[self.head_len] = b;
                self.head_len += 1;
                if self.head_len == 1 && self.kind == Kind::Fasta && b == b'>' {
                    self.done = true;
                    return false;
                }
            } else if self.is_header() {
                self.count.feed(&[b]);
            }
            self.length += 1;
            self.text |= !crate::framing::is_py_space(b);
            if b == b'\n' || b == b'\r' {
                self.end_line();
            }
        }
        !self.done
    }

    fn end_line(&mut self) {
        if self.is_header() {
            self.anchor |= self.count.anchor;
            self.alias |= self.count.alias;
            self.total = self.total.saturating_add(self.length);
            self.nodes = self
                .nodes
                .saturating_add(self.count.estimate(self.node_limit));
            self.expansion = self
                .expansion
                .saturating_add(self.count.expansion(self.node_limit));
            if self.total >= self.cap {
                self.done = true;
            }
        } else if self.kind != Kind::Fasta
            && !(self.head_len > 0 && self.head[0] == self.kind.prefix()[0]
                || !self.text
                || (self.kind == Kind::Gff3 && self.lines == 0))
        {
            self.done = true;
        }
        self.lines += 1;
        self.head_len = 0;
        self.length = 0;
        self.text = false;
        self.count = NodeCount::default();
    }

    fn finish(mut self) -> (usize, usize, usize) {
        if self.bounded {
            return (
                self.cap,
                self.node_limit,
                self.node_limit.saturating_mul(CANONICAL_DIGITS),
            );
        }
        if !self.done && self.length > 0 {
            self.end_line();
        }
        let nodes = if self.anchor && self.alias {
            self.node_limit
        } else {
            self.nodes.min(self.node_limit)
        };
        (
            self.total.min(self.cap),
            nodes,
            self.expansion.min(nodes.saturating_mul(CANONICAL_DIGITS)),
        )
    }
}

/// [`CombineError::OutOfMemory`] for a schema check whose room
/// ([`room::SchemaRoom`]) did not fit.
pub(crate) fn schema_out_of_memory(bytes: usize, what: &str) -> CombineError {
    CombineError::OutOfMemory(format!(
        "memory ran out reserving room to check {what} ({bytes} bytes); use a host with more \
         memory"
    ))
}

/// Reserve `bytes` and release them at once (see [`room`]).
pub(crate) fn reserve_room(bytes: usize, what: &str) -> Result<(), CombineError> {
    if !room::RESERVED {
        return Ok(());
    }
    let mut reserved = Vec::<u8>::new();
    if reserved.try_reserve_exact(bytes).is_err() {
        return Err(CombineError::OutOfMemory(format!(
            "memory ran out reserving room to {what} ({bytes} bytes); use a host with more memory"
        )));
    }
    crate::room_mark::reserved(bytes);
    Ok(())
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
        let refuse = |target: &Path, meta: &std::fs::Metadata| -> Result<(), CombineError> {
            if sources.iter().any(|(p, m)| same_file(p, m, target, meta)) {
                return Err(invalid(
                    "Output must differ from the input files".to_owned(),
                ));
            }
            Ok(())
        };
        let target = if descriptor_path(output) {
            // A redirected stream (/dev/stdout, /dev/fd/N, /proc/self/fd/N):
            // written in place, never replaced, even when it is a regular file.
            if let Ok(meta) = std::fs::metadata(output) {
                refuse(output, &meta)?;
            }
            // Opened before the sequence is read: a descriptor other than
            // standard output or error is refused (see `open_descriptor`).
            Target::Descriptor(open_descriptor(output)?)
        } else {
            match std::fs::metadata(output) {
                Ok(meta) if !meta.is_file() => {
                    refuse(output, &meta)?;
                    Target::InPlace(output.to_path_buf())
                }
                Ok(_) => replace_target(output, &refuse)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    replace_target(output, &refuse)?
                }
                // Not statable for another reason (permissions, or a Windows
                // device name such as NUL): report it rather than guess.
                Err(e) => return Err(e.into()),
            }
        };
        let first = self.combine_first_pass(record, sequence, container)?;
        let output_bytes = match target {
            Target::Descriptor(mut file) => {
                self.combine_second_pass(&first, sequence, &mut file)?
            }
            Target::InPlace(path) => {
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .open(&path)
                    .map_err(|e| EngineError::io_at(&path, &e))?;
                self.combine_second_pass(&first, sequence, &mut file)?
            }
            Target::Replace { resolved, existing } => {
                self.combine_replace(&first, sequence, &resolved, existing.as_ref())?
            }
        };
        Ok(first.summary(output_bytes))
    }

    /// Replace a regular or missing output through a temporary file beside
    /// it. When the directory is not writable but the existing output is,
    /// it is written in place instead, as `strip_path` does (that one case
    /// is not all-or-nothing).
    fn combine_replace(
        &self,
        first: &FirstPass,
        sequence: &Path,
        resolved: &Path,
        existing: Option<&std::fs::Metadata>,
    ) -> Result<u64, CombineError> {
        let (temporary, file) = match temporary_beside(resolved) {
            Ok(created) => created,
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && existing.is_some() => {
                let file = std::fs::OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(resolved)
                    .map_err(|e| EngineError::io_at(resolved, &e))?;
                let mut writer = std::io::BufWriter::new(file);
                let written = self.combine_second_pass(first, sequence, &mut writer)?;
                writer
                    .into_inner()
                    .map_err(|e| e.into_error())?
                    .sync_all()?;
                return Ok(written);
            }
            Err(e) => return Err(e.into()),
        };
        let cleanup = Cleanup(Some(temporary.clone()));
        if let Some(meta) = existing {
            file.set_permissions(meta.permissions())?;
        }
        let mut writer = std::io::BufWriter::new(file);
        let written = self.combine_second_pass(first, sequence, &mut writer)?;
        let file = writer.into_inner().map_err(|e| e.into_error())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&temporary, resolved)?;
        cleanup.disarm();
        Ok(written)
    }
}

/// Where a path combine writes.
enum Target {
    /// Standard output or error, through a duplicate of the descriptor.
    Descriptor(std::fs::File),
    /// An existing non-regular file (a device or FIFO), written in place.
    InPlace(std::path::PathBuf),
    /// A regular or missing file (symbolic links followed), replaced.
    Replace {
        resolved: std::path::PathBuf,
        existing: Option<std::fs::Metadata>,
    },
}

fn replace_target(
    output: &Path,
    refuse: &dyn Fn(&Path, &std::fs::Metadata) -> Result<(), CombineError>,
) -> Result<Target, CombineError> {
    let resolved = resolve_symlinks(output)?;
    let existing = match std::fs::metadata(&resolved) {
        Ok(meta) => Some(meta),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.into()),
    };
    if let Some(meta) = &existing {
        refuse(&resolved, meta)?;
        if !meta.is_file() {
            return Ok(Target::InPlace(resolved));
        }
    }
    Ok(Target::Replace { resolved, existing })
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

/// What pass 1 of a combine leaves for pass 2.
pub(crate) struct FirstPass {
    stamp: Arc<Stamp>,
    keys: std::collections::hash_map::RandomState,
    seen: (u64, u64),
    checksum: String,
    header: Vec<u8>,
    warnings: Vec<Diagnostic>,
}

impl FirstPass {
    fn summary(self, output_bytes: u64) -> CombineSummary {
        CombineSummary {
            checksum: self.checksum,
            header_type: self.stamp.header_type.clone(),
            output_bytes,
            warnings: self.warnings,
        }
    }
}

fn invalid(message: String) -> CombineError {
    CombineError::Engine(EngineError::InvalidArgument { message })
}

/// The error when pass 2 did not read the bytes pass 1 hashed: `sequence`
/// is the path read twice, `None` for a [`CombineStream`] (whose host fed
/// both passes).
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
fn read_chunks(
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
fn stream_out_of_memory() -> CombineError {
    CombineError::OutOfMemory(
        "memory ran out combining in chunks (the header block, the GFF3 version line or the \
         output of one call); use a host with more memory"
            .to_owned(),
    )
}

/// The diagnostic of a GFF3 lead that is not a version line
/// ([`split_lead`]'s).
fn bad_version_line() -> CombineError {
    rejected(Diagnostic::new(
        Code::G1BadVersionLine,
        "GFF3 must begin with ##gff-version 3, optionally with a .x.y version \
         (FAIR-bioHeaders-Specification docs/FHGFF3.md G1)",
    ))
}

/// What the dry run of an in-memory combine's strip measured
/// ([`Engine::measure_sequence`]; spec 017 T087).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Measured {
    /// The stripped payload's exact size.
    payload: usize,
    /// The removed header lines' bytes.
    header: usize,
    /// GFF3 only: the payload's line 1 (its lead), up to and including its
    /// first CR or LF, as [`Engine::lead_room`] counts a plain input's.
    first_line: usize,
}

/// The dry run's sink: for GFF3 it follows the payload's line 1
/// ([`LeadCheck`]), and keeps it only while it is a version line that has
/// not ended (at most what the framer lets through: `header_bytes` + 2
/// bytes and one decoder piece), for the rejection of a payload that is
/// that one line ([`Engine::measure_sequence`]). It keeps nothing else.
struct LeadSink {
    lead: Option<LeadCheck>,
    unended: Vec<u8>,
    /// Whether `unended` could not grow.
    out_of_memory: bool,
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
struct LeadCheck {
    state: LeadState,
    /// Line 1's length so far, its CR or LF included once seen.
    length: usize,
    ended: bool,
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
    fn feed(&mut self, data: &[u8]) {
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

    fn is_version_line(&self) -> bool {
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
struct Pass<W> {
    stamp: Arc<Stamp>,
    lead: Vec<u8>,
    /// The most lead bytes kept, whether more came, and whether the last
    /// lead byte was a CR (whose LF may follow in the next piece).
    lead_cap: usize,
    lead_overlong: bool,
    lead_cr: bool,
    lead_done: bool,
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
struct HashPass {
    pump: StripPump<Pass<std::io::Sink>>,
    keys: std::collections::hash_map::RandomState,
}

impl HashPass {
    fn new(stamp: Arc<Stamp>, fallible: bool) -> Result<HashPass, CombineError> {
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
    fn push(&mut self, chunk: Option<&[u8]>) -> Result<(), CombineError> {
        self.pump
            .push_input(chunk)
            .map_err(|e| classify(&mut self.pump, e))
    }

    /// The lead kept so far.
    fn lead_len(&mut self) -> usize {
        self.pump.writer_mut().lead.len()
    }

    /// Whether the checksum stream has its header (the lead is known).
    fn started(&mut self) -> bool {
        self.pump.writer_mut().lead_done
    }

    /// End of input: the checksum, the final header and its validation.
    fn finish(mut self) -> Result<FirstPass, CombineError> {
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
struct WritePass<W: Write> {
    pump: StripPump<Pass<W>>,
}

impl<W: Write> WritePass<W> {
    fn new(first: &FirstPass, writer: W, fallible: bool) -> Result<WritePass<W>, CombineError> {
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

    fn push(&mut self, chunk: Option<&[u8]>) -> Result<(), CombineError> {
        self.pump
            .push_input(chunk)
            .map_err(|e| classify(&mut self.pump, e))
    }

    /// End of input: the bytes written, once the stripped stream is known
    /// to be pass 1's (`sequence` names it in the error).
    fn finish(&mut self, first: &FirstPass, sequence: Option<&Path>) -> Result<u64, CombineError> {
        self.push(None)?;
        let pass = self.pump.writer_mut();
        let written = pass.finish_writing()?;
        if pass.seen() != first.seen {
            return Err(changed(sequence));
        }
        Ok(written)
    }

    fn writer(&mut self) -> &mut W {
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
    fn push_out(&mut self, chunk: Option<&[u8]>) -> Result<(), CombineError> {
        let pushed = self.push(chunk);
        self.out_of_memory(pushed)
    }

    /// [`WritePass::finish`], as [`WritePass::push_out`].
    fn finish_out(&mut self, first: &FirstPass) -> Result<u64, CombineError> {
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
struct OutputBuffer {
    bytes: Vec<u8>,
    out_of_memory: bool,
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
    fn stream_header_room(&self, stamp: &Stamp) -> usize {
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static BETWEEN: RefCell<Option<Box<dyn FnMut()>>> = RefCell::new(None);
    }

    /// Runs the test's hook between the two reads of the sequence.
    pub(super) fn between_passes() {
        BETWEEN.with(|hook| {
            if let Some(f) = hook.borrow_mut().as_mut() {
                f();
            }
        });
    }

    fn record(engine: &Engine) -> Value {
        let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/example.fhr.fasta");
        engine
            .read_metadata(Container::Fasta, &std::fs::read(example).unwrap())
            .unwrap()
    }

    /// The pass-2 check relies on one property of std's `DefaultHasher`
    /// (whose algorithm std leaves unspecified): with the same keys, the
    /// digest of a byte stream does not depend on how the stream is split
    /// into writes. The strip stage may hand the two passes different
    /// chunks, so this canary fails if a std change ever breaks it.
    #[test]
    fn digest_is_chunk_boundary_invariant() {
        use std::hash::{BuildHasher, Hasher};
        let keys = std::collections::hash_map::RandomState::new();
        let data: Vec<u8> = (0..20_000u32).map(|i| (i * 31 % 251) as u8).collect();
        let digest = |size: usize| {
            let mut h = keys.build_hasher();
            for chunk in data.chunks(size) {
                h.write(chunk);
            }
            h.finish()
        };
        let whole = digest(data.len());
        for size in [1, 2, 3, 7, 8, 9, 63, 64, 65, 4096, 19_999] {
            assert_eq!(digest(size), whole, "chunks of {size}");
        }
        // Irregular splits too.
        let mut h = keys.build_hasher();
        let (mut at, mut step) = (0, 1);
        while at < data.len() {
            let end = (at + step).min(data.len());
            h.write(&data[at..end]);
            at = end;
            step = step * 3 % 97 + 1;
        }
        assert_eq!(h.finish(), whole);
        // A one-byte change changes it.
        let mut changed = data.clone();
        changed[10_000] ^= 1;
        let mut h = keys.build_hasher();
        h.write(&changed);
        assert_ne!(h.finish(), whole);
    }

    /// The sequence is read twice; when it changes between the reads, the
    /// checksum from the first read would not match the bytes the second
    /// read writes, so combine fails and leaves the output untouched.
    #[test]
    fn input_changed_between_passes_is_refused() {
        let engine = Engine::new().unwrap();
        let record = record(&engine);
        let dir = std::env::temp_dir().join(format!("fh-combine-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sequence = dir.join("seq.fasta");
        let out = dir.join("out.fasta");
        let run = |change: Option<&'static [u8]>| {
            std::fs::write(&sequence, b">s\nACGT\n").unwrap();
            let target = sequence.clone();
            BETWEEN.with(|hook| {
                *hook.borrow_mut() = change.map(|bytes| {
                    Box::new(move || std::fs::write(&target, bytes).unwrap()) as Box<dyn FnMut()>
                });
            });
            let result = engine.combine_path(&record, &sequence, Container::Fasta, &out, &[]);
            BETWEEN.with(|hook| *hook.borrow_mut() = None);
            result
        };
        // Unchanged (rewritten with the same bytes): accepted.
        let summary = run(Some(b">s\nACGT\n")).unwrap();
        let expected = engine
            .combine_value(&record, b">s\nACGT\n", Container::Fasta)
            .unwrap();
        assert_eq!(summary.checksum, expected.checksum);
        assert_eq!(std::fs::read(&out).unwrap(), expected.output);
        // Changed, same length or not: refused, output and directory as before.
        for changed in [&b">s\nACGA\n"[..], b">s\nACGTT\n", b">s\n"] {
            let changed: &'static [u8] = changed;
            match run(Some(changed)) {
                Err(CombineError::Engine(EngineError::InvalidArgument { message })) => {
                    assert!(message.contains("changed while combining"), "{message}")
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(std::fs::read(&out).unwrap(), expected.output);
            let mut names: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            names.sort();
            assert_eq!(names, ["out.fasta", "seq.fasta"]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn gzip(data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    /// `record` with `key` set to `value` (last).
    fn with(record: &Value, key: &str, value: Value) -> Value {
        let Value::Object(items) = record else {
            unreachable!()
        };
        let mut items = items.clone();
        items.push((key.to_owned(), value));
        Value::Object(items)
    }

    fn bgzf(data: &[u8], block: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for piece in data.chunks(block).chain(std::iter::once(&[][..])) {
            out.extend_from_slice(&gzip(piece));
        }
        out
    }

    fn fhgff3_record(engine: &Engine) -> Value {
        let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/r4-current/fhgff3/annotation.fhgff3.gff3");
        engine
            .read_metadata(Container::Gff3, &std::fs::read(example).unwrap())
            .unwrap()
    }

    /// `input` plain, gzip and BGZF (blocks of 65,280 and of 1,000 bytes).
    fn transports(input: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("plain", input.to_vec()),
            ("gzip", gzip(input)),
            ("bgzf", bgzf(input, 65_280)),
            ("small blocks", bgzf(input, 1_000)),
        ]
    }

    fn outcome(result: Result<Combined, CombineError>) -> String {
        match result {
            Ok(c) => format!("written {} {}", c.checksum, c.output.len()),
            Err(CombineError::Rejected(d)) => format!("rejected {}", d.code),
            Err(CombineError::OutOfMemory(m)) => format!("out of memory: {m}"),
            Err(CombineError::Engine(e)) => format!("failed {e}"),
        }
    }

    /// The payload's line 1 judged as it passes ([`LeadCheck`]) is
    /// [`split_lead`]'s verdict, and its length the plain input's count
    /// ([`Engine::lead_room`]), however the bytes are split.
    #[test]
    fn the_lead_check_is_split_lead_s_verdict_however_split() {
        let lines: &[&[u8]] = &[
            b"##gff-version 3",
            b"##gff-version 3.1.26",
            b"##gff-version 3.1.26 \t ",
            b"##gff-version 3 \t",
            b"##gff-version 3.1",
            b"##gff-version 3.1.",
            b"##gff-version 3.",
            b"##gff-version 3..1",
            b"##gff-version 3.a.1",
            b"##gff-version 3.1.2.3",
            b"##gff-version 3.1.2x",
            b"##gff-version 3 x",
            b"##gff-version 31",
            b"##gff-version 3\x0b",
            b" ##gff-version 3",
            b"##gff-version",
            b"##gff-version 2",
            b"#gff-version 3",
            b"chr1\t.\tgene",
            b"",
        ];
        let ends: &[&[u8]] = &[
            b"",
            b"\n",
            b"\r",
            b"\r\n",
            b"\nchr1\n",
            b"\r\nchr1\r\n",
            b"\rx",
        ];
        let mut checked = 0;
        for line in lines {
            for end in ends {
                let body = [*line, *end].concat();
                let expected = split_lead(&body).is_ok();
                let length = memchr::memchr2(b'\n', b'\r', &body).map_or(body.len(), |i| i + 1);
                for size in 1..=body.len().max(1) {
                    let mut lead = LeadCheck::default();
                    for piece in body.chunks(size) {
                        lead.feed(piece);
                    }
                    lead.feed(&[]);
                    assert_eq!(lead.is_version_line(), expected, "{body:?} in {size}s");
                    assert_eq!(lead.length, length, "{body:?} in {size}s");
                    checked += 1;
                }
            }
        }
        assert!(checked > 1_000, "{checked}");
    }

    /// Spec 017 T087 (Tools#314): the dry run measures what the strip
    /// gives (the payload's size, the header block's, the lead's), plain,
    /// gzip and BGZF.
    #[test]
    fn the_dry_run_measures_what_the_strip_gives() {
        let engine = Engine::new().unwrap();
        let fhr = record(&engine);
        let fhgff3 = fhgff3_record(&engine);
        let annotation = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/r4-current/fhgff3/annotation.fhgff3.gff3"),
        )
        .unwrap();
        let mut long_lead = b"##gff-version 3".to_vec();
        long_lead.resize(200_000, b' ');
        long_lead.extend_from_slice(b"\r\nchr1\t.\tgene\n");
        let example = std::fs::read(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../examples/example.fhr.fasta"),
        )
        .unwrap();
        for (what, record, container, input) in [
            ("fasta with a header", &fhr, Container::Fasta, example),
            ("fasta", &fhr, Container::Fasta, b">s\nACGT\n".to_vec()),
            ("gff3 with a header", &fhgff3, Container::Gff3, annotation),
            ("gff3, a long lead", &fhgff3, Container::Gff3, long_lead),
        ] {
            let (payload, summary) = engine.strip_bytes(container, &input).unwrap();
            let lead = if container == Container::Gff3 {
                memchr::memchr2(b'\n', b'\r', &payload).map_or(payload.len(), |i| i + 1)
            } else {
                0
            };
            let stamp = Stamp::new(&engine, record, container).unwrap();
            for (variant, sequence) in transports(&input) {
                let measured = engine
                    .measure_sequence(&stamp, &sequence, &Ok(Vec::new()))
                    .unwrap();
                assert_eq!(
                    measured,
                    Measured {
                        payload: payload.len(),
                        header: summary.header_bytes as usize,
                        first_line: lead,
                    },
                    "{what} {variant}"
                );
            }
        }
    }

    /// Spec 017 T087 (Tools#314): a sequence's rejection, a GFF3 line 1
    /// that is no version line and a header that cannot be written come
    /// before the output buffer is reserved, plain, gzip and BGZF: with
    /// the buffer's allocation failing, the answer is the one memory
    /// enough gives, not `OutOfMemory`. Before, a gzip sequence was
    /// inflated whole and the buffer reserved before anything was framed.
    #[test]
    fn a_rejection_comes_before_the_output_is_reserved() {
        // The record nested past the writer's depth needs a big stack in a
        // debug build.
        std::thread::Builder::new()
            .stack_size(256 << 20)
            .spawn(a_rejection_comes_before_the_output_is_reserved_on_a_big_stack)
            .unwrap()
            .join()
            .unwrap();
    }

    fn a_rejection_comes_before_the_output_is_reserved_on_a_big_stack() {
        let engine = Engine::new().unwrap();
        let fhr = record(&engine);
        let fhgff3 = fhgff3_record(&engine);
        let mut deep = Value::Null;
        for _ in 0..serialize::MAX_DEPTH + 5 {
            deep = Value::Array(vec![deep]);
        }
        let deep = with(&fhr, "deep", deep);
        let mut body = Vec::new();
        while body.len() < 1 << 20 {
            body.extend_from_slice(
                b"ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGT\n",
            );
        }
        let limit = format!(";~a: {}\n>s\n", "x".repeat(1_100_000));
        // (what, record, container, the sequence's first bytes, outcome).
        type Case<'a> = (&'a str, &'a Value, Container, &'a [u8], &'a str);
        let cases: [Case; 7] = [
            (
                "a BOM",
                &fhr,
                Container::Fasta,
                b"\xef\xbb\xbf>s\n",
                "rejected R7.byte-order-mark",
            ),
            (
                "a late header line",
                &fhr,
                Container::Fasta,
                b">s\nACGT\n;~late: 1\n",
                "rejected R10.late-header",
            ),
            (
                "a GFF3 header before its version line",
                &fhgff3,
                Container::Gff3,
                b"#~a: 1\n",
                "rejected G1.header-before-version-line",
            ),
            (
                "a header over its limit",
                &fhr,
                Container::Fasta,
                limit.as_bytes(),
                "rejected LIMIT.header-bytes",
            ),
            (
                "a GFF3 line 1 that is no version line",
                &fhgff3,
                Container::Gff3,
                b"chr1\t.\tgene\n",
                "rejected G1.bad-version-line",
            ),
            (
                "a header the writer refuses",
                &deep,
                Container::Fasta,
                b">s\n",
                "rejected LIMIT.yaml-depth",
            ),
            (
                "a clean sequence",
                &fhr,
                Container::Fasta,
                b">s\n",
                "out of memory",
            ),
        ];
        for (what, record, container, head, expected) in cases {
            let input = [head, &body[..]].concat();
            let mut late = input.clone();
            late.extend_from_slice(b";~late: 1\n");
            for (variant, sequence) in transports(&input) {
                let single = outcome(engine.combine_value(record, &sequence, container));
                let failing =
                    outcome(engine.combine_value_failing(record, &sequence, container, true));
                assert!(failing.starts_with(expected), "{what} {variant}: {failing}");
                if expected.starts_with("rejected") {
                    assert_eq!(failing, single, "{what} {variant}");
                } else {
                    assert!(single.starts_with("written"), "{what} {variant}: {single}");
                    assert!(
                        failing.contains("memory ran out holding the combined output in memory"),
                        "{failing}"
                    );
                }
            }
        }
        // Review of #328: a GFF3 payload that is one version line with no
        // line end passes the strip and the lead check, and the single pass
        // rejects it when the header is stamped onto that line: the dry run
        // gives that rejection before the buffer, the same one.
        for line in [
            &b"##gff-version 3"[..],
            b"##gff-version 3.1.26",
            b"##gff-version 3 \t",
        ] {
            let mut variants = transports(line);
            variants.push(("members of 4 bytes", bgzf(line, 4)));
            for (variant, sequence) in variants {
                let single = outcome(engine.combine_value(&fhgff3, &sequence, Container::Gff3));
                let failing = outcome(engine.combine_value_failing(
                    &fhgff3,
                    &sequence,
                    Container::Gff3,
                    true,
                ));
                assert_eq!(single, "rejected G1.bad-version-line", "{line:?} {variant}");
                assert_eq!(failing, single, "{line:?} {variant}");
                // The diagnostic itself (message, line) is the single pass's.
                let full = |fail| match engine.combine_value_failing(
                    &fhgff3,
                    &sequence,
                    Container::Gff3,
                    fail,
                ) {
                    Err(CombineError::Rejected(d)) => format!("{d:?}"),
                    other => panic!("{other:?}"),
                };
                assert_eq!(full(true), full(false), "{line:?} {variant}");
            }
        }
        // Compressed transport checks keep their verdicts: a truncated
        // stream and trailing garbage, with the buffer failing or not.
        let gz = gzip(&[&b">s\n"[..], &body].concat());
        for (what, sequence, code) in [
            (
                "truncated",
                gz[..gz.len() - 3].to_vec(),
                "rejected R1.gzip-truncated",
            ),
            (
                "cut in its data",
                gz[..gz.len() / 2].to_vec(),
                "rejected R1.gzip-truncated",
            ),
            (
                "trailing garbage",
                [&gz[..], b"junk"].concat(),
                "rejected R1.gzip-trailing-data",
            ),
        ] {
            let single = outcome(engine.combine_value(&fhr, &sequence, Container::Fasta));
            let failing =
                outcome(engine.combine_value_failing(&fhr, &sequence, Container::Fasta, true));
            assert_eq!(single, code, "{what}");
            assert_eq!(failing, code, "{what}");
        }
    }

    /// Review of #313 (m1): GFF3's line 1 grows by doubling capped at what
    /// is kept, so in a gzip input its peak is never past twice the cap; a
    /// plain input's arrives in one piece. Both are charged what main
    /// charged (twice line 1, the cap for gzip).
    #[test]
    fn gff3_line_one_room_is_at_most_twice_the_cap() {
        let engine = Engine::new().unwrap();
        let cap = engine.size_limit(LimitKind::HeaderBytes) + 2;
        let short = b"##gff-version 3\nchr1\t.\tgene\n";
        assert_eq!(engine.framer_room(Kind::Gff3, short), 2 * 16);
        let mut long = b"##gff-version 3".to_vec();
        long.resize(3 << 20, b'A');
        assert_eq!(engine.framer_room(Kind::Gff3, &long), 2 * cap);
        assert_eq!(
            engine.framer_room(Kind::Gff3, &gzip(&long)),
            3 * cap + 2 * cap
        );
    }

    /// Review of #305 (round 3, L-1): a FASTA whose first line is neither
    /// `;` nor `>` keeps the framer's header phase open, so the `;~` lines
    /// after it are header lines and are estimated as such.
    #[test]
    fn fasta_header_estimate_reads_past_a_stray_first_line() {
        let header = ";~a: 1\n;~b: [1, 2]\n";
        let plain = format!("{header}>s\nACGT\n");
        let junk = format!("ACGT junk first line\n{header}>s\nACGT\n");
        let (bytes, nodes, _) = header_estimate(Kind::Fasta, plain.as_bytes(), 1 << 20, 1000);
        assert_eq!(bytes, header.len());
        assert!(nodes > 0);
        assert_eq!(
            header_estimate(Kind::Fasta, junk.as_bytes(), 1 << 20, 1000),
            (bytes, nodes, 0)
        );
        // The same, inflated.
        assert_eq!(
            inflated_header_estimate(Kind::Fasta, &gzip(junk.as_bytes()), 1 << 20, 1000).unwrap(),
            (bytes, nodes, 0)
        );
        // The framer agrees: the stray line is data, the rest the header.
        let engine = Engine::new().unwrap();
        let (payload, _) = engine
            .strip_bytes(Container::Fasta, junk.as_bytes())
            .unwrap();
        assert_eq!(payload, b"ACGT junk first line\n>s\nACGT\n");
        // A `>` line still ends it.
        let late = format!(">s\nACGT\n{header}");
        assert_eq!(
            header_estimate(Kind::Fasta, late.as_bytes(), 1 << 20, 1000),
            (0, 0, 0)
        );
    }

    /// Review of #315 (L2): only an anchor and an alias where tokens start
    /// charge the node limit; a `*` or `&` in prose does not, and a header's
    /// anchor and alias may be on different lines.
    #[test]
    fn only_anchors_with_aliases_charge_the_limit() {
        let limit = 20_000;
        for prose in [
            "description: grown in *E. coli*, see *notes*\n",
            "a: x * y\nb: [p & q, 1]\n",
            "a: '&x'\nb: s*x\n",
            "a: & x\nb: * x\n",
        ] {
            assert!(text_estimate(prose.as_bytes(), limit).0 < 100, "{prose}");
        }
        for aliased in [
            "a: &x [1]\nb: *x\n",
            "a: !t &x 1\nb: [*x, *x]\n",
            "- &x 1\n- *x\n",
        ] {
            assert_eq!(
                text_estimate(aliased.as_bytes(), limit).0,
                limit,
                "{aliased}"
            );
        }
        let star = b";~description: *E. coli*\n;~genome: g\n>s\nACGT\n";
        assert!(header_estimate(Kind::Fasta, star, 1 << 20, limit).1 < 100);
        let split = b";~a: &x [1]\n;~genome: g\n;~b: *x\n>s\nACGT\n";
        assert_eq!(header_estimate(Kind::Fasta, split, 1 << 20, limit).1, limit);
    }

    /// Review of #305 (round 3, M-1): gzip metadata is measured by its
    /// decompressed text, not its compressed bytes: the size, the nodes,
    /// and an alias only when the text has one (a `*` byte in the
    /// compressed stream is not one).
    #[test]
    fn gzip_metadata_is_measured_decompressed() {
        let mut text = String::from("{");
        for i in 0..20_000 {
            text.push_str(&format!("\"k{i}\":{{\"a\":[1,2]}},"));
        }
        text.push_str("\"z\":0}");
        let limit = 1 << 30;
        let compressed = gzip(text.as_bytes());
        assert!(compressed.len() * 5 < text.len());
        assert_eq!(
            inflated_estimate(&compressed, limit, usize::MAX).unwrap(),
            (text.len(), text_estimate(text.as_bytes(), usize::MAX).0, 0)
        );
        // A `*` among the compressed bytes alone does not charge the limit.
        let mut seed = 0u32;
        let found = (0..2000).find_map(|_| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let small = format!("{{\"a\": \"{seed:x}{seed:o}\", \"b\": [1, 2, 3]}}");
            let z = gzip(small.as_bytes());
            z[10..].contains(&b'*').then_some((small, z))
        });
        let (small, z) = found.expect("some stream has a `*` byte");
        assert!(!small.contains('*'));
        assert_eq!(
            inflated_estimate(&z, limit, 20_000).unwrap().1,
            text_estimate(small.as_bytes(), 20_000).0
        );
        assert!(inflated_estimate(&z, limit, 20_000).unwrap().1 < 20_000);
        // An alias in the text does.
        let alias = "a: &x [1]\nb: *x\n";
        assert_eq!(
            inflated_estimate(&gzip(alias.as_bytes()), limit, 777)
                .unwrap()
                .1,
            777
        );
        // Counting stops past the limit.
        let (seen, _, _) = inflated_estimate(&compressed, 1000, usize::MAX).unwrap();
        assert!(seen > 1000 && seen < text.len(), "{seen}");
    }

    /// Review of #305 (round 3): a number with an exponent is checked in
    /// exact positional notation, so it is charged for the digits its
    /// exponent expands to, from the text and from the record alike.
    #[test]
    fn exponents_are_charged_for_their_expansion() {
        let text = b"{\"x\": [1.5e300, 2E-12, 3e+7, 1e99999, 7, \"e5\", 0x1e5, 1.e+20, -.5E3]}";
        // Each exponent plus its mantissa digits: 302 + 13 + 8; past the
        // cutoff, in quotes and in hex nothing; `1.e+20` and `-.5E3`
        // (review of #308) 21 + 4.
        let want = 302 + 13 + 8 + 21 + 4;
        assert_eq!(text_estimate(text, 1000).1, want);
        // Split anywhere, the same.
        for at in 0..text.len() {
            let mut count = NodeCount::default();
            count.feed(&text[..at]);
            count.feed(&text[at..]);
            assert_eq!(count.expansion(1000), want, "{at}");
        }
        // Ending in an exponent; a block sequence item; a key.
        assert_eq!(text_estimate(b"x: 1e30", 1000).1, 31);
        assert_eq!(text_estimate(b"x:\n- 1e30\n- -1e-40\n", 1000).1, 72);
        assert_eq!(text_estimate(b"{1e30: a}", 1000).1, 31);
        // Review of #308: text that is not a number where a value starts
        // costs nothing: in a quoted scalar, a comment, a longer token, a
        // plain scalar's later words, a hex digest.
        for text in [
            &b"name: \"1e999x1e999x1e999x\"\n"[..],
            b"name: '1e999 1e999'\n",
            b"# 1e999 1e999 1e999\nx: 1\n",
            b"x: 1 # 1e999\n",
            b"name: 1e999x\n",
            b"name: a 1e999 1e999\n",
            b"- name: 2e7d2c03a9507ae265ecf5b5356885a53393a2029d241394997265a1a25aefc6\n",
        ] {
            assert_eq!(
                text_estimate(text, 1000).1,
                0,
                "{}",
                String::from_utf8_lossy(text)
            );
        }
        // At most 1,000 digits per node: many numbers past the node limit
        // are charged as the limit's worth.
        let many = format!("[{}1]", "1e999,".repeat(100_000));
        let (nodes, expansion) = text_estimate(many.as_bytes(), 20_000);
        assert_eq!(nodes, 20_000);
        assert_eq!(expansion, 20_000 * 1000);
        let engine = Engine::new().unwrap();
        let record = engine
            .read_metadata(
                Container::MetadataJson,
                br#"{"x": [1.5e300, 2E-12, 3e+7, 7, 123e-1100]}"#,
            )
            .unwrap();
        let (_, expansion) = count_nodes(&record);
        // `1.5e300` is held as 15e299, `2E-12` has 11 zeros after its
        // point; past the cutoff nothing.
        assert_eq!(expansion, 299 + 11 + 7);
        // F14 (spec 021): a number written out at exactly 1,000 digits.
        let edge = |text: &str| Value::Number(crate::value::Number::parse_json(text).unwrap());
        for (text, zeros) in [
            ("9e999", 999),
            ("8e999", 999),
            ("-9.9e998", 997),
            ("9e998", 998),
            ("-8e999", 999),
            ("9.99e997", 995),
            ("9e-1000", 999),
            ("-9e-999", 998),
        ] {
            assert_eq!(count_nodes(&edge(text)), (1, zeros), "{text}");
        }
        // A record's text holds each number as it is written out, a long
        // mantissa included.
        let digits = "7".repeat(900);
        for text in ["9e999", "1e-1000", "7", &digits, &format!("0.{digits}")] {
            let value = edge(text);
            let Value::Number(n) = &value else {
                unreachable!()
            };
            assert!(record_size(&value).1 >= n.json_text().len(), "{text}");
        }
        // Re-review of #308 (N-2): the cutoff allows for normalization,
        // which moves the exponent by up to the mantissa's digits:
        // `10000e-1004` is held as 1e-1000 and expanded, so it is charged;
        // `1e-1002` is past the cutoff by more than its one digit.
        assert_eq!(text_estimate(b"[10000e-1004]", 1000).1, 1000);
        assert_eq!(text_estimate(b"x: 10000.0e-1004\n", 1000).1, 1000);
        assert_eq!(text_estimate(b"[1e-1002]", 1000).1, 0);
        assert_eq!(text_estimate(b"[1e1002]", 1000).1, 0);
        // The text's charge is never below what the number is expanded to
        // (these are R13 rejections as records, but expanded before that).
        for number in [
            "10000e-1004",
            "10000.0e-1004",
            "1.0000e-996",
            "123.456e-997",
            "0.001e-998",
            "1e-1000",
            "1e-1001",
            "12345e-1003",
            "100e996",
            "1e999",
            "1.5e300",
            "-25.00e-1001",
            // Where the old count of a mantissa's digits was one too many.
            "9e999",
            "8e999",
            "-9.9e998",
            "9e998",
            "-8e999",
            "9.99e997",
            "9e-1000",
            "-9e-999",
        ] {
            let text = format!("[{number}]");
            let held = crate::value::Number::parse_json(number)
                .unwrap()
                .canonical_zeros();
            let charged = text_estimate(text.as_bytes(), 1000).1;
            assert!(charged >= held, "{number}: {charged} < {held}");
        }
    }

    /// Review of #308 (L-C): a line of Python whitespace (a vertical tab)
    /// is blank to the framer, so the GFA header after it is estimated;
    /// and a scan that does not end within its bound charges the limits.
    #[test]
    fn header_scan_blank_lines_and_bound() {
        let header = "#~a: 1\n#~b: [1, 2]\n";
        let gfa = format!("\x0b\x0c\n{header}S\t1\tACGT\n");
        let (bytes, nodes, _) = header_estimate(Kind::Gfa, gfa.as_bytes(), 1 << 20, 1000);
        assert_eq!(bytes, header.len());
        assert!(nodes > 0);
        let engine = Engine::new().unwrap();
        let (payload, _) = engine.strip_bytes(Container::Gfa, gfa.as_bytes()).unwrap();
        assert_eq!(payload, b"\x0b\x0c\nS\t1\tACGT\n");
        // A FASTA of stray lines with no `>`: a plain scan reads them all
        // (re-review of #308: comments and stray lines cost nothing), and
        // so does an inflating one within its bound.
        let junk = format!("{}{header}", "ACGT\n".repeat(100_000)).replace("#~", ";~");
        let found = header_estimate(Kind::Fasta, junk.as_bytes(), 1000, 77);
        assert_eq!(found.0, header.len());
        assert!(found.1 < 77 && found.2 == 0, "{found:?}");
        assert_eq!(
            inflated_header_estimate(Kind::Fasta, &gzip(junk.as_bytes()), 1000, 77).unwrap(),
            found
        );
        // Past its bound, an inflating scan stops and charges the limits.
        let mut scan = HeaderScan::new(Kind::Fasta, 1000, 77, Some(4096));
        assert!(!scan.feed(junk.as_bytes()));
        assert_eq!(scan.finish(), (1000, 77, 77_000));
        // Header lines do not count toward the bound.
        let headers = format!(";~a: 1\n{}>s\nACGT\n", ";~b: 2\n".repeat(1000));
        // (Only each line's prefix, 2 bytes, is counted before it is seen.)
        let mut scan = HeaderScan::new(Kind::Fasta, 1 << 20, 1 << 20, Some(4096));
        assert!(!scan.feed(headers.as_bytes()));
        assert_eq!(scan.finish().0, headers.find('>').unwrap());
        // GFF3 pragmas and GFA comments in a plain scan: what was found.
        let gff3 = format!(
            "##gff-version 3\n{header}{}chr1\t.\tgene\t1\t2\t.\t+\t.\tID=a\n",
            "##sequence-region chr1 1 1000\n".repeat(60_000)
        );
        let (bytes, nodes, expansion) = header_estimate(Kind::Gff3, gff3.as_bytes(), 1000, 77);
        assert_eq!((bytes, expansion), (header.len(), 0));
        assert!(nodes < 77);
    }

    /// Review of #308 (L-D): the header's size is counted without writing
    /// it, so room for writing it can be reserved first.
    #[test]
    fn header_size_is_counted_without_writing() {
        let engine = Engine::new().unwrap();
        let base = record(&engine);
        for value in [
            Value::String("a\n@>".repeat(5000)),
            Value::Array(vec![Value::String("x".to_owned()); 300]),
        ] {
            let record = with(&base, "x", value);
            for kind in [Kind::Fasta, Kind::Gfa] {
                let whole = serialize::header(&record, kind).unwrap();
                let size =
                    serialize::header_size_within(&record, kind, usize::MAX, usize::MAX).unwrap();
                assert!(
                    size >= whole.len() && size <= whole.len() + 3,
                    "{size} {}",
                    whole.len()
                );
                // Bounded as the writer is.
                let part = serialize::header_within(&record, kind, 4000, 50).unwrap();
                let counted = serialize::header_size_within(&record, kind, 4000, 50).unwrap();
                assert!(
                    counted + 200 >= part.len() && counted <= part.len() + 200,
                    "{counted} {}",
                    part.len()
                );
            }
        }
    }

    /// Review of #305 (round 3, M-2): a header past its limits is written
    /// only so far, with memory bounded by the limits, and combine fails
    /// with the very diagnostic the whole header gives: the same code,
    /// message and line, in each container.
    #[test]
    fn a_header_past_its_limits_is_written_only_so_far() {
        let engine = Engine::new().unwrap();
        let base = record(&engine);
        let gff3_base = engine
            .read_metadata(
                Container::Gff3,
                &std::fs::read(
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../examples/fhgff3/annotation.fhgff3.gff3"),
                )
                .unwrap(),
            )
            .unwrap();
        let max_bytes = engine.size_limit(LimitKind::HeaderBytes);
        let max_lines = engine.size_limit(LimitKind::HeaderLines);
        let cases = [
            // Line breaks: two lines per character pair (the line limit
            // first), and long lines (the byte limit first).
            ("newlines", Value::String("a\n".repeat(60_000))),
            (
                "long lines",
                Value::String(format!("{}\n", "a".repeat(500)).repeat(3000)),
            ),
            // Escaped in FASTA (`@` -> `\x40`), and wrapped.
            ("escapes", Value::String("@\n".repeat(200_000))),
            // Many short lines, under the byte limit.
            (
                "lines",
                Value::Array(vec![Value::String("x".to_owned()); 12_000]),
            ),
        ];
        let mut codes = std::collections::BTreeSet::new();
        for (name, value) in cases {
            let gff3_record = with(&gff3_base, "x", value.clone());
            let record = with(&base, "x", value);
            for (container, lead) in [
                (Container::Fasta, &b""[..]),
                (Container::Gfa, b""),
                (Container::Gff3, b"##gff-version 3\n"),
            ] {
                let kind = container.kind().unwrap();
                let record = if kind == Kind::Gff3 {
                    &gff3_record
                } else {
                    &record
                };
                let stamped = with_checksum(record, PLACEHOLDER);
                let whole = serialize::header(&stamped, kind).unwrap();
                let part = serialize::header_within(&stamped, kind, max_bytes, max_lines).unwrap();
                assert!(part.len() < whole.len(), "{name} {container:?}");
                assert!(
                    part.len() < 2 * max_bytes,
                    "{name} {container:?}: {}",
                    part.len()
                );
                let cut = part.rfind(";~").or_else(|| part.rfind("#~")).unwrap();
                assert_eq!(&part[..cut], &whole[..cut], "{name} {container:?}");
                let data = match kind {
                    Kind::Fasta => &b">s\nACGT\n"[..],
                    Kind::Gfa => b"S\t1\tACGT\n",
                    Kind::Gff3 => b"chr1\t.\tgene\t1\t4\t.\t+\t.\tID=g\n",
                };
                let mut file = lead.to_vec();
                file.extend_from_slice(whole.as_bytes());
                file.extend_from_slice(data);
                let report = engine
                    .verify_bytes(Operation::Verify, container, &file)
                    .unwrap();
                let expected = first_error(&report, &[Layer::Framing]).unwrap();
                let mut sequence = lead.to_vec();
                sequence.extend_from_slice(data);
                match engine.combine_value(record, &sequence, container) {
                    Err(CombineError::Rejected(d)) => {
                        assert_eq!(*d, expected, "{name} {container:?}")
                    }
                    other => panic!("{name} {container:?}: {other:?}"),
                }
                codes.insert(expected.code);
            }
        }
        assert_eq!(
            codes.into_iter().collect::<Vec<_>>(),
            ["LIMIT.header-bytes", "LIMIT.header-lines"]
        );
    }

    /// A header within the limits is written whole.
    #[test]
    fn a_header_within_its_limits_is_written_whole() {
        let engine = Engine::new().unwrap();
        let record = with(&record(&engine), "x", Value::String("a>@\n".repeat(1000)));
        for kind in [Kind::Fasta, Kind::Gfa, Kind::Gff3] {
            let whole = serialize::header(&record, kind).unwrap();
            assert_eq!(
                serialize::header_within(&record, kind, whole.len(), whole.lines().count())
                    .unwrap(),
                whole
            );
        }
    }
}
