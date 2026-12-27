// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The documents of what is computed over sequences, parents and FHGM
//! models, each as one walker: SeqCol, vitalStats, parent links and the FHGM
//! report. A result whose error is the call's failure (memory, or an engine
//! error) has no document: `new` gives the error back.

use super::document::{Sink, Walk};
use super::results::{ReportDocument, maybe, optional};
use crate::fhgm::{FhgmError, FhgmReport, Pointer, RuleEvidence, SnapshotEvidence};
use crate::header_report::ReferenceParent;
use crate::migrate::document::{diagnostic, diagnostic_members, flag, list, number, text, value};
use crate::parentlink::{
    Claim, ClaimVerdict, NotCheckedReason, ParentDisposition, ParentLinkReport, ParentRow,
};
use crate::report::Diagnostic;
use crate::seqcol::{SeqCol, SeqColError, SeqColLevel1};
use crate::vitalstats::{VitalStats, VitalStatsError};
use std::collections::BTreeMap;

/// A sequence collection: `status` (`computed`, `rejected` with the
/// `diagnostic` of the framing or of the `seqcol_memory_bytes` limit, or
/// `not-utf8` with the reference's `message`), the level-0 `digest`, the
/// `level1` digests, the level-2 arrays `names`, `lengths` and `sequences`,
/// and the reading's `warnings`.
#[derive(Clone, Debug)]
pub struct SeqColDocument<'a>(SeqColOutcome<'a>);

#[derive(Clone, Debug)]
enum SeqColOutcome<'a> {
    Computed {
        collection: &'a SeqCol,
        level1: SeqColLevel1,
        digest: String,
    },
    NotUtf8(&'a str),
    Rejected(&'a Diagnostic),
}

impl<'a> SeqColDocument<'a> {
    /// The document of `result`, its digests computed.
    pub fn new(
        result: &'a Result<SeqCol, SeqColError>,
    ) -> Result<SeqColDocument<'a>, &'a SeqColError> {
        Ok(SeqColDocument(match result {
            Ok(collection) => {
                let level1 = collection.level1();
                SeqColOutcome::Computed {
                    collection,
                    digest: level1.digest(),
                    level1,
                }
            }
            Err(SeqColError::Data(message)) => SeqColOutcome::NotUtf8(message),
            Err(SeqColError::Framing(d) | SeqColError::Limit(d)) => SeqColOutcome::Rejected(d),
            Err(e @ (SeqColError::OutOfMemory(_) | SeqColError::Engine(_))) => return Err(e),
        }))
    }
}

impl Walk for SeqColDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let (status, computed, message, rejection) = match &self.0 {
            SeqColOutcome::Computed {
                collection,
                level1,
                digest,
            } => ("computed", Some((*collection, level1, digest)), None, None),
            SeqColOutcome::NotUtf8(message) => ("not-utf8", None, Some(*message), None),
            SeqColOutcome::Rejected(d) => ("rejected", None, None, Some(*d)),
        };
        let digest = computed.map(|(_, _, digest)| digest.as_str());
        let level1 = computed.map(|(_, level1, _)| level1);
        let (names, lengths, sequences, warnings) = computed.map_or(
            (&[][..], &[][..], &[][..], &[][..]),
            |(collection, _, _)| {
                let SeqCol {
                    names,
                    lengths,
                    sequences,
                    warnings,
                } = collection;
                (names, lengths, sequences, warnings)
            },
        );
        sink.begin_object()?;
        text(sink, "status", Some(status))?;
        text(sink, "digest", digest)?;
        optional(sink, "level1", level1, |sink, level1| {
            let SeqColLevel1 {
                names,
                lengths,
                sequences,
            } = level1;
            sink.begin_object()?;
            text(sink, "names", Some(names))?;
            text(sink, "lengths", Some(lengths))?;
            text(sink, "sequences", Some(sequences))?;
            sink.end_object()
        })?;
        strings(sink, "names", names)?;
        list(sink, "lengths", lengths, |sink, n| sink.unsigned(*n))?;
        strings(sink, "sequences", sequences)?;
        strings(sink, "warnings", warnings)?;
        text(sink, "message", message)?;
        optional(sink, "diagnostic", rejection, diagnostic)?;
        sink.end_object()
    }
}

