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

// --- working room (Wasm) -------------------------------------------------------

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
mod room {
    use crate::value::Value;
    use std::cell::Cell;

    /// Fixed allowance beside each step (small buffers, the hasher).
    pub(super) const FIXED: usize = crate::combine::room::FIXED;
    /// The first open run's lazy statics: every FHGM contract compiled.
    /// Without this allowance a first run grew linear memory by 768 KiB,
    /// its 512 KiB fixed room included, and fit in 0.71 MiB free (Node, in
    /// 4 KiB steps, never a trap).
    pub(super) const INIT: usize = 1 << 20;
    /// The bundled registry parsed (13 KB of JSON; a closed lane reads it
    /// too): 64 KiB and sixteen bytes a byte of its text.
    pub(super) fn registry_init() -> usize {
        (64 << 10) + 16 * fair_bioheaders_tools_bundles::FHGM_REGISTRY.len()
    }
    /// Per supplied predecessor, for the run's tables: its evidence (six
    /// rules), its history row and its view (a Vec grown by doubling holds
    /// three times its size at once).
    pub(super) const PER_PREDECESSOR: usize = 1024
        + 3 * (std::mem::size_of::<super::SnapshotEvidence>()
            + std::mem::size_of::<(String, super::Snapshot)>()
            + std::mem::size_of::<&[u8]>());
    /// Per node of a value checked against a schema (its JSON copy, the
    /// ordering table of `first_error_by_path_text`), as combine charges a
    /// record's checks.
    pub(super) const PER_CHECK_NODE: usize = crate::combine::room::PER_CHECK_NODE;
    /// Per byte of its text: the JSON copy, and the instance pointers of
    /// the ordering table, which repeat a key once per schema keyword
    /// that looks at it.
    pub(super) const PER_CHECK_TEXT_BYTE: usize = 4;
    /// Per feature row that declares an `ID` (K4): its hash-table slot
    /// (three times, while the table doubles), its key, its row list and
    /// type, and the line's column table.
    pub(super) const PER_ROW: usize = 192;
    /// Per byte of a row's `ID` and type (the key and the type are copied;
    /// the ID is percent-decoded first).
    pub(super) const PER_ROW_TEXT_BYTE: usize = 2;
    /// Per node of a value cloned (a kept snapshot's models, the carrier's
    /// header): its slot in a Vec grown by doubling and its allocation.
    pub(super) const PER_VALUE_NODE: usize = 96;
    /// Per byte of a cloned value's text.
    pub(super) const PER_VALUE_TEXT_BYTE: usize = 2;

    thread_local! {
        static ARMED: Cell<bool> = const { Cell::new(false) };
    }

    /// Room is reserved while this is alive (Wasm only).
    pub(super) struct Armed {
        previous: bool,
    }

    impl Armed {
        pub(super) fn arm(on: bool) -> Armed {
            Armed {
                previous: ARMED.with(|a| a.replace(on && crate::combine::room::RESERVED)),
            }
        }
    }

    impl Drop for Armed {
        fn drop(&mut self) {
            ARMED.with(|a| a.set(self.previous));
        }
    }

    /// Whether room is reserved in this run.
    pub(super) fn active() -> bool {
        ARMED.with(Cell::get)
    }

    /// Reserve `bytes()` and release them at once, when room is armed; the
    /// out-of-memory message when they do not fit.
    pub(super) fn reserve(bytes: impl FnOnce() -> usize, what: &str) -> Result<(), String> {
        if !active() {
            return Ok(());
        }
        let bytes = bytes();
        let mut room = Vec::<u8>::new();
        if room.try_reserve_exact(bytes).is_err() {
            return Err(format!(
                "memory ran out reserving room to {what} ({bytes} bytes) in the FHGM model check; \
                 use a host with more memory"
            ));
        }
        crate::room_mark::reserved(bytes);
        Ok(())
    }

    /// A value's nodes and text (combine's count).
    pub(super) fn size(value: &Value) -> (usize, usize) {
        crate::combine::record_size(value)
    }

    /// At most the size of a Python `repr` (or `str`) of `value`: four
    /// bytes per byte of text (`\x01`), and the separators and quotes of
    /// every node.
    pub(super) fn repr(value: Option<&Value>) -> usize {
        value.map_or(8, |v| {
            let (nodes, text) = size(v);
            text.saturating_mul(4)
                .saturating_add(nodes.saturating_mul(16))
                .saturating_add(64)
        })
    }

    /// The size of `str(value)` (a string's own bytes; another value's
    /// `repr`).
    pub(super) fn text(value: Option<&Value>) -> usize {
        match value {
            Some(Value::String(s)) => s.len(),
            other => repr(other),
        }
    }

    /// The room a clone of `value` takes.
    pub(super) fn clone(value: &Value) -> usize {
        let (nodes, text) = size(value);
        nodes
            .saturating_mul(PER_VALUE_NODE)
            .saturating_add(text.saturating_mul(PER_VALUE_TEXT_BYTE))
    }

    /// The room checking `value` against a schema takes, and when it fails
    /// the schema, the room for its errors too.
    pub(super) fn check(value: &Value, fails: bool) -> usize {
        let (nodes, text) = size(value);
        let base = FIXED
            .saturating_add(nodes.saturating_mul(PER_CHECK_NODE))
            .saturating_add(text.saturating_mul(PER_CHECK_TEXT_BYTE));
        if fails {
            base.saturating_add(crate::combine::schema_room(nodes, text))
        } else {
            base
        }
    }
}

// --- the registry ------------------------------------------------------------

struct Registry {
    json: Json,
}

static REGISTRY: OnceLock<Registry> = OnceLock::new();

fn registry() -> &'static Registry {
    REGISTRY.get_or_init(|| Registry {
        json: serde_json::from_str(fair_bioheaders_tools_bundles::FHGM_REGISTRY)
            .expect("the bundled FHGM registry is valid JSON"),
    })
}

impl Registry {
    fn entry(&self, contract: FhgmContract) -> &Json {
        match contract {
            FhgmContract::Native => &self.json["modelContracts"]["FHGM"],
            FhgmContract::Draft => &self.json["drafts"]["FHGM"],
        }
    }
}

/// This engine's copy of one FHGM lane, as JSON text, for a caller that
/// carries its own copy (the Tools-Python package) to compare before it
/// trusts the engine's verdicts: `{"contract": "native" | "draft",
/// "entry": <the registry entry, verbatim>, "sha256": {<file>: <hex>}}`.
///
/// `entry` is `modelContracts.FHGM` (native) or `drafts.FHGM` (draft) of
/// the bundled registry: the base rows (`ref`, `schemaUrls`, `sha256`,
/// `file`), the contract file rows, provenance and limits. `sha256` holds,
/// for every `file` the entry names (the transport overlay, the record
/// contract and each base), the SHA-256 of the bytes this build carries
/// under that name (`null` when it carries none), whatever the row
/// records. Any difference from the caller's copy (a changed or extra
/// row, a changed overlay) means the engine may judge otherwise. Compare
/// the parsed values: the entry keeps the registry's key order.
pub fn fhgm_bundle_json(contract: FhgmContract) -> &'static str {
    static TEXT: OnceLock<[String; 2]> = OnceLock::new();
    let texts = TEXT.get_or_init(|| {
        [FhgmContract::Native, FhgmContract::Draft].map(|contract| {
            let entry = registry().entry(contract);
            let mut names: Vec<&str> = Vec::new();
            if let Some(files) = entry.get("files").and_then(Json::as_object) {
                names.extend(files.values().filter_map(|r| r.get("file")?.as_str()));
            }
            if let Some(bases) = entry.get("bases").and_then(Json::as_array) {
                names.extend(bases.iter().filter_map(|r| r.get("file")?.as_str()));
            }
            let mut sha256 = serde_json::Map::new();
            for name in names {
                let bytes = fair_bioheaders_tools_bundles::fhgm_file(name).or_else(|| {
                    fair_bioheaders_tools_bundles::schema(
                        name.strip_prefix("schemas/").unwrap_or(name),
                    )
                });
                sha256.insert(
                    name.to_owned(),
                    bytes.map_or(Json::Null, |b| Json::String(hex_sha256(b))),
                );
            }
            let label = match contract {
                FhgmContract::Native => "native",
                FhgmContract::Draft => "draft",
            };
            let mut out = serde_json::Map::new();
            out.insert("contract".into(), Json::String(label.into()));
            out.insert("entry".into(), entry.clone());
            out.insert("sha256".into(), Json::Object(sha256));
            serde_json::to_string(&Json::Object(out)).expect("JSON values serialise")
        })
    });
    match contract {
        FhgmContract::Native => &texts[0],
        FhgmContract::Draft => &texts[1],
    }
}

