// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Convert byte parity (Tools#214, W2, inventory row 6): the reference's
//! `bioheaders convert` between YAML, JSON, FASTA, GFA and GFF3, captured as
//! DATA in `corpus/convert-parity.json` by
//! `specs/009-w2-writers/parity/generate_convert_parity.py`. No Python runs
//! here. Outputs must match byte for byte; rejections must happen where the
//! reference rejects, with its message line outside the schema layer (the
//! same rule as the combine lane).

mod corpus;

use fair_bioheaders_tools::{CombineError, Container, Engine, Layer};
use std::path::{Path, PathBuf};

/// The reference is the fair-bioheaders toolkit 0.13 (Specification
/// v0.8.0), so the engine runs its `python` profile; the default `family-1`
/// reads raw-main as v1.0.0 (specs/020).
fn reference_engine() -> Engine {
    fair_bioheaders_tools::EngineBuilder::new()
        .profile("python")
        .build()
        .unwrap()
}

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

fn container(name: &str) -> Container {
    match name {
        "yaml" => Container::MetadataYaml,
        "json" => Container::MetadataJson,
        "fasta" => Container::Fasta,
        "gfa" => Container::Gfa,
        "gff3" => Container::Gff3,
        other => panic!("unknown format {other}"),
    }
}

/// Entries whose outcome differs from the reference's because of a
/// recorded W0 reader divergence; a change means the reader moved, and the
/// list and this count must be updated.
const KNOWN_DIVERGENT: usize = 0;

/// W0 reader divergences from PyYAML, by file name. None remain: the
/// review of Tools#214 W2 aligned the reader with PyYAML on the
/// `*-tab-on-checksum-line` files (a tab after a plain scalar is refused)
/// and the `*-block-literal-checksum` files (a block scalar ending the
/// header has no final line break). The list stays so a new divergence is
/// recorded, not silently exempted.
const KNOWN_READER_DIVERGENCES: [&str; 0] = [];

/// The reference message without what the engine does not repeat (the
/// gzip input path; CPython's UTF-8 failure reason).
fn comparable(message: &str) -> String {
    let mut text = message.to_owned();
    if let Some(rest) = text.strip_prefix("Invalid gzip input ") {
        if let Some((_, reason)) = rest.split_once(": ") {
            text = format!("Invalid gzip input: {reason}");
        }
    }
    if text.starts_with("'utf-8' codec can't decode") {
        if let Some((head, _)) = text.rsplit_once(": ") {
            text = head.to_owned();
        }
    }
    text
}

#[derive(Default)]
struct Tally {
    outputs: usize,
    rejections: usize,
    messages_matched: usize,
    schema_messages_not_compared: usize,
    known_divergences: usize,
    warnings_matched: usize,
}

/// The manifest's entry count; a regenerated manifest with a different
/// total must update this.
const EXPECTED_ENTRIES: usize = 3021;

/// The reference CLI warning lines the engine reports (selection V5–V7 and
/// the R14 link-scheme lines). `_warn_required_values`' empty-required-value
/// lines are the host CLI's to print, as for `verify` and combine.
fn engine_reported(line: &str) -> bool {
    !line.contains(": warning: required value ")
}

fn check_entry(
    engine: &Engine,
    entry: &serde_json::Value,
    tally: &mut Tally,
) -> Result<(), String> {
    let s = |k: &str| entry[k].as_str().unwrap_or_default();
    let rel = s("input");
    let path = resolve(rel).ok_or_else(|| format!("unresolvable {rel}"))?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{rel}: {e}"))?;
    if corpus::sha256_hex(&bytes) != s("input_sha256") {
        return Err(format!("{rel}: input bytes drift from the manifest"));
    }
    let label = format!("{rel} -> {}", s("output_format"));
    let result = engine.convert_bytes(
        &bytes,
        container(s("input_format")),
        container(s("output_format")),
    );
    let name = rel.rsplit('/').next().unwrap_or_default();
    if KNOWN_READER_DIVERGENCES.contains(&name) && result.is_ok() == entry.get("error").is_some() {
        // A recorded W0 reader divergence: the outcome differs from the
        // reference's. The lane pins how many entries do (KNOWN_DIVERGENT).
        tally.known_divergences += 1;
        return Ok(());
    }
    match entry.get("error").and_then(|e| e.as_str()) {
        None => {
            let converted = result.map_err(|e| format!("{label}: unexpected failure {e:?}"))?;
            if corpus::sha256_hex(&converted.output) != s("output_sha256")
                || Some(converted.output.len() as u64) != entry["output_bytes"].as_u64()
            {
                return Err(format!(
                    "{label}: output differs; engine wrote:\n{}",
                    String::from_utf8_lossy(&converted.output)
                ));
            }
            let expected_warnings: Vec<String> = entry
                .get("warnings")
                .and_then(|w| w.as_array())
                .map(|w| {
                    w.iter()
                        .map(|l| l.as_str().unwrap().to_owned())
                        .filter(|l| engine_reported(l))
                        .collect()
                })
                .unwrap_or_default();
            let engine_warnings: Vec<String> = converted
                .warnings
                .iter()
                .map(|d| format!("{}: warning: {}", converted.header_type, d.message))
                .collect();
            if engine_warnings != expected_warnings {
                return Err(format!(
                    "{label}: warnings differ\n  engine:    {engine_warnings:?}\n  reference: {expected_warnings:?}"
                ));
            }
            if !expected_warnings.is_empty() {
                tally.warnings_matched += 1;
            }
            tally.outputs += 1;
            Ok(())
        }
        Some(message) => match result {
            Ok(_) => Err(format!("{label}: expected failure: {message:.200}")),
            Err(CombineError::Rejected(d)) => {
                tally.rejections += 1;
                if d.layer == Layer::Schema {
                    tally.schema_messages_not_compared += 1;
                    return Ok(());
                }
                let expected = comparable(message);
                if !expected
                    .lines()
                    .any(|line| comparable(line) == comparable(&d.message))
                {
                    return Err(format!(
                        "{label}: message differs\n  engine:    {:.300}\n  reference: {message:.300}",
                        d.message
                    ));
                }
                tally.messages_matched += 1;
                Ok(())
            }
            Err(e) => Err(format!("{label}: expected a rejection, got {e:?}")),
        },
    }
}