/// `vitalStats`: `status` (`computed`, `rejected` with the framing
/// `diagnostic`, or `no-stats` with the reference's `message`), the
/// statistics (`contig_nx` and `scaffold_nx` as `[N50, L50, N90, L90]`;
/// `contig_nx` null when every base is N; `gc_hundredths` null without
/// A/C/G/T/U) and the reference's `warnings`.
#[derive(Clone, Copy, Debug)]
pub struct VitalStatsDocument<'a>(StatsOutcome<'a>);

#[derive(Clone, Copy, Debug)]
enum StatsOutcome<'a> {
    Computed(&'a VitalStats, &'a [String]),
    NoStats(&'a str),
    Rejected(&'a Diagnostic),
}

impl<'a> VitalStatsDocument<'a> {
    /// The document of `result`.
    pub fn new(
        result: &'a Result<(VitalStats, Vec<String>), VitalStatsError>,
    ) -> Result<VitalStatsDocument<'a>, &'a VitalStatsError> {
        Ok(VitalStatsDocument(match result {
            Ok((stats, warnings)) => StatsOutcome::Computed(stats, warnings),
            Err(VitalStatsError::Data(message)) => StatsOutcome::NoStats(message),
            Err(VitalStatsError::Framing(d)) => StatsOutcome::Rejected(d),
            Err(e @ (VitalStatsError::OutOfMemory(_) | VitalStatsError::Engine(_))) => {
                return Err(e);
            }
        }))
    }
}

impl Walk for VitalStatsDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let (status, stats, warnings, message, rejection) = match self.0 {
            StatsOutcome::Computed(stats, warnings) => {
                ("computed", Some(stats), warnings, None, None)
            }
            StatsOutcome::NoStats(message) => ("no-stats", None, &[][..], Some(message), None),
            StatsOutcome::Rejected(d) => ("rejected", None, &[][..], None, Some(d)),
        };
        let nx = |sink: &mut S, nx: &[u64; 4]| integers(sink, nx);
        sink.begin_object()?;
        text(sink, "status", Some(status))?;
        number(sink, "total_base_pairs", stats.map(|s| s.total_base_pairs))?;
        number(sink, "number_contigs", stats.map(|s| s.number_contigs))?;
        number(sink, "number_scaffolds", stats.map(|s| s.number_scaffolds))?;
        let contigs = stats.and_then(|s| s.contig_nx.as_ref());
        optional(sink, "contig_nx", contigs, nx)?;
        optional(sink, "scaffold_nx", stats.map(|s| &s.scaffold_nx), nx)?;
        number(sink, "gc_hundredths", stats.and_then(|s| s.gc_hundredths))?;
        strings(sink, "warnings", warnings)?;
        text(sink, "message", message)?;
        optional(sink, "diagnostic", rejection, diagnostic)?;
        sink.end_object()
    }
}

/// The parent-link document, with every report as [`ReportDocument`]:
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
#[derive(Clone, Copy, Debug)]
pub struct ParentLinksDocument<'a>(pub &'a ParentLinkReport);

impl Walk for ParentLinksDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let ParentLinkReport {
            status,
            require_all,
            claims,
            parents,
            // The target's outcome is its report's.
            target: _,
            target_report,
            diagnostics,
            diagnostic_parents,
            notices,
        } = self.0;
        sink.begin_object()?;
        text(sink, "status", Some(status.as_str()))?;
        flag(sink, "require_all", *require_all)?;
        list(sink, "claims", claims, claim)?;
        list(sink, "parents", parents, parent)?;
        sink.key("target")?;
        ReportDocument(target_report).walk(sink)?;
        sink.key("diagnostics")?;
        sink.begin_array()?;
        for (d, parent) in diagnostics.iter().zip(diagnostic_parents) {
            sink.begin_object()?;
            diagnostic_members(sink, d)?;
            number(sink, "parent", *parent)?;
            sink.end_object()?;
        }
        sink.end_array()?;
        strings(sink, "notices", notices)?;
        sink.end_object()
    }
}

