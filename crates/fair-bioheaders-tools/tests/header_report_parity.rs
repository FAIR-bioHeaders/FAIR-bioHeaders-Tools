// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! GFF3 header-report parity (Tools#214 W3, inventory row 19): the Python
//! reference's `bioheaders.gff3.header_report(path, genome)` results,
//! captured as DATA in `corpus/gff3-header-report-parity.json` by
//! `specs/011-w3-gff3-header-report/parity/generate_header_report_parity.py`
//! (reference commit, Python, PyYAML and jsonschema versions, and the input
//! commits recorded in the manifest). No Python runs here.
//!
//! Every report field must equal the reference's: `present`,
//! `header_type`, each check's `ok` and message, `genome_match`,
//! `genome_detail` and `warnings`. The exemption is a message the report
//! lists in `inexact` (a PyYAML syntax error, whose text is the engine
//! reader's): there only the outcome is compared, and the counts are
//! pinned. Where the reference raises, the engine must return
//! `HeaderReportError::Raised` with the same exception type (any PyYAML
//! class for `YAMLError`) and, when it says the text is exact, the same
//! text. Input bytes are checked against the manifest's digests.

mod corpus;

use data_encoding::BASE64;
use fair_bioheaders_tools::header_report::container_for_name;
use fair_bioheaders_tools::{Check, Engine, GenomeInput, HeaderReport, HeaderReportError};
use serde_json::Value as Json;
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

/// The manifest's entry count; a regenerated manifest with a different
/// total must update this, so entries cannot silently drop out.
const EXPECTED_ENTRIES: usize = 2437;

/// Checks whose message is the engine's text (`HeaderReport::inexact`):
/// PyYAML syntax errors, by count.
const EXPECTED_INEXACT_YAML: usize = 36;
/// Deflate-data failures, and a framing failure in gzip input that also has
/// a gzip fault (the reference may report either first), by count.
const EXPECTED_INEXACT_PLACEMENT: usize = 2;
/// Schema errors of a kind the bundled contracts do not use, and headers
/// with a number Python reads as another value (`python-number`), by count.
const EXPECTED_INEXACT_SCHEMA: usize = 6;
/// Of those, the entries (by label) where the schema verdict itself differs:
/// the reference judges Python's float, the engine the exact number, and
/// the report says so (`inexact` holds `"schema"`).
const SCHEMA_VERDICT_TARGETS: [&str; 3] = [
    "mutation/number-complete-single-excess",
    "mutation/number-complete-single-excess + genome.fhr.fa",
    "mutation/number-complete-single-excess + seqcol-match.fhr.fa",
];

/// W0 reader divergences from PyYAML, by target: the engine refuses a byte
/// order mark (U+FEFF) inside the header's YAML ("a byte order mark must not
/// appear inside a document", YAML 1.2); PyYAML reads it as a character.
/// Each of these entries is a report the reference reads and the engine
/// does not (yaml fails); a change means the reader moved.
///
/// Also refused by the engine and read by PyYAML: a lone-surrogate escape
/// (`"\ud800"`; Rust strings cannot hold one) and a flow sequence whose
/// continuation lines are not indented (PyYAML ignores indentation inside
/// flow collections; the reader does not), and a flow collection PyYAML
/// reads as other values than YAML 1.2 (`[?x]`, a mapping to PyYAML), which
/// the reader refuses rather than read differently. Each is marked inexact
/// (`yaml`), so a caller falls back.
const KNOWN_READER_DIVERGENCES: [&str; 4] = [
    "mutation/bom-in-header",
    "mutation/yaml-lone-surrogate",
    "mutation/yaml-flow-unindented",
    "mutation/yaml-flow-question-adjacent",
];

/// Where the reference raises and the engine reports, deliberately: a
/// truthy non-iterable `derivedFrom` (1, 1.5, -1, true) makes the
/// reference's `_link_form`/`cross_check` iterate it and raise `TypeError`
/// (so gff3-validator crashes). The engine returns the report and marks it
/// with `reference_raises`, which must equal the reference's exception
/// (type and text) for exactly these entries, and be absent everywhere else.
const EXPECTED_REFERENCE_RAISES: usize = 5;
const EXPECTED_READER_DIVERGENCES: usize = 12;

