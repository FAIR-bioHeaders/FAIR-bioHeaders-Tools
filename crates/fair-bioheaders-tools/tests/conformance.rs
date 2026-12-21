// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! L1 conformance (Tools#208 section 2): the frozen v0.6.0 suite and the
//! pinned current suite, decided only against the specification manifests.

mod corpus;

use corpus::{C_FROZEN, C_HIST, C_SOURCE, C_V100, OUTSIDE_ENGINE, Pin, Run};
use fair_bioheaders_tools::{Engine, EngineBuilder};
use serde_json::Value as Json;
use std::collections::BTreeMap;

/// A retired historical expectation: (historical expected, rule, the
/// SHA-256 of the historical bytes the crosswalk retires).
type Retired = BTreeMap<String, (String, String, String)>;

/// Retired historical expectations from the pinned crosswalk (C-HIST).
fn crosswalk() -> Retired {
    let root = corpus::locate(&C_HIST).expect("crosswalk checkout");
    let json = corpus::manifest(&root, &C_HIST);
    json["cases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| {
            (
                c["id"].as_str().unwrap().to_owned(),
                (
                    c["expected"].as_str().unwrap().to_owned(),
                    c["rule"].as_str().unwrap_or_default().to_owned(),
                    c["oldSha256"].as_str().unwrap_or_default().to_owned(),
                ),
            )
        })
        .collect()
}

fn run_suite(
    pin: &Pin,
    expected_run: usize,
    expected_not_run: usize,
    retired: Option<&Retired>,
) -> Run {
    let Some(root) = corpus::locate(pin) else {
        return Run::default();
    };
    let manifest = corpus::manifest(&root, pin);
    let engine = Engine::new().expect("engine");
    let mut run = Run::default();
    for vector in manifest["vectors"].as_array().unwrap() {
        let id = vector["id"].as_str().unwrap();
        let format = vector["format"].as_str().unwrap();
        if OUTSIDE_ENGINE.contains(&format) {
            run.not_run(format, id, &format!("outside-engine-scope:{format}"));
            continue;
        }
        let result = corpus::check_vector(&engine, &root, vector).map(|_| ());
        // A retired historical expectation counts as superseded only when the
        // pinned crosswalk retires exactly this id and these bytes for R4 and
        // the engine rejects them under R4; anything else is a failure.
        if let (Err(_), Some(retired)) = (&result, retired) {
            if let Some((expected, rule, old_sha256)) = retired.get(id) {
                let bytes = std::fs::read(
                    root.join("conformance")
                        .join(vector["file"].as_str().unwrap()),
                )
                .unwrap();
                let container = corpus::container_for(format).unwrap();
                let report = engine
                    .verify_bytes(fair_bioheaders_tools::Operation::Verify, container, &bytes)
                    .unwrap();
                let r4 = report
                    .first_error()
                    .is_some_and(|d| d.code == "R4.non-canonical-checksum");
                let same_bytes = corpus::sha256_hex(&bytes) == *old_sha256;
                if expected == vector["expected"].as_str().unwrap()
                    && rule == "R4"
                    && same_bytes
                    && r4
                {
                    run.superseded(format, id);
                    continue;
                }
            }
        }
        run.record(format, id, result);
    }
    let receipt = run.write_receipt(pin, &engine);
    let (total, ran, passed, failed) = run.totals();
    eprintln!(
        "{}: total {total}, run {ran}, passed {passed}, failed {failed}; receipt {}",
        pin.label,
        receipt.display()
    );
    // Two-way accounting: every manifest vector is either run or declared NOT_RUN.
    assert_eq!(
        total, pin.count,
        "{}: vectors accounted for differ from the manifest",
        pin.label
    );
    assert_eq!(run.executed.len() + run.declared_not_run.len(), pin.count);
    assert!(ran > 0, "{}: zero vectors executed", pin.label);
    assert_eq!(
        run.declared_not_run.len(),
        expected_not_run,
        "{}: declared NOT_RUN count",
        pin.label
    );
    assert_eq!(ran, expected_run, "{}: executed count", pin.label);
    assert!(
        run.failures.is_empty(),
        "{}: {} failures:\n{}",
        pin.label,
        run.failures.len(),
        run.failures.join("\n")
    );
    assert_eq!(passed + run.superseded.len(), expected_run);
    run
}