fn hex_sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn text_of(value: &Json) -> String {
    match value {
        Json::String(s) => s.clone(),
        Json::Null => "None".into(),
        other => other.to_string(),
    }
}

/// The selected entry, after the reference's provenance check of a native row.
fn active_entry(contract: FhgmContract) -> Result<&'static Json, FhgmError> {
    let entry = registry().entry(contract);
    if contract == FhgmContract::Native
        && (entry.get("modelContractVersion").and_then(Json::as_str) != Some("0.1")
            || entry.get("status").and_then(Json::as_str) != Some("released"))
    {
        return Err(FhgmError::Lane(
            "invalid bundled FHGM native model provenance".into(),
        ));
    }
    Ok(entry)
}

fn lane_label(contract: FhgmContract) -> &'static str {
    match contract {
        FhgmContract::Native => "FHGM model 0.1",
        FhgmContract::Draft => "FHGM draft lane",
    }
}

/// The reference's `draft_warning()`: the selected contract's disclosure.
fn disclosure(entry: &Json) -> Option<String> {
    let rows = entry.get("files").and_then(Json::as_object);
    if entry.get("status").and_then(Json::as_str) == Some("released") {
        let record = rows.and_then(|r| r.get("record"));
        let field = |v: Option<&Json>, key: &str| {
            v.and_then(|v| v.get(key))
                .map(text_of)
                .unwrap_or_else(|| "None".into())
        };
        return Some(format!(
            "native FHGM model contract 0.1; {}; release {} commit {}, sha256 {}; implementation opt-in via \
             {DRAFT_ENV}; model validation is separate from feature syntax and biology",
            field(Some(entry), "identifier"),
            field(Some(entry), "release"),
            field(record, "revision"),
            field(record, "sha256"),
        ));
    }
    let mut kinds: Vec<(&String, &Json)> = rows.map(|r| r.iter().collect()).unwrap_or_default();
    kinds.sort_by(|a, b| a.0.cmp(b.0));
    let parts: Vec<String> = kinds
        .iter()
        .filter_map(|(kind, row)| {
            let revision = row
                .get("revision")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())?;
            let sha = row
                .get("sha256")
                .and_then(Json::as_str)
                .filter(|s| !s.is_empty())?;
            Some(format!(
                "{kind} commit {revision}, sha256 {sha} of those bytes"
            ))
        })
        .collect();
    if parts.is_empty() {
        return None;
    }
    let tail = entry
        .get("suite")
        .and_then(|s| s.get("revision"))
        .and_then(Json::as_str)
        .filter(|s| !s.is_empty())
        .map(|r| format!("; its suite is pinned apart from it at commit {r}"))
        .unwrap_or_default();
    Some(format!(
        "{MODELS} records were read against the bundled FHGM draft contract ({}{tail}) - development bytes, \
         distinct from the published native contract, opt-in via {DRAFT_ENV} (see docs/FHGM-DRAFT-LANE.md)",
        parts.join("; ")
    ))
}

/// The reference's `_warn_draft`: the historical replay's warning, or none.
fn draft_warning(entry: &Json) -> Option<String> {
    if entry.get("status").and_then(Json::as_str) == Some("released") {
        return None;
    }
    let files = entry.get("files");
    let revision = |kind: &str| {
        files
            .and_then(|f| f.get(kind))
            .and_then(|r| r.get("revision"))
            .map(text_of)
            .unwrap_or_else(|| "None".into())
    };
    let checker = entry.get("suite").and_then(|s| s.get("checker"));
    let checker_field = |key: &str| {
        checker
            .and_then(|c| c.get(key))
            .map(text_of)
            .unwrap_or_else(|| "None".into())
    };
    Some(format!(
        "Historical FHGM V7 replay reads the owning development snapshot on {REPOSITORY} (record contract commit \
         {}, transport overlay commit {}); this snapshot has no release-form identity and is distinct from \
         native0.1; checker semantics are matched to commit {} (sha256 {}); historical replay is not published \
         native selection (FAIR-bioHeaders-Tools#135)",
        revision("record"),
        revision("transport"),
        checker_field("revision"),
        checker_field("sha256"),
    ))
}

fn contract_identity(entry: &Json) -> Json {
    let mut out = serde_json::Map::new();
    for key in ["status", "modelContractVersion", "identifier", "release"] {
        out.insert(key.into(), entry.get(key).cloned().unwrap_or(Json::Null));
    }
    out.insert(
        "record".into(),
        entry
            .get("files")
            .and_then(|f| f.get("record"))
            .cloned()
            .unwrap_or(Json::Null),
    );
    Json::Object(out)
}

/// The compiled validator of one pinned FHGM contract, digest-checked.
fn pinned(entry: &Json, kind: &str) -> Result<(&'static Validator, &'static Json), FhgmError> {
    let row = entry.get("files").and_then(|f| f.get(kind));
    let Some(name) = row.and_then(|r| r.get("file")).and_then(Json::as_str) else {
        return Err(FhgmError::Lane(format!(
            "schemas/bundled.json carries no selected FHGM artifact row for {}",
            yaml::py_repr(kind)
        )));
    };
    let compiled = compiled_contract(name)?;
    let recorded = row.and_then(|r| r.get("sha256")).and_then(Json::as_str);
    if recorded != Some(compiled.2.as_str()) {
        return Err(FhgmError::Lane(format!(
            "the bundled FHGM {kind} bytes do not match their recorded digest"
        )));
    }
    Ok((&compiled.0, &compiled.1))
}

type Compiled = (Validator, Json, String);

type CompiledContracts = BTreeMap<&'static str, Result<Compiled, String>>;

/// Every bundled FHGM contract, compiled on first use.
static CONTRACTS: OnceLock<CompiledContracts> = OnceLock::new();

fn compiled_contract(name: &str) -> Result<&'static Compiled, FhgmError> {
    let all = CONTRACTS.get_or_init(|| {
        fair_bioheaders_tools_bundles::FHGM_FILES
            .iter()
            .map(|(file, bytes)| {
                let compiled = serde_json::from_slice::<Json>(bytes)
                    .map_err(|e| e.to_string())
                    .and_then(|json| {
                        contract_validator_options()
                            .build(&json)
                            .map(|v| (v, json, hex_sha256(bytes)))
                            .map_err(|e| e.to_string())
                    });
                (*file, compiled)
            })
            .collect()
    });
    match all.get(name) {
        Some(Ok(compiled)) => Ok(compiled),
        Some(Err(e)) => Err(FhgmError::Engine(EngineError::Internal {
            message: format!("{name}: {e}"),
        })),
        None => Err(FhgmError::Lane(format!(
            "schemas/bundled.json names FHGM bytes {name} this build does not bundle"
        ))),
    }
}

/// The reference's `draft_validator`: the header contracts' corrected
/// `pattern` and `date`, plus `format: uri` by RFC 3986 `URI` as the
/// reference's environment checks it ([`is_uri`]).
fn contract_validator_options() -> jsonschema::ValidationOptions<'static> {
    schema::validator_options().with_format("uri", is_uri)
}

// --- `format: uri` -------------------------------------------------------------

/// `format: uri` as the reference checks it: `rfc3987.parse(value,
/// rule="URI")`, the RFC 3986 `URI` production (`scheme ":" hier-part [ "?"
/// query ] [ "#" fragment ]`, ASCII only). `rfc3987` anchors its pattern
/// with Python's `$`, which also matches before one final line feed, so a
/// value ending in `\n` is checked without it.
pub fn is_uri(value: &str) -> bool {
    let value = value.strip_suffix('\n').unwrap_or(value);
    uri::uri(value.as_bytes())
}

mod uri {
    fn unreserved(c: u8) -> bool {
        c.is_ascii_alphanumeric() || matches!(c, b'-' | b'.' | b'_' | b'~')
    }

    fn sub_delim(c: u8) -> bool {
        matches!(
            c,
            b'!' | b'$' | b'&' | b'\'' | b'(' | b')' | b'*' | b'+' | b',' | b';' | b'='
        )
    }

