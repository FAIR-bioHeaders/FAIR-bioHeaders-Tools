// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cross-binding table (specs/021 PR-07, FR-003, FR-006) through the
//! native projection of the Wasm interface: every options document of
//! `crates/fair-bioheaders-tools/tests/data/binding/cases.json` gives the
//! code, reason, pointer and message written there. The C ABI and PyO3 run
//! the same table; where a binding differs today is in
//! `known-differences.json`, which must match exactly and may only shrink.

#[path = "../../fair-bioheaders-tools/tests/binding_table/mod.rs"]
mod binding_table;
use binding_table::{data, options_text};
use fhcore_wasm::api;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

/// The `FH_C_*` values of the containers the inputs name.
const CONTAINERS: [(&str, i32); 1] = [("fasta", 1)];

fn migrate(table: &Json, case: &Json) -> Json {
    let engine = match &case["engine"] {
        Json::Null => String::new(),
        engine => engine.to_string(),
    };
    let engine = api::engine_new(engine.as_bytes()).unwrap();
    let input = &table["inputs"][case["input"].as_str().unwrap()];
    let (_, container) = CONTAINERS
        .into_iter()
        .find(|(name, _)| input["container"] == *name)
        .unwrap();
    let text = input["text"].as_str().unwrap();
    let options = options_text(case);
    match api::migrate_bytes(&engine, container, text.as_bytes(), options.as_bytes()) {
        Ok((document, output)) => {
            let document: Json = serde_json::from_str(&document).unwrap();
            json!({
                "rc": 0,
                "status": document["status"],
                "applied": document["operations_applied"],
                "file": document["ledger_entry"]["file"],
                "output": !output.is_empty(),
            })
        }
        Err(failure) => {
            let document = failure.document.expect("an M9.2 document");
            let document: Json = serde_json::from_str(&document).unwrap();
            let error = &document["error"];
            let (code, message) = (error["code"].as_str(), error["message"].as_str());
            assert_eq!(document["status"], "usage-error");
            assert_eq!(error["kind"], "usage");
            assert_eq!(failure.reason, code);
            assert_eq!(
                failure.message,
                format!("{}: {}", code.unwrap(), message.unwrap())
            );
            json!({
                "rc": failure.code,
                "code": code,
                "pointer": error["pointer"],
                "message": message,
            })
        }
    }
}

fn engine(case: &Json) -> Json {
    let text = match case["text"].as_str() {
        Some(text) => text.to_owned(),
        None => case["options"].to_string(),
    };
    match api::engine_new(text.as_bytes()) {
        Ok(_) => json!({"rc": 0}),
        Err(failure) => json!({"rc": failure.code, "message": failure.message}),
    }
}

#[test]
fn the_table_through_the_wasm_interface() {
    let table = data("cases.json");
    let mut found = BTreeMap::new();
    let mut names = std::collections::BTreeSet::new();
    let migrates = table["migrate"].as_array().unwrap();
    let engines = table["engine"].as_array().unwrap();
    for (kind, cases) in [("migrate", migrates), ("engine", engines)] {
        for case in cases {
            let name = format!("{kind}/{}", case["name"].as_str().unwrap());
            let got = match kind {
                "migrate" => migrate(&table, case),
                _ => engine(case),
            };
            if got != case["expect"] {
                found.insert(name.clone(), got);
            }
            assert!(names.insert(name.clone()), "{name} is given twice");
        }
    }
    assert_eq!(names.len(), table["count"], "cases");
    let known = &data("known-differences.json")["wasm"];
    let found = serde_json::to_value(&found).unwrap();
    assert!(
        found == *known,
        "the differences from the table are not the known ones; found:\n{found:#}"
    );
}