/// G1 item 1, decided (option A, specification#296 comment 7206358624): the
/// frozen receipt is exactly 198 passed + 30 superseded-by-crosswalk + 63
/// NOT_RUN. The 30 are the valid vectors with the non-canonical historical
/// parent placeholder; each must be retired by the pinned crosswalk (id,
/// expectation and bytes) and rejected under R4, and the superseded set must
/// equal the crosswalk's valid retirements present in the frozen manifest.
#[test]
fn frozen_v060_suite() {
    let Some(root) = corpus::locate(&C_FROZEN) else {
        return;
    };
    let retired = crosswalk();
    let run = run_suite(&C_FROZEN, 228, 63, Some(&retired));
    let (_, _, passed, _) = run.totals();
    assert_eq!(passed, 198, "frozen passes");
    assert_eq!(run.superseded.len(), 30, "frozen superseded-by-crosswalk");
    let manifest = corpus::manifest(&root, &C_FROZEN);
    let in_manifest: std::collections::BTreeSet<&str> = manifest["vectors"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v["id"].as_str().unwrap())
        .collect();
    let valid_retired: std::collections::BTreeSet<&str> = retired
        .iter()
        .filter(|(id, (expected, _, _))| expected == "valid" && in_manifest.contains(id.as_str()))
        .map(|(id, _)| id.as_str())
        .collect();
    let superseded: std::collections::BTreeSet<&str> =
        run.superseded.iter().map(String::as_str).collect();
    assert_eq!(superseded, valid_retired, "superseded set vs crosswalk");
    let _: Option<Json> = None;
}

/// G1 item 2: all 254 run vectors pass (Clarification Q3).
#[test]
fn current_34bbe21a_suite() {
    let run = run_suite(&C_SOURCE, 254, 65, None);
    assert!(run.superseded.is_empty());
}

/// A vector of the prepared v1.0.0 suite the engine is known to get wrong
/// until a later PR of specs/020 lands.
struct Gap {
    id: &'static str,
    /// The specs/020 PR that fixes it.
    owner: &'static str,
    reason: &'static str,
    /// The exact wrong outcome observed (`check_vector`'s message): any other
    /// failure of a listed vector is a new failure, not the known gap.
    observed: &'static str,
}