/// Entries where the engine reaches one of its limits and the reference,
/// which has none, returns a report. A change means a limit or an input
/// moved: update the count.
const EXPECTED_LIMITS: usize = 1;
/// The limited entries, by target: a 200-deep flow sequence (engine depth
/// limit 64; the reference's recursion limit is deeper).
const LIMIT_TARGETS: [&str; 1] = ["mutation/yaml-deep"];
/// (reports equal field by field, raises equal, of which reports with a
/// genome match, with a failing schema check, with directive warnings).
const EXPECTED_TOTALS: (usize, usize, usize, usize, usize) = (2264, 155, 1564, 578, 194);

const PYYAML_ERRORS: [&str; 7] = [
    "YAMLError",
    "MarkedYAMLError",
    "ScannerError",
    "ParserError",
    "ComposerError",
    "ConstructorError",
    "ReaderError",
];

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

fn manifest() -> Json {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/corpus/gff3-header-report-parity.json"),
        )
        .expect("committed header-report parity manifest"),
    )
    .unwrap()
}

fn decode(text: &str) -> Vec<u8> {
    BASE64
        .decode(text.as_bytes())
        .expect("base64 in the manifest")
}

fn target_bytes(manifest: &Json, entry: &Json) -> Result<Vec<u8>, String> {
    let name = entry["target"].as_str().unwrap_or_default();
    let digest = entry["target_sha256"].as_str().unwrap_or_default();
    let bytes = if entry["embedded"].as_bool() == Some(true) {
        decode(
            manifest["files"][digest]
                .as_str()
                .ok_or_else(|| format!("{name}: embedded file missing"))?,
        )
    } else {
        let path = resolve(name).ok_or_else(|| format!("unresolvable {name}"))?;
        std::fs::read(&path).map_err(|e| format!("{name}: {e}"))?
    };
    if corpus::sha256_hex(&bytes) != digest {
        return Err(format!("{name}: input bytes drift from the manifest"));
    }
    Ok(bytes)
}

fn check_field(label: &str, field: &str, engine: &Check, reference: &Json) -> Result<(), String> {
    let ok = match &reference["ok"] {
        Json::Bool(b) => Some(*b),
        _ => None,
    };
    let message = reference["message"].as_str().unwrap_or_default();
    if engine.ok != ok || engine.message != message {
        return Err(format!(
            "{label}: {field} differs\n  engine:    {:?} {:?}\n  reference: {ok:?} {message:?}",
            engine.ok, engine.message
        ));
    }
    Ok(())
}

#[derive(Default)]
struct Tally {
    reports: usize,
    raised: usize,
    inexact: Vec<&'static str>,
    reader_divergences: usize,
    raise_divergences: usize,
    limit_targets: Vec<String>,
    limits: usize,
    schema_verdicts: Vec<String>,
    genome_compared: usize,
    schema_failures: usize,
    warnings: usize,
}

fn compare(
    label: &str,
    engine: &HeaderReport,
    reference: &Json,
    tally: &mut Tally,
) -> Result<(), String> {
    if engine.present != reference["present"].as_bool().unwrap_or_default() {
        return Err(format!("{label}: present differs"));
    }
    if engine.header_type.as_deref() != reference["header_type"].as_str() {
        return Err(format!(
            "{label}: header_type {:?} != {:?}",
            engine.header_type, reference["header_type"]
        ));
    }
    for (field, check) in [
        ("placement", &engine.placement),
        ("yaml", &engine.yaml),
        ("schema", &engine.schema),
    ] {
        if engine.inexact.contains(&field) {
            // The engine's text: only the outcome is compared, except for a
            // `python-number` schema verdict, which may differ.
            if field == "schema" && check.ok.map(Json::Bool) != Some(reference[field]["ok"].clone())
            {
                tally.schema_verdicts.push(label.to_owned());
                tally.inexact.push(field);
                continue;
            }
            if check.ok != Some(false) || reference[field]["ok"] != Json::Bool(false) {
                return Err(format!(
                    "{label}: {field} outcome differs ({:?})",
                    check.message
                ));
            }
            tally.inexact.push(field);
        } else {
            check_field(label, field, check, &reference[field])?;
        }
    }
    check_field(label, "checksum", &engine.checksum, &reference["checksum"])?;
    check_field(
        label,
        "genome_link",
        &engine.genome_link,
        &reference["genome_link"],
    )?;
    if engine.genome_match.map(|m| m.as_str()) != reference["genome_match"].as_str() {
        return Err(format!(
            "{label}: genome_match {:?} != {:?}",
            engine.genome_match, reference["genome_match"]
        ));
    }
    if engine.genome_detail != reference["genome_detail"].as_str().unwrap_or_default() {
        return Err(format!(
            "{label}: genome_detail {:?} != {:?}",
            engine.genome_detail, reference["genome_detail"]
        ));
    }
    let warnings: Vec<&str> = reference["warnings"]
        .as_array()
        .map(|w| w.iter().filter_map(Json::as_str).collect())
        .unwrap_or_default();
    if engine.warnings != warnings {
        return Err(format!(
            "{label}: warnings differ\n  engine:    {:?}\n  reference: {warnings:?}",
            engine.warnings
        ));
    }
    if engine.genome_match.is_some() {
        tally.genome_compared += 1;
    }
    if engine.schema.ok == Some(false) {
        tally.schema_failures += 1;
    }
    if !engine.warnings.is_empty() {
        tally.warnings += 1;
    }
    tally.reports += 1;
    Ok(())
}

