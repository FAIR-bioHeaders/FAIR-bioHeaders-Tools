// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The FHGFF3 header report of a GFF3 file (Tools#214 W3, inventory row 19):
//! a port of Tools-Python `bioheaders.gff3.header_report`, which
//! gff3-validator's `headers` extra maps to its rules HDR-004 to HDR-010
//! (FAIR-bioHeaders-Specification spec 007, contracts/validator.md).
//!
//! Every check is a [`Check`]: `ok` is `Some(true)`, `Some(false)` (a
//! finding, with the reference's message) or `None` (not checked because an
//! earlier check failed, with the reference's reason). Messages are the
//! reference's text, field by field, with two documented exceptions:
//!
//! * a PyYAML syntax error is reported with the engine reader's message
//!   (PyYAML's context, position marks and snippets are not reproduced), and
//!   a deflate-data failure with the engine decoder's; the report lists such
//!   checks in [`HeaderReport::inexact`];
//! * where the reference raises out of `header_report` (a genome whose
//!   framing, compression or YAML is unreadable, or whose `accessionID` is
//!   neither an object nor empty), the call returns
//!   [`HeaderReportError::Raised`] with the Python exception type.
//!
//! One deliberate divergence: a truthy non-iterable `derivedFrom` (`1`,
//! `1.5`, `true`) makes the reference raise `TypeError`, but here gives a
//! report (its schema check says `derivedFrom` is not an array).
//!
//! Inputs beyond the engine's limits (header bytes or lines, YAML nodes or
//! depth, scalar bytes, in-memory bytes) are [`HeaderReportError::Limit`]:
//! the reference has no such limits, so there is no report to match.
//!
//! The genome is the caller's bytes and label: nothing here opens a file.
//! [`container_for_name`] is the reference's rule for the container of a
//! genome path (`_parent`: the name's suffix, after one `.gz`/`.bgz`).

use crate::diagnostics::Code;
use crate::engine::{
    Engine, EngineError, InputSource, PER_DIRECTIVE_BYTE, VERIFY_ROOM, VerifyError, guard,
    open_source,
};
use crate::report::Diagnostic;
use crate::schema;
use crate::selection::Choice;
use crate::value::{PY_INT_MAX_STR_DIGITS, Value};
use crate::{Container, yaml};

/// One check of the report: the reference's `{"ok": ..., "message": ...}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Check {
    /// `Some(true)` passed, `Some(false)` failed, `None` not checked.
    pub ok: Option<bool>,
    /// The failure, the not-checked reason, or the pass note (often empty).
    pub message: String,
}

impl Check {
    fn pass(message: impl Into<String>) -> Check {
        Check {
            ok: Some(true),
            message: message.into(),
        }
    }

    fn fail(message: impl Into<String>) -> Check {
        Check {
            ok: Some(false),
            message: message.into(),
        }
    }

    fn skipped(reason: &str) -> Check {
        Check {
            ok: None,
            message: format!("not checked: {reason}"),
        }
    }
}

/// The HDR-009 comparison of the genome link with a supplied genome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GenomeMatch {
    /// The genome is the linked one.
    Matched,
    /// The genome is not the linked one.
    NotMatched,
    /// The genome could not be compared.
    NotChecked,
}

impl GenomeMatch {
    /// The reference's string (`"matched"`, `"not matched"`, `"not checked"`).
    pub fn as_str(self) -> &'static str {
        match self {
            GenomeMatch::Matched => "matched",
            GenomeMatch::NotMatched => "not matched",
            GenomeMatch::NotChecked => "not checked",
        }
    }
}

/// The reference's `header_report` result.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeaderReport {
    /// Any `#~` header lines (or a placement failure).
    pub present: bool,
    /// The header type, once the header has been read.
    pub header_type: Option<String>,
    /// HDR-004: the header block is well placed and the file decodes.
    pub placement: Check,
    /// HDR-006: the header is YAML holding an object.
    pub yaml: Check,
    /// HDR-005: the checksum line and the recomputed checksum.
    pub checksum: Check,
    /// HDR-007: selection and the bundled schema (the first five errors).
    pub schema: Check,
    /// HDR-008: the genome link (G2, D-03).
    pub genome_link: Check,
    /// HDR-009: only with a genome and a passing genome link.
    pub genome_match: Option<GenomeMatch>,
    /// The HDR-009 detail (empty without a comparison).
    pub genome_detail: String,
    /// HDR-010: header and native directive disagreements.
    pub warnings: Vec<String>,
    /// The checks whose message is the engine's text, not the reference's:
    /// `"yaml"` for a PyYAML syntax error (PyYAML's context and marks are not
    /// reproduced), `"placement"` for a deflate-data or gzip header-field
    /// failure (zlib's wording is not reproduced), `"schema"` for an error
    /// kind the bundled contracts do not use, or for a header number Python
    /// reads as another value (`python-number`: then the verdict itself, not
    /// only its text, may differ). Empty in every other case.
    pub inexact: Vec<&'static str>,
    /// Where the reference raises instead of returning this report: the
    /// Python exception type and text. Only a truthy non-iterable
    /// `derivedFrom` (`1`, `1.5`, `true`) in an FHGFF3 header does this (the
    /// reference's `_link_form` or `cross_check` iterates it); the engine's
    /// report is kept, deliberately, and marked here so a caller can tell.
    pub reference_raises: Option<(String, String)>,
}

/// A genome to compare the genome link with (`header_report`'s `genome`).
#[derive(Clone, Copy, Debug)]
pub struct GenomeInput<'a> {
    /// The genome's label: the path the reference is given. It appears in
    /// `genome_detail` as given.
    pub label: &'a str,
    /// The container to read it as; `None` for a name the reference does
    /// not read ("unsupported file type"). See [`container_for_name`].
    pub container: Option<Container>,
    /// The file's bytes, possibly gzip/BGZF compressed.
    pub bytes: &'a [u8],
}

/// One genome for [`Engine::genome_reference_result_sources`], from a
/// buffer or a file (ABI 0.6); otherwise as [`GenomeInput`].
#[derive(Clone, Copy, Debug)]
pub struct GenomeSource<'a> {
    /// The genome's label: the path the reference is given; see
    /// [`GenomeInput::label`]. It need not be the path read.
    pub label: &'a str,
    /// The container to read it as; `None` for a name the reference does
    /// not read ("unsupported file type"), which is then not read at all.
    pub container: Option<Container>,
    /// Where its bytes come from. A path is read in chunks.
    pub source: InputSource<'a>,
}

impl<'a> From<GenomeInput<'a>> for GenomeSource<'a> {
    fn from(input: GenomeInput<'a>) -> GenomeSource<'a> {
        GenomeSource {
            label: input.label,
            container: input.container,
            source: InputSource::Bytes(input.bytes),
        }
    }
}

/// Where the reference raises instead of returning a report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HeaderReportError {
    /// The reference's `header_report` raises this Python exception.
    Raised {
        /// The exception's type name: `ValueError`, `AttributeError`, or
        /// `YAMLError` for any PyYAML error class.
        python_type: String,
        /// `str(exception)`, exactly when `message_exact`.
        message: String,
        /// False for PyYAML errors, whose text here is the engine reader's.
        message_exact: bool,
    },
    /// An engine limit was reached; the reference has none.
    Limit(Box<Diagnostic>),
    /// The call failed (invalid argument, internal error).
    Engine(EngineError),
}

impl From<EngineError> for HeaderReportError {
    fn from(e: EngineError) -> Self {
        HeaderReportError::Engine(e)
    }
}

/// Why [`Engine::try_gff3_header_report`] gives no report. For the Wasm
/// module, as that call: not part of the stable API.
#[doc(hidden)]
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum HeaderReportTryError {
    /// As [`Engine::gff3_header_report`] fails.
    Report(HeaderReportError),
    /// Memory ran out: a condition of the host, not of the input.
    OutOfMemory(String),
}

impl From<HeaderReportError> for HeaderReportTryError {
    fn from(e: HeaderReportError) -> Self {
        HeaderReportTryError::Report(e)
    }
}

impl From<EngineError> for HeaderReportTryError {
    fn from(e: EngineError) -> Self {
        HeaderReportTryError::Report(e.into())
    }
}

