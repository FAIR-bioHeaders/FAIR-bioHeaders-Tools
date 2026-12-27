// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The safe half of the Wasm interface: engine calls on bytes, each result
//! projected to one JSON document. The `abi` module (Wasm only) moves bytes
//! across the module boundary and calls these functions; native code (the
//! parity-case generator) calls them directly, so the native and Wasm
//! results come from the same projection code.
//!
//! The conventions are the C ABI's (`fhcore.h`): a verdict, a reference
//! raise or an engine limit is a successful call with a `status`; a call
//! failure is a [`Failure`] with an `FH_E_*` code. Every field of every
//! engine result is projected; the projections destructure the engine
//! structs without `..`, so a new engine field fails to compile here until
//! it is projected.

use fair_bioheaders_tools::CombineStream as EngineCombineStream;
use fair_bioheaders_tools::ConvertStream as EngineConvertStream;
use fair_bioheaders_tools::VitalStatsStream as EngineVitalStatsStream;
use fair_bioheaders_tools::binding as layer;
use fair_bioheaders_tools::binding::computed::{
    FhgmDocument, ParentLinksDocument, SeqColDocument, VitalStatsDocument,
};
use fair_bioheaders_tools::binding::document::{
    ErrorDocument, KeyStyle, MigrationDocument, Sink, Walk, tree, write_in_room,
};
use fair_bioheaders_tools::binding::results::{
    DiagnosticDocument, HeaderReportDocument, ProvenanceDocument, ReportDocument, StripDocument,
    WrittenDocument,
};
use fair_bioheaders_tools::binding::room::RoomPlan;
use fair_bioheaders_tools::header_report::container_for_name as name_container;
use fair_bioheaders_tools::migrate::MigrateStream as EngineMigrateStream;
use fair_bioheaders_tools::migrate::{MigrateError, MigratePhase, MigrateStatus, Migration};
use fair_bioheaders_tools::report::Provenance;
use fair_bioheaders_tools::room_mark::TryGrow;
use fair_bioheaders_tools::{
    Capabilities, CombineError, Combined, Container, Converted, Diagnostic, Engine, EngineError,
    GenomeInput, HeaderReportTryError, Operation, ParentInput, ParentLinkError, ParentLinkOptions,
    Progress, Report, SeqCol, SeqColDigester, SeqColError, StripBytesError, StripError,
    StripSummary, Stripper, Value, Verifier, VerifyError, VitalStats, VitalStatsError,
};
use fair_bioheaders_tools::{FhgmContract, FhgmError, FhgmOptions, FhgmReport, FhgmTryError};
use serde_json::{Value as Json, json};

/// Version of this Wasm interface, `major.minor`. It is separate from the C
/// ABI's version: the module's exports are not the C ABI's symbols.
pub const WASM_INTERFACE: (u32, u32) = (0, 12);

/// `FH_E_*` codes, as in `fhcore.h`.
pub mod rc {
    /// Success.
    pub const OK: i32 = 0;
    /// A required pointer was NULL.
    pub const NULL_ARG: i32 = 1;
    /// A handle is unknown, freed, or of the wrong kind.
    pub const INVALID_HANDLE: i32 = 2;
    /// An argument was invalid.
    pub const INVALID_ARGUMENT: i32 = 3;
    /// An index or optional field is out of range or absent.
    pub const RANGE: i32 = 4;
    /// The object is in the wrong state (a finished stream).
    pub const STATE: i32 = 5;
    /// I/O failed (never raised inside Wasm, which reads no files).
    pub const IO: i32 = 6;
    /// The call was cancelled.
    pub const CANCELLED: i32 = 7;
    /// The requested profile or lane is not available.
    pub const INCOMPATIBLE: i32 = 8;
    /// A contained internal failure.
    pub const INTERNAL: i32 = 9;
}

/// A call failure: an `FH_E_*` code and the message the C ABI gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Failure {
    /// The `FH_E_*` code.
    pub code: i32,
    /// The message (`fh_error_message`).
    pub message: String,
    /// A machine-readable reason, for the few failures a host may want to
    /// tell apart from others of their code (interface 0.9:
    /// `"sequence-changed"`, a combine stream's second pass that differs
    /// from its first; interface 0.12: a migrate usage error's code, M6.5,
    /// such as `"pointer-not-found"`).
    pub reason: Option<&'static str>,
    /// The M9.2 error document of a failed migrate call (interface 0.12,
    /// specs/020 contracts/migrate.md M9.2, `snake_case`), as the C ABI's
    /// `fh_error_message` carries it in `camelCase`, as its JSON text; `None`
    /// for every other failure, and for host misuse of a migrate stream's
    /// state (`FH_E_STATE`, plain text: T054a item 29).
    pub document: Option<String>,
}

impl Failure {
    /// A failure with `code` and `message`.
    pub fn new(code: i32, message: impl Into<String>) -> Failure {
        Failure {
            code,
            message: message.into(),
            reason: None,
            document: None,
        }
    }

    /// The failure as JSON: `{"error": name, "code": n, "message": text}`,
    /// with `"reason"` when it has one, and last `"document"` (a migrate
    /// call's M9.2 error document, interface 0.12) when it has one: counted,
    /// then written into one buffer allocated fallibly. When memory for all
    /// of it cannot be had, the document is left out; then the message is cut
    /// to its first KiB (less when escapes make it longer), so that the
    /// emergency block serves it.
    pub fn to_json(&self) -> String {
        let whole = self.json_with(self.document.as_deref());
        whole.or_else(|| self.json_with(None)).unwrap_or_else(|| {
            let start = layer::document::start_of(&self.message, 1024, CUT_ESCAPED);
            let cut = Failure {
                code: self.code,
                message: format!("{start} [cut: memory ran out]"),
                reason: self.reason,
                document: None,
            };
            let mut out = Vec::with_capacity(cut.json_bytes(None).unwrap_or(0));
            layer::document::each_piece(&FailureHead(&cut), |p| out.extend_from_slice(p));
            String::from_utf8(out).expect("JSON is UTF-8")
        })
    }

    fn json_with(&self, document: Option<&str>) -> Option<String> {
        let mut out = Vec::new();
        out.try_grow_exact(self.json_bytes(document)?).ok()?;
        layer::document::each_piece(&FailureHead(self), |piece| out.extend_from_slice(piece));
        if let Some(document) = document {
            out.pop();
            out.extend_from_slice(DOCUMENT_KEY);
            out.extend_from_slice(document.as_bytes());
            out.push(b'}');
        }
        Some(String::from_utf8(out).expect("JSON is UTF-8"))
    }

    /// The bytes of [`Failure::to_json`] with `document`.
    fn json_bytes(&self, document: Option<&str>) -> Option<usize> {
        let head = layer::document::count(&FailureHead(self), KeyStyle::Snake);
        let document = document.map_or(0, |d| DOCUMENT_KEY.len() + d.len());
        usize::try_from(head).ok()?.checked_add(document)
    }
}

const DOCUMENT_KEY: &[u8] = b",\"document\":";
/// The most bytes a cut message takes in JSON: the emergency block serves
/// blocks of at most 4 KiB.
const CUT_ESCAPED: usize = 3 << 10;

/// A [`Failure`] without its document.
struct FailureHead<'a>(&'a Failure);

impl Walk for FailureHead<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        sink.begin_object()?;
        sink.key("error")?;
        sink.string(rc_name(self.0.code))?;
        sink.key("code")?;
        sink.unsigned(u64::from(self.0.code.unsigned_abs()))?;
        sink.key("message")?;
        sink.string(&self.0.message)?;
        if let Some(reason) = self.0.reason {
            sink.key("reason")?;
            sink.string(reason)?;
        }
        sink.end_object()
    }
}

impl From<EngineError> for Failure {
    fn from(e: EngineError) -> Failure {
        let code = match &e {
            EngineError::Io { .. } => rc::IO,
            EngineError::Cancelled => rc::CANCELLED,
            EngineError::InvalidArgument { .. } => rc::INVALID_ARGUMENT,
            EngineError::IncompatibleProfile { .. } => rc::INCOMPATIBLE,
            EngineError::State { .. } => rc::STATE,
            EngineError::Internal { .. } => rc::INTERNAL,
            // The gzip decoder's memory ran out (Tools#310): the host's
            // condition, as every other allocation that fails fallibly,
            // reported with the out-of-memory message.
            EngineError::DecoderMemory(_) => rc::RANGE,
        };
        let message = match &e {
            EngineError::DecoderMemory(m) => m.out_of_memory_message(),
            _ => e.to_string(),
        };
        Failure::new(code, message)
    }
}

/// The name of an `FH_E_*` code (`"ok"`, `"invalid-argument"`, ...).
pub fn rc_name(code: i32) -> &'static str {
    match code {
        rc::OK => "ok",
        rc::NULL_ARG => "null-arg",
        rc::INVALID_HANDLE => "invalid-handle",
        rc::INVALID_ARGUMENT => "invalid-argument",
        rc::RANGE => "range",
        rc::STATE => "state",
        rc::IO => "io",
        rc::CANCELLED => "cancelled",
        rc::INCOMPATIBLE => "incompatible",
        rc::INTERNAL => "internal",
        _ => "unknown",
    }
}

/// `FH_OP_*`: 0 validate, 1 verify.
pub fn operation(op: i32) -> Result<Operation, Failure> {
    match op {
        0 => Ok(Operation::Validate),
        1 => Ok(Operation::Verify),
        _ => Err(Failure::new(rc::INVALID_ARGUMENT, "unknown operation")),
    }
}