fn check_entry(
    engine: &Engine,
    manifest: &Json,
    entry: &Json,
    tally: &mut Tally,
) -> Result<(), String> {
    let target = target_bytes(manifest, entry)?;
    let mut label = entry["target"].as_str().unwrap_or_default().to_owned();
    let genome_bytes;
    let genome = match entry["genome"].as_str() {
        Some(name) => {
            genome_bytes = decode(
                manifest["genomes"][name]
                    .as_str()
                    .ok_or_else(|| format!("genome {name} missing"))?,
            );
            if Some(corpus::sha256_hex(&genome_bytes).as_str()) != entry["genome_sha256"].as_str() {
                return Err(format!("genome {name}: bytes drift from the manifest"));
            }
            label = format!("{label} + {name}");
            Some(GenomeInput {
                label: name,
                container: container_for_name(name),
                bytes: &genome_bytes,
            })
        }
        None => None,
    };
    let target_label = manifest["reference"]["target_label"].as_str().unwrap();
    let result = engine.gff3_header_report(target_label, &target, genome);
    if let Ok(r) = &result {
        if let Some((kind, message)) = &r.reference_raises {
            if entry["raises"]["type"].as_str() != Some(kind.as_str())
                || entry["raises"]["message"].as_str() != Some(message.as_str())
            {
                return Err(format!(
                    "{label}: reference_raises {kind}: {message} but the reference gives {}",
                    entry
                        .get("raises")
                        .map_or("a report".to_owned(), |r| r.to_string())
                ));
            }
            tally.raise_divergences += 1;
            return Ok(());
        }
    }
    if KNOWN_READER_DIVERGENCES.contains(&entry["target"].as_str().unwrap_or_default()) {
        match (&result, &entry["report"]["yaml"]["ok"]) {
            (Ok(r), Json::Bool(true)) if r.yaml.ok == Some(false) => {
                tally.reader_divergences += 1;
                return Ok(());
            }
            _ => return Err(format!("{label}: the recorded reader divergence changed")),
        }
    }
    match (&entry["report"], &entry["raises"], result) {
        (_, _, Err(HeaderReportError::Limit(d))) => {
            tally.limits += 1;
            tally
                .limit_targets
                .push(entry["target"].as_str().unwrap_or_default().to_owned());
            eprintln!("{label}: engine limit {} ({})", d.code, d.message);
            Ok(())
        }
        (report @ Json::Object(_), _, Ok(engine_report)) => {
            compare(&label, &engine_report, report, tally)
        }
        (
            _,
            raises @ Json::Object(_),
            Err(HeaderReportError::Raised {
                python_type,
                message,
                message_exact,
            }),
        ) => {
            let ref_type = raises["type"].as_str().unwrap_or_default();
            let ref_message = raises["message"].as_str().unwrap_or_default();
            let type_ok = if python_type == "YAMLError" {
                PYYAML_ERRORS.contains(&ref_type)
            } else {
                python_type == ref_type
            };
            if !type_ok {
                return Err(format!(
                    "{label}: raises {python_type}, reference {ref_type}"
                ));
            }
            if message_exact && message != ref_message {
                return Err(format!(
                    "{label}: raised message differs\n  engine:    {message:?}\n  reference: {ref_message:?}"
                ));
            }
            tally.raised += 1;
            Ok(())
        }
        (_, _, other) => Err(format!(
            "{label}: outcome differs: engine {other:?}, reference {}",
            if entry["raises"].is_object() {
                "raises"
            } else {
                "report"
            }
        )),
    }
}