impl std::fmt::Display for HeaderReportTryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            HeaderReportTryError::Report(HeaderReportError::Engine(e)) => e.fmt(f),
            HeaderReportTryError::Report(HeaderReportError::Limit(d)) => f.write_str(&d.message),
            HeaderReportTryError::Report(HeaderReportError::Raised {
                python_type,
                message,
                ..
            }) => write!(f, "{python_type}: {message}"),
            HeaderReportTryError::OutOfMemory(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for HeaderReportTryError {}

/// The memory of a header report: bounded, each step's room is reserved
/// before it (in Wasm only, where memory only grows).
#[derive(Clone, Copy)]
struct Memory {
    bounded: bool,
}

impl Memory {
    /// Whether rooms are reserved at all.
    fn reserves(self) -> bool {
        self.bounded && crate::combine::room::RESERVED
    }

    /// Reserve and release the room for a step.
    fn room(self, what: &str, bytes: impl FnOnce() -> usize) -> Result<(), HeaderReportTryError> {
        if !self.reserves() {
            return Ok(());
        }
        let bytes = bytes();
        if crate::strip::reserve_and_release(bytes) {
            return Ok(());
        }
        Err(self.exhausted(what, bytes))
    }

    fn exhausted(self, what: &str, bytes: usize) -> HeaderReportTryError {
        HeaderReportTryError::OutOfMemory(format!(
            "memory ran out reserving room to {what} ({bytes} bytes) in the header report; use a \
             host with more memory"
        ))
    }

    /// [`Engine::scan_sequence`].
    fn scan(
        self,
        engine: &Engine,
        container: Container,
        input: &[u8],
    ) -> Result<Result<Box<crate::checksum::Scan>, Diagnostic>, HeaderReportTryError> {
        if !self.bounded {
            return Ok(engine.scan_sequence(container, input)?);
        }
        engine
            .try_scan_sequence(container, input)
            .map_err(|e| match e {
                VerifyError::Engine(e) => e.into(),
                VerifyError::OutOfMemory(m) => HeaderReportTryError::OutOfMemory(m),
            })
    }

    /// Room for a framing failure's messages, which name the file, and for
    /// the gzip decoder that looks for a later fault.
    fn failure_room(self, d: &Diagnostic, label: &str) -> Result<(), HeaderReportTryError> {
        self.room("report a framing failure", || {
            let text = d.message.len().saturating_add(label.len());
            VERIFY_ROOM.saturating_add(text.saturating_mul(PER_QUOTED_BYTE))
        })
    }

    /// Room to read the header block of `scan`.
    fn header_room(
        self,
        engine: &Engine,
        kind: crate::framing::Kind,
        scan: &crate::checksum::Scan,
    ) -> Result<(), HeaderReportTryError> {
        self.room("read the header block", || {
            engine.held_header_room(kind, &scan.header)
        })
    }
}

/// Per byte of a text a Python message quotes: its `repr` (four bytes a byte
/// at most), in a message that grows, beside its copy in the report.
const PER_QUOTED_BYTE: usize = 16;

/// The container the reference reads a genome path as: the suffix of the
/// name (after removing one `.gz` or `.bgz`), lower-cased, among the FASTA,
/// GFA and GFF3 suffixes of `bioheaders.cli.FORMATS`. `None` is "unsupported
/// file type".
pub fn container_for_name(name: &str) -> Option<Container> {
    // pathlib's last component: empty and `.` segments are dropped.
    let base = name
        .split('/')
        .rfind(|part| !part.is_empty() && *part != ".")
        .unwrap_or("");
    fn suffix(base: &str) -> &str {
        match base.rfind('.') {
            Some(i) if i > 0 && i < base.len() - 1 => &base[i..],
            _ => "",
        }
    }
    let mut base = base;
    // Compared in place, as `.lower()` compares (no other character
    // lower-cases to a letter of these): the Wasm export reserves no room.
    let is = |name: &str, known: &[&str]| known.iter().any(|k| name.eq_ignore_ascii_case(k));
    let first = suffix(base);
    if is(first, &[".gz", ".bgz"]) {
        base = &base[..base.len() - first.len()];
    }
    let last = suffix(base);
    if is(
        last,
        &[
            ".fa", ".fasta", ".fas", ".fna", ".faa", ".ffn", ".frn", ".fsa", ".mpfa",
        ],
    ) {
        Some(Container::Fasta)
    } else if is(last, &[".gfa"]) {
        Some(Container::Gfa)
    } else if is(last, &[".gff3", ".gff"]) {
        Some(Container::Gff3)
    } else {
        None
    }
}

fn is_limit(d: &Diagnostic) -> bool {
    d.code.starts_with("LIMIT.")
}

/// Whether gzip/BGZF `input` has a decoding fault anywhere; a call failure
/// when the decoder's memory cannot be had (Tools#310).
fn gzip_fault(input: &[u8]) -> Result<bool, EngineError> {
    if !input.starts_with(&crate::gzip::MAGIC) {
        return Ok(false);
    }
    let mut decoder = crate::gzip::Decoder::try_new().map_err(EngineError::DecoderMemory)?;
    let mut sink = |_: &[u8]| -> Result<(), ()> { Ok(()) };
    Ok(decoder.push(input, &mut sink).is_err() || decoder.finish().is_err())
}

/// Whether the gzip/BGZF input in `source` has a decoding fault anywhere,
/// read to its end (or to the fault). Input that is not gzip has none.
pub(crate) fn source_gzip_fault(
    source: crate::engine::OpenSource<'_>,
) -> Result<bool, EngineError> {
    let mut head: Vec<u8> = Vec::new();
    let mut decoder: Option<crate::gzip::Decoder> = None;
    let mut fault = false;
    let mut sink = |_: &[u8]| -> Result<(), ()> { Ok(()) };
    crate::engine::for_each_chunk(source, |chunk| {
        let chunk = if decoder.is_none() {
            head.extend_from_slice(chunk);
            if head.len() < 2 {
                return Ok(true);
            }
            if !head.starts_with(&crate::gzip::MAGIC) {
                return Ok(false);
            }
            // Fallible (Tools#310): a parent-link check reports running out
            // of memory here as `OutOfMemory`.
            decoder = Some(crate::gzip::Decoder::try_new().map_err(EngineError::DecoderMemory)?);
            std::mem::take(&mut head)
        } else {
            chunk.to_vec()
        };
        let pushed = decoder.as_mut().map(|d| d.push(&chunk, &mut sink));
        fault = matches!(pushed, Some(Err(_)));
        Ok(!fault)
    })?;
    if let (Some(d), false) = (decoder.as_mut(), fault) {
        fault = d.finish().is_err();
    }
    Ok(fault)
}

/// Whether a parent's framing failure `d` needs [`source_gzip_fault`] to
/// know if its text is exact: a failure that is neither a gzip one nor a
/// limit, in input that may be gzip (research R4: the reference can report
/// a later gzip fault first).
pub(crate) fn framing_failure_needs_gzip_check(d: &Diagnostic) -> bool {
    !is_limit(d) && !d.message.starts_with("Invalid gzip input")
}

/// `" ".join(str(error).split())`.
fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `str(UnicodeDecodeError)` of CPython's strict UTF-8 decoder for the first
/// invalid sequence in `bytes`.
pub(crate) fn utf8_error_message(bytes: &[u8], error: std::str::Utf8Error) -> String {
    let start = error.valid_up_to();
    let first = bytes[start];
    let (end, reason) = match error.error_len() {
        None => (bytes.len(), "unexpected end of data"),
        Some(_) => {
            // CPython reports an invalid start byte alone, and an invalid
            // continuation with the bytes up to (not including) the bad one.
            let width = match first {
                0xC2..=0xDF => 2,
                0xE0..=0xEF => 3,
                0xF0..=0xF4 => 4,
                _ => 0,
            };
            if width == 0 {
                (start + 1, "invalid start byte")
            } else {
                let mut i = start + 1;
                let ok = |i: usize, b: u8| -> bool {
                    let (lo, hi) = match (first, i - start) {
                        (0xE0, 1) => (0xA0, 0xBF),
                        (0xED, 1) => (0x80, 0x9F),
                        (0xF0, 1) => (0x90, 0xBF),
                        (0xF4, 1) => (0x80, 0x8F),
                        _ => (0x80, 0xBF),
                    };
                    (lo..=hi).contains(&b)
                };
                while i < start + width && i < bytes.len() && ok(i, bytes[i]) {
                    i += 1;
                }
                (i, "invalid continuation byte")
            }
        }
    };
    if end - start == 1 {
        format!("'utf-8' codec can't decode byte 0x{first:02x} in position {start}: {reason}")
    } else {
        format!(
            "'utf-8' codec can't decode bytes in position {start}-{}: {reason}",
            end - 1
        )
    }
}

/// `header_text(line, prefix)`: the YAML text of one header line.
pub(crate) fn header_text(line: &[u8], prefix: &[u8]) -> Result<String, String> {
    let mut body = &line[prefix.len()..];
    while let Some((last, rest)) = body.split_last() {
        if *last == b'\n' || *last == b'\r' {
            body = rest;
        } else {
            break;
        }
    }
    let text = std::str::from_utf8(body).map_err(|e| utf8_error_message(body, e))?;
    if text.contains(['\u{85}', '\u{2028}', '\u{2029}']) {
        return Err("FHR header lines must not contain U+0085, U+2028, or U+2029".into());
    }
    Ok(text.to_owned())
}

/// Why a header could not be read (`_input_header_lines`).
enum ReadFailure {
    /// `ValueError` and its kind (`UnicodeDecodeError`, `ValueError`): its
    /// text, exactly the reference's when `exact`.
    Value { message: String, exact: bool },
    /// A PyYAML error: `str(error)` when `exact`, else the engine reader's
    /// text.
    Yaml {
        message: String,
        exact: bool,
        python_type: &'static str,
    },
    /// An engine limit.
    Limit(Box<Diagnostic>),
}

/// The PyYAML exception class the reference raises for an engine YAML
/// failure, where the engine's failure identifies it; `YAMLError` (the base
/// class) where it does not. Many stay generic: scanner errors (tabs,
/// unclosed quotes, `a: b: c`) and the parser, composer and constructor
/// errors the engine words differently. The class is reported only for a
/// genome header (`HeaderReportError::Raised`); a target-header YAML error
/// is the report's `yaml` check.
pub(crate) fn pyyaml_class(code: Code, message: &str) -> &'static str {
    match code {
        Code::R8DuplicateKey | Code::R8MergeKey => "ConstructorError",
        Code::R8AnchorAlias | Code::R12Tag | Code::R12NonPortable => "ComposerError",
        Code::R12Directive => "ParserError",
        // The reader's own constants, so a wording change cannot silently
        // unclassify them.
        Code::YamlSyntax
            if message == yaml::DOCUMENT_END_MESSAGE || message == yaml::EMPTY_KEY_MESSAGE =>
        {
            "ParserError"
        }
        _ => "YAMLError",
    }
}

