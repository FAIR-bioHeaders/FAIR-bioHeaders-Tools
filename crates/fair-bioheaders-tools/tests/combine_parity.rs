// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Combine byte parity (Tools#214, W2): the Python reference's
//! `bioheaders combine` output, captured as DATA in
//! `corpus/combine-parity.json` by
//! `specs/009-w2-writers/parity/generate_combine_parity.py` (reference
//! commit and PyYAML version recorded in the manifest). No Python runs here:
//! this lane reads the manifest and the corpus bytes it digests.
//!
//! Success entries must produce the reference's output byte for byte (SHA-256
//! and length) and the same stamped checksum, through both the in-memory and
//! the streaming path entry points. Error entries must be rejected, with the
//! reference's message.

mod corpus;

use fair_bioheaders_tools::{CombineError, Container, Engine, Layer};
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace layout")
        .to_path_buf()
}

fn resolve(rel: &str) -> Option<PathBuf> {
    let p = match rel.strip_prefix("{REPO}/") {
        Some(r) => repo_root().join(r),
        None => {
            let r = rel.strip_prefix("{CORP}/")?;
            let (dir, rest) = r.split_once('/')?;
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

fn read(rel: &str, digest: &str) -> Result<(PathBuf, Vec<u8>), String> {
    let path = resolve(rel).ok_or_else(|| format!("unresolvable {rel}"))?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{rel}: {e}"))?;
    if corpus::sha256_hex(&bytes) != digest {
        return Err(format!("{rel}: input bytes drift from the manifest"));
    }
    Ok((path, bytes))
}

/// Entries whose outcome differs because of the files below; a change
/// means the reader moved, and the list and this count must be updated.
const KNOWN_DIVERGENT: usize = 4;

/// Reference rejections the engine's W0 reader does not reproduce, by
/// file name. PyYAML refuses a tab after a plain scalar ("found character
/// '\t' that cannot start any token"); the engine's YAML 1.2 reader accepts
/// it as separation, so the record reads and restamps cleanly. `verify`
/// rejects these files in both (R5 here, YAML there). A W0 reader matter,
/// recorded on Tools#214.
const KNOWN_READER_DIVERGENCES: [&str; 2] = [
    "fasta-tab-on-checksum-line.fhr.fasta",
    "gfa-tab-on-checksum-line.fhr.gfa",
];

/// The reference's message with what the engine cannot or does not repeat:
/// the input path in a gzip error (a host matter: the engine reads bytes)
/// and CPython's UTF-8 failure reason (the W0 reader always says "invalid
/// start byte").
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

/// The single acceptance predicate.
fn check_entry(
    engine: &Engine,
    entry: &serde_json::Value,
    scratch: &Path,
    tally: &mut Tally,
) -> Result<(), String> {
    let s = |k: &str| entry[k].as_str().unwrap_or_default();
    let (mpath, metadata) = read(s("metadata"), s("metadata_sha256"))?;
    let (spath, sequence) = read(s("sequence"), s("sequence_sha256"))?;
    let label = format!("{} + {} ({})", s("metadata"), s("sequence"), s("kind"));
    let result = engine.combine_bytes(
        &metadata,
        container(s("metadata_format")),
        &sequence,
        container(s("kind")),
    );
    let name = s("metadata").rsplit('/').next().unwrap_or_default();
    if KNOWN_READER_DIVERGENCES.contains(&name) && result.is_ok() == entry.get("error").is_some() {
        // A recorded W0 reader divergence: the outcome differs from the
        // reference's. The lane pins how many entries do (KNOWN_DIVERGENT).
        tally.known_divergences += 1;
        return Ok(());
    }
    match entry.get("error").and_then(|e| e.as_str()) {
        None => {
            let combined = result.map_err(|e| format!("{label}: unexpected failure {e:?}"))?;
            if corpus::sha256_hex(&combined.output) != s("output_sha256")
                || Some(combined.output.len() as u64) != entry["output_bytes"].as_u64()
            {
                return Err(format!("{label}: output differs"));
            }
            if combined.checksum != s("checksum") {
                return Err(format!("{label}: checksum differs"));
            }
            // The streaming path entry point writes the same bytes.
            let record = engine
                .read_metadata(container(s("metadata_format")), &metadata)
                .map_err(|e| format!("{label}: {e:?}"))?;
            let out = scratch.join("out");
            let _ = std::fs::remove_file(&out);
            let summary = engine
                .combine_path(&record, &spath, container(s("kind")), &out, &[&mpath])
                .map_err(|e| format!("{label}: path failure {e:?}"))?;
            let written = std::fs::read(&out).map_err(|e| e.to_string())?;
            if written != combined.output || summary.output_bytes != written.len() as u64 {
                return Err(format!(
                    "{label}: path output differs from the in-memory output"
                ));
            }
            tally.outputs += 1;
            Ok(())
        }
        Some(message) => {
            match result {
                Ok(_) => Err(format!(
                    "{label}: expected failure, combined: {message:.200}"
                )),
                Err(CombineError::Rejected(d)) => {
                    tally.rejections += 1;
                    if d.layer == Layer::Schema {
                        // Which schema error comes first, and its wording, is
                        // the W0 schema layer's parity (Tools#213), not this
                        // writer's; the rejection is what is compared.
                        tally.schema_messages_not_compared += 1;
                        return Ok(());
                    }
                    // The reference prints Python's `str(error)`: PyYAML adds
                    // context and marks around the problem line. The
                    // engine's message is the reference's message line.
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
            }
        }
    }
}

fn manifest() -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/combine-parity.json"),
        )
        .expect("committed combine parity manifest"),
    )
    .unwrap()
}

fn corpora_present() -> bool {
    // A missing corpus fails unless FH_ALLOW_MISSING_CORPUS=1 (NOT_RUN).
    corpus::locate(&corpus::C_SOURCE).is_some() && corpus::locate(&corpus::C_FROZEN).is_some()
}

#[test]
fn combine_matches_the_reference_byte_for_byte() {
    if !corpora_present() {
        return;
    }
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, manifest["count"].as_u64().unwrap());
    let engine = Engine::new().unwrap();
    let scratch = std::env::temp_dir().join(format!("fh-combine-parity-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let mut tally = Tally::default();
    let mut failures = Vec::new();
    for entry in entries {
        if let Err(e) = check_entry(&engine, entry, &scratch, &mut tally) {
            failures.push(e);
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
    for f in failures.iter().take(40) {
        eprintln!("{f}");
    }
    assert!(
        failures.is_empty(),
        "{} of {} entries differ",
        failures.len(),
        entries.len()
    );
    eprintln!(
        "combine parity: {} entries; {} outputs byte-identical (in memory and by path); {} rejections \
         ({} messages matched, {} schema-layer messages not compared); {} known reader divergences",
        entries.len(),
        tally.outputs,
        tally.rejections,
        tally.messages_matched,
        tally.schema_messages_not_compared,
        tally.known_divergences
    );
    // Every entry is accounted for, and the lane is not a no-op.
    assert_eq!(
        tally.outputs + tally.rejections + tally.known_divergences,
        entries.len()
    );
    assert_eq!(
        tally.known_divergences, KNOWN_DIVERGENT,
        "the known reader divergences changed: update the list and the count"
    );
    assert!(
        tally.outputs >= 400,
        "too few outputs compared: {}",
        tally.outputs
    );
}

#[test]
fn parity_guard_fails_on_tampered_expectations() {
    // Flipping an expected digest or checksum, or expecting a failure for a
    // success, must make check_entry fail: the lane cannot rot into a no-op.
    if !corpora_present() {
        return;
    }
    let engine = Engine::new().unwrap();
    let manifest = manifest();
    let scratch = std::env::temp_dir().join(format!("fh-combine-guard-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let mut checked = 0;
    for original in manifest["entries"].as_array().unwrap() {
        if original.get("output_sha256").is_none() {
            continue;
        }
        for field in ["output_sha256", "checksum", "error"] {
            let mut tampered = original.clone();
            if field == "error" {
                tampered["error"] = "reference rejected this".into();
            } else {
                let good = tampered[field].as_str().unwrap().to_owned();
                let flipped = format!(
                    "{}{}",
                    if good.starts_with('0') { "1" } else { "0" },
                    &good[1..]
                );
                tampered[field] = flipped.into();
            }
            assert!(
                check_entry(&engine, &tampered, &scratch, &mut Tally::default()).is_err(),
                "tampered {field} accepted for {}",
                original["sequence"]
            );
            checked += 1;
        }
        if checked >= 60 {
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
    assert!(checked >= 60, "mutation sample too small: {checked}");
}