    /// `*( allowed / pct-encoded )` over all of `s`.
    fn run(s: &[u8], allowed: impl Fn(u8) -> bool) -> bool {
        let mut i = 0;
        while i < s.len() {
            if s[i] == b'%' {
                if i + 2 < s.len() && s[i + 1].is_ascii_hexdigit() && s[i + 2].is_ascii_hexdigit() {
                    i += 3;
                    continue;
                }
                return false;
            }
            if !allowed(s[i]) {
                return false;
            }
            i += 1;
        }
        true
    }

    fn pchar(c: u8) -> bool {
        unreserved(c) || sub_delim(c) || c == b':' || c == b'@'
    }

    fn h16(s: &[u8]) -> bool {
        (1..=4).contains(&s.len()) && s.iter().all(u8::is_ascii_hexdigit)
    }

    fn dec_octet(s: &[u8]) -> bool {
        // `25[0-5]|2[0-4][0-9]|[01]?[0-9][0-9]?`
        match s {
            [a] => a.is_ascii_digit(),
            [a, b] => (a.is_ascii_digit()) && b.is_ascii_digit(),
            [a, b, c] => {
                c.is_ascii_digit()
                    && b.is_ascii_digit()
                    && match a {
                        b'0' | b'1' => true,
                        b'2' => *b < b'5' || (*b == b'5' && *c <= b'5'),
                        _ => false,
                    }
            }
            _ => false,
        }
    }

    fn ipv4(s: &[u8]) -> bool {
        let parts: Vec<&[u8]> = s.split(|&c| c == b'.').collect();
        parts.len() == 4 && parts.iter().all(|p| dec_octet(p))
    }

    fn ls32_groups(groups: &[&[u8]]) -> Option<usize> {
        // The number of 16-bit pieces a valid tail occupies, or None.
        match groups {
            [] => None,
            [last] if ipv4(last) => Some(2),
            [_] => None,
            _ => {
                let (last, rest) = groups.split_last().unwrap();
                if ipv4(last) && rest.iter().all(|g| h16(g)) {
                    Some(rest.len() + 2)
                } else if groups.iter().all(|g| h16(g)) {
                    Some(groups.len())
                } else {
                    None
                }
            }
        }
    }

    fn ipv6(s: &[u8]) -> bool {
        let text = s;
        let double = text.windows(2).position(|w| w == b"::");
        let split = |part: &[u8]| -> Vec<Vec<u8>> {
            if part.is_empty() {
                Vec::new()
            } else {
                part.split(|&c| c == b':').map(<[u8]>::to_vec).collect()
            }
        };
        match double {
            None => {
                let groups = split(text);
                let refs: Vec<&[u8]> = groups.iter().map(Vec::as_slice).collect();
                refs.len() >= 2 && ls32_groups(&refs) == Some(8)
            }
            Some(at) => {
                let (left, right) = (&text[..at], &text[at + 2..]);
                if right.windows(2).any(|w| w == b"::") {
                    return false;
                }
                let left = split(left);
                if left.iter().any(|g| !h16(g)) {
                    return false;
                }
                let right = split(right);
                let rrefs: Vec<&[u8]> = right.iter().map(Vec::as_slice).collect();
                let right_pieces = if rrefs.is_empty() {
                    Some(0)
                } else if rrefs.len() == 1 && !rrefs[0].contains(&b'.') {
                    h16(rrefs[0]).then_some(1)
                } else {
                    ls32_groups(&rrefs)
                };
                match right_pieces {
                    // `::` stands for at least one piece.
                    Some(r) => left.len() + r <= 7,
                    None => false,
                }
            }
        }
    }

    fn ipvfuture(s: &[u8]) -> bool {
        // `v HEXDIG+ "." ( unreserved / sub-delims / ":" )+`
        let Some(rest) = s.strip_prefix(b"v") else {
            return false;
        };
        let Some(dot) = rest.iter().position(|&c| c == b'.') else {
            return false;
        };
        let (hex, tail) = (&rest[..dot], &rest[dot + 1..]);
        !hex.is_empty()
            && hex.iter().all(u8::is_ascii_hexdigit)
            && !tail.is_empty()
            && tail
                .iter()
                .all(|&c| unreserved(c) || sub_delim(c) || c == b':')
    }

    fn authority(s: &[u8]) -> bool {
        // `[ userinfo "@" ] host [ ":" port ]`; userinfo has no `@`.
        let (userinfo, hostport) = match s.iter().position(|&c| c == b'@') {
            Some(at) => (Some(&s[..at]), &s[at + 1..]),
            None => (None, s),
        };
        if let Some(userinfo) = userinfo {
            if !run(userinfo, |c| unreserved(c) || sub_delim(c) || c == b':') {
                return false;
            }
        }
        let (host, port) = if hostport.first() == Some(&b'[') {
            let Some(close) = hostport.iter().position(|&c| c == b']') else {
                return false;
            };
            let literal = &hostport[1..close];
            if !(ipv6(literal) || ipvfuture(literal)) {
                return false;
            }
            (None, &hostport[close + 1..])
        } else {
            match hostport.iter().position(|&c| c == b':') {
                Some(colon) => (Some(&hostport[..colon]), &hostport[colon..]),
                None => (Some(hostport), &hostport[hostport.len()..]),
            }
        };
        if let Some(host) = host {
            // reg-name (an IPv4 address is also a reg-name).
            if !run(host, |c| unreserved(c) || sub_delim(c)) {
                return false;
            }
        }
        match port {
            [] => true,
            [b':', digits @ ..] => digits.iter().all(u8::is_ascii_digit),
            _ => false,
        }
    }

    fn path_abempty(s: &[u8]) -> bool {
        s.is_empty() || (s[0] == b'/' && run(s, |c| pchar(c) || c == b'/'))
    }

    /// RFC 3986 `URI`.
    pub(super) fn uri(s: &[u8]) -> bool {
        let Some(colon) = s.iter().position(|&c| c == b':') else {
            return false;
        };
        let scheme = &s[..colon];
        if !(scheme.first().is_some_and(u8::is_ascii_alphabetic)
            && scheme
                .iter()
                .all(|&c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'-' | b'.')))
        {
            return false;
        }
        let rest = &s[colon + 1..];
        let (rest, fragment) = match rest.iter().position(|&c| c == b'#') {
            Some(hash) => (&rest[..hash], Some(&rest[hash + 1..])),
            None => (rest, None),
        };
        let (hier, query) = match rest.iter().position(|&c| c == b'?') {
            Some(q) => (&rest[..q], Some(&rest[q + 1..])),
            None => (rest, None),
        };
        let tail_ok =
            |t: Option<&[u8]>| t.is_none_or(|t| run(t, |c| pchar(c) || c == b'/' || c == b'?'));
        if !tail_ok(query) || !tail_ok(fragment) {
            return false;
        }
        if let Some(after) = hier.strip_prefix(b"//") {
            let end = after.iter().position(|&c| c == b'/').unwrap_or(after.len());
            authority(&after[..end]) && path_abempty(&after[end..])
        } else {
            // path-absolute, path-rootless or path-empty: segments of pchar;
            // path-absolute's first segment is non-empty (`//` is authority).
            run(hier, |c| pchar(c) || c == b'/')
        }
    }
}

// --- reading a snapshot ------------------------------------------------------------

/// Python `str.strip()` white space.
fn py_space(c: char) -> bool {
    matches!(c, '\u{1c}'..='\u{1f}' | '\u{85}') || c.is_whitespace()
}

fn py_strip(text: &str) -> &str {
    text.trim_matches(py_space)
}

/// `repr()` of a `str`: the reference shows a refused selection with it.
fn py_repr_of_repr(text: &str) -> String {
    yaml::py_repr(&yaml::py_repr(text))
}

/// `shown(value)`: `repr` of a decoded header value (`None` when absent).
fn shown(value: Option<&Value>) -> String {
    match value {
        None => "None".into(),
        Some(v) => schema::py_value_repr(v),
    }
}

/// `parse_snapshot`: the header document of the carrier's exact bytes.
/// Why a header document could not be loaded.
enum HeaderFailure {
    /// The reference raises (`header_text`'s `ValueError` or
    /// `UnicodeDecodeError`), or an engine limit.
    Raise(FhgmError),
    /// PyYAML refuses it: the message (the reference's when `exact`) and the
    /// PyYAML class where the engine's failure identifies it.
    Yaml {
        message: String,
        exact: bool,
        class: &'static str,
    },
    /// The document is not a mapping.
    NotObject,
    /// With the run's room armed, the YAML reader's check of a flow
    /// collection could not grow its tables (Tools#336): the message.
    OutOfMemory(String),
}

