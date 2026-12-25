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
use fair_bioheaders_tools::fhgm::{Pointer, RuleEvidence, SnapshotEvidence};
use fair_bioheaders_tools::header_report::container_for_name as name_container;
use fair_bioheaders_tools::migrate::MigrateStream as EngineMigrateStream;
use fair_bioheaders_tools::migrate::{
    Edit, Ledger, LedgerEntry, MigrateError, MigrateOptions, MigratePhase, MigrateStatus,
    Migration, PatchOperation,
};
use fair_bioheaders_tools::yaml::YamlLimits;
use fair_bioheaders_tools::{
    ChecksumResult, Claim, ClaimVerdict, CombineError, Combined, Container, Converted, Diagnostic,
    Engine, EngineBuilder, EngineError, GenomeInput, HeaderReport, HeaderReportError, LayerResult,
    LimitKind, Location, NotCheckedReason, Operation, ParentDisposition, ParentInput,
    ParentLinkError, ParentLinkOptions, ParentLinkReport, ParentRow, Progress, Provenance,
    ReferenceParent, Report, Selection, SeqCol, SeqColDigester, SeqColError, SeqColLevel1,
    StripBytesError, StripError, StripSummary, Stripper, Value, Verifier, VerifyError, VitalStats,
    VitalStatsError,
};
use fair_bioheaders_tools::{FhgmContract, FhgmError, FhgmOptions, FhgmReport, FhgmTryError};
use serde_json::{Map, Value as Json, json};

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
    /// `fh_error_message` carries it in `camelCase`; `None` for every
    /// other failure, and for host misuse of a migrate stream's state
    /// (`FH_E_STATE`, plain text: T054a item 29).
    pub document: Option<Box<Json>>,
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
    /// call's M9.2 error document, interface 0.12) when it has one.
    pub fn to_json(&self) -> String {
        let mut doc = json!({
            "error": rc_name(self.code),
            "code": self.code,
            "message": self.message,
        });
        if let Some(reason) = self.reason {
            doc["reason"] = json!(reason);
        }
        let text = doc.to_string();
        let Some(document) = &self.document else {
            return text;
        };
        // Written after the head, not cloned into its tree: the document is
        // the failure's largest part.
        let mut out = text.into_bytes();
        out.pop();
        out.extend_from_slice(b",\"document\":");
        serde_json::to_writer(&mut out, document).expect("a Vec takes the bytes");
        out.push(b'}');
        String::from_utf8(out).expect("JSON is UTF-8")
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
/// optional; an unknown key or limit is `FH_E_INVALID_ARGUMENT`.
pub fn engine_new(options: &[u8]) -> Result<Engine, Failure> {
    let mut builder = EngineBuilder::new();
    if !options.is_empty() {
        let bad = |m: String| Failure::new(rc::INVALID_ARGUMENT, m);
        let parsed: Json = serde_json::from_slice(options)
            .map_err(|e| bad(format!("options are not JSON: {e}")))?;
        let Json::Object(map) = parsed else {
            return Err(bad("options must be a JSON object".into()));
        };
        for (key, value) in &map {
            match key.as_str() {
                "profile" => {
                    let id = value
                        .as_str()
                        .ok_or_else(|| bad("profile must be a string".into()))?;
                    builder = builder.profile(id);
                }
                "limits" | "raise_limits" => {
                    let Json::Object(limits) = value else {
                        return Err(bad(format!("{key} must be an object")));
                    };
                    for (name, n) in limits {
                        let kind = LimitKind::ALL
                            .into_iter()
                            .find(|k| k.as_str() == name)
                            .ok_or_else(|| bad(format!("unknown limit {name:?}")))?;
                        let n = n
                            .as_u64()
                            .ok_or_else(|| bad(format!("limit {name} must be an integer >= 0")))?;
                        builder = if key == "limits" {
                            builder.limit(kind, n)
                        } else {
                            builder.raise_limit(kind, n)
                        };
                    }
                }
                "draft_lanes" => {
                    let lanes = value
                        .as_array()
                        .ok_or_else(|| bad("draft_lanes must be an array".into()))?;
                    for lane in lanes {
                        let lane = lane
                            .as_str()
                            .ok_or_else(|| bad("a draft lane must be a string".into()))?;
                        builder = builder.draft_lane(lane);
                    }
                }
                other => return Err(bad(format!("unknown option {other:?}"))),
            }
        }
    }
    Ok(builder.build()?)
}

/// Engine identity: versions, capabilities and provenance (with the limits
/// applied).
pub fn info(engine: &Engine) -> String {
    let caps = engine.capabilities();
    json!({
        "engine_version": Engine::version(),
        "abi_version": format!("{}.{}", fair_bioheaders_tools::ABI_VERSION.0, fair_bioheaders_tools::ABI_VERSION.1),
        "wasm_interface": format!("{}.{}", WASM_INTERFACE.0, WASM_INTERFACE.1),
        "capabilities": {
            "profiles": caps.profiles,
            "containers": caps.containers,
            "draft_lanes": caps.draft_lanes,
            "rules": caps.rules,
        },
        "provenance": provenance(engine.provenance()),
    })
    .to_string()
}

fn provenance(p: &Provenance) -> Json {
    let Provenance {
        engine_version,
        abi_version,
        bundle_id,
        bundle_manifest_sha256,
        spec_commit,
        profile_id,
        profile_sha256,
        limits_applied,
    } = p;
    let mut limits = Map::new();
    for (kind, value, raised) in limits_applied {
        limits.insert(kind.clone(), json!({"value": value, "raised": raised}));
    }
    json!({
        "engine_version": engine_version,
        "abi_version": abi_version,
        "bundle_id": bundle_id,
        "bundle_manifest_sha256": bundle_manifest_sha256,
        "spec_commit": spec_commit,
        "profile_id": profile_id,
        "profile_sha256": profile_sha256,
        "limits_applied": limits,
    })
}

/// A diagnostic, with the C ABI's fields (`FH_DIAG_*`).
pub fn diagnostic(d: &Diagnostic) -> Json {
    let Diagnostic {
        severity,
        code,
        rule,
        layer,
        message,
        location,
    } = d;
    let Location {
        header_line,
        byte_offset,
        byte_len,
        json_pointer,
    } = location;
    json!({
        "severity": severity.as_str(),
        "code": code,
        "rule": rule,
        "layer": layer.as_str(),
        "message": message,
        "header_line": header_line,
        "byte_offset": byte_offset,
        "byte_len": byte_len,
        "json_pointer": json_pointer,
    })
}

/// Metadata as JSON with exact numbers: an integer as its digits, a decimal
/// as its canonical exact text (an integral decimal keeps `.0`), never
/// rounded through binary floating point. Object keys keep source order.
pub fn metadata(v: &Value) -> Json {
    v.to_json()
}

/// A report (`fh_result`), every field.
pub fn report(r: &Report) -> String {
    report_json(r).to_string()
}

/// [`report`] in bounded memory (interface 0.10): room for its JSON tree
/// reserved and released first (Wasm only), then the document counted and
/// written into one buffer of exactly its size, reserved fallibly, so a
/// report that does not fit is `FH_E_RANGE`, never a trap. The bytes are
/// [`report`]'s.
pub fn report_document(r: &Report) -> Result<String, Failure> {
    reserve_room(
        DOCUMENT_FIXED.saturating_add(report_tree(r)),
        "write the report",
    )?;
    exact_document(&report_json(r))
}

/// A bounded read's failure: running out of memory is the host's condition
/// (`FH_E_RANGE`), not a verdict.
fn verify_failure(error: VerifyError) -> Failure {
    match error {
        VerifyError::Engine(e) => e.into(),
        VerifyError::OutOfMemory(m) => Failure::new(rc::RANGE, m),
    }
}

fn report_json(r: &Report) -> Json {
    let Report {
        outcome,
        layers,
        diagnostics,
        selection,
        checksum,
        metadata: meta,
        provenance: prov,
        container,
    } = r;
    let layers: Vec<Json> = layers
        .iter()
        .map(|l| {
            let LayerResult {
                layer,
                status,
                not_run_reason,
            } = l;
            json!({
                "layer": layer.as_str(),
                "status": status.as_str(),
                "not_run_reason": not_run_reason.as_ref().map(ToString::to_string),
            })
        })
        .collect();
    let selection = selection.as_ref().map(|s| {
        let Selection {
            header_type,
            release,
            schema_file,
            schema_sha256,
            rule,
            draft,
        } = s;
        json!({
            "header_type": header_type,
            "release": release,
            "schema_file": schema_file,
            "schema_sha256": schema_sha256,
            "rule": rule,
            "draft": draft,
        })
    });
    let checksum = checksum.as_ref().map(|c| {
        let ChecksumResult {
            stated,
            computed,
            matches,
            covered_bytes,
        } = c;
        json!({
            "stated": stated,
            "computed": computed,
            "matches": matches,
            "covered_bytes": covered_bytes,
        })
    });
    json!({
        "outcome": outcome.as_str(),
        "container": container.as_str(),
        "layers": layers,
        "diagnostics": diagnostics.iter().map(diagnostic).collect::<Vec<_>>(),
        "selection": selection,
        "checksum": checksum,
        "metadata": meta.as_ref().map(metadata),
        "provenance": provenance(prov),
    })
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

fn progress_of(progress: Progress) -> String {
    let progress = match progress {
        Progress::NeedMore => "need-more",
        Progress::Complete => "complete",
    };
    json!({ "progress": progress }).to_string()
}

/// `fh_stream_feed`: `{"progress": "need-more" | "complete"}`. After
/// `complete` a validate stream needs no more input (its verdict is
/// decided); a verify stream reads to the end for the checksum. Memory that
/// runs out is `FH_E_RANGE` (the stream is then finished).
pub fn stream_feed(stream: &mut Verifier, chunk: &[u8]) -> Result<String, Failure> {
    Ok(progress_of(stream.try_feed(chunk).map_err(verify_failure)?))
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
    let result = engine.gff3_header_report(label, data, genome);
    let mut out = json!({
        "status": "report",
        "report": null,
        "inexact": [],
        "reference_raises": null,
        "raised": null,
        "diagnostic": null,
    });
    match result {
        Ok(r) => {
            let HeaderReport {
                present,
                header_type,
                placement,
                yaml,
                checksum,
                schema,
                genome_link,
                genome_match,
                genome_detail,
                warnings,
                inexact,
                reference_raises,
            } = r;
            let check = |c: &fair_bioheaders_tools::Check| {
                let fair_bioheaders_tools::Check { ok, message } = c;
                json!({"ok": ok, "message": message})
            };
            out["report"] = json!({
                "present": present,
                "header_type": header_type,
                "placement": check(&placement),
                "yaml": check(&yaml),
                "checksum": check(&checksum),
                "schema": check(&schema),
                "genome_link": check(&genome_link),
                "genome_match": genome_match.map(|m| m.as_str()),
                "genome_detail": genome_detail,
                "warnings": warnings,
            });
            out["inexact"] = json!(inexact);
            if let Some((kind, message)) = reference_raises {
                out["reference_raises"] = json!({"type": kind, "message": message});
            }
        }
        Err(HeaderReportError::Raised {
            python_type,
            message,
            message_exact,
        }) => {
            out["status"] = json!("raised");
            out["raised"] =
                json!({"type": python_type, "message": message, "exact": message_exact});
        }
        Err(HeaderReportError::Limit(d)) => {
            out["status"] = json!("limit");
            out["diagnostic"] = diagnostic(&d);
        }
        Err(HeaderReportError::Engine(e)) => return Err(e.into()),
    }
    Ok(out.to_string())
}

fn is_sequence(c: Container) -> bool {
    matches!(
        c,
        Container::Fasta | Container::FhpFasta | Container::Gfa | Container::Gff3
    )
}

/// The strip document of a successful strip: the PyO3 `strip_bytes` /
/// `strip_stream` shape without the payload.
fn stripped_json(summary: StripSummary) -> String {
    let StripSummary {
        header_lines,
        header_bytes,
        payload_bytes,
    } = summary;
    json!({
        "status": "stripped",
        "header_lines": header_lines,
        "header_bytes": header_bytes,
        "payload_bytes": payload_bytes,
        "written_bytes": payload_bytes,
        "diagnostic": null,
    })
    .to_string()
}

/// The strip document of a rejection; `written_bytes` is the payload
/// already handed to the caller (0 on the all-or-nothing path).
fn rejected_json(d: &Diagnostic, written_bytes: u64) -> String {
    json!({
        "status": "rejected",
        "header_lines": null,
        "header_bytes": null,
        "payload_bytes": null,
        "written_bytes": written_bytes,
        "diagnostic": diagnostic(d),
    })
    .to_string()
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
        Ok((payload, summary)) => Ok((stripped_json(summary), payload)),
        // The atomic path returns nothing on a rejection, so no byte
        // reached the caller (PyO3 reports 0 the same way).
        Err(StripBytesError::Strip(StripError::Framing {
            diagnostic: d,
            written_bytes: _,
        })) => Ok((rejected_json(&d, 0), Vec::new())),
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

/// Working room a strip stream call reserves and releases (Wasm only, after
/// its payload buffer is sized): for what the call allocates infallibly
/// (the gzip decoder, about 110 KiB, made at the first push of a gzip
/// input; the framer's few bytes; a diagnostic; the result).
const STRIP_STREAM_ROOM: usize = 256 << 10;

/// A strip stream call's memory (review of #318, P2-2): the payload buffer
/// sized fallibly before the call, then the working room beside it.
fn reserve_strip_call(stripper: &mut Stripper, chunk: &[u8]) -> Result<(), Failure> {
    if !cfg!(target_arch = "wasm32") {
        return Ok(());
    }
    let mut room = Vec::<u8>::new();
    if !stripper.reserve_feed(chunk)
        || crate::oracle::try_room(&mut room, STRIP_STREAM_ROOM, "strip in chunks").is_err()
    {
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
    let progress = |p: &str, n: usize| json!({ "progress": p, "consumed": n }).to_string();
    let Some(stripper) = stream.stripper.as_mut() else {
        return Ok((progress("rejected", 0), Vec::new()));
    };
    reserve_strip_call(stripper, chunk)?;
    let mut out = Vec::new();
    match stripper.feed(chunk, &mut out) {
        Ok(n) => Ok((progress("need-more", n), out)),
        Err(_) if stripper.out_of_memory() => Err(strip_stream_out_of_memory()),
        Err(StripError::Framing {
            diagnostic,
            written_bytes,
        }) => {
            stream.stripper = None;
            stream.rejected = Some(rejected_json(&diagnostic, written_bytes));
            Ok((progress("rejected", 0), out))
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
    reserve_strip_call(&mut stripper, &[])?;
    let mut out = Vec::new();
    match stripper.end(&mut out) {
        Ok(summary) => Ok((stripped_json(summary), out)),
        Err(_) if stripper.out_of_memory() => Err(strip_stream_out_of_memory()),
        Err(StripError::Framing {
            diagnostic,
            written_bytes,
        }) => Ok((rejected_json(&diagnostic, written_bytes), out)),
        Err(StripError::Engine(e)) => Err(e.into()),
    }
}

/// The SeqCol document (the PyO3 `seqcol_bytes` dict): `status`
/// (`computed`, `rejected` with the framing `diagnostic`, or `not-utf8`
/// with the reference's `message`), the level-0 `digest`, the `level1`
/// digests, the level-2 arrays `names`, `lengths` and `sequences`, and the
/// reading's `warnings`. A call failure is a [`Failure`].
fn seqcol_json(result: Result<SeqCol, SeqColError>) -> Result<String, Failure> {
    let collection = match result {
        Ok(c) => c,
        Err(error) => {
            let mut out = json!({
                "status": "computed",
                "digest": null,
                "level1": null,
                "names": [],
                "lengths": [],
                "sequences": [],
                "warnings": [],
                "message": null,
                "diagnostic": null,
            });
            match error {
                // A limit stop is reported as the seqcol_memory_bytes limit's
                // rejection (`LIMIT.seqcol-memory-bytes`, interface 0.5), as in the
                // PyO3 and C bindings.
                SeqColError::Framing(d) | SeqColError::Limit(d) => {
                    out["status"] = json!("rejected");
                    out["diagnostic"] = diagnostic(&d);
                }
                SeqColError::Data(m) => {
                    out["status"] = json!("not-utf8");
                    out["message"] = json!(m);
                }
                // Running out of memory is the host's condition, not the
                // file's: a call failure, as for a document that does not fit.
                SeqColError::OutOfMemory(m) => return Err(Failure::new(rc::RANGE, m)),
                SeqColError::Engine(e) => return Err(e.into()),
            }
            return Ok(out.to_string());
        }
    };
    if !emergency_block_held() {
        // The collection's last growths spent the emergency block and
        // memory is too full to take it back (Tools#320): drop it and fail
        // before the document, whose failure would have nothing to be built
        // from.
        let records = collection.names.len();
        drop(collection);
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
    computed_json(collection)
}

/// The `computed` document, written straight from the collection (the bytes
/// `json!` would give, keys in the same order) with no JSON tree: a first
/// pass counts its bytes, the second writes them into one allocation of
/// exactly that size, so the peak is the collection plus the document. The
/// engine's `seqcol_memory_bytes` limit counts both (`seqcol::RECORD_BYTES`, each
/// name twice). When the module's memory
/// cannot hold the document (the whole input held beside a collection near
/// the limit), the call fails with `FH_E_RANGE` instead of aborting.
fn computed_json(collection: SeqCol) -> Result<String, Failure> {
    let level1 = collection.level1();
    let digest = level1.digest();
    let mut count = Count(0);
    write_computed(&mut count, &collection, &level1, &digest).expect("counting cannot fail");
    let mut out = document_buffer(count.0, isize::MAX as u64)?;
    write_computed(&mut out, &collection, &level1, &digest).expect("a Vec takes the bytes");
    debug_assert_eq!(
        out.len() as u64,
        count.0,
        "the document's size was counted exactly"
    );
    drop(collection);
    Ok(String::from_utf8(out).expect("JSON is UTF-8"))
}

/// An empty buffer with room for a document of `len` bytes, or
/// `FH_E_RANGE`: when `len` is over `max` (the largest allocation, `isize::MAX`:
/// 2^31 - 1 on wasm32, where a raised `seqcol_memory_bytes` can give a larger
/// document) or the memory cannot hold it. Never a panic.
fn document_buffer(len: u64, max: u64) -> Result<Vec<u8>, Failure> {
    let mut out = Vec::new();
    let fits = len <= max
        && usize::try_from(len)
            .ok()
            .is_some_and(|n| out.try_reserve_exact(n).is_ok());
    if !fits {
        return Err(Failure::new(
            rc::RANGE,
            format!(
                "the SeqCol document of {len} bytes does not fit in the module's memory: use \
                 a host with more memory, or read the input in chunks if it was passed whole"
            ),
        ));
    }
    Ok(out)
}

/// A writer that only counts, in 64 bits (saturating), so a document larger
/// than wasm32's address space is counted, not wrapped.
struct Count(u64);

impl std::io::Write for Count {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = self.0.saturating_add(bytes.len() as u64);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn write_computed(
    out: &mut impl std::io::Write,
    c: &SeqCol,
    level1: &SeqColLevel1,
    digest: &str,
) -> std::io::Result<()> {
    fn strings(out: &mut impl std::io::Write, items: &[String]) -> std::io::Result<()> {
        out.write_all(b"[")?;
        for (i, item) in items.iter().enumerate() {
            if i > 0 {
                out.write_all(b",")?;
            }
            serde_json::to_writer(&mut *out, item)?;
        }
        out.write_all(b"]")
    }
    out.write_all(b"{\"status\":\"computed\",\"digest\":")?;
    serde_json::to_writer(&mut *out, digest)?;
    out.write_all(b",\"level1\":{\"names\":")?;
    serde_json::to_writer(&mut *out, &level1.names)?;
    out.write_all(b",\"lengths\":")?;
    serde_json::to_writer(&mut *out, &level1.lengths)?;
    out.write_all(b",\"sequences\":")?;
    serde_json::to_writer(&mut *out, &level1.sequences)?;
    out.write_all(b"},\"names\":")?;
    strings(out, &c.names)?;
    out.write_all(b",\"lengths\":[")?;
    for (i, length) in c.lengths.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        write!(out, "{length}")?;
    }
    out.write_all(b"],\"sequences\":")?;
    strings(out, &c.sequences)?;
    out.write_all(b",\"warnings\":")?;
    strings(out, &c.warnings)?;
    out.write_all(b",\"message\":null,\"diagnostic\":null}")
}

/// `fh_engine_seqcol_bytes`: the GA4GH sequence collection of a FASTA held
/// whole (its FHR header skipped, gzip/BGZF decoded).
pub fn seqcol_bytes(engine: &Engine, data: &[u8]) -> Result<String, Failure> {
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
            .try_reserve_exact(Stripper::DEFAULT_OUTPUT_BUDGET + Stripper::MAX_STEP_OUTPUT)
            .map(|()| buffer)
            .map_err(|_| {
                Failure::new(
                    rc::RANGE,
                    "the SeqCol stream's buffers do not fit in the module's memory",
                )
            })
    };
    let buffer = reserve()?;
    let mut stripper = stripper;
    let mut primed = reserve()?;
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
    let progress = |p: &str| json!({ "progress": p }).to_string();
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
    Ok(progress(if stream.rejected.is_some() {
        "rejected"
    } else {
        "need-more"
    }))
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
    let mut out = json!({
        "status": "computed",
        "total_base_pairs": null,
        "number_contigs": null,
        "number_scaffolds": null,
        "contig_nx": null,
        "scaffold_nx": null,
        "gc_hundredths": null,
        "warnings": [],
        "message": null,
        "diagnostic": null,
    });
    match result {
        Ok((v, warnings)) => {
            let VitalStats {
                total_base_pairs,
                number_contigs,
                number_scaffolds,
                contig_nx,
                scaffold_nx,
                gc_hundredths,
            } = v;
            out["total_base_pairs"] = json!(total_base_pairs);
            out["number_contigs"] = json!(number_contigs);
            out["number_scaffolds"] = json!(number_scaffolds);
            out["contig_nx"] = json!(contig_nx);
            out["scaffold_nx"] = json!(scaffold_nx);
            out["gc_hundredths"] = json!(gc_hundredths);
            out["warnings"] = json!(warnings);
        }
        Err(VitalStatsError::Framing(d)) => {
            out["status"] = json!("rejected");
            out["diagnostic"] = diagnostic(&d);
        }
        Err(VitalStatsError::Data(m)) => {
            out["status"] = json!("no-stats");
            out["message"] = json!(m);
        }
        // Running out of memory is the host's condition, not the file's: a
        // call failure, as for SeqCol.
        Err(VitalStatsError::OutOfMemory(m)) => return Err(Failure::new(rc::RANGE, m)),
        Err(VitalStatsError::Engine(e)) => return Err(e.into()),
    }
    exact_document(&out)
}

/// `value`'s compact JSON (the bytes `value.to_string()` gives), counted
/// first and written into one buffer of exactly that size, reserved
/// fallibly: `FH_E_RANGE` when it does not fit, never an abort.
fn exact_document(value: &Json) -> Result<String, Failure> {
    let mut count = Count(0);
    serde_json::to_writer(&mut count, value).expect("counting cannot fail");
    let mut out = Vec::new();
    let fits = usize::try_from(count.0)
        .ok()
        .is_some_and(|n| out.try_reserve_exact(n).is_ok());
    if !fits {
        return Err(Failure::new(
            rc::RANGE,
            format!(
                "the result document of {} bytes does not fit in the module's memory; use a \
                 host with more memory",
                count.0
            ),
        ));
    }
    serde_json::to_writer(&mut out, value).expect("a Vec takes the bytes");
    debug_assert_eq!(out.len() as u64, count.0, "counted exactly");
    Ok(String::from_utf8(out).expect("JSON is UTF-8"))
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
    let progress = |p: &str| json!({ "progress": p }).to_string();
    match stream.stream.update(chunk) {
        Ok(()) => Ok(progress("need-more")),
        Err(VitalStatsError::Framing(_) | VitalStatsError::Data(_)) => Ok(progress("complete")),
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
) -> String {
    written_value(header_type, checksum, output_bytes, warnings).to_string()
}

fn written_value(
    header_type: &str,
    checksum: Option<&str>,
    output_bytes: u64,
    warnings: &[Diagnostic],
) -> Json {
    json!({
        "status": "written",
        "header_type": header_type,
        "checksum": checksum,
        "output_bytes": output_bytes,
        "warnings": warnings.iter().map(diagnostic).collect::<Vec<_>>(),
        "diagnostic": null,
    })
}

/// A combine/convert error: a rejection is a verdict (status `rejected`,
/// one `diagnostic`, no output); running out of memory holding the output
/// is the host's condition (`FH_E_RANGE`), and an engine error is a call
/// failure.
///
/// The rejection document is built as the written one is: its room reserved
/// (in Wasm) and the document allocated fallibly at its exact size, so a
/// rejection that meets full memory is `FH_E_RANGE`, not a trap (review of
/// #322; the bytes are unchanged).
fn written_error(error: CombineError) -> Result<(String, Vec<u8>), Failure> {
    match error {
        CombineError::Rejected(d) => {
            reserve_room(
                DOCUMENT_FIXED.saturating_add(diagnostic_tree(&d)),
                "write the rejection",
            )?;
            let json = exact_document(&json!({
                "status": "rejected",
                "header_type": null,
                "checksum": null,
                "output_bytes": 0,
                "warnings": [],
                "diagnostic": diagnostic(&d),
            }))?;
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
            );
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
    written_error(CombineError::Rejected(Box::new(d.clone()))).map(|(json, _)| json)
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
        self.stream = None;
        match error {
            CombineError::Rejected(d) => {
                self.rejected = Some(rejected_written(&d)?);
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

fn progress_json(progress: &str) -> String {
    json!({ "progress": progress }).to_string()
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
    Ok(progress_json(if stream.rejected.is_some() {
        "rejected"
    } else {
        "need-more"
    }))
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
    Ok(progress_json(if stream.rejected.is_some() {
        "rejected"
    } else {
        "write"
    }))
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
    let respond =
        |p: &str, n: usize, out| Ok((json!({ "progress": p, "consumed": n }).to_string(), out));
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
            let json = written_json(&header_type, Some(&checksum), output_bytes, &warnings);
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
/// rejection): the JSON written into one buffer of its exact size, with
/// room for its tree reserved first (Wasm only), so it is `FH_E_RANGE`
/// rather than a trap when it does not fit.
fn converted(result: Result<Converted, CombineError>) -> Result<(String, Vec<u8>), Failure> {
    match result {
        Ok(converted) => {
            let Converted {
                output,
                header_type,
                warnings,
            } = converted;
            let tree = warnings.iter().fold(header_type.len() * 2, |a, d| {
                a.saturating_add(diagnostic_tree(d))
            });
            reserve_room(
                DOCUMENT_FIXED.saturating_add(tree),
                "write the convert document",
            )?;
            let json = exact_document(&written_value(
                &header_type,
                None,
                output.len() as u64,
                &warnings,
            ))?;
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
        Ok(progress) => Ok(progress_of(progress)),
        Err(e) => Err(verify_failure(e)),
    }
}

/// `fh_convert_stream_finish`: [`convert_bytes`]'s document and output for
/// the concatenated chunks.
pub fn convert_stream_finish(stream: ConvertStream) -> Result<(String, Vec<u8>), Failure> {
    converted(stream.stream.finish())
}

// ------------------------------------------------------- migrate (0.12)

/// A failed migrate call (interface 0.12; contracts/migrate.md M9.2,
/// M13.2): the C ABI's code (`fh_engine_migrate_bytes`) and its message,
/// with the M9.2 error document (`snake_case`, the Wasm key style) as the
/// failure's `document` and, for a usage error, its code (M6.5) as the
/// failure's `reason`. A usage error is `FH_E_INVALID_ARGUMENT`, memory
/// that runs out `FH_E_RANGE`, an engine error its own code.
///
/// In Wasm, room for the document is reserved and released first (it is
/// built infallibly), sized from the error itself: its message and pointer
/// (which quote the caller's input: a pointer, a label, a ledger's name)
/// and the source values the call had read. When that does not fit, the
/// failure is the same code, reason and message without a document; when
/// even room for the message does not fit, the message is cut to its first
/// KiB. Never a trap. The `reason` is authoritative; the document may be
/// absent near full memory.
fn migrate_failure(engine: &Engine, e: &MigrateError) -> Failure {
    let code = match e {
        MigrateError::Usage { .. } => rc::INVALID_ARGUMENT,
        MigrateError::OutOfMemory { .. } => rc::RANGE,
        MigrateError::Engine { error, .. } => Failure::from(error.clone()).code,
        _ => rc::INTERNAL,
    };
    // A usage error's code (M6.5) is its machine-readable reason, as
    // `"sequence-changed"` is a combine stream's.
    let reason = e.usage_code().map(|c| c.as_str());
    // Each text's raw length and its length written as JSON (escaped),
    // counted exactly from its bytes: what the error's text costs.
    let (message, pointer) = match e {
        MigrateError::Usage {
            message, pointer, ..
        } => (
            Some(message.as_str()),
            pointer
                .as_deref()
                .map_or((0, 0), |p| (p.len(), escaped_len(p))),
        ),
        MigrateError::OutOfMemory { message, .. } => (Some(message.as_str()), (0, 0)),
        // An engine error's text is its own (a path, a short message).
        _ => (None, (0, 0)),
    };
    let (raw_message, escaped_message) = message.map_or((1024, 6 * 1024), |m| {
        (
            m.len().saturating_add(32),
            escaped_len(m).saturating_add(32),
        )
    });
    let (raw_pointer, escaped_pointer) = pointer;
    // The message: formatted by a growing writer (at most three times its
    // length while it doubles, then held), cloned into the head's tree and
    // written escaped by a growing writer (at most three times that).
    let message_room = ERROR_FIXED_ROOM
        .saturating_add(raw_message.saturating_mul(4))
        .saturating_add(escaped_message.saturating_mul(3));
    let source = e.context_migration().map_or(0, |m| {
        m.source_record_values()
            .into_iter()
            .flatten()
            .fold(0usize, |a, v| a.saturating_add(value_tree(v)))
    });
    // The document besides: its tree (the message and the pointer cloned,
    // the source values), and the failure's whole JSON (the head and the
    // document, each text escaped once more) written by a growing writer,
    // at most three times its length.
    let written = escaped_message
        .saturating_mul(2)
        .saturating_add(escaped_pointer);
    let document_room = message_room
        .saturating_add(DOCUMENT_FIXED)
        .saturating_add(raw_message)
        .saturating_add(raw_pointer)
        .saturating_add(written.saturating_mul(3))
        .saturating_add(source.saturating_mul(4));
    if reserve_room(document_room, "write the migrate error document").is_ok() {
        let mut failure = Failure::new(code, e.to_string());
        failure.reason = reason;
        failure.document = Some(Box::new(e.to_json_value(engine)));
        return failure;
    }
    let message = if reserve_room(message_room, "write the migrate error").is_ok() {
        e.to_string()
    } else {
        // Room for the message itself is gone: its first KiB, from a
        // writer that stops there (the emergency block holds it).
        let mut cut = Cut(String::new(), 1024, false);
        let _ = std::fmt::write(&mut cut, format_args!("{e}"));
        if cut.2 {
            cut.0.push_str(" [cut: memory ran out]");
        }
        cut.0
    };
    let mut failure = Failure::new(code, message);
    failure.reason = reason;
    failure
}

/// A writer that keeps the first `.1` bytes (at a character boundary) and
/// notes in `.2` that it dropped the rest.
struct Cut(String, usize, bool);

impl std::fmt::Write for Cut {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let room = self.1.saturating_sub(self.0.len());
        if s.len() <= room {
            self.0.push_str(s);
            return Ok(());
        }
        let mut end = room;
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        self.0.push_str(&s[..end]);
        self.2 = true;
        self.1 = self.0.len();
        Ok(())
    }
}

/// Fixed room for an M9.2 error document (Wasm only): its keys, the
/// engine's provenance and the small buffers that write it.
const ERROR_FIXED_ROOM: usize = 64 << 10;

/// The length of `s` written as a JSON string's content: a control
/// character is at most six bytes (`\u001f`), `"` and `\` two, any
/// other byte one.
fn escaped_len(s: &str) -> usize {
    s.bytes().fold(0usize, |n, b| {
        n.saturating_add(match b {
            0..=0x1f => 6,
            b'"' | b'\\' => 2,
            _ => 1,
        })
    })
}

/// The `bad-options` usage error (M6.5) for an argument the engine never
/// sees as a value: an unknown container, an entry that is not a
/// `ledger_entry` (T054a item 29).
fn migrate_bad_options(engine: &Engine, message: String) -> Failure {
    migrate_failure(engine, &MigrateError::bad_options(message))
}

/// Host misuse of a migrate stream's state: `FH_E_STATE`, plain text, no
/// document (T054a item 29: it says nothing about the input).
fn migrate_state(message: &str) -> Failure {
    Failure::new(rc::STATE, message)
}

/// `FH_C_*` for migrate: an unknown value is `bad-options`, as in the C ABI.
fn migrate_container(engine: &Engine, c: i32) -> Result<Container, Failure> {
    container(c)
        .map_err(|_| migrate_bad_options(engine, format!("container {c} is not an FH_C_* value")))
}

/// The options document (M2): `operations`, `edits`, `ledger`,
/// `check_only`, `label`; empty is the defaults. Also the room the
/// options take while a migration uses them ([`options_room`]).
///
/// In Wasm the document is read only after room for reading it is
/// reserved (M12, never a trap): its text, its tree and the options built
/// from it, by [`json_room`], its nodes counted up to the reader's limit
/// (five times `yaml_nodes`).
fn migrate_options(engine: &Engine, json: &[u8]) -> Result<(MigrateOptions, usize), Failure> {
    if json.is_empty() {
        return Ok((MigrateOptions::default(), 0));
    }
    let cap = limit_of(engine, LimitKind::MetadataBytes);
    if json.len() as u64 <= cap {
        let nodes = limit_of(engine, LimitKind::YamlNodes).saturating_mul(5);
        reserve_migrate_room(engine, json_room(json, nodes), "read the migrate options")?;
    }
    let options =
        MigrateOptions::from_json(engine, json).map_err(|e| migrate_failure(engine, &e))?;
    Ok((options, options_room(json)))
}

/// The room a migration takes beside its input for the options it uses
/// (Wasm only), reserved before each call that may use them: the ledger
/// documents read and merged, the operations' and edits' values copied
/// into the record and the document, the label copied into the ledger
/// entry. Counted from the options text, every node (the ledger
/// documents' too: they are strings of it) and byte charged, plus the
/// engine's stream room.
fn options_room(json: &[u8]) -> usize {
    if json.is_empty() {
        return 0;
    }
    json_room(json, u64::MAX).saturating_add(256 << 10)
}

/// The room a migrate stream's later calls take for its options (Wasm
/// only): the operations', edits' and label's, sized from the parsed
/// options, as [`json_room`] would size their JSON text written out
/// (each node, and an object member twice, at [`JSON_PER_NODE`]; each
/// byte of text written at [`JSON_PER_BYTE`]). The ledgers are read and
/// merged once, when the stream is made, and only looked up after, so
/// they take none. Sized from the values, never from the options text: a
/// ledger document's escaped delimiters (`\u002c`) cannot cancel the
/// operations' room (review of P12, round 3).
fn later_options_room(json: &[u8], options: &MigrateOptions) -> usize {
    if json.is_empty() {
        return 0;
    }
    let mut nodes = 1usize;
    let mut bytes = 0usize;
    let mut add = |path: &str, value: Option<&Value>| {
        // An operation's object: `op`, `path` and `value` members and
        // their text.
        nodes = nodes.saturating_add(8);
        bytes = bytes.saturating_add(64).saturating_add(escaped_len(path));
        if let Some(v) = value {
            let (n, b) = json_cost(v);
            nodes = nodes.saturating_add(n);
            bytes = bytes.saturating_add(b);
        }
    };
    for op in &options.operations {
        match op {
            PatchOperation::Add { path, value }
            | PatchOperation::Replace { path, value }
            | PatchOperation::Test { path, value } => add(path.as_str(), Some(value)),
            PatchOperation::Remove { path } => add(path.as_str(), None),
            // A later kind: its pointer, and room for no value.
            _ => add("", None),
        }
    }
    for edit in &options.edits {
        match edit {
            Edit::Set { path, value } => add(path.as_str(), Some(value)),
            Edit::Remove { path } => add(path.as_str(), None),
            _ => add("", None),
        }
    }
    let label = options.label.as_deref().map_or(0, escaped_len);
    JSON_FIXED
        .saturating_add(bytes.saturating_add(label).saturating_mul(JSON_PER_BYTE))
        .saturating_add(nodes.saturating_mul(JSON_PER_NODE))
        .saturating_add(256 << 10)
}

/// The bytes a number holds and writes, counted without building its text
/// (review of P12, round 4): its source text, which a copy of the value
/// keeps (`1.` and 900,000 zeros is 900 KB although its canonical text is
/// `1.0`), and its canonical text, written in documents
/// (`Number::text_bytes_bound`).
fn number_bytes(n: &fair_bioheaders_tools::Number) -> usize {
    n.text_bytes_bound()
}

/// The nodes and bytes of `v` written as JSON, counted as [`json_room`]
/// counts text: a node per value, two per object member (its `:` and
/// `,`), and every byte of its text (strings escaped, at most).
fn json_cost(v: &Value) -> (usize, usize) {
    match v {
        Value::Null | Value::Bool(_) => (1, 5),
        Value::Number(n) => (1, number_bytes(n).saturating_add(1)),
        Value::String(s) => (1, escaped_len(s).saturating_add(3)),
        Value::Array(items) => items.iter().fold((1, 2), |(n, b), item| {
            let (n2, b2) = json_cost(item);
            (n.saturating_add(n2), b.saturating_add(b2))
        }),
        Value::Object(members) => members.iter().fold((1, 2), |(n, b), (k, item)| {
            let (n2, b2) = json_cost(item);
            (
                n.saturating_add(n2).saturating_add(1),
                b.saturating_add(b2)
                    .saturating_add(escaped_len(k))
                    .saturating_add(4),
            )
        }),
    }
}

/// The JSON delimiters (`[`, `{`, `,`, `:`) of `text`: [`json_room`]'s
/// node estimate.
fn delimiters(text: &[u8]) -> usize {
    text.iter()
        .filter(|b| matches!(b, b'[' | b'{' | b',' | b':'))
        .count()
}

/// Reserve `bytes` (Wasm only) for a migrate call: `FH_E_RANGE` with the
/// out-of-memory error document when they cannot be had.
fn reserve_migrate_room(engine: &Engine, bytes: usize, what: &'static str) -> Result<(), Failure> {
    reserve_room(bytes, what)
        .map_err(|f| migrate_failure(engine, &MigrateError::out_of_memory(f.message)))
}

/// Room for reading JSON text with the engine's reader and holding what is
/// built from it (Wasm only): a fixed allowance, [`JSON_PER_BYTE`] a byte
/// and [`JSON_PER_NODE`] a node, the nodes counted from the text's
/// delimiters (`[`, `{`, `,`, `:`; an upper estimate) up to `node_cap`,
/// the reader's limit.
fn json_room(text: &[u8], node_cap: u64) -> usize {
    let nodes = (delimiters(text) as u64)
        .saturating_add(1)
        .min(node_cap.saturating_add(1));
    let nodes = usize::try_from(nodes).unwrap_or(usize::MAX);
    JSON_FIXED
        .saturating_add(text.len().saturating_mul(JSON_PER_BYTE))
        .saturating_add(nodes.saturating_mul(JSON_PER_NODE))
}

/// [`json_room`]'s fixed allowance.
const JSON_FIXED: usize = 256 << 10;
/// [`json_room`] per byte of text: the text, its strings, their copies
/// (an options document's label in the ledger entry and the document),
/// the text written again (a ledger rewritten).
const JSON_PER_BYTE: usize = 12;
/// [`json_room`] per node: the tree, the vectors that grow by doubling as
/// it is read, the reader's index of an object's keys (at most 16 bytes a
/// member), the values built from it.
const JSON_PER_NODE: usize = 256;

/// The value of an engine limit (`u64::MAX` when unbounded).
fn limit_of(engine: &Engine, kind: LimitKind) -> u64 {
    engine
        .provenance()
        .limits_applied
        .iter()
        .find(|(k, _, _)| k == kind.as_str())
        .map_or(u64::MAX, |&(_, value, _)| value)
}

/// An upper estimate of the M9 document's JSON tree (`Migration::to_json`),
/// for the room reserved before it is built.
fn migration_tree(m: &Migration) -> usize {
    let text = |s: Option<&String>| s.map_or(0, |s| 2 * s.len());
    let value = |v: Option<&Value>| v.map_or(TREE_NODE, value_tree);
    let mut tree: usize = 96 * TREE_NODE + 8192;
    // The source record's `schema` and `schemaVersion` (record values) and
    // the ledger entry (its `file` is the caller's label).
    for v in m.source_record_values().into_iter().flatten() {
        tree = tree.saturating_add(value_tree(v));
    }
    if let Some(entry) = &m.ledger_entry {
        tree = tree.saturating_add(
            2 * (entry.file.as_ref().map_or(0, String::len)
                + entry.header_type.len()
                + entry.old.len()
                + entry.new.len()),
        );
    }
    for c in &m.changes {
        tree = tree
            .saturating_add(16 * TREE_NODE)
            .saturating_add(text(c.pointer.as_ref()))
            .saturating_add(text(c.indicator.as_ref()))
            .saturating_add(text(c.text.as_ref()))
            .saturating_add(value(c.from.as_ref()))
            .saturating_add(value(c.to.as_ref()));
    }
    for n in &m.needs {
        tree = tree
            .saturating_add(16 * TREE_NODE)
            .saturating_add(2 * (n.pointer.len() + n.message.len()));
        for s in &n.suggestions {
            tree = tree.saturating_add(8 * TREE_NODE);
            for op in &s.operations {
                tree = tree
                    .saturating_add(8 * TREE_NODE)
                    .saturating_add(2 * op.path.len())
                    .saturating_add(text(op.value_hint.as_ref()))
                    .saturating_add(value(op.value.as_ref()));
            }
        }
        for line in &n.cli {
            tree = tree.saturating_add(TREE_NODE + 2 * line.len());
        }
    }
    for d in m
        .diagnostics
        .iter()
        .chain(&m.warnings)
        .chain(&m.source_warnings)
    {
        tree = tree.saturating_add(diagnostic_tree(d));
    }
    tree
}

/// The M9 document of `m` (`snake_case`, `Migration::to_json`'s bytes):
/// room for its tree reserved first (Wasm only), then written into one
/// buffer of its exact size, so a document that does not fit is
/// `FH_E_RANGE` (with the out-of-memory error document when that fits),
/// never a trap.
fn migration_document(engine: &Engine, m: &Migration) -> Result<String, Failure> {
    let built = reserve_room(
        DOCUMENT_FIXED.saturating_add(migration_tree(m)),
        "write the migrate document",
    )
    .and_then(|()| exact_document(&m.to_json_value(engine)));
    built.map_err(|f| {
        migrate_failure(
            engine,
            &MigrateError::out_of_memory_after(
                format!("{}: handing the migrate document to the host", f.message),
                m,
            ),
        )
    })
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
    let (options, room) = migrate_options(engine, options)?;
    reserve_migrate_room(engine, room, "migrate with these options")?;
    let mut m = engine
        .migrate_bytes(container, input, &options)
        .map_err(|e| migrate_failure(engine, &e))?;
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
    /// The options' room for the calls after the stream is made
    /// ([`later_options_room`]: without the ledgers, merged once),
    /// reserved before each.
    room: usize,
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
        let room = self.room;
        if room > 0 && self.stream.is_some() {
            reserve_migrate_room(&self.engine, room, "migrate with these options")?;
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
    let text = options;
    let (options, room) = migrate_options(engine, text)?;
    reserve_migrate_room(engine, room, "migrate with these options")?;
    // Later calls reserve only what they may copy from the options: the
    // ledgers are merged here, once.
    let later = later_options_room(text, &options);
    let stream = engine
        .migrate_stream(container, options)
        .map_err(|e| migrate_failure(engine, &e))?;
    Ok(MigrateStream {
        stream: Some(stream),
        engine: engine.clone(),
        pass: MigratePass::Hash,
        done: None,
        room: later,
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
        .map_err(|e| migrate_failure(&engine, &e))?;
    Ok(progress_json("need-more"))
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
        .map_err(|e| migrate_failure(&engine, &e))?;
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
            let mut out = Vec::new();
            if out
                .try_reserve_exact(head.len() + document.len() + 1)
                .is_err()
            {
                return Err(migrate_failure(
                    &engine,
                    &MigrateError::out_of_memory(
                        "memory ran out handing the migrate document to the host",
                    ),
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
            &MigrateError::from(EngineError::Internal {
                message: "a migrate phase this interface does not know".into(),
            }),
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
        .map_err(|e| migrate_failure(&engine, &e))?;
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
        room,
    } = stream;
    let Some(mut live) = stream else {
        return Ok((
            done.expect("a stream without its engine stream is done"),
            Vec::new(),
        ));
    };
    reserve_migrate_room(&engine, room, "migrate with these options")?;
    let mut out = Vec::new();
    let m = live
        .finish(&mut out)
        .map_err(|e| migrate_failure(&engine, &e))?;
    drop(live);
    if m.status != MigrateStatus::Migrated {
        out = Vec::new();
    }
    let json = migration_document(&engine, &m)?;
    Ok((json, out))
}

/// A `ledger_entry` (M8.3) as the host passes it: empty, white space or
/// `null` for none, else an object with exactly the keys `file` (a string
/// or null; may be absent), `header_type`, `old` and `new` (strings), read
/// with the engine's JSON reader (duplicate keys refused, at most
/// `metadata_bytes`, its room reserved first in Wasm). Anything else is
/// `bad-options`, as PyO3 refuses a dict with other keys (T054a item 43).
fn ledger_entry(engine: &Engine, entry: &[u8]) -> Result<Option<LedgerEntry>, Failure> {
    let bad = |m: &str| migrate_bad_options(engine, format!("entry: {m}"));
    let trimmed = entry.trim_ascii();
    if trimmed.is_empty() || trimmed == b"null" {
        return Ok(None);
    }
    let cap = limit_of(engine, LimitKind::MetadataBytes);
    if entry.len() as u64 > cap {
        return Err(bad(&format!(
            "over the metadata_bytes limit of {cap} bytes"
        )));
    }
    // An object or nothing: anything else is refused before it is read
    // (a hostile `[0,0,...]` costs nothing).
    if trimmed.first() != Some(&b'{') {
        return Err(bad("must be a ledger_entry object or null"));
    }
    let text = std::str::from_utf8(entry).map_err(|_| bad("not UTF-8"))?;
    // Four members and their scalars.
    let limits = YamlLimits {
        nodes: 8,
        depth: 2,
        scalar_bytes: cap,
    };
    reserve_migrate_room(
        engine,
        json_room(entry, limits.nodes),
        "read the ledger entry",
    )?;
    let loaded = fair_bioheaders_tools::json::load(text, limits)
        .map_err(|e| bad(&format!("not a ledger_entry: {}", e.message)))?;
    let Some(Value::Object(members)) = loaded.value else {
        return Err(bad("must be a ledger_entry object or null"));
    };
    let mut file = None;
    let (mut header_type, mut old, mut new) = (None, None, None);
    for (key, value) in members {
        let slot = match key.as_str() {
            "file" => {
                file = match value {
                    Value::Null => None,
                    Value::String(s) => Some(s),
                    _ => return Err(bad("file must be a string or null")),
                };
                continue;
            }
            "header_type" => &mut header_type,
            "old" => &mut old,
            "new" => &mut new,
            _ => return Err(bad(&format!("unknown key {key:?}"))),
        };
        match value {
            Value::String(s) => *slot = Some(s),
            _ => return Err(bad(&format!("{key} must be a string"))),
        }
    }
    let need =
        |v: Option<String>, key: &str| v.ok_or_else(|| bad(&format!("{key} must be a string")));
    Ok(Some(LedgerEntry::new(
        file,
        need(header_type, "header_type")?,
        need(old, "old")?,
        need(new, "new")?,
    )))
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
    let entry = ledger_entry(engine, entry)?;
    let fail = |e: MigrateError| migrate_failure(engine, &e);
    // Room (Wasm only) for reading the ledger, holding its entries and
    // writing it again: by its text and nodes when it is read at all (the
    // engine refuses a ledger whose top level is not an object, and one
    // over `metadata_bytes`, before reading it), and the entry's text.
    let cap = limit_of(engine, LimitKind::MetadataBytes);
    let read = ledger.len() as u64 <= cap && ledger.trim_ascii_start().first() == Some(&b'{');
    let room = if read {
        json_room(ledger, (cap / 22).saturating_add(16))
    } else {
        JSON_FIXED
    }
    .saturating_add(entry.as_ref().map_or(0, |e| {
        JSON_PER_BYTE.saturating_mul(
            e.file.as_ref().map_or(0, String::len)
                + e.header_type.len()
                + e.old.len()
                + e.new.len(),
        )
    }));
    reserve_migrate_room(engine, room, "merge the ledger")?;
    let mut merged = Ledger::from_json_with(engine, ledger, "ledger").map_err(fail)?;
    if let Some(entry) = entry {
        merged.insert(entry).map_err(fail)?;
    }
    let text = merged.rewrite_json().map_err(fail)?;
    drop(merged);
    Ok((
        json!({ "ledger_bytes": text.len() }).to_string(),
        text.into_bytes(),
    ))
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
/// the document is written ([`parentlinks_document`]). Memory that runs out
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
    parentlinks_document(&report)
}

/// The parent-link document: the PyO3 `verify_parent_links` dict, with
/// reports in this interface's report shape ([`report`]):
///
/// - `status` (`pass`, `fail` or `not-run`) and `require_all`;
/// - `claims`, in header order: `index`, `header_type`, `checksum`
///   (each null for an incomplete claim's empty text), `relationship`,
///   `verdict` (`checked-pass`, `checked-fail`, `not-checked`), `reason`
///   (null, or `no-supplied-parent-of-type`, `no-readable-parent-of-type`,
///   `incomplete-claim`) and `parents` (the indices it names);
/// - `parents`, in call order: `label` (verbatim), `disposition`
///   (`recorded-match`, `not-recorded`, `unchecked`, `compared-no-match`),
///   `code` and `message` (an unchecked parent's first error), `report`
///   (the parent's own verify report) and `reference` (the reference
///   reader's view: `status` `read`, `unread`, `raised` or `limit`, with
///   `checksum`, `header_type`, `metadata`, `reason`, `type`, `message`,
///   `exact` and `diagnostic`, each null where it does not apply);
/// - `target`, the target's report;
/// - `diagnostics`: the parent-link diagnostics, each with `parent` (the
///   parent's index, or null);
/// - `notices`.
///
/// Written without a JSON tree for the whole: each piece (a claim, a parent
/// row, a report, a diagnostic) is built and written in turn, first into a
/// counter, then into one buffer of exactly that size, allocated fallibly.
/// In Wasm room for the largest piece's tree is reserved and released
/// before each pass, so a document that does not fit is `FH_E_RANGE`.
pub fn parentlinks_document(report: &ParentLinkReport) -> Result<String, Failure> {
    let piece_room = largest_piece(report);
    reserve_document_room(piece_room)?;
    let mut count = Count(0);
    write_parentlinks(&mut count, report).expect("counting cannot fail");
    let mut out = parentlinks_buffer(count.0, isize::MAX as u64)?;
    reserve_document_room(piece_room)?;
    write_parentlinks(&mut out, report).expect("a Vec takes the bytes");
    debug_assert_eq!(
        out.len() as u64,
        count.0,
        "the document's size was counted exactly"
    );
    Ok(String::from_utf8(out).expect("JSON is UTF-8"))
}

/// Room beside the largest piece's tree: the writer's small buffers.
const DOCUMENT_FIXED: usize = 256 << 10;

/// Reserve and release room for one piece's JSON tree (Wasm only, where
/// memory only grows; natively a freed block goes back to the system).
fn reserve_document_room(piece: usize) -> Result<(), Failure> {
    reserve_room(
        DOCUMENT_FIXED.saturating_add(piece),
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

/// [`document_buffer`] for the parent-link document.
fn parentlinks_buffer(len: u64, max: u64) -> Result<Vec<u8>, Failure> {
    let mut out = Vec::new();
    let fits = len <= max
        && usize::try_from(len)
            .ok()
            .is_some_and(|n| out.try_reserve_exact(n).is_ok());
    if !fits {
        return Err(Failure::new(
            rc::RANGE,
            format!(
                "the parent-link document of {len} bytes does not fit in the module's memory; \
                 use a host with more memory"
            ),
        ));
    }
    Ok(out)
}

/// Bytes a JSON tree node costs, about (a `serde_json::Value`, its map
/// entry or array slot and the map's index), for the room estimate.
const TREE_NODE: usize = 128;

/// An upper estimate of the JSON tree of `v` (`Value::to_json`): its nodes
/// and its text, twice.
fn value_tree(v: &Value) -> usize {
    match v {
        Value::Null | Value::Bool(_) => TREE_NODE,
        // The tree's number holds the canonical text (serde_json's
        // arbitrary precision), not the source text: the value itself,
        // with its source text, is already held (review of P12, round 4).
        Value::Number(n) => TREE_NODE.saturating_add(2 * n.json_text().len()),
        Value::String(s) => TREE_NODE.saturating_add(2 * s.len()),
        Value::Array(items) => items
            .iter()
            .fold(TREE_NODE, |a, item| a.saturating_add(value_tree(item))),
        Value::Object(entries) => entries.iter().fold(TREE_NODE, |a, (k, item)| {
            a.saturating_add(TREE_NODE + 2 * k.len())
                .saturating_add(value_tree(item))
        }),
    }
}

fn diagnostic_tree(d: &Diagnostic) -> usize {
    let text = d.message.len()
        + d.code.len()
        + d.rule.map_or(0, str::len)
        + d.location.json_pointer.as_ref().map_or(0, String::len);
    16 * TREE_NODE + 2 * text
}

fn report_tree(r: &Report) -> usize {
    let diagnostics = r
        .diagnostics
        .iter()
        .fold(0usize, |a, d| a.saturating_add(diagnostic_tree(d)));
    let limits = r.provenance.limits_applied.len() * 4 * TREE_NODE;
    (64 * TREE_NODE + 4096)
        .saturating_add(limits)
        .saturating_add(diagnostics)
        .saturating_add(r.metadata.as_ref().map_or(0, value_tree))
}

fn reference_tree(view: &ReferenceParent) -> usize {
    16 * TREE_NODE
        + match view {
            ReferenceParent::Read {
                checksum, metadata, ..
            } => (2 * checksum.len()).saturating_add(value_tree(metadata)),
            ReferenceParent::Unread { reason, .. } => 2 * reason.len(),
            ReferenceParent::Raised {
                python_type,
                message,
                ..
            } => 2 * (python_type.len() + message.len()),
            ReferenceParent::Limit(d) => diagnostic_tree(d),
        }
}

/// The largest piece's tree, estimated (see [`parentlinks_document`]).
fn largest_piece(r: &ParentLinkReport) -> usize {
    let claims = r.claims.iter().map(|c| {
        let n = match &c.verdict {
            ClaimVerdict::CheckedPass { parents } => parents.len(),
            ClaimVerdict::CheckedFail { compared } => compared.len(),
            ClaimVerdict::NotChecked {
                reason: NotCheckedReason::NoReadableParentOfType { unreadable, .. },
            } => unreadable.len(),
            ClaimVerdict::NotChecked { .. } => 0,
        };
        let text =
            c.header_type.len() + c.checksum.len() + c.relationship.as_ref().map_or(0, String::len);
        (16 * TREE_NODE + 2 * text).saturating_add(n.saturating_mul(TREE_NODE))
    });
    let parents = r.parents.iter().map(|p| {
        (16 * TREE_NODE + 2 * p.label.len())
            .saturating_add(report_tree(&p.report))
            .saturating_add(reference_tree(&p.reference))
            .saturating_add(match &p.disposition {
                ParentDisposition::Unchecked { code, message } => 2 * (code.len() + message.len()),
                _ => 0,
            })
    });
    let diagnostics = r.diagnostics.iter().map(diagnostic_tree);
    claims
        .chain(parents)
        .chain(diagnostics)
        .chain(std::iter::once(report_tree(&r.target_report)))
        .max()
        .unwrap_or(0)
}

fn claim_json(claim: &Claim) -> Json {
    let Claim {
        index,
        header_type,
        checksum,
        relationship,
        verdict,
    } = claim;
    // Empty claim text (an incomplete claim) is null, as PyO3 gives None
    // and the C ABI reports it absent (FH_E_RANGE).
    let text = |t: &str| (!t.is_empty()).then(|| t.to_owned());
    let (name, reason, parents): (&str, Option<&str>, &[usize]) = match verdict {
        ClaimVerdict::CheckedPass { parents } => ("checked-pass", None, parents),
        ClaimVerdict::CheckedFail { compared } => ("checked-fail", None, compared),
        ClaimVerdict::NotChecked { reason } => match reason {
            NotCheckedReason::NoSuppliedParentOfType { header_type: _ } => {
                ("not-checked", Some("no-supplied-parent-of-type"), &[])
            }
            NotCheckedReason::NoReadableParentOfType {
                header_type: _,
                unreadable,
            } => (
                "not-checked",
                Some("no-readable-parent-of-type"),
                unreadable,
            ),
            NotCheckedReason::IncompleteClaim => ("not-checked", Some("incomplete-claim"), &[]),
        },
    };
    json!({
        "index": index,
        "header_type": text(header_type),
        "checksum": text(checksum),
        "relationship": relationship,
        "verdict": name,
        "reason": reason,
        "parents": parents,
    })
}

/// The reference reader's view of a parent (PyO3 `reference_to_py`).
fn reference_json(view: &ReferenceParent) -> Json {
    let mut out = json!({
        "status": "read",
        "checksum": null,
        "header_type": null,
        "metadata": null,
        "reason": null,
        "type": null,
        "message": null,
        "exact": null,
        "diagnostic": null,
    });
    match view {
        ReferenceParent::Read {
            checksum,
            header_type,
            metadata: record,
        } => {
            out["checksum"] = json!(checksum);
            out["header_type"] = json!(header_type);
            out["metadata"] = metadata(record);
        }
        ReferenceParent::Unread {
            reason,
            reason_exact,
        } => {
            out["status"] = json!("unread");
            out["reason"] = json!(reason);
            out["exact"] = json!(reason_exact);
        }
        ReferenceParent::Raised {
            python_type,
            message,
            message_exact,
        } => {
            out["status"] = json!("raised");
            out["type"] = json!(python_type);
            out["message"] = json!(message);
            out["exact"] = json!(message_exact);
        }
        ReferenceParent::Limit(d) => {
            out["status"] = json!("limit");
            out["diagnostic"] = diagnostic(d);
        }
    }
    out
}

/// One parent row, without its report and view (written after it).
fn parent_head(row: &ParentRow) -> Json {
    let ParentRow {
        label,
        disposition,
        report: _,
        reference: _,
    } = row;
    let (code, message) = match disposition {
        ParentDisposition::Unchecked { code, message } => (Some(code), Some(message)),
        ParentDisposition::RecordedMatch
        | ParentDisposition::NotRecorded
        | ParentDisposition::ComparedNoMatch => (None, None),
    };
    json!({
        "label": label,
        "disposition": disposition.as_str(),
        "code": code,
        "message": message,
    })
}

/// Write `{` then the members of a JSON object `head` without its closing
/// brace (so more members can follow).
fn write_open(out: &mut impl std::io::Write, head: &Json) -> std::io::Result<()> {
    let text = serde_json::to_vec(head)?;
    out.write_all(&text[..text.len() - 1])
}

/// The parent-link document, piece by piece (see [`parentlinks_document`]).
fn write_parentlinks(out: &mut impl std::io::Write, r: &ParentLinkReport) -> std::io::Result<()> {
    let ParentLinkReport {
        status,
        require_all,
        claims,
        parents,
        target: _,
        target_report,
        diagnostics,
        diagnostic_parents,
        notices,
    } = r;
    out.write_all(b"{\"status\":")?;
    serde_json::to_writer(&mut *out, status.as_str())?;
    write!(out, ",\"require_all\":{require_all},\"claims\":[")?;
    for (i, claim) in claims.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        serde_json::to_writer(&mut *out, &claim_json(claim))?;
    }
    out.write_all(b"],\"parents\":[")?;
    for (i, row) in parents.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        write_open(out, &parent_head(row))?;
        out.write_all(b",\"report\":")?;
        serde_json::to_writer(&mut *out, &report_json(&row.report))?;
        out.write_all(b",\"reference\":")?;
        serde_json::to_writer(&mut *out, &reference_json(&row.reference))?;
        out.write_all(b"}")?;
    }
    out.write_all(b"],\"target\":")?;
    serde_json::to_writer(&mut *out, &report_json(target_report))?;
    out.write_all(b",\"diagnostics\":[")?;
    for (i, (d, parent)) in diagnostics.iter().zip(diagnostic_parents).enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        let mut item = diagnostic(d);
        item["parent"] = json!(parent);
        serde_json::to_writer(&mut *out, &item)?;
    }
    out.write_all(b"],\"notices\":")?;
    serde_json::to_writer(&mut *out, notices)?;
    out.write_all(b"}")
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
/// ([`fhgm_document`]). Memory that runs out (in Wasm, where working room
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
    if views.try_reserve_exact(count).is_err() {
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

/// The FHGM document: the PyO3 `fhgm_check_models` dict (Tools-Python
/// `FhgmResult`'s fields), every key present:
///
/// - `status`: `report` (a layered report, with model-rule rejections
///   inside it), `lane` (the reference's `FHGMLaneError`: the lane is
///   closed or its pinned bytes drifted; `message`), `raised` (the
///   reference raises reading the carrier or a predecessor: `raised` is
///   `{type, message, exact}`) or `limit` (an engine limit; `diagnostic`);
/// - `report`: `label`, `contract` (the selected contract's identity, an
///   object whose text is the C ABI's and PyO3's compact JSON, keys in the
///   reference's order), `model`, `header`, `feature` (`pass`, `reject`,
///   `not-run`), `checksum` (`verify`, `stale`, `not-run`),
///   `feature_reason`, `rule`, `reason`, `base`, `base_sha256`, `records`,
///   `pointers` (`{modelId, verdict, detail}`), `history`, `disclosure`,
///   `rules` (`K1`..`K6`: `{status, reason}`), `snapshots` (`{subject,
///   rules}`), `warnings` and `lines` (the report block); or null;
/// - `inexact` (fields whose text is the engine's own) and `divergences`
///   (the pinned divergences the run touched, for a report or a raise);
/// - `message`, `raised`, `diagnostic`: each null unless its status.
///
/// Written without a JSON tree: first into a counter, then into one buffer
/// of exactly that size, allocated fallibly; in Wasm room for the report's
/// lines is reserved first, so a document that does not fit is
/// `FH_E_RANGE`.
pub fn fhgm_document(result: Result<&FhgmReport, &FhgmError>) -> Result<String, Failure> {
    let lines = match result {
        Ok(report) => {
            reserve_fhgm_room(lines_room(report))?;
            Some(report.lines())
        }
        Err(_) => None,
    };
    let mut count = Count(0);
    write_fhgm(&mut count, result, lines.as_deref()).expect("counting cannot fail");
    let mut out = fhgm_buffer(count.0, isize::MAX as u64)?;
    write_fhgm(&mut out, result, lines.as_deref()).expect("a Vec takes the bytes");
    debug_assert_eq!(
        out.len() as u64,
        count.0,
        "the document's size was counted exactly"
    );
    Ok(String::from_utf8(out).expect("JSON is UTF-8"))
}

/// At most the size of `FhgmReport::lines` (each line is a `format!` grown
/// by doubling, so twice its text while it is built): the label on every
/// line, the reason, base and disclosure, and per pointer its identity (a
/// Python `repr`, at most four bytes per byte) and detail.
fn lines_room(r: &FhgmReport) -> usize {
    let per_line = r.label.len() + 96;
    let text = |t: &Option<String>| t.as_ref().map_or(0, String::len);
    let fixed = (8 * per_line)
        .saturating_add(r.feature_reason.len())
        .saturating_add(text(&r.reason))
        .saturating_add(text(&r.rule))
        .saturating_add(text(&r.base))
        .saturating_add(text(&r.base_sha256))
        .saturating_add(text(&r.disclosure));
    let pointers = r.pointers.iter().fold(0usize, |a, p| {
        a.saturating_add(per_line)
            .saturating_add(p.model_id.len().saturating_mul(4))
            .saturating_add(p.verdict.len())
            .saturating_add(p.detail.len())
    });
    fixed.saturating_add(pointers).saturating_mul(2)
}

/// Reserve and release room for the report's lines (Wasm only, where
/// memory only grows; natively a freed block goes back to the system).
fn reserve_fhgm_room(lines: usize) -> Result<(), Failure> {
    if !cfg!(target_arch = "wasm32") {
        return Ok(());
    }
    let bytes = DOCUMENT_FIXED.saturating_add(lines);
    let mut room = Vec::<u8>::new();
    if crate::oracle::try_room(&mut room, bytes, "write the FHGM document").is_err() {
        return Err(Failure::new(
            rc::RANGE,
            format!(
                "memory ran out reserving room to write the FHGM document ({bytes} bytes); use a \
                 host with more memory"
            ),
        ));
    }
    Ok(())
}

/// [`document_buffer`] for the FHGM document.
fn fhgm_buffer(len: u64, max: u64) -> Result<Vec<u8>, Failure> {
    let mut out = Vec::new();
    let fits = len <= max
        && usize::try_from(len)
            .ok()
            .is_some_and(|n| out.try_reserve_exact(n).is_ok());
    if !fits {
        return Err(Failure::new(
            rc::RANGE,
            format!(
                "the FHGM document of {len} bytes does not fit in the module's memory; use a host \
                 with more memory"
            ),
        ));
    }
    Ok(out)
}

/// A JSON array of strings, written item by item.
fn write_strings<S: AsRef<str>>(out: &mut impl std::io::Write, items: &[S]) -> std::io::Result<()> {
    out.write_all(b"[")?;
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.write_all(b",")?;
        }
        serde_json::to_writer(&mut *out, item.as_ref())?;
    }
    out.write_all(b"]")
}

/// `{"K1": {"status", "reason"}, ...}` (PyO3 `rules_to_py`).
fn write_rules(
    out: &mut impl std::io::Write,
    rules: &std::collections::BTreeMap<String, RuleEvidence>,
) -> std::io::Result<()> {
    out.write_all(b"{")?;
    for (i, (name, evidence)) in rules.iter().enumerate() {
        let RuleEvidence { status, reason } = evidence;
        if i > 0 {
            out.write_all(b",")?;
        }
        serde_json::to_writer(&mut *out, name)?;
        out.write_all(b":{\"status\":")?;
        serde_json::to_writer(&mut *out, status.as_str())?;
        out.write_all(b",\"reason\":")?;
        serde_json::to_writer(&mut *out, reason)?;
        out.write_all(b"}")?;
    }
    out.write_all(b"}")
}

/// An optional string as JSON (null when absent).
fn write_text(out: &mut impl std::io::Write, text: Option<&str>) -> std::io::Result<()> {
    match text {
        Some(t) => serde_json::to_writer(&mut *out, t).map_err(Into::into),
        None => out.write_all(b"null"),
    }
}

/// The report object (PyO3 `fhgm_to_py`'s `report`), `lines` its lines.
fn write_fhgm_report(
    out: &mut impl std::io::Write,
    r: &FhgmReport,
    lines: &[String],
) -> std::io::Result<()> {
    let FhgmReport {
        label,
        contract,
        model,
        header,
        checksum,
        feature,
        feature_reason,
        rule,
        reason,
        base,
        base_sha256,
        records,
        pointers,
        history,
        disclosure,
        rules,
        snapshots,
        warnings,
        inexact: _,
        divergences: _,
    } = r;
    out.write_all(b"{\"label\":")?;
    serde_json::to_writer(&mut *out, label)?;
    out.write_all(b",\"contract\":")?;
    serde_json::to_writer(&mut *out, contract)?;
    for (key, value) in [
        ("model", model.as_str()),
        ("header", header.as_str()),
        ("checksum", checksum.as_str()),
        ("feature", feature.as_str()),
        ("feature_reason", feature_reason.as_str()),
    ] {
        write!(out, ",\"{key}\":")?;
        serde_json::to_writer(&mut *out, value)?;
    }
    for (key, value) in [
        ("rule", rule),
        ("reason", reason),
        ("base", base),
        ("base_sha256", base_sha256),
    ] {
        write!(out, ",\"{key}\":")?;
        write_text(out, value.as_deref())?;
    }
    out.write_all(b",\"records\":")?;
    match records {
        Some(n) => write!(out, "{n}")?,
        None => out.write_all(b"null")?,
    }
    out.write_all(b",\"pointers\":[")?;
    for (i, pointer) in pointers.iter().enumerate() {
        let Pointer {
            model_id,
            verdict,
            detail,
        } = pointer;
        if i > 0 {
            out.write_all(b",")?;
        }
        out.write_all(b"{\"modelId\":")?;
        serde_json::to_writer(&mut *out, model_id)?;
        out.write_all(b",\"verdict\":")?;
        serde_json::to_writer(&mut *out, verdict)?;
        out.write_all(b",\"detail\":")?;
        serde_json::to_writer(&mut *out, detail)?;
        out.write_all(b"}")?;
    }
    write!(out, "],\"history\":{history},\"disclosure\":")?;
    write_text(out, disclosure.as_deref())?;
    out.write_all(b",\"rules\":")?;
    write_rules(out, rules)?;
    out.write_all(b",\"snapshots\":[")?;
    for (i, snapshot) in snapshots.iter().enumerate() {
        let SnapshotEvidence { subject, rules } = snapshot;
        if i > 0 {
            out.write_all(b",")?;
        }
        out.write_all(b"{\"subject\":")?;
        serde_json::to_writer(&mut *out, subject)?;
        out.write_all(b",\"rules\":")?;
        write_rules(out, rules)?;
        out.write_all(b"}")?;
    }
    out.write_all(b"],\"warnings\":")?;
    write_strings(out, warnings)?;
    out.write_all(b",\"lines\":")?;
    write_strings(out, lines)?;
    out.write_all(b"}")
}

/// The FHGM document, piece by piece (see [`fhgm_document`]).
fn write_fhgm(
    out: &mut impl std::io::Write,
    result: Result<&FhgmReport, &FhgmError>,
    lines: Option<&[String]>,
) -> std::io::Result<()> {
    let status = match result {
        Ok(_) => "report",
        Err(FhgmError::Lane(_)) => "lane",
        Err(FhgmError::Raised { .. }) => "raised",
        Err(FhgmError::Limit(_)) => "limit",
        Err(FhgmError::Engine(_)) => unreachable!("a call failure has no document"),
    };
    write!(out, "{{\"status\":\"{status}\",\"report\":")?;
    match result {
        Ok(report) => write_fhgm_report(out, report, lines.unwrap_or_default())?,
        Err(_) => out.write_all(b"null")?,
    }
    let no_marks: &[&str] = &[];
    let (inexact, divergences) = match result {
        Ok(r) => (r.inexact.as_slice(), r.divergences.as_slice()),
        Err(FhgmError::Raised { divergences, .. }) => (no_marks, divergences.as_slice()),
        Err(_) => (no_marks, no_marks),
    };
    out.write_all(b",\"inexact\":")?;
    write_strings(out, inexact)?;
    out.write_all(b",\"divergences\":")?;
    write_strings(out, divergences)?;
    out.write_all(b",\"message\":")?;
    match result {
        Err(FhgmError::Lane(message)) => serde_json::to_writer(&mut *out, message)?,
        _ => out.write_all(b"null")?,
    }
    out.write_all(b",\"raised\":")?;
    match result {
        Err(FhgmError::Raised {
            python_type,
            message,
            message_exact,
            divergences: _,
        }) => {
            out.write_all(b"{\"type\":")?;
            serde_json::to_writer(&mut *out, python_type)?;
            out.write_all(b",\"message\":")?;
            serde_json::to_writer(&mut *out, message)?;
            write!(out, ",\"exact\":{message_exact}}}")?;
        }
        _ => out.write_all(b"null")?,
    }
    out.write_all(b",\"diagnostic\":")?;
    match result {
        Err(FhgmError::Limit(d)) => serde_json::to_writer(&mut *out, &diagnostic(d))?,
        _ => out.write_all(b"null")?,
    }
    out.write_all(b"}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Review of #309 (P1): on wasm32 a document of 2^32 bytes or more
    /// wrapped a `usize` count, and reserving the wrapped size panicked
    /// ("capacity overflow"), poisoning the instance. The count is 64-bit
    /// and saturating, and a size over the largest allocation is FH_E_RANGE.
    #[test]
    fn a_document_over_the_largest_allocation_is_range() {
        let mut count = Count(u64::from(u32::MAX) - 1);
        count.write_all(&[0; 4]).unwrap();
        assert_eq!(count.0, (1 << 32) + 2, "not wrapped at 2^32");
        let mut huge = Count(u64::MAX - 1);
        huge.write_all(&[0; 4]).unwrap();
        assert_eq!(huge.0, u64::MAX, "saturates");
        // wasm32's largest allocation is isize::MAX = 2^31 - 1.
        let wasm32_max = i32::MAX as u64;
        for len in [wasm32_max + 1, 1 << 32, (1 << 32) + 2, u64::MAX] {
            let failure = document_buffer(len, wasm32_max).unwrap_err();
            assert_eq!(failure.code, rc::RANGE, "{len}");
            assert!(
                failure
                    .message
                    .contains(&format!("the SeqCol document of {len} bytes does not fit")),
                "{}",
                failure.message
            );
        }
        assert_eq!(document_buffer(16, wasm32_max).unwrap().capacity(), 16);
        // Natively, more than memory can hold is FH_E_RANGE too, not an abort.
        assert_eq!(
            document_buffer(isize::MAX as u64, isize::MAX as u64)
                .unwrap_err()
                .code,
            rc::RANGE
        );
    }
}