/// A claim's verdict and reason by name, and the parents it is about.
pub(super) fn verdict_parts(
    verdict: &ClaimVerdict,
) -> (&'static str, Option<&'static str>, &[usize]) {
    match verdict {
        ClaimVerdict::CheckedPass { parents } => ("checked-pass", None, parents),
        ClaimVerdict::CheckedFail { compared } => ("checked-fail", None, compared),
        ClaimVerdict::NotChecked { reason } => {
            let (reason, parents): (_, &[usize]) = match reason {
                NotCheckedReason::NoSuppliedParentOfType { header_type: _ } => {
                    ("no-supplied-parent-of-type", &[])
                }
                NotCheckedReason::NoReadableParentOfType {
                    header_type: _,
                    unreadable,
                } => ("no-readable-parent-of-type", unreadable),
                NotCheckedReason::IncompleteClaim => ("incomplete-claim", &[]),
            };
            ("not-checked", Some(reason), parents)
        }
    }
}

fn claim<S: Sink>(sink: &mut S, claim: &Claim) -> Result<(), S::Error> {
    let Claim {
        index,
        header_type,
        checksum,
        relationship,
        verdict,
    } = claim;
    let (name, reason, parents) = verdict_parts(verdict);
    /// Empty claim text (an incomplete claim) is null, as PyO3 gives None
    /// and the C ABI reports it absent (FH_E_RANGE).
    fn stated(text: &str) -> Option<&str> {
        (!text.is_empty()).then_some(text)
    }
    sink.begin_object()?;
    number(sink, "index", Some(*index))?;
    text(sink, "header_type", stated(header_type))?;
    text(sink, "checksum", stated(checksum))?;
    text(sink, "relationship", relationship.as_deref())?;
    text(sink, "verdict", Some(name))?;
    text(sink, "reason", reason)?;
    list(sink, "parents", parents, |sink, i| sink.unsigned(*i as u64))?;
    sink.end_object()
}

fn parent<S: Sink>(sink: &mut S, row: &ParentRow) -> Result<(), S::Error> {
    let ParentRow {
        label,
        disposition,
        report,
        reference,
    } = row;
    let (code, message) = match disposition {
        ParentDisposition::Unchecked { code, message } => (Some(&**code), Some(&**message)),
        ParentDisposition::RecordedMatch
        | ParentDisposition::NotRecorded
        | ParentDisposition::ComparedNoMatch => (None, None),
    };
    sink.begin_object()?;
    text(sink, "label", Some(label))?;
    text(sink, "disposition", Some(disposition.as_str()))?;
    text(sink, "code", code)?;
    text(sink, "message", message)?;
    sink.key("report")?;
    ReportDocument(report).walk(sink)?;
    sink.key("reference")?;
    reference_view(sink, reference)?;
    sink.end_object()
}

/// The reference reader's view of a parent.
fn reference_view<S: Sink>(sink: &mut S, view: &ReferenceParent) -> Result<(), S::Error> {
    #[derive(Default)]
    struct View<'a> {
        checksum: Option<&'a str>,
        header_type: Option<&'a str>,
        metadata: Option<&'a crate::value::Value>,
        reason: Option<&'a str>,
        kind: Option<&'a str>,
        message: Option<&'a str>,
        exact: Option<bool>,
        diagnostic: Option<&'a Diagnostic>,
    }
    let (status, v) = match view {
        ReferenceParent::Read {
            checksum,
            header_type,
            metadata,
        } => (
            "read",
            View {
                checksum: Some(checksum),
                header_type: header_type.as_deref(),
                metadata: Some(metadata),
                ..View::default()
            },
        ),
        ReferenceParent::Unread {
            reason,
            reason_exact,
        } => (
            "unread",
            View {
                reason: Some(reason),
                exact: Some(*reason_exact),
                ..View::default()
            },
        ),
        ReferenceParent::Raised {
            python_type,
            message,
            message_exact,
        } => (
            "raised",
            View {
                kind: Some(python_type),
                message: Some(message),
                exact: Some(*message_exact),
                ..View::default()
            },
        ),
        ReferenceParent::Limit(d) => (
            "limit",
            View {
                diagnostic: Some(d),
                ..View::default()
            },
        ),
    };
    sink.begin_object()?;
    text(sink, "status", Some(status))?;
    text(sink, "checksum", v.checksum)?;
    text(sink, "header_type", v.header_type)?;
    value(sink, "metadata", v.metadata)?;
    text(sink, "reason", v.reason)?;
    text(sink, "type", v.kind)?;
    text(sink, "message", v.message)?;
    maybe(sink, "exact", v.exact)?;
    optional(sink, "diagnostic", v.diagnostic, diagnostic)?;
    sink.end_object()
}