/// `FH_C_*`: 0 auto, 1 fasta, 2 fhp-fasta, 3 gfa, 4 gff3, 5 metadata-yaml,
/// 6 metadata-json.
pub fn container(c: i32) -> Result<Container, Failure> {
    Ok(match c {
        0 => Container::Auto,
        1 => Container::Fasta,
        2 => Container::FhpFasta,
        3 => Container::Gfa,
        4 => Container::Gff3,
        5 => Container::MetadataYaml,
        6 => Container::MetadataJson,
        _ => return Err(Failure::new(rc::INVALID_ARGUMENT, "unknown container")),
    })
}

/// `FH_C_UNSUPPORTED`: a genome name the reference does not read.
pub const C_UNSUPPORTED: i32 = -1;

/// The Wasm header report's `genome_c` for "no genome" (the C ABI passes a
/// NULL genome label instead).
pub const C_NO_GENOME: i32 = -2;

/// `fh_container_for_name`'s result for a name that is not UTF-8 (the C
/// ABI returns `FH_E_INVALID_ARGUMENT`). Distinct from [`C_NO_GENOME`], so
/// a host can never pass one where the other is meant.
pub const C_INVALID_NAME: i32 = -3;

fn container_code(c: Container) -> i32 {
    match c {
        Container::Auto => 0,
        Container::Fasta => 1,
        Container::FhpFasta => 2,
        Container::Gfa => 3,
        Container::Gff3 => 4,
        Container::MetadataYaml => 5,
        Container::MetadataJson => 6,
    }
}

/// `fh_container_for_name`: the container the reference reads a genome
/// path as, or [`C_UNSUPPORTED`].
pub fn container_for_name(name: &str) -> i32 {
    name_container(name).map_or(C_UNSUPPORTED, container_code)
}

/// Build an engine from options JSON (empty input: the defaults):
///
/// ```json
/// {"profile": "family-1", "limits": {"header_bytes": 1048576},
///  "raise_limits": {"yaml_depth": 128}, "draft_lanes": ["fht"]}
/// ```
///
/// Limit names are `LimitKind::as_str`. `limits` lowers (or sets) a bound
/// and `raise_limits` raises one past its default, as
/// `fh_options_set_limit` and `fh_options_raise_limit` do. Every key is
/// optional; an unknown key or limit, or a key given twice, is
/// `FH_E_INVALID_ARGUMENT`. The text is read with the engine's JSON reader
/// under the default limits, in room reserved first (Wasm only), as is the
/// engine: memory that runs out is `FH_E_RANGE`.
pub fn engine_new(options: &[u8]) -> Result<Engine, Failure> {
    let builder = layer::options::engine(options, &mut room).map_err(plain)?;
    Ok(builder.build()?)
}

/// A failure of the layer that has no document.
fn plain(failure: layer::failure::Failure) -> Failure {
    Failure::new(failure.code, failure.message)
}

/// Engine identity: versions, capabilities and provenance (with the limits
/// applied).
pub fn info(engine: &Engine) -> Result<String, Failure> {
    // The capabilities' lists, built from the engine's.
    room(&RoomPlan::capabilities("list the capabilities")).map_err(plain)?;
    let info = InfoDocument {
        capabilities: &engine.capabilities(),
        provenance: engine.provenance(),
    };
    document(&info, "write the engine's identity")
}

struct InfoDocument<'a> {
    capabilities: &'a Capabilities,
    provenance: &'a Provenance,
}

impl Walk for InfoDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let Capabilities {
            profiles,
            containers,
            draft_lanes,
            rules,
        } = self.capabilities;
        let (abi, abi_minor) = fair_bioheaders_tools::ABI_VERSION;
        let (wasm, wasm_minor) = WASM_INTERFACE;
        sink.begin_object()?;
        sink.key("engine_version")?;
        sink.string(Engine::version())?;
        sink.key("abi_version")?;
        sink.string_of(&format_args!("{abi}.{abi_minor}"))?;
        sink.key("wasm_interface")?;
        sink.string_of(&format_args!("{wasm}.{wasm_minor}"))?;
        sink.key("capabilities")?;
        sink.begin_object()?;
        for (key, names) in [
            ("profiles", profiles),
            ("containers", containers),
            ("draft_lanes", draft_lanes),
            ("rules", rules),
        ] {
            sink.key(key)?;
            sink.begin_array()?;
            for name in names {
                sink.string(name)?;
            }
            sink.end_array()?;
        }
        sink.end_object()?;
        sink.key("provenance")?;
        ProvenanceDocument(self.provenance).walk(sink)?;
        sink.end_object()
    }
}

/// A diagnostic, with the C ABI's fields (`FH_DIAG_*`).
pub fn diagnostic(d: &Diagnostic) -> Json {
    tree(&DiagnosticDocument(d))
}

/// Metadata as JSON with exact numbers: an integer as its digits, a decimal
/// as its canonical exact text (an integral decimal keeps `.0`), never
/// rounded through binary floating point. Object keys keep source order.
pub fn metadata(v: &Value) -> Json {
    v.to_json()
}

/// A report (`fh_result`), every field.
pub fn report(r: &Report) -> String {
    layer::document::text(&ReportDocument(r))
}

/// `doc` written in bounded memory: counted, then written into one buffer of
/// exactly its size, in room reserved first (Wasm only). One that does not
/// fit is `FH_E_RANGE`, never a trap.
fn document(doc: &impl Walk, what: &'static str) -> Result<String, Failure> {
    let written = write_in_room(doc, KeyStyle::Snake, what, &mut room).map_err(plain)?;
    Ok(String::from_utf8(written).expect("JSON is UTF-8"))
}

/// [`report`] in bounded memory (interface 0.10; [`document`]).
pub fn report_document(r: &Report) -> Result<String, Failure> {
    document(&ReportDocument(r), "write the report")
}

/// A bounded read's failure: running out of memory is the host's condition
/// (`FH_E_RANGE`), not a verdict.
fn verify_failure(error: VerifyError) -> Failure {
    match error {
        VerifyError::Engine(e) => e.into(),
        VerifyError::OutOfMemory(m) => Failure::new(rc::RANGE, m),
    }
}

/// `fh_verify_bytes`: validate (`FH_OP_VALIDATE`) or verify
/// (`FH_OP_VERIFY`, with the checksum) one input held whole. In bounded
/// memory (interface 0.10, `Engine::try_verify_bytes`): memory that runs out
/// is `FH_E_RANGE`; the report is `Engine::verify_bytes`'s whenever memory
/// suffices.
pub fn verify_bytes(engine: &Engine, op: i32, c: i32, data: &[u8]) -> Result<String, Failure> {
    let report_value = engine
        .try_verify_bytes(operation(op)?, container(c)?, data)
        .map_err(verify_failure)?;
    report_document(&report_value)
}

/// `fh_stream_new`: a chunked read, for inputs not held whole, in bounded
/// memory (`Verifier::bounded`, interface 0.10).
pub fn stream_new(engine: &Engine, op: i32, c: i32) -> Result<Verifier, Failure> {
    Ok(engine.stream(operation(op)?, container(c)?).bounded())
}

/// `{"progress": ...}`, in room reserved for it and for its result: what the
/// call read may have used the room it began in.
fn progress_json(progress: &str) -> Result<String, Failure> {
    room(&RoomPlan::call(ANSWER)).map_err(plain)?;
    Ok(json!({ "progress": progress }).to_string())
}

/// [`progress_json`] with the bytes of the chunk the call consumed.
fn consumed_json(progress: &str, consumed: usize) -> Result<String, Failure> {
    room(&RoomPlan::call(ANSWER)).map_err(plain)?;
    Ok(json!({ "progress": progress, "consumed": consumed }).to_string())
}

const ANSWER: &str = "answer the call";

fn progress_of(progress: Progress) -> Result<String, Failure> {
    progress_json(match progress {
        Progress::NeedMore => "need-more",
        Progress::Complete => "complete",
    })
}

/// `fh_stream_feed`: `{"progress": "need-more" | "complete"}`. After
/// `complete` a validate stream needs no more input (its verdict is
/// decided); a verify stream reads to the end for the checksum. Memory that
/// runs out is `FH_E_RANGE` (the stream is then finished).
pub fn stream_feed(stream: &mut Verifier, chunk: &[u8]) -> Result<String, Failure> {
    progress_of(stream.try_feed(chunk).map_err(verify_failure)?)
}

/// `fh_stream_finish`: the report.
pub fn stream_finish(stream: Verifier) -> Result<String, Failure> {
    report_document(&stream.try_finish().map_err(verify_failure)?)
}

/// A genome for [`header_report`]: its label (the path as given), its
/// container code (`FH_C_FASTA`, `FH_C_FHP_FASTA`, `FH_C_GFA`, `FH_C_GFF3`
/// or [`C_UNSUPPORTED`]) and its bytes.
pub struct Genome<'a> {
    /// The label.
    pub label: &'a str,
    /// The container code.
    pub container: i32,
    /// The bytes.
    pub bytes: &'a [u8],
}

/// `fh_engine_gff3_header_report`: the FHGFF3 header report of GFF3 bytes,
/// in the PyO3 `gff3_header_report` shape: `status` (`report`, `raised` or
/// `limit`), `report`, `inexact`, `reference_raises` (the divergence
/// marker: the reference raises where the engine reports), `raised` (with
/// `exact`) and `diagnostic`.
pub fn header_report(
    engine: &Engine,
    label: &str,
    data: &[u8],
    genome: Option<Genome<'_>>,
) -> Result<String, Failure> {
    let genome = match genome {
        None => None,
        Some(g) => {
            let container = if g.container == C_UNSUPPORTED {
                None
            } else {
                Some(container(g.container).ok().filter(|c| is_sequence(*c)).ok_or_else(
                    || {
                        Failure::new(
                            rc::INVALID_ARGUMENT,
                            "the sequence container must be FH_C_FASTA, FH_C_FHP_FASTA, FH_C_GFA or FH_C_GFF3",
                        )
                    },
                )?)
            };
            Some(GenomeInput {
                label: g.label,
                container,
                bytes: g.bytes,
            })
        }
    };
    let result = match engine.try_gff3_header_report(label, data, genome) {
        Ok(report) => Ok(report),
        Err(HeaderReportTryError::Report(e)) => Err(e),
        // Memory ran out: a condition of the host, with no document.
        Err(e) => return Err(Failure::new(rc::RANGE, e.to_string())),
    };
    let report = HeaderReportDocument::new(&result).map_err(|e| Failure::from(e.clone()))?;
    document(&report, "write the header report")
}