fn corpora_present() -> bool {
    // A missing corpus fails unless FH_ALLOW_MISSING_CORPUS=1 (NOT_RUN).
    corpus::locate(&corpus::C_SOURCE).is_some() && corpus::locate(&corpus::C_FROZEN).is_some()
}

#[test]
fn header_report_matches_the_reference_field_by_field() {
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
    let mut failures = Vec::new();
    for entry in entries {
        if let Err(e) = check_entry(&engine, &manifest, entry, &mut tally) {
            failures.push(e);
        }
    }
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
        "header-report parity: {} entries; {} reports equal field by field ({} with a genome match, {} schema \
         failures, {} with directive warnings, {} engine-text messages compared by outcome); {} raise as the \
         reference raises; {} engine limits",
        entries.len(),
        tally.reports,
        tally.genome_compared,
        tally.schema_failures,
        tally.warnings,
        tally.inexact.len(),
        tally.raised,
        tally.limits
    );
    assert_eq!(
        tally.reports
            + tally.raised
            + tally.limits
            + tally.reader_divergences
            + tally.raise_divergences,
        entries.len()
    );
    assert_eq!(
        tally.schema_verdicts, SCHEMA_VERDICT_TARGETS,
        "update SCHEMA_VERDICT_TARGETS"
    );
    let count = |field: &str| tally.inexact.iter().filter(|f| **f == field).count();
    assert_eq!(
        count("yaml"),
        EXPECTED_INEXACT_YAML,
        "update EXPECTED_INEXACT_YAML"
    );
    assert_eq!(
        count("placement"),
        EXPECTED_INEXACT_PLACEMENT,
        "update EXPECTED_INEXACT_PLACEMENT"
    );
    assert_eq!(
        count("schema"),
        EXPECTED_INEXACT_SCHEMA,
        "update EXPECTED_INEXACT_SCHEMA"
    );
    assert_eq!(
        tally.reader_divergences, EXPECTED_READER_DIVERGENCES,
        "the known reader divergences changed: update the list and the count"
    );
    assert_eq!(tally.limits, EXPECTED_LIMITS, "update EXPECTED_LIMITS");
    assert_eq!(
        tally.limit_targets, LIMIT_TARGETS,
        "the limited entries changed"
    );
    assert_eq!(
        tally.raise_divergences, EXPECTED_REFERENCE_RAISES,
        "the entries marked reference_raises changed: update EXPECTED_REFERENCE_RAISES"
    );
    // Exact totals: an entry cannot silently move between outcomes.
    assert_eq!(
        (
            tally.reports,
            tally.raised,
            tally.genome_compared,
            tally.schema_failures,
            tally.warnings
        ),
        EXPECTED_TOTALS,
        "(reports, raised, genome matches, schema failures, with warnings) changed: update EXPECTED_TOTALS"
    );
}