fn manifest() -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/convert-parity.json"),
        )
        .expect("committed convert parity manifest"),
    )
    .unwrap()
}

fn corpora_present() -> bool {
    corpus::locate(&corpus::C_SOURCE).is_some() && corpus::locate(&corpus::C_FROZEN).is_some()
}

#[test]
fn convert_matches_the_reference_byte_for_byte() {
    if !corpora_present() {
        return;
    }
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, manifest["count"].as_u64().unwrap());
    assert_eq!(
        entries.len(),
        EXPECTED_ENTRIES,
        "the manifest's entry count changed: update EXPECTED_ENTRIES"
    );
    let engine = reference_engine();
    let mut tally = Tally::default();
    let failures: Vec<String> = entries
        .iter()
        .filter_map(|e| check_entry(&engine, e, &mut tally).err())
        .collect();
    for f in failures.iter().take(30) {
        eprintln!("{f}\n");
    }
    assert!(
        failures.is_empty(),
        "{} of {} entries differ",
        failures.len(),
        entries.len()
    );
    eprintln!(
        "convert parity: {} entries; {} outputs byte-identical; {} rejections ({} messages matched, \
         {} schema-layer messages not compared); {} known reader divergences; {} outputs with \
         warnings matched",
        entries.len(),
        tally.outputs,
        tally.rejections,
        tally.messages_matched,
        tally.schema_messages_not_compared,
        tally.known_divergences,
        tally.warnings_matched
    );
    assert_eq!(
        tally.outputs + tally.rejections + tally.known_divergences,
        entries.len()
    );
    assert_eq!(
        tally.known_divergences, KNOWN_DIVERGENT,
        "the known reader divergences changed: update the list and the count"
    );
    assert!(
        tally.outputs >= 1000,
        "too few outputs compared: {}",
        tally.outputs
    );
    assert!(
        tally.warnings_matched >= 20,
        "too few warnings compared: {}",
        tally.warnings_matched
    );
}

#[test]
fn convert_guard_fails_on_tampered_expectations() {
    if !corpora_present() {
        return;
    }
    let engine = reference_engine();
    let mut checked = 0;
    for original in manifest()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| {
            let name = e["input"].as_str().unwrap().rsplit('/').next().unwrap();
            e.get("output_sha256").is_some() && !KNOWN_READER_DIVERGENCES.contains(&name)
        })
        .step_by(11)
    {
        let mut tampered = original.clone();
        let good = tampered["output_sha256"].as_str().unwrap().to_owned();
        tampered["output_sha256"] = format!(
            "{}{}",
            if good.starts_with('0') { "1" } else { "0" },
            &good[1..]
        )
        .into();
        assert!(check_entry(&engine, &tampered, &mut Tally::default()).is_err());
        let mut failing = original.clone();
        failing["error"] = "reference rejected this".into();
        assert!(check_entry(&engine, &failing, &mut Tally::default()).is_err());
        let mut warned = original.clone();
        let mut lines = warned["warnings"].as_array().cloned().unwrap_or_default();
        lines.push("FHR: warning: relatedLink[0] uses the URI scheme 'x'".into());
        warned["warnings"] = lines.into();
        assert!(check_entry(&engine, &warned, &mut Tally::default()).is_err());
        checked += 3;
    }
    // Warning text and presence, on the entries the engine warns for.
    let mut warned = 0;
    for original in manifest()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| {
            e["warnings"]
                .as_array()
                .is_some_and(|w| w.iter().any(|l| engine_reported(l.as_str().unwrap())))
        })
    {
        let mut removed = original.clone();
        removed.as_object_mut().unwrap().remove("warnings");
        assert!(check_entry(&engine, &removed, &mut Tally::default()).is_err());
        let mut changed = original.clone();
        let lines: Vec<serde_json::Value> = changed["warnings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| format!("{}.", l.as_str().unwrap()).into())
            .collect();
        changed["warnings"] = lines.into();
        assert!(check_entry(&engine, &changed, &mut Tally::default()).is_err());
        warned += 1;
    }
    assert!(warned >= 20, "warning mutation sample too small: {warned}");
    // Rejections: expected to succeed, or with another message.
    let mut rejected = 0;
    for original in manifest()["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e.get("error").is_some())
        .step_by(7)
    {
        let mut tally = Tally::default();
        if check_entry(&engine, original, &mut tally).is_err() {
            continue;
        }
        let mut success = original.clone();
        let object = success.as_object_mut().unwrap();
        object.remove("error");
        object.insert("output_sha256".into(), "0".repeat(64).into());
        object.insert("output_bytes".into(), 0.into());
        assert!(check_entry(&engine, &success, &mut Tally::default()).is_err());
        if tally.messages_matched > 0 {
            let mut message = original.clone();
            let lines: Vec<String> = message["error"]
                .as_str()
                .unwrap()
                .lines()
                .map(|l| format!("tampered {l}"))
                .collect();
            message["error"] = lines.join("\n").into();
            assert!(check_entry(&engine, &message, &mut Tally::default()).is_err());
        }
        rejected += 1;
    }
    assert!(
        rejected >= 100,
        "rejection mutation sample too small: {rejected}"
    );
    assert!(checked >= 100, "mutation sample too small: {checked}");
}