fn is_sequence(c: Container) -> bool {
    matches!(
        c,
        Container::Fasta | Container::FhpFasta | Container::Gfa | Container::Gff3
    )
}

/// The strip document of a successful strip: the PyO3 `strip_bytes` /
/// `strip_stream` shape without the payload.
fn stripped_json(summary: &StripSummary) -> Result<String, Failure> {
    document(
        &StripDocument::Stripped(summary),
        "write the strip document",
    )
}

/// The strip document of a rejection; `written_bytes` is the payload
/// already handed to the caller (0 on the all-or-nothing path).
fn rejected_json(diagnostic: &Diagnostic, written_bytes: u64) -> Result<String, Failure> {
    let doc = StripDocument::Rejected {
        diagnostic,
        written_bytes,
    };
    document(&doc, "write the rejection")
}

/// `fh_engine_strip_bytes`: the header block removed, all-or-nothing. The
/// JSON is the PyO3 `strip_bytes` shape without the payload, which is
/// returned beside it (empty on a rejection). `Engine::try_strip_bytes`: a
/// dry run gives a rejection or call failure first, as before, or the
/// payload's exact size; the buffer is then allocated fallibly, once, with
/// working room reserved beside it, and the framer's buffers grow
/// fallibly, so memory that runs out is `FH_E_RANGE`, not a trap (spec 017
/// T013g).
pub fn strip_bytes(engine: &Engine, c: i32, data: &[u8]) -> Result<(String, Vec<u8>), Failure> {
    match engine.try_strip_bytes(container(c)?, data) {
        Ok((payload, summary)) => Ok((stripped_json(&summary)?, payload)),
        // The atomic path returns nothing on a rejection, so no byte
        // reached the caller (PyO3 reports 0 the same way).
        Err(StripBytesError::Strip(StripError::Framing {
            diagnostic: d,
            written_bytes: _,
        })) => Ok((rejected_json(&d, 0)?, Vec::new())),
        Err(StripBytesError::Strip(StripError::Engine(e))) => Err(e.into()),
        Err(StripBytesError::OutOfMemory(m)) => Err(Failure::new(rc::RANGE, m)),
    }
}

/// A chunked strip (`fh_strip_stream_*`): the engine's push-mode
/// [`Stripper`], plus the rejection once one happened (a rejection is a
/// result, not a call failure, so later feeds answer it again and `finish`
/// returns its document).
pub struct StripStream {
    stripper: Option<Stripper>,
    rejected: Option<String>,
}

/// `fh_strip_stream_new`: a chunked strip. A metadata or unknown container
/// is `FH_E_INVALID_ARGUMENT`, as for [`strip_bytes`].
pub fn strip_stream_new(engine: &Engine, c: i32) -> Result<StripStream, Failure> {
    let stripper = engine.stripper(container(c)?).map_err(|e| match e {
        StripError::Engine(e) => Failure::from(e),
        StripError::Framing { diagnostic, .. } => Failure::new(
            rc::INTERNAL,
            format!("unexpected rejection: {}", diagnostic.message),
        ),
    })?;
    Ok(StripStream {
        stripper: Some(stripper.fallible()),
        rejected: None,
    })
}

/// A strip stream call's memory (review of #318, P2-2): the payload buffer
/// sized fallibly before the call, then the working room beside it.
fn strip_call_room(stripper: &mut Stripper, chunk: &[u8]) -> Result<(), Failure> {
    if !cfg!(target_arch = "wasm32") {
        return Ok(());
    }
    if !stripper.reserve_feed(chunk) || room(&RoomPlan::chunk("strip in chunks")).is_err() {
        return Err(strip_stream_out_of_memory());
    }
    Ok(())
}

fn strip_stream_out_of_memory() -> Failure {
    Failure::new(
        rc::RANGE,
        "memory ran out stripping in chunks (the header block or the payload of one call); \
         use a host with more memory",
    )
}

/// `fh_strip_stream_feed`: `{"progress": "need-more" | "rejected",
/// "consumed": n}` and the payload bytes this call released (which a
/// rejecting call may also have). A call stops once it has released about
/// 1 MiB ([`Stripper::DEFAULT_OUTPUT_BUDGET`]; less than 2.1 MiB in all,
/// whatever the compression ratio), so `consumed` may be less than the
/// chunk: the host feeds the rest again. After a rejection a feed consumes
/// nothing (`consumed` 0) and answers `"rejected"` again. An engine error
/// is a call failure.
pub fn strip_stream_feed(
    stream: &mut StripStream,
    chunk: &[u8],
) -> Result<(String, Vec<u8>), Failure> {
    let Some(stripper) = stream.stripper.as_mut() else {
        return Ok((consumed_json("rejected", 0)?, Vec::new()));
    };
    strip_call_room(stripper, chunk)?;
    let mut out = Vec::new();
    match stripper.feed(chunk, &mut out) {
        Ok(n) => Ok((consumed_json("need-more", n)?, out)),
        Err(_) if stripper.out_of_memory() => Err(strip_stream_out_of_memory()),
        Err(StripError::Framing {
            diagnostic,
            written_bytes,
        }) => {
            let rejected = rejected_json(&diagnostic, written_bytes)?;
            stream.stripper = None;
            stream.rejected = Some(rejected);
            Ok((consumed_json("rejected", 0)?, out))
        }
        Err(StripError::Engine(e)) => Err(e.into()),
    }
}

/// `fh_strip_stream_finish`: the strip document (the PyO3 `strip_stream`
/// shape without the payload: `written_bytes` is the payload released over
/// the whole stream) and the payload bytes still held.
pub fn strip_stream_finish(stream: StripStream) -> Result<(String, Vec<u8>), Failure> {
    let StripStream { stripper, rejected } = stream;
    let Some(mut stripper) = stripper else {
        return Ok((
            rejected.expect("a stream without a stripper was rejected"),
            Vec::new(),
        ));
    };
    strip_call_room(&mut stripper, &[])?;
    let mut out = Vec::new();
    match stripper.end(&mut out) {
        Ok(summary) => Ok((stripped_json(&summary)?, out)),
        Err(_) if stripper.out_of_memory() => Err(strip_stream_out_of_memory()),
        Err(StripError::Framing {
            diagnostic,
            written_bytes,
        }) => Ok((rejected_json(&diagnostic, written_bytes)?, out)),
        Err(StripError::Engine(e)) => Err(e.into()),
    }
}

/// The SeqCol document ([`SeqColDocument`]); a call failure is a
/// [`Failure`]. It is written straight from the collection, so the peak is
/// the collection plus the document (the engine's `seqcol_memory_bytes`
/// limit counts both: `seqcol::RECORD_BYTES`, each name twice).
fn seqcol_json(result: Result<SeqCol, SeqColError>) -> Result<String, Failure> {
    let result = match result {
        // Running out of memory is the host's condition, not the file's: a
        // call failure, as for a document that does not fit.
        Err(SeqColError::OutOfMemory(m)) => return Err(Failure::new(rc::RANGE, m)),
        Err(SeqColError::Engine(e)) => return Err(e.into()),
        result => result,
    };
    if let (Ok(collection), false) = (&result, emergency_block_held()) {
        // The collection's last growths spent the emergency block and
        // memory is too full to take it back (Tools#320): drop it and fail
        // before the document, whose failure would have nothing to be built
        // from.
        let records = collection.names.len();
        drop(result);
        emergency_block_held();
        return Err(Failure::new(
            rc::RANGE,
            format!(
                "memory ran out computing the sequence collection at record {records}, with no \
                 room left to write its document; use a host with more memory, or read the \
                 input in chunks if it was passed whole"
            ),
        ));
    }
    // The digests; the collection may have used the room before.
    room(&RoomPlan::call("digest the sequence collection")).map_err(plain)?;
    let doc = SeqColDocument::new(&result).expect("a call failure was returned above");
    document(&doc, "write the SeqCol document").map_err(|mut f| {
        if f.code == rc::RANGE {
            f.message += ", or read the input in chunks if it was passed whole";
        }
        f
    })
}

/// `fh_engine_seqcol_bytes`: the GA4GH sequence collection of a FASTA held
/// whole (its FHR header skipped, gzip/BGZF decoded).
pub fn seqcol_bytes(engine: &Engine, data: &[u8]) -> Result<String, Failure> {
    // The collection grows fallibly, but its first small blocks and the gzip
    // decoder do not (review of #315).
    room(&RoomPlan::chunk("start")).map_err(plain)?;
    seqcol_json(engine.seqcol_bytes(data))
}

/// A chunked SeqCol (`fh_seqcol_stream_*`): the push-mode [`Stripper`]
/// (the FASTA container) feeding a [`SeqColDigester`], as
/// `Engine::seqcol_reader` pulls the same pump into the same digester.
pub struct SeqColStream {
    stripper: Option<Stripper>,
    digester: SeqColDigester,
    /// The first data error (the input is not UTF-8); framing still runs
    /// to the end, because a framing error anywhere wins.
    data_error: Option<SeqColError>,
    /// The rejection's diagnostic, once one happened.
    rejected: Option<Diagnostic>,
    /// The strip stage's released payload: one of two buffers reserved
    /// (fallibly) at the start for the most one strip step releases, which
    /// the strip stage and the digester swap, so a feed allocates nothing
    /// large.
    buffer: Vec<u8>,
}

