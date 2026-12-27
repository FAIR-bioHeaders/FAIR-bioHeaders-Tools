// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The documents of the report family, each as one walker: the validation
//! report, the GFF3 header report, and what combine, convert and strip say
//! of what they wrote or why they did not. A walker allocates nothing but a
//! number's text ([`Sink::number`]).

use super::document::{Sink, Walk};
use crate::engine::EngineError;
use crate::header_report::{Check, GenomeMatch, HeaderReport, HeaderReportError};
use crate::migrate::document::{diagnostic, flag, list, number, text, value};
use crate::report::{ChecksumResult, Diagnostic, LayerResult, Provenance, Report, Selection};
use crate::strip::StripSummary;

/// A diagnostic, with the C ABI's fields (`FH_DIAG_*`).
#[derive(Clone, Copy, Debug)]
pub struct DiagnosticDocument<'a>(pub &'a Diagnostic);

impl Walk for DiagnosticDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        diagnostic(sink, self.0)
    }
}

/// A validation report, every field.
#[derive(Clone, Copy, Debug)]
pub struct ReportDocument<'a>(pub &'a Report);

impl Walk for ReportDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let Report {
            outcome,
            layers,
            diagnostics,
            selection,
            checksum,
            metadata,
            provenance,
            container,
        } = self.0;
        sink.begin_object()?;
        text(sink, "outcome", Some(outcome.as_str()))?;
        text(sink, "container", Some(container.as_str()))?;
        list(sink, "layers", layers, layer)?;
        list(sink, "diagnostics", diagnostics, diagnostic)?;
        optional(sink, "selection", selection.as_ref(), selected)?;
        optional(sink, "checksum", checksum.as_ref(), checksums)?;
        value(sink, "metadata", metadata.as_ref())?;
        sink.key("provenance")?;
        ProvenanceDocument(provenance).walk(sink)?;
        sink.end_object()
    }
}

/// What made a report: the engine, its bundle, profile and limits.
#[derive(Clone, Copy, Debug)]
pub struct ProvenanceDocument<'a>(pub &'a Provenance);

impl Walk for ProvenanceDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let Provenance {
            engine_version,
            abi_version,
            bundle_id,
            bundle_manifest_sha256,
            spec_commit,
            profile_id,
            profile_sha256,
            limits_applied,
        } = self.0;
        sink.begin_object()?;
        text(sink, "engine_version", Some(engine_version))?;
        text(sink, "abi_version", Some(abi_version))?;
        text(sink, "bundle_id", Some(bundle_id))?;
        text(sink, "bundle_manifest_sha256", Some(bundle_manifest_sha256))?;
        text(sink, "spec_commit", Some(spec_commit))?;
        text(sink, "profile_id", Some(profile_id))?;
        text(sink, "profile_sha256", Some(profile_sha256))?;
        sink.key("limits_applied")?;
        sink.begin_object()?;
        for (kind, limit, raised) in limits_applied {
            // A limit's name, not a key of the document: never re-cased.
            sink.content_key(kind)?;
            sink.begin_object()?;
            number(sink, "value", Some(*limit))?;
            flag(sink, "raised", *raised)?;
            sink.end_object()?;
        }
        sink.end_object()?;
        sink.end_object()
    }
}

pub(super) fn layer<S: Sink>(sink: &mut S, l: &LayerResult) -> Result<(), S::Error> {
    let LayerResult {
        layer,
        status,
        not_run_reason,
    } = l;
    sink.begin_object()?;
    text(sink, "layer", Some(layer.as_str()))?;
    text(sink, "status", Some(status.as_str()))?;
    sink.key("not_run_reason")?;
    match not_run_reason {
        Some(reason) => sink.string_of(reason)?,
        None => sink.null()?,
    }
    sink.end_object()
}

