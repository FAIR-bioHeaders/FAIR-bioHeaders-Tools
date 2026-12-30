// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! FHGM native model checks (Tools#214, W6 slice C; inventory row 18): a
//! port of Tools-Python `bioheaders.fhgm.check_models`.
//!
//! FHGM records ride a released FHGFF3 header under the one extension key
//! `x-fhgm-models` (FAIR-bioHeaders-Specification docs/FORMAT.md R15). They
//! are judged by a model contract selected apart from header selection: the
//! published native contract 0.1 by default, or the preserved owning V7
//! snapshot when the caller asks for the historical replay. Both rows, their
//! pinned bytes and the base registry are `fair_bioheaders_tools_bundles`'
//! [`FHGM_REGISTRY`](fair_bioheaders_tools_bundles::FHGM_REGISTRY).
//!
//! The lane is opt-in. The reference opens it with
//! `BIOHEADERS_EXPERIMENTAL_FHGM=1` and selects the contract with
//! `BIOHEADERS_FHGM_CONTRACT`; the engine reads no environment, so both are
//! [`FhgmOptions`] fields, with [`gate_value_enabled`] and
//! [`FhgmContract::from_selection`] reading those variables' values the way
//! the reference does. A closed gate refuses with the reference's text.
//!
//! The report keeps every layer apart, as the reference's `FHGMReport` does:
//! the released FHGFF3 header verdict, the file checksum, the model verdict
//! with per-rule evidence, and the GFF3 feature layer, which is never run
//! here. A layer that did not run is `not-run`, never a pass.
//!
//! The rules are the reference's: the B1 boundary (header read, cited base
//! schema, checksum), K1 (base selection and transport overlay), K2 (the
//! whole-record contract), K3 (NFC model identity, by current Unicode data),
//! K4 (the feature row a record targets, over a strictly percent-decoded
//! inventory), K5 (the record reference against the file genome link) and K6
//! (each revision pointer against the supplied predecessor snapshots only,
//! each of which first passes K1–K5 itself). A model `pass` means every rule
//! ran and passed; a resolvable pointer identifies a predecessor record and
//! never asserts curator acceptance.

mod checks;
mod registry;
/// Working room for an FHGM run on bytes, where memory only grows (Wasm):
/// reserved and released at once before each step whose memory scales with
/// the inputs, so that a run that cannot have it stops with
/// [`FhgmTryError::OutOfMemory`] instead of running out where it cannot
/// recover (spec 017 T013d). Armed only by [`Engine::try_fhgm_check_models`]
/// and only on wasm32 (combine's `room::RESERVED`): natively a freed block
/// goes back to the system, nothing is reserved, and the run is
/// [`Engine::fhgm_check_models`]'s. The steps, each counted from the input
/// or the values already read, without allocating:
///
/// - the call's start: the bundled registry and contracts, compiled on the
///   first run ([`room::INIT`]), and the per-predecessor tables;
/// - reading each snapshot's header (the carrier's and each
///   predecessor's): combine's room for reading a GFF3 file's header
///   block ([`Engine::plain_header_room`]: its text, estimated YAML nodes
///   and exponent digits, and the framer), as plain bytes, since the lane
///   reads them undecompressed;
/// - each schema check (the released header's, the base's, the transport
///   overlay's, each record's): the validator's copy of the value, its
///   ordering table and its errors, by the value's nodes and text, more
///   when it fails ([`crate::combine::schema_room`]);
/// - the checksum, the model identities (K3), the feature-row inventory
///   (K4: every row that declares an `ID`, counted by the same line scan),
///   the references (K5), each predecessor's kept snapshot and the
///   revision pointers (K6), and the messages that quote input values (a
///   Python `repr`, at most four bytes per byte of text).
///
/// As for combine's room, the allowances are measured, not bounds.
mod room;
mod uri;

use checks::*;
pub use registry::fhgm_bundle_json;
use registry::*;

use crate::engine::{Engine, EngineError, LimitKind, guard};
use crate::framing::{Framer, Kind, Part};
use crate::report::Diagnostic;
use crate::schema;
use crate::selection::Choice;
use crate::value::Value;
use crate::yaml;
use jsonschema::Validator;
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::sync::OnceLock;

/// The reference's opt-in variable; [`FhgmOptions::enabled`] is its value.
pub const DRAFT_ENV: &str = "BIOHEADERS_EXPERIMENTAL_FHGM";
/// The reference's contract selection variable ([`FhgmContract::from_selection`]).
pub const CONTRACT_ENV: &str = "BIOHEADERS_FHGM_CONTRACT";
/// The one top-level extension key that carries FHGM records.
pub const MODELS: &str = "x-fhgm-models";
/// The owning development repository, named in the historical replay warning.
pub const REPOSITORY: &str = "FAIR-bioHeaders/FHGM-Specification";

const FEATURE_REASON: &str = "not run here: GFF3 syntax and biology belong to gff3-validator";
const PREREQUISITE: &str = "prerequisite not met";

/// Which model contract judges the records.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum FhgmContract {
    /// The published native contract 0.1 (`modelContracts.FHGM`), the default.
    #[default]
    Native,
    /// The historical owning V7 snapshot (`drafts.FHGM`), replayed explicitly.
    Draft,
}