/// The FHGM document, every key present:
///
/// - `status`: `report` (a layered report, with model-rule rejections
///   inside it), `lane` (the reference's `FHGMLaneError`: the lane is
///   closed or its pinned bytes drifted; `message`), `raised` (the
///   reference raises reading the carrier or a predecessor: `raised` is
///   `{type, message, exact}`) or `limit` (an engine limit; `diagnostic`);
/// - `report`: `label`, `contract` (the selected contract's identity, an
///   object with its keys in the reference's order), `model`, `header`,
///   `feature` (`pass`, `reject`, `not-run`), `checksum` (`verify`,
///   `stale`, `not-run`), `feature_reason`, `rule`, `reason`, `base`,
///   `base_sha256`, `records`, `pointers` (`{modelId, verdict, detail}`),
///   `history`, `disclosure`, `rules` (`K1`..`K6`: `{status, reason}`),
///   `snapshots` (`{subject, rules}`), `warnings` and `lines` (the report
///   block); or null;
/// - `inexact` (fields whose text is the engine's own) and `divergences`
///   (the pinned divergences the run touched, for a report or a raise);
/// - `message`, `raised`, `diagnostic`: each null unless its status.
#[derive(Clone, Copy, Debug)]
pub struct FhgmDocument<'a>(FhgmOutcome<'a>);

#[derive(Clone, Copy, Debug)]
enum FhgmOutcome<'a> {
    Report(&'a FhgmReport),
    Lane(&'a str),
    Raised {
        python_type: &'a str,
        message: &'a str,
        exact: bool,
        divergences: &'a [&'static str],
    },
    Limit(&'a Diagnostic),
}

impl<'a> FhgmDocument<'a> {
    /// The document of `result`.
    pub fn new(
        result: Result<&'a FhgmReport, &'a FhgmError>,
    ) -> Result<FhgmDocument<'a>, &'a crate::EngineError> {
        Ok(FhgmDocument(match result {
            Ok(report) => FhgmOutcome::Report(report),
            Err(FhgmError::Lane(message)) => FhgmOutcome::Lane(message),
            Err(FhgmError::Raised {
                python_type,
                message,
                message_exact,
                divergences,
            }) => FhgmOutcome::Raised {
                python_type,
                message,
                exact: *message_exact,
                divergences,
            },
            Err(FhgmError::Limit(d)) => FhgmOutcome::Limit(d),
            Err(FhgmError::Engine(e)) => return Err(e),
        }))
    }
}

impl Walk for FhgmDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let none: &[&str] = &[];
        let (status, report, inexact, divergences) = match self.0 {
            FhgmOutcome::Report(r) => ("report", Some(r), &r.inexact[..], &r.divergences[..]),
            FhgmOutcome::Lane(_) => ("lane", None, none, none),
            FhgmOutcome::Raised { divergences, .. } => ("raised", None, none, divergences),
            FhgmOutcome::Limit(_) => ("limit", None, none, none),
        };
        let message = match self.0 {
            FhgmOutcome::Lane(message) => Some(message),
            _ => None,
        };
        sink.begin_object()?;
        text(sink, "status", Some(status))?;
        optional(sink, "report", report, fhgm_report)?;
        strings(sink, "inexact", inexact)?;
        strings(sink, "divergences", divergences)?;
        text(sink, "message", message)?;
        sink.key("raised")?;
        match self.0 {
            FhgmOutcome::Raised {
                python_type,
                message,
                exact,
                divergences: _,
            } => {
                sink.begin_object()?;
                text(sink, "type", Some(python_type))?;
                text(sink, "message", Some(message))?;
                flag(sink, "exact", exact)?;
                sink.end_object()?;
            }
            _ => sink.null()?,
        }
        let limit = match self.0 {
            FhgmOutcome::Limit(d) => Some(d),
            _ => None,
        };
        optional(sink, "diagnostic", limit, diagnostic)?;
        sink.end_object()
    }
}

