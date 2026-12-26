// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cross-binding table of `tests/data/binding/` (specs/021 PR-07), read
//! by the C ABI's and the Wasm crate's tests (`#[path]`, as `corpus`).

use serde_json::Value as Json;

/// A file of the table's directory.
pub fn data(file: &str) -> Json {
    let dir = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../fair-bioheaders-tools/tests/data/binding/"
    );
    serde_json::from_slice(&std::fs::read(format!("{dir}{file}")).unwrap()).unwrap()
}

/// The options document of a case: its `options` text, or its `parts`
/// (`operations`, `edits` and `ledger` are JSON text) put together.
pub fn options_text(case: &Json) -> String {
    if let Some(text) = case["options"].as_str() {
        return text.to_owned();
    }
    let members: Vec<String> = case["parts"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(key, value)| match (key.as_str(), value) {
            ("operations" | "edits" | "ledger", Json::String(text)) => format!("\"{key}\":{text}"),
            _ => format!("\"{key}\":{value}"),
        })
        .collect();
    format!("{{{}}}", members.join(","))
}