impl FhgmContract {
    /// The selection a `BIOHEADERS_FHGM_CONTRACT` value makes, as the
    /// reference's `active_entry` reads it: surrounding white space ignored,
    /// `draft` the historical replay, unset, empty or `0.1` the native
    /// contract, anything else refused (never substituted).
    pub fn from_selection(value: Option<&str>) -> Result<FhgmContract, FhgmError> {
        let requested = py_strip(value.unwrap_or(""));
        match requested {
            "draft" => Ok(FhgmContract::Draft),
            "" | "0.1" => Ok(FhgmContract::Native),
            other => Err(FhgmError::Lane(format!(
                "unsupported FHGM model contract {}",
                py_repr_of_repr(other)
            ))),
        }
    }
}

/// Whether a `BIOHEADERS_EXPERIMENTAL_FHGM` value opens the lane: `1`,
/// `true`, `yes` or `on`, case-insensitive, surrounding white space ignored
/// (the reference's shared lane vocabulary). Unset is closed.
pub fn gate_value_enabled(value: Option<&str>) -> bool {
    let value = py_strip(value.unwrap_or("")).to_lowercase();
    matches!(value.as_str(), "1" | "true" | "yes" | "on")
}

/// The options of one FHGM run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FhgmOptions {
    /// The opt-in (the reference's `BIOHEADERS_EXPERIMENTAL_FHGM`). Closed by
    /// default: a closed lane evaluates nothing and refuses.
    pub enabled: bool,
    /// The model contract (the reference's `BIOHEADERS_FHGM_CONTRACT`).
    pub contract: FhgmContract,
}

/// A layer verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The layer passed.
    Pass,
    /// The layer rejected the input.
    Reject,
    /// The layer did not run; never a pass.
    NotRun,
}

impl Verdict {
    /// The reference's spelling: `pass`, `reject` or `not-run`.
    pub fn as_str(self) -> &'static str {
        match self {
            Verdict::Pass => "pass",
            Verdict::Reject => "reject",
            Verdict::NotRun => "not-run",
        }
    }
}

/// The file-bound checksum verdict.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChecksumVerdict {
    /// The stated SHA-512/256 covers these bytes.
    Verify,
    /// The header states a digest these bytes no longer produce.
    Stale,
    /// No checksum was computed.
    NotRun,
}

impl ChecksumVerdict {
    /// The reference's spelling: `verify`, `stale` or `not-run`.
    pub fn as_str(self) -> &'static str {
        match self {
            ChecksumVerdict::Verify => "verify",
            ChecksumVerdict::Stale => "stale",
            ChecksumVerdict::NotRun => "not-run",
        }
    }
}

/// One rule's evidence.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuleEvidence {
    /// Its status.
    pub status: Verdict,
    /// Why.
    pub reason: String,
}

fn initial_rules(evidence: bool) -> BTreeMap<String, RuleEvidence> {
    let mut rules: BTreeMap<_, _> = (1..=6)
        .map(|n| (format!("K{n}"), RuleEvidence::not_run()))
        .collect();
    if evidence {
        rules.insert("B1".into(), RuleEvidence::not_run());
    }
    rules
}

impl RuleEvidence {
    fn not_run() -> RuleEvidence {
        RuleEvidence {
            status: Verdict::NotRun,
            reason: PREREQUISITE.into(),
        }
    }

    fn pass(reason: &str) -> RuleEvidence {
        RuleEvidence {
            status: Verdict::Pass,
            reason: reason.into(),
        }
    }
}

/// One revision pointer's verdict (K6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pointer {
    /// The model whose `predecessor` this is.
    pub model_id: String,
    /// `resolvable` or `unresolvable`.
    pub verdict: String,
    /// Why.
    pub detail: String,
}

/// The rule evidence of one supplied predecessor snapshot (K6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SnapshotEvidence {
    /// What the snapshot is (`supplied predecessor`).
    pub subject: String,
    /// K1–K6 for it.
    pub rules: BTreeMap<String, RuleEvidence>,
}

