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
//! the streaming path entry points, and the same warnings as the reference
//! CLI prints (`TYPE: warning: message`), except the required-value ones,
//! which the host prints. Error entries must be rejected, with the
//! reference's message.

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

/// The manifest's entry count; a regenerated manifest with a different
/// total must update this, so entries cannot silently drop out.
const EXPECTED_ENTRIES: usize = 1057;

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

/// The reference CLI warning lines the engine reports, in order: all but
/// `_warn_required_values`' empty-required-value lines, which are the host
/// CLI's (its other half, the R14 link-scheme lines, comes from validation
/// here).
fn engine_reported(line: &str) -> bool {
    !line.contains(": warning: required value ")
}

/// The engine's warnings as the reference CLI prints them.
fn warning_lines(header_type: &str, warnings: &[fair_bioheaders_tools::Diagnostic]) -> Vec<String> {
    warnings
        .iter()
        .map(|d| format!("{header_type}: warning: {}", d.message))
        .collect()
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
            let engine_warnings = warning_lines(&combined.header_type, &combined.warnings);
            if engine_warnings != expected_warnings {
                return Err(format!(
                    "{label}: warnings differ\n  engine:    {engine_warnings:?}\n  reference: {expected_warnings:?}"
                ));
            }
            if !expected_warnings.is_empty() {
                tally.warnings_matched += 1;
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
            if written != combined.output
                || summary.output_bytes != written.len() as u64
                || warning_lines(&summary.header_type, &summary.warnings) != engine_warnings
            {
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
    assert_eq!(
        entries.len(),
        EXPECTED_ENTRIES,
        "the manifest's entry count changed: update EXPECTED_ENTRIES"
    );
    let engine = reference_engine();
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
         ({} messages matched, {} schema-layer messages not compared); {} known reader divergences; \
         {} outputs with warnings matched",
        entries.len(),
        tally.outputs,
        tally.rejections,
        tally.messages_matched,
        tally.schema_messages_not_compared,
        tally.known_divergences,
        tally.warnings_matched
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
    assert!(
        tally.warnings_matched >= 8,
        "too few warnings compared: {}",
        tally.warnings_matched
    );
}

fn flip(text: &str) -> String {
    format!(
        "{}{}",
        if text.starts_with('0') { "1" } else { "0" },
        &text[1..]
    )
}

/// Whether the reference printed a warning the engine reports.
fn engine_warns(entry: &serde_json::Value) -> bool {
    entry["warnings"]
        .as_array()
        .is_some_and(|w| w.iter().any(|l| engine_reported(l.as_str().unwrap())))
}

/// Tamperings of one entry that check_entry must reject.
fn tamperings(
    original: &serde_json::Value,
    compared_message: bool,
) -> Vec<(&'static str, serde_json::Value)> {
    let mut out = Vec::new();
    let mut with = |name: &'static str, change: &dyn Fn(&mut serde_json::Value)| {
        let mut tampered = original.clone();
        change(&mut tampered);
        out.push((name, tampered));
    };
    if original.get("output_sha256").is_some() {
        for field in ["output_sha256", "checksum"] {
            with(field, &|t| {
                t[field] = flip(t[field].as_str().unwrap()).into()
            });
        }
        with("error", &|t| t["error"] = "reference rejected this".into());
        with("warnings added", &|t| {
            let mut lines = t["warnings"].as_array().cloned().unwrap_or_default();
            lines.push("FHR: warning: relatedLink[0] uses the URI scheme 'x'".into());
            t["warnings"] = lines.into();
        });
        if engine_warns(original) {
            with("warnings removed", &|t| {
                t.as_object_mut().unwrap().remove("warnings");
            });
            with("warning text", &|t| {
                let lines: Vec<serde_json::Value> = t["warnings"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|l| format!("{}.", l.as_str().unwrap()).into())
                    .collect();
                t["warnings"] = lines.into();
            });
        }
    } else {
        // A rejection expected to succeed.
        with("success", &|t| {
            let object = t.as_object_mut().unwrap();
            object.remove("error");
            object.insert("output_sha256".into(), "0".repeat(64).into());
            object.insert("output_bytes".into(), 0.into());
            object.insert("checksum".into(), "x".into());
        });
        if compared_message {
            with("message", &|t| {
                // Every line, as the engine's message may match any one.
                let lines: Vec<String> = t["error"]
                    .as_str()
                    .unwrap()
                    .lines()
                    .map(|l| format!("tampered {l}"))
                    .collect();
                t["error"] = lines.join("\n").into();
            });
        }
    }
    out
}

#[test]
fn parity_guard_fails_on_tampered_expectations() {
    // Tampering with an expected digest, checksum, warning or message, or
    // swapping success and failure, must make check_entry fail: the lane
    // cannot rot into a no-op.
    if !corpora_present() {
        return;
    }
    let engine = reference_engine();
    let manifest = manifest();
    let scratch = std::env::temp_dir().join(format!("fh-combine-guard-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let mut counts = std::collections::BTreeMap::<&str, usize>::new();
    for original in manifest["entries"].as_array().unwrap() {
        // Only entries the lane accepts as they are (not known divergences).
        let mut tally = Tally::default();
        if check_entry(&engine, original, &scratch, &mut tally).is_err()
            || tally.known_divergences > 0
        {
            continue;
        }
        let kind = if engine_warns(original) {
            "warning output"
        } else if original.get("output_sha256").is_some() {
            "output"
        } else if tally.messages_matched > 0 {
            "rejection, message compared"
        } else {
            "rejection, schema layer"
        };
        if counts.get(kind).copied().unwrap_or(0) >= 25 {
            continue;
        }
        for (name, tampered) in tamperings(original, tally.messages_matched > 0) {
            assert!(
                check_entry(&engine, &tampered, &scratch, &mut Tally::default()).is_err(),
                "tampered {name} accepted for {} + {}",
                original["metadata"],
                original["sequence"]
            );
        }
        *counts.entry(kind).or_default() += 1;
    }
    let _ = std::fs::remove_dir_all(&scratch);
    for kind in [
        "output",
        "rejection, message compared",
        "rejection, schema layer",
    ] {
        assert_eq!(
            counts.get(kind),
            Some(&25),
            "mutation sample too small: {counts:?}"
        );
    }
    assert!(
        counts.get("warning output").copied().unwrap_or(0) >= 8,
        "{counts:?}"
    );
}
