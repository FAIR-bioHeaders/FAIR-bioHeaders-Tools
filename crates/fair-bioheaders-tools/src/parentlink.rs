// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Parent-link verification (rule C3, Tools#214): `derivedFrom` parent-file
//! identity.
//!
//! A `derivedFrom` item's `checksum` is the parent file's FHR-family checksum
//! recomputed under R1-R5. Identity between a claim and a supplied file is
//! settled by recomputing the parent's digest from its bytes and comparing as
//! exact strings: equal is [`ClaimVerdict::CheckedPass`], different is
//! [`ClaimVerdict::CheckedFail`] and is reported, never skipped (FHT
//! conformance README, rule C3). Without the parent file the link is
//! [`ClaimVerdict::NotChecked`]: the record stays valid and no implementation
//! may call such a link verified. [`ParentLinkStatus::NotRun`] is therefore
//! distinct from [`ParentLinkStatus::Pass`] at the type level, and
//! `require_all` (the CLI's `--require-all`) promotes unchecked to fail.
//!
//! A match confirms file identity only. It never asserts biological
//! derivation, annotation correctness or translation correctness; the report
//! carries the family-appropriate notice, and nothing here reads relationship
//! values as identity evidence.
//!
//! Parents are classified with the full family pipeline (framing, selection,
//! checksum), so an FHT or FHGFF3 parent is digestible, unlike the FHR-only
//! parent reader of toolkit 0.13.1 `verify-links` (recorded divergence,
//! Tools#214). Otherwise the classification follows the reference
//! `_verify_links`: only parents with a digest are compared (finding P2), a
//! compared parent that matched nothing is [`ParentDisposition::ComparedNoMatch`]
//! (finding P3), and a parent typed only by the V5 fallback is untyped.
//!
//! Parents are identified by their call-order index; `label` is display text
//! owned by the caller, never resolved and escaped in message text
//! (ratification 7263775462). This module reads no environment and no
//! network, and no file but those the caller names by path
//! ([`InputSource::Path`], ABI 0.6), read in chunks.
//!
//! Out of scope here, by design: the `genomeReference` SeqCol route
//! (spec 007 D-08) and FHGM model checks (K/B rules); both stay `#214`
//! follow-ups, and no verdict in this module implies them.

use crate::Container;
use crate::diagnostics::Code;
use crate::engine::{
    Engine, EngineError, InputSource, LimitKind, check_sources, guard, reopen_source,
};
use crate::report::{Diagnostic, Outcome, Report, Severity};
use crate::room_mark::TryGrow;
use crate::value::Value;
use std::mem::size_of;

/// One candidate parent file. The engine never opens it: `label` is display
/// text, and the parent's identity in every verdict is its position in the
/// slice passed to [`Engine::verify_parent_links`] (ratification
/// 7263775462, condition 1).
#[derive(Clone, Copy, Debug)]
pub struct ParentInput<'a> {
    /// Caller-owned display label (a file name, URI or any text). Labels
    /// need not be unique, because the index is the identity, but unique
    /// labels make receipts readable. At most
    /// [`LimitKind::ParentLinkLabelBytes`] bytes.
    pub label: &'a str,
    /// The container to read the parent as ([`Container::Auto`] sniffs
    /// content, never a name).
    pub container: Container,
    /// The file's raw bytes, possibly gzip/BGZF compressed.
    pub bytes: &'a [u8],
}

impl<'a> ParentInput<'a> {
    /// A parent read with [`Container::Auto`].
    pub fn new(label: &'a str, bytes: &'a [u8]) -> ParentInput<'a> {
        ParentInput {
            label,
            container: Container::Auto,
            bytes,
        }
    }
}

/// One candidate parent, from a buffer or a file (ABI 0.6). As for
/// [`ParentInput`], the engine's verdicts identify it by its position, and
/// `label` is display text only: it need not be the path.
#[derive(Clone, Copy, Debug)]
pub struct ParentSource<'a> {
    /// Caller-owned display label; see [`ParentInput::label`].
    pub label: &'a str,
    /// The container to read the parent as ([`Container::Auto`] sniffs
    /// content, never a name).
    pub container: Container,
    /// Where its bytes come from. A path is read in chunks, once per call.
    pub source: InputSource<'a>,
}

impl<'a> From<ParentInput<'a>> for ParentSource<'a> {
    fn from(input: ParentInput<'a>) -> ParentSource<'a> {
        ParentSource {
            label: input.label,
            container: input.container,
            source: InputSource::Bytes(input.bytes),
        }
    }
}

/// How a parent-link call reads the target and treats unchecked claims.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ParentLinkOptions {
    /// Promote every [`ClaimVerdict::NotChecked`] to
    /// [`ParentLinkStatus::Fail`] (the CLI's `--require-all`).
    pub require_all: bool,
    /// The target's container (default [`Container::Auto`]).
    pub target_container: Container,
}

impl Default for ParentLinkOptions {
    fn default() -> Self {
        ParentLinkOptions {
            require_all: false,
            target_container: Container::Auto,
        }
    }
}

/// Why [`Engine::try_verify_parent_links`] returned no report.
#[derive(Clone, Debug)]
pub enum ParentLinkError {
    /// The call failed as [`Engine::verify_parent_links`] fails (an invalid
    /// argument or limit, an internal failure).
    Engine(EngineError),
    /// Memory ran out reading the inputs or holding the report: a condition
    /// of the host, not of the inputs (with more memory the same call may
    /// succeed). The Wasm module reports it as a call failure
    /// (`FH_E_RANGE`) with this message. Never a verdict.
    OutOfMemory(String),
}

impl From<EngineError> for ParentLinkError {
    fn from(error: EngineError) -> ParentLinkError {
        // The gzip decoder's memory (Tools#310) stays typed inside the
        // call: the non-try entry returns it as `EngineError::DecoderMemory`
        // (`FH_E_RANGE` in the C ABI, `MemoryError` in Python), and the try
        // entry as `OutOfMemory` with the decoder's message
        // ([`decoder_memory_out_of_memory`]).
        ParentLinkError::Engine(error)
    }
}

/// [`ParentLinkError`] as [`Engine::try_verify_parent_links`] returns it:
/// the gzip decoder's memory running out is `OutOfMemory`, with the
/// message every other caller gives it (Tools#310).
fn decoder_memory_out_of_memory(error: ParentLinkError) -> ParentLinkError {
    match error {
        ParentLinkError::Engine(e) => match crate::gzip::decoder_memory(&e) {
            Some(message) => ParentLinkError::OutOfMemory(message),
            None => ParentLinkError::Engine(e),
        },
        other => other,
    }
}

