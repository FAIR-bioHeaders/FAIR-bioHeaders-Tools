// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! vitalStats parity (Tools#214, W2, inventory row 7): the reference's
//! `metadata.fasta_stats` over stripped FASTA, captured as DATA in
//! `corpus/vitalstats-parity.json` by
//! `specs/009-w2-writers/parity/generate_vitalstats_parity.py`. Statistics,
//! `gcContent` text (as the serializers write it), warnings and error
//! messages must equal the reference's; every input (header-bearing and
//! gzip ones included) is also read through a reader that yields a few
//! bytes at a time, so the strip stage hands the statistics small chunks,
//! which must not change the result or the error.

mod corpus;

use data_encoding::BASE64;
use fair_bioheaders_tools::{Container, Engine, FastaStats, VitalStatsError, serialize};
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

/// A reader that yields at most `size` bytes per read.
struct Trickle<'a> {
    data: &'a [u8],
    size: usize,
}

impl std::io::Read for Trickle<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.data.len().min(self.size).min(buffer.len());
        buffer[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// The engine's result in the manifest's shape, reading `bytes` `size`
/// bytes at a time (`None`: all at once).
fn observed(engine: &Engine, bytes: &[u8], size: Option<usize>) -> serde_json::Value {
    let result = match size {
        None => engine.vital_stats_bytes(bytes),
        Some(size) => engine.vital_stats_reader(Trickle { data: bytes, size }),
    };
    match result {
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
        Err(VitalStatsError::OutOfMemory(m)) => serde_json::json!({"out_of_memory": m}),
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
    let got = comparable(observed(engine, &bytes, None));
    if comparable(expected.clone()) != got {
        return Err(format!(
            "{}: differs\n  engine:    {got}\n  reference: {expected}",
            entry
                .get("file")
                .and_then(|f| f.as_str())
                .unwrap_or("(synthetic)")
        ));
    }
    // Chunk boundaries do not matter, for any input: the strip stage (header
    // skipping, gzip/BGZF decoding) passes on what each small read gives it.
    for size in [1, 2, 3, 7, 64] {
        if comparable(observed(engine, &bytes, Some(size))) != got {
            return Err(format!(
                "{}: reading {size} bytes at a time changes the result",
                entry
                    .get("file")
                    .and_then(|f| f.as_str())
                    .unwrap_or("(synthetic)")
            ));
        }
    }
    // And the statistics themselves, fed the stripped bytes in chunks.
    if got.get("stats").is_some() {
        let mut stripped = Vec::new();
        engine
            .strip_reader(Container::Fasta, &bytes[..], &mut stripped)
            .map_err(|e| format!("strip: {e:?}"))?;
        let (whole, _) = engine.vital_stats_bytes(&bytes).unwrap();
        for size in [1, 2, 3, 7, 64] {
            let mut stats = FastaStats::new();
            for chunk in stripped.chunks(size) {
                stats
                    .feed(chunk)
                    .map_err(|e| format!("chunked {size}: {e}"))?;
            }
            let chunked = stats.result().map_err(|e| format!("chunked {size}: {e}"))?;
            if chunked != whole {
                return Err(format!("chunk size {size} changes the result"));
            }
        }
    }
    Ok(())
}

/// The manifest's entry count; a regenerated manifest with a different
/// total must update this.
const EXPECTED_ENTRIES: usize = 908;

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
    assert_eq!(
        entries.len(),
        EXPECTED_ENTRIES,
        "the manifest's entry count changed: update EXPECTED_ENTRIES"
    );
    let results = entries.iter().filter(|e| e.get("stats").is_some()).count();
    assert!(results >= 600, "too few results compared: {results}");
    let with_header = entries
        .iter()
        .filter(|e| {
            e.get("stats").is_some()
                && input(e).is_ok_and(|b| b.starts_with(b";~") || b.starts_with(b"\x1f\x8b"))
        })
        .count();
    assert!(
        with_header >= 50,
        "too few header-bearing or gzip results chunked: {with_header}"
    );
}

#[test]
fn vital_stats_guard_fails_on_tampered_expectations() {
    // Every compared field: a statistic, the gcContent text, the warnings,
    // the error text, and success swapped for failure and back.
    let engine = Engine::new().unwrap();
    let entries = manifest();
    let entries = entries["entries"].as_array().unwrap();
    let synthetic = |e: &&serde_json::Value| e.get("input_base64").is_some();
    let mut checked = 0;
    for original in entries
        .iter()
        .filter(synthetic)
        .filter(|e| e.get("stats").is_some())
        .step_by(5)
    {
        let mut tampered = original.clone();
        let total = tampered["stats"]["totalBasePairs"].as_u64().unwrap();
        tampered["stats"]["totalBasePairs"] = (total + 1).into();
        assert!(check(&engine, &tampered).is_err());
        if let Some(gc) = original["stats"].get("gcContent").and_then(|g| g.as_str()) {
            let mut tampered = original.clone();
            tampered["stats"]["gcContent"] = format!("{gc}0").into();
            assert!(check(&engine, &tampered).is_err(), "gcContent {gc}");
        }
        let mut tampered = original.clone();
        let mut warnings = tampered["warnings"].as_array().cloned().unwrap_or_default();
        warnings.push("--stats-from: 1 record(s) without bases are not counted".into());
        tampered["warnings"] = warnings.into();
        assert!(check(&engine, &tampered).is_err());
        let mut failing = original.clone();
        failing.as_object_mut().unwrap().remove("stats");
        failing["error"] = "--stats-from: reference rejected this".into();
        assert!(check(&engine, &failing).is_err());
        checked += 1;
    }
    assert!(checked >= 40, "mutation sample too small: {checked}");
    let mut warned = 0;
    for original in entries
        .iter()
        .filter(|e| e["warnings"].as_array().is_some_and(|w| !w.is_empty()))
    {
        let mut tampered = original.clone();
        let warnings: Vec<serde_json::Value> = tampered["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|w| format!("{}.", w.as_str().unwrap()).into())
            .collect();
        tampered["warnings"] = warnings.into();
        assert!(check(&engine, &tampered).is_err());
        let mut removed = original.clone();
        removed["warnings"] = serde_json::json!([]);
        assert!(check(&engine, &removed).is_err());
        warned += 1;
    }
    assert!(warned >= 20, "warning mutation sample too small: {warned}");
    let mut errors = 0;
    for original in entries
        .iter()
        .filter(synthetic)
        .filter(|e| e.get("error").is_some())
    {
        let mut tampered = original.clone();
        tampered["error"] = format!("{}.", original["error"].as_str().unwrap()).into();
        assert!(check(&engine, &tampered).is_err());
        let mut succeeding = original.clone();
        succeeding.as_object_mut().unwrap().remove("error");
        succeeding["stats"] = serde_json::json!({"totalBasePairs": 0});
        succeeding["warnings"] = serde_json::json!([]);
        assert!(check(&engine, &succeeding).is_err());
        errors += 1;
    }
    assert!(errors >= 30, "error mutation sample too small: {errors}");
}

/// The reference reads 1 MiB chunks and checks each for a late header line
/// before passing its data on, so a late header wins over a bad base in the
/// same chunk and loses to one in an earlier chunk, however the input is
/// read and whether or not it is gzip. (Outcomes checked against the
/// reference with these inputs.)
#[test]
fn framing_wins_within_a_reference_chunk_only() {
    fn make(bad_at: usize, late_at: usize) -> Vec<u8> {
        let mut out = b">r\n".to_vec();
        let (mut bad, mut late) = (Some(bad_at), Some(late_at));
        while out.len() < 40_000 * 81 {
            if bad.is_some_and(|b| out.len() >= b) {
                out.extend_from_slice(b"ACGX\n");
                bad = None;
            }
            if late.is_some_and(|l| out.len() >= l) {
                out.extend_from_slice(b";~late: 1\n");
                late = None;
            }
            out.extend_from_slice(&b"ACGT".repeat(20));
            out.push(b'\n');
        }
        out
    }
    fn gzip(data: &[u8]) -> Vec<u8> {
        use std::io::Write;
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }
    let engine = Engine::new().unwrap();
    const MIB: usize = 1 << 20;
    for (bad, late, framing) in [
        (1000, MIB + 5000, false),
        (1000, 500_000, true),
        (MIB + 100, 2000, true),
        (MIB + 10, 2 * MIB + 10, false),
    ] {
        let plain = make(bad, late);
        for input in [plain.clone(), gzip(&plain)] {
            for size in [None, Some(7), Some(65_537)] {
                let got = observed(&engine, &input, size);
                let error = got["error"].as_str().unwrap_or_default().to_owned();
                if framing {
                    assert!(
                        error.starts_with("FHR header line after sequence data"),
                        "{bad} {late}: {got}"
                    );
                } else {
                    assert!(error.contains("holds 'X'"), "{bad} {late}: {got}");
                }
            }
        }
    }
}