pub(super) fn selected<S: Sink>(sink: &mut S, s: &Selection) -> Result<(), S::Error> {
    let Selection {
        header_type,
        release,
        schema_file,
        schema_sha256,
        rule,
        draft,
    } = s;
    sink.begin_object()?;
    text(sink, "header_type", Some(header_type))?;
    text(sink, "release", Some(release))?;
    text(sink, "schema_file", Some(schema_file))?;
    text(sink, "schema_sha256", Some(schema_sha256))?;
    text(sink, "rule", Some(rule))?;
    flag(sink, "draft", *draft)?;
    sink.end_object()
}

pub(super) fn checksums<S: Sink>(sink: &mut S, c: &ChecksumResult) -> Result<(), S::Error> {
    let ChecksumResult {
        stated,
        computed,
        matches,
        covered_bytes,
    } = c;
    sink.begin_object()?;
    text(sink, "stated", stated.as_deref())?;
    text(sink, "computed", computed.as_deref())?;
    maybe(sink, "matches", *matches)?;
    number(sink, "covered_bytes", Some(*covered_bytes))?;
    sink.end_object()
}

/// The GFF3 header report: `status` (`report`, `raised` or `limit`),
/// `report`, `inexact`, `reference_raises` (the divergence marker: the
/// reference raises where the engine reports), `raised` (with `exact`) and
/// `diagnostic`.
#[derive(Clone, Copy, Debug)]
pub struct HeaderReportDocument<'a>(HeaderOutcome<'a>);

#[derive(Clone, Copy, Debug)]
enum HeaderOutcome<'a> {
    Report(&'a HeaderReport),
    Raised {
        python_type: &'a str,
        message: &'a str,
        exact: bool,
    },
    Limit(&'a Diagnostic),
}

impl<'a> HeaderReportDocument<'a> {
    /// The document of `result`; an engine error has none, as it is the
    /// call's failure.
    pub fn new(
        result: &'a Result<HeaderReport, HeaderReportError>,
    ) -> Result<HeaderReportDocument<'a>, &'a EngineError> {
        Ok(HeaderReportDocument(match result {
            Ok(report) => HeaderOutcome::Report(report),
            Err(HeaderReportError::Raised {
                python_type,
                message,
                message_exact,
            }) => HeaderOutcome::Raised {
                python_type,
                message,
                exact: *message_exact,
            },
            Err(HeaderReportError::Limit(d)) => HeaderOutcome::Limit(d),
            Err(HeaderReportError::Engine(e)) => return Err(e),
        }))
    }
}

impl Walk for HeaderReportDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let (status, report, raised, limit) = match self.0 {
            HeaderOutcome::Report(report) => ("report", Some(report), None, None),
            HeaderOutcome::Raised {
                python_type,
                message,
                exact,
            } => ("raised", None, Some((python_type, message, exact)), None),
            HeaderOutcome::Limit(d) => ("limit", None, None, Some(d)),
        };
        sink.begin_object()?;
        text(sink, "status", Some(status))?;
        optional(sink, "report", report, checks)?;
        let inexact = report.map_or(&[][..], |r| &r.inexact);
        list(sink, "inexact", inexact, |sink, what| sink.string(what))?;
        let raises = report.and_then(|r| r.reference_raises.as_ref());
        optional(sink, "reference_raises", raises, |sink, (kind, message)| {
            sink.begin_object()?;
            text(sink, "type", Some(kind))?;
            text(sink, "message", Some(message))?;
            sink.end_object()
        })?;
        optional(
            sink,
            "raised",
            raised.as_ref(),
            |sink, (kind, message, exact)| {
                sink.begin_object()?;
                text(sink, "type", Some(kind))?;
                text(sink, "message", Some(message))?;
                flag(sink, "exact", *exact)?;
                sink.end_object()
            },
        )?;
        optional(sink, "diagnostic", limit, diagnostic)?;
        sink.end_object()
    }
}