/// Whether [`Engine::verify_parent_links_inner`] reserves working room
/// before each step (see [`room`]).
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reserve {
    No,
    Yes,
}

/// Working room for a parent-link call on bytes, where memory only grows
/// (Wasm): reserved and released before each step whose memory scales with
/// the inputs, so a call that cannot have it returns
/// [`ParentLinkError::OutOfMemory`] instead of running out where it cannot
/// recover (spec 017 T013c). The steps are: the call's tables (per parent),
/// each input's read (the room [`Engine::metadata_room`] gives for reading
/// it, twice for a parent, whose reference view reads its header again and
/// keeps a second record), each record's schema check when the record fails
/// it (`combine`'s `room::SchemaRoom`, by its nodes and text), and the
/// verdicts (counted exactly first). As for
/// combine's room, the allowances are measured, not bounds, and natively
/// nothing is reserved ([`crate::combine`]'s `room::RESERVED`).
pub(crate) mod room {
    /// Per parent, for the call's tables: the computed parent, its row, its
    /// reference view, its file identity, flags and indices, and two
    /// diagnostics (a Vec grown by doubling holds three times its size at
    /// once).
    pub(crate) const PER_PARENT: usize = 3
        * (std::mem::size_of::<super::ComputedParent>()
            + std::mem::size_of::<super::ParentRow>()
            + std::mem::size_of::<crate::header_report::ReferenceParent>()
            + std::mem::size_of::<crate::engine::FileId>()
            + 2 * std::mem::size_of::<crate::report::Diagnostic>()
            + 4 * std::mem::size_of::<usize>()
            + 2);
    /// Per diagnostic, beside its message's own text (counted from the
    /// labels and claim text it shows, [`super::shown_bytes`]): the fixed
    /// words, the index, the pointer and the allocator's overhead.
    pub(crate) const PER_DIAGNOSTIC_TEXT: usize = 256;
}

/// Why a claim could not be checked against any supplied parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotCheckedReason {
    /// No supplied parent with a digest carried that header type, and every
    /// supplied parent yielded a digest.
    NoSuppliedParentOfType {
        /// The claimed header type.
        header_type: String,
    },
    /// Some supplied parents yielded no digest, and no parent with a digest
    /// carried the claimed type, so nothing could be compared. As in the
    /// reference, every undigestible parent is listed (its first-error code
    /// is on its [`ParentDisposition::Unchecked`] row).
    NoReadableParentOfType {
        /// The claimed header type.
        header_type: String,
        /// Call-order indices of the parents that yielded no digest.
        unreadable: Vec<usize>,
    },
    /// The claim object lacks a usable `headerType` or `checksum` string.
    /// A schema-validated record cannot produce this; a connected header can.
    IncompleteClaim,
}

/// The verdict for one `derivedFrom` claim, in header order. Parents are
/// named by their 0-based call-order index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimVerdict {
    /// At least one supplied parent recomputes to the claimed digest
    /// (exact string equality). This is file identity only.
    CheckedPass {
        /// Every parent whose recomputed digest equals the claim.
        parents: Vec<usize>,
    },
    /// Same-header-type parents with a digest were compared and none
    /// matches the claimed digest. This is an invalid link and must be
    /// reported.
    CheckedFail {
        /// The same-type parents whose digests were compared. A parent
        /// without a digest is never listed here (finding P2).
        compared: Vec<usize>,
    },
    /// No same-type parent could be compared; the link is not verified and
    /// the record's own validity is unchanged (C3).
    NotChecked {
        /// Why nothing could be compared.
        reason: NotCheckedReason,
    },
}

/// What happened to one supplied parent file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ParentDisposition {
    /// Its recomputed digest answered at least one claim.
    RecordedMatch,
    /// Its digest was computed, but no claim cites it and no failing claim
    /// compared it (informational, never a verdict on the record).
    NotRecorded,
    /// No digest could be computed; the first diagnostic code and message
    /// say why.
    Unchecked {
        /// First-error diagnostic code, or `no-header` when framing found
        /// no header at all.
        code: String,
        /// First-error message text (informative only).
        message: String,
    },
    /// Its digest was compared by at least one [`ClaimVerdict::CheckedFail`]
    /// claim and answered none (finding P3). Distinct from
    /// [`ParentDisposition::NotRecorded`], which means nobody compared it.
    ComparedNoMatch,
}

/// One supplied parent, in call order.
#[derive(Clone, Debug)]
pub struct ParentRow {
    /// The caller's label, verbatim (structured data is never escaped).
    pub label: String,
    /// What the parent-link check did with it.
    pub disposition: ParentDisposition,
    /// The parent's own full `Verify` report, read once and kept so wrappers
    /// can present parent validity without hashing again (Info-2). It never
    /// feeds [`ParentLinkReport::status`].
    pub report: Report,
    /// How the reference reader (Tools-Python `cli._parent`) reads the same
    /// bytes, from the same scan: its checksum, header type and metadata, or
    /// why it computes no checksum, or what it raises. The reference types a
    /// file by its name; this view types it by the container it was read as
    /// (for [`Container::Auto`], the sniffed one), so a caller that must
    /// behave as the reference passes the container its name gives
    /// ([`crate::header_report::container_for_name`]). It can differ from
    /// `disposition`: the reference refuses some headers this engine reads
    /// (a NaN or infinity, a non-string key, an integer over Python's
    /// 4,300-digit limit, a line with U+0085, U+2028 or U+2029, invalid
    /// UTF-8), and never feeds [`ParentLinkReport::status`].
    pub reference: crate::header_report::ReferenceParent,
}

/// The aggregate verdict. `NotRun` is never `Pass`: an unchecked link must
/// not read as a verified one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParentLinkStatus {
    /// Every claim is `CheckedPass` (and there is at least one claim).
    Pass,
    /// Some claim is `CheckedFail`, or `require_all` promoted an unchecked
    /// claim.
    Fail,
    /// Nothing failed, but at least one claim could not be checked, or the
    /// record claims no parents.
    NotRun,
}

impl ParentLinkStatus {
    /// The lower-case name used in receipts and bindings.
    pub fn as_str(self) -> &'static str {
        match self {
            ParentLinkStatus::Pass => "pass",
            ParentLinkStatus::Fail => "fail",
            ParentLinkStatus::NotRun => "not-run",
        }
    }
}

impl ParentDisposition {
    /// The lower-case name used in receipts and bindings.
    pub fn as_str(&self) -> &'static str {
        match self {
            ParentDisposition::RecordedMatch => "recorded-match",
            ParentDisposition::NotRecorded => "not-recorded",
            ParentDisposition::Unchecked { .. } => "unchecked",
            ParentDisposition::ComparedNoMatch => "compared-no-match",
        }
    }
}

