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

/// Entries whose outcome differs because of the files below; a change
/// means the reader moved, and the list and this count must be updated.
const KNOWN_DIVERGENT: usize = 20;

/// W0 reader divergences from PyYAML (recorded on Tools#214), by file
/// name, where the engine's outcome can differ from the reference's:
/// - `*-tab-on-checksum-line`: PyYAML refuses a tab after a plain scalar;
///   the engine reader accepts it (YAML 1.2 separation).
/// - `*-block-literal-checksum`: a clip-chomped block scalar ending the
///   header has no final line break for PyYAML (the joined text ends
///   there); the engine reader keeps a `\n`, so the checksum fails the
///   schema.
const KNOWN_READER_DIVERGENCES: [&str; 4] = [
    "fasta-tab-on-checksum-line.fhr.fasta",
    "gfa-tab-on-checksum-line.fhr.gfa",
    "fasta-block-literal-checksum.fhr.fasta",
    "gfa-block-literal-checksum.fhr.gfa",
];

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
    let engine = Engine::new().unwrap();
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
         {} schema-layer messages not compared); {} known reader divergences",
        entries.len(),
        tally.outputs,
        tally.rejections,
        tally.messages_matched,
        tally.schema_messages_not_compared,
        tally.known_divergences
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
}

#[test]
fn convert_guard_fails_on_tampered_expectations() {
    if !corpora_present() {
        return;
    }
    let engine = Engine::new().unwrap();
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
        checked += 2;
    }
    assert!(checked >= 100, "mutation sample too small: {checked}");
}