impl SeqColStream {
    fn digest(&mut self, payload: &[u8]) {
        if self.data_error.is_none() {
            if let Err(e) = self.digester.feed(payload) {
                self.data_error = Some(e);
            }
        }
        self.check_memory();
    }

    /// After each step (Tools#320): if the allocator's emergency block was
    /// spent in this call and memory is too full to take it back, the
    /// collection's fallible allocations took what reporting needs (a small
    /// allocation that failed released the block, and a later growth of the
    /// collection took it), so the reading stops as out of memory, the
    /// collection dropped (`finish` is `FH_E_RANGE`), rather than the call's
    /// result meeting full memory and trapping. An earlier data error stays.
    fn check_memory(&mut self) {
        if emergency_block_held() {
            return;
        }
        let error = self.digester.fail_out_of_memory();
        if self.data_error.is_none() {
            self.data_error = Some(error);
        }
        // The collection's memory is free again: take the block back.
        emergency_block_held();
    }
}

/// Whether the module's emergency block is held, taken back first if memory
/// allows (always, natively).
fn emergency_block_held() -> bool {
    #[cfg(target_arch = "wasm32")]
    {
        crate::abi::emergency_block_held()
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        true
    }
}

/// `fh_seqcol_stream_new`.
pub fn seqcol_stream_new(engine: &Engine) -> Result<SeqColStream, Failure> {
    let stripper = engine.stripper(Container::Fasta).map_err(|e| match e {
        StripError::Engine(e) => Failure::from(e),
        StripError::Framing { diagnostic, .. } => Failure::new(
            rc::INTERNAL,
            format!("unexpected rejection: {}", diagnostic.message),
        ),
    })?;
    // Two buffers of the most one strip step releases, reserved fallibly:
    // the strip stage fills one while the digester reads the other, and
    // they are swapped at each step (`Stripper::feed` with an empty `out`),
    // so no feed allocates anything large.
    let reserve = || {
        let mut buffer = Vec::new();
        buffer
            .try_grow_exact(Stripper::DEFAULT_OUTPUT_BUDGET + Stripper::MAX_STEP_OUTPUT)
            .map(|()| buffer)
            .map_err(|_| {
                Failure::new(
                    rc::RANGE,
                    "the SeqCol stream's buffers do not fit in the module's memory",
                )
            })
    };
    let buffer = reserve()?;
    // Its header block grows fallibly too, as in every other stream.
    let mut stripper = stripper.fallible();
    let mut primed = reserve()?;
    // The strip stage's and the digester's own small blocks.
    room(&RoomPlan::chunk("read the sequences in chunks")).map_err(plain)?;
    // An empty feed hands `primed` to the strip stage.
    stripper.feed(&[], &mut primed).map_err(|e| match e {
        StripError::Engine(e) => Failure::from(e),
        StripError::Framing { diagnostic, .. } => Failure::new(
            rc::INTERNAL,
            format!("unexpected rejection: {}", diagnostic.message),
        ),
    })?;
    Ok(SeqColStream {
        stripper: Some(stripper),
        digester: engine.seqcol_digester(),
        data_error: None,
        rejected: None,
        buffer,
    })
}

/// `fh_seqcol_stream_feed`: `{"progress": "need-more" | "rejected"}`. The
/// whole chunk is consumed, synchronously: the stripped payload goes to the
/// digester as it is released (at most the strip stage's budget plus
/// `MAX_STEP_OUTPUT`, about 2 MiB, at a time), so memory does not grow with
/// the chunk's compression ratio, but the call's time does. After a rejection later feeds consume
/// nothing and answer `"rejected"` again; `finish` returns the document.
pub fn seqcol_stream_feed(stream: &mut SeqColStream, chunk: &[u8]) -> Result<String, Failure> {
    let mut rest = chunk;
    let mut out = std::mem::take(&mut stream.buffer);
    while stream.rejected.is_none() && !rest.is_empty() {
        let Some(stripper) = stream.stripper.as_mut() else {
            break;
        };
        out.clear();
        match stripper.feed(rest, &mut out) {
            Ok(n) => {
                rest = &rest[n..];
                stream.digest(&out);
            }
            // The strip stage's fallible memory (the gzip decoder's,
            // Tools#310, or its buffers') ran out: the host's condition,
            // not a verdict.
            Err(e) if stripper.out_of_memory() => {
                stream.buffer = out;
                return Err(seqcol_stream_out_of_memory(&e));
            }
            Err(StripError::Framing { diagnostic, .. }) => {
                // What the strip stage released before the rejection is not
                // digested: the rejection wins over anything it could find.
                stream.stripper = None;
                stream.rejected = Some(*diagnostic);
            }
            Err(StripError::Engine(e)) => {
                stream.buffer = out;
                return Err(e.into());
            }
        }
    }
    out.clear();
    stream.buffer = out;
    progress_json(if stream.rejected.is_some() {
        "rejected"
    } else {
        "need-more"
    })
}

/// A chunked SeqCol's strip stage ran out of memory, its `error`: the gzip
/// decoder, made at the first feed of a gzip input (Tools#310), or the
/// strip stage's buffers (a window of the input, the header block, the
/// payload).
fn seqcol_stream_out_of_memory(error: &StripError) -> Failure {
    let what = match error {
        StripError::Engine(EngineError::DecoderMemory(_)) => "the gzip decoder",
        _ => "the strip stage's buffers",
    };
    Failure::new(
        rc::RANGE,
        format!("memory ran out reading the input in chunks ({what}); use a host with more memory"),
    )
}

/// `fh_seqcol_stream_finish`: the SeqCol document, as [`seqcol_bytes`] gives
/// for the concatenated chunks.
pub fn seqcol_stream_finish(stream: SeqColStream) -> Result<String, Failure> {
    let SeqColStream {
        stripper,
        mut digester,
        mut data_error,
        rejected,
        buffer: mut out,
    } = stream;
    if let Some(d) = rejected {
        return seqcol_json(Err(SeqColError::Framing(Box::new(d))));
    }
    let mut stripper = stripper.expect("a stream without a rejection has its stripper");
    out.clear();
    let finished = stripper.end(&mut out);
    if let Err(e) = &finished {
        if stripper.out_of_memory() {
            return Err(seqcol_stream_out_of_memory(e));
        }
    }
    if data_error.is_none() {
        if let Err(e) = digester.feed(&out) {
            data_error = Some(e);
        }
    }
    match finished {
        Ok(_) => {}
        Err(StripError::Framing { diagnostic, .. }) => {
            return seqcol_json(Err(SeqColError::Framing(diagnostic)));
        }
        Err(StripError::Engine(e)) => return Err(e.into()),
    }
    if let Some(e) = data_error {
        return seqcol_json(Err(e));
    }
    seqcol_json(digester.finish())
}

/// `fh_engine_vital_stats_bytes`: `vitalStats` of a FASTA held whole (the
/// PyO3 `vital_stats_bytes` dict): `status` (`computed`, `rejected` with the
/// framing `diagnostic`, or `no-stats` with the reference's `message`), the
/// statistics (`contig_nx` and `scaffold_nx` as `[N50, L50, N90, L90]`;
/// `contig_nx` null when every base is N; `gc_hundredths` null without
/// A/C/G/T/U) and the reference's `warnings`. It is one update of the
/// engine's [`EngineVitalStatsStream`] (interface 0.8): memory that runs
/// out is `FH_E_RANGE`.
pub fn vital_stats_bytes(engine: &Engine, data: &[u8]) -> Result<String, Failure> {
    vital_stats_json(engine.vital_stats_bytes(data))
}

/// The vitalStats document of a result, or the call failure.
fn vital_stats_json(
    result: Result<(VitalStats, Vec<String>), VitalStatsError>,
) -> Result<String, Failure> {
    let result = match result {
        // Running out of memory is the host's condition, not the file's: a
        // call failure, as for SeqCol.
        Err(VitalStatsError::OutOfMemory(m)) => return Err(Failure::new(rc::RANGE, m)),
        Err(VitalStatsError::Engine(e)) => return Err(e.into()),
        result => result,
    };
    let doc = VitalStatsDocument::new(&result).expect("a call failure was returned above");
    document(&doc, "write the vitalStats document")
}

/// A chunked vitalStats (`fh_vital_stats_stream_*`, interface 0.8): the
/// engine's push form, [`EngineVitalStatsStream`], which
/// `Engine::vital_stats_reader` (the C ABI's `fh_engine_vital_stats_file`,
/// PyO3's `vital_stats_path` and `vital_stats_stream`) is built on.
pub struct VitalStatsStream {
    stream: EngineVitalStatsStream,
}

/// `fh_vital_stats_stream_new`.
pub fn vital_stats_stream_new(engine: &Engine) -> Result<VitalStatsStream, Failure> {
    match engine.vital_stats_stream() {
        Ok(stream) => Ok(VitalStatsStream { stream }),
        Err(VitalStatsError::OutOfMemory(m)) => Err(Failure::new(rc::RANGE, m)),
        Err(VitalStatsError::Engine(e)) => Err(e.into()),
        Err(VitalStatsError::Framing(d)) => Err(Failure::new(
            rc::INTERNAL,
            format!("unexpected rejection: {}", d.message),
        )),
        Err(VitalStatsError::Data(m)) => Err(Failure::new(
            rc::INTERNAL,
            format!("unexpected data error: {m}"),
        )),
    }
}

