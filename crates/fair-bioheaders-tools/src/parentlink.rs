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
//! Tools#214). This module reads no files, no environment and no network:
//! the caller supplies every byte; `label` is display text owned by the
//! caller and never resolved.
//!
//! Out of scope here, by design: the `genomeReference` SeqCol route
//! (spec 007 D-08) and FHGM model checks (K/B rules); both stay `#214`
//! follow-ups, and no verdict in this module implies them.

use crate::diagnostics::Code;
use crate::engine::{Engine, EngineError, guard};
use crate::report::{Diagnostic, Outcome, Report, Severity};
use crate::value::Value;
use crate::{Container, Operation};

/// One candidate parent file. `label` identifies it in verdicts and
/// diagnostics; the engine never opens it.
#[derive(Clone, Copy, Debug)]
pub struct ParentInput<'a> {
    /// Caller-owned display label (a file name, URI or any stable text).
    pub label: &'a str,
    /// The file's raw bytes, possibly gzip/BGZF compressed.
    pub bytes: &'a [u8],
}

/// How a parent-link call treats unchecked claims.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParentLinkOptions {
    /// Promote every [`ClaimVerdict::NotChecked`] to
    /// [`ParentLinkStatus::Fail`] (the CLI's `--require-all`).
    pub require_all: bool,
}

/// Why a claim could not be checked against any supplied parent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NotCheckedReason {
    /// No supplied parent carried that header type at all.
    NoSuppliedParentOfType {
        /// The claimed header type.
        header_type: String,
    },
    /// Supplied parents exist, but none of the claimed type had a readable
    /// FAIR-bioHeaders header from which a digest could be recomputed.
    /// The strings are labels and first-error codes, never file paths.
    NoReadableParentOfType {
        /// The claimed header type.
        header_type: String,
        /// Labels that were unreadable or unsupported, with their first
        /// diagnostic codes.
        unreadable: Vec<(String, String)>,
    },
    /// The claim object lacks a usable `headerType` or `checksum` string.
    /// A schema-validated record cannot produce this; a connected header can.
    IncompleteClaim,
}

