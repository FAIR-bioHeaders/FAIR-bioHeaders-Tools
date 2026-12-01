// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! vitalStats parity (Tools#214, W2, inventory row 7): the reference's
//! `metadata.fasta_stats` over stripped FASTA, captured as DATA in
//! `corpus/vitalstats-parity.json` by
//! `specs/009-w2-writers/parity/generate_vitalstats_parity.py`. Statistics,
//! `gcContent` text (as the serializers write it), warnings and error
//! messages must equal the reference's; every input is also fed in small
//! chunks, which must not change the result.

mod corpus;

use data_encoding::BASE64;
use fair_bioheaders_tools::{Engine, FastaStats, VitalStatsError, serialize};
use std::path::{Path, PathBuf};

fn resolve(rel: &str) -> Option<PathBuf> {
    let p = match rel.strip_prefix("{REPO}/") {
        Some(r) => Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(r),
        None => {
            let (dir, rest) = rel.strip_prefix("{CORP}/")?.split_once('/')?;
            let env = match dir {
                "spec-34bbe21a" => "FH_SPEC_34BBE21A",
                "spec-v060" => "FH_SPEC_V060",
                _ => return None,
            };
            PathBuf::from(std::env::var_os(env)?).join(rest)
        }
    };
    p.exists().then_some(p)
}

/// The engine's result in the manifest's shape.
fn observed(engine: &Engine, bytes: &[u8]) -> serde_json::Value {
    match engine.vital_stats_bytes(bytes) {
        Ok((stats, warnings)) => {
            let mut object = serde_json::Map::new();
            if let fair_bioheaders_tools::Value::Object(items) = stats.to_value() {
                for (key, value) in items {
                    let json = if key == "gcContent" {
                        // The text the serializers write: Python's repr.
                        let text = serialize::json(&value).unwrap();
                        serde_json::Value::String(text.trim_end().to_owned())
                    } else {
                        value.to_json()
                    };
                    object.insert(key, json);
                }
            }
            // The host prefixes messages with its option name.
            let warnings: Vec<String> = warnings
                .iter()
                .map(|w| format!("--stats-from: {w}"))
                .collect();
            serde_json::json!({"stats": object, "warnings": warnings})
        }
        Err(VitalStatsError::Data(message)) => {
            serde_json::json!({"error": format!("--stats-from: {message}")})
        }
        Err(VitalStatsError::Framing(d)) => serde_json::json!({"error": d.message}),
        Err(VitalStatsError::Engine(e)) => serde_json::json!({"engine_error": e.to_string()}),
    }
}

fn input(entry: &serde_json::Value) -> Result<Vec<u8>, String> {
    if let Some(b64) = entry.get("input_base64").and_then(|v| v.as_str()) {
        return BASE64.decode(b64.as_bytes()).map_err(|e| e.to_string());
    }
    let rel = entry["file"].as_str().unwrap();
    let bytes = std::fs::read(resolve(rel).ok_or_else(|| format!("unresolvable {rel}"))?)
        .map_err(|e| e.to_string())?;
    if corpus::sha256_hex(&bytes) != entry["sha256"].as_str().unwrap() {
        return Err(format!("{rel}: input bytes drift from the manifest"));
    }
    Ok(bytes)
}

/// The reference's gzip message names the path; the engine reads bytes.
fn comparable(mut value: serde_json::Value) -> serde_json::Value {
    if let Some(text) = value.get("error").and_then(|e| e.as_str()) {
        if let Some(rest) = text.strip_prefix("Invalid gzip input ") {
            if let Some((_, reason)) = rest.split_once(": ") {
                value["error"] = format!("Invalid gzip input: {reason}").into();
            }
        }
    }
    value
}

fn check(engine: &Engine, entry: &serde_json::Value) -> Result<(), String> {
    let bytes = input(entry)?;
    let mut expected = entry.clone();
    let object = expected.as_object_mut().unwrap();
    for key in ["file", "sha256", "input_base64"] {
        object.remove(key);
    }
    if object
        .get("warnings")
        .is_some_and(|w| w.as_array().is_some_and(Vec::is_empty))
    {
        object.insert("warnings".into(), serde_json::json!([]));
    }
    let got = comparable(observed(engine, &bytes));
    if comparable(expected.clone()) != got {
        return Err(format!(
            "{}: differs\n  engine:    {got}\n  reference: {expected}",
            entry
                .get("file")
                .and_then(|f| f.as_str())
                .unwrap_or("(synthetic)")
        ));
    }
    // Chunk boundaries do not matter (plain inputs: the header-free bytes
    // are the input when it has no header).
    if got.get("stats").is_some() && !bytes.starts_with(b"\x1f\x8b") && !bytes.starts_with(b";~") {
        for size in [1, 2, 3, 7, 64] {
            let mut stats = FastaStats::new();
            for chunk in bytes.chunks(size) {
                stats
                    .feed(chunk)
                    .map_err(|e| format!("chunked {size}: {e}"))?;
            }
            let chunked = stats.result().map_err(|e| format!("chunked {size}: {e}"))?;
            let (whole, _) = engine.vital_stats_bytes(&bytes).unwrap();
            if chunked != whole {
                return Err(format!("chunk size {size} changes the result"));
            }
        }
    }
    Ok(())
}

fn manifest() -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/vitalstats-parity.json"),
        )
        .expect("committed vitalStats parity manifest"),
    )
    .unwrap()
}

#[test]
fn vital_stats_match_the_reference() {
    if corpus::locate(&corpus::C_SOURCE).is_none() || corpus::locate(&corpus::C_FROZEN).is_none() {
        return;
    }
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, manifest["count"].as_u64().unwrap());
    let engine = Engine::new().unwrap();
    let failures: Vec<String> = entries
        .iter()
        .filter_map(|e| check(&engine, e).err())
        .collect();
    for f in failures.iter().take(20) {
        eprintln!("{f}\n");
    }
    assert!(
        failures.is_empty(),
        "{} of {} entries differ",
        failures.len(),
        entries.len()
    );
    let results = entries.iter().filter(|e| e.get("stats").is_some()).count();
    assert!(results >= 600, "too few results compared: {results}");
}

#[test]
fn vital_stats_guard_fails_on_tampered_expectations() {
    let engine = Engine::new().unwrap();
    let mut checked = 0;
    for original in manifest()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e.get("input_base64").is_some() && e.get("stats").is_some())
        .step_by(5)
    {
        let mut tampered = original.clone();
        let total = tampered["stats"]["totalBasePairs"].as_u64().unwrap();
        tampered["stats"]["totalBasePairs"] = (total + 1).into();
        assert!(check(&engine, &tampered).is_err());
        let mut failing = original.clone();
        failing.as_object_mut().unwrap().remove("stats");
        failing["error"] = "--stats-from: reference rejected this".into();
        assert!(check(&engine, &failing).is_err());
        checked += 2;
    }
    assert!(checked >= 40, "mutation sample too small: {checked}");
}