/// `fh_vital_stats_stream_feed`: `{"progress": "need-more" | "complete"}`.
/// The whole chunk is consumed, synchronously, in the reference's 1 MiB
/// windows of decompressed input (memory does not grow with the chunk or
/// its compression ratio, but the call's time does). `complete`: the
/// verdict (a framing rejection, or no statistics) is known; later feeds
/// read nothing and answer `complete` again, and `finish` returns its
/// document. Memory that runs out is `FH_E_RANGE` and an engine error its
/// code: the stream is then finished (`FH_E_STATE` after), as for every
/// stream.
pub fn vital_stats_stream_feed(
    stream: &mut VitalStatsStream,
    chunk: &[u8],
) -> Result<String, Failure> {
    match stream.stream.update(chunk) {
        Ok(()) => progress_json("need-more"),
        Err(VitalStatsError::Framing(_) | VitalStatsError::Data(_)) => progress_json("complete"),
        Err(VitalStatsError::OutOfMemory(m)) => Err(Failure::new(rc::RANGE, m)),
        Err(VitalStatsError::Engine(e)) => Err(e.into()),
    }
}

/// `fh_vital_stats_stream_finish`: the vitalStats document, as
/// [`vital_stats_bytes`] gives for the concatenated chunks.
pub fn vital_stats_stream_finish(stream: VitalStatsStream) -> Result<String, Failure> {
    vital_stats_json(stream.stream.finish())
}

/// `explicit_container` of the C ABI: any container but `FH_C_AUTO`.
fn explicit_container(c: i32, what: &str) -> Result<Container, Failure> {
    match container(c) {
        Ok(c) if c != Container::Auto => Ok(c),
        _ => Err(Failure::new(
            rc::INVALID_ARGUMENT,
            format!("{what} must be an explicit container (not FH_C_AUTO)"),
        )),
    }
}

/// `sequence_container` of the C ABI: a container combine writes.
fn sequence_container(c: i32) -> Result<Container, Failure> {
    match container(c) {
        Ok(c) if is_sequence(c) => Ok(c),
        _ => Err(Failure::new(
            rc::INVALID_ARGUMENT,
            "the sequence container must be FH_C_FASTA, FH_C_FHP_FASTA, FH_C_GFA or FH_C_GFF3",
        )),
    }
}

/// The combine/convert document (the PyO3 `combine_bytes` /
/// `convert_bytes` dict without `output`, which is the result's binary
/// data): `status` `written` with the stamped record's `header_type`, the
/// stamped `checksum` (null for convert), `output_bytes` and the
/// validation `warnings`.
fn written_json(
    header_type: &str,
    checksum: Option<&str>,
    output_bytes: u64,
    warnings: &[Diagnostic],
) -> Result<String, Failure> {
    let doc = WrittenDocument::Written {
        header_type,
        checksum,
        output_bytes,
        warnings,
    };
    document(&doc, "write the result document")
}

/// A combine/convert error: a rejection is a verdict (status `rejected`,
/// one `diagnostic`, no output); running out of memory holding the output
/// is the host's condition (`FH_E_RANGE`), and an engine error is a call
/// failure.
///
/// The rejection document is written as the others are ([`document`]), so a
/// rejection that meets full memory is `FH_E_RANGE`, not a trap (review of
/// #322).
fn written_error(error: CombineError) -> Result<(String, Vec<u8>), Failure> {
    match error {
        CombineError::Rejected(d) => {
            let json = document(&WrittenDocument::Rejected(&d), "write the rejection")?;
            Ok((json, Vec::new()))
        }
        CombineError::OutOfMemory(m) => Err(Failure::new(rc::RANGE, m)),
        CombineError::Engine(e) => Err(e.into()),
    }
}

/// `fh_engine_combine_bytes`: `metadata` (read from `meta_c`, a metadata
/// container or a sequence container whose header is read) combined with
/// `sequence` (`seq_c`: FASTA, FHP-FASTA, GFA or GFF3; gzip/BGZF allowed),
/// its existing header replaced and the checksum stamped. The JSON is the
/// combine document; the output (plain) is returned beside it, empty on a
/// rejection. Restamping a file is this call with the file as both inputs.
/// The containers are checked before anything is read, as in the C ABI.
pub fn combine_bytes(
    engine: &Engine,
    meta_c: i32,
    metadata: &[u8],
    seq_c: i32,
    sequence: &[u8],
) -> Result<(String, Vec<u8>), Failure> {
    let meta_c = explicit_container(meta_c, "the metadata container")?;
    let seq_c = sequence_container(seq_c)?;
    match engine.combine_bytes(metadata, meta_c, sequence, seq_c) {
        Ok(combined) => {
            let Combined {
                output,
                checksum,
                header_type,
                warnings,
            } = combined;
            let json = written_json(
                &header_type,
                Some(&checksum),
                output.len() as u64,
                &warnings,
            )?;
            Ok((json, output))
        }
        Err(e) => written_error(e),
    }
}

/// A chunked combine (`fh_combine_stream_*`, interface 0.9): the engine's
/// push form, [`EngineCombineStream`], which `Engine::combine_path` (the C
/// ABI's `fh_engine_combine_file`, PyO3's `combine_path`) reads its file
/// through, fed the sequence twice; plus the pass the host is in and the
/// rejection once one happened (a rejection is a result: later calls of
/// the pass answer it again and `finish` returns its document).
pub struct CombineStream {
    stream: Option<EngineCombineStream>,
    pass: CombinePass,
    rejected: Option<String>,
}

/// The pass a chunked combine is in, as the host sees it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CombinePass {
    Hash,
    Write,
}

/// A call on a chunked combine, for its order check.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CombineCall {
    Hash,
    HashEnd,
    Write,
    Finish,
}

/// The combine document of a rejection (as [`combine_bytes`] gives it);
/// memory that runs out building it is `FH_E_RANGE`.
fn rejected_written(d: &Diagnostic) -> Result<String, Failure> {
    document(&WrittenDocument::Rejected(d), "write the rejection")
}

/// `fh_combine_stream_new`: a chunked combine of `metadata` (read from
/// `meta_c`, as [`combine_bytes`] reads it) with a sequence of `seq_c`. The
/// containers are checked first, as for [`combine_bytes`]. A rejection of
/// the metadata (it does not read, or its family does not fit the
/// container) is a stream already `rejected`; the progress says which.
pub fn combine_stream_new(
    engine: &Engine,
    meta_c: i32,
    metadata: &[u8],
    seq_c: i32,
) -> Result<(CombineStream, &'static str), Failure> {
    let meta_c = explicit_container(meta_c, "the metadata container")?;
    let seq_c = sequence_container(seq_c)?;
    let (stream, rejected) = match engine.combine_stream_bytes(metadata, meta_c, seq_c) {
        Ok(stream) => (Some(stream), None),
        Err(CombineError::Rejected(d)) => (None, Some(rejected_written(&d)?)),
        Err(CombineError::OutOfMemory(m)) => return Err(Failure::new(rc::RANGE, m)),
        Err(CombineError::Engine(e)) => return Err(e.into()),
    };
    let progress = if rejected.is_some() {
        "rejected"
    } else {
        "need-more"
    };
    Ok((
        CombineStream {
            stream,
            pass: CombinePass::Hash,
            rejected,
        },
        progress,
    ))
}

impl CombineStream {
    /// The order check, before the call's arguments: `hash` and its end in
    /// pass 1, `write` and `finish` in pass 2 (`FH_E_STATE` otherwise).
    pub fn expect(&self, call: CombineCall) -> Result<(), Failure> {
        let wanted = match call {
            CombineCall::Hash | CombineCall::HashEnd => CombinePass::Hash,
            CombineCall::Write | CombineCall::Finish => CombinePass::Write,
        };
        if self.pass == wanted {
            return Ok(());
        }
        Err(Failure::new(
            rc::STATE,
            if wanted == CombinePass::Write {
                "the first pass is not over (fh_combine_stream_hash_end comes first)"
            } else {
                "the first pass is over"
            },
        ))
    }

    /// A failure of the engine stream: a rejection is kept (`Ok(None)`),
    /// anything else is a call failure.
    fn settle(&mut self, error: CombineError) -> Result<(), Failure> {
        match error {
            CombineError::Rejected(d) => {
                let rejected = rejected_written(&d)?;
                self.stream = None;
                self.rejected = Some(rejected);
                Ok(())
            }
            CombineError::OutOfMemory(m) => Err(Failure::new(rc::RANGE, m)),
            CombineError::Engine(e) => Err(e.into()),
        }
    }

    fn live(&mut self) -> Option<&mut EngineCombineStream> {
        self.stream.as_mut()
    }
}

/// `fh_combine_stream_hash`: pass 1, `{"progress": "need-more" |
/// "rejected"}`. The whole chunk is consumed, synchronously; nothing is
/// released. After a rejection later chunks are not read.
pub fn combine_stream_hash(stream: &mut CombineStream, chunk: &[u8]) -> Result<String, Failure> {
    if let Some(live) = stream.live() {
        if let Err(e) = live.hash(chunk) {
            stream.settle(e)?;
        }
    }
    progress_json(if stream.rejected.is_some() {
        "rejected"
    } else {
        "need-more"
    })
}

/// `fh_combine_stream_hash_end`: the end of pass 1, `{"progress": "write" |
/// "rejected"}`. The checksum is computed and the stamped header built and
/// validated; pass 2 follows either way (a rejected stream answers its
/// calls `rejected`).
pub fn combine_stream_hash_end(stream: &mut CombineStream) -> Result<String, Failure> {
    if let Some(live) = stream.live() {
        if let Err(e) = live.end_hash() {
            stream.settle(e)?;
        }
    }
    stream.pass = CombinePass::Write;
    progress_json(if stream.rejected.is_some() {
        "rejected"
    } else {
        "write"
    })
}