/// Frame the carrier's exact bytes (no decompression, as the reference's
/// library reads them): its header lines and its checksum scan, or the
/// framing `ValueError` the reference raises. The header limits are the
/// reader's, `in_memory_decompressed_bytes` included, so the first one
/// crossed is reported as verify reports it (Tools#319).
fn frame(engine: &Engine, data: &[u8]) -> Result<(Vec<Vec<u8>>, crate::checksum::Scan), FhgmError> {
    let mut framer = Framer::new(
        Kind::Gff3,
        engine.limit(LimitKind::HeaderBytes).unwrap_or(u64::MAX),
        engine.limit(LimitKind::HeaderLines).unwrap_or(u64::MAX),
    )
    .with_memory_limit(
        engine
            .limit(LimitKind::InMemoryDecompressedBytes)
            .unwrap_or(u64::MAX),
    );
    let mut lines: Vec<Vec<u8>> = Vec::new();
    let mut scan = crate::checksum::Scan::new(Kind::Gff3);
    let mut collect = |part: Part<'_>| {
        if let Part::Header(line, _) = part {
            lines.push(line.to_vec());
        }
        scan.part(&part);
    };
    let framed = framer
        .push(Some(data), &mut collect)
        .and_then(|()| framer.push(None, &mut collect));
    if let Err(e) = framed {
        let diagnostic = Diagnostic::new(e.code, e.message.clone());
        if diagnostic.code.starts_with("LIMIT.") {
            return Err(FhgmError::Limit(Box::new(diagnostic)));
        }
        return Err(FhgmError::Raised {
            python_type: "ValueError".into(),
            message: e.message,
            message_exact: true,
            divergences: Vec::new(),
        });
    }
    scan.finish();
    Ok((lines, scan))
}

/// `load_yaml("\n".join(header_text(line) ...))`. The reference reads NaN
/// and infinities here (no R13 check), and so does the engine.
fn load_header(engine: &Engine, lines: &[Vec<u8>]) -> Result<Value, HeaderFailure> {
    let mut texts = Vec::with_capacity(lines.len());
    for line in lines {
        match crate::header_report::header_text(line, Kind::Gff3.prefix()) {
            Ok(text) => texts.push(text),
            Err(message) => {
                let python_type = if message.starts_with("'utf-8' codec") {
                    "UnicodeDecodeError"
                } else {
                    "ValueError"
                };
                return Err(HeaderFailure::Raise(FhgmError::Raised {
                    python_type: python_type.into(),
                    message,
                    message_exact: true,
                    divergences: Vec::new(),
                }));
            }
        }
    }
    let text = texts.join("\n");
    if let Some((position, c)) = yaml::pyyaml_unprintable(&text) {
        return Err(HeaderFailure::Yaml {
            message: format!(
                "unacceptable character #x{:04x}: special characters are not allowed\n  in \"<unicode string>\", position {position}",
                u32::from(c)
            ),
            exact: true,
            class: "ReaderError",
        });
    }
    // The reader's check of a flow collection holds tables that grow with
    // every item, past `yaml_nodes` too, which the header's room (charged by
    // nodes up to that limit) does not cover: with the run's room armed they
    // grow fallibly, and running out is the run's out-of-memory error
    // (Tools#336).
    let flow_room = room::active().then(crate::combine::room::SchemaRoom::arm);
    let loaded = yaml::load(&text, engine.yaml_limits());
    if let Some(bytes) = flow_room.as_ref().and_then(|r| r.fault()) {
        return Err(HeaderFailure::OutOfMemory(format!(
            "memory ran out reserving room to read a header ({bytes} bytes) in the FHGM model \
             check; use a host with more memory"
        )));
    }
    drop(flow_room);
    let loaded = match loaded {
        Ok(loaded) => loaded,
        Err(e) => {
            if crate::diagnostics::entry(e.code).code.starts_with("LIMIT.") {
                return Err(HeaderFailure::Raise(FhgmError::Limit(Box::new(
                    Diagnostic::new(e.code, e.message),
                ))));
            }
            // Includes a non-string key, which PyYAML reads.
            let class = crate::header_report::pyyaml_class(e.code, &e.message);
            return Err(HeaderFailure::Yaml {
                message: e.message,
                exact: false,
                class,
            });
        }
    };
    if loaded.non_finite.is_some()
        || loaded
            .value
            .as_ref()
            .is_some_and(Value::has_python_number_difference)
    {
        PYTHON_NUMBER_READ.with(|read| read.set(true));
    }
    match loaded.value {
        Some(value @ Value::Object(_)) => Ok(value),
        _ => Err(HeaderFailure::NotObject),
    }
}

/// `parse_snapshot` for the carrier: framing and line decoding raise; a
/// YAML or non-object header is a B1 refusal.
fn parse_snapshot(engine: &Engine, data: &[u8]) -> Result<(Value, crate::checksum::Scan), Stop> {
    read_room(engine, data, "read the carrier's header")?;
    let (lines, scan) = frame(engine, data)?;
    match load_header(engine, &lines) {
        Ok(header) => Ok((header, scan)),
        Err(HeaderFailure::Raise(e)) => Err(Stop::Error(e)),
        Err(HeaderFailure::Yaml { message, exact, .. }) => Err(Stop::Refused(Refusal {
            rule: "B1",
            message: format!("the FHGFF3 header cannot be read: {message}"),
            exact,
            inventory: false,
        })),
        Err(HeaderFailure::NotObject) => Err(Stop::Refused(Refusal::new(
            "B1",
            "the FHGFF3 header metadata must be an object".into(),
        ))),
        Err(HeaderFailure::OutOfMemory(m)) => Err(Stop::OutOfMemory(m)),
    }
}

/// `released_verdict`: the header layer by shared header selection.
fn released_verdict(engine: &Engine, header: &Value) -> Verdict {
    let Choice::Selected {
        header_type, file, ..
    } = engine.selector().select_record(header)
    else {
        return Verdict::Reject;
    };
    if header_type != "FHGFF3" {
        return Verdict::Reject;
    }
    match engine.schemas().compiled(&file) {
        Some((validator, _)) if validator.is_valid(&header.to_json()) => Verdict::Pass,
        _ => Verdict::Reject,
    }
}

/// The registered base row a citation selects (K1).
fn base_for<'r>(entry: &'r Json, cited: Option<&Value>) -> Result<&'r Json, Stop> {
    let bases = entry
        .get("bases")
        .and_then(Json::as_array)
        .filter(|b| !b.is_empty())
        .ok_or_else(|| {
            FhgmError::Lane(
                "schemas/bundled.json records no FHGM base registry, so the lane cannot say which released \
                 FHGFF3 bytes judge a carrier"
                    .into(),
            )
        })?;
    let Some(Value::String(cited)) = cited else {
        return Err(Stop::Refused(Refusal::new(
            "K1",
            "the carrier states no schema URL, so no FHGFF3 base release can be selected; a carrier must cite \
             the released fhgff3.json it follows"
                .into(),
        )));
    };
    let matches: Vec<&Json> = bases
        .iter()
        .filter(|row| {
            row.get("schemaUrls")
                .and_then(Json::as_array)
                .is_some_and(|urls| urls.iter().any(|u| u.as_str() == Some(cited.as_str())))
        })
        .collect();
    if matches.len() != 1 {
        let mut refs: Vec<String> = bases
            .iter()
            .map(|row| row.get("ref").map(text_of).unwrap_or_default())
            .collect();
        refs.sort();
        return Err(Stop::Refused(Refusal::new(
            "K1",
            format!(
                "the carrier cites schema {}, which no registered FHGFF3 base release answers to; the registered \
                 bases are {}",
                yaml::py_repr(cited),
                refs.join(", ")
            ),
        )));
    }
    Ok(matches[0])
}