/// `fhr()._input_header_lines(lines, prefix)`: the metadata record.
fn read_header(
    engine: &Engine,
    lines: &[(Vec<u8>, u64)],
    prefix: &[u8],
) -> Result<Value, ReadFailure> {
    let mut texts = Vec::with_capacity(lines.len());
    for (line, _) in lines {
        texts.push(
            header_text(line, prefix).map_err(|message| ReadFailure::Value {
                message,
                exact: true,
            })?,
        );
    }
    let text = texts.join("\n");
    // PyYAML's reader refuses these before scanning, with this exact text.
    if let Some((position, c)) = yaml::pyyaml_unprintable(&text) {
        return Err(ReadFailure::Yaml {
            message: format!(
                "unacceptable character #x{:04x}: special characters are not allowed\n  in \"<unicode string>\", position {position}",
                u32::from(c)
            ),
            exact: true,
            python_type: "ReaderError",
        });
    }
    let loaded = match yaml::load(&text, engine.yaml_limits()) {
        Ok(loaded) => loaded,
        Err(e) => {
            let diagnostic = Diagnostic::new(e.code, e.message.clone());
            if is_limit(&diagnostic) {
                // Includes the depth limit: the reference reads until Python's
                // recursion limit, then says "metadata is nested too deeply".
                return Err(ReadFailure::Limit(Box::new(diagnostic)));
            }
            if e.code == Code::InputNotObject {
                // The reference constructs every integer before it checks
                // keys, so an over-limit decimal integer would be its error.
                return Err(ReadFailure::Value {
                    exact: !may_hold_long_integer(&text),
                    message: e.message,
                });
            }
            return Err(ReadFailure::Yaml {
                python_type: pyyaml_class(e.code, &e.message),
                message: e.message,
                exact: false,
            });
        }
    };
    // PyYAML's `int()` of a decimal literal over Python's limit on integer
    // string conversion raises while the document is constructed.
    if let Some((message, exact)) = loaded.value.as_ref().and_then(int_literal_limit) {
        return Err(ReadFailure::Value { message, exact });
    }
    let Some(record @ Value::Object(_)) = loaded.value else {
        return Err(ReadFailure::Value {
            message: "FHR metadata must be an object with string keys".into(),
            exact: true,
        });
    };
    if let Some((path, _)) = loaded.non_finite {
        let kind = engine.record_header_type(&record);
        return Err(ReadFailure::Value {
            message: format!("{kind}: {path} is not a finite number (FORMAT.md R13)"),
            exact: true,
        });
    }
    // `json.dumps` then prints every integer: one over the limit (a long
    // `0x` literal) raises.
    if let Some(message) = int_value_limit(&record) {
        return Err(ReadFailure::Value {
            message,
            exact: true,
        });
    }
    Ok(record)
}

/// The reference's error for a decimal integer literal Python's `int()`
/// cannot read (PyYAML raises it while constructing the document), and
/// whether that text is exact: with literals of several lengths,
/// construction order decides which one it names.
fn int_literal_limit(value: &Value) -> Option<(String, bool)> {
    let mut digits = Vec::new();
    long_integer_literals(value, &mut digits);
    let first = *digits.first()?;
    Some((
        format!(
            "Exceeds the limit ({PY_INT_MAX_STR_DIGITS} digits) for integer string conversion: \
             value has {first} digits; use sys.set_int_max_str_digits() to increase the limit"
        ),
        digits.iter().all(|&d| d == first),
    ))
}

/// The reference's error for an integer `json.dumps` cannot print (a long
/// `0x` literal), raised after the R13 check.
fn int_value_limit(value: &Value) -> Option<String> {
    has_long_integer_value(value).then(|| {
        format!(
            "Exceeds the limit ({PY_INT_MAX_STR_DIGITS} digits) for integer string conversion; use \
             sys.set_int_max_str_digits() to increase the limit"
        )
    })
}

/// The digit counts of the decimal integer literals Python's `int()` cannot
/// read (over [`PY_INT_MAX_STR_DIGITS`] digits), in document order.
fn long_integer_literals(value: &Value, out: &mut Vec<usize>) {
    match value {
        Value::Number(n) => out.extend(n.py_int_literal_over_limit()),
        Value::Array(items) => items.iter().for_each(|v| long_integer_literals(v, out)),
        Value::Object(items) => items
            .iter()
            .for_each(|(_, v)| long_integer_literals(v, out)),
        _ => {}
    }
}

/// Whether an integer has more digits than Python's `str()` prints.
fn has_long_integer_value(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.py_int_over_limit(),
        Value::Array(items) => items.iter().any(has_long_integer_value),
        Value::Object(items) => items.iter().any(|(_, v)| has_long_integer_value(v)),
        _ => false,
    }
}