/// `fh_combine_stream_write`: pass 2, `{"progress": "need-more" |
/// "rejected", "consumed": k}` and the output this call released (the
/// header with the first bytes). A call stops once it has released about
/// 1 MiB (less than 2.1 MiB of body in all, whatever the compression
/// ratio, beside the header the first time), so `consumed` may be less
/// than the chunk: the host feeds the rest again. A rejected stream
/// consumes nothing.
pub fn combine_stream_write(
    stream: &mut CombineStream,
    chunk: &[u8],
) -> Result<(String, Vec<u8>), Failure> {
    let respond = |p: &str, n: usize, out| Ok((consumed_json(p, n)?, out));
    let mut out = Vec::new();
    let Some(live) = stream.live() else {
        return respond("rejected", 0, out);
    };
    match live.write(chunk, &mut out) {
        Ok(n) => respond("need-more", n, out),
        Err(e) => {
            stream.settle(e)?;
            respond("rejected", 0, out)
        }
    }
}

/// `fh_combine_stream_finish`: the combine document ([`combine_bytes`]'s,
/// `output_bytes` counting every byte the writes released) and the last
/// output bytes. A second pass that differs from the first is
/// `FH_E_INVALID_ARGUMENT` (the output released is then wrong), as the
/// native combine refuses a file that changed between its reads.
pub fn combine_stream_finish(stream: CombineStream) -> Result<(String, Vec<u8>), Failure> {
    let CombineStream {
        stream,
        pass: _,
        rejected,
    } = stream;
    let Some(mut live) = stream else {
        return Ok((
            rejected.expect("a stream without its engine stream was rejected"),
            Vec::new(),
        ));
    };
    let mut out = Vec::new();
    match live.finish(&mut out) {
        Ok(summary) => {
            let fair_bioheaders_tools::CombineSummary {
                checksum,
                header_type,
                output_bytes,
                warnings,
            } = summary;
            let json = written_json(&header_type, Some(&checksum), output_bytes, &warnings)?;
            Ok((json, out))
        }
        Err(e) => {
            let changed = e.is_sequence_changed();
            match written_error(e) {
                Err(mut failure) if changed => {
                    failure.reason = Some("sequence-changed");
                    Err(failure)
                }
                other => other,
            }
        }
    }
}

/// `fh_engine_convert_bytes`: the record read from `data` (`from_c`, any
/// container but auto; a sequence container's header is read) validated
/// and written in `to_c` (metadata YAML or JSON, or a FASTA, FHP-FASTA, GFA
/// or GFF3 header). The JSON is the convert document (`checksum` null: the
/// record is not stamped); the output is returned beside it, empty on a
/// rejection. In bounded memory (interface 0.10): the convert stream fed
/// `data` in the 64 KiB pieces `Engine::convert_bytes` reads it in
/// (`Engine::try_convert_bytes`), so memory that runs out is `FH_E_RANGE`
/// and the result is otherwise `Engine::convert_bytes`'s.
pub fn convert_bytes(
    engine: &Engine,
    from_c: i32,
    data: &[u8],
    to_c: i32,
) -> Result<(String, Vec<u8>), Failure> {
    let from_c = explicit_container(from_c, "the input container")?;
    let to_c = explicit_container(to_c, "the output container")?;
    converted(engine.try_convert_bytes(data, from_c, to_c))
}

/// The convert document of a result, and its output (empty on a
/// rejection).
fn converted(result: Result<Converted, CombineError>) -> Result<(String, Vec<u8>), Failure> {
    match result {
        Ok(converted) => {
            let Converted {
                output,
                header_type,
                warnings,
            } = converted;
            let json = written_json(&header_type, None, output.len() as u64, &warnings)?;
            Ok((json, output))
        }
        Err(e) => written_error(e),
    }
}

/// A chunked convert (`fh_convert_stream_*`, interface 0.10): the engine's
/// [`EngineConvertStream`], a bounded verify stream reading the input (a
/// sequence file's header, read to its end, or a metadata file) and the
/// writer of `fh_convert_bytes`.
pub struct ConvertStream {
    stream: EngineConvertStream,
}

/// `fh_convert_stream_new`: a chunked convert from `from_c` (any container
/// but auto) into `to_c`, the containers checked as for [`convert_bytes`].
pub fn convert_stream_new(
    engine: &Engine,
    from_c: i32,
    to_c: i32,
) -> Result<ConvertStream, Failure> {
    let from_c = explicit_container(from_c, "the input container")?;
    let to_c = explicit_container(to_c, "the output container")?;
    Ok(ConvertStream {
        stream: engine.convert_stream(from_c, to_c),
    })
}

/// `fh_convert_stream_feed`: `{"progress": "need-more" | "complete"}`. The
/// whole chunk is consumed. `complete`: the read failed, so the convert is
/// rejected (`finish` gives the rejection); later chunks are not read.
/// Memory that runs out is `FH_E_RANGE` and an engine error its code: the
/// stream is then finished.
pub fn convert_stream_feed(stream: &mut ConvertStream, chunk: &[u8]) -> Result<String, Failure> {
    // A feed only reads (the rejection comes from the finish), so its
    // errors are the reader's: memory, or a call failure.
    match stream.stream.feed(chunk) {
        Ok(progress) => progress_of(progress),
        Err(e) => Err(verify_failure(e)),
    }
}

/// `fh_convert_stream_finish`: [`convert_bytes`]'s document and output for
/// the concatenated chunks.
pub fn convert_stream_finish(stream: ConvertStream) -> Result<(String, Vec<u8>), Failure> {
    converted(stream.stream.finish())
}

// ------------------------------------------------------- migrate (0.12)

/// A failed migrate call (interface 0.12; contracts/migrate.md M9.2, M13.2):
/// its code, reason and message as every binding has them, and its M9.2 error
/// document (`snake_case`, the Wasm key style). In Wasm the document is
/// written, and handed to the host, in room reserved first; when that cannot
/// be had the failure is the same without its document. The `reason` is
/// authoritative; the document may be absent near full memory. Never a trap.
fn migrate_failure(engine: &Engine, failed: layer::failure::Failure) -> Failure {
    let mut failure = Failure::new(failed.code, failed.message);
    failure.reason = failed.reason;
    let Some(error) = failed.error else {
        return failure;
    };
    let document = write_in_room(
        &ErrorDocument::new(&error, engine),
        KeyStyle::Snake,
        "write the migrate error document",
        &mut room,
    );
    drop(error);
    failure.document = document.ok().and_then(|d| String::from_utf8(d).ok());
    if failure.document.is_some() {
        let bytes = failure.json_bytes(failure.document.as_deref());
        let plan = RoomPlan::text("hand the migrate error to the host", bytes);
        if room(&plan).is_err() {
            failure.document = None;
        }
    }
    failure
}

/// Reserve the room of `plan` (Wasm only).
fn room(plan: &RoomPlan) -> Result<(), layer::failure::Failure> {
    reserve_room(plan.bytes, plan.what).map_err(|f| layer::failure::Failure::new(f.code, f.message))
}

/// [`room`] for a migrate call: `FH_E_RANGE` with the out-of-memory error
/// document when it cannot be had.
fn migrate_room(plan: &RoomPlan) -> Result<(), layer::failure::Failure> {
    room(plan).map_err(|f| layer::failure::Failure::migrate(MigrateError::out_of_memory(f.message)))
}

/// The largest allocation the module's emergency block is released for.
pub(crate) const EMERGENCY_SERVES: usize = 4 << 10;

/// Room for the small blocks a call allocates before it plans any (its
/// engine or stream, an argument's or a state error): false when it cannot
/// be had. Past what the emergency block serves: a smaller room would be had
/// from that block at full memory, and the call's first large buffer would
/// then take the rest of it, leaving nothing for the failure that follows.
///
/// No message is built when it cannot be had: at full memory even that would
/// spend the emergency block, for a call that must leave everything as it was.
pub fn begin_call() -> bool {
    let plan = RoomPlan::call("begin the call");
    let bytes = plan.bytes.max(EMERGENCY_SERVES + 1);
    !cfg!(target_arch = "wasm32")
        || crate::oracle::try_room(&mut Vec::new(), bytes, plan.what).is_ok()
}

/// Host misuse of a migrate stream's state: `FH_E_STATE`, plain text, no
/// document (T054a item 29: it says nothing about the input).
fn migrate_state(message: &str) -> Failure {
    Failure::new(rc::STATE, message)
}

/// `FH_C_*` for migrate: an unknown value is `bad-options`, as in the C ABI.
fn migrate_container(engine: &Engine, c: i32) -> Result<Container, Failure> {
    container(c).map_err(|_| {
        let message = format!("container {c} is not an FH_C_* value");
        migrate_failure(engine, layer::failure::Failure::bad_argument(message))
    })
}

/// The M9 document of `m` (`snake_case`, `Migration::to_json`'s bytes),
/// counted, then written into one buffer of its exact size: a document that
/// does not fit is `FH_E_RANGE` (with the out-of-memory error document when
/// that fits), never a trap.
fn migration_document(engine: &Engine, m: &Migration) -> Result<String, Failure> {
    let written = write_in_room(
        &MigrationDocument::new(m, engine),
        KeyStyle::Snake,
        "write the migrate document",
        &mut room,
    );
    match written {
        Ok(text) => Ok(String::from_utf8(text).expect("JSON is UTF-8")),
        Err(f) if f.code == rc::RANGE => {
            let message = format!("{}: handing the migrate document to the host", f.message);
            let error = MigrateError::out_of_memory_after(message, m);
            Err(migrate_failure(
                engine,
                layer::failure::Failure::migrate(error),
            ))
        }
        Err(f) => Err(migrate_failure(engine, f)),
    }
}