/// One FHGM run with every layer kept apart (the reference's `FHGMReport`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FhgmReport {
    /// `FHGM model 0.1` or `FHGM draft lane`: every report line's prefix.
    pub label: String,
    /// The selected contract: `status`, `modelContractVersion`, `identifier`,
    /// `release` and its `record` file row, as the reference reports it.
    pub contract: Json,
    /// The FHGM model verdict.
    pub model: Verdict,
    /// The released FHGFF3 header verdict (header selection, not K1).
    pub header: Verdict,
    /// The file-bound checksum verdict.
    pub checksum: ChecksumVerdict,
    /// The GFF3 feature syntax/biology layer: always [`Verdict::NotRun`].
    pub feature: Verdict,
    /// Why the feature layer did not run.
    pub feature_reason: String,
    /// The rule of a `reject` or `not-run` model verdict (`B1`, `K1`–`K6`).
    pub rule: Option<String>,
    /// Its reason.
    pub reason: Option<String>,
    /// `repository@ref` of the base release that judged the carrier.
    pub base: Option<String>,
    /// That base's SHA-256.
    pub base_sha256: Option<String>,
    /// The number of declared records, when the array was read.
    pub records: Option<usize>,
    /// One verdict per revision pointer (K6).
    pub pointers: Vec<Pointer>,
    /// The number of predecessor snapshots that established history.
    pub history: usize,
    /// The selected contract's provenance disclosure.
    pub disclosure: Option<String>,
    /// K1–K6 evidence.
    pub rules: BTreeMap<String, RuleEvidence>,
    /// Per supplied predecessor, its rule evidence.
    pub snapshots: Vec<SnapshotEvidence>,
    /// Warnings the reference emits (`FHGMDraftWarning`): the historical
    /// replay names its pinned provenance on every run.
    pub warnings: Vec<String>,
    /// Fields whose text is the engine's own rather than the reference's
    /// (`reason` for a PyYAML error message, or a schema error kind the
    /// contracts do not use).
    pub inexact: Vec<&'static str>,
    /// Pinned divergences this run touched that `inexact` does not already
    /// mark, so that a caller which must behave as the reference falls back
    /// (`tests/fhgm_parity.rs`): [`DIVERGENCE_ECMA_WHITESPACE`],
    /// [`DIVERGENCE_ECMA_LINE_TERMINATOR`], [`DIVERGENCE_UNICODE`],
    /// [`DIVERGENCE_PYTHON_NUMBER`] and [`DIVERGENCE_UNICODE_REPR`], each at
    /// most once (the first three in order of first detection, the last two
    /// after them). Conservative: a mark means the verdict or a message *may*
    /// differ.
    /// (The W0 reader items are marked already: `inexact` holds `reason`
    /// for the carrier, and a predecessor raises with `message_exact`
    /// false.)
    pub divergences: Vec<&'static str>,
}

/// A header read in this run (the carrier's or a predecessor's) has a string
/// or key with U+FEFF, U+001C–U+001F or U+0085, which ECMA-262 `\s` and
/// Python's `\s` class differently (decision 9, specification#296): a
/// `pattern` over it may decide otherwise than the reference.
pub const DIVERGENCE_ECMA_WHITESPACE: &str = "ecma-whitespace";
/// A header read in this run has a string or key with U+000D, U+2028 or
/// U+2029. ECMA-262's `.` excludes all three (they are line terminators);
/// Python's `.` excludes only U+000A. A `pattern` with `.` over such a
/// string (the FHGFF3 `identifier` pattern `^[A-Za-z0-9._-]+:.+$`) can
/// reject here where the reference passes.
pub const DIVERGENCE_ECMA_LINE_TERMINATOR: &str = "ecma-line-terminator";
/// A `modelId` of a header read in this run is non-ASCII and either is not
/// fixed by both NFC and NFD, or has a character with a non-zero canonical
/// combining class.
///
/// K3 uses the `unicode-normalization` crate's Unicode data (Unicode 18.0;
/// Adam's decision on #275). A reference on another `unicodedata` version
/// may normalise such an identifier differently.
///
/// Other identifiers are normalised identically under every Unicode version
/// up to the crate's. The decompositions and combining classes of assigned
/// characters never change, and a character assigned after an older
/// reference's version with a decomposition or a non-zero class is caught
/// by the crate's data. A Python whose Unicode is newer than the crate's
/// (none yet) could assign a character the crate does not know, so the
/// claim holds only up to the crate's version.
pub const DIVERGENCE_UNICODE: &str = "unicode";
/// A message of this run (a rejection reason, a pointer's detail, or a
/// raised exception's text) holds a Python `repr` that judged the
/// printability of a character above U+00FF. That answer follows the
/// interpreter's Unicode version: [`crate::yaml::PY_UNICODE_VERSION`]
/// here. A reference whose `unicodedata.unidata_version` equals it gives
/// the same text, so such a caller may ignore this mark (the Python
/// binding's `FhgmResult.exact` does); any other must fall back.
pub const DIVERGENCE_UNICODE_REPR: &str = "unicode-repr";
/// A header read in this run holds a number Python reads otherwise than
/// this engine's exact value ([`crate::value::Number::differs_in_python`]):
/// a decimal whose `float` is another value (excess precision, an
/// underflow, an overflow to `inf`, `-0.0`), a `.inf` or `.nan`, or an
/// integer over Python's limit on integer string conversion (4,300 digits),
/// which the reference cannot read or print. The reference's verdict or a
/// message may differ (a type test of `0.99999999999999999999`, `inf` where
/// the engine prints `None`).
pub const DIVERGENCE_PYTHON_NUMBER: &str = "python-number";