/// Whether `text` has a run of more than [`PY_INT_MAX_STR_DIGITS`] ASCII
/// digits, which an integer the reference cannot read would need.
fn may_hold_long_integer(text: &str) -> bool {
    let mut run = 0usize;
    for b in text.bytes() {
        if b.is_ascii_digit() {
            run += 1;
            if run > PY_INT_MAX_STR_DIGITS {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

/// `SequenceScan.checksum()`: the recomputed checksum or the reference's
/// `ValueError` text.
pub(crate) fn scan_checksum(
    engine: &Engine,
    scan: &crate::checksum::Scan,
    prefix: &[u8],
    record: &Value,
) -> Result<String, String> {
    if scan.candidate_count() != 1 {
        return Err("Expected exactly one scalar checksum header line".into());
    }
    let (line, _) = scan.checksum_line().expect("one candidate");
    let stated = header_text(line, prefix)
        .ok()
        .and_then(|text| yaml::load(&text, engine.yaml_limits()).ok())
        .and_then(|loaded| loaded.value)
        .and_then(|value| match value {
            Value::Object(items) if items.len() == 1 && items[0].0 == "checksum" => {
                match &items[0].1 {
                    Value::String(s) if !s.is_empty() => Some(s.clone()),
                    _ => None,
                }
            }
            _ => None,
        });
    let consistent = stated
        .as_deref()
        .is_some_and(|s| record.get("checksum").and_then(Value::as_str) == Some(s));
    if !consistent {
        return Err(
            "The checksum header line must contain the complete checksum value as a single-line scalar".into(),
        );
    }
    if !crate::checksum::checksum_line_is_strict(&line[prefix.len()..]) {
        return Err(
            "The checksum header line must hold only the checksum value: 44 canonical base64 characters, optionally \
             quoted, with no comment, tag, tab or other text (FAIR-bioHeaders-Specification docs/FORMAT.md R4 and R5)"
                .into(),
        );
    }
    Ok(scan.computed().map(|(c, _)| c).unwrap_or_default())
}

/// Python `str()` of a metadata value.
pub(crate) fn py_str(value: Option<&Value>) -> String {
    match value {
        None => "None".into(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => schema::py_value_repr(v),
    }
}

/// A metadata number as Python holds it after decoding: an `int` (YAML
/// integers, and booleans as 0/1) or a binary64 `float` (YAML decimals,
/// rounded as PyYAML's `float()` rounds them). The engine's value model
/// keeps exact decimals; equality here must follow the decoded types.
enum PyNumber {
    Int(num_bigint::BigInt),
    Float(f64),
}

fn py_number(value: &Value) -> Option<PyNumber> {
    match value {
        Value::Bool(b) => Some(PyNumber::Int(num_bigint::BigInt::from(u8::from(*b)))),
        Value::Number(n) if n.kind() == crate::value::NumberKind::Int => {
            n.to_bigint().map(PyNumber::Int)
        }
        Value::Number(n) => Some(PyNumber::Float(crate::schema::py_float(n))),
        _ => None,
    }
}

/// Python's numeric `==`: `int` with `int` exactly, `float` with `float`
/// as binary64 (`nan` unequal, `-0.0 == 0.0`), and `int` with `float`
/// exactly (the float must be integral and equal the integer's value, with
/// no rounding of the integer).
fn py_number_eq(a: &PyNumber, b: &PyNumber) -> bool {
    match (a, b) {
        (PyNumber::Int(x), PyNumber::Int(y)) => x == y,
        (PyNumber::Float(x), PyNumber::Float(y)) => x == y,
        (PyNumber::Int(i), PyNumber::Float(f)) | (PyNumber::Float(f), PyNumber::Int(i)) => {
            f.is_finite()
                && f.fract() == 0.0
                && num_traits::FromPrimitive::from_f64(*f)
                    .is_some_and(|g: num_bigint::BigInt| &g == i)
        }
    }
}

/// Python `==` between metadata values (`1 == 1.0`, `True == 1`), with
/// numbers compared as Python compares the decoded `int`/`float` values.
fn py_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| py_eq(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            x.len() == y.len()
                && x.iter().all(|(k, v)| {
                    y.iter()
                        .find(|(k2, _)| k2 == k)
                        .is_some_and(|(_, w)| py_eq(v, w))
                })
        }
        _ => match (py_number(a), py_number(b)) {
            (Some(x), Some(y)) => py_number_eq(&x, &y),
            _ => false,
        },
    }
}

/// Python truthiness of a metadata value.
fn py_truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.to_f64() != 0.0,
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// `_parent(genome)`: (computed checksum, header type, reason, metadata).
struct Parent {
    computed: Option<String>,
    header_type: Option<String>,
    reason: Option<String>,
    metadata: Option<Value>,
}

fn raised(python_type: &str, message: impl Into<String>, exact: bool) -> HeaderReportError {
    HeaderReportError::Raised {
        python_type: python_type.into(),
        message: message.into(),
        message_exact: exact,
    }
}

/// The reference's text for a decoding or framing failure of the file at
/// `label` (`_GzipStream`: zlib's messages, with the path), and whether it is
/// exactly the reference's.
fn framing_message(message: &str, label: &str) -> (String, bool) {
    let Some(reason) = message.strip_prefix("Invalid gzip input: ") else {
        return (message.to_owned(), true);
    };
    let zlib = |text: &str| format!("Error -3 while decompressing data: {text}");
    let (reason, exact) = match reason {
        "truncated gzip member" | "non-gzip data after final member" => (reason.to_owned(), true),
        "header crc mismatch" | "unknown compression method" | "unknown header flags set" => {
            (zlib(reason), true)
        }
        "incorrect header check (not a gzip member)" => (zlib("incorrect header check"), true),
        "CRC-32 mismatch" => (zlib("incorrect data check"), true),
        "length (ISIZE) mismatch" => (zlib("incorrect length check"), true),
        other => (other.to_owned(), false),
    };
    (format!("Invalid gzip input {label}: {reason}"), exact)
}

/// How the reference reads one parent file: Tools-Python `cli._parent(path)`,
/// which `verify-links` (and the `genomeReference` check, spec 007 D-08)
/// compares, as [`crate::ParentRow::reference`] reports it.
#[derive(Clone, Debug)]
pub enum ReferenceParent {
    /// A checksum was computed: the reference's tuple is `(checksum,
    /// header_type, None, metadata)`.
    Read {
        /// The recomputed FHR-family checksum.
        checksum: String,
        /// `FHR`, `FHT`, ... when `schema` parses as a FAIR-bioHeaders schema
        /// URL (or, for `FHR`, ends in `/fhr.json`); otherwise `None`.
        header_type: Option<String>,
        /// The header record, as the reference's `fhr()` holds it.
        metadata: Value,
    },
    /// No checksum: the reference's tuple is `(None, None, reason, None)`.
    Unread {
        /// The reference's reason (`str(ValueError)`, `unsupported file
        /// type`, ...).
        reason: String,
        /// Whether `reason` is exactly the reference's text.
        reason_exact: bool,
    },
    /// The reference raises reading it (a PyYAML error, a framing or gzip
    /// failure).
    Raised {
        /// The exception's type name (`ValueError`, `YAMLError`, ...).
        python_type: String,
        /// `str(exception)`, exactly when `message_exact`.
        message: String,
        /// Whether `message` is exactly the reference's text.
        message_exact: bool,
    },
    /// An engine limit refused it; the reference has none.
    Limit(Box<Diagnostic>),
}

/// `_parent`'s reason for a file whose name is not a sequence type.
const UNSUPPORTED_FILE_TYPE: &str = "unsupported file type";

/// The view of a file the reference does not read as a sequence.
pub(crate) fn unsupported_parent() -> ReferenceParent {
    ReferenceParent::Unread {
        reason: UNSUPPORTED_FILE_TYPE.into(),
        reason_exact: true,
    }
}

/// The reference's view of a parent from the engine's own scan of it, read
/// as a sequence of `kind` (`None` when a decoding failure came before the
/// container was known): the scan, or its decoding, framing or limit
/// failure.
pub(crate) fn reference_parent(
    engine: &Engine,
    label: &str,
    kind: Option<crate::framing::Kind>,
    scan: Result<&crate::checksum::Scan, &Diagnostic>,
    gzip_fault: bool,
) -> ReferenceParent {
    let unread = |reason: String| ReferenceParent::Unread {
        reason,
        reason_exact: true,
    };
    let scan = match scan {
        Ok(scan) => scan,
        Err(d) if is_limit(d) => return ReferenceParent::Limit(Box::new(d.clone())),
        Err(d) => {
            let (message, exact) = framing_message(&d.message, label);
            // As for the target (`gff3_header_report`): with a gzip fault in
            // the input too, the reference can raise that fault instead.
            let exact = exact && !(gzip_fault && framing_failure_needs_gzip_check(d));
            return ReferenceParent::Raised {
                python_type: "ValueError".into(),
                message,
                message_exact: exact,
            };
        }
    };
    let Some(kind) = kind else {
        return unsupported_parent();
    };
    let prefix = kind.prefix();
    if scan.header.is_empty() {
        return unread(format!(
            "No {} FHR metadata header found",
            String::from_utf8_lossy(prefix)
        ));
    }
    let record = match read_header(engine, &scan.header, prefix) {
        Ok(record) => record,
        Err(ReadFailure::Value { message, exact }) => {
            return ReferenceParent::Unread {
                reason: message,
                reason_exact: exact,
            };
        }
        Err(ReadFailure::Yaml {
            message,
            exact,
            python_type,
        }) => {
            return ReferenceParent::Raised {
                python_type: python_type.into(),
                message,
                message_exact: exact,
            };
        }
        Err(ReadFailure::Limit(d)) => return ReferenceParent::Limit(d),
    };
    let checksum = match scan_checksum(engine, scan, prefix, &record) {
        Ok(c) => c,
        Err(message) => return unread(message),
    };
    let schema = record.get("schema");
    let header_type = match schema.and_then(Value::as_str) {
        Some(s) if engine.selector().parse(s).is_some() => Some(engine.record_header_type(&record)),
        Some(s) if s.ends_with("/fhr.json") => Some("FHR".to_owned()),
        _ => None,
    };
    ReferenceParent::Read {
        checksum,
        header_type,
        metadata: record,
    }
}

fn read_parent(engine: &Engine, genome: &GenomeSource<'_>) -> Result<Parent, HeaderReportError> {
    let view = match genome.container.filter(|c| c.kind().is_some()) {
        None => unsupported_parent(),
        // Opened in order, as the reference opens them: a genome that raises
        // comes before a later one that cannot be opened.
        Some(container) => {
            match engine.scan_sequence_source(container, open_source(genome.source)?.0)? {
                Ok(scan) => {
                    reference_parent(engine, genome.label, container.kind(), Ok(&scan), false)
                }
                Err(d) => {
                    let fault = framing_failure_needs_gzip_check(&d)
                        && source_gzip_fault(open_source(genome.source)?.0)?;
                    reference_parent(engine, genome.label, container.kind(), Err(&d), fault)
                }
            }
        }
    };
    parent_of(view)
}

/// [`read_parent`] of bytes, in bounded memory.
fn read_parent_bounded(
    engine: &Engine,
    genome: &GenomeInput<'_>,
    memory: Memory,
) -> Result<Parent, HeaderReportTryError> {
    let kind = genome.container.and_then(|c| Some((c, c.kind()?)));
    let Some((container, kind)) = kind else {
        return Ok(parent_of(unsupported_parent())?);
    };
    let view = match memory.scan(engine, container, genome.bytes)? {
        Ok(scan) => {
            memory.header_room(engine, kind, &scan)?;
            reference_parent(engine, genome.label, Some(kind), Ok(&scan), false)
        }
        Err(d) => {
            memory.failure_room(&d, genome.label)?;
            let fault = framing_failure_needs_gzip_check(&d) && gzip_fault(genome.bytes)?;
            reference_parent(engine, genome.label, Some(kind), Err(&d), fault)
        }
    };
    Ok(parent_of(view)?)
}

/// The reference's `_parent` tuple of a view, or what it raises. An unread
/// reason that is not exactly the reference's raises inexactly, so a caller
/// that must behave as the reference falls back.
fn parent_of(view: ReferenceParent) -> Result<Parent, HeaderReportError> {
    match view {
        ReferenceParent::Read {
            checksum,
            header_type,
            metadata,
        } => Ok(Parent {
            computed: Some(checksum),
            header_type,
            reason: None,
            metadata: Some(metadata),
        }),
        ReferenceParent::Unread {
            reason,
            reason_exact: true,
        } => Ok(Parent {
            computed: None,
            header_type: None,
            reason: Some(reason),
            metadata: None,
        }),
        ReferenceParent::Unread { reason, .. } => Err(raised("ValueError", reason, false)),
        ReferenceParent::Raised {
            python_type,
            message,
            message_exact,
        } => Err(raised(&python_type, message, message_exact)),
        ReferenceParent::Limit(d) => Err(HeaderReportError::Limit(d)),
    }
}

/// `_genome_match(metadata, genome)` (spec 007 D-03, D-08).
fn genome_match(
    engine: &Engine,
    metadata: &Value,
    genome: &GenomeInput<'_>,
    memory: Memory,
) -> Result<(GenomeMatch, String), HeaderReportTryError> {
    let parent = if memory.bounded {
        read_parent_bounded(engine, genome, memory)?
    } else {
        read_parent(engine, &GenomeSource::from(*genome))?
    };
    memory.room("compare the genome", || {
        // The detail quotes the label, and a reason, checksum or SeqCol ID
        // of one record.
        let (_, text) = parent
            .metadata
            .as_ref()
            .map_or((0, 0), crate::combine::record_size);
        let text = text
            .saturating_add(genome.label.len())
            .saturating_add(parent.reason.as_ref().map_or(0, String::len));
        VERIFY_ROOM.saturating_add(text.saturating_mul(4))
    })?;
    let label = genome.label;
    let annotates: Vec<&Value> = match metadata.get("derivedFrom") {
        Some(Value::Array(items)) => items
            .iter()
            .filter(|item| {
                matches!(item, Value::Object(_))
                    && matches!(item.get("relationship"), Some(Value::String(r)) if r == "annotates")
            })
            .collect(),
        _ => Vec::new(),
    };
    if !annotates.is_empty() {
        let Some(computed) = parent.computed.as_deref() else {
            return Ok((
                GenomeMatch::NotChecked,
                format!("{label}: {}", parent.reason.unwrap_or_default()),
            ));
        };
        let recorded = annotates
            .iter()
            .find_map(|item| item.get("checksum").filter(|c| !matches!(c, Value::Null)));
        let Some(recorded) = recorded else {
            return Ok((
                GenomeMatch::NotChecked,
                format!("{label}: no derivedFrom checksum recorded"),
            ));
        };
        if matches!(recorded, Value::String(s) if s == computed) {
            return Ok((
                GenomeMatch::Matched,
                format!("{label} has the recorded FHR checksum"),
            ));
        }
        return Ok((
            GenomeMatch::NotMatched,
            format!("{label} has checksum {computed}"),
        ));
    }
    let Some(reference @ Value::Object(_)) = metadata.get("genomeReference") else {
        return Ok((
            GenomeMatch::NotChecked,
            format!("{label}: no genome reference recorded"),
        ));
    };
    // genome_reference_result(reference, [parent])
    let result = genome_reference(reference, &[(label, &parent)])?;
    Ok((result.status, result.detail))
}

/// The `genomeReference` (spec 007 D-08) verdict of
/// [`Engine::genome_reference_result`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GenomeReferenceResult {
    /// `matched`, `not matched` or `not checked`.
    pub status: GenomeMatch,
    /// The reference's detail text: the matching labels, the labels and
    /// recorded SeqCol IDs that differ, or why nothing was compared.
    pub detail: String,
    /// The indices of the matching parents, in call order (the reference's
    /// matched paths, which `verify-links` counts as used parents).
    pub matched: Vec<usize>,
}

/// Python's `type(value).__name__` for a metadata value.
fn py_type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Bool(_) => "bool",
        Value::Number(n) if n.kind() == crate::value::NumberKind::Int => "int",
        Value::Number(_) => "float",
        Value::Object(_) => "dict",
    }
}

