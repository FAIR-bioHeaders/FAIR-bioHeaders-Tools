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
                    .map(|(label, bytes)| ParentInput { label, bytes })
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
                            if parents.iter().any(|p| p == label) => {}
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
    let parent = [ParentInput {
        label: "parents/parent-genome.fhr.fasta",
        bytes: &parent_bytes,
    }];
    let none: [ParentInput<'_>; 0] = [];
    let tolerant = engine
        .verify_parent_links(&bytes, &none, &ParentLinkOptions::default())
        .unwrap();
    assert_eq!(tolerant.status, ParentLinkStatus::NotRun);
    assert!(!tolerant.all_checked_pass());
    let strict = engine
        .verify_parent_links(&bytes, &none, &ParentLinkOptions { require_all: true })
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
    let bgzf_parents = [ParentInput {
        label: "valid/fht-v070-fasta-bgzf.fht.fasta.gz",
        bytes: &bgzf,
    }];
    let via_bgzf = engine
        .verify_parent_links(&mixed, &bgzf_parents, &ParentLinkOptions::default())
        .unwrap();
    match &via_bgzf.claims[1].verdict {
        ClaimVerdict::CheckedFail { compared } => assert!(
            compared.iter().any(|c| c.ends_with(".fasta.gz")),
            "bgzf parent never compared: {compared:?}"
        ),
        other => panic!("expected compared fail via bgzf parent, got {other:?}"),
    }
    assert!(!matches!(
        via_bgzf.parents[0],
        ParentDisposition::Unchecked { .. }
    ));

    // (b) unreadable parent: garbage bytes yield no digest -> the claim is
    // NotChecked with the readable-parents-empty distinction, the parent
    // disposition is Unchecked, and C3.parent-unreadable appears exactly as
    // a Warning; status stays NotRun (tolerant) and Fail under require-all.
    let garbage = b"not a sequence file at all\n>only\nACGT\n".to_vec();
    let bad_parents = [ParentInput {
        label: "garbage.fasta",
        bytes: &garbage,
    }];
    let tolerant_bad = engine
        .verify_parent_links(&bytes, &bad_parents, &ParentLinkOptions::default())
        .unwrap();
    assert_eq!(tolerant_bad.status, ParentLinkStatus::NotRun);
    match &tolerant_bad.claims[0].verdict {
        ClaimVerdict::NotChecked {
            reason: NotCheckedReason::NoReadableParentOfType { unreadable, .. },
        } => assert!(unreadable.iter().any(|(l, _)| l == "garbage.fasta")),
        other => panic!("expected NoReadableParentOfType, got {other:?}"),
    }
    assert!(matches!(
        tolerant_bad.parents[0],
        ParentDisposition::Unchecked { .. }
    ));
    assert!(
        tolerant_bad
            .diagnostics
            .iter()
            .any(|d| d.code == "C3.parent-unreadable" && d.severity == Severity::Warning)
    );
    let strict_bad = engine
        .verify_parent_links(
            &bytes,
            &bad_parents,
            &ParentLinkOptions { require_all: true },
        )
        .unwrap();
    assert_eq!(strict_bad.status, ParentLinkStatus::Fail);
}