thread_local! {
    /// Set when a header read in this run holds a number marked by
    /// [`DIVERGENCE_PYTHON_NUMBER`].
    static PYTHON_NUMBER_READ: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Whether a character is white space to exactly one of ECMA-262 and Python.
fn ecma_python_whitespace(c: char) -> bool {
    matches!(c, '\u{feff}' | '\u{1c}'..='\u{1f}' | '\u{85}')
}

/// Whether `.` excludes a character in ECMA-262 and not in Python.
fn ecma_only_line_terminator(c: char) -> bool {
    matches!(c, '\r' | '\u{2028}' | '\u{2029}')
}

/// Whether K3's identity of `id` could depend on the Unicode version.
fn unicode_version_sensitive(id: &str) -> bool {
    use unicode_normalization::char::canonical_combining_class;
    use unicode_normalization::{is_nfc, is_nfd};
    !id.is_ascii()
        && (!is_nfc(id) || !is_nfd(id) || id.chars().any(|c| canonical_combining_class(c) != 0))
}

/// Record the divergences a header read in this run may touch.
fn mark_divergences(header: &Value, marks: &mut Vec<&'static str>) {
    fn any_string(value: &Value, hit: &dyn Fn(&str) -> bool) -> bool {
        match value {
            Value::String(s) => hit(s),
            Value::Array(items) => items.iter().any(|v| any_string(v, hit)),
            Value::Object(items) => items.iter().any(|(k, v)| hit(k) || any_string(v, hit)),
            _ => false,
        }
    }
    let mut add = |mark: &'static str| {
        if !marks.contains(&mark) {
            marks.push(mark);
        }
    };
    if any_string(header, &|s: &str| s.chars().any(ecma_python_whitespace)) {
        add(DIVERGENCE_ECMA_WHITESPACE);
    }
    if any_string(header, &|s: &str| s.chars().any(ecma_only_line_terminator)) {
        add(DIVERGENCE_ECMA_LINE_TERMINATOR);
    }
    if let Some(Value::Array(models)) = header.get(MODELS) {
        if models.iter().any(|model| {
            matches!(model, Value::Object(_))
                && unicode_version_sensitive(&py_str(model.get("modelId")))
        }) {
            add(DIVERGENCE_UNICODE);
        }
    }
}

impl FhgmReport {
    /// Whether the model layer passed; the other layers say their own piece.
    pub fn ok(&self) -> bool {
        self.model == Verdict::Pass
    }

    /// The report block, one line per layer (the reference's `lines()`).
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let Ok(()) = self.each_line(|line| {
            out.push(line.to_string());
            Ok::<(), std::convert::Infallible>(())
        });
        out
    }

    /// [`FhgmReport::lines`], each given to `put` before it is built, so
    /// that a line can be written in pieces.
    pub(crate) fn each_line<E>(
        &self,
        mut put: impl FnMut(&dyn std::fmt::Display) -> Result<(), E>,
    ) -> Result<(), E> {
        let label = &self.label;
        let model = self.model.as_str();
        match &self.reason {
            Some(reason) if !reason.is_empty() => {
                let rule = self.rule.as_deref().unwrap_or("None");
                put(&format_args!(
                    "{label}: model result: {model} ({rule}): {reason}"
                ))?;
            }
            _ => put(&format_args!("{label}: model result: {model}"))?,
        }
        put(&format_args!(
            "{label}: released FHGFF3 header: {}",
            self.header.as_str()
        ))?;
        put(&format_args!(
            "{label}: file checksum: {}",
            self.checksum.as_str()
        ))?;
        put(&format_args!(
            "{label}: GFF3 feature syntax/biology: {} - {}",
            self.feature.as_str(),
            self.feature_reason
        ))?;
        let base = self.base.as_deref().unwrap_or("not selected");
        match &self.base_sha256 {
            Some(sha256) => put(&format_args!("{label}: base: {base} (sha256 {sha256})"))?,
            None => put(&format_args!("{label}: base: {base}"))?,
        }
        let history = self.history;
        match self.records {
            Some(records) => put(&format_args!(
                "{label}: records: {records}; prior snapshots supplied: {history}"
            ))?,
            None => put(&format_args!(
                "{label}: records: unread; prior snapshots supplied: {history}"
            ))?,
        }
        for pointer in &self.pointers {
            put(&format_args!(
                "{label}: model {} predecessor is {}: {}",
                yaml::PyRepr(&pointer.model_id),
                pointer.verdict,
                pointer.detail
            ))?;
        }
        if !self.pointers.is_empty() {
            put(&format_args!(
                "{label}: a resolvable pointer identifies a predecessor record; it never asserts curator acceptance"
            ))?;
        }
        if let Some(disclosure) = &self.disclosure {
            put(&format_args!("{label}: {disclosure}"))?;
        }
        Ok(())
    }

    /// The report block as one string.
    pub fn text(&self) -> String {
        self.lines().join("\n")
    }

    fn refused(&mut self, rule: &str, reason: String) {
        self.model = if rule == "B1" && self.rules.contains_key("B1") {
            Verdict::NotRun
        } else {
            Verdict::Reject
        };
        self.rule = Some(rule.to_owned());
        if let Some(evidence) = self.rules.get_mut(rule) {
            *evidence = RuleEvidence {
                status: Verdict::Reject,
                reason: reason.clone(),
            };
        }
        self.reason = Some(reason);
    }
}

/// Where the reference raises instead of returning a report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FhgmError {
    /// The lane cannot report at all (`FHGMLaneError`): the gate is closed,
    /// the contract selection is unknown, or pinned bytes drifted. The text
    /// is the reference's.
    Lane(String),
    /// The reference raises this Python exception while reading the carrier
    /// (`ValueError` or `UnicodeDecodeError` from its framing and header
    /// line decoding).
    Raised {
        /// The exception's type name.
        python_type: String,
        /// `str(exception)`, exactly when `message_exact`.
        message: String,
        /// Whether `message` is the reference's text.
        message_exact: bool,
        /// Pinned divergences (as [`FhgmReport::divergences`]) the run had
        /// touched before it raised. When not empty, the reference may not
        /// raise at all here (it may report), so `message_exact` is false
        /// too and a caller that must behave as the reference falls back.
        divergences: Vec<&'static str>,
    },
    /// An engine limit was reached; the reference has none.
    Limit(Box<Diagnostic>),
    /// The call failed (invalid argument, internal error).
    Engine(EngineError),
}