/// `value.get(key)` as Python evaluates it on a metadata value: a `dict`
/// lookup, or `AttributeError` for any other type.
fn py_get<'v>(value: &'v Value, key: &str) -> Result<Option<&'v Value>, HeaderReportError> {
    match value {
        Value::Object(items) => Ok(items.iter().find(|(k, _)| k == key).map(|(_, v)| v)),
        other => Err(raised(
            "AttributeError",
            format!("'{}' object has no attribute 'get'", py_type_name(other)),
            true,
        )),
    }
}

/// `cli.genome_reference_result(reference, parents)` (Tools-Python): compare
/// a `genomeReference` with supplied FHR genomes' recorded `seqcol_id` and
/// accession. No SeqCol digest is computed (spec 007 D-08).
fn genome_reference(
    reference: &Value,
    parents: &[(&str, &Parent)],
) -> Result<GenomeReferenceResult, HeaderReportError> {
    let not_checked = |detail: String| GenomeReferenceResult {
        status: GenomeMatch::NotChecked,
        detail,
        matched: Vec::new(),
    };
    // genomes = [p for p in parents if p[1] is not None and p[2] == "FHR"]
    let genomes: Vec<(usize, &str, &Value)> = parents
        .iter()
        .enumerate()
        .filter(|(_, (_, p))| p.computed.is_some() && p.header_type.as_deref() == Some("FHR"))
        .map(|(i, (label, p))| {
            let metadata = p.metadata.as_ref().expect("a computed parent has metadata");
            (i, *label, metadata)
        })
        .collect();
    if genomes.is_empty() {
        return Ok(not_checked("no FHR genome supplied".into()));
    }
    // recorded = [p for p in genomes if isinstance(p[4].get("seqcol_id"), str)]
    let recorded: Vec<(usize, &str, &Value, &str)> = genomes
        .iter()
        .filter_map(|&(i, label, metadata)| match metadata.get("seqcol_id") {
            Some(Value::String(seqcol)) => Some((i, label, metadata, seqcol.as_str())),
            _ => None,
        })
        .collect();
    if recorded.is_empty() {
        let names: Vec<&str> = genomes.iter().map(|&(_, label, _)| label).collect();
        return Ok(not_checked(format!(
            "{}: no seqcol_id recorded",
            names.join(", ")
        )));
    }
    let mut matched = Vec::new();
    for &(index, _, metadata, seqcol) in &recorded {
        // accession = (metadata.get("accessionID") or {}).get("name")
        let accession = match metadata.get("accessionID") {
            Some(v) if py_truthy(v) => py_get(v, "name")?,
            _ => None,
        };
        // metadata["seqcol_id"] == reference.get("seqcol_id") and (
        //     accession is None or accession == reference.get("accession"))
        let same_seqcol = py_get(reference, "seqcol_id")?
            .is_some_and(|v| py_eq(&Value::String(seqcol.to_owned()), v));
        let same = same_seqcol
            && match accession {
                None | Some(Value::Null) => true,
                Some(a) => py_eq(a, py_get(reference, "accession")?.unwrap_or(&Value::Null)),
            };
        if same {
            matched.push(index);
        }
    }
    if !matched.is_empty() {
        let labels: Vec<&str> = matched.iter().map(|&i| parents[i].0).collect();
        return Ok(GenomeReferenceResult {
            status: GenomeMatch::Matched,
            detail: labels.join(", "),
            matched,
        });
    }
    let details: Vec<String> = recorded
        .iter()
        .map(|&(_, label, _, seqcol)| format!("{label} records seqcol_id {seqcol}"))
        .collect();
    Ok(GenomeReferenceResult {
        status: GenomeMatch::NotMatched,
        detail: details.join("; "),
        matched: Vec::new(),
    })
}

