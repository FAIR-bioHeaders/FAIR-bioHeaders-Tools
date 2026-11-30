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
//! (ratification 7263775462). This module reads no files, no environment and
//! no network: the caller supplies every byte.
//!
//! Out of scope here, by design: the `genomeReference` SeqCol route
//! (spec 007 D-08) and FHGM model checks (K/B rules); both stay `#214`
//! follow-ups, and no verdict in this module implies them.

use crate::diagnostics::Code;
use crate::engine::{Engine, EngineError, LimitKind, guard};
use crate::report::{Diagnostic, Outcome, Report, Severity};
use crate::value::Value;
use crate::{Container, Operation};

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

/// Escape a caller-supplied label for diagnostic message text (ratification
/// condition 3). C0 and C1 controls, DEL, the Unicode bidi controls and the
/// backslash become `\xHH` or `\u{HHHH}`, so a file name can neither inject
/// terminal escapes or line breaks nor reorder the surrounding text.
/// Structured label fields are never escaped.
pub fn escape_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    for ch in label.chars() {
        let cp = ch as u32;
        let bidi = matches!(
            cp,
            0x061C | 0x200E | 0x200F | 0x202A..=0x202E | 0x2066..=0x2069
        );
        if cp < 0x20 || (0x7F..=0x9F).contains(&cp) || ch == '\\' {
            out.push_str(&format!("\\x{cp:02x}"));
        } else if bidi {
            out.push_str(&format!("\\u{{{cp:04x}}}"));
        } else {
            out.push(ch);
        }
    }
    out
}

/// One parent after recomputation.
struct ComputedParent {
    digest: Option<String>,
    header_type: Option<String>,
    first_error: Option<(String, String)>,
    report: Report,
}

fn claim_strings(entry: &Value) -> Option<(String, String, Option<String>)> {
    let header_type = entry.get("headerType")?.as_str()?.to_owned();
    let checksum = entry.get("checksum")?.as_str()?.to_owned();
    if header_type.is_empty() || checksum.is_empty() {
        return None;
    }
    let relationship = entry
        .get("relationship")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Some((header_type, checksum, relationship))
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
        guard(|| self.verify_parent_links_inner(target, parents, opts))
    }

    fn check_parent_limits(&self, parents: &[ParentInput<'_>]) -> Result<(), EngineError> {
        let max_parents = self.limit(LimitKind::ParentLinkParents).unwrap_or(u64::MAX);
        if parents.len() as u64 > max_parents {
            return Err(EngineError::InvalidArgument {
                message: format!(
                    "{} parents supplied; the parent_link_parents limit is {max_parents}",
                    parents.len()
                ),
            });
        }
        let max_label = self
            .limit(LimitKind::ParentLinkLabelBytes)
            .unwrap_or(u64::MAX);
        for (i, parent) in parents.iter().enumerate() {
            if parent.label.len() as u64 > max_label {
                return Err(EngineError::InvalidArgument {
                    message: format!(
                        "parent {i}: label is {} bytes; the parent_link_label_bytes limit is \
                         {max_label}",
                        parent.label.len()
                    ),
                });
            }
        }
        Ok(())
    }

    fn verify_parent_links_inner(
        &self,
        target: &[u8],
        parents: &[ParentInput<'_>],
        opts: &ParentLinkOptions,
    ) -> Result<ParentLinkReport, EngineError> {
        self.check_parent_limits(parents)?;
        let target_report = self.verify_bytes(Operation::Verify, opts.target_container, target)?;
        let mut diagnostics: Vec<Diagnostic> = Vec::new();
        let mut diagnostic_parents: Vec<Option<usize>> = Vec::new();

        // Recompute every parent once; all verdicts read these values.
        let mut computed: Vec<ComputedParent> = Vec::with_capacity(parents.len());
        for parent in parents {
            let report = self.verify_bytes(Operation::Verify, parent.container, parent.bytes)?;
            let digest = report.checksum.as_ref().and_then(|c| c.computed.clone());
            // The reference types a parent only when its `schema` names a
            // FAIR-bioHeaders schema URL (`_parent`: `selection.parse(schema)`);
            // a parent read as FHR by the V5 fallback (absent or foreign URL)
            // is untyped, so it can match by digest but is never "same type".
            let header_type = report
                .selection
                .as_ref()
                .filter(|s| s.rule != "V5")
                .map(|s| s.header_type.clone());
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
        let label = |i: usize| escape_label(parents[i].label);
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
                                    "derivedFrom[{index}] ({header_type} {}) claims a checksum \
                                     that no supplied parent recomputes to (compared: {})",
                                    relationship.clone().unwrap_or_default(),
                                    compared
                                        .iter()
                                        .map(|i| label(*i))
                                        .collect::<Vec<_>>()
                                        .join(", ")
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
                                "supplied parent {} yields no digest: {code}: {message}",
                                label(i)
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
            format!("no supplied file of header type {header_type}")
        }
        NotCheckedReason::NoReadableParentOfType {
            header_type,
            unreadable,
        } => {
            let detail = unreadable
                .iter()
                .map(|i| {
                    let code = computed[*i]
                        .first_error
                        .as_ref()
                        .map_or("no-header", |(c, _)| c.as_str());
                    format!("{}: {code}", label(*i))
                })
                .collect::<Vec<_>>()
                .join("; ");
            format!("no supplied file of header type {header_type} yields a digest ({detail})")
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
        assert_eq!(escape_label("a\nb"), "a\\x0ab");
        assert_eq!(escape_label("\u{1b}[31mred"), "\\x1b[31mred");
        assert_eq!(escape_label("del\u{7f}"), "del\\x7f");
        assert_eq!(escape_label("c1\u{85}"), "c1\\x85");
        assert_eq!(escape_label("back\\slash"), "back\\x5cslash");
        assert_eq!(escape_label("\u{202e}gnp.exe"), "\\u{202e}gnp.exe");
        assert_eq!(escape_label("\u{2066}x\u{2069}"), "\\u{2066}x\\u{2069}");
        assert_eq!(escape_label("\u{61c}"), "\\u{061c}");
        // Ordinary non-ASCII text is kept.
        assert_eq!(escape_label("génome-α.fa"), "génome-α.fa");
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