impl From<EngineError> for FhgmError {
    fn from(e: EngineError) -> Self {
        FhgmError::Engine(e)
    }
}

impl std::fmt::Display for FhgmError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FhgmError::Lane(message) => write!(f, "{message}"),
            FhgmError::Raised {
                python_type,
                message,
                ..
            } => write!(f, "{python_type}: {message}"),
            FhgmError::Limit(d) => write!(f, "{}", d.message),
            FhgmError::Engine(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for FhgmError {}

/// A rule refusal inside the lane (`ModelCheckError`), with whether its
/// text is the reference's.
struct Refusal {
    rule: &'static str,
    message: String,
    exact: bool,
    /// `InventoryUnavailable`: K4 could not run, which is never a rejection.
    inventory: bool,
}

impl Refusal {
    fn new(rule: &'static str, message: String) -> Refusal {
        Refusal {
            rule,
            message,
            exact: true,
            inventory: false,
        }
    }
}

enum Stop {
    Refused(Refusal),
    Error(FhgmError),
    /// Working room did not fit (see [`room`]): the run stops, and
    /// [`Engine::try_fhgm_check_models`] reports it.
    OutOfMemory(String),
}

impl From<FhgmError> for Stop {
    fn from(e: FhgmError) -> Self {
        Stop::Error(e)
    }
}

/// Why a run returned no report: where the reference raises, or (with room
/// armed) where memory ran out.
enum Halt {
    Error(FhgmError),
    OutOfMemory(String),
}

impl From<FhgmError> for Halt {
    fn from(e: FhgmError) -> Self {
        Halt::Error(e)
    }
}

impl From<EngineError> for Halt {
    fn from(e: EngineError) -> Self {
        Halt::Error(FhgmError::Engine(e))
    }
}

/// Why [`Engine::try_fhgm_check_models`] returned no report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FhgmTryError {
    /// What [`Engine::fhgm_check_models`] returns: a lane refusal, a
    /// reference raise, an engine limit or a call failure.
    Fhgm(FhgmError),
    /// Memory ran out reading the inputs or judging them: a condition of
    /// the host, not of the inputs (with more memory the same call may
    /// succeed). The Wasm module reports it as a call failure
    /// (`FH_E_RANGE`) with this message. Never a verdict.
    OutOfMemory(String),
}

impl std::fmt::Display for FhgmTryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            FhgmTryError::Fhgm(e) => write!(f, "{e}"),
            FhgmTryError::OutOfMemory(m) => write!(f, "{m}"),
        }
    }
}

impl std::error::Error for FhgmTryError {}

/// `format: uri` as the reference checks it: `rfc3987.parse(value,
/// rule="URI")`, the RFC 3986 `URI` production (`scheme ":" hier-part [ "?"
/// query ] [ "#" fragment ]`, ASCII only). `rfc3987` anchors its pattern
/// with Python's `$`, which also matches before one final line feed, so a
/// value ending in `\n` is checked without it.
pub fn is_uri(value: &str) -> bool {
    let value = value.strip_suffix('\n').unwrap_or(value);
    uri::uri(value.as_bytes())
}

impl Engine {
    /// Run the selected FHGM model checks over one carrier's exact bytes, as
    /// Tools-Python `bioheaders.fhgm.check_models(data, predecessors)` with
    /// `BIOHEADERS_EXPERIMENTAL_FHGM` and `BIOHEADERS_FHGM_CONTRACT` as in
    /// `options`.
    ///
    /// `data` is the carrier as the reference's library receives it: exact,
    /// already decompressed bytes (a gzip stream has no readable header
    /// here, as in the reference). `predecessors` are prior snapshots' exact
    /// bytes, the only history a K6 pointer may resolve against; each must
    /// pass K1–K5 itself before it establishes history.
    ///
    /// A model-rule rejection is a `reject` inside the report; an error is
    /// returned only where the reference raises. Never panics across FFI: a
    /// contained panic is [`EngineError::Internal`].
    pub fn fhgm_check_models(
        &self,
        data: &[u8],
        predecessors: &[&[u8]],
        options: FhgmOptions,
    ) -> Result<FhgmReport, FhgmError> {
        self.fhgm_run(data, predecessors, options, false, false)
            .map_err(|e| match e {
                Halt::Error(e) => e,
                Halt::OutOfMemory(m) => FhgmError::Engine(EngineError::Internal {
                    message: format!("unexpected out-of-memory report: {m}"),
                }),
            })
    }

