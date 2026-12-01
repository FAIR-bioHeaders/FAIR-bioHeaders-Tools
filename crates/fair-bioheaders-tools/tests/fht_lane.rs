// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The published FHT v0.7.0 lane (C-FHT at 34bbe21a): supplemental L1
//! evidence for the python profile's released FHT 1.0 contract.

mod corpus;

use corpus::{Pin, Run};
use fair_bioheaders_tools::{
    ClaimVerdict, Container, Engine, NotCheckedReason, Operation, Outcome, ParentDisposition,
    ParentInput, ParentLinkOptions, ParentLinkStatus, Severity,
};

const C_FHT: Pin = Pin {
    label: "C-FHT",
    env: "FH_SPEC_34BBE21A",
    commit: "34bbe21ac68a99c6e9324cbe7b6a66cd449fbe3b",
    manifest: "conformance/fht-v0.7.0/manifest.json",
    sha256: "238682707a799c274b24388159d392e74c42d16ef96593b49bb483db3f642e3a",
    count: 93,
};

fn strict_options() -> ParentLinkOptions {
    ParentLinkOptions {
        require_all: true,
        ..ParentLinkOptions::default()
    }
}

#[test]
fn fht_v070_lane() {
    let Some(root) = corpus::locate(&C_FHT) else {
        return;
    };
    let manifest = corpus::manifest(&root, &C_FHT);
    let base = root.join("conformance/fht-v0.7.0");
    let engine = Engine::new().unwrap();
    let mut run = Run::default();
    for vector in manifest["vectors"].as_array().unwrap() {
        let id = vector["id"].as_str().unwrap();
        // C3 parent-link identity (#214): the engine recomputes each cited
        // parent's digest from real bytes. parentLink[] paths follow the FHT
        // dev-tree layout (the published suite carries no parents/ dir), so
        // they resolve under the same pinned commit's drafts/fht/upstream
        // conformance directory; expectations are the manifest's verdicts,
        // quoted verbatim, never inferred here.
        if vector["rule"] == "C3" {
            let result = (|| -> Result<(), String> {
                let dev = root.join("drafts/fht/upstream/conformance");
                let bytes = std::fs::read(base.join(vector["file"].as_str().unwrap()))
                    .map_err(|e| e.to_string())?;
                let specs = vector["parentLink"].as_array().unwrap();
                // Published bytes win: the manifest pins the published
                // suite, and every vector records its dev-tree origin as
                // `sourceFile`. parents/ files exist only in the dev tree.
                // Resolution: published counterpart (via the manifest's own
                // sourceFile map) -> published path -> dev path.
                let source_map: std::collections::BTreeMap<&str, &str> = manifest["vectors"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(|v| Some((v["sourceFile"].as_str()?, v["file"].as_str()?)))
                    .collect();
                let mut owned = Vec::new();
                for spec in specs {
                    let rel = spec["file"].as_str().unwrap();
                    let path = source_map
                        .get(rel)
                        .map(|f| base.join(f))
                        .filter(|path| path.exists())
                        .unwrap_or_else(|| {
                            let direct = base.join(rel);
                            if direct.exists() {
                                direct
                            } else {
                                dev.join(rel)
                            }
                        });
                    owned.push((
                        rel.to_owned(),
                        std::fs::read(&path).map_err(|e| e.to_string())?,
                    ));
                }
                let inputs: Vec<ParentInput<'_>> = owned
                    .iter()
                    .map(|(label, bytes)| ParentInput::new(label, bytes))
                    .collect();
                let report = engine
                    .verify_parent_links(&bytes, &inputs, &ParentLinkOptions::default())
                    .map_err(|e| e.to_string())?;
                // Every published C3 vector is an invalid link case.
                if vector["expected"] != "invalid" || report.status != ParentLinkStatus::Fail {
                    return Err(format!(
                        "expected parent-link fail, got {}",
                        report.status.as_str()
                    ));
                }
                // The target record itself stays structurally valid: the
                // invalid verdict belongs to the LINK, not to framing or
                // schema (this is what the NOT_RUN lane could not show).
                if report.target != Outcome::Valid {
                    return Err(format!(
                        "expected a structurally valid target, got {}",
                        report.target.as_str()
                    ));
                }
                for (i, spec) in specs.iter().enumerate() {
                    let want = spec["result"].as_str().unwrap();
                    let label = spec["file"].as_str().unwrap();
                    match (want, &report.claims[i].verdict) {
                        ("checked-pass", ClaimVerdict::CheckedPass { parents })
                            if parents.iter().any(|p| report.parents[*p].label == label) => {}
                        ("checked-fail", ClaimVerdict::CheckedFail { .. }) => {}
                        ("checked-fail", ClaimVerdict::NotChecked { .. }) => {
                            return Err("expected a compared mismatch, got unchecked".into());
                        }
                        (w, got) => return Err(format!("link {i}: expected {w}, got {got:?}")),
                    }
                }
                Ok(())
            })();
            run.record("fht-fasta", id, result);
            continue;
        }
        let result = (|| -> Result<(), String> {
            let bytes = std::fs::read(base.join(vector["file"].as_str().unwrap()))
                .map_err(|e| e.to_string())?;
            let report = engine
                .verify_bytes(Operation::Verify, Container::Fasta, &bytes)
                .map_err(|e| e.to_string())?;
            let valid = vector["expected"] == "valid";
            let ok = if valid {
                report.outcome == Outcome::Valid
            } else {
                report.outcome != Outcome::Valid
            };
            if !ok {
                return Err(format!(
                    "expected {}, got {} [{:?}]",
                    vector["expected"],
                    report.outcome.as_str(),
                    report.first_error().map(|d| (d.code, d.message.clone()))
                ));
            }
            if let Some(stated) = vector.get("checksum").and_then(|c| c.as_str()) {
                if report.checksum.and_then(|c| c.computed).as_deref() != Some(stated) {
                    return Err("checksum differs".into());
                }
            }
            Ok(())
        })();
        run.record("fht-fasta", id, result);
    }
    run.write_receipt(&C_FHT, &engine);
    let (total, ran, passed, failed) = run.totals();
    eprintln!(
        "C-FHT: total {total}, run {ran}, passed {passed}, failed {failed}, not run {}",
        run.declared_not_run.len()
    );
    assert_eq!(total, C_FHT.count);
    assert_eq!(ran + run.declared_not_run.len(), C_FHT.count);
    assert!(
        run.failures.is_empty(),
        "{} failures:\n{}",
        run.failures.len(),
        run.failures.join("\n")
    );
}

/// Tolerated gaps must never read as verified (C3 wording, #214 brief item
/// 5): the same real bytes with the parent withheld produce NotRun (tolerant)
/// and Fail (require-all), never Pass.
#[test]
fn c3_gap_states_are_never_pass() {
    let Some(root) = corpus::locate(&C_FHT) else {
        return;
    };
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    let engine = Engine::new().unwrap();
    let bytes =
        std::fs::read(base.join("invalid/fht-v070-fasta-parent-mismatched.fht.fasta")).unwrap();
    let parent_bytes = std::fs::read(dev.join("parents/parent-genome.fhr.fasta")).unwrap();
    let parent = [ParentInput::new(
        "parents/parent-genome.fhr.fasta",
        &parent_bytes,
    )];
    let none: [ParentInput<'_>; 0] = [];
    let tolerant = engine
        .verify_parent_links(&bytes, &none, &ParentLinkOptions::default())
        .unwrap();
    assert_eq!(tolerant.status, ParentLinkStatus::NotRun);
    assert!(!tolerant.all_checked_pass());
    let strict = engine
        .verify_parent_links(&bytes, &none, &strict_options())
        .unwrap();
    assert_eq!(strict.status, ParentLinkStatus::Fail);
    // the answered gap is a compared fail, not unchecked
    let answered = engine
        .verify_parent_links(&bytes, &parent, &ParentLinkOptions::default())
        .unwrap();
    assert!(matches!(
        answered.claims[0].verdict,
        ClaimVerdict::CheckedFail { .. }
    ));
    assert_eq!(answered.status, ParentLinkStatus::Fail);
    // the positive control the suite pins: parent-genome claims its own
    // recomputed digest (mixed-verdicts link 0), so a correct claim Passes
    // and still only claims identity.
    let mixed =
        std::fs::read(base.join("invalid/fht-v070-fasta-parent-mixed-verdicts.fht.fasta")).unwrap();
    let good = engine
        .verify_parent_links(&mixed, &parent, &ParentLinkOptions::default())
        .unwrap();
    assert!(matches!(
        good.claims[0].verdict,
        ClaimVerdict::CheckedPass { .. }
    ));
    assert!(
        good.notices
            .iter()
            .any(|n| n.contains("file identity only"))
    );
    // an empty derivedFrom list is NotRun(no claims), never Pass
    let minimal = std::fs::read(dev.join("valid/fht-fasta-minimal.fht.fasta")).unwrap();
    let no_claims = engine
        .verify_parent_links(&minimal, &none, &ParentLinkOptions::default())
        .unwrap();
    assert_eq!(no_claims.status, ParentLinkStatus::NotRun);
    assert!(no_claims.claims.is_empty());

    // Review Minor-1 follow-ups, all on pinned-corpus bytes (data only):
    // (a) gzip/BGZF parents are readable: the published bgzf vector, supplied
    // as a parent of a failing FHT claim, must be listed as COMPARED (its
    // digest and type recomputed through the compressed path), never silently
    // unchecked, and its disposition must not be Unchecked.
    let bgzf = std::fs::read(base.join("valid/fht-v070-fasta-bgzf.fht.fasta.gz")).unwrap();
    let bgzf_parents = [ParentInput::new(
        "valid/fht-v070-fasta-bgzf.fht.fasta.gz",
        &bgzf,
    )];
    let via_bgzf = engine
        .verify_parent_links(&mixed, &bgzf_parents, &ParentLinkOptions::default())
        .unwrap();
    match &via_bgzf.claims[1].verdict {
        ClaimVerdict::CheckedFail { compared } => assert!(
            compared
                .iter()
                .any(|c| via_bgzf.parents[*c].label.ends_with(".fasta.gz")),
            "bgzf parent never compared: {compared:?}"
        ),
        other => panic!("expected compared fail via bgzf parent, got {other:?}"),
    }
    assert!(!matches!(
        via_bgzf.parents[0].disposition,
        ParentDisposition::Unchecked { .. }
    ));

    // (b) unreadable parent: garbage bytes yield no digest -> the claim is
    // NotChecked with the readable-parents-empty distinction, the parent
    // disposition is Unchecked, and C3.parent-unreadable appears exactly as
    // a Warning; status stays NotRun (tolerant) and Fail under require-all.
    let garbage = b"not a sequence file at all\n>only\nACGT\n".to_vec();
    let bad_parents = [ParentInput::new("garbage.fasta", &garbage)];
    let tolerant_bad = engine
        .verify_parent_links(&bytes, &bad_parents, &ParentLinkOptions::default())
        .unwrap();
    assert_eq!(tolerant_bad.status, ParentLinkStatus::NotRun);
    match &tolerant_bad.claims[0].verdict {
        ClaimVerdict::NotChecked {
            reason: NotCheckedReason::NoReadableParentOfType { unreadable, .. },
        } => assert_eq!(unreadable, &vec![0]),
        other => panic!("expected NoReadableParentOfType, got {other:?}"),
    }
    assert!(matches!(
        tolerant_bad.parents[0].disposition,
        ParentDisposition::Unchecked { .. }
    ));
    assert!(
        tolerant_bad
            .diagnostics
            .iter()
            .any(|d| d.code == "C3.parent-unreadable" && d.severity == Severity::Warning)
    );
    let strict_bad = engine
        .verify_parent_links(&bytes, &bad_parents, &strict_options())
        .unwrap();
    assert_eq!(strict_bad.status, ParentLinkStatus::Fail);
}

/// Regression vectors for the post-merge findings P2 (`r4733115132`) and P3
/// (`r4733115141`) on #229, plus index identity (ratification 7263775462).
/// Each expectation is the reference classification: Tools-Python
/// `bioheaders/cli.py` `_verify_links`/`_parent` at `702d7d9`, whose output on
/// the same bytes is quoted per case. The reference was run outside CI (the
/// Rust lane carries no Python runtime); the quoted lines are its stdout.
#[test]
fn c3_reference_classification_p2_p3() {
    let Some(root) = corpus::locate(&C_FHT) else {
        return;
    };
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    let engine = Engine::new().unwrap();
    let target =
        std::fs::read(base.join("invalid/fht-v070-fasta-parent-mismatched.fht.fasta")).unwrap();
    let genome = std::fs::read(dev.join("parents/parent-genome.fhr.fasta")).unwrap();
    // The same FHR parent without its checksum line: its header still
    // selects FHR, but no digest can be recomputed (R2).
    let no_checksum: Vec<u8> = genome
        .split_inclusive(|b| *b == b'\n')
        .filter(|line| !line.starts_with(b";~checksum:"))
        .flatten()
        .copied()
        .collect();
    assert_ne!(no_checksum, genome);
    let garbage = b"not a sequence file at all\n>only\nACGT\n".to_vec();
    let fht_minimal = std::fs::read(base.join("valid/fht-v070-fasta-minimal.fht.fasta")).unwrap();
    let run = |parents: &[ParentInput<'_>]| {
        engine
            .verify_parent_links(&target, parents, &ParentLinkOptions::default())
            .unwrap()
    };

    // P2. Reference: `derivedFrom[0] FHR transcribedFrom: not checked
    // (p2-nochecksum.fhr.fasta: Expected exactly one scalar checksum header
    // line)`, exit 0. A typed parent without a digest is never compared.
    let p2 = run(&[ParentInput::new("p2-nochecksum.fhr.fasta", &no_checksum)]);
    assert_eq!(
        p2.parents[0]
            .report
            .selection
            .as_ref()
            .map(|s| s.header_type.as_str()),
        Some("FHR"),
        "the vector must keep a selectable FHR header"
    );
    assert_eq!(
        p2.claims[0].verdict,
        ClaimVerdict::NotChecked {
            reason: NotCheckedReason::NoReadableParentOfType {
                header_type: "FHR".into(),
                unreadable: vec![0],
            }
        }
    );
    assert!(matches!(
        p2.parents[0].disposition,
        ParentDisposition::Unchecked { .. }
    ));
    assert!(
        p2.parents[0]
            .report
            .checksum
            .as_ref()
            .and_then(|c| c.computed.as_ref())
            .is_none()
    );
    assert_eq!(p2.status, ParentLinkStatus::NotRun);
    assert!(
        !p2.diagnostics
            .iter()
            .any(|d| d.code == "C3.link-checksum-mismatch")
    );
    let p2_strict = engine
        .verify_parent_links(
            &target,
            &[ParentInput::new("p2-nochecksum.fhr.fasta", &no_checksum)],
            &strict_options(),
        )
        .unwrap();
    assert_eq!(p2_strict.status, ParentLinkStatus::Fail);

    // P3. Reference: `not matched (parent-genome.fhr.fasta has checksum
    // pdDy…=)`, `parent-genome.fhr.fasta: not a recorded parent`,
    // `garbage.fasta: not checked (No ;~ FHR metadata header found)`, exit 3.
    // Only the digestible parent is compared; it is ComparedNoMatch, which the
    // CLI projection prints as "not a recorded parent".
    let p3 = run(&[
        ParentInput::new("parent-genome.fhr.fasta", &genome),
        ParentInput::new("garbage.fasta", &garbage),
    ]);
    assert_eq!(
        p3.claims[0].verdict,
        ClaimVerdict::CheckedFail { compared: vec![0] }
    );
    assert_eq!(
        p3.parents[0].disposition,
        ParentDisposition::ComparedNoMatch
    );
    assert!(matches!(
        p3.parents[1].disposition,
        ParentDisposition::Unchecked { .. }
    ));
    assert_eq!(p3.status, ParentLinkStatus::Fail);
    assert_eq!(p3.diagnostic_parents.len(), p3.diagnostics.len());
    let mismatch = p3
        .diagnostics
        .iter()
        .position(|d| d.code == "C3.link-checksum-mismatch")
        .unwrap();
    assert!(
        p3.diagnostics[mismatch]
            .message
            .contains("compared: parent-genome.fhr.fasta)")
    );
    assert_eq!(p3.diagnostic_parents[mismatch], None);
    assert!(
        p3.diagnostics
            .iter()
            .zip(&p3.diagnostic_parents)
            .any(|(d, p)| d.code == "C3.parent-not-recorded" && *p == Some(0))
    );

    // NotRecorded stays for a digestible parent nobody compared. Reference:
    // `not checked (no supplied file of that header type)`,
    // `fht-minimal.fht.fasta: not a recorded parent`, exit 0.
    let other = run(&[ParentInput::new("fht-minimal.fht.fasta", &fht_minimal)]);
    assert_eq!(
        other.claims[0].verdict,
        ClaimVerdict::NotChecked {
            reason: NotCheckedReason::NoSuppliedParentOfType {
                header_type: "FHR".into()
            }
        }
    );
    assert_eq!(other.parents[0].disposition, ParentDisposition::NotRecorded);
    assert_eq!(other.status, ParentLinkStatus::NotRun);

    // Index identity: duplicate labels stay distinguishable. Reference (two
    // paths dupA/dup.fasta, dupB/dup.fasta): `not matched (dupA/dup.fasta …)`,
    // `dupA/dup.fasta: not a recorded parent`, `dupB/dup.fasta: not checked`.
    let dup = run(&[
        ParentInput::new("dup.fasta", &genome),
        ParentInput::new("dup.fasta", &garbage),
    ]);
    assert_eq!(
        dup.claims[0].verdict,
        ClaimVerdict::CheckedFail { compared: vec![0] }
    );
    assert_eq!(dup.parents[0].label, dup.parents[1].label);
    assert_eq!(
        dup.parents[0].disposition,
        ParentDisposition::ComparedNoMatch
    );
    assert!(matches!(
        dup.parents[1].disposition,
        ParentDisposition::Unchecked { .. }
    ));
    // Info-2: each row keeps the parent's own report; it never moves the
    // aggregate status.
    let digest = |row: &fair_bioheaders_tools::ParentRow| {
        row.report
            .checksum
            .as_ref()
            .and_then(|c| c.computed.clone())
    };
    assert!(digest(&dup.parents[0]).is_some());
    assert!(digest(&dup.parents[1]).is_none());
    assert_eq!(dup.parents[1].report.outcome, Outcome::Invalid);

    // V5 fallback: a parent whose `schema` is not a FAIR-bioHeaders URL is
    // read as FHR by selection rule V5, but the reference leaves it untyped
    // (`_parent` returns header type None), so it is never compared. The
    // dev-tree FHT file cites a raw GitHub `fht.json`. Reference:
    // `not checked (no supplied file of that header type)`,
    // `fht-minimal.fht.fasta: not a recorded parent`, exit 0.
    let foreign = std::fs::read(dev.join("valid/fht-fasta-minimal.fht.fasta")).unwrap();
    let v5 = run(&[ParentInput::new("fht-minimal.fht.fasta", &foreign)]);
    assert_eq!(
        v5.parents[0].report.selection.as_ref().map(|s| s.rule),
        Some("V5")
    );
    assert!(digest(&v5.parents[0]).is_some());
    assert_eq!(
        v5.claims[0].verdict,
        ClaimVerdict::NotChecked {
            reason: NotCheckedReason::NoSuppliedParentOfType {
                header_type: "FHR".into()
            }
        }
    );
    assert_eq!(v5.parents[0].disposition, ParentDisposition::NotRecorded);
}

/// Precedence RecordedMatch > ComparedNoMatch: a parent that answers one
/// claim and is compared by another failing claim of the same type is a
/// recorded match. The target is the mixed-verdicts vector with its second
/// claim retyped to FHR (relationship `transcribedFrom`, which the FHT
/// schema allows for an FHR parent) and its checksum line restamped by the engine's own
/// recomputation. Reference: claim 0 `matched (parent-genome.fhr.fasta)`,
/// claim 1 `not matched (parent-genome.fhr.fasta has checksum …)`, no
/// "not a recorded parent" line (the path is in `used`), exit 3.
#[test]
fn c3_recorded_match_wins_over_compared() {
    let Some(root) = corpus::locate(&C_FHT) else {
        return;
    };
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    let engine = Engine::new().unwrap();
    let genome = std::fs::read(dev.join("parents/parent-genome.fhr.fasta")).unwrap();
    let mixed = String::from_utf8(
        std::fs::read(base.join("invalid/fht-v070-fasta-parent-mixed-verdicts.fht.fasta")).unwrap(),
    )
    .unwrap();
    let retyped = mixed
        .replacen(";~- headerType: FHT", ";~- headerType: FHR", 1)
        .replacen(
            ";~  relationship: filteredFrom",
            ";~  relationship: transcribedFrom",
            1,
        );
    assert_ne!(retyped, mixed);
    let computed = engine
        .verify_bytes(Operation::Verify, Container::Fasta, retyped.as_bytes())
        .unwrap()
        .checksum
        .and_then(|c| c.computed)
        .unwrap();
    let target: String = retyped
        .split_inclusive('\n')
        .map(|line| {
            if line.starts_with(";~checksum:") {
                format!(";~checksum: {computed}\n")
            } else {
                line.to_owned()
            }
        })
        .collect();
    let report = engine
        .verify_parent_links(
            target.as_bytes(),
            &[ParentInput::new("parent-genome.fhr.fasta", &genome)],
            &ParentLinkOptions::default(),
        )
        .unwrap();
    assert_eq!(
        report.target,
        Outcome::Valid,
        "{:?}",
        report.target_report.diagnostics
    );
    assert_eq!(
        report.claims[0].verdict,
        ClaimVerdict::CheckedPass { parents: vec![0] }
    );
    assert_eq!(
        report.claims[1].verdict,
        ClaimVerdict::CheckedFail { compared: vec![0] }
    );
    assert_eq!(
        report.parents[0].disposition,
        ParentDisposition::RecordedMatch
    );
    assert_eq!(report.status, ParentLinkStatus::Fail);
}

/// Ratification conditions 2, 3 and 5: limits are call errors (raisable
/// through engine limits), labels are escaped in message text only, and
/// every input takes a container.
#[test]
fn c3_limits_escaping_and_containers() {
    use fair_bioheaders_tools::{EngineBuilder, EngineError, LimitKind};
    let Some(root) = corpus::locate(&C_FHT) else {
        return;
    };
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    let engine = Engine::new().unwrap();
    let target =
        std::fs::read(base.join("invalid/fht-v070-fasta-parent-mismatched.fht.fasta")).unwrap();
    let genome = std::fs::read(dev.join("parents/parent-genome.fhr.fasta")).unwrap();

    // Label limit (default 4096 bytes): 4096 is accepted, 4097 refused.
    let ok_label = "a".repeat(4096);
    let long_label = "a".repeat(4097);
    assert!(
        engine
            .verify_parent_links(
                &target,
                &[ParentInput::new(&ok_label, &genome)],
                &ParentLinkOptions::default()
            )
            .is_ok()
    );
    let err = engine
        .verify_parent_links(
            &target,
            &[ParentInput::new(&long_label, &genome)],
            &ParentLinkOptions::default(),
        )
        .unwrap_err();
    assert!(
        matches!(err, EngineError::InvalidArgument { .. }),
        "{err:?}"
    );
    // The error names the index and sizes, never the label text.
    assert!(!err.to_string().contains("aaaa"));
    let raised = EngineBuilder::new()
        .raise_limit(LimitKind::ParentLinkLabelBytes, 8192)
        .build()
        .unwrap();
    assert!(
        raised
            .verify_parent_links(
                &target,
                &[ParentInput::new(&long_label, &genome)],
                &ParentLinkOptions::default()
            )
            .is_ok()
    );
    assert!(
        EngineBuilder::new()
            .limit(LimitKind::ParentLinkLabelBytes, 8192)
            .build()
            .is_err(),
        "raising needs raise_limit"
    );

    // Parent-count limit (default 4096), checked before any input is read.
    let empty: &[u8] = b"";
    let many: Vec<ParentInput<'_>> = (0..4097).map(|_| ParentInput::new("p", empty)).collect();
    let err = engine
        .verify_parent_links(&target, &many, &ParentLinkOptions::default())
        .unwrap_err();
    assert!(
        matches!(err, EngineError::InvalidArgument { .. }),
        "{err:?}"
    );
    let two = EngineBuilder::new()
        .limit(LimitKind::ParentLinkParents, 2)
        .build()
        .unwrap();
    assert!(
        two.verify_parent_links(&target, &many[..3], &ParentLinkOptions::default())
            .is_err()
    );
    let at_limit = two
        .verify_parent_links(&target, &many[..2], &ParentLinkOptions::default())
        .unwrap();
    // Zero-length parent data: no header, so Unchecked with `no-header`-class
    // first error, and the claim is NotChecked.
    assert!(matches!(
        at_limit.parents[0].disposition,
        ParentDisposition::Unchecked { .. }
    ));

    // Escaping: message text escapes controls and bidi; the row is verbatim.
    let hostile = "evil\n\u{1b}[2J\u{202e}af.lper";
    let garbage = b"no header here\n".to_vec();
    let escaped = engine
        .verify_parent_links(
            &target,
            &[
                ParentInput::new(hostile, &genome),
                ParentInput::new(hostile, &garbage),
            ],
            &ParentLinkOptions::default(),
        )
        .unwrap();
    assert_eq!(escaped.parents[0].label, hostile);
    for d in &escaped.diagnostics {
        assert!(
            !d.message.contains('\n')
                && !d.message.contains('\u{1b}')
                && !d.message.contains('\u{202e}'),
            "unescaped label in {:?}",
            d.message
        );
    }
    assert!(
        escaped
            .diagnostics
            .iter()
            .any(|d| d.message.contains("evil\\x0a\\x1b[2J\\u202eaf.lper"))
    );

    // Containers: an explicit container is honoured for the target and each
    // parent (GFA for a FASTA parent cannot frame it, so it is Unchecked).
    let as_gfa = engine
        .verify_parent_links(
            &target,
            &[ParentInput {
                label: "parent-genome.fhr.fasta",
                container: Container::Gfa,
                bytes: &genome,
            }],
            &ParentLinkOptions::default(),
        )
        .unwrap();
    assert_eq!(as_gfa.parents[0].report.container, Container::Gfa);
    let as_fasta = engine
        .verify_parent_links(
            &target,
            &[ParentInput {
                label: "parent-genome.fhr.fasta",
                container: Container::Fasta,
                bytes: &genome,
            }],
            &ParentLinkOptions {
                target_container: Container::Fasta,
                ..ParentLinkOptions::default()
            },
        )
        .unwrap();
    assert_eq!(as_fasta.target_report.container, Container::Fasta);
    assert_eq!(
        as_fasta.parents[0].disposition,
        ParentDisposition::ComparedNoMatch
    );
}

/// Rewrite text in a FASTA record and restamp its checksum line with the
/// engine's own recomputation (test vectors only).
fn restamp(engine: &Engine, text: &str, subs: &[(&str, &str)]) -> String {
    let mut text = text.to_owned();
    for (old, new) in subs {
        assert!(text.contains(old), "{old}");
        text = text.replacen(old, new, 1);
    }
    let computed = engine
        .verify_bytes(Operation::Verify, Container::Fasta, text.as_bytes())
        .unwrap()
        .checksum
        .and_then(|c| c.computed)
        .unwrap();
    text.split_inclusive('\n')
        .map(|line| {
            if line.starts_with(";~checksum:") {
                format!(";~checksum: {computed}\n")
            } else {
                line.to_owned()
            }
        })
        .collect()
}

/// Review of #241, finding 2: a parent whose `schema` parses as a
/// FAIR-bioHeaders URL naming a release this engine does not bundle (V4
/// unsupported) is typed by that parse, as the reference does. Reference
/// (Tools-Python `cli.py` at `702d7d9`, same output at `d104742`) on the
/// same bytes: `not matched (v4-w3id.fhr.fasta has checksum
/// kl/WOuj6zm8XoSHrJSfPE3QCAlcw3GLWzHNLB2G8iI4=)`, `not a recorded parent`,
/// exit 3; likewise for the `refs/tags/v0.5.0` raw URL (`mWrbfpng…`).
#[test]
fn c3_v4_unsupported_parents_are_typed_as_the_reference() {
    let Some(root) = corpus::locate(&C_FHT) else {
        return;
    };
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    let engine = Engine::new().unwrap();
    let target =
        std::fs::read(base.join("invalid/fht-v070-fasta-parent-mismatched.fht.fasta")).unwrap();
    let genome =
        String::from_utf8(std::fs::read(dev.join("parents/parent-genome.fhr.fasta")).unwrap())
            .unwrap();
    let schema = ";~schema: https://w3id.org/fair-bioheaders/fhr/v0.5.0";
    for (url, reference_digest) in [
        (
            "https://w3id.org/fair-bioheaders/fhr/v9.9.9",
            "kl/WOuj6zm8XoSHrJSfPE3QCAlcw3GLWzHNLB2G8iI4=",
        ),
        (
            "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/refs/tags/v0.5.0/fhr.json",
            "mWrbfpngpgU7iNFond5CK+4X37yshYqZLa82jOAKpB8=",
        ),
    ] {
        let parent = restamp(&engine, &genome, &[(schema, &format!(";~schema: {url}"))]);
        let report = engine
            .verify_parent_links(
                &target,
                &[ParentInput::new("v4.fhr.fasta", parent.as_bytes())],
                &ParentLinkOptions::default(),
            )
            .unwrap();
        let row = &report.parents[0];
        assert_eq!(row.report.selection, None, "{url} must be V4-unsupported");
        assert_eq!(
            row.report
                .checksum
                .as_ref()
                .and_then(|c| c.computed.as_deref()),
            Some(reference_digest),
            "{url}: digest differs from the reference's"
        );
        assert_eq!(
            report.claims[0].verdict,
            ClaimVerdict::CheckedFail { compared: vec![0] },
            "{url}"
        );
        assert_eq!(row.disposition, ParentDisposition::ComparedNoMatch);
        assert_eq!(report.status, ParentLinkStatus::Fail);
    }
}

/// Review of #241, finding 3: the legacy `/fhr.json` suffix rule is not
/// reproduced (ratification 7263775462; it retires at #215). A parent whose
/// `schema` is a non-FAIR-bioHeaders URL ending in `/fhr.json` (here an old
/// FFRGS raw URL) is untyped, so a same-type mismatch is `not-run` where the
/// reference says `not matched` (exit 3), while a digest match still passes
/// exactly as in the reference (`matched (legacy.fhr.fasta)`, exit 0).
/// Reference digest of the legacy parent: `BrWXf1ym…U2Xo=`.
#[test]
fn c3_legacy_fhr_json_suffix_is_a_recorded_divergence() {
    let Some(root) = corpus::locate(&C_FHT) else {
        return;
    };
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    let engine = Engine::new().unwrap();
    let target = String::from_utf8(
        std::fs::read(base.join("invalid/fht-v070-fasta-parent-mismatched.fht.fasta")).unwrap(),
    )
    .unwrap();
    let genome =
        String::from_utf8(std::fs::read(dev.join("parents/parent-genome.fhr.fasta")).unwrap())
            .unwrap();
    let legacy = restamp(
        &engine,
        &genome,
        &[(
            ";~schema: https://w3id.org/fair-bioheaders/fhr/v0.5.0",
            ";~schema: https://raw.githubusercontent.com/FFRGS/FFRGS-Specification/main/fhr.json",
        )],
    );
    let parent = [ParentInput::new("legacy.fhr.fasta", legacy.as_bytes())];
    let digest = engine
        .verify_bytes(Operation::Verify, Container::Fasta, legacy.as_bytes())
        .unwrap()
        .checksum
        .and_then(|c| c.computed)
        .unwrap();
    assert_eq!(digest, "BrWXf1ymxBJnq2/1LQ9LKORc9mxbTBSEANCRYX3U2Xo=");
    // Mismatch: not-run here (reference: fail, exit 3).
    let mismatch = engine
        .verify_parent_links(target.as_bytes(), &parent, &ParentLinkOptions::default())
        .unwrap();
    assert_eq!(
        mismatch.claims[0].verdict,
        ClaimVerdict::NotChecked {
            reason: NotCheckedReason::NoSuppliedParentOfType {
                header_type: "FHR".into()
            }
        }
    );
    assert_eq!(
        mismatch.parents[0].disposition,
        ParentDisposition::NotRecorded
    );
    assert_eq!(mismatch.status, ParentLinkStatus::NotRun);
    // Match: passes, as in the reference.
    let claimed = target
        .split_inclusive('\n')
        .find(|l| l.starts_with(";~  checksum: "))
        .unwrap()
        .trim_end()
        .trim_start_matches(";~  checksum: ")
        .to_owned();
    let matching = restamp(&engine, &target, &[(&claimed, &format!("'{digest}'"))]);
    let pass = engine
        .verify_parent_links(matching.as_bytes(), &parent, &ParentLinkOptions::default())
        .unwrap();
    assert_eq!(
        pass.claims[0].verdict,
        ClaimVerdict::CheckedPass { parents: vec![0] }
    );
    assert_eq!(pass.status, ParentLinkStatus::Pass);
}

/// Review of #241, finding 1: message text stays bounded however many
/// claims and parents, and however hostile the labels (16 claims × 512
/// same-type parents with 4096-byte ESC labels produced 143 MB before the
/// cap). The structured `compared` indices still list every parent.
#[test]
fn c3_message_text_is_bounded() {
    let Some(root) = corpus::locate(&C_FHT) else {
        return;
    };
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    let engine = Engine::new().unwrap();
    let mismatched = String::from_utf8(
        std::fs::read(base.join("invalid/fht-v070-fasta-parent-mismatched.fht.fasta")).unwrap(),
    )
    .unwrap();
    let genome = std::fs::read(dev.join("parents/parent-genome.fhr.fasta")).unwrap();
    // Sixteen FHR claims with distinct (wrong) checksums.
    let block: String = (0..16)
        .map(|i| {
            format!(
                ";~- headerType: FHR\n;~  checksum: '{i:02}AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA='\n\
                 ;~  relationship: transcribedFrom\n"
            )
        })
        .collect();
    let mut target = String::new();
    let mut in_block = false;
    for line in mismatched.split_inclusive('\n') {
        if line.starts_with(";~derivedFrom:") {
            target.push_str(line);
            target.push_str(&block);
            in_block = true;
        } else if in_block && line.starts_with(";~ ") || in_block && line.starts_with(";~-") {
            continue;
        } else {
            in_block = false;
            target.push_str(line);
        }
    }
    let label = "\u{1b}".repeat(4096);
    let parents: Vec<ParentInput<'_>> = (0..512)
        .map(|_| ParentInput::new(&label, &genome))
        .collect();
    let report = engine
        .verify_parent_links(target.as_bytes(), &parents, &ParentLinkOptions::default())
        .unwrap();
    assert_eq!(report.claims.len(), 16);
    for claim in &report.claims {
        match &claim.verdict {
            ClaimVerdict::CheckedFail { compared } => assert_eq!(compared.len(), 512),
            other => panic!("expected a compared fail, got {other:?}"),
        }
    }
    let total: usize = report.diagnostics.iter().map(|d| d.message.len()).sum();
    let longest = report
        .diagnostics
        .iter()
        .map(|d| d.message.len())
        .max()
        .unwrap();
    // 16 claim messages of at most 8 cut labels, and 512 parent messages of
    // one cut label each: well under 2 MB (was 143 MB).
    assert!(longest < 16 * 1024, "longest message {longest} bytes");
    assert!(total < 2 * 1024 * 1024, "total message text {total} bytes");
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.message.contains("and 504 more"))
    );
    assert_eq!(
        report.parents[0].label, label,
        "structured labels stay whole"
    );
}