/// The compiled base schema a registry row names, digest-checked.
fn base_validator<'e>(
    engine: &'e Engine,
    row: &Json,
) -> Result<(&'e Validator, &'e Json), FhgmError> {
    let file = row.get("file").and_then(Json::as_str).unwrap_or_default();
    let name = file.strip_prefix("schemas/").unwrap_or(file);
    let recorded = row
        .get("sha256")
        .map(text_of)
        .unwrap_or_else(|| "None".into());
    let bytes = fair_bioheaders_tools_bundles::schema(name).ok_or_else(|| {
        FhgmError::Lane(format!(
            "the FHGM base registry names {file}, which this build does not bundle"
        ))
    })?;
    let actual = hex_sha256(bytes);
    if actual != recorded {
        return Err(FhgmError::Lane(format!(
            "the bundled FHGFF3 base {file} has sha256 {actual}, not the {recorded} the FHGM base registry records \
             for {}: these are not the bytes that release names",
            row.get("ref").map(text_of).unwrap_or_else(|| "None".into())
        )));
    }
    engine.schemas().compiled(name).ok_or_else(|| {
        FhgmError::Engine(EngineError::Internal {
            message: format!("no compiled bundled schema {name}"),
        })
    })
}

fn first_error(
    validator: &Validator,
    root: &Json,
    instance: &Value,
) -> Option<(String, String, bool)> {
    schema::first_error_by_path_text(validator, root, instance)
}

/// [`first_error`], with room for the check reserved first (see [`room`]):
/// by the value's nodes and text, and more when it fails the schema. `what`
/// names the step in the out-of-memory message, built only when room is
/// armed. A value the validator accepts has no first error, so with room
/// armed it is validated once (a failing one twice: to know its room, then
/// for its errors); the result is the same either way.
fn checked_first_error(
    validator: &Validator,
    root: &Json,
    instance: &Value,
    what: &dyn Fn() -> String,
) -> Result<Option<(String, String, bool)>, Stop> {
    if room::active() {
        let what = what();
        room::reserve(|| room::check(instance, false), &what).map_err(Stop::OutOfMemory)?;
        if validator.is_valid(&instance.to_json()) {
            return Ok(None);
        }
        room::reserve(|| room::check(instance, true), &what).map_err(Stop::OutOfMemory)?;
    }
    Ok(first_error(validator, root, instance))
}

/// Room for reading a snapshot's header from its exact bytes (see
/// [`room`]).
fn read_room(engine: &Engine, data: &[u8], what: &str) -> Result<(), Stop> {
    room::reserve(|| engine.plain_header_room(Kind::Gff3, data), what).map_err(Stop::OutOfMemory)
}

/// Room for computing a snapshot's checksum (its checksum line read again)
/// and for the message that shows the stated one.
fn checksum_room(scan: &crate::checksum::Scan, header: &Value) -> usize {
    let line = scan.checksum_line().map_or(0, |(line, _)| line.len());
    room::FIXED
        .saturating_add(line.saturating_mul(crate::combine::room::PER_METADATA_BYTE))
        .saturating_add(room::repr(header.get("checksum")).saturating_mul(3))
}

/// The records of `header`, for the room their checks and clones take.
fn models_of(header: &Value) -> &[Value] {
    match header.get(MODELS) {
        Some(Value::Array(models)) => models,
        _ => &[],
    }
}

/// Room for [`carrier_models`] of `header`: each record cloned, with its
/// identity.
fn models_room(header: &Value) -> usize {
    models_of(header).iter().fold(
        3 * std::mem::size_of::<(String, Value)>() * models_of(header).len(),
        |a, model| {
            a.saturating_add(room::clone(model))
                .saturating_add(64)
                .saturating_add(room::text(model.get("modelId")))
        },
    )
}

/// The text of a header's genome link (`assembly_keys`), at most.
fn link_room(header: &Value) -> usize {
    room::repr(header.get("genomeReference")).saturating_add(room::repr(header.get("derivedFrom")))
}

/// `SequenceScan.checksum()` over the framed bytes, once the header is read.
fn file_checksum(
    engine: &Engine,
    scan: &crate::checksum::Scan,
    header: &Value,
) -> Result<String, String> {
    crate::header_report::scan_checksum(engine, scan, Kind::Gff3.prefix(), header)
}

/// The selected transport overlay and record contract.
#[derive(Clone, Copy)]
struct Contracts<'a> {
    transport: (&'a Validator, &'a Json),
    record: (&'a Validator, &'a Json),
}

/// K1–K5 over one snapshot (`check_snapshot`); `checksum` is the digest
/// its bytes produce.
fn check_snapshot(
    engine: &Engine,
    entry: &Json,
    data: &[u8],
    header: &Value,
    contracts: Contracts<'_>,
    checksum: &str,
    rules: &mut BTreeMap<String, RuleEvidence>,
) -> Result<(), Stop> {
    // The K1 and B1 messages show the cited schema and the stated checksum.
    room::reserve(
        || {
            room::FIXED.saturating_add(
                room::repr(header.get("schema"))
                    .saturating_add(room::repr(header.get("checksum")))
                    .saturating_mul(3),
            )
        },
        "select the base",
    )
    .map_err(Stop::OutOfMemory)?;
    let evidence = rules.contains_key("B1");
    let row = base_for(entry, header.get("schema")).map_err(|mut stop| {
        if let (true, Stop::Refused(refusal)) = (evidence, &mut stop) {
            refusal.rule = "B1";
        }
        stop
    })?;
    let (validator, root) = base_validator(engine, row)?;
    if let Some((path, message, exact)) = checked_first_error(validator, root, header, &|| {
        "check the header against its base".to_owned()
    })? {
        return Err(Stop::Refused(Refusal {
            rule: "B1",
            message: format!(
                "the carrier does not satisfy the released FHGFF3 base it cites ({}): {path}: {message}",
                row.get("ref").map(text_of).unwrap_or_default()
            ),
            exact,
            inventory: false,
        }));
    }
    let check_checksum = || {
        // The B1 boundary: no model verdict over bytes whose digest is stale.
        if header.get("checksum").and_then(Value::as_str) != Some(checksum) {
            return Err(Stop::Refused(Refusal::new(
                "B1",
                format!(
                    "File checksum mismatch: the header states {} and these bytes produce {}",
                    shown(header.get("checksum")),
                    yaml::py_repr(checksum)
                ),
            )));
        }
        Ok(())
    };
    if evidence {
        check_checksum()?;
        rules.insert(
            "B1".into(),
            RuleEvidence::pass("cited base and checksum verified"),
        );
    }
    if let Some((path, message, exact)) = checked_first_error(
        contracts.transport.0,
        contracts.transport.1,
        header,
        &|| "check the transport overlay".to_owned(),
    )? {
        return Err(Stop::Refused(Refusal {
            rule: "K1",
            message: format!(
                "the carrier does not satisfy the FHGM transport overlay: {path}: {message}"
            ),
            exact,
            inventory: false,
        }));
    }
    rules.insert("K1".into(), RuleEvidence::pass("transport evaluated"));
    if !evidence {
        check_checksum()?;
    }
    let models = match header.get(MODELS) {
        None => {
            return Err(Stop::Refused(Refusal::new(
                "K1",
                format!("the carrier carries no {MODELS} key, so there is no FHGM snapshot"),
            )));
        }
        Some(Value::Array(models)) => models,
        Some(_) => {
            return Err(Stop::Refused(Refusal::new(
                "K1",
                format!("{MODELS} must be an array of model records"),
            )));
        }
    };
    // Preserve the first failing rule while collecting independent evidence.
    // Engine errors always propagate, even after a predicate rejected.
    let mut first = None;
    let mut record = |key: &str, reason: &str, result: Result<(), Stop>| -> Result<(), Stop> {
        let outcome = match result {
            Ok(()) => RuleEvidence::pass(reason),
            Err(Stop::Refused(r)) if evidence => {
                let status = if r.inventory {
                    Verdict::NotRun
                } else {
                    Verdict::Reject
                };
                room::reserve(
                    || room::FIXED.saturating_add(r.message.len()),
                    "retain rule evidence",
                )
                .map_err(Stop::OutOfMemory)?;
                let outcome = RuleEvidence {
                    status,
                    reason: r.message.clone(),
                };
                if first
                    .as_ref()
                    .is_none_or(|old: &Refusal| old.inventory && !r.inventory)
                {
                    first = Some(r);
                }
                outcome
            }
            Err(stop) => return Err(stop),
        };
        rules.insert(key.into(), outcome);
        Ok(())
    };
    record(
        "K2",
        "all record shapes evaluated",
        (|| {
            for (position, model) in models.iter().enumerate() {
                if let Some((path, message, exact)) =
                    checked_first_error(contracts.record.0, contracts.record.1, model, &|| {
                        format!("check model record {position}")
                    })?
                {
                    return Err(Stop::Refused(Refusal {
                        rule: "K2",
                        message: format!(
                            "model record {position} is invalid under draft contract v0.1: {path}: {message}"
                        ),
                        exact,
                        inventory: false,
                    }));
                }
            }
            Ok(())
        })(),
    )?;
    // K3: each identity, its NFC key and its spellings.
    room::reserve(
        || {
            models.iter().fold(room::FIXED, |a, model| {
                a.saturating_add(192)
                    .saturating_add(room::text(model.get("modelId")).saturating_mul(6))
            })
        },
        "check the model identities",
    )
    .map_err(Stop::OutOfMemory)?;
    // A missing ID cannot hide duplicates among the other records or
    // produce a spurious duplicate "None". Only complete inputs earn a pass.
    let usable = |model: &Value, key: &str| {
        model
            .get(key)
            .and_then(Value::as_str)
            .is_some_and(|id| !id.is_empty())
    };
    let identities = check_unique_ids(models.iter().filter(|m| usable(m, "modelId")));
    if identities.is_err() || models.iter().all(|m| usable(m, "modelId")) {
        record("K3", "all model identities evaluated", identities)?;
    }
    // K4 and K5: the inventory, the messages that show a record's
    // identity and target, and the genome links compared.
    room::reserve(
        || {
            let records = models.iter().fold(0usize, |a, model| {
                a.max(
                    room::text(model.get("modelId"))
                        .saturating_add(room::text(model.get("featureId")))
                        .saturating_mul(4)
                        .saturating_add(room::repr(model.get("reference")).saturating_mul(2)),
                )
            });
            room::FIXED
                .saturating_add(RowIndex::room(data))
                .saturating_add(records.saturating_mul(3))
                .saturating_add(link_room(header).saturating_mul(2))
        },
        "index the feature rows",
    )
    .map_err(Stop::OutOfMemory)?;
    if models.iter().any(|m| usable(m, "featureId")) {
        let targets = RowIndex::new(data).and_then(|inventory| {
            models
                .iter()
                .filter(|m| usable(m, "featureId"))
                .try_for_each(|m| {
                    if !evidence {
                        // Legacy reports marked Unicode table use even on successful
                        // K4 checks. Preserve that observable fallback signal without
                        // building diagnostic strings. K5 sees the same model IDs.
                        for key in ["modelId", "featureId"] {
                            if let Some(id) = m.get(key).and_then(Value::as_str) {
                                yaml::py_repr_len(id);
                            }
                        }
                    }
                    check_target(m, &inventory)
                })
        });
        if targets.is_err() || models.iter().all(|m| usable(m, "featureId")) {
            record("K4", "complete inventory evaluated", targets)?;
        }
    }
    let file_keys = assembly_keys(header);
    record(
        "K5",
        "all references compared",
        models
            .iter()
            .try_for_each(|m| check_reference(m, &file_keys)),
    )?;
    match first {
        Some(r) => Err(Stop::Refused(r)),
        None => Ok(()),
    }
}

