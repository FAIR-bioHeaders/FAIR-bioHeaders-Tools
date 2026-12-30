// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The M8, M9 and M9.2 documents (contracts/migrate.md), each as one walker
//! (specs/021 contracts/binding-layer.md BL-3): the text, its length and the
//! JSON value of a document all come from here. A walker allocates nothing.

use super::ledger::LEDGER_VERSION;
use super::{
    Change, ChangeKind, Compression, ErrorContext, Ledger, LedgerEntry, MigrateError, Migration,
    Need, OperationName, REPORT_VERSION, Suggestion,
};
use crate::binding::document::{Signed, Sink, Walk};
use crate::engine::{Container, Engine};
use crate::report::Diagnostic;
use crate::value::Value;

/// The M9 document of a migration.
#[derive(Clone, Copy, Debug)]
pub struct MigrationDocument<'a> {
    migration: &'a Migration,
    engine: &'a Engine,
}

impl<'a> MigrationDocument<'a> {
    /// The document `engine` writes of `migration`.
    pub fn new(migration: &'a Migration, engine: &'a Engine) -> MigrationDocument<'a> {
        MigrationDocument { migration, engine }
    }
}

impl Walk for MigrationDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let m = self.migration;
        document(sink, self.engine, Some(m), m.status.as_str(), None)
    }
}

/// The M9.2 document of a failed migrate call.
#[derive(Clone, Copy, Debug)]
pub struct ErrorDocument<'a> {
    error: &'a MigrateError,
    engine: &'a Engine,
}

impl<'a> ErrorDocument<'a> {
    /// The document `engine` writes of `error`.
    pub fn new(error: &'a MigrateError, engine: &'a Engine) -> ErrorDocument<'a> {
        ErrorDocument { error, engine }
    }
}

impl Walk for ErrorDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        let status = match self.error {
            MigrateError::Usage { .. } => "usage-error",
            _ => "error",
        };
        let ErrorContext(seen) = self.error.context();
        document(sink, self.engine, seen.as_deref(), status, Some(self.error))
    }
}

/// The ledger document (M8), as [`Ledger::to_json`] writes it.
#[derive(Clone, Copy, Debug)]
pub struct LedgerDocument<'a>(&'a Ledger);

impl<'a> LedgerDocument<'a> {
    pub(super) fn new(ledger: &'a Ledger) -> LedgerDocument<'a> {
        LedgerDocument(ledger)
    }
}

impl Walk for LedgerDocument<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        sink.begin_object()?;
        text(sink, "ledger_version", Some(LEDGER_VERSION))?;
        sink.key("entries")?;
        sink.begin_array()?;
        for entry in self.0.entries() {
            ledger_entry(sink, entry)?;
        }
        sink.end_array()?;
        sink.end_object()
    }
}

