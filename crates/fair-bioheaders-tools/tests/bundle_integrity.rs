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

/// The `prepared` label is tied to the `prepared` table (review M1): a file
/// is labelled prepared exactly when a prepared release names it and it
/// came from that release's commit, and no released file claims a prepared
/// release's commit as its tag. Holds with or without prepared releases, so
/// it survives the tag refresh (P13).
#[test]
fn prepared_labels_follow_the_prepared_table() {
    let manifest = manifest();
    let empty = serde_json::Map::new();
    let prepared = manifest
        .get("prepared")
        .map(|p| p.as_object().expect("prepared is an object"))
        .unwrap_or(&empty);
    let files = manifest["files"].as_object().unwrap();
    let releases = manifest["releases"].as_object().unwrap();
    let mut owned = std::collections::BTreeMap::new();
    for (tag, row) in prepared {
        let commit = row["commit"].as_str().expect("prepared commit");
        assert_eq!(commit.len(), 40, "{tag}: full commit");
        let release = releases[tag]
            .as_object()
            .expect("prepared release has a row");
        for file in release.values() {
            let file = file.as_str().unwrap();
            if files[file]["label"] == "prepared" {
                owned.insert(file.to_owned(), commit.to_owned());
            }
        }
    }
    for (name, entry) in files {
        match owned.get(name) {
            Some(commit) => {
                assert_eq!(entry["commit"].as_str(), Some(commit.as_str()), "{name}");
                assert_eq!(entry["revision"].as_str(), Some(commit.as_str()), "{name}");
            }
            None => assert_ne!(
                entry["label"], "prepared",
                "{name}: prepared outside the table"
            ),
        }
        if entry["label"] == "released" {
            let revision = entry["revision"].as_str().unwrap();
            assert!(
                revision.starts_with('v') && !prepared.contains_key(revision),
                "{name}: released from {revision}"
            );
        }
    }
}

/// The v1.0.0 contracts state the new majors (prepared now, released after
/// the tag refresh).
#[test]
fn the_v1_contracts_state_the_new_majors() {
    let manifest = manifest();
    let row = manifest["releases"]["v1.0.0"]
        .as_object()
        .expect("v1.0.0 row");
    let expected = [
        ("FHR", "fhr-3.0.json", "3.0"),
        ("FHP", "fhp-2.0.json", "2.0"),
        ("FHGFF3", "fhgff3-2.0.json", "2.0"),
        ("FHT", "fht-1.0.json", "1.0"),
    ];
    assert_eq!(row.len(), expected.len());
    for (kind, file, version) in expected {
        assert_eq!(row[kind].as_str(), Some(file), "{kind}");
        assert_eq!(
            manifest["contracts"][file]["version"].as_str(),
            Some(version)
        );
        let bytes = fair_bioheaders_tools_bundles::schema(file).unwrap();
        let schema: Json = serde_json::from_slice(bytes).unwrap();
        assert_eq!(
            schema["properties"]["schemaVersion"]["enum"],
            Json::Array(vec![Json::String(version.into())]),
            "{file}"
        );
    }
    // FHT 1.0 is carried unchanged from v0.7.0.
    assert_eq!(manifest["files"]["fht-1.0.json"]["label"], "released");
}

/// The released consumer profiles keep their bytes (their SHA-256 is part of
/// every report's provenance); the default is `family-1` (specs/020 P2),
/// whose raw-main reads as v1.0.0 and which lists every bundled release.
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
    assert_eq!(engine.provenance().profile_id, "family-1");
    assert_eq!(fair_bioheaders_tools::DEFAULT_PROFILE, "family-1");
    let family: Json =
        serde_json::from_str(fair_bioheaders_tools_bundles::profile("family-1").unwrap()).unwrap();
    assert_eq!(family["currentRelease"], "v1.0.0");
    let listed: std::collections::BTreeSet<&str> = family["releases"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.as_str().unwrap())
        .collect();
    let manifest = manifest();
    let bundled: std::collections::BTreeSet<&str> = manifest["releases"]
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(listed, bundled);
}

/// Every report's `spec_commit` is the commit of the newest tagged release in
/// the bundle, never a prepared or an earlier one.
#[test]
fn provenance_names_the_newest_tagged_release() {
    let manifest = manifest();
    let key = |tag: &str| -> Vec<u32> {
        tag[1..]
            .split('.')
            .map(|part| part.parse().unwrap())
            .collect()
    };
    let newest = manifest["releases"]
        .as_object()
        .unwrap()
        .keys()
        .filter(|tag| manifest["prepared"].get(tag.as_str()).is_none())
        .max_by_key(|tag| key(tag))
        .unwrap();
    assert_eq!(manifest["currentRelease"], newest.as_str());
    assert_eq!(manifest["current"], manifest["releases"][newest]);
    let commit = manifest["specCommit"].as_str().unwrap();
    let engine = fair_bioheaders_tools::Engine::new().unwrap();
    assert_eq!(engine.provenance().spec_commit, commit);
    for entry in manifest["files"].as_object().unwrap().values() {
        if entry["revision"] == newest.as_str() {
            assert_eq!(entry["commit"], commit);
        }
    }
}