/// `str(value)` of a decoded record or header value.
fn py_str(value: Option<&Value>) -> String {
    crate::header_report::py_str(value)
}

/// K3 (deviation D4): one NFC-normalised `modelId` per snapshot. Groups are
/// visited in first-occurrence order, as the reference's dict is. NFC
/// follows current Unicode data (`unicode-normalization`), deliberately: a
/// reference on older `unicodedata` may keep apart a pair that newer
/// decompositions or combining classes make one ID.
fn check_unique_ids<'a>(models: impl Iterator<Item = &'a Value>) -> Result<(), Stop> {
    use unicode_normalization::UnicodeNormalization;
    let mut seen: Vec<(String, Vec<String>)> = Vec::new();
    for model in models {
        let id = py_str(model.get("modelId"));
        let key: String = id.nfc().collect();
        match seen.iter_mut().find(|(k, _)| *k == key) {
            Some((_, ids)) => ids.push(id),
            None => seen.push((key, vec![id])),
        }
    }
    for (_, ids) in seen {
        if ids.len() > 1 {
            let mut spellings = ids.clone();
            spellings.sort();
            spellings.dedup();
            let detail = if spellings.len() > 1 {
                format!(
                    " ({} spellings equal under NFC normalisation)",
                    spellings.len()
                )
            } else {
                String::new()
            };
            return Err(Stop::Refused(Refusal::new(
                "K3",
                format!(
                    "Ambiguous model ID {}: {} records share it in one snapshot{detail}",
                    yaml::py_repr(&spellings[0]),
                    ids.len()
                ),
            )));
        }
    }
    Ok(())
}

fn unavailable(message: String) -> Stop {
    Stop::Refused(Refusal {
        rule: "K4",
        message,
        exact: true,
        inventory: true,
    })
}

/// `bytes.decode("utf-8", "backslashreplace")`.
fn backslash_replace(bytes: &[u8]) -> String {
    // Counted first, so the text is held in one buffer of its exact size
    // (an undecodable byte is four: `\xff`).
    let mut len = 0usize;
    utf8_pieces(bytes, |piece| {
        len = len.saturating_add(match piece {
            Ok(text) => text.len(),
            Err(_) => 4,
        });
    });
    let mut out = String::with_capacity(len);
    utf8_pieces(bytes, |piece| match piece {
        Ok(text) => out.push_str(text),
        Err(b) => {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            out.push_str("\\x");
            out.push(char::from(HEX[usize::from(b >> 4)]));
            out.push(char::from(HEX[usize::from(b & 15)]));
        }
    });
    out
}

/// `bytes` as its valid UTF-8 runs (`Ok`) and its undecodable bytes, one
/// at a time (`Err`), in order: what `errors="backslashreplace"` sees.
fn utf8_pieces<'a>(bytes: &'a [u8], mut each: impl FnMut(Result<&'a str, u8>)) {
    let mut rest = bytes;
    loop {
        match std::str::from_utf8(rest) {
            Ok(text) => {
                each(Ok(text));
                return;
            }
            Err(e) => {
                let (valid, after) = rest.split_at(e.valid_up_to());
                each(Ok(std::str::from_utf8(valid).expect("valid prefix")));
                let bad = e.error_len().unwrap_or(after.len());
                for &b in &after[..bad] {
                    each(Err(b));
                }
                rest = &after[bad..];
            }
        }
    }
}

/// `decode_row_id`: one raw `ID` value, percent-decoded over bytes and
/// checked as strict UTF-8; never a replacement character.
fn decode_row_id(value: &[u8]) -> Result<Vec<u8>, Stop> {
    // The refusal shows `repr(value.decode(errors="backslashreplace"))`. Row
    // data is not bounded by the header limits, so the shown text (up to
    // four bytes a byte) and the message (up to five) are each held in one
    // buffer of its exact size: [`RowIndex::room`] charges ten bytes a byte
    // of the longest ID.
    let refuse = |what: &str| {
        let shown = backslash_replace(value);
        let prefix = format!("a feature row declares a {what} percent escape in ID: ");
        let mut message = String::with_capacity(prefix.len() + yaml::py_repr_len(&shown));
        message.push_str(&prefix);
        yaml::push_py_repr(&mut message, &shown);
        unavailable(message)
    };
    // `%([0-9A-Fa-f]?)$`: a final `%` or `%` and one hex digit.
    let truncated = value.ends_with(b"%")
        || (value.len() >= 2
            && value[value.len() - 2] == b'%'
            && value[value.len() - 1].is_ascii_hexdigit());
    if truncated {
        return Err(refuse("truncated"));
    }
    let hex = |b: Option<&u8>| b.is_some_and(u8::is_ascii_hexdigit);
    let malformed = value
        .iter()
        .enumerate()
        .any(|(i, &b)| b == b'%' && !(hex(value.get(i + 1)) && hex(value.get(i + 2))));
    if malformed {
        return Err(refuse("malformed"));
    }
    let mut decoded = Vec::with_capacity(value.len());
    let mut i = 0;
    while i < value.len() {
        if value[i] == b'%' {
            let text = std::str::from_utf8(&value[i + 1..i + 3]).expect("hex digits");
            decoded.push(u8::from_str_radix(text, 16).expect("hex digits"));
            i += 3;
        } else {
            decoded.push(value[i]);
            i += 1;
        }
    }
    if let Err(e) = std::str::from_utf8(&decoded) {
        return Err(unavailable(format!(
            "a feature row ID percent-decodes to bytes that are not valid UTF-8 ({}): refusing to substitute a \
             replacement character into a model identity",
            crate::header_report::utf8_error_message(&decoded, e)
        )));
    }
    Ok(decoded)
}