/// Identity notices, mirroring the reference command's wording. FHGFF3
/// records get the wider annotation notice.
pub const IDENTITY_NOTICE: &str =
    "A match confirms file identity only, not that the translations are correct.";
/// The FHGFF3 widening of [`IDENTITY_NOTICE`].
pub const ANNOTATION_NOTICE: &str =
    "A match confirms file identity only, not that the annotation or translations are correct.";

/// One claim plus its recomputation inputs, for tests and projections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Claim {
    /// Position in the header's `derivedFrom` sequence (0-based).
    pub index: usize,
    /// The claimed parent header type (empty for an incomplete claim).
    pub header_type: String,
    /// The claimed parent checksum (empty for an incomplete claim).
    pub checksum: String,
    /// The claimed relationship, for message text only.
    pub relationship: Option<String>,
    /// The verdict.
    pub verdict: ClaimVerdict,
}

/// The result of one parent-link verification call.
#[derive(Clone, Debug)]
pub struct ParentLinkReport {
    /// The aggregate verdict.
    pub status: ParentLinkStatus,
    /// The echo of the caller's strictness choice.
    pub require_all: bool,
    /// One entry per `derivedFrom` item, in header order.
    pub claims: Vec<Claim>,
    /// One row per supplied parent, in call order (index = identity).
    pub parents: Vec<ParentRow>,
    /// The target record's own read result (unchanged by this module; a
    /// parent-link `Fail` does not rewrite it, and the caller decides how to
    /// combine the two, as the reference CLI does with exit codes).
    pub target: Outcome,
    /// The target's full report (framing through checksum layers, metadata,
    /// provenance) so wrappers project one call, not two.
    pub target_report: Report,
    /// Model-layer diagnostics in claim order, then parent order. Labels in
    /// message text are escaped (see [`escape_label`]).
    pub diagnostics: Vec<Diagnostic>,
    /// For each entry of `diagnostics`, the parent it is about (parent-
    /// scoped diagnostics) or `None` (claim-scoped and call-scoped ones).
    pub diagnostic_parents: Vec<Option<usize>>,
    /// Family-appropriate identity notice(s); always present when the call
    /// could read the target header.
    pub notices: Vec<&'static str>,
}

impl ParentLinkReport {
    /// Every claim answered by an exact digest match.
    pub fn all_checked_pass(&self) -> bool {
        self.status == ParentLinkStatus::Pass
    }

    /// The first error diagnostic, in pipeline order.
    pub fn first_error(&self) -> Option<&Diagnostic> {
        self.diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
    }
}

/// Whether `ch` is a Unicode control, format or surrogate character
/// (general categories Cc, Cf, Cs; Unicode 15.1, the table Python 3.13's
/// `unicodedata` uses). This is the set the reference
/// `selection.escape_controls` escapes. Surrogates cannot occur in a Rust
/// `str`.
fn is_control_or_format(ch: char) -> bool {
    matches!(
        ch as u32,
        0x0000..=0x001F
            | 0x007F..=0x009F
            | 0x00AD
            | 0x0600..=0x0605
            | 0x061C
            | 0x06DD
            | 0x070F
            | 0x0890..=0x0891
            | 0x08E2
            | 0x180E
            | 0x200B..=0x200F
            | 0x202A..=0x202E
            | 0x2060..=0x2064
            | 0x2066..=0x206F
            | 0xFEFF
            | 0xFFF9..=0xFFFB
            | 0x110BD
            | 0x110CD
            | 0x13430..=0x1343F
            | 0x1BCA0..=0x1BCA3
            | 0x1D173..=0x1D17A
            | 0xE0001
            | 0xE0020..=0xE007F
    )
}