/// The verdict for one `derivedFrom` claim, in header order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClaimVerdict {
    /// At least one supplied parent recomputes to the claimed digest
    /// (exact string equality). This is file identity only.
    CheckedPass {
        /// Labels of every parent whose recomputed digest equals the claim.
        parents: Vec<String>,
    },
    /// Same-header-type parents were compared and none matches the claimed
    /// digest. This is an invalid link and must be reported.
    CheckedFail {
        /// Labels of the same-type parents that were compared.
        compared: Vec<String>,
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
    /// Its digest was computed but no claim cites it (informational, never a
    /// verdict on the record).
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
    /// The claimed parent header type.
    pub header_type: String,
    /// The claimed parent checksum.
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
    /// One entry per supplied parent, in call order.
    pub parents: Vec<ParentDisposition>,
    /// The target record's own read result (unchanged by this module; a
    /// parent-link `Fail` does not rewrite it, and the caller decides how to
    /// combine the two, as the reference CLI does with exit codes).
    pub target: Outcome,
    /// The target's full report (framing through checksum layers, metadata,
    /// provenance) so wrappers project one call, not two.
    pub target_report: Report,
    /// Model-layer diagnostics in claim order, then parent order.
    pub diagnostics: Vec<Diagnostic>,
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

/// One parent after recomputation.
struct ComputedParent<'a> {
    label: &'a str,
    digest: Option<String>,
    header_type: Option<String>,
    first_error: Option<(String, String)>,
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

    fn verify_parent_links_inner(
        &self,
        target: &[u8],
        parents: &[ParentInput<'_>],
        opts: &ParentLinkOptions,
    ) -> Result<ParentLinkReport, EngineError> {
        let target_report = self.verify_bytes(Operation::Verify, Container::Auto, target)?;
        let mut diagnostics: Vec<Diagnostic> = Vec::new();

        // Recompute every parent once; all verdicts read these values.
        let computed: Vec<ComputedParent<'_>> = {
            let mut out = Vec::with_capacity(parents.len());
            for parent in parents {
                let report = self.verify_bytes(Operation::Verify, Container::Auto, parent.bytes)?;
                let digest = report.checksum.as_ref().and_then(|c| c.computed.clone());
                let header_type = report.selection.as_ref().map(|s| s.header_type.clone());
                let first_error = report
                    .first_error()
                    .map(|d| (d.code.to_owned(), d.message.clone()));
                out.push(ComputedParent {
                    label: parent.label,
                    digest,
                    header_type,
                    first_error,
                });
            }
            out
        };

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
        if let Some(items) = entries {
            for (index, entry) in items.iter().enumerate() {
                let fields = claim_strings(entry);
                let (header_type, checksum, relationship) = fields
                    .clone()
                    .unwrap_or_else(|| (String::new(), String::new(), None));
                let verdict = match &fields {
                    Some((header_type, checksum, _)) => {
                        let matched: Vec<usize> = computed
                            .iter()
                            .enumerate()
                            .filter(|(_, x)| x.digest.as_deref() == Some(checksum.as_str()))
                            .map(|(i, _)| i)
                            .collect();
                        if !matched.is_empty() {
                            for i in &matched {
                                used[*i] = true;
                            }
                            ClaimVerdict::CheckedPass {
                                parents: matched
                                    .iter()
                                    .map(|i| computed[*i].label.to_owned())
                                    .collect(),
                            }
                        } else {
                            let same_type: Vec<usize> = computed
                                .iter()
                                .enumerate()
                                .filter(|(_, x)| {
                                    x.header_type.as_deref() == Some(header_type.as_str())
                                })
                                .map(|(i, _)| i)
                                .collect();
                            if !same_type.is_empty() {
                                ClaimVerdict::CheckedFail {
                                    compared: same_type
                                        .iter()
                                        .map(|i| computed[*i].label.to_owned())
                                        .collect(),
                                }
                            } else {
                                let unreadable: Vec<(String, String)> = computed
                                    .iter()
                                    .filter(|x| x.digest.is_none())
                                    .map(|x| {
                                        (
                                            x.label.to_owned(),
                                            x.first_error
                                                .as_ref()
                                                .map(|(c, _)| c.clone())
                                                .unwrap_or_else(|| "no-header".to_owned()),
                                        )
                                    })
                                    .collect();
                                ClaimVerdict::NotChecked {
                                    reason: if unreadable.is_empty() {
                                        NotCheckedReason::NoSuppliedParentOfType {
                                            header_type: header_type.clone(),
                                        }
                                    } else {
                                        NotCheckedReason::NoReadableParentOfType {
                                            header_type: header_type.clone(),
                                            unreadable,
                                        }
                                    },
                                }
                            }
                        }
                    }
                    None => ClaimVerdict::NotChecked {
                        reason: NotCheckedReason::IncompleteClaim,
                    },
                };
                match &verdict {
                    ClaimVerdict::CheckedFail { compared } => diagnostics.push(
                        Diagnostic::new(
                            Code::C3LinkMismatch,
                            format!(
                                "derivedFrom[{index}] ({header_type} {}) claims a checksum that no \
                                 supplied parent recomputes to (compared: {})",
                                relationship.clone().unwrap_or_default(),
                                compared.join(", ")
                            ),
                        )
                        .at_pointer(format!("/derivedFrom/{index}/checksum")),
                    ),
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
                                    reason_text(reason)
                                ),
                            )
                            .at_pointer(format!("/derivedFrom/{index}")),
                        );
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

        // Parent dispositions, in call order.
        let mut parent_rows: Vec<ParentDisposition> = Vec::new();
        for (i, p) in computed.iter().enumerate() {
            match &p.digest {
                None => {
                    let (code, message) = p
                        .first_error
                        .clone()
                        .unwrap_or_else(|| ("no-header".into(), "no header found".into()));
                    diagnostics.push(
                        Diagnostic::new(
                            Code::C3ParentUnreadable,
                            format!(
                                "supplied parent {0} yields no digest: {code}: {message}",
                                p.label
                            ),
                        )
                        .at_pointer("/derivedFrom".to_owned()),
                    );
                    parent_rows.push(ParentDisposition::Unchecked { code, message });
                }
                Some(_) if used[i] => parent_rows.push(ParentDisposition::RecordedMatch),
                Some(_) => {
                    diagnostics.push(Diagnostic::new(
                        Code::C3ParentNotRecorded,
                        format!(
                            "supplied parent {} matches no derivedFrom checksum",
                            p.label
                        ),
                    ));
                    parent_rows.push(ParentDisposition::NotRecorded);
                }
            }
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
        Ok(ParentLinkReport {
            status,
            require_all: opts.require_all,
            claims,
            parents: parent_rows,
            target: target_report.outcome,
            target_report,
            diagnostics,
            notices,
        })
    }
}

fn reason_text(reason: &NotCheckedReason) -> String {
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
                .map(|(label, code)| format!("{label}: {code}"))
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
    fn status_names_are_stable() {
        assert_eq!(ParentLinkStatus::Pass.as_str(), "pass");
        assert_eq!(ParentLinkStatus::Fail.as_str(), "fail");
        assert_eq!(ParentLinkStatus::NotRun.as_str(), "not-run");
    }
}