/// `fh_migrate_bytes` (interface 0.12; `Engine::migrate_bytes`,
/// contracts/migrate.md M2, M13.2): the input held whole, `c` any `FH_C_*`
/// value, `options` the options document (empty: the defaults). The JSON
/// is the M9 document (`snake_case`); the output (`migrated` without
/// `check_only`) is returned beside it, empty otherwise. A failure carries
/// the M9.2 document.
pub fn migrate_bytes(
    engine: &Engine,
    c: i32,
    input: &[u8],
    options: &[u8],
) -> Result<(String, Vec<u8>), Failure> {
    let container = migrate_container(engine, c)?;
    let mut m = layer::options::migrate(engine, options, &mut migrate_room)
        .and_then(|options| {
            layer::calls::migrate_bytes(engine, container, input, &options, &mut migrate_room)
        })
        .map_err(|f| migrate_failure(engine, f))?;
    let output = m.output.take().unwrap_or_default();
    let json = migration_document(engine, &m)?;
    Ok((json, output))
}

/// A chunked migrate (`fh_migrate_stream_*`, interface 0.12): the engine's
/// push form, [`EngineMigrateStream`], fed the input twice; the pass the
/// host is in; the document once pass 1 decided the input does not
/// migrate (`done`); and the engine, for the documents' provenance.
pub struct MigrateStream {
    stream: Option<EngineMigrateStream>,
    engine: Engine,
    pass: MigratePass,
    done: Option<String>,
    /// The options' room in each call after the stream is made.
    later: RoomPlan,
}

/// The pass a chunked migrate is in, as the host sees it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MigratePass {
    Hash,
    Write,
    /// Pass 1 ended with every status but `migrated` (or a `check_only`
    /// run): no pass 2, `finish` returns the document.
    Done,
}

/// A call on a chunked migrate, for its order check.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum MigrateCall {
    Hash,
    HashEnd,
    Write,
    Finish,
}

impl MigrateStream {
    /// The order check, before the call's arguments (`FH_E_STATE`, plain
    /// text): `hash` and its end in pass 1, `write` in pass 2, `finish` in
    /// pass 2 or once pass 1 said `done`.
    pub fn expect(&self, call: MigrateCall) -> Result<(), Failure> {
        match (call, self.pass) {
            (MigrateCall::Hash | MigrateCall::HashEnd, MigratePass::Hash)
            | (MigrateCall::Write, MigratePass::Write)
            | (MigrateCall::Finish, MigratePass::Write | MigratePass::Done) => Ok(()),
            (MigrateCall::Write | MigrateCall::Finish, MigratePass::Hash) => Err(migrate_state(
                "the first pass is not over (fh_migrate_stream_hash_end comes first)",
            )),
            (MigrateCall::Write, MigratePass::Done) => Err(migrate_state(
                "the input does not migrate: there is no second pass \
                 (fh_migrate_stream_finish returns the document)",
            )),
            (MigrateCall::Hash | MigrateCall::HashEnd, _) => {
                Err(migrate_state("the first pass is over"))
            }
        }
    }

    fn live(&mut self) -> Result<&mut EngineMigrateStream, Failure> {
        if self.stream.is_some() {
            migrate_room(&self.later).map_err(|f| migrate_failure(&self.engine, f))?;
        }
        self.stream
            .as_mut()
            .ok_or_else(|| migrate_state("the migrate stream is finished"))
    }
}

/// `fh_migrate_stream_new`: a chunked migrate of `c` (any `FH_C_*` value)
/// with `options` (the options document; empty: the defaults). M3.1 step 1
/// (the options alone) is decided here: a usage error is a call failure
/// with the M9.2 document.
pub fn migrate_stream_new(
    engine: &Engine,
    c: i32,
    options: &[u8],
) -> Result<MigrateStream, Failure> {
    let container = migrate_container(engine, c)?;
    let (stream, later) = layer::options::migrate(engine, options, &mut migrate_room)
        .and_then(|options| {
            layer::calls::migrate_stream(engine, container, options, &mut migrate_room)
        })
        .map_err(|f| migrate_failure(engine, f))?;
    Ok(MigrateStream {
        stream: Some(stream),
        engine: engine.clone(),
        pass: MigratePass::Hash,
        done: None,
        later,
    })
}

/// `fh_migrate_stream_hash`: pass 1, `{"progress": "need-more"}`. The whole
/// chunk is consumed; nothing is released. A refusal is decided at the end
/// of the pass, so there is no `rejected` here; a usage error found once
/// the header block has ended (M3.1 step 2: `no-target`,
/// `reserved-pointer`) is a call failure with the M9.2 document.
pub fn migrate_stream_hash(stream: &mut MigrateStream, chunk: &[u8]) -> Result<String, Failure> {
    let engine = stream.engine.clone();
    stream
        .live()?
        .hash(chunk)
        .map_err(|e| migrate_failure(&engine, layer::failure::Failure::migrate(e)))?;
    migrate_room(&RoomPlan::call(ANSWER)).map_err(|f| migrate_failure(&engine, f))?;
    Ok(json!({ "progress": "need-more" }).to_string())
}

/// `fh_migrate_stream_hash_end`: the end of pass 1. `{"progress":
/// "write", "output_bytes": n}` when the input migrates (not
/// `check_only`): feed it again to `write`, then `finish`. Otherwise
/// `{"progress": "done", "document": {...}}` with the M9 document, which
/// `finish` returns again (no pass 2).
pub fn migrate_stream_hash_end(stream: &mut MigrateStream) -> Result<String, Failure> {
    let engine = stream.engine.clone();
    let phase = stream
        .live()?
        .end_hash()
        .map_err(|e| migrate_failure(&engine, layer::failure::Failure::migrate(e)))?;
    match phase {
        MigratePhase::Write { output_bytes, .. } => {
            stream.pass = MigratePass::Write;
            Ok(json!({ "progress": "write", "output_bytes": output_bytes }).to_string())
        }
        MigratePhase::Done(m) => {
            stream.stream = None;
            let document = migration_document(&engine, &m)?;
            drop(m);
            let head = br#"{"progress":"done","document":"#;
            let bytes = head.len() + document.len() + 1;
            let plan = RoomPlan::text("hand the migrate document to the host", Some(bytes));
            let mut out = Vec::new();
            if room(&plan).is_err() || out.try_grow_exact(bytes).is_err() {
                let error = MigrateError::out_of_memory(
                    "memory ran out handing the migrate document to the host",
                );
                return Err(migrate_failure(
                    &engine,
                    layer::failure::Failure::migrate(error),
                ));
            }
            out.extend_from_slice(head);
            out.extend_from_slice(document.as_bytes());
            out.push(b'}');
            stream.done = Some(document);
            stream.pass = MigratePass::Done;
            Ok(String::from_utf8(out).expect("JSON is UTF-8"))
        }
        _ => Err(migrate_failure(
            &engine,
            layer::failure::Failure::migrate(MigrateError::from(EngineError::Internal {
                message: "a migrate phase this interface does not know".into(),
            })),
        )),
    }
}

/// `fh_migrate_stream_write`: pass 2, `{"progress": "need-more",
/// "consumed": k}` and the output this call released (the header first).
/// A call stops once it has released its output budget (about 1 MiB), so
/// `consumed` may be less than the chunk: the host feeds the rest again.
/// The output is provisional until `finish` returns `migrated` (T054a item
/// 27): a metadata input's output comes whole from `finish`.
pub fn migrate_stream_write(
    stream: &mut MigrateStream,
    chunk: &[u8],
) -> Result<(String, Vec<u8>), Failure> {
    let engine = stream.engine.clone();
    let mut out = Vec::new();
    let consumed = stream
        .live()?
        .write(chunk, &mut out)
        .map_err(|e| migrate_failure(&engine, layer::failure::Failure::migrate(e)))?;
    Ok((
        json!({ "progress": "need-more", "consumed": consumed }).to_string(),
        out,
    ))
}

/// `fh_migrate_stream_finish`: the M9 document and the last output bytes
/// (a metadata output whole). When the second pass differed from the
/// first the status is `refused` (`MIGRATE.input-changed`, M12) and the
/// data is empty: the output already released is wrong, discard it. After
/// `done` it is that document, with no data.
pub fn migrate_stream_finish(stream: MigrateStream) -> Result<(String, Vec<u8>), Failure> {
    let MigrateStream {
        stream,
        engine,
        pass: _,
        done,
        later,
    } = stream;
    let Some(mut live) = stream else {
        return Ok((
            done.expect("a stream without its engine stream is done"),
            Vec::new(),
        ));
    };
    migrate_room(&later).map_err(|f| migrate_failure(&engine, f))?;
    let mut out = Vec::new();
    let m = live
        .finish(&mut out)
        .map_err(|e| migrate_failure(&engine, layer::failure::Failure::migrate(e)))?;
    drop(live);
    if m.status != MigrateStatus::Migrated {
        out = Vec::new();
    }
    let json = migration_document(&engine, &m)?;
    Ok((json, out))
}