/// Escape caller-supplied text for diagnostic message text (ratification
/// condition 3). Every control, format or surrogate character (Unicode
/// categories Cc, Cf and Cs, the reference `selection.escape_controls` set:
/// C0/C1, DEL, bidi controls, zero-width characters, word joiner and
/// invisible operators, the BOM, the soft hyphen and tag characters), plus
/// the line and paragraph separators U+2028/U+2029, becomes a
/// Python-`repr`-style escape: `\xHH`, `\uHHHH` or `\UHHHHHHHH`. Unlike the
/// reference, newline and tab are escaped too (a message is one line), and a
/// backslash becomes `\\` so escaped and literal text cannot be confused.
/// Structured label fields are never escaped.
pub fn escape_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for ch in label.chars() {
        let cp = ch as u32;
        if ch == '\\' {
            out.push_str("\\\\");
        } else if is_control_or_format(ch) || cp == 0x2028 || cp == 0x2029 {
            if cp <= 0xFF {
                out.push_str(&format!("\\x{cp:02x}"));
            } else if cp <= 0xFFFF {
                out.push_str(&format!("\\u{cp:04x}"));
            } else {
                out.push_str(&format!("\\U{cp:08x}"));
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Characters of one caller-supplied text shown in a message before it is
/// cut (finding: message amplification). The structured fields keep it all.
const SHOWN_CHARS: usize = 128;
/// Parents listed by name in one message before "and N more".
const SHOWN_PARENTS: usize = 8;

/// `text` escaped for a message, cut after `max` characters with a marker.
/// The output is at most about `10 * max + 32` bytes, whatever the input.
fn shown(text: &str, max: usize) -> String {
    let total = text.chars().count();
    if total <= max {
        return escape_label(text);
    }
    let head: String = text.chars().take(max).collect();
    format!("{}… ({} more characters)", escape_label(&head), total - max)
}

/// The size of [`shown`]`(text, max)`, at most, counted without allocating.
fn shown_bytes(text: &str, max: usize) -> usize {
    let mut bytes = 0usize;
    for (n, ch) in text.chars().enumerate() {
        if n == max {
            // "… (N more characters)".
            return bytes.saturating_add(48);
        }
        let cp = ch as u32;
        bytes = bytes.saturating_add(if ch == '\\' {
            2
        } else if is_control_or_format(ch) || cp == 0x2028 || cp == 0x2029 {
            if cp <= 0xFF {
                4
            } else if cp <= 0xFFFF {
                6
            } else {
                10
            }
        } else {
            ch.len_utf8()
        });
    }
    bytes
}

/// A bounded, escaped list of parent labels for one message.
fn shown_list(indices: &[usize], label: &dyn Fn(usize) -> String, sep: &str) -> String {
    let mut parts: Vec<String> = indices
        .iter()
        .take(SHOWN_PARENTS)
        .map(|i| label(*i))
        .collect();
    if indices.len() > SHOWN_PARENTS {
        parts.push(format!("and {} more", indices.len() - SHOWN_PARENTS));
    }
    parts.join(sep)
}

/// One parent after recomputation.
struct ComputedParent {
    digest: Option<String>,
    header_type: Option<String>,
    first_error: Option<(String, String)>,
    report: Report,
}

fn claim_strings(entry: &Value) -> Option<(String, String, Option<String>)> {
    let (header_type, checksum, relationship) = claim_str(entry)?;
    Some((
        header_type.to_owned(),
        checksum.to_owned(),
        relationship.map(str::to_owned),
    ))
}

/// [`claim_strings`], borrowed.
fn claim_str(entry: &Value) -> Option<(&str, &str, Option<&str>)> {
    let header_type = entry.get("headerType")?.as_str()?;
    let checksum = entry.get("checksum")?.as_str()?;
    if header_type.is_empty() || checksum.is_empty() {
        return None;
    }
    let relationship = entry.get("relationship").and_then(Value::as_str);
    Some((header_type, checksum, relationship))
}

/// Reserve `bytes` and release them at once (see [`room`]).
fn reserve(bytes: usize, what: &str) -> Result<(), ParentLinkError> {
    if !crate::combine::room::RESERVED {
        return Ok(());
    }
    let mut reserved = Vec::<u8>::new();
    if reserved.try_reserve_exact(bytes).is_err() {
        return Err(out_of_memory(bytes, what));
    }
    crate::room_mark::reserved(bytes);
    Ok(())
}

/// [`ParentLinkError::OutOfMemory`] for the room to `what`.
fn out_of_memory(bytes: usize, what: &str) -> ParentLinkError {
    ParentLinkError::OutOfMemory(format!(
        "memory ran out reserving room to {what} ({bytes} bytes) in the parent-link check; use a \
         host with more memory"
    ))
}

/// The container an `Auto` read of `input` sniffs (from its decompressed
/// start, as the read does), or `None` when the room to sniff a gzip input
/// cannot be had.
fn sniffed(input: &[u8]) -> Option<Container> {
    if !input.starts_with(&crate::gzip::MAGIC) {
        return Some(Engine::sniff_container(input));
    }
    let limit = crate::engine::SNIFF_LIMIT;
    let mut start: Vec<u8> = Vec::new();
    start.try_grow_exact(limit).ok()?;
    let mut decoder = crate::gzip::Decoder::try_new().ok()?;
    let _ = decoder.push(input, &mut |piece: &[u8]| {
        let take = piece.len().min(limit - start.len());
        start.extend_from_slice(&piece[..take]);
        if start.len() >= limit {
            Err(())
        } else {
            Ok(())
        }
    });
    Some(Engine::sniff_container(&start))
}

impl Engine {
    /// Verify `derivedFrom` parent claims of `target` against caller-supplied
    /// parent bytes (C3). The target is read once through the full pipeline
    /// (`Operation::Verify`); each parent likewise, so digests and header
    /// types are recomputed, never taken from caller text.
    ///
    /// More parents than [`LimitKind::ParentLinkParents`], or a label longer
    /// than [`LimitKind::ParentLinkLabelBytes`], is
    /// [`EngineError::InvalidArgument`] before any input is read.
    ///
    /// Like the other entry points this never panics across FFI: a contained
    /// panic surfaces as [`EngineError::Internal`].
    pub fn verify_parent_links(
        &self,
        target: &[u8],
        parents: &[ParentInput<'_>],
        opts: &ParentLinkOptions,
    ) -> Result<ParentLinkReport, EngineError> {
        let sources: Vec<ParentSource<'_>> = parents.iter().copied().map(Into::into).collect();
        self.verify_parent_links_sources(InputSource::Bytes(target), &sources, opts)
    }

    /// [`Engine::verify_parent_links`] with the target and each parent read
    /// from a buffer or a file (ABI 0.6). A file is read in chunks, through
    /// the same stream as a buffer, so the report is the one its bytes give
    /// as a buffer; no file is held whole. Every file is opened and closed
    /// before any is read, then read in turn (the target first, then the
    /// parents in order), each checked to be the file first opened. A path
    /// that is not a regular file is [`EngineError::InvalidArgument`],
    /// unread; failing to open or read one is [`EngineError::Io`]. Either
    /// way there is no report.
    pub fn verify_parent_links_sources(
        &self,
        target: InputSource<'_>,
        parents: &[ParentSource<'_>],
        opts: &ParentLinkOptions,
    ) -> Result<ParentLinkReport, EngineError> {
        guard(|| {
            self.check_parent_link_limits(parents.len(), |i| parents[i].label.len())?;
            self.verify_parent_links_inner(target, parents, opts, Reserve::No)
                .map_err(|e| match e {
                    ParentLinkError::Engine(e) => e,
                    ParentLinkError::OutOfMemory(m) => EngineError::Internal {
                        message: format!("unexpected out-of-memory report: {m}"),
                    },
                })
        })
    }

    /// [`Engine::verify_parent_links`], where memory that runs out is an
    /// error rather than an abort (spec 017 T013c): where memory only grows
    /// (Wasm), working room is reserved fallibly before each step whose
    /// memory scales with the inputs (see [`room`]), so a call that cannot
    /// have it is [`ParentLinkError::OutOfMemory`]. The arguments and limits
    /// are checked first, exactly as [`Engine::verify_parent_links`] checks
    /// them, so an invalid call is [`ParentLinkError::Engine`] whatever the
    /// memory. Whenever memory suffices the report is
    /// [`Engine::verify_parent_links`]'s; natively nothing is reserved and
    /// the two are the same call.
    pub fn try_verify_parent_links(
        &self,
        target: &[u8],
        parents: &[ParentInput<'_>],
        opts: &ParentLinkOptions,
    ) -> Result<ParentLinkReport, ParentLinkError> {
        self.try_verify_parent_links_with(target, parents.len(), &|i| parents[i], opts)
    }

    /// [`Engine::try_verify_parent_links`] with the parents given by index
    /// (`parent(i)` for `i < count`), so a binding whose parents are not a
    /// slice (the Wasm module's descriptor table) has the limits checked,
    /// once, before anything sized by the parents is allocated.
    pub fn try_verify_parent_links_with<'p>(
        &self,
        target: &[u8],
        count: usize,
        parent: &dyn Fn(usize) -> ParentInput<'p>,
        opts: &ParentLinkOptions,
    ) -> Result<ParentLinkReport, ParentLinkError> {
        guard(|| {
            self.check_parent_link_limits(count, |i| parent(i).label.len())?;
            let mut sources: Vec<ParentSource<'p>> = Vec::new();
            if sources.try_grow_exact(count).is_err() {
                return Err(out_of_memory(
                    count.saturating_mul(size_of::<ParentSource<'_>>()),
                    "hold the parents' table",
                ));
            }
            if !crate::strip::small_room_beside(&mut sources) {
                return Err(out_of_memory(
                    crate::strip::SMALL_ROOM,
                    "begin beside the parents' table",
                ));
            }
            sources.extend((0..count).map(|i| ParentSource::from(parent(i))));
            self.verify_parent_links_inner(InputSource::Bytes(target), &sources, opts, Reserve::Yes)
        })
        .map_err(decoder_memory_out_of_memory)
    }

    /// The parent-link call's own argument limits: more than
    /// [`LimitKind::ParentLinkParents`] parents, or a label (`label_bytes(i)`
    /// for parent `i`) longer than [`LimitKind::ParentLinkLabelBytes`], is
    /// [`EngineError::InvalidArgument`] with the message
    /// [`Engine::verify_parent_links`] gives. A binding checks them before
    /// it builds anything sized by the parents (the Wasm module does).
    pub fn check_parent_link_limits(
        &self,
        count: usize,
        label_bytes: impl Fn(usize) -> usize,
    ) -> Result<(), EngineError> {
        let max_parents = self.limit(LimitKind::ParentLinkParents).unwrap_or(u64::MAX);
        if count as u64 > max_parents {
            return Err(EngineError::InvalidArgument {
                message: format!(
                    "{count} parents supplied; the parent_link_parents limit is {max_parents}"
                ),
            });
        }
        let max_label = self
            .limit(LimitKind::ParentLinkLabelBytes)
            .unwrap_or(u64::MAX);
        for i in 0..count {
            let len = label_bytes(i);
            if len as u64 > max_label {
                return Err(EngineError::InvalidArgument {
                    message: format!(
                        "parent {i}: label is {len} bytes; the parent_link_label_bytes limit is \
                         {max_label}"
                    ),
                });
            }
        }
        Ok(())
    }

    /// The room for reading `source` as `container` and keeping what the
    /// call keeps of it (`views` records: 1 for the target, 2 for a parent),
    /// reserved and released (see [`room`]).
    fn reserve_read_room(
        &self,
        container: Container,
        source: InputSource<'_>,
        views: usize,
        what: &str,
    ) -> Result<(), ParentLinkError> {
        if !crate::combine::room::RESERVED {
            return Ok(());
        }
        let InputSource::Bytes(input) = source else {
            return Ok(());
        };
        if input.starts_with(&crate::gzip::MAGIC) {
            // Sniffing and the counting pass below each hold an inflater.
            reserve(crate::combine::room::FIXED, what)?;
        }
        let container = match container {
            Container::Auto => sniffed(input).ok_or_else(|| {
                out_of_memory(crate::engine::SNIFF_LIMIT, &format!("sniff {what}"))
            })?,
            other => other,
        };
        let read = self
            .metadata_room(container, input)
            .map_err(|e| ParentLinkError::OutOfMemory(e.out_of_memory_message()))?;
        reserve(
            crate::combine::room::FIXED.saturating_add(read.saturating_mul(views)),
            what,
        )
    }

    /// The room for the verdicts (see [`room`]): counted exactly from the
    /// claims and the digests, without allocating.
    fn reserve_verdict_room<'l>(
        &self,
        entries: Option<&Vec<Value>>,
        computed: &[ComputedParent],
        label: &dyn Fn(usize) -> &'l str,
    ) -> Result<(), ParentLinkError> {
        if !crate::combine::room::RESERVED {
            return Ok(());
        }
        let shown_label = |i: usize| shown_bytes(label(i), SHOWN_CHARS);
        let code_len = |p: &ComputedParent| {
            p.first_error
                .as_ref()
                .map_or("no-header".len(), |(c, _)| c.len())
        };
        let undigestible = computed.iter().filter(|p| p.digest.is_none()).count();
        // The list an unreadable reason names: the first 8 undigestible
        // parents, each with its first error's code.
        let unreadable_list: usize = computed
            .iter()
            .enumerate()
            .filter(|(_, p)| p.digest.is_none())
            .take(SHOWN_PARENTS)
            .map(|(i, p)| shown_label(i) + code_len(p) + 4)
            .sum();
        let mut indices = 0usize;
        let mut text = 0usize;
        let mut most = 0usize;
        let mut messages = 0usize;
        let entries = entries.map_or(&[][..], Vec::as_slice);
        for entry in entries {
            let Some((header_type, checksum, relationship)) = claim_str(entry) else {
                // An incomplete claim's message has no caller text.
                messages = messages.saturating_add(room::PER_DIAGNOSTIC_TEXT);
                continue;
            };
            text = text
                .saturating_add(header_type.len())
                .saturating_add(checksum.len())
                .saturating_add(relationship.map_or(0, str::len));
            let matched = computed
                .iter()
                .filter(|p| p.digest.as_deref() == Some(checksum))
                .count();
            let mut same_type = 0usize;
            let mut same_type_list = 0usize;
            for (i, p) in computed.iter().enumerate() {
                if p.digest.is_some() && p.header_type.as_deref() == Some(header_type) {
                    if same_type < SHOWN_PARENTS {
                        same_type_list = same_type_list.saturating_add(shown_label(i) + 2);
                    }
                    same_type += 1;
                }
            }
            most = most.max(matched.saturating_add(same_type));
            let kept = if matched > 0 {
                matched
            } else if same_type > 0 {
                same_type
            } else {
                undigestible
            };
            indices = indices.saturating_add(kept);
            // A claim that does not match has one diagnostic, showing its
            // text and one list of parents.
            if matched == 0 {
                messages = messages
                    .saturating_add(room::PER_DIAGNOSTIC_TEXT)
                    .saturating_add(shown_bytes(header_type, SHOWN_CHARS))
                    .saturating_add(relationship.map_or(0, |r| shown_bytes(r, SHOWN_CHARS)))
                    .saturating_add(same_type_list.max(unreadable_list));
            }
        }
        // One diagnostic per parent that is not a recorded match (counted
        // as if none were), showing its label and an unchecked parent's
        // first error; and `require_all`'s.
        for (i, p) in computed.iter().enumerate() {
            messages = messages
                .saturating_add(room::PER_DIAGNOSTIC_TEXT)
                .saturating_add(shown_label(i))
                .saturating_add(code_len(p))
                .saturating_add(
                    p.first_error
                        .as_ref()
                        .map_or(0, |(_, m)| shown_bytes(m, 4 * SHOWN_CHARS)),
                );
        }
        messages = messages.saturating_add(room::PER_DIAGNOSTIC_TEXT);
        let labels: usize = (0..computed.len()).map(|i| label(i).len()).sum();
        let claims = entries.len();
        let bytes = crate::combine::room::FIXED
            // The claims (a Vec grown by doubling) and their kept indices,
            // the largest transient pair of index lists, the claim texts
            // (cloned for the claim and for its reason).
            .saturating_add(claims.saturating_mul(3 * size_of::<Claim>()))
            .saturating_add(
                indices
                    .saturating_add(most)
                    .saturating_mul(size_of::<usize>()),
            )
            .saturating_add(undigestible.saturating_mul(size_of::<usize>()))
            .saturating_add(text.saturating_mul(3))
            // One diagnostic per claim and per parent, plus `require_all`'s,
            // in Vecs grown by doubling, and their messages (each built
            // once, from parts about its size).
            .saturating_add(
                claims
                    .saturating_add(computed.len())
                    .saturating_add(1)
                    .saturating_mul(3 * size_of::<Diagnostic>() + 3 * size_of::<Option<usize>>()),
            )
            .saturating_add(messages.saturating_mul(3))
            // The labels, copied into the rows.
            .saturating_add(labels);
        reserve(bytes, "hold the parent-link verdicts")
    }

    fn verify_parent_links_inner(
        &self,
        target: InputSource<'_>,
        parents: &[ParentSource<'_>],
        opts: &ParentLinkOptions,
        reserve_room: Reserve,
    ) -> Result<ParentLinkReport, ParentLinkError> {
        let reserving = reserve_room == Reserve::Yes;
        // The limits were checked by the caller (`verify_parent_links_sources`,
        // `try_verify_parent_links_with`).
        let schema = reserving.then(crate::combine::room::SchemaRoom::arm);
        let schema_fault = |what: &str| match schema.as_ref().and_then(|s| s.fault()) {
            Some(bytes) => Err(out_of_memory(bytes, &format!("check {what}"))),
            None => Ok(()),
        };
        if reserving && crate::combine::room::RESERVED {
            reserve(
                crate::combine::room::FIXED
                    .saturating_add(parents.len().saturating_mul(room::PER_PARENT)),
                "hold the parent-link tables",
            )?;
        }
        // Every path is opened (and refused) before any is read.
        let ids = check_sources(std::iter::once(target).chain(parents.iter().map(|p| p.source)))?;
        if reserving {
            self.reserve_read_room(opts.target_container, target, 1, "read the target")?;
        }
        let target_report =
            self.verify_source(opts.target_container, reopen_source(target, ids[0])?)?;
        schema_fault("the target")?;
        let mut diagnostics: Vec<Diagnostic> = Vec::new();
        let mut diagnostic_parents: Vec<Option<usize>> = Vec::new();

        // Recompute every parent once; all verdicts read these values.
        let mut computed: Vec<ComputedParent> = Vec::with_capacity(parents.len());
        let mut references = Vec::with_capacity(parents.len());
        for (i, (parent, id)) in parents.iter().zip(&ids[1..]).enumerate() {
            if reserving {
                self.reserve_read_room(
                    parent.container,
                    parent.source,
                    2,
                    &format!("read parent {i}"),
                )?;
            }
            let (report, kept) = self
                .verify_source_keeping_scan(parent.container, reopen_source(parent.source, *id)?)?;
            schema_fault(&format!("parent {i}"))?;
            references.push(match &kept {
                None => crate::header_report::unsupported_parent(),
                Some((kind, scan)) => {
                    let fault = match scan.as_deref() {
                        Err(d) if crate::header_report::framing_failure_needs_gzip_check(d) => {
                            crate::header_report::source_gzip_fault(reopen_source(
                                parent.source,
                                *id,
                            )?)?
                        }
                        _ => false,
                    };
                    crate::header_report::reference_parent(
                        self,
                        parent.label,
                        *kind,
                        scan.as_deref(),
                        fault,
                    )
                }
            });
            // The reference view re-reads the parent's header under the
            // armed room: a table that could not grow there is this call's
            // out-of-memory error, not a `raised` view (Tools#336).
            schema_fault(&format!("the header of parent {i}"))?;
            drop(kept);
            let digest = report.checksum.as_ref().and_then(|c| c.computed.clone());
            // The reference types a parent exactly when its `schema` parses as
            // a FAIR-bioHeaders schema URL (`_parent`: `selection.parse`), even
            // for a release this engine does not bundle (V4 unsupported). A
            // parent read as FHR only by the V5 fallback (absent or foreign
            // URL) is untyped: it can match by digest but is never "same
            // type". The legacy `/fhr.json` suffix rule is not reproduced.
            let header_type = self.schema_header_type(report.metadata.as_ref());
            let first_error = report
                .first_error()
                .map(|d| (d.code.to_owned(), d.message.clone()));
            computed.push(ComputedParent {
                digest,
                header_type,
                first_error,
                report,
            });
        }
        let label = |i: usize| shown(parents[i].label, SHOWN_CHARS);
        let undigestible: Vec<usize> = (0..computed.len())
            .filter(|i| computed[*i].digest.is_none())
            .collect();

        // Claims, in header order.
        let mut claims: Vec<Claim> = Vec::new();
        let entries = match target_report.metadata.as_ref() {
            Some(metadata) => match metadata.get("derivedFrom") {
                Some(Value::Array(items)) => Some(items),
                _ => None,
            },
            None => None,
        };
        if reserving {
            self.reserve_verdict_room(entries, &computed, &|i| parents[i].label)?;
        }
        let mut used: Vec<bool> = vec![false; computed.len()];
        let mut compared_by_fail: Vec<bool> = vec![false; computed.len()];
        if let Some(items) = entries {
            for (index, entry) in items.iter().enumerate() {
                let fields = claim_strings(entry);
                let (header_type, checksum, relationship) = fields
                    .clone()
                    .unwrap_or_else(|| (String::new(), String::new(), None));
                let verdict = match &fields {
                    Some((header_type, checksum, _)) => {
                        // Reference `_verify_links`: `matches` needs a digest
                        // equal to the claim, whatever the parent's type.
                        let matched: Vec<usize> = (0..computed.len())
                            .filter(|i| computed[*i].digest.as_deref() == Some(checksum.as_str()))
                            .collect();
                        // Reference `same_type`: `p[1] is not None and
                        // p[2] == headerType`. A typed parent without a digest
                        // was never compared, so it cannot make the claim
                        // fail (finding P2).
                        let same_type: Vec<usize> = (0..computed.len())
                            .filter(|i| {
                                computed[*i].digest.is_some()
                                    && computed[*i].header_type.as_deref()
                                        == Some(header_type.as_str())
                            })
                            .collect();
                        if !matched.is_empty() {
                            for i in &matched {
                                used[*i] = true;
                            }
                            ClaimVerdict::CheckedPass { parents: matched }
                        } else if !same_type.is_empty() {
                            for i in &same_type {
                                compared_by_fail[*i] = true;
                            }
                            ClaimVerdict::CheckedFail {
                                compared: same_type,
                            }
                        } else if undigestible.is_empty() {
                            ClaimVerdict::NotChecked {
                                reason: NotCheckedReason::NoSuppliedParentOfType {
                                    header_type: header_type.clone(),
                                },
                            }
                        } else {
                            ClaimVerdict::NotChecked {
                                reason: NotCheckedReason::NoReadableParentOfType {
                                    header_type: header_type.clone(),
                                    unreadable: undigestible.clone(),
                                },
                            }
                        }
                    }
                    None => ClaimVerdict::NotChecked {
                        reason: NotCheckedReason::IncompleteClaim,
                    },
                };
                match &verdict {
                    ClaimVerdict::CheckedFail { compared } => {
                        diagnostics.push(
                            Diagnostic::new(
                                Code::C3LinkMismatch,
                                format!(
                                    "derivedFrom[{index}] ({} {}) claims a checksum that no \
                                     supplied parent recomputes to (compared: {})",
                                    shown(&header_type, SHOWN_CHARS),
                                    shown(relationship.as_deref().unwrap_or_default(), SHOWN_CHARS),
                                    shown_list(compared, &label, ", ")
                                ),
                            )
                            .at_pointer(format!("/derivedFrom/{index}/checksum")),
                        );
                        diagnostic_parents.push(None);
                    }
                    ClaimVerdict::NotChecked { reason } => {
                        let code = if matches!(reason, NotCheckedReason::IncompleteClaim) {
                            Code::C3ClaimIncomplete
                        } else {
                            Code::C3LinkUnchecked
                        };
                        diagnostics.push(
                            Diagnostic::new(
                                code,
                                format!(
                                    "derivedFrom[{index}] is not checked: {}",
                                    reason_text(reason, &computed, &label)
                                ),
                            )
                            .at_pointer(format!("/derivedFrom/{index}")),
                        );
                        diagnostic_parents.push(None);
                    }
                    ClaimVerdict::CheckedPass { .. } => {}
                }
                claims.push(Claim {
                    index,
                    header_type,
                    checksum,
                    relationship,
                    verdict,
                });
            }
        }

        // Parent rows, in call order.
        let mut parent_rows: Vec<ParentRow> = Vec::with_capacity(computed.len());
        let mut references = references.into_iter();
        for (i, p) in computed.into_iter().enumerate() {
            let disposition = match &p.digest {
                None => {
                    let (code, message) = p
                        .first_error
                        .clone()
                        .unwrap_or_else(|| ("no-header".into(), "no header found".into()));
                    diagnostics.push(
                        Diagnostic::new(
                            Code::C3ParentUnreadable,
                            format!(
                                "supplied parent {} yields no digest: {code}: {}",
                                label(i),
                                shown(&message, 4 * SHOWN_CHARS)
                            ),
                        )
                        .at_pointer("/derivedFrom".to_owned()),
                    );
                    diagnostic_parents.push(Some(i));
                    ParentDisposition::Unchecked { code, message }
                }
                Some(_) if used[i] => ParentDisposition::RecordedMatch,
                Some(_) => {
                    let compared = compared_by_fail[i];
                    diagnostics.push(Diagnostic::new(
                        Code::C3ParentNotRecorded,
                        if compared {
                            format!(
                                "supplied parent {} was compared and matches no derivedFrom \
                                 checksum",
                                label(i)
                            )
                        } else {
                            format!(
                                "supplied parent {} matches no derivedFrom checksum",
                                label(i)
                            )
                        },
                    ));
                    diagnostic_parents.push(Some(i));
                    if compared {
                        ParentDisposition::ComparedNoMatch
                    } else {
                        ParentDisposition::NotRecorded
                    }
                }
            };
            parent_rows.push(ParentRow {
                label: parents[i].label.to_owned(),
                disposition,
                report: p.report,
                reference: references.next().expect("one view per parent"),
            });
        }

        let unchecked = claims
            .iter()
            .any(|c| matches!(c.verdict, ClaimVerdict::NotChecked { .. }));
        let failed = claims
            .iter()
            .any(|c| matches!(c.verdict, ClaimVerdict::CheckedFail { .. }));
        let status = if failed {
            ParentLinkStatus::Fail
        } else if unchecked {
            if opts.require_all {
                diagnostics.push(Diagnostic::new(
                    Code::C3StrictUncheckedRequired,
                    "require-all: unchecked parent claims are reported as failures",
                ));
                diagnostic_parents.push(None);
                ParentLinkStatus::Fail
            } else {
                ParentLinkStatus::NotRun
            }
        } else if claims.is_empty() {
            ParentLinkStatus::NotRun
        } else {
            ParentLinkStatus::Pass
        };

        let notices = match target_report
            .selection
            .as_ref()
            .map(|s| s.header_type.as_str())
        {
            Some("FHGFF3") => vec![ANNOTATION_NOTICE],
            Some(_) => vec![IDENTITY_NOTICE],
            // Without a selection we cannot choose the family wording; the
            // narrower notice is always true and stays.
            None => vec![IDENTITY_NOTICE],
        };
        debug_assert_eq!(diagnostics.len(), diagnostic_parents.len());
        // Nothing after the last read may hide a fault (Tools#336).
        schema_fault("the parent links")?;
        Ok(ParentLinkReport {
            status,
            require_all: opts.require_all,
            claims,
            parents: parent_rows,
            target: target_report.outcome,
            target_report,
            diagnostics,
            diagnostic_parents,
            notices,
        })
    }
}

fn reason_text(
    reason: &NotCheckedReason,
    computed: &[ComputedParent],
    label: &dyn Fn(usize) -> String,
) -> String {
    match reason {
        NotCheckedReason::NoSuppliedParentOfType { header_type } => {
            format!(
                "no supplied file of header type {}",
                shown(header_type, SHOWN_CHARS)
            )
        }
        NotCheckedReason::NoReadableParentOfType {
            header_type,
            unreadable,
        } => {
            let with_code = |i: usize| {
                let code = computed[i]
                    .first_error
                    .as_ref()
                    .map_or("no-header", |(c, _)| c.as_str());
                format!("{}: {code}", label(i))
            };
            format!(
                "no supplied file of header type {} yields a digest ({})",
                shown(header_type, SHOWN_CHARS),
                shown_list(unreadable, &with_code, "; ")
            )
        }
        NotCheckedReason::IncompleteClaim => "claim is missing headerType or checksum".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(items: &[(&str, Value)]) -> Value {
        Value::Object(
            items
                .iter()
                .map(|(k, v)| (k.to_string(), v.clone()))
                .collect(),
        )
    }

    /// Tools#336 (review of #339): with the call's room armed (as in Wasm),
    /// every fallible growth of a parent's flow collection refused in turn
    /// is the call's out-of-memory error, never a report: in the parent's
    /// verify read ("check parent 0") and in its reference view, which
    /// re-reads the header after that check ("check the header of parent
    /// 0"; a report with a `raised` view before that check was added).
    #[test]
    fn a_parent_header_that_cannot_grow_is_out_of_memory() {
        use crate::combine::room;
        use crate::yaml_flow::refuse::refusing;
        let engine = Engine::new().unwrap();
        let parent = format!(
            ";~schema: https://w3id.org/fair-bioheaders/fhr/v0.5.0\n;~schemaVersion: '2.1'\n\
             ;~genome: g\n;~x-m: [{}1]\n>s\nACGT\n",
            "1, ".repeat(300)
        );
        let parents = [ParentInput {
            label: "p",
            container: Container::Fasta,
            bytes: parent.as_bytes(),
        }];
        let call =
            || engine.try_verify_parent_links(b">s\nA\n", &parents, &ParentLinkOptions::default());
        let reference = format!("{:?}", call().expect("a report"));
        let (got, made) = room::armed_everywhere(|| refusing(0, call));
        assert_eq!(format!("{:?}", got.expect("a report")), reference);
        let (mut read, mut view) = (0, 0);
        for nth in 1..=made {
            match room::armed_everywhere(|| refusing(nth, call)).0 {
                Err(ParentLinkError::OutOfMemory(m)) if m.contains("check parent 0") => read += 1,
                Err(ParentLinkError::OutOfMemory(m))
                    if m.contains("check the header of parent 0") =>
                {
                    view += 1;
                }
                other => panic!("growth {nth} of {made}: {other:?}"),
            }
        }
        assert!(read > 0 && view > 0, "{read} {view}");
    }

    #[test]
    fn claim_extraction_guards_incomplete_claims() {
        // The schema layer cannot produce these; the defensive path must
        // classify them as IncompleteClaim rather than panic or compare.
        let full = obj(&[
            ("headerType", Value::String("FHR".into())),
            ("checksum", Value::String("abc=".into())),
            ("relationship", Value::String("transcribedFrom".into())),
        ]);
        assert_eq!(
            claim_strings(&full),
            Some((
                "FHR".to_owned(),
                "abc=".to_owned(),
                Some("transcribedFrom".to_owned())
            ))
        );
        for missing in [
            obj(&[("checksum", Value::String("abc=".into()))]),
            obj(&[("headerType", Value::String("FHR".into()))]),
            obj(&[
                ("headerType", Value::String(String::new())),
                ("checksum", Value::String("abc=".into())),
            ]),
            obj(&[
                ("headerType", Value::String("FHR".into())),
                ("checksum", Value::Null),
            ]),
            Value::String("not an object".into()),
        ] {
            assert!(claim_strings(&missing).is_none(), "accepted {missing:?}");
        }
    }

    #[test]
    fn labels_are_escaped_in_message_text_only() {
        assert_eq!(escape_label("plain/name.fa"), "plain/name.fa");
        assert_eq!(escape_label("a\nb\tc"), "a\\x0ab\\x09c");
        assert_eq!(escape_label("\u{1b}[31mred"), "\\x1b[31mred");
        assert_eq!(escape_label("del\u{7f}"), "del\\x7f");
        assert_eq!(escape_label("c1\u{85}"), "c1\\x85");
        assert_eq!(escape_label("back\\slash"), "back\\\\slash");
        assert_eq!(escape_label("\u{202e}gnp.exe"), "\\u202egnp.exe");
        assert_eq!(escape_label("\u{2066}x\u{2069}"), "\\u2066x\\u2069");
        assert_eq!(escape_label("\u{61c}"), "\\u061c");
        // Zero-width, word joiner, invisible operators, BOM, soft hyphen,
        // line/paragraph separators and tag characters (the reference
        // `escape_controls` Cc/Cf set, plus U+2028/9).
        for (ch, want) in [
            ('\u{200b}', "\\u200b"),
            ('\u{200d}', "\\u200d"),
            ('\u{2060}', "\\u2060"),
            ('\u{2064}', "\\u2064"),
            ('\u{feff}', "\\ufeff"),
            ('\u{ad}', "\\xad"),
            ('\u{2028}', "\\u2028"),
            ('\u{2029}', "\\u2029"),
            ('\u{e0001}', "\\U000e0001"),
            ('\u{e0041}', "\\U000e0041"),
            ('\u{110bd}', "\\U000110bd"),
        ] {
            assert_eq!(escape_label(&ch.to_string()), want, "{:x}", ch as u32);
        }
        // Ordinary non-ASCII text is kept.
        assert_eq!(escape_label("génome-α.fa"), "génome-α.fa");
    }

    #[test]
    fn shown_text_is_bounded() {
        assert_eq!(shown("abc", 8), "abc");
        let long = "\u{1b}".repeat(4096);
        let cut = shown(&long, SHOWN_CHARS);
        assert!(cut.len() <= 10 * SHOWN_CHARS + 32, "{}", cut.len());
        assert!(cut.ends_with("… (3968 more characters)"));
        let label = |i: usize| format!("p{i}");
        let many: Vec<usize> = (0..20).collect();
        assert_eq!(
            shown_list(&many, &label, ", "),
            "p0, p1, p2, p3, p4, p5, p6, p7, and 12 more"
        );
        assert_eq!(shown_list(&many[..2], &label, "; "), "p0; p1");
    }

    #[test]
    fn disposition_names_are_stable() {
        assert_eq!(ParentDisposition::RecordedMatch.as_str(), "recorded-match");
        assert_eq!(ParentDisposition::NotRecorded.as_str(), "not-recorded");
        assert_eq!(
            ParentDisposition::ComparedNoMatch.as_str(),
            "compared-no-match"
        );
        assert_eq!(
            ParentDisposition::Unchecked {
                code: String::new(),
                message: String::new()
            }
            .as_str(),
            "unchecked"
        );
    }

    #[test]
    fn status_names_are_stable() {
        assert_eq!(ParentLinkStatus::Pass.as_str(), "pass");
        assert_eq!(ParentLinkStatus::Fail.as_str(), "fail");
        assert_eq!(ParentLinkStatus::NotRun.as_str(), "not-run");
    }
}