#[test]
fn header_report_guard_fails_on_tampered_expectations() {
    // Every compared field of a report, the raised type and text, and the
    // input digests: a changed expectation must fail the lane.
    if !corpora_present() {
        return;
    }
    let manifest = manifest();
    let engine = reference_engine();
    let entries = manifest["entries"].as_array().unwrap();
    let mut checked = 0;
    // About one entry in seven, chosen by a digest of the entry's identity
    // (target, its digest and the genome's), not by position: adding
    // entries does not reshuffle which existing ones are tampered. The
    // entries with an inexact schema verdict (SCHEMA_VERDICT_TARGETS) are
    // always included, so their exception below stays exercised.
    let sampled = |entry: &Json| {
        let identity = format!(
            "{} {} {}",
            entry["target"].as_str().unwrap_or_default(),
            entry["target_sha256"].as_str().unwrap_or_default(),
            entry["genome_sha256"].as_str().unwrap_or_default(),
        );
        let digest = corpus::sha256_hex(identity.as_bytes());
        u8::from_str_radix(&digest[..2], 16).unwrap() % 7 == 0
            || SCHEMA_VERDICT_TARGETS.contains(&entry["target"].as_str().unwrap_or_default())
    };
    let mut inexact_schema_verdicts = 0;
    for original in entries.iter().filter(|entry| sampled(entry)) {
        let mut tally = Tally::default();
        if check_entry(&engine, &manifest, original, &mut tally).is_err()
            || tally.limits + tally.reader_divergences > 0
        {
            continue;
        }
        let rejects = |tampered: &Json| {
            let mut tally = Tally::default();
            check_entry(&engine, &manifest, tampered, &mut tally).is_err()
        };
        let mut tampered = original.clone();
        tampered["target_sha256"] = "0".repeat(64).into();
        assert!(rejects(&tampered), "target digest");
        if let Some(report) = original.get("report").filter(|r| r.is_object()) {
            for field in ["placement", "yaml", "checksum", "schema", "genome_link"] {
                let mut tampered = original.clone();
                let message = report[field]["message"].as_str().unwrap_or_default();
                tampered["report"][field]["message"] = format!("{message}x").into();
                let inexact = check_entry(&engine, &manifest, original, &mut Tally::default())
                    .is_ok()
                    && engine
                        .gff3_header_report(
                            "input.gff3",
                            &target_bytes(&manifest, original).unwrap(),
                            None,
                        )
                        .is_ok_and(|r| r.inexact.contains(&field));
                if !inexact {
                    assert!(rejects(&tampered), "{field} message");
                }
                let mut tampered = original.clone();
                tampered["report"][field]["ok"] = match &report[field]["ok"] {
                    Json::Bool(true) => Json::Bool(false),
                    Json::Bool(false) => Json::Null,
                    _ => Json::Bool(true),
                };
                // An inexact schema verdict (`python-number`) may differ
                // from the reference's, so such an entry accepts any `ok`;
                // the totals pin those entries (SCHEMA_VERDICT_TARGETS).
                if inexact && field == "schema" {
                    inexact_schema_verdicts += 1;
                } else {
                    assert!(rejects(&tampered), "{field} ok");
                }
            }
            let mut tampered = original.clone();
            tampered["report"]["present"] = (!report["present"].as_bool().unwrap()).into();
            assert!(rejects(&tampered), "present");
            let mut tampered = original.clone();
            tampered["report"]["header_type"] = "FHX".into();
            assert!(rejects(&tampered), "header_type");
            let mut tampered = original.clone();
            tampered["report"]["genome_detail"] = "x".into();
            assert!(rejects(&tampered), "genome_detail");
            let mut tampered = original.clone();
            tampered["report"]["genome_match"] = match report["genome_match"].as_str() {
                Some("matched") => "not matched".into(),
                Some(_) => "matched".into(),
                None => "not checked".into(),
            };
            assert!(rejects(&tampered), "genome_match");
            let mut tampered = original.clone();
            let mut warnings = report["warnings"].as_array().cloned().unwrap_or_default();
            warnings.push("an extra warning".into());
            tampered["report"]["warnings"] = warnings.into();
            assert!(rejects(&tampered), "warnings");
            if original.get("genome").is_some() {
                let mut tampered = original.clone();
                tampered["genome_sha256"] = "0".repeat(64).into();
                assert!(rejects(&tampered), "genome digest");
            }
        } else {
            let mut tampered = original.clone();
            tampered["raises"]["type"] = "KeyError".into();
            assert!(rejects(&tampered), "raised type");
            let mut swapped = original.clone();
            swapped.as_object_mut().unwrap().remove("raises");
            swapped["report"] = serde_json::json!({"present": false});
            assert!(rejects(&swapped), "raise swapped for a report");
        }
        checked += 1;
    }
    assert!(checked >= 250, "too few entries tampered: {checked}");
    assert!(
        inexact_schema_verdicts > 0,
        "no entry with an inexact schema verdict was tampered"
    );
}
