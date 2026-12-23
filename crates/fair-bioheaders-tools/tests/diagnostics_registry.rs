// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The diagnostic registry (Tools#207 section 2): rules come from the pinned
//! specification, and codes are append-only against the committed snapshot.

mod corpus;

use fair_bioheaders_tools::diagnostics::REGISTRY;
use serde_json::{Value as Json, json};

#[test]
fn registry_rules_exist_in_the_pinned_specification() {
    let Some(root) = corpus::locate(&corpus::C_SOURCE) else {
        return;
    };
    let manifest = corpus::manifest(&root, &corpus::C_SOURCE);
    let rules = manifest["rules"].as_object().unwrap();
    // Rules new in the prepared v1.0.0 Specification (V8, specs/020) are in
    // that pinned manifest. `locate` fails when it is missing (always under
    // CI); only an explicit local FH_ALLOW_MISSING_CORPUS=1 skips, loudly.
    let v100 = corpus::locate(&corpus::C_V100).map(|root| corpus::manifest(&root, &corpus::C_V100));
    for entry in REGISTRY {
        if let Some(rule) = entry.rule {
            if rule == "V8" {
                match &v100 {
                    Some(v100) => assert!(
                        v100["rules"].as_object().unwrap().contains_key(rule),
                        "{}: rule {rule} is not in the pinned v1.0.0 manifest",
                        entry.code
                    ),
                    None => eprintln!("{}: rule {rule} NOT_RUN (C-V100 missing)", entry.code),
                }
                continue;
            }
            // C1 and C3 are FHT contract rules (pinned FHT conformance
            // README, "FHT's own rules are C1-C3"; C is unassigned in the
            // shared register), not rows of the shared manifest table.
            assert!(
                rule == "C1" || rule == "C3" || rules.contains_key(rule),
                "{}: rule {rule} is not in the pinned manifest",
                entry.code
            );
        }
    }
    let terms = std::fs::read_to_string(root.join("docs/TERMS.md")).unwrap_or_default();
    assert!(
        terms.contains("C1"),
        "C1 must be defined in the pinned docs/TERMS.md"
    );
    // C3 must be defined by the pinned FHT conformance source (the corpus
    // checkout is verified by commit and manifest digest elsewhere).
    let fht_readme =
        std::fs::read_to_string(root.join("drafts/fht/upstream/conformance/README.md"))
            .unwrap_or_default();
    assert!(
        fht_readme.contains("[C3] Parent-link verification"),
        "C3 must be defined in the pinned FHT conformance README"
    );
}

fn snapshot() -> Json {
    let entries: Vec<Json> = REGISTRY
        .iter()
        .map(|e| json!({"code": e.code, "rule": e.rule, "layer": e.layer.as_str(), "severity": e.severity.as_str()}))
        .collect();
    let mut snapshot = json!({"registryVersion": 1, "codes": entries});
    // The migrate vocabularies (specs/020 contracts/migrate.md M11.2), each
    // under its own key; `registryVersion` stays 1 (new keys are additions).
    for (key, values) in fair_bioheaders_tools::migrate::vocabularies() {
        snapshot[key] = json!(values);
    }
    snapshot
}

#[test]
fn codes_are_append_only() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("diagnostics.snapshot.json");
    let committed: Json =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("committed snapshot")).unwrap();
    let current = snapshot();
    for old in committed["codes"].as_array().unwrap() {
        let found = current["codes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["code"] == old["code"]);
        assert_eq!(
            found,
            Some(old),
            "code {} was removed or changed; codes are append-only",
            old["code"]
        );
    }
    // Every other key is a closed vocabulary: values are append-only too.
    for (key, old) in committed.as_object().unwrap() {
        if key == "codes" || key == "registryVersion" {
            continue;
        }
        let current_values = current[key]
            .as_array()
            .unwrap_or_else(|| panic!("vocabulary {key} was removed"));
        for value in old.as_array().unwrap() {
            assert!(
                current_values.contains(value),
                "{key}: {value} was removed or renamed; vocabularies are append-only"
            );
        }
    }
    if std::env::var("FH_UPDATE_SNAPSHOT").as_deref() == Ok("1") {
        std::fs::write(
            &path,
            serde_json::to_string_pretty(&current).unwrap() + "\n",
        )
        .unwrap();
    }
}