/// Whether the reference raises `TypeError` for this record: a truthy
/// non-iterable `derivedFrom` (a non-zero number or `true`) in an FHGFF3
/// header, once `_link_form` (a passing genome link) or `cross_check` (no
/// `genomeReference.accession`) iterates `metadata.get("derivedFrom") or []`.
fn reference_type_error(
    record: &Value,
    header_type: &str,
    link_passes: bool,
) -> Option<(String, String)> {
    if header_type != "FHGFF3" {
        return None;
    }
    let type_name = match record.get("derivedFrom")? {
        Value::Bool(true) => "bool",
        Value::Number(n) if n.kind() == crate::value::NumberKind::Int => {
            if n.to_bigint()
                .is_some_and(|b| b == num_bigint::BigInt::from(0))
            {
                return None;
            }
            "int"
        }
        Value::Number(n) => {
            if crate::schema::py_float(n) == 0.0 {
                return None;
            }
            "float"
        }
        _ => return None,
    };
    let accession_missing = match record.get("genomeReference") {
        Some(Value::Object(_)) => matches!(
            record
                .get("genomeReference")
                .and_then(|r| r.get("accession")),
            None | Some(Value::Null)
        ),
        _ => true,
    };
    (link_passes || accession_missing).then(|| {
        (
            "TypeError".to_owned(),
            format!("'{type_name}' object is not iterable"),
        )
    })
}

/// `_link_form(metadata)`.
fn link_form(metadata: &Value) -> &'static str {
    let checksum = matches!(metadata.get("derivedFrom"), Some(Value::Array(items)) if items.iter().any(|item| {
        matches!(item, Value::Object(_))
            && matches!(item.get("relationship"), Some(Value::String(r)) if r == "annotates")
            && matches!(item.get("headerType"), Some(Value::String(h)) if h == "FHR")
    }));
    let reference = matches!(metadata.get("genomeReference"), Some(Value::Object(_)));
    match (checksum, reference) {
        (true, true) => "both",
        (true, false) => "checksum",
        (false, true) => "reference",
        // Python formats None; a passing genome link always has a form.
        (false, false) => "None",
    }
}