/// `fh_migrate_ledger_merge` (interface 0.12; M8): the ledger document
/// (`snake_case`, `Ledger::rewrite_json`) with `entry` (a report's
/// `ledger_entry`, or empty/`null` to normalise) merged into `ledger` (the
/// current ledger's text; empty or only white space is an empty ledger,
/// named `ledger` in messages). The JSON is `{"ledger_bytes": n}` and the
/// ledger is the result's data. A ledger that does not read, or that this
/// engine cannot write back without dropping data, is `bad-ledger`; a
/// conflicting entry `ledger-conflict` (M8.1); both `FH_E_INVALID_ARGUMENT`
/// with the M9.2 document. This call cannot know whether the output the
/// entry names is in place: the host writes the ledger only after it
/// committed that output (M8.3).
pub fn ledger_merge(
    engine: &Engine,
    ledger: &[u8],
    entry: &[u8],
) -> Result<(String, Vec<u8>), Failure> {
    let text = layer::options::ledger_entry(engine, entry, &mut migrate_room)
        .and_then(|entry| layer::calls::ledger_merge(engine, ledger, entry, &mut migrate_room))
        .map_err(|f| migrate_failure(engine, f))?;
    Ok((json!({ "ledger_bytes": text.len() }).to_string(), text))
}

/// `FH_PL_REQUIRE_ALL`: promote every unchecked claim to a failure.
pub const PL_REQUIRE_ALL: u32 = 1;

/// One candidate parent of [`verify_parent_links`], as the host passed it:
/// its label (UTF-8, display text only), its container code (`FH_C_*`,
/// `FH_C_AUTO` sniffing its content) and its bytes (gzip/BGZF allowed).
#[derive(Clone, Copy, Debug)]
pub struct Parent<'a> {
    /// The label's bytes.
    pub label: &'a [u8],
    /// The container code.
    pub container: i32,
    /// The parent's bytes.
    pub bytes: &'a [u8],
}

/// The parents of a [`verify_parent_links`] call: the Wasm export reads
/// them from the host's descriptor table, a native caller from a slice.
/// `get` may fail (a NULL pointer with a nonzero length).
pub trait Parents<'a> {
    /// How many parents there are.
    fn count(&self) -> usize;
    /// Parent `i` (`i < count()`).
    fn get(&self, i: usize) -> Result<Parent<'a>, Failure>;
}

impl<'a> Parents<'a> for [Parent<'a>] {
    fn count(&self) -> usize {
        self.len()
    }

    fn get(&self, i: usize) -> Result<Parent<'a>, Failure> {
        Ok(self[i])
    }
}

/// `fh_engine_verify_parent_links` on bytes (rule C3): the target's
/// `derivedFrom` claims checked against the parents, each identified by its
/// 0-based index. `flags` is 0 or [`PL_REQUIRE_ALL`].
///
/// The arguments are checked first, in the C ABI's order where it has one:
/// the target container, the flags, then each parent (its container and
/// label, as `fh_parent_set_add` checks them), then the engine's limits
/// (more parents than `parent_link_parents`, a label over
/// `parent_link_label_bytes`), all before anything sized by the parents is
/// allocated. Then `Engine::try_verify_parent_links_with` reads the inputs, and
/// the document is written ([`ParentLinksDocument`]). Memory that runs out
/// (in Wasm, where working room is reserved before each step) is
/// `FH_E_RANGE`, never a verdict.
pub fn verify_parent_links<'a, P: Parents<'a> + ?Sized>(
    engine: &Engine,
    target_c: i32,
    target: &[u8],
    parents: &P,
    flags: u32,
) -> Result<String, Failure> {
    let bad = |m: String| Failure::new(rc::INVALID_ARGUMENT, m);
    let target_container =
        container(target_c).map_err(|_| bad("unknown target container".to_owned()))?;
    if flags & !PL_REQUIRE_ALL != 0 {
        return Err(bad(format!("unknown flags {flags:#x}")));
    }
    let count = parents.count();
    for i in 0..count {
        let p = parents.get(i)?;
        std::str::from_utf8(p.label).map_err(|_| bad(format!("parent {i}: label is not UTF-8")))?;
        container(p.container).map_err(|_| bad(format!("parent {i}: unknown container")))?;
    }
    let input = |i: usize| {
        // Each parent was read and checked above.
        let p = parents.get(i).expect("checked above");
        ParentInput {
            label: std::str::from_utf8(p.label).expect("checked above"),
            container: container(p.container).expect("checked above"),
            bytes: p.bytes,
        }
    };
    let opts = ParentLinkOptions {
        require_all: flags & PL_REQUIRE_ALL != 0,
        target_container,
    };
    // The engine checks its limits (once) before anything sized by the
    // parents is allocated.
    let report = match engine.try_verify_parent_links_with(target, count, &input, &opts) {
        Ok(report) => report,
        Err(ParentLinkError::Engine(e)) => return Err(e.into()),
        Err(ParentLinkError::OutOfMemory(m)) => return Err(Failure::new(rc::RANGE, m)),
    };
    document(
        &ParentLinksDocument(&report),
        "write the parent-link document",
    )
}

/// Reserve and release `bytes` of room to `what` (Wasm only): `FH_E_RANGE`
/// when they cannot be had.
fn reserve_room(bytes: usize, what: &'static str) -> Result<(), Failure> {
    if !cfg!(target_arch = "wasm32") {
        return Ok(());
    }
    let mut room = Vec::<u8>::new();
    if crate::oracle::try_room(&mut room, bytes, what).is_err() {
        return Err(Failure::new(
            rc::RANGE,
            format!(
                "memory ran out reserving room to {what} ({bytes} bytes); use a host with more \
                 memory"
            ),
        ));
    }
    Ok(())
}

// ----------------------------------------------------------------- FHGM

/// `FH_FHGM_ENABLED`: open the lane (the reference's
/// `BIOHEADERS_EXPERIMENTAL_FHGM`).
pub const FHGM_ENABLED: u32 = 1;
/// Request D4 evidence without changing existing raw callers.
pub const FHGM_EVIDENCE: u32 = 4;
/// `FH_FHGM_NATIVE`: the published native contract 0.1.
pub const FHGM_NATIVE: i32 = 0;
/// `FH_FHGM_DRAFT`: the historical owning V7 snapshot.
pub const FHGM_DRAFT: i32 = 1;

/// The prior snapshots of an [`fhgm_check_models`] call: the Wasm export
/// reads them from the host's descriptor table, a native caller from a
/// slice. `check` judges the table itself (once the flags and the contract
/// are checked); `get` may fail (a NULL pointer with a nonzero length).
pub trait Predecessors<'a> {
    /// The table's own check.
    fn check(&self) -> Result<(), Failure> {
        Ok(())
    }
    /// How many predecessors there are (after `check`).
    fn count(&self) -> usize;
    /// Predecessor `i` (`i < count()`).
    fn get(&self, i: usize) -> Result<&'a [u8], Failure>;
}

impl<'a> Predecessors<'a> for [&'a [u8]] {
    fn count(&self) -> usize {
        self.len()
    }

    fn get(&self, i: usize) -> Result<&'a [u8], Failure> {
        Ok(self[i])
    }
}

/// `fh_engine_fhgm_check_models` on bytes: the selected FHGM model checks
/// over one carrier's exact bytes (as the reference's library receives
/// them: already decompressed), with the prior snapshots `predecessors`,
/// the only history a revision pointer resolves against. `contract` is
/// [`FHGM_NATIVE`] or [`FHGM_DRAFT`]; `flags` combines [`FHGM_ENABLED`] and [`FHGM_EVIDENCE`].
///
/// The arguments are checked first, in the C ABI's order: the flags, the
/// contract, then the predecessors (the table, then each in turn), before
/// anything sized by them is allocated. Then
/// `Engine::try_fhgm_check_models` runs, and the document is written
/// ([`FhgmDocument`]). Memory that runs out (in Wasm, where working room
/// is reserved before each step) is `FH_E_RANGE`, never a verdict.
pub fn fhgm_check_models<'a, P: Predecessors<'a> + ?Sized>(
    engine: &Engine,
    data: &[u8],
    predecessors: &P,
    contract: i32,
    flags: u32,
) -> Result<String, Failure> {
    let bad = |m: String| Failure::new(rc::INVALID_ARGUMENT, m);
    if flags & !(FHGM_ENABLED | FHGM_EVIDENCE) != 0 {
        return Err(bad(format!("unknown flags {flags:#x}")));
    }
    let contract = match contract {
        FHGM_NATIVE => FhgmContract::Native,
        FHGM_DRAFT => FhgmContract::Draft,
        _ => {
            return Err(bad(
                "contract must be FH_FHGM_NATIVE or FH_FHGM_DRAFT".to_owned()
            ));
        }
    };
    predecessors.check()?;
    let count = predecessors.count();
    for i in 0..count {
        predecessors.get(i)?;
    }
    let mut views: Vec<&[u8]> = Vec::new();
    if views.try_grow_exact(count).is_err() {
        return Err(Failure::new(
            rc::RANGE,
            format!(
                "memory ran out holding the table of {count} predecessors; use a host with more \
                 memory"
            ),
        ));
    }
    // Each predecessor was read and checked above.
    views.extend((0..count).map(|i| predecessors.get(i).expect("checked above")));
    let options = FhgmOptions {
        enabled: flags & FHGM_ENABLED != 0,
        contract,
    };
    match engine.try_fhgm_report(data, &views, options, flags & FHGM_EVIDENCE != 0) {
        Ok(report) => fhgm_document(Ok(&report)),
        Err(FhgmTryError::Fhgm(FhgmError::Engine(e))) => Err(e.into()),
        Err(FhgmTryError::Fhgm(e)) => fhgm_document(Err(&e)),
        Err(FhgmTryError::OutOfMemory(m)) => Err(Failure::new(rc::RANGE, m)),
    }
}

fn fhgm_document(result: Result<&FhgmReport, &FhgmError>) -> Result<String, Failure> {
    let doc = FhgmDocument::new(result).map_err(|e| Failure::from(e.clone()))?;
    document(&doc, "write the FHGM document")
}
