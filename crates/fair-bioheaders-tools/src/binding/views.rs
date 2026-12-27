// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The derived JSON views, for logging and differentials: `Report::to_json`
//! (the C ABI's `fh_result_json`) and the C ABI's `fh_parentlinks_json` and
//! applied limits. They were released (`core-v0.10.0`) with fewer members
//! than the documents of [`super::results`] and [`super::computed`], so each
//! has its own walker and keeps its bytes.

use super::computed::verdict_parts;
use super::document::{Sink, Walk};
use super::results::{checksums, layer, optional, selected};
use crate::migrate::document::{diagnostic, flag, list, number, text, value};
use crate::parentlink::{Claim, ParentDisposition, ParentLinkReport, ParentRow};
use crate::report::{Diagnostic, Provenance, Report};

/// `Report::to_json`, in `camelCase`: the report without its container and
/// the limits applied.
#[derive(Clone, Copy, Debug)]
pub struct ReportView<'a>(pub &'a Report);

impl Walk for ReportView<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let report = self.0;
        sink.begin_object()?;
        text(sink, "outcome", Some(report.outcome.as_str()))?;
        list(sink, "layers", &report.layers, layer)?;
        list(sink, "diagnostics", &report.diagnostics, diagnostic)?;
        optional(sink, "selection", report.selection.as_ref(), selected)?;
        optional(sink, "checksum", report.checksum.as_ref(), checksums)?;
        value(sink, "metadata", report.metadata.as_ref())?;
        let p = &report.provenance;
        sink.key("provenance")?;
        sink.begin_object()?;
        text(sink, "engine_version", Some(&p.engine_version))?;
        text(sink, "abi_version", Some(&p.abi_version))?;
        text(sink, "bundle_id", Some(&p.bundle_id))?;
        text(
            sink,
            "bundle_manifest_sha256",
            Some(&p.bundle_manifest_sha256),
        )?;
        text(sink, "spec_commit", Some(&p.spec_commit))?;
        text(sink, "profile_id", Some(&p.profile_id))?;
        text(sink, "profile_sha256", Some(&p.profile_sha256))?;
        sink.end_object()?;
        sink.end_object()
    }
}

/// The limits applied, as the C ABI's provenance field 7:
/// `[{"kind", "value", "raised"}]`.
#[derive(Clone, Copy, Debug)]
pub struct LimitsView<'a>(pub &'a Provenance);

impl Walk for LimitsView<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        sink.begin_array()?;
        for (kind, limit, raised) in &self.0.limits_applied {
            sink.begin_object()?;
            text(sink, "kind", Some(kind))?;
            number(sink, "value", Some(*limit))?;
            flag(sink, "raised", *raised)?;
            sink.end_object()?;
        }
        sink.end_array()
    }
}

/// The C ABI's parent-link view (`fh_parentlinks_json`), in `snake_case`:
/// outcomes instead of whole reports. The text an incomplete claim lacks is
/// empty here, not null.
#[derive(Clone, Copy, Debug)]
pub struct ParentLinksView<'a>(pub &'a ParentLinkReport);

impl Walk for ParentLinksView<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let report = self.0;
        sink.begin_object()?;
        text(sink, "status", Some(report.status.as_str()))?;
        flag(sink, "require_all", report.require_all)?;
        text(sink, "target_outcome", Some(report.target.as_str()))?;
        list(sink, "claims", &report.claims, claim)?;
        list(sink, "parents", &report.parents, parent)?;
        sink.key("diagnostics")?;
        sink.begin_array()?;
        for (d, parent) in report.diagnostics.iter().zip(&report.diagnostic_parents) {
            about(sink, d, *parent)?;
        }
        sink.end_array()?;
        list(sink, "notices", &report.notices, |sink, n| sink.string(n))?;
        sink.end_object()
    }
}

fn claim<S: Sink>(sink: &mut S, claim: &Claim) -> Result<(), S::Error> {
    let (verdict, reason, parents) = verdict_parts(&claim.verdict);
    sink.begin_object()?;
    number(sink, "index", Some(claim.index))?;
    text(sink, "header_type", Some(&claim.header_type))?;
    text(sink, "checksum", Some(&claim.checksum))?;
    text(sink, "relationship", claim.relationship.as_deref())?;
    text(sink, "verdict", Some(verdict))?;
    text(sink, "reason", reason)?;
    list(sink, "parents", parents, |sink, i| sink.unsigned(*i as u64))?;
    sink.end_object()
}

fn parent<S: Sink>(sink: &mut S, row: &ParentRow) -> Result<(), S::Error> {
    let (code, message) = match &row.disposition {
        ParentDisposition::Unchecked { code, message } => (Some(&**code), Some(&**message)),
        _ => (None, None),
    };
    sink.begin_object()?;
    text(sink, "label", Some(&row.label))?;
    text(sink, "disposition", Some(row.disposition.as_str()))?;
    text(sink, "code", code)?;
    text(sink, "message", message)?;
    text(sink, "outcome", Some(row.report.outcome.as_str()))?;
    sink.end_object()
}

/// A parent-link diagnostic and the parent it is about.
fn about<S: Sink>(sink: &mut S, d: &Diagnostic, parent: Option<usize>) -> Result<(), S::Error> {
    sink.begin_object()?;
    text(sink, "severity", Some(d.severity.as_str()))?;
    text(sink, "code", Some(d.code))?;
    text(sink, "rule", d.rule)?;
    text(sink, "message", Some(&d.message))?;
    text(sink, "json_pointer", d.location.json_pointer.as_deref())?;
    number(sink, "parent", parent)?;
    sink.end_object()
}