/// `RowIndex`: every `ID` the feature rows declare, with its type and root
/// status. Malformed rows and identity attributes make it unavailable.
struct RowIndex {
    rows: std::collections::HashMap<Vec<u8>, Vec<(Vec<u8>, bool)>>,
}

/// Python `bytes.strip()` white space.
fn py_byte_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c)
}

fn py_byte_strip(bytes: &[u8]) -> &[u8] {
    let start = bytes
        .iter()
        .position(|&b| !py_byte_space(b))
        .unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|&b| !py_byte_space(b))
        .map_or(start, |e| e + 1);
    &bytes[start..end]
}

impl RowIndex {
    /// The room [`RowIndex::new`] takes (see [`room`]): its rows that
    /// declare an `ID`, counted by its line scan without allocating; the
    /// largest line's column table (collected before the line is judged);
    /// and the refusal that shows the longest `ID` (`decode_row_id`: its
    /// backslash-replaced text, up to four bytes a byte, and the message
    /// with its `repr`, up to five, each held at its exact size: ten bytes
    /// a byte). The index stops at the first line that is not nine columns.
    fn room(data: &[u8]) -> usize {
        let mut rows = 0usize;
        let mut table = 0usize;
        let mut longest = 0usize;
        for line in data
            .split(|&b| b == b'\r' || b == b'\n')
            .filter(|l| !l.is_empty())
        {
            if line == b"##FASTA" {
                break;
            }
            if py_byte_strip(line).is_empty() || line.starts_with(b"#") {
                continue;
            }
            let columns = memchr::memchr_iter(b'\t', line).count() + 1;
            table = table.max(columns);
            if columns != 9 {
                break;
            }
            let mut fields = line.split(|&b| b == b'\t');
            let kind = fields.nth(2).unwrap_or_default();
            let attributes = fields.nth(5).unwrap_or_default();
            for attribute in attributes.split(|&b| b == b';') {
                if let Some(value) = attribute.strip_prefix(b"ID=") {
                    longest = longest.max(value.len());
                    rows = rows.saturating_add(room::PER_ROW).saturating_add(
                        (value.len() + kind.len()).saturating_mul(room::PER_ROW_TEXT_BYTE),
                    );
                }
            }
        }
        // Grown by doubling: its last block and the one before it, at once.
        let slots = table.checked_next_power_of_two().unwrap_or(usize::MAX);
        let table = slots.saturating_add(slots / 2);
        rows.saturating_add(table.saturating_mul(std::mem::size_of::<&[u8]>()))
            .saturating_add(longest.saturating_mul(10))
    }

    fn new(data: &[u8]) -> Result<RowIndex, Stop> {
        let mut rows: std::collections::HashMap<Vec<u8>, Vec<(Vec<u8>, bool)>> =
            std::collections::HashMap::new();
        // Physical lines, `[^\r\n]+`: CR, LF and CRLF alike, empty lines gone.
        for line in data
            .split(|&b| b == b'\r' || b == b'\n')
            .filter(|l| !l.is_empty())
        {
            if line == b"##FASTA" {
                break;
            }
            if py_byte_strip(line).is_empty() || line.starts_with(b"#") {
                continue;
            }
            let columns: Vec<&[u8]> = line.split(|&b| b == b'\t').collect();
            if columns.len() != 9 {
                return Err(unavailable(
                    "expected nine columns in each GFF3 feature row".into(),
                ));
            }
            let mut declared: Vec<Vec<u8>> = Vec::new();
            let mut has_parent = false;
            for attribute in columns[8].split(|&b| b == b';') {
                let (key, value, separator) = match attribute.iter().position(|&b| b == b'=') {
                    Some(at) => (&attribute[..at], &attribute[at + 1..], true),
                    None => (attribute, &attribute[attribute.len()..], false),
                };
                let stripped = py_byte_strip(key);
                if key != stripped && (stripped == b"ID" || stripped == b"Parent") {
                    return Err(unavailable(
                        "untrustworthy feature inventory: whitespace in ID/Parent tag".into(),
                    ));
                }
                if key == b"ID" {
                    if !separator
                        || value.is_empty()
                        || !declared.is_empty()
                        || value.contains(&b',')
                    {
                        return Err(unavailable(
                            "untrustworthy feature inventory: malformed or duplicate ID attribute"
                                .into(),
                        ));
                    }
                    declared.push(decode_row_id(value)?);
                } else if key == b"Parent" {
                    // A bare or empty Parent is present and cannot establish a root.
                    has_parent = true;
                }
            }
            for identifier in declared {
                rows.entry(identifier)
                    .or_default()
                    .push((columns[2].to_vec(), has_parent));
            }
        }
        Ok(RowIndex { rows })
    }
}

/// K4: `featureId` resolves to exactly one local root gene row.
fn check_target(model: &Value, rows: &RowIndex) -> Result<(), Stop> {
    let feature_id = py_str(model.get("featureId"));
    let found = rows
        .rows
        .get(feature_id.as_bytes())
        .map(Vec::as_slice)
        .unwrap_or_default();
    // Rendering a diagnostic can set the unicode-repr divergence marker.
    // Only inspect the display form if we actually need that diagnostic.
    let suffix = match found {
        [(kind, has_parent)] if kind == b"gene" || kind == b"SO:0000704" => {
            if !has_parent {
                return Ok(());
            }
            " has a Parent attribute, so it is not a root gene row"
        }
        _ => "",
    };
    let model_id = yaml::py_repr(&py_str(model.get("modelId")));
    let shown_feature = yaml::py_repr(&feature_id);
    Err(Stop::Refused(Refusal::new(
        "K4",
        format!("Model {model_id} must target one local gene row: {shown_feature}{suffix}"),
    )))
}

type LinkKeys = BTreeMap<&'static str, String>;

/// `assembly_keys`: the file's genome link as comparable keys.
fn assembly_keys(header: &Value) -> LinkKeys {
    let mut keys = LinkKeys::new();
    if let Some(reference @ Value::Object(_)) = header.get("genomeReference") {
        keys.insert("accession", py_str(reference.get("accession")));
        keys.insert("seqcol_id", py_str(reference.get("seqcol_id")));
    }
    // `header.get("derivedFrom") or []`: only a list's object items count
    // (iterating an object yields its keys, which are never objects).
    if let Some(Value::Array(parents)) = header.get("derivedFrom") {
        for parent in parents {
            if matches!(parent, Value::Object(_))
                && parent.get("headerType").and_then(Value::as_str) == Some("FHR")
                && parent.get("relationship").and_then(Value::as_str) == Some("annotates")
            {
                keys.insert("fhr_checksum", py_str(parent.get("checksum")));
            }
        }
    }
    keys
}

/// `reference_keys`: one record's own reference as comparable keys.
fn reference_keys(model: &Value) -> LinkKeys {
    let mut keys = LinkKeys::new();
    let Some(reference @ Value::Object(_)) = model.get("reference") else {
        return keys;
    };
    if let Some(genome @ Value::Object(_)) = reference.get("genomeReference") {
        keys.insert("accession", py_str(genome.get("accession")));
        keys.insert("seqcol_id", py_str(genome.get("seqcol_id")));
    }
    if let Some(annotates) = reference.get("annotates") {
        keys.insert("fhr_checksum", py_str(Some(annotates)));
    }
    keys
}

fn links_conflict(left: &LinkKeys, right: &LinkKeys) -> bool {
    left.iter()
        .any(|(k, v)| right.get(k).is_some_and(|w| w != v))
}

fn links_match(left: &LinkKeys, right: &LinkKeys) -> bool {
    left.keys().any(|k| right.contains_key(k)) && !links_conflict(left, right)
}

/// K5: comparable with, and never contradicting, the file genome link.
fn check_reference(model: &Value, file_keys: &LinkKeys) -> Result<(), Stop> {
    let keys = reference_keys(model);
    let detail = if links_conflict(&keys, file_keys) {
        "carries a reference that contradicts the file genome link"
    } else if !links_match(&keys, file_keys) {
        "has no reference form comparable with the file genome link"
    } else {
        return Ok(());
    };
    let model_id = yaml::py_repr(&py_str(model.get("modelId")));
    Err(Stop::Refused(Refusal::new(
        "K5",
        format!("Model {model_id} {detail}"),
    )))
}