    /// [`Engine::fhgm_check_models`], where memory that runs out is an
    /// error rather than an abort (spec 017 T013d): where memory only grows
    /// (Wasm), working room is reserved fallibly before each step whose
    /// memory scales with the inputs (see [`room`]), so a run that cannot
    /// have it is [`FhgmTryError::OutOfMemory`], never a verdict. Whenever
    /// memory suffices the result is [`Engine::fhgm_check_models`]'s;
    /// natively nothing is reserved and the two are the same call.
    pub fn try_fhgm_check_models(
        &self,
        data: &[u8],
        predecessors: &[&[u8]],
        options: FhgmOptions,
    ) -> Result<FhgmReport, FhgmTryError> {
        self.try_fhgm_report(data, predecessors, options, false)
    }

    /// Select D4 rule evidence or the historical Python-compatible report.
    pub fn try_fhgm_report(
        &self,
        data: &[u8],
        predecessors: &[&[u8]],
        options: FhgmOptions,
        evidence: bool,
    ) -> Result<FhgmReport, FhgmTryError> {
        self.fhgm_run(data, predecessors, options, true, evidence)
            .map_err(|e| match e {
                Halt::Error(e) => FhgmTryError::Fhgm(e),
                Halt::OutOfMemory(m) => FhgmTryError::OutOfMemory(m),
            })
    }

    /// The run, with room armed when `reserve` (see [`room`]).
    fn fhgm_run(
        &self,
        data: &[u8],
        predecessors: &[&[u8]],
        options: FhgmOptions,
        reserve: bool,
        evidence: bool,
    ) -> Result<FhgmReport, Halt> {
        guard(|| {
            let _room = room::Armed::arm(reserve);
            crate::yaml::take_unicode_printability_use();
            PYTHON_NUMBER_READ.with(|read| read.set(false));
            let mut result = self.fhgm_check_models_inner(data, predecessors, options, evidence);
            let late = [
                (
                    PYTHON_NUMBER_READ.with(|read| read.replace(false)),
                    DIVERGENCE_PYTHON_NUMBER,
                ),
                (
                    crate::yaml::take_unicode_printability_use(),
                    DIVERGENCE_UNICODE_REPR,
                ),
            ];
            for (touched, mark) in late {
                if !touched {
                    continue;
                }
                let marks = match &mut result {
                    Ok(report) => Some(&mut report.divergences),
                    Err(Halt::Error(FhgmError::Raised {
                        divergences,
                        message_exact,
                        ..
                    })) => {
                        *message_exact = false;
                        Some(divergences)
                    }
                    Err(_) => None,
                };
                if let Some(marks) = marks {
                    if !marks.contains(&mark) {
                        marks.push(mark);
                    }
                }
            }
            result
        })
    }