/// The known gaps. The suite fails when a listed vector passes or fails
/// differently, so each PR removes its own entries, and engine 0.11.0 (P13)
/// requires the list to be empty.
const V100_GAPS: &[Gap] = &[
    Gap {
        id: "fasta-schema-raw-main-version-3-0",
        owner: "P2",
        reason: "raw-main selects v1.0.0 only with rule V8; the engine still reads raw-main as v0.8.0 (FHR 2.1)",
        observed: "expected valid, got invalid [SCHEMA.fhr (-): '3.0' is not one of ['2.0', '2.1']]",
    },
    Gap {
        id: "fasta-fhr3-raw-record-markers",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fasta-fhr3-raw-greater-than",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fasta-fhr3-raw-at-sign",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fasta-fhr3-folded-scalar-indicator",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fasta-fhr3-comment-at-sign",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fhp-fasta-fhp2-raw-record-markers",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
    Gap {
        id: "fhp-fasta-fhp2-comment-at-sign",
        owner: "P7",
        reason: "R11 is an error for a record that states FHR 3.0 or FHP 2.0 (FORMAT.md R11); the engine still warns",
        observed: "expected invalid (R11), got valid []",
    },
];

/// specs/020 P1: the prepared v1.0.0 suite at the pinned #331 head, read by
/// the `test-v1-prepared` profile (v1.0.0 by its versioned URLs; raw-main
/// still v0.8.0 until V8). Every run vector passes or is a listed gap.
#[test]
fn prepared_v100_suite() {
    let pin = &C_V100;
    let Some(root) = corpus::locate(pin) else {
        return;
    };
    let manifest = corpus::manifest(&root, pin);
    // The bundled v1.0.0 bytes are this checkout's (review L3).
    let bundle: Json =
        serde_json::from_str(fair_bioheaders_tools_bundles::BUNDLE_JSON).expect("bundle.json");
    for (kind, path) in [
        ("FHR", "fhr.json"),
        ("FHP", "fhp.json"),
        ("FHGFF3", "fhgff3.json"),
    ] {
        let file = bundle["releases"]["v1.0.0"][kind]
            .as_str()
            .expect("v1.0.0 row");
        let entry = &bundle["files"][file];
        let bytes = std::fs::read(root.join(path)).expect("contract in the checkout");
        assert_eq!(
            entry["sha256"].as_str(),
            Some(corpus::sha256_hex(&bytes).as_str()),
            "{file} vs {path} at {}",
            pin.commit
        );
        assert_eq!(entry["commit"].as_str(), Some(pin.commit), "{file}");
    }
    if let Some(prepared) = bundle["prepared"].get("v1.0.0") {
        assert_eq!(
            prepared["commit"].as_str(),
            Some(pin.commit),
            "prepared commit vs C_V100"
        );
    }
    let engine = EngineBuilder::new()
        .profile("test-v1-prepared")
        .build()
        .expect("engine");
    let gaps: BTreeMap<&str, &Gap> = V100_GAPS.iter().map(|g| (g.id, g)).collect();
    assert_eq!(gaps.len(), V100_GAPS.len(), "duplicate gap ids");
    let mut run = Run::default();
    let mut gapped = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for vector in manifest["vectors"].as_array().unwrap() {
        let id = vector["id"].as_str().unwrap();
        let format = vector["format"].as_str().unwrap();
        seen.insert(id);
        if OUTSIDE_ENGINE.contains(&format) {
            run.not_run(format, id, &format!("outside-engine-scope:{format}"));
            continue;
        }
        let result = corpus::check_vector(&engine, &root, vector).map(|_| ());
        match (gaps.get(id), result) {
            (Some(gap), Err(message)) if message == gap.observed => {
                gapped.push(id.to_owned());
                run.not_run(format, id, "known-gap:specs/020");
            }
            (Some(gap), Err(message)) => run.record(
                format,
                id,
                Err(format!(
                    "fails differently from its {} gap ({}): {message}; expected {}",
                    gap.owner, gap.reason, gap.observed
                )),
            ),
            (Some(gap), Ok(())) => run.record(
                format,
                id,
                Err(format!(
                    "passes now; remove its {} entry from V100_GAPS",
                    gap.owner
                )),
            ),
            (None, result) => run.record(format, id, result),
        }
    }
    for id in gaps.keys() {
        assert!(
            seen.contains(id),
            "V100_GAPS names {id}, which the manifest lacks"
        );
    }
    let receipt = run.write_receipt(pin, &engine);
    let (total, ran, passed, failed) = run.totals();
    eprintln!(
        "{}: total {total}, run {ran}, passed {passed}, failed {failed}, known gaps {}; receipt {}",
        pin.label,
        gapped.len(),
        receipt.display()
    );
    assert_eq!(total, pin.count, "{}: vectors accounted for", pin.label);
    assert!(
        run.failures.is_empty(),
        "{}: {} failures:\n{}",
        pin.label,
        run.failures.len(),
        run.failures.join("\n")
    );
    assert_eq!(gapped.len(), V100_GAPS.len());
    assert_eq!(
        run.declared_not_run.len(),
        69 + V100_GAPS.len(),
        "NOT_RUN count"
    );
    assert_eq!(ran, 401 - V100_GAPS.len(), "executed count");
}
