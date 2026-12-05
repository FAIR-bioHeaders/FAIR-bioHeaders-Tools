// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The Wasm workspace has its own lockfile (specs/017, research R4). It must
//! never resolve a crate to a version the native build does not use, and
//! the crate's version follows the engine's.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

fn packages(lock: &str) -> BTreeMap<String, BTreeSet<String>> {
    let mut out: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut name = None;
    for line in lock.lines() {
        if let Some(n) = line.strip_prefix("name = ") {
            name = Some(n.trim_matches('"').to_owned());
        } else if let (Some(v), Some(n)) = (line.strip_prefix("version = "), name.take()) {
            out.entry(n)
                .or_default()
                .insert(v.trim_matches('"').to_owned());
        }
    }
    out
}

#[test]
fn shared_packages_have_the_native_versions() {
    let here = Path::new(env!("CARGO_MANIFEST_DIR"));
    let wasm = packages(&std::fs::read_to_string(here.join("Cargo.lock")).unwrap());
    let native = packages(&std::fs::read_to_string(here.join("../../Cargo.lock")).unwrap());
    let mut drift = Vec::new();
    for (name, versions) in &wasm {
        if name == "fair-bioheaders-tools-wasm" {
            continue;
        }
        match native.get(name) {
            Some(n) if versions.is_subset(n) => {}
            Some(n) => drift.push(format!("{name}: wasm {versions:?}, native {n:?}")),
            None => drift.push(format!("{name}: not in the native lockfile")),
        }
    }
    assert!(
        drift.is_empty(),
        "the Wasm lockfile drifted:\n{}",
        drift.join("\n")
    );
}

#[test]
fn version_follows_the_engine() {
    assert_eq!(
        env!("CARGO_PKG_VERSION"),
        fair_bioheaders_tools::Engine::version()
    );
}

/// The npm package and the Maven artifact carry the same version as the
/// crate (the Maven one as `-SNAPSHOT` until it is released), so a release
/// bump cannot miss one of them (release/ENGINE-RELEASE.md).
#[test]
fn host_package_versions_follow_the_crate() {
    let here = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let version = env!("CARGO_PKG_VERSION");
    let package: serde_json::Value =
        serde_json::from_slice(&std::fs::read(here.join("js/package.json")).unwrap()).unwrap();
    assert_eq!(package["version"], version, "js/package.json version");
    let pom = std::fs::read_to_string(here.join("java/pom.xml")).unwrap();
    // The project's own <version>: the first one after </artifactId> at the top level.
    let project = &pom[pom
        .find("<artifactId>fair-bioheaders-core-wasm</artifactId>")
        .unwrap()..];
    let start = project.find("<version>").unwrap() + "<version>".len();
    let pom_version = &project[start..start + project[start..].find('<').unwrap()];
    assert!(
        pom_version == version || pom_version == format!("{version}-SNAPSHOT"),
        "java/pom.xml version {pom_version} does not follow the crate's {version}"
    );
}