fn checks<S: Sink>(sink: &mut S, r: &HeaderReport) -> Result<(), S::Error> {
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
        // Beside the report, not in it.
        inexact: _,
        reference_raises: _,
    } = r;
    sink.begin_object()?;
    flag(sink, "present", *present)?;
    text(sink, "header_type", header_type.as_deref())?;
    for (key, Check { ok, message }) in [
        ("placement", placement),
        ("yaml", yaml),
        ("checksum", checksum),
        ("schema", schema),
        ("genome_link", genome_link),
    ] {
        sink.key(key)?;
        sink.begin_object()?;
        maybe(sink, "ok", *ok)?;
        text(sink, "message", Some(message))?;
        sink.end_object()?;
    }
    text(sink, "genome_match", genome_match.map(GenomeMatch::as_str))?;
    text(sink, "genome_detail", Some(genome_detail))?;
    list(sink, "warnings", warnings, |sink, w| sink.string(w))?;
    sink.end_object()
}

/// What a combine or a convert says beside its output.
#[derive(Clone, Copy, Debug)]
pub enum WrittenDocument<'a> {
    /// `status` `written`.
    Written {
        /// The written record's type.
        header_type: &'a str,
        /// The stamped checksum; none for a convert.
        checksum: Option<&'a str>,
        /// The output's size.
        output_bytes: u64,
        /// The validation warnings.
        warnings: &'a [Diagnostic],
    },
    /// `status` `rejected`, with why: a verdict on the input, no output.
    Rejected(&'a Diagnostic),
}

impl Walk for WrittenDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let (status, header_type, checksum, output_bytes, warnings, rejection) = match *self {
            WrittenDocument::Written {
                header_type,
                checksum,
                output_bytes,
                warnings,
            } => (
                "written",
                Some(header_type),
                checksum,
                output_bytes,
                warnings,
                None,
            ),
            WrittenDocument::Rejected(d) => ("rejected", None, None, 0, &[][..], Some(d)),
        };
        sink.begin_object()?;
        text(sink, "status", Some(status))?;
        text(sink, "header_type", header_type)?;
        text(sink, "checksum", checksum)?;
        number(sink, "output_bytes", Some(output_bytes))?;
        list(sink, "warnings", warnings, diagnostic)?;
        optional(sink, "diagnostic", rejection, diagnostic)?;
        sink.end_object()
    }
}

/// What a strip says beside its payload.
#[derive(Clone, Copy, Debug)]
pub enum StripDocument<'a> {
    /// `status` `stripped`.
    Stripped(&'a StripSummary),
    /// `status` `rejected`.
    Rejected {
        /// Why.
        diagnostic: &'a Diagnostic,
        /// The payload already handed to the caller (0 where a strip gives
        /// all or nothing).
        written_bytes: u64,
    },
}

impl Walk for StripDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let (status, summary, written, rejection) = match *self {
            StripDocument::Stripped(s) => ("stripped", Some(s), s.payload_bytes, None),
            StripDocument::Rejected {
                diagnostic,
                written_bytes,
            } => ("rejected", None, written_bytes, Some(diagnostic)),
        };
        sink.begin_object()?;
        text(sink, "status", Some(status))?;
        number(sink, "header_lines", summary.map(|s| s.header_lines))?;
        number(sink, "header_bytes", summary.map(|s| s.header_bytes))?;
        number(sink, "payload_bytes", summary.map(|s| s.payload_bytes))?;
        number(sink, "written_bytes", Some(written))?;
        optional(sink, "diagnostic", rejection, diagnostic)?;
        sink.end_object()
    }
}

/// A member that is `true`, `false` or null.
pub(super) fn maybe<S: Sink>(sink: &mut S, key: &str, value: Option<bool>) -> Result<(), S::Error> {
    sink.key(key)?;
    match value {
        Some(value) => sink.bool(value),
        None => sink.null(),
    }
}

/// A member that `each` writes, or null.
pub(super) fn optional<S: Sink, T>(
    sink: &mut S,
    key: &str,
    item: Option<&T>,
    each: impl FnOnce(&mut S, &T) -> Result<(), S::Error>,
) -> Result<(), S::Error> {
    sink.key(key)?;
    match item {
        Some(item) => each(sink, item),
        None => sink.null(),
    }
}