/// Every top-level key of the M9 document, in its order. Without a
/// migration (the call failed before selection) each is empty.
fn document<S: Sink>(
    sink: &mut S,
    engine: &Engine,
    m: Option<&Migration>,
    status: &str,
    error: Option<&MigrateError>,
) -> Result<(), S::Error> {
    sink.begin_object()?;
    text(sink, "report_version", Some(REPORT_VERSION))?;
    text(sink, "operation", Some("migrate"))?;
    text(sink, "status", Some(status))?;
    let container = m.and_then(|m| m.container).map(Container::as_str);
    text(sink, "container", container)?;
    let compression = m.and_then(|m| m.compression).map(Compression::as_str);
    text(sink, "compression", compression)?;
    source(sink, m)?;
    target(sink, m)?;
    sink.key("checksum")?;
    sink.begin_object()?;
    text(sink, "before", m.and_then(|m| m.checksum_before.as_deref()))?;
    flag(sink, "verified", m.is_some_and(|m| m.checksum_verified))?;
    text(sink, "after", m.and_then(|m| m.checksum_after.as_deref()))?;
    sink.end_object()?;
    list(sink, "changes", m.map_or(&[], |m| &m.changes), change)?;
    number(
        sink,
        "operations_applied",
        Some(m.map_or(0, |m| m.operations_applied)),
    )?;
    list(sink, "needs", m.map_or(&[], |m| &m.needs), need)?;
    let warnings = m.map_or(&[][..], |m| &m.source_warnings);
    list(sink, "source_warnings", warnings, diagnostic)?;
    list(sink, "warnings", m.map_or(&[], |m| &m.warnings), diagnostic)?;
    list(
        sink,
        "diagnostics",
        m.map_or(&[], |m| &m.diagnostics),
        diagnostic,
    )?;
    sink.key("ledger_entry")?;
    match m.and_then(|m| m.ledger_entry.as_ref()) {
        Some(entry) => ledger_entry(sink, entry)?,
        None => sink.null()?,
    }
    number(sink, "output_bytes", Some(m.map_or(0, |m| m.output_bytes)))?;
    sink.key("error")?;
    match error {
        Some(error) => error_object(sink, error)?,
        None => sink.null()?,
    }
    let p = engine.provenance();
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

fn source<S: Sink>(sink: &mut S, m: Option<&Migration>) -> Result<(), S::Error> {
    sink.key("source")?;
    let Some((m, s)) = m.and_then(|m| Some((m, m.source.as_ref()?))) else {
        return sink.null();
    };
    sink.begin_object()?;
    text(sink, "header_type", Some(&s.header_type))?;
    text(sink, "release", Some(&s.release))?;
    text(sink, "rule", Some(s.rule))?;
    value(sink, "schema", m.source_schema.as_ref())?;
    value(sink, "schema_version", m.source_schema_version.as_ref())?;
    sink.end_object()
}

fn target<S: Sink>(sink: &mut S, m: Option<&Migration>) -> Result<(), S::Error> {
    sink.key("target")?;
    let Some(t) = m.and_then(|m| m.target.as_ref()) else {
        return sink.null();
    };
    sink.begin_object()?;
    text(sink, "header_type", Some(&t.header_type))?;
    text(sink, "release", Some(&t.release))?;
    text(sink, "schema", t.schema.as_deref())?;
    text(sink, "schema_version", Some(&t.schema_version))?;
    sink.end_object()
}

fn error_object<S: Sink>(sink: &mut S, error: &MigrateError) -> Result<(), S::Error> {
    sink.begin_object()?;
    text(sink, "kind", Some(error.kind().as_str()))?;
    text(sink, "code", error.usage_code().map(|c| c.as_str()))?;
    // A usage error's message alone: `code` already names its code.
    if let MigrateError::Usage {
        pointer, message, ..
    } = error
    {
        text(sink, "pointer", pointer.as_deref())?;
        text(sink, "message", Some(message))?;
    } else {
        text(sink, "pointer", None)?;
        sink.key("message")?;
        sink.string_of(error)?;
    }
    sink.end_object()
}

fn change<S: Sink>(sink: &mut S, c: &Change) -> Result<(), S::Error> {
    sink.begin_object()?;
    text(sink, "kind", Some(c.kind.as_str()))?;
    let pointer = c.pointer.as_deref();
    match c.kind {
        ChangeKind::MarkerEscaped => {
            text(sink, "pointer", pointer)?;
            number(sink, "count", c.count)?;
        }
        ChangeKind::BlockScalarRequoted => {
            text(sink, "pointer", pointer)?;
            text(sink, "indicator", c.indicator.as_deref())?;
        }
        ChangeKind::CommentRemoved => {
            number(sink, "line", c.line)?;
            text(sink, "text", c.text.as_deref())?;
        }
        ChangeKind::HeaderRewritten | ChangeKind::DocumentRewritten => {
            number(sink, "lines_before", c.lines_before)?;
            number(sink, "lines_after", c.lines_after)?;
            number(sink, "bytes_before", c.bytes_before)?;
            number(sink, "bytes_after", c.bytes_after)?;
        }
        ChangeKind::BomRemoved => {}
        kind => {
            if kind == ChangeKind::Operation {
                text(sink, "op", c.op.map(OperationName::as_str))?;
            }
            text(sink, "pointer", pointer)?;
            content(sink, "from", c.from.as_ref())?;
            content(sink, "to", c.to.as_ref())?;
        }
    }
    sink.end_object()
}

fn need<S: Sink>(sink: &mut S, n: &Need) -> Result<(), S::Error> {
    sink.begin_object()?;
    text(sink, "pointer", Some(&n.pointer))?;
    text(sink, "reason", Some(n.reason.as_str()))?;
    text(sink, "code", Some(n.code))?;
    text(sink, "message", Some(&n.message))?;
    list(sink, "suggestions", &n.suggestions, suggestion)?;
    number(sink, "default", n.default)?;
    list(sink, "cli", &n.cli, |sink, line| sink.string(line))?;
    sink.end_object()
}

fn suggestion<S: Sink>(sink: &mut S, s: &Suggestion) -> Result<(), S::Error> {
    sink.begin_object()?;
    list(sink, "operations", &s.operations, |sink, o| {
        sink.begin_object()?;
        text(sink, "op", Some(o.op.as_str()))?;
        text(sink, "path", Some(&o.path))?;
        if o.value.is_some() {
            content(sink, "value", o.value.as_ref())?;
        }
        if o.value_hint.is_some() {
            text(sink, "value_hint", o.value_hint.as_deref())?;
        }
        sink.end_object()
    })?;
    flag(sink, "mechanical", s.mechanical)?;
    flag(sink, "lossy", s.lossy)?;
    flag(sink, "review", s.review)?;
    sink.end_object()
}

/// A diagnostic in the flattened form of the Wasm reports (M9).
pub(crate) fn diagnostic<S: Sink>(sink: &mut S, d: &Diagnostic) -> Result<(), S::Error> {
    sink.begin_object()?;
    diagnostic_members(sink, d)?;
    sink.end_object()
}

/// A diagnostic's members, for an object that holds more.
pub(crate) fn diagnostic_members<S: Sink>(sink: &mut S, d: &Diagnostic) -> Result<(), S::Error> {
    text(sink, "severity", Some(d.severity.as_str()))?;
    text(sink, "code", Some(d.code))?;
    text(sink, "rule", d.rule)?;
    text(sink, "layer", Some(d.layer.as_str()))?;
    text(sink, "message", Some(&d.message))?;
    number(sink, "header_line", d.location.header_line)?;
    number(sink, "byte_offset", d.location.byte_offset)?;
    number(sink, "byte_len", d.location.byte_len)?;
    text(sink, "json_pointer", d.location.json_pointer.as_deref())
}

fn ledger_entry<S: Sink>(sink: &mut S, e: &LedgerEntry) -> Result<(), S::Error> {
    sink.begin_object()?;
    text(sink, "file", e.file.as_deref())?;
    text(sink, "header_type", Some(&e.header_type))?;
    text(sink, "old", Some(&e.old))?;
    text(sink, "new", Some(&e.new))?;
    sink.end_object()
}

/// A member that is a string or null.
pub(crate) fn text<S: Sink>(sink: &mut S, key: &str, text: Option<&str>) -> Result<(), S::Error> {
    sink.key(key)?;
    match text {
        Some(text) => sink.string(text),
        None => sink.null(),
    }
}

/// A member that is an integer or null.
pub(crate) fn number<S: Sink, N: TryInto<u64>>(
    sink: &mut S,
    key: &str,
    n: Option<N>,
) -> Result<(), S::Error> {
    sink.key(key)?;
    match n.and_then(|n| n.try_into().ok()) {
        Some(n) => sink.unsigned(n),
        None => sink.null(),
    }
}

pub(crate) fn flag<S: Sink>(sink: &mut S, key: &str, value: bool) -> Result<(), S::Error> {
    sink.key(key)?;
    sink.bool(value)
}

/// A member that is record content, or null.
pub(crate) fn value<S: Sink>(
    sink: &mut S,
    key: &str,
    value: Option<&Value>,
) -> Result<(), S::Error> {
    sink.key(key)?;
    match value {
        Some(value) => value.walk(sink),
        None => sink.null(),
    }
}

/// [`value`], keeping the sign of `-0.0`: what a change states is what the
/// record had and what the output has.
fn content<S: Sink>(sink: &mut S, key: &str, value: Option<&Value>) -> Result<(), S::Error> {
    sink.key(key)?;
    match value {
        Some(value) => Signed(value).walk(sink),
        None => sink.null(),
    }
}

pub(crate) fn list<S: Sink, T>(
    sink: &mut S,
    key: &str,
    items: &[T],
    item: impl Fn(&mut S, &T) -> Result<(), S::Error>,
) -> Result<(), S::Error> {
    sink.key(key)?;
    sink.begin_array()?;
    for one in items {
        item(sink, one)?;
    }
    sink.end_array()
}