    fn fhgm_check_models_inner(
        &self,
        data: &[u8],
        predecessors: &[&[u8]],
        options: FhgmOptions,
        evidence: bool,
    ) -> Result<FhgmReport, Halt> {
        // The registry is parsed once per instance (a closed lane reads it
        // too); the contracts are compiled on the first open run; a closed
        // lane needs no more. Past it the report's tables grow with the
        // predecessors.
        room::reserve(
            || {
                if REGISTRY.get().is_none() {
                    room::registry_init()
                } else {
                    0
                }
            },
            "read the bundled FHGM registry",
        )
        .map_err(Halt::OutOfMemory)?;
        let entry = active_entry(options.contract)?;
        let label = lane_label(options.contract);
        if !options.enabled {
            return Err(Halt::Error(FhgmError::Lane(format!(
                "the {label} is closed: set {DRAFT_ENV}=1 to run model checks (default behaviour is unchanged \
                 without it)"
            ))));
        }
        room::reserve(
            || {
                let init = if CONTRACTS.get().is_none() {
                    room::INIT
                } else {
                    0
                };
                room::FIXED
                    .max(init)
                    .saturating_add(predecessors.len().saturating_mul(room::PER_PREDECESSOR))
            },
            "hold the report's tables",
        )
        .map_err(Halt::OutOfMemory)?;
        let mut report = FhgmReport {
            label: label.into(),
            contract: contract_identity(entry),
            model: Verdict::NotRun,
            header: Verdict::NotRun,
            checksum: ChecksumVerdict::NotRun,
            feature: Verdict::NotRun,
            feature_reason: FEATURE_REASON.into(),
            rule: None,
            reason: None,
            base: None,
            base_sha256: None,
            records: None,
            pointers: Vec::new(),
            history: 0,
            disclosure: disclosure(entry),
            rules: initial_rules(evidence),
            snapshots: Vec::new(),
            warnings: draft_warning(entry).into_iter().collect(),
            inexact: Vec::new(),
            divergences: Vec::new(),
        };
        let contracts = Contracts {
            transport: pinned(entry, "transport")?,
            record: pinned(entry, "record")?,
        };
        let refuse = |report: &mut FhgmReport, refusal: Refusal| -> Result<(), Halt> {
            // The reason is kept twice (the verdict and the rule).
            room::reserve(
                || room::FIXED.saturating_add(refusal.message.len().saturating_mul(2)),
                "report the rejection",
            )
            .map_err(Halt::OutOfMemory)?;
            if !refusal.exact {
                report.inexact.push("reason");
            }
            report.refused(refusal.rule, refusal.message);
            Ok(())
        };
        let (header, scan) = match parse_snapshot(self, data) {
            Ok(parsed) => parsed,
            Err(Stop::Refused(refusal)) => {
                refuse(&mut report, refusal)?;
                return Ok(report);
            }
            Err(Stop::Error(e)) => return Err(Halt::Error(e)),
            Err(Stop::OutOfMemory(m)) => return Err(Halt::OutOfMemory(m)),
        };
        mark_divergences(&header, &mut report.divergences);
        room::reserve(|| room::check(&header, false), "check the released header")
            .map_err(Halt::OutOfMemory)?;
        report.header = released_verdict(self, &header);
        room::reserve(|| checksum_room(&scan, &header), "compute the checksum")
            .map_err(Halt::OutOfMemory)?;
        let recomputed = match file_checksum(self, &scan, &header) {
            Ok(recomputed) => recomputed,
            Err(message) => {
                report.checksum = ChecksumVerdict::NotRun;
                report.reason = Some(format!("no file checksum could be computed: {message}"));
                return Ok(report);
            }
        };
        let stated = header.get("checksum");
        report.checksum = if stated.and_then(Value::as_str) == Some(recomputed.as_str()) {
            ChecksumVerdict::Verify
        } else {
            ChecksumVerdict::Stale
        };
        if report.checksum != ChecksumVerdict::Verify {
            let reason = format!(
                "File checksum mismatch: the header states {} and these bytes produce {}; no FHGM model verdict is \
                 claimed over them",
                shown(stated),
                yaml::py_repr(&recomputed)
            );
            report.refused("B1", reason);
            return Ok(report);
        }
        let mut history: Vec<(String, Snapshot)> = Vec::new();
        let checked = check_snapshot(
            self,
            entry,
            data,
            &header,
            contracts,
            &recomputed,
            &mut report.rules,
        )
        .and_then(|()| {
            for prior in predecessors {
                report.snapshots.push(SnapshotEvidence {
                    subject: "supplied predecessor".into(),
                    rules: initial_rules(evidence),
                });
                let rules = &mut report.snapshots.last_mut().expect("pushed").rules;
                let snapshot = check_prior(
                    self,
                    entry,
                    prior,
                    contracts,
                    rules,
                    &mut report.divergences,
                )?;
                // A dict assignment: a repeated checksum keeps its place.
                match history.iter_mut().find(|(k, _)| *k == snapshot.checksum) {
                    Some((_, slot)) => *slot = snapshot,
                    None => history.push((snapshot.checksum.clone(), snapshot)),
                }
            }
            Ok(())
        });
        match checked {
            Ok(()) => {}
            Err(Stop::Error(mut e)) => {
                // A divergence touched before the raise (in the carrier or
                // an earlier predecessor) means the reference may report here.
                if let FhgmError::Raised {
                    divergences,
                    message_exact,
                    ..
                } = &mut e
                {
                    if !report.divergences.is_empty() {
                        divergences.extend(report.divergences.iter().copied());
                        *message_exact = false;
                    }
                }
                return Err(Halt::Error(e));
            }
            Err(Stop::OutOfMemory(m)) => return Err(Halt::OutOfMemory(m)),
            Err(Stop::Refused(refusal)) if refusal.inventory || !report.snapshots.is_empty() => {
                // Missing evidence, or a supplied snapshot that cannot
                // establish history, never earns a rejection of the carrier.
                room::reserve(
                    || room::FIXED.saturating_add(refusal.message.len().saturating_mul(2)),
                    "report the rejection",
                )
                .map_err(Halt::OutOfMemory)?;
                if !refusal.exact {
                    report.inexact.push("reason");
                }
                report.model = Verdict::NotRun;
                report.rule = Some(refusal.rule.to_owned());
                let status = if refusal.inventory {
                    Verdict::NotRun
                } else {
                    Verdict::Reject
                };
                let target = match report.snapshots.last_mut() {
                    Some(snapshot) => &mut snapshot.rules,
                    None => &mut report.rules,
                };
                if let Some(evidence) = target.get_mut(refusal.rule) {
                    *evidence = RuleEvidence {
                        status,
                        reason: refusal.message.clone(),
                    };
                }
                report.reason = Some(refusal.message);
                self.fhgm_name_base(&mut report, entry, &header);
                return Ok(report);
            }
            Err(Stop::Refused(refusal)) => {
                refuse(&mut report, refusal)?;
                // Even a rejection names the release that judged it.
                if let Ok(row) = base_for(entry, header.get("schema")) {
                    report.base = Some(format!(
                        "{}@{}",
                        row.get("repository").map(text_of).unwrap_or_default(),
                        row.get("ref").map(text_of).unwrap_or_default()
                    ));
                    report.base_sha256 = Some(row.get("sha256").map(text_of).unwrap_or_default());
                }
                report.records = match header.get(MODELS) {
                    Some(Value::Array(models)) => Some(models.len()),
                    _ => None,
                };
                return Ok(report);
            }
        }
        // K1-K5 passed for the carrier and every supplied snapshot.
        room::reserve(
            || pointer_room(&header, &history),
            "check the revision pointers",
        )
        .map_err(Halt::OutOfMemory)?;
        self.fhgm_name_base(&mut report, entry, &header);
        let models = carrier_models(&header);
        report.records = Some(models.len());
        report.history = history.len();
        report.model = Verdict::Pass;
        report.rules.insert(
            "K6".into(),
            RuleEvidence::pass(if !evidence {
                "selected-file revision claims evaluated"
            } else if models.iter().any(|(_, m)| m.get("predecessor").is_some()) {
                "all predecessor claims resolved"
            } else {
                "no predecessor claims"
            }),
        );
        let carrier = Snapshot {
            checksum: py_str(header.get("checksum")),
            header: header.clone(),
            models: models.clone(),
        };
        for (model_id, model) in &models {
            if model.get("predecessor").is_none() {
                continue;
            }
            let (resolvable, detail) = resolve_predecessor(model_id, model, &carrier, &history);
            let verdict = if resolvable {
                "resolvable"
            } else {
                "unresolvable"
            };
            report.pointers.push(Pointer {
                model_id: model_id.clone(),
                verdict: verdict.into(),
                detail: detail.clone(),
            });
            if !resolvable {
                let reason = format!(
                    "Model {} predecessor is {verdict}: {detail}",
                    yaml::py_repr(model_id)
                );
                report.model = Verdict::Reject;
                report.rule = Some("K6".into());
                report.rules.insert(
                    "K6".into(),
                    RuleEvidence {
                        status: Verdict::Reject,
                        reason: reason.clone(),
                    },
                );
                report.reason = Some(reason);
            }
        }
        Ok(report)
    }