fn fhgm_report<S: Sink>(sink: &mut S, r: &FhgmReport) -> Result<(), S::Error> {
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
        rules: evidence,
        snapshots,
        warnings,
        // Beside the report, not in it.
        inexact: _,
        divergences: _,
    } = r;
    sink.begin_object()?;
    text(sink, "label", Some(label))?;
    sink.key("contract")?;
    json(sink, contract)?;
    text(sink, "model", Some(model.as_str()))?;
    text(sink, "header", Some(header.as_str()))?;
    text(sink, "checksum", Some(checksum.as_str()))?;
    text(sink, "feature", Some(feature.as_str()))?;
    text(sink, "feature_reason", Some(feature_reason))?;
    text(sink, "rule", rule.as_deref())?;
    text(sink, "reason", reason.as_deref())?;
    text(sink, "base", base.as_deref())?;
    text(sink, "base_sha256", base_sha256.as_deref())?;
    number(sink, "records", *records)?;
    list(sink, "pointers", pointers, |sink, pointer| {
        let Pointer {
            model_id,
            verdict,
            detail,
        } = pointer;
        sink.begin_object()?;
        text(sink, "modelId", Some(model_id))?;
        text(sink, "verdict", Some(verdict))?;
        text(sink, "detail", Some(detail))?;
        sink.end_object()
    })?;
    number(sink, "history", Some(*history))?;
    text(sink, "disclosure", disclosure.as_deref())?;
    rules(sink, evidence)?;
    list(sink, "snapshots", snapshots, |sink, snapshot| {
        let SnapshotEvidence {
            subject,
            rules: evidence,
        } = snapshot;
        sink.begin_object()?;
        text(sink, "subject", Some(subject))?;
        rules(sink, evidence)?;
        sink.end_object()
    })?;
    strings(sink, "warnings", warnings)?;
    sink.key("lines")?;
    sink.begin_array()?;
    r.each_line(|line| sink.string_of(line))?;
    sink.end_array()?;
    sink.end_object()
}

/// `rules`: `{"K1": {status, reason}, ...}`.
fn rules<S: Sink>(sink: &mut S, rules: &BTreeMap<String, RuleEvidence>) -> Result<(), S::Error> {
    sink.key("rules")?;
    sink.begin_object()?;
    for (name, RuleEvidence { status, reason }) in rules {
        // A rule's name, not a key of the document: never re-cased.
        sink.content_key(name)?;
        sink.begin_object()?;
        text(sink, "status", Some(status.as_str()))?;
        text(sink, "reason", Some(reason))?;
        sink.end_object()?;
    }
    sink.end_object()
}

/// A JSON value as content: its keys are never re-cased.
fn json<S: Sink>(sink: &mut S, value: &serde_json::Value) -> Result<(), S::Error> {
    use serde_json::Value as Json;
    match value {
        Json::Null => sink.null(),
        Json::Bool(b) => sink.bool(*b),
        Json::Number(n) => sink.number_text(&n.to_string()),
        Json::String(s) => sink.string(s),
        Json::Array(items) => {
            sink.begin_array()?;
            for item in items {
                json(sink, item)?;
            }
            sink.end_array()
        }
        Json::Object(members) => {
            sink.begin_object()?;
            for (key, member) in members {
                sink.content_key(key)?;
                json(sink, member)?;
            }
            sink.end_object()
        }
    }
}

fn strings<S: Sink, T: AsRef<str>>(sink: &mut S, key: &str, items: &[T]) -> Result<(), S::Error> {
    list(sink, key, items, |sink, item| sink.string(item.as_ref()))
}

fn integers<S: Sink>(sink: &mut S, items: &[u64]) -> Result<(), S::Error> {
    sink.begin_array()?;
    for n in items {
        sink.unsigned(*n)?;
    }
    sink.end_array()
}