impl Engine {
    /// The `genomeReference` check of `verify-links` (spec 007 D-08,
    /// Tools#214 W6 slice B, inventory row 16): Tools-Python
    /// `cli.genome_reference_result(reference, parents)`, with each parent
    /// read as `cli._parent(path)` reads it (its container from its name, see
    /// [`container_for_name`]; its checksum, header type and metadata).
    ///
    /// `reference` is the target's `genomeReference` value; the reference
    /// calls this only when it is truthy. Each recorded FHR genome's
    /// `seqcol_id` (and `accessionID.name`, when recorded) is compared with
    /// it; no SeqCol digest is computed. Parents are read in order, and the
    /// first one the reference cannot read raises, as the reference does
    /// before comparing anything. A parent over an engine limit gives
    /// [`HeaderReportError::Limit`], where the reference has no limit (as in
    /// [`Engine::gff3_header_report`]).
    ///
    /// This is the comparison only: printing `genomeReference <accession>:
    /// <status> (<detail>)`, counting `matched` as used parents and folding
    /// the status into an exit code are the caller's, and no caller is part
    /// of this API.
    ///
    /// Never panics across FFI: a contained panic is
    /// [`EngineError::Internal`].
    pub fn genome_reference_result(
        &self,
        reference: &Value,
        parents: &[GenomeInput<'_>],
    ) -> Result<GenomeReferenceResult, HeaderReportError> {
        let sources: Vec<GenomeSource<'_>> = parents.iter().copied().map(Into::into).collect();
        self.genome_reference_result_sources(reference, &sources)
    }

    /// [`Engine::genome_reference_result`] with each genome read from a
    /// buffer or a file (ABI 0.6), in chunks, never held whole. The result is
    /// the one the same bytes give as buffers. Genomes are opened in order,
    /// as the reference opens them, and only those whose container is read.
    /// A path that is not a regular file fails the call
    /// (`HeaderReportError::Engine` holding [`EngineError::InvalidArgument`]),
    /// unread, and one that cannot be opened or read fails it with
    /// [`EngineError::Io`], unless a genome before it already raises.
    pub fn genome_reference_result_sources(
        &self,
        reference: &Value,
        parents: &[GenomeSource<'_>],
    ) -> Result<GenomeReferenceResult, HeaderReportError> {
        guard(|| {
            let read: Vec<Parent> = parents
                .iter()
                .map(|parent| read_parent(self, parent))
                .collect::<Result<_, _>>()?;
            let labelled: Vec<(&str, &Parent)> = parents
                .iter()
                .zip(&read)
                .map(|(input, parent)| (input.label, parent))
                .collect();
            genome_reference(reference, &labelled)
        })
    }

    /// The FHGFF3 header report of the GFF3 bytes `target` (gzip/BGZF
    /// decoded), as Tools-Python `bioheaders.gff3.header_report(path,
    /// genome)` returns it for a file at `target_label` (the label appears in
    /// a gzip failure, as the path does in the reference).
    ///
    /// `genome` is read only when the genome link passes, as in the
    /// reference. Never panics across FFI: a contained panic is
    /// [`EngineError::Internal`].
    pub fn gff3_header_report(
        &self,
        target_label: &str,
        target: &[u8],
        genome: Option<GenomeInput<'_>>,
    ) -> Result<HeaderReport, HeaderReportError> {
        let memory = Memory { bounded: false };
        guard(|| self.gff3_header_report_inner(target_label, target, genome, memory)).map_err(|e| {
            match e {
                HeaderReportTryError::Report(e) => e,
                HeaderReportTryError::OutOfMemory(message) => {
                    EngineError::Internal { message }.into()
                }
            }
        })
    }

    /// [`Engine::gff3_header_report`] in bounded memory: what the read keeps
    /// grows fallibly, and in Wasm each step reserves its room first, so
    /// memory that runs out is [`HeaderReportTryError::OutOfMemory`]. The
    /// report is the same whenever memory suffices. For the Wasm module: not
    /// part of the stable API.
    #[doc(hidden)]
    pub fn try_gff3_header_report(
        &self,
        target_label: &str,
        target: &[u8],
        genome: Option<GenomeInput<'_>>,
    ) -> Result<HeaderReport, HeaderReportTryError> {
        let memory = Memory { bounded: true };
        // While armed, the tables of the YAML reader that grow with a text,
        // past its nodes, grow fallibly (T090), and each check of a record
        // reserves its room; one that does not fit is the call's failure,
        // whatever the report built without it says.
        let schema = crate::combine::room::SchemaRoom::arm();
        let report = guard(|| self.gff3_header_report_inner(target_label, target, genome, memory));
        match schema.fault() {
            Some(bytes) => Err(memory.exhausted("read a record", bytes)),
            None => report,
        }
    }

    fn gff3_header_report_inner(
        &self,
        target_label: &str,
        target: &[u8],
        genome: Option<GenomeInput<'_>>,
        memory: Memory,
    ) -> Result<HeaderReport, HeaderReportTryError> {
        let no_header = "no header";
        let mut report = HeaderReport {
            present: false,
            header_type: None,
            placement: Check::skipped(no_header),
            yaml: Check::skipped(no_header),
            checksum: Check::skipped(no_header),
            schema: Check::skipped(no_header),
            genome_link: Check::skipped(no_header),
            genome_match: None,
            genome_detail: String::new(),
            warnings: Vec::new(),
            inexact: Vec::new(),
            reference_raises: None,
        };
        let scan = match memory.scan(self, Container::Gff3, target)? {
            Ok(scan) => scan,
            Err(d) if is_limit(&d) => return Err(HeaderReportError::Limit(Box::new(d)).into()),
            Err(d) => {
                memory.failure_room(&d, target_label)?;
                report.present = true;
                let (message, mut exact) = framing_message(&d.message, target_label);
                if exact && !d.message.starts_with("Invalid gzip input") && gzip_fault(target)? {
                    // The reference decompresses 64 KiB of compressed input
                    // per call and loses that call's output on a gzip error,
                    // so a later gzip fault can be reported before this
                    // framing failure. The outcome is the same.
                    exact = false;
                }
                if !exact {
                    report.inexact.push("placement");
                }
                report.placement = Check::fail(message);
                let reason = "the header block is not well placed";
                report.yaml = Check::skipped(reason);
                report.checksum = Check::skipped(reason);
                report.schema = Check::skipped(reason);
                report.genome_link = Check::skipped(reason);
                return Ok(report);
            }
        };
        if scan.header.is_empty() {
            return Ok(report);
        }
        report.present = true;
        report.placement = Check::pass("");
        let prefix = crate::framing::Kind::Gff3.prefix();
        memory.header_room(self, crate::framing::Kind::Gff3, &scan)?;
        let record = match read_header(self, &scan.header, prefix) {
            Ok(record) => record,
            Err(failure) => {
                let message = match failure {
                    ReadFailure::Value { message, exact } => {
                        if !exact {
                            report.inexact.push("yaml");
                        }
                        message
                    }
                    ReadFailure::Yaml { message, exact, .. } => {
                        if !exact {
                            report.inexact.push("yaml");
                        }
                        message
                    }
                    ReadFailure::Limit(d) => return Err(HeaderReportError::Limit(d).into()),
                };
                report.yaml = Check::fail(collapse(&message));
                let reason = "the header cannot be read";
                report.checksum = Check::skipped(reason);
                report.schema = Check::skipped(reason);
                report.genome_link = Check::skipped(reason);
                return Ok(report);
            }
        };
        report.yaml = Check::pass("");
        // Every message quotes a text of the record or of a directive.
        let quoting = || {
            let (_, text) = crate::combine::record_size(&record);
            crate::combine::check_room(&record)
                .saturating_add(text.saturating_mul(PER_QUOTED_BYTE))
                .saturating_add(scan.directive_bytes().saturating_mul(PER_DIRECTIVE_BYTE))
        };
        memory.room("check the record", quoting)?;
        if record.has_python_number_difference() {
            // The reference judges (and prints) Python's float or int, not
            // this exact number (`python-number`, as in FHGM): the schema
            // verdict and its text may differ.
            report.inexact.push("schema");
        }
        let header_type = self.record_header_type(&record);
        report.header_type = Some(header_type.clone());
        report.checksum = match scan_checksum(self, &scan, prefix, &record) {
            Err(message) => Check::fail(message),
            Ok(computed) => {
                if record.get("checksum").and_then(Value::as_str) == Some(computed.as_str()) {
                    Check::pass("")
                } else {
                    Check::fail(format!(
                        "recorded {}, computed {computed}",
                        py_str(record.get("checksum"))
                    ))
                }
            }
        };
        let directive_warnings = |record: &Value, v1_forms: bool| -> Vec<String> {
            if header_type != "FHGFF3" {
                return Vec::new();
            }
            crate::family::directive_warnings(record, &scan.directives, v1_forms)
                .into_iter()
                .map(|d| d.message)
                .collect()
        };
        let file = match self.selector().select_record(&record) {
            Choice::Selected { file, .. } => file,
            Choice::Unsupported { message, .. } | Choice::OutsideProfile { message, .. } => {
                report.schema = Check::fail(message);
                report.genome_link = Check::skipped("the schema version is unsupported");
                report.warnings = directive_warnings(&record, false);
                report.reference_raises = reference_type_error(&record, &header_type, false);
                return Ok(report);
            }
        };
        if memory.reserves() && !self.schemas().accepts(&file, &record) {
            memory.room("report the schema errors", || {
                let (nodes, text) = crate::combine::record_size(&record);
                quoting().saturating_add(crate::combine::schema_room(nodes, text))
            })?;
        }
        let mut errors = self
            .schemas()
            .python_errors(&file, &record)
            .ok_or_else(|| EngineError::Internal {
                message: format!("no bundled schema {file}"),
            })?;
        let document = self.schemas().document(&file).expect("compiled above");
        let checksum_error = schema::python_check_checksums(&record, document);
        if let Some(path) = &checksum_error {
            errors.push(schema::PyError {
                path: path.clone(),
                message: "R4: checksum must be canonical base64 SHA-512/256".into(),
                link: false,
                exact: true,
            });
        }
        let (links, other): (Vec<_>, Vec<_>) = errors.into_iter().partition(|e| e.link);
        if other.iter().take(5).any(|e| !e.exact) && !report.inexact.contains(&"schema") {
            report.inexact.push("schema");
        }
        report.schema = if other.is_empty() {
            Check::pass(format!("valid against the bundled {header_type} schema"))
        } else {
            Check::fail(
                other
                    .iter()
                    .take(5)
                    .map(|e| format!("{}: {}", schema::json_path(&e.path), e.message))
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        };
        report.genome_link = if header_type != "FHGFF3" {
            Check::skipped(&format!("the header is {header_type}, not FHGFF3"))
        } else if checksum_error.is_some() {
            Check::skipped("a standard checksum is not canonical (R4)")
        } else if !links.is_empty() {
            Check::fail(
                links
                    .iter()
                    .map(|e| e.message.as_str())
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        } else {
            Check::pass(format!("genome link by {}", link_form(&record)))
        };
        report.warnings = directive_warnings(&record, crate::family::v1_taxon_forms(&file));
        report.reference_raises =
            reference_type_error(&record, &header_type, report.genome_link.ok == Some(true));
        if report.reference_raises.is_some() {
            // The reference never reaches the genome.
            return Ok(report);
        }
        if let Some(genome) = genome {
            if report.genome_link.ok == Some(true) {
                let (status, detail) = genome_match(self, &record, &genome, memory)?;
                report.genome_match = Some(status);
                report.genome_detail = detail;
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A growth of the YAML reader's tables that does not fit is the bounded
    /// report's failure, in the target's header or the genome's, and never a
    /// report built without what was read.
    #[test]
    fn a_header_report_that_runs_out_of_memory_is_no_report() {
        use crate::combine::room::armed_everywhere;
        use crate::yaml_flow::refuse::refusing;
        let engine = Engine::new().unwrap();
        let flow = format!("x-a: [{}1]", "1, ".repeat(300));
        let target = format!("##gff-version 3\n#~{flow}\n");
        let genome = format!(";~{flow}\n>s\nA\n");
        let report = || engine.try_gff3_header_report("a.gff3", target.as_bytes(), None);
        let parent = || {
            let schema = crate::combine::room::SchemaRoom::arm();
            let input = GenomeInput {
                label: "g.fa",
                container: Some(Container::Fasta),
                bytes: genome.as_bytes(),
            };
            let read = read_parent_bounded(&engine, &input, Memory { bounded: true });
            (read.is_ok(), schema.fault().is_some())
        };
        let (whole, growths) = armed_everywhere(|| refusing(0, report));
        assert!(whole.is_ok() && growths > 5, "{growths}");
        assert_eq!(format!("{whole:?}"), format!("{:?}", report()));
        for nth in 1..=growths {
            let (got, _) = armed_everywhere(|| refusing(nth, report));
            let error = got.unwrap_err();
            assert!(
                matches!(&error, HeaderReportTryError::OutOfMemory(m) if *m == error.to_string()),
                "{nth}: {error:?}"
            );
        }
        let ((_, fault), growths) = armed_everywhere(|| refusing(0, parent));
        assert!(!fault && growths > 5, "{growths}");
        for nth in 1..=growths {
            let ((_, fault), _) = armed_everywhere(|| refusing(nth, parent));
            assert!(fault, "{nth}");
        }
    }

    #[test]
    fn container_names_follow_the_reference() {
        assert_eq!(container_for_name("genome.fa"), Some(Container::Fasta));
        assert_eq!(
            container_for_name("a/b/genome.FASTA.gz"),
            Some(Container::Fasta)
        );
        assert_eq!(container_for_name("genome.fa.bgz"), Some(Container::Fasta));
        assert_eq!(container_for_name("x.gff"), Some(Container::Gff3));
        assert_eq!(container_for_name("x.gfa"), Some(Container::Gfa));
        assert_eq!(container_for_name("genome.txt"), None);
        assert_eq!(container_for_name("genome.json"), None);
        assert_eq!(container_for_name(".fa"), None);
        assert_eq!(container_for_name("genome.gz"), None);
        assert_eq!(container_for_name("genome.fa.gz.gz"), None);
        assert_eq!(container_for_name("a.fa/."), Some(Container::Fasta));
        assert_eq!(container_for_name("a/./b.gff3//"), Some(Container::Gff3));
        assert_eq!(container_for_name(".."), None);
    }

    #[test]
    fn numbers_compare_as_python_decodes_them() {
        let v = |t: &str| {
            crate::yaml::load(
                &format!("a: {t}"),
                crate::yaml::YamlLimits {
                    nodes: 10,
                    depth: 8,
                    scalar_bytes: 1000,
                },
            )
            .unwrap()
            .value
            .unwrap()
            .get("a")
            .unwrap()
            .clone()
        };
        let eq = |x: &str, y: &str| py_eq(&v(x), &v(y));
        // 9007199254740993.0 decodes to 9007199254740992.0.
        assert!(!eq("9007199254740993", "9007199254740993.0"));
        assert!(eq("9007199254740992", "9007199254740993.0"));
        assert!(eq("9007199254740993.0", "9007199254740992.0"));
        assert!(eq("10000000000000000", "1.0e+16"));
        assert!(!eq("10000000000000001", "1.0e+16"));
        assert!(eq("0", "-0.0"));
        assert!(eq("1", "1.0"));
        assert!(eq("true", "1"));
        assert!(eq("true", "1.0"));
        assert!(!eq("true", "2"));
        assert!(eq("9223372036854775808", "9.223372036854775808e+18"));
        assert!(!eq("9223372036854775809", "9.223372036854775809e+18"));
        assert!(!eq("1", "'1'"));
        assert_eq!(crate::schema::py_value_repr(&v("-0.0")), "-0.0");
        assert_eq!(crate::schema::py_value_repr(&v("0.0")), "0.0");
    }

    #[test]
    fn pyyaml_classes_follow_the_reader() {
        let limits = crate::yaml::YamlLimits {
            nodes: 100,
            depth: 16,
            scalar_bytes: 1000,
        };
        for (text, class) in [
            ("a: 1\na: 2", "ConstructorError"),
            ("<<: {a: 1}", "ConstructorError"),
            ("a: &x 1", "ComposerError"),
            ("a: !!str 1", "ComposerError"),
            ("a: yes", "ComposerError"),
            ("--- \na: 1", "ParserError"),
            ("...\na: 1", "ParserError"),
            (": a", "ParserError"),
            ("a: b: c", "YAMLError"),
            ("a: 'x", "YAMLError"),
        ] {
            let e = crate::yaml::load(text, limits).unwrap_err();
            assert_eq!(pyyaml_class(e.code, &e.message), class, "{text:?}: {e:?}");
        }
    }

    #[test]
    fn utf8_messages_are_cpythons() {
        let msg = |b: &[u8]| utf8_error_message(b, std::str::from_utf8(b).unwrap_err());
        assert_eq!(
            msg(b"caf\xff"),
            "'utf-8' codec can't decode byte 0xff in position 3: invalid start byte"
        );
        assert_eq!(
            msg(b"caf\xc3x"),
            "'utf-8' codec can't decode byte 0xc3 in position 3: invalid continuation byte"
        );
        assert_eq!(
            msg(b"caf\xe2\x82"),
            "'utf-8' codec can't decode bytes in position 3-4: unexpected end of data"
        );
        assert_eq!(
            msg(b"\xed\xa0\x80"),
            "'utf-8' codec can't decode byte 0xed in position 0: invalid continuation byte"
        );
        assert_eq!(
            msg(b"\xe2\x82x"),
            "'utf-8' codec can't decode bytes in position 0-1: invalid continuation byte"
        );
    }

    /// A header number that is a tie between equally short round-trip
    /// texts, where Python's `repr` (ties to even) is not the lexeme, marks
    /// the schema verdict inexact (Tools#348); Python's own text does not.
    #[test]
    fn python_tie_to_even_marks_the_schema_inexact() {
        let engine = crate::Engine::new().unwrap();
        let inexact = |number: &str| {
            let gff = format!(
                "##gff-version 3\n\
                 #~schema: https://w3id.org/fair-bioheaders/fhgff3/v0.6.0\n\
                 #~schemaVersion: '1.2'\n\
                 #~x-number: {number}\n\
                 toy\tsynthetic\tgene\t10\t30\t.\t+\t.\tID=toy-a\n"
            );
            let report = engine
                .gff3_header_report("tie.gff3", gff.as_bytes(), None)
                .unwrap();
            assert_eq!(report.yaml.ok, Some(true), "{number}");
            report.inexact.contains(&"schema")
        };
        assert!(inexact("2171989563243622.3"));
        assert!(!inexact("2171989563243622.2"));
        assert!(!inexact("0.1"));
    }
}
