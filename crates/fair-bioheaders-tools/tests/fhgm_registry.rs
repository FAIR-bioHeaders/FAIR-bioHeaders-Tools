// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The pinned FHGM contracts (Tools#214, W6 slice C): the engine's registry
//! rows are the toolkit's own, every digest describes the bundled bytes, and
//! every registered base is the engine's bundled release snapshot.

use fair_bioheaders_tools_bundles::{FHGM_FILES, FHGM_REGISTRY, fhgm_file, schema};
use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::path::Path;

fn hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn registry() -> Json {
    serde_json::from_str(FHGM_REGISTRY).unwrap()
}

fn entries(registry: &Json) -> [(&'static str, &Json); 2] {
    [
        ("modelContracts", &registry["modelContracts"]["FHGM"]),
        ("drafts", &registry["drafts"]["FHGM"]),
    ]
}

#[test]
fn every_file_row_describes_the_bundled_bytes() {
    let registry = registry();
    let mut named = std::collections::BTreeSet::new();
    for (section, entry) in entries(&registry) {
        for (kind, row) in entry["files"].as_object().unwrap() {
            let file = row["file"].as_str().unwrap();
            let bytes =
                fhgm_file(file).unwrap_or_else(|| panic!("{section} {kind}: {file} is bundled"));
            assert_eq!(hex(bytes), row["sha256"], "{section} {kind} sha256");
            assert_eq!(
                bytes.len() as u64,
                row["bytes"].as_u64().unwrap(),
                "{section} {kind} bytes"
            );
            named.insert(file);
        }
        for base in entry["bases"].as_array().unwrap() {
            let file = base["file"].as_str().unwrap();
            let bytes = schema(file.strip_prefix("schemas/").unwrap()).unwrap();
            assert_eq!(hex(bytes), base["sha256"], "{section} base {file}");
            assert_eq!(bytes.len() as u64, base["bytes"].as_u64().unwrap());
        }
    }
    let bundled: std::collections::BTreeSet<&str> = FHGM_FILES.iter().map(|(n, _)| *n).collect();
    assert_eq!(named, bundled, "every bundled FHGM file is a registry row");
}

#[test]
fn native_row_is_the_published_contract() {
    let registry = registry();
    let native = &registry["modelContracts"]["FHGM"];
    assert_eq!(native["status"], "released");
    assert_eq!(native["modelContractVersion"], "0.1");
    assert_eq!(native["release"], "v0.8.0");
    assert_eq!(
        native["identifier"],
        "https://w3id.org/fair-bioheaders/model-contracts/fhgm/0.1"
    );
    assert_eq!(
        native["files"]["record"]["sha256"],
        "56c0a5a91e9e56c50c0919a375505c01f52bce5f1792841c40b87b1cd18e9336"
    );
    assert_eq!(registry["drafts"]["FHGM"]["status"], "draft");
}

/// The rows are the in-repository toolkit's (`bioheaders/schemas/bundled.json`)
/// and the bytes are its `bioheaders/schemas` files, when the repository is
/// present (a packaged crate has only its own copy). Under CI it must be.
#[test]
fn rows_and_bytes_are_the_toolkit_bundle() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let bundled = root.join("bioheaders/schemas/bundled.json");
    let Ok(text) = std::fs::read_to_string(&bundled) else {
        // Outside the repository (a packaged crate) there is nothing to
        // compare; in CI the repository is always there.
        assert!(
            std::env::var_os("CI").is_none(),
            "{} is missing under CI",
            bundled.display()
        );
        return;
    };
    let toolkit: Json = serde_json::from_str(&text).unwrap();
    let registry = registry();
    assert_eq!(
        registry["modelContracts"]["FHGM"],
        toolkit["modelContracts"]["FHGM"]
    );
    assert_eq!(registry["drafts"]["FHGM"], toolkit["drafts"]["FHGM"]);
    for (file, bytes) in FHGM_FILES {
        let theirs = std::fs::read(root.join("bioheaders").join(file)).unwrap();
        assert_eq!(&theirs[..], *bytes, "{file}");
    }
}