    /// The base the citation selects and the declared record count, which
    /// the reference reports even when the model layer did not pass.
    fn fhgm_name_base(&self, report: &mut FhgmReport, entry: &Json, header: &Value) {
        if let Ok(row) = base_for(entry, header.get("schema")) {
            report.base = Some(format!(
                "{}@{}",
                row.get("repository").map(text_of).unwrap_or_default(),
                row.get("ref").map(text_of).unwrap_or_default()
            ));
            report.base_sha256 = Some(row.get("sha256").map(text_of).unwrap_or_default());
        }
        report.records = match header.get(MODELS) {
            Some(Value::Array(models)) => Some(models.len()),
            _ => None,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_index_room_counts_rows_ids_and_the_widest_line() {
        let row = |id: &str| format!("c\ts\tgene\t1\t2\t.\t+\t.\tID={id}\n");
        let none = RowIndex::room(b"##gff-version 3\n#~a: b\n");
        let one = RowIndex::room(row("g1").as_bytes());
        let two = RowIndex::room(format!("{}{}", row("g1"), row("g2")).as_bytes());
        assert!(
            one > none && two - one >= room::PER_ROW,
            "{none} {one} {two}"
        );
        // A long ID is charged its text and its message.
        let long = RowIndex::room(row(&"x".repeat(10_000)).as_bytes());
        assert!(long >= one + 10 * 10_000, "{long}");
        // The widest line's column table, even when it ends the index (it
        // is collected before its width is judged), and nothing after it.
        let wide = format!("{}{}\n{}", row("g1"), "a\t".repeat(100_000), row("g2"));
        let charged = RowIndex::room(wide.as_bytes());
        assert!(
            charged >= 100_001 * std::mem::size_of::<&[u8]>(),
            "{charged}"
        );
        assert!(
            charged < one + 4 * 131_072 * std::mem::size_of::<&[u8]>(),
            "{charged}"
        );
        // Room is reserved only when armed, and only in the module.
        assert!(!room::active());
        let _armed = room::Armed::arm(true);
        assert_eq!(room::active(), crate::combine::room::RESERVED);
    }

    #[test]
    fn uri_follows_rfc3986() {
        for good in [
            "https://example.org/a",
            "urn:isbn:0451450523",
            "https://user@/",
            "https://[::1]/x",
            "https://[v1.x]/",
            "https://example.org:/x",
            "mailto:a@example.org",
            "https:",
            "https://example.org/x\n",
            "https://[1:2:3:4:5:6:7:8]/",
            "https://[::ffff:1.2.3.4]/",
        ] {
            assert!(is_uri(good), "{good}");
        }
        for bad in [
            "not a uri",
            "",
            "https://[zz]/",
            // `rfc3987` takes only a lower-case `v`.
            "https://[V1.x]/",
            "https://example.org/%zz",
            "https://example.org/\u{e9}",
            "https://example.org:x/",
            "//example.org/x",
            "1https://example.org/",
            "https://example.org/#a#b",
            "https://[1:2:3:4:5:6:7:8:9]/",
            "https://[1::2::3]/",
            "https://example.org/x\n\n",
        ] {
            assert!(!is_uri(bad), "{bad}");
        }
    }

    #[test]
    fn gate_and_selection_read_values_as_the_reference_does() {
        for on in ["1", "true", "YES", " on ", "On\u{1f}"] {
            assert!(gate_value_enabled(Some(on)), "{on}");
        }
        for off in ["", "0", "enabled", "2"] {
            assert!(!gate_value_enabled(Some(off)), "{off}");
        }
        assert!(!gate_value_enabled(None));
        assert_eq!(FhgmContract::from_selection(None), Ok(FhgmContract::Native));
        assert_eq!(
            FhgmContract::from_selection(Some(" draft")),
            Ok(FhgmContract::Draft)
        );
        assert_eq!(
            FhgmContract::from_selection(Some("0.2")),
            Err(FhgmError::Lane(
                "unsupported FHGM model contract \"'0.2'\"".into()
            ))
        );
    }
}