/// A snapshot that passed K1–K5 (the reference's `Snapshot`).
struct Snapshot {
    checksum: String,
    header: Value,
    /// `{str(modelId): model}` in first-occurrence order (K3 made the IDs
    /// unique).
    models: Vec<(String, Value)>,
}

impl Snapshot {
    fn model(&self, id: &str) -> Option<&Value> {
        self.models.iter().find(|(k, _)| k == id).map(|(_, v)| v)
    }
}

fn carrier_models(header: &Value) -> Vec<(String, Value)> {
    let mut out: Vec<(String, Value)> = Vec::new();
    if let Some(Value::Array(models)) = header.get(MODELS) {
        for model in models {
            let id = py_str(model.get("modelId"));
            match out.iter_mut().find(|(k, _)| *k == id) {
                Some((_, slot)) => *slot = model.clone(),
                None => out.push((id, model.clone())),
            }
        }
    }
    out
}

/// One supplied predecessor through K1–K5, in the reference's order: its
/// checksum first (`SequenceScan.checksum`, which reads the header and
/// raises what it meets; a PyYAML error the engine's reader cannot classify
/// is the base `YAMLError`), then the snapshot.
fn check_prior(
    engine: &Engine,
    entry: &Json,
    data: &[u8],
    contracts: Contracts<'_>,
    rules: &mut BTreeMap<String, RuleEvidence>,
    marks: &mut Vec<&'static str>,
) -> Result<Snapshot, Stop> {
    let raise = |message: String| {
        Stop::Error(FhgmError::Raised {
            python_type: "ValueError".into(),
            message,
            message_exact: true,
            divergences: Vec::new(),
        })
    };
    read_room(engine, data, "read a predecessor's header")?;
    let (lines, scan) = frame(engine, data)?;
    if scan.candidate_count() != 1 {
        return Err(raise(
            "Expected exactly one scalar checksum header line".into(),
        ));
    }
    let header = match load_header(engine, &lines) {
        Ok(header) => header,
        Err(HeaderFailure::Raise(e)) => return Err(Stop::Error(e)),
        Err(HeaderFailure::Yaml {
            message,
            exact,
            class,
        }) => {
            return Err(Stop::Error(FhgmError::Raised {
                python_type: class.into(),
                message,
                message_exact: exact,
                divergences: Vec::new(),
            }));
        }
        Err(HeaderFailure::NotObject) => return Err(raise(INCOMPLETE_CHECKSUM_LINE.into())),
        Err(HeaderFailure::OutOfMemory(m)) => return Err(Stop::OutOfMemory(m)),
    };
    mark_divergences(&header, marks);
    room::reserve(
        || checksum_room(&scan, &header),
        "compute a predecessor's checksum",
    )
    .map_err(Stop::OutOfMemory)?;
    let checksum = file_checksum(engine, &scan, &header).map_err(raise)?;
    check_snapshot(engine, entry, data, &header, contracts, &checksum, rules)?;
    // The snapshot kept as history: its records cloned.
    room::reserve(
        || room::FIXED.saturating_add(models_room(&header)),
        "keep a predecessor",
    )
    .map_err(Stop::OutOfMemory)?;
    Ok(Snapshot {
        checksum: py_str(header.get("checksum")),
        models: carrier_models(&header),
        header,
    })
}

const INCOMPLETE_CHECKSUM_LINE: &str =
    "The checksum header line must contain the complete checksum value as a single-line scalar";

fn first_chars(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// Python `==` between two decoded values (K6 compares strings K2 checked).
fn same(a: Option<&Value>, b: Option<&Value>) -> bool {
    a == b
}

/// Room for K6 over the carrier (see [`room`]): the carrier kept as a
/// snapshot (its header and records cloned, and its records again for the
/// report), and per revision pointer its verdict, whose detail shows a
/// pointer's identity and versions, and the transient message and genome
/// links of one comparison.
fn pointer_room(header: &Value, history: &[(String, Snapshot)]) -> usize {
    let models = models_of(header);
    let versions = history
        .iter()
        .flat_map(|(_, s)| s.models.iter().map(|(_, m)| m))
        .chain(models)
        .fold(0usize, |a, m| a.max(room::repr(m.get("modelVersion"))));
    let links = history
        .iter()
        .fold(link_room(header), |a, (_, s)| a.max(link_room(&s.header)));
    let references = history
        .iter()
        .flat_map(|(_, s)| s.models.iter().map(|(_, m)| m))
        .chain(models)
        .fold(0usize, |a, m| a.max(room::repr(m.get("reference"))));
    let mut pointers = 0usize;
    let mut largest = 0usize;
    for model in models.iter().filter(|m| m.get("predecessor").is_some()) {
        let one = room::text(model.get("modelId"))
            .saturating_mul(8)
            .saturating_add(room::repr(model.get("predecessor")).saturating_mul(2))
            .saturating_add(versions.saturating_mul(2))
            .saturating_add(1024);
        largest = largest.max(one);
        pointers = pointers
            .saturating_add(3 * std::mem::size_of::<Pointer>())
            .saturating_add(one);
    }
    room::FIXED
        .saturating_add(room::clone(header))
        .saturating_add(models_room(header).saturating_mul(2))
        .saturating_add(pointers)
        .saturating_add(largest.saturating_mul(3))
        .saturating_add(links.saturating_add(references).saturating_mul(4))
}

/// `resolve_predecessor`: `(resolvable, detail)` for one revision pointer,
/// against the supplied history only.
fn resolve_predecessor(
    model_id: &str,
    model: &Value,
    carrier: &Snapshot,
    history: &[(String, Snapshot)],
) -> (bool, String) {
    let unresolvable = |detail: String| (false, detail);
    let pointer = model.get("predecessor");
    let field = |key: &str| pointer.and_then(|p| p.get(key));
    let snapshot = py_str(field("annotationChecksum"));
    let prior = history.iter().find(|(k, _)| *k == snapshot).map(|(_, s)| s);
    let Some(prior) = prior.filter(|_| snapshot != carrier.checksum) else {
        return unresolvable(
            "the predecessor snapshot is the current file or was not supplied".into(),
        );
    };
    let named = py_str(field("modelId"));
    if named != model_id {
        return unresolvable(format!(
            "the pointer names another model ID {}",
            yaml::py_repr(&named)
        ));
    }
    let Some(prior_model) = prior.model(model_id) else {
        return unresolvable(format!(
            "the predecessor snapshot has no model {}",
            yaml::py_repr(model_id)
        ));
    };
    let repr = |v: Option<&Value>| shown(v);
    if !same(prior_model.get("modelVersion"), field("modelVersion")) {
        return unresolvable(format!(
            "the predecessor records version {}, not {}",
            repr(prior_model.get("modelVersion")),
            repr(field("modelVersion"))
        ));
    }
    if same(prior_model.get("modelVersion"), model.get("modelVersion")) {
        return unresolvable("the revision reuses the predecessor model version".into());
    }
    for (other_checksum, other) in history {
        if *other_checksum == snapshot {
            continue;
        }
        let Some(other_model) = other.model(model_id) else {
            continue;
        };
        let Some(other_pointer @ Value::Object(items)) = other_model.get("predecessor") else {
            continue;
        };
        if !items.is_empty()
            && other_pointer
                .get("annotationChecksum")
                .and_then(Value::as_str)
                == Some(snapshot.as_str())
            && other_pointer.get("modelId").and_then(Value::as_str) == Some(model_id)
            && same(other_pointer.get("modelVersion"), field("modelVersion"))
            && !same(
                other_model.get("modelVersion"),
                prior_model.get("modelVersion"),
            )
            && links_match(&assembly_keys(&other.header), &assembly_keys(&prior.header))
            && links_match(&reference_keys(other_model), &reference_keys(prior_model))
        {
            return unresolvable(format!(
                "the pointed record already has a recorded successor in supplied snapshot {}...",
                first_chars(other_checksum, 8)
            ));
        }
    }
    if !links_match(
        &assembly_keys(&carrier.header),
        &assembly_keys(&prior.header),
    ) {
        return unresolvable("no matching assembly link with the predecessor snapshot".into());
    }
    if !links_match(&reference_keys(model), &reference_keys(prior_model)) {
        return unresolvable("no matching record reference with the predecessor record".into());
    }
    (
        true,
        format!(
            "predecessor {}... version {}",
            first_chars(&snapshot, 8),
            repr(field("modelVersion"))
        ),
    )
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
