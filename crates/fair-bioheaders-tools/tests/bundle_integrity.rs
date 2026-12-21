// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The compiled-in contract bundle against its manifest (specs/020 P1):
//! every schema's bytes and SHA-256 equal the `files` entry recorded for it,
//! the compiled list and the manifest name the same files, every release row
//! and profile refers only to bundled files and releases, prepared releases
//! carry their specification commit, and the released consumer profiles keep
//! their bytes.

use serde_json::Value as Json;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

fn manifest() -> Json {
    serde_json::from_str(fair_bioheaders_tools_bundles::BUNDLE_JSON).expect("bundle.json")
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[test]
fn every_schema_matches_its_recorded_digest() {
    let manifest = manifest();
    let files = manifest["files"].as_object().expect("files");
    let compiled: BTreeSet<&str> = fair_bioheaders_tools_bundles::SCHEMAS
        .iter()
        .map(|(name, _)| *name)
        .collect();
    let recorded: BTreeSet<&str> = files.keys().map(String::as_str).collect();
    assert_eq!(compiled, recorded, "compiled schemas vs manifest files");
    for (name, bytes) in fair_bioheaders_tools_bundles::SCHEMAS {
        let entry = &files[*name];
        assert_eq!(
            entry["sha256"].as_str(),
            Some(sha256_hex(bytes).as_str()),
            "{name}"
        );
        assert_eq!(entry["bytes"].as_u64(), Some(bytes.len() as u64), "{name}");
        assert!(
            entry["repository"]
                .as_str()
                .is_some_and(|r| r.starts_with("FAIR-bioHeaders/")),
            "{name}: source repository"
        );
        assert!(
            ["released", "prepared", "draft, not acceptance"]
                .contains(&entry["label"].as_str().unwrap_or("")),
            "{name}: label"
        );
    }
}

#[test]
fn release_rows_and_profiles_refer_to_bundled_files() {
    let manifest = manifest();
    let files = manifest["files"].as_object().unwrap();
    let releases = manifest["releases"].as_object().unwrap();
    for (tag, row) in releases {
        for (kind, file) in row.as_object().unwrap() {
            let file = file.as_str().unwrap();
            assert!(files.contains_key(file), "{tag} {kind}: {file} not bundled");
            assert_eq!(
                manifest["contracts"][file]["type"].as_str(),
                Some(kind.as_str()),
                "{tag} {kind}: contract type of {file}"
            );
        }
    }
    for file in manifest["current"].as_object().unwrap().values() {
        assert!(files.contains_key(file.as_str().unwrap()));
    }
    for (id, text) in fair_bioheaders_tools_bundles::PROFILES {
        let profile: Json = serde_json::from_str(text).unwrap();
        assert_eq!(profile["id"].as_str(), Some(*id));
        let current = profile["currentRelease"].as_str().unwrap();
        assert!(releases.contains_key(current), "{id}: current {current}");
        for release in profile["releases"].as_array().unwrap() {
            let release = release.as_str().unwrap();
            assert!(
                releases.contains_key(release),
                "{id}: {release} not bundled"
            );
        }
    }
}

#[test]
fn prepared_releases_name_their_commit() {
    let manifest = manifest();
    let prepared = manifest["prepared"].as_object().expect("prepared");
    let expected: BTreeSet<&str> = ["v1.0.0"].into();
    assert_eq!(
        prepared.keys().map(String::as_str).collect::<BTreeSet<_>>(),
        expected
    );
    let commit = prepared["v1.0.0"]["commit"].as_str().unwrap();
    assert_eq!(commit, "6c898386505e4c6e50f3de13090cfbbe62a0db73");
    let row = manifest["releases"]["v1.0.0"].as_object().unwrap();
    let files = manifest["files"].as_object().unwrap();
    for (kind, file) in row {
        let entry = &files[file.as_str().unwrap()];
        if entry["label"] == "prepared" {
            assert_eq!(entry["commit"].as_str(), Some(commit), "{kind}");
        } else {
            // FHT 1.0 is carried unchanged from v0.7.0.
            assert_eq!(entry["label"].as_str(), Some("released"), "{kind}");
        }
    }
    for (name, entry) in files {
        if entry["label"] == "prepared" {
            assert!(
                row.values().any(|f| f.as_str() == Some(name.as_str())),
                "{name}: prepared but named by no prepared row"
            );
        }
    }
    let prepared_files: BTreeSet<&str> = files
        .iter()
        .filter(|(_, e)| e["label"] == "prepared")
        .map(|(n, _)| n.as_str())
        .collect();
    assert_eq!(
        prepared_files,
        ["fhgff3-2.0.json", "fhp-2.0.json", "fhr-3.0.json"].into()
    );
    // The contracts state the new majors.
    for (file, version) in [
        ("fhr-3.0.json", "3.0"),
        ("fhp-2.0.json", "2.0"),
        ("fhgff3-2.0.json", "2.0"),
    ] {
        let bytes = fair_bioheaders_tools_bundles::schema(file).unwrap();
        let schema: Json = serde_json::from_slice(bytes).unwrap();
        assert_eq!(
            schema["properties"]["schemaVersion"]["enum"],
            Json::Array(vec![Json::String(version.into())]),
            "{file}"
        );
        assert_eq!(
            manifest["contracts"][file]["version"].as_str(),
            Some(version)
        );
    }
}

/// The released consumer profiles keep their bytes (their SHA-256 is part of
/// every report's provenance); the default stays `python`, reading raw-main
/// as v0.8.0, until rule V8 lands (specs/020 P2).
#[test]
fn released_profiles_keep_their_bytes() {
    for (id, digest) in [
        (
            "python",
            "19ccc185793fec3b76917253d1d8ab8f250976866c1562d0384ba20df1e9b260",
        ),
        (
            "test-narrow",
            "56477876d5a7027073e51689852b78591dd44e3cd0f70e0e75791c7ee11342a3",
        ),
    ] {
        let text = fair_bioheaders_tools_bundles::profile(id).unwrap();
        assert_eq!(sha256_hex(text.as_bytes()), digest, "{id}");
    }
    let engine = fair_bioheaders_tools::Engine::new().unwrap();
    assert_eq!(engine.provenance().profile_id, "python");
}
