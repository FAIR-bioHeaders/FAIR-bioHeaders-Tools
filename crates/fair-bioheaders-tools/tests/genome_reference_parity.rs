// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `genomeReference` parity (spec 007 D-08; Tools#214, W6 slice B,
//! inventory row 16): Tools-Python
//! `cli.genome_reference_result(reference, [(path,) + cli._parent(path)
//! ...])`, what `verify-links` prints as `genomeReference <accession>:
//! <status> (<detail>)`, captured as DATA in
//! `corpus/genome-reference-parity.json` by
//! `specs/013-w6-genome-reference/parity/generate_genome_reference_parity.py`.
//!
//! Every entry's status, detail text and matched parents must equal the
//! reference's, or the engine must raise what the reference raises: the
//! same exception type (any PyYAML class for `YAMLError`) and, when the
//! engine says its text is exact, the same text. The few PyYAML messages
//! that are the engine reader's own are counted and pinned.

mod corpus;

use data_encoding::BASE64;
use fair_bioheaders_tools::header_report::container_for_name;
use fair_bioheaders_tools::{
    Container, Engine, GenomeInput, GenomeMatch, GenomeReferenceResult, HeaderReportError,
    ParentInput, ParentLinkOptions, ReferenceParent, Value,
};
use std::path::{Path, PathBuf};

fn resolve(rel: &str) -> Option<PathBuf> {
    let (dir, rest) = rel.strip_prefix("{CORP}/")?.split_once('/')?;
    let env = match dir {
        "spec-34bbe21a" => "FH_SPEC_34BBE21A",
        "spec-v060" => "FH_SPEC_V060",
        _ => return None,
    };
    let p = PathBuf::from(std::env::var_os(env)?).join(rest);
    p.exists().then_some(p)
}

fn manifest() -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/genome-reference-parity.json"),
        )
        .expect("committed genomeReference parity manifest"),
    )
    .unwrap()
}

/// The bytes of each parent of `entry`, by label.
fn parent_bytes(
    manifest: &serde_json::Value,
    entry: &serde_json::Value,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out = Vec::new();
    for label in entry["parents"].as_array().unwrap() {
        let label = label.as_str().unwrap();
        let bytes = if let Some(corpus) = entry.get("corpus").and_then(|c| c.get(label)) {
            let rel = corpus["file"].as_str().unwrap();
            let bytes = std::fs::read(resolve(rel).ok_or_else(|| format!("unresolvable {rel}"))?)
                .map_err(|e| e.to_string())?;
            if corpus::sha256_hex(&bytes) != corpus["sha256"].as_str().unwrap() {
                return Err(format!("{rel}: input bytes drift from the manifest"));
            }
            bytes
        } else {
            // A repeated parent is the same pool file under `again/...`.
            let base = label.rsplit('/').next().unwrap();
            let b64 = manifest["genomes"][base]
                .as_str()
                .ok_or_else(|| format!("no pool genome {base}"))?;
            BASE64.decode(b64.as_bytes()).map_err(|e| e.to_string())?
        };
        out.push((label.to_owned(), bytes));
    }
    Ok(out)
}

fn status_text(status: GenomeMatch) -> &'static str {
    status.as_str()
}

/// Compare one entry: `Ok(true)` exact, `Ok(false)` a PyYAML error whose
/// text is the engine reader's own (the reference's class is a PyYAML class).
fn check(
    engine: &Engine,
    manifest: &serde_json::Value,
    entry: &serde_json::Value,
) -> Result<bool, String> {
    let reference_json = &manifest["references"][entry["reference"].as_u64().unwrap() as usize];
    // The engine's JSON reader keeps `40.0` a float, as Python's does.
    let reference = fair_bioheaders_tools::json::load(
        &reference_json.to_string(),
        fair_bioheaders_tools::yaml::YamlLimits {
            nodes: 1000,
            depth: 64,
            scalar_bytes: 1 << 20,
        },
    )
    .map_err(|e| format!("reference: {e:?}"))?
    .value
    .unwrap_or(Value::Null);
    let parents = parent_bytes(manifest, entry)?;
    let inputs: Vec<GenomeInput<'_>> = parents
        .iter()
        .map(|(label, bytes)| GenomeInput {
            label,
            container: container_for_name(label),
            bytes,
        })
        .collect();
    let labels: Vec<&str> = parents.iter().map(|(l, _)| l.as_str()).collect();
    let got = engine.genome_reference_result(&reference, &inputs);
    let differs = |got: String| Err(format!("{entry}\n  engine: {got}"));
    match (&got, entry.get("raises")) {
        (
            Ok(GenomeReferenceResult {
                status,
                detail,
                matched,
            }),
            None,
        ) => {
            let matched: Vec<&str> = matched.iter().map(|&i| labels[i]).collect();
            let expected_matched: Vec<&str> = entry["matched"]
                .as_array()
                .unwrap()
                .iter()
                .map(|m| m.as_str().unwrap())
                .collect();
            if status_text(*status) != entry["status"].as_str().unwrap()
                || detail != entry["detail"].as_str().unwrap()
                || matched != expected_matched
            {
                return differs(format!("{status:?} {detail:?} {matched:?}"));
            }
            Ok(true)
        }
        (
            Err(HeaderReportError::Raised {
                python_type,
                message,
                message_exact,
            }),
            Some(raises),
        ) => {
            let ref_type = raises["type"].as_str().unwrap();
            // A PyYAML error: the generator records its full class, which
            // must name the same exception type.
            let type_ok = if python_type == "YAMLError" {
                raises["yaml_class"]
                    .as_str()
                    .is_some_and(|c| c.starts_with("yaml.") && c.ends_with(&format!(".{ref_type}")))
            } else {
                python_type == ref_type
            };
            if !type_ok {
                return differs(format!("raises {python_type}: {message}"));
            }
            if *message_exact {
                if message != raises["message"].as_str().unwrap() {
                    return differs(format!("raises {python_type}: {message}"));
                }
                return Ok(true);
            }
            // A PyYAML error of the class the reference raised (the engine
            // names `YAMLError` or the class), with the engine's text.
            if !raises["yaml_class"]
                .as_str()
                .is_some_and(|c| c.starts_with("yaml.") && c.ends_with(&format!(".{ref_type}")))
            {
                return differs(format!("inexact {python_type}: {message}"));
            }
            Ok(false)
        }
        // A genome PyYAML reads as other values than YAML 1.2 does: the
        // engine's reader refuses it with an inexact error (so a caller
        // falls back), by pinned label.
        (
            Err(HeaderReportError::Raised {
                python_type,
                message_exact: false,
                ..
            }),
            None,
        ) if python_type == "YAMLError" && labels.iter().any(|l| ENGINE_REFUSES.contains(l)) => {
            Ok(false)
        }
        _ => differs(format!("{got:?}")),
    }
}

/// The manifest's entry count; a regenerated manifest must update it.
const EXPECTED_ENTRIES: usize = 1050;
/// PyYAML errors whose message is the engine reader's text, by the
/// reference's exact PyYAML class (the manifest's `yaml_class`).
const EXPECTED_INEXACT_YAML: &[(&str, usize)] = &[
    ("engine-refuses", 2),
    ("yaml.constructor.ConstructorError", 4),
    ("yaml.parser.ParserError", 10),
    ("yaml.scanner.ScannerError", 63),
];
/// Genomes PyYAML reads as other values than YAML 1.2 (`[?x]`), which the
/// engine's reader refuses with an inexact error; counted under
/// `engine-refuses` in [`EXPECTED_INEXACT_YAML`].
const ENGINE_REFUSES: &[&str] = &["flow-question-adjacent.fhr.fa"];

#[test]
fn genome_reference_matches_the_reference() {
    if corpus::locate(&corpus::C_SOURCE).is_none() || corpus::locate(&corpus::C_FROZEN).is_none() {
        return;
    }
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, manifest["count"].as_u64().unwrap());
    let engine = Engine::new().unwrap();
    let mut failures = Vec::new();
    let mut inexact: std::collections::BTreeMap<String, usize> = Default::default();
    for entry in entries {
        match check(&engine, &manifest, entry) {
            Ok(true) => {}
            Ok(false) => {
                let class = entry["raises"]["yaml_class"]
                    .as_str()
                    .unwrap_or("engine-refuses");
                *inexact.entry(class.to_owned()).or_default() += 1;
            }
            Err(f) => failures.push(f),
        }
    }
    for f in failures.iter().take(20) {
        eprintln!("{f}\n");
    }
    assert!(
        failures.is_empty(),
        "{} of {} entries differ",
        failures.len(),
        entries.len()
    );
    assert_eq!(entries.len(), EXPECTED_ENTRIES, "update EXPECTED_ENTRIES");
    let expected: std::collections::BTreeMap<String, usize> = EXPECTED_INEXACT_YAML
        .iter()
        .map(|&(class, count)| (class.to_owned(), count))
        .collect();
    assert_eq!(inexact, expected, "inexact PyYAML messages by class");
    // Every outcome is represented.
    let count = |status: &str| {
        entries
            .iter()
            .filter(|e| e.get("status").and_then(|s| s.as_str()) == Some(status))
            .count()
    };
    assert!(count("matched") >= 50, "too few matched");
    assert!(count("not matched") >= 100, "too few not matched");
    assert!(count("not checked") >= 100, "too few not checked");
    let multi_matched = entries
        .iter()
        .filter(|e| e["matched"].as_array().is_some_and(|m| m.len() >= 2))
        .count();
    assert!(multi_matched >= 5, "too few calls matching several genomes");
}

#[test]
fn genome_reference_guard_fails_on_tampered_expectations() {
    if corpus::locate(&corpus::C_SOURCE).is_none() || corpus::locate(&corpus::C_FROZEN).is_none() {
        return;
    }
    let engine = Engine::new().unwrap();
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    let mut checked = 0;
    for original in entries.iter().filter(|e| {
        e.get("status").is_some()
            && !e["parents"]
                .as_array()
                .unwrap()
                .iter()
                .any(|p| ENGINE_REFUSES.contains(&p.as_str().unwrap()))
    }) {
        assert_eq!(check(&engine, &manifest, original), Ok(true));
        let mut tampered = original.clone();
        tampered["detail"] = format!("{}.", original["detail"].as_str().unwrap()).into();
        assert!(check(&engine, &manifest, &tampered).is_err());
        let mut tampered = original.clone();
        let other = if original["status"] == "matched" {
            "not matched"
        } else {
            "matched"
        };
        tampered["status"] = other.into();
        assert!(check(&engine, &manifest, &tampered).is_err());
        let mut tampered = original.clone();
        let mut matched = original["matched"].as_array().unwrap().clone();
        if matched.pop().is_none() {
            matched.push("extra.fa".into());
        }
        tampered["matched"] = matched.into();
        assert!(check(&engine, &manifest, &tampered).is_err());
        let mut raising = original.clone();
        raising.as_object_mut().unwrap().remove("status");
        raising["raises"] = serde_json::json!({"type": "ValueError", "message": "x"});
        assert!(check(&engine, &manifest, &raising).is_err());
        checked += 1;
    }
    assert!(checked >= 500, "mutation sample too small: {checked}");
    let mut raised = 0;
    for original in entries.iter().filter(|e| {
        e.get("raises")
            .is_some_and(|r| r.get("yaml_class").is_none())
    }) {
        let mut tampered = original.clone();
        let message = original["raises"]["message"].as_str().unwrap();
        tampered["raises"]["message"] = format!("{message}.").into();
        assert!(check(&engine, &manifest, &tampered).is_err());
        let mut tampered = original.clone();
        tampered["raises"]["type"] = "KeyError".into();
        assert!(check(&engine, &manifest, &tampered).is_err());
        raised += 1;
    }
    assert!(raised >= 200, "raise mutation sample too small: {raised}");
    // An inexact PyYAML entry is accepted only with a PyYAML class of the
    // same type recorded.
    let mut yaml = 0;
    for original in entries
        .iter()
        .filter(|e| e["raises"].get("yaml_class").is_some())
    {
        let own = original["raises"]["yaml_class"].as_str().unwrap();
        let other = if own.ends_with(".ParserError") {
            "yaml.scanner.ScannerError"
        } else {
            "yaml.parser.ParserError"
        };
        for class in [other, "builtins.ValueError"] {
            let mut tampered = original.clone();
            tampered["raises"]["yaml_class"] = class.into();
            assert!(check(&engine, &manifest, &tampered).is_err(), "{class}");
        }
        let mut removed = original.clone();
        removed["raises"]
            .as_object_mut()
            .unwrap()
            .remove("yaml_class");
        assert!(check(&engine, &manifest, &removed).is_err());
        yaml += 1;
    }
    assert_eq!(yaml, 77, "PyYAML entries");
}

/// Whether an engine value (as exact JSON) is the reference's Python value
/// (as its JSON): equal, with a decimal compared as the `float` Python reads.
fn same_python_value(engine: &serde_json::Value, reference: &serde_json::Value) -> bool {
    use serde_json::Value as J;
    match (engine, reference) {
        (J::Number(a), J::Number(b)) => {
            let text = |n: &serde_json::Number| n.to_string();
            if text(a).contains(['.', 'e', 'E']) || text(b).contains(['.', 'e', 'E']) {
                text(a).parse::<f64>().ok() == text(b).parse::<f64>().ok()
            } else {
                text(a) == text(b)
            }
        }
        (J::Array(a), J::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b).all(|(x, y)| same_python_value(x, y))
        }
        // The manifest's keys are sorted; key order is not compared.
        (J::Object(a), J::Object(b)) => {
            a.len() == b.len()
                && a.iter()
                    .all(|(k, x)| b.get(k).is_some_and(|y| same_python_value(x, y)))
        }
        _ => engine == reference,
    }
}

/// Every pooled file, given to `verify_parent_links` as a parent with the
/// container its name gives, has the reference's `_parent` reading as its
/// row's `reference` view (review of Tools-Python #30): the same checksum,
/// header type and metadata, the same reason (exactly, when the engine says
/// it is exact), or the same exception.
#[test]
fn parent_rows_read_as_the_reference() {
    let manifest = manifest();
    let engine = Engine::new().unwrap();
    let target = BASE64
        .decode(
            manifest["genomes"]["match.fhr.fa"]
                .as_str()
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
    let reads = manifest["reads"].as_object().expect("reads");
    assert!(reads.len() >= 38, "{} reads", reads.len());
    let mut failures = Vec::new();
    let mut refused = 0;
    for (label, expected) in reads {
        let bytes = BASE64
            .decode(manifest["genomes"][label].as_str().unwrap().as_bytes())
            .unwrap();
        // A name the reference does not read is never handed over as a
        // sequence; as metadata it is viewed as an unsupported file type.
        let container = container_for_name(label).unwrap_or(Container::MetadataYaml);
        let report = engine
            .verify_parent_links(
                &target,
                &[ParentInput {
                    label,
                    container,
                    bytes: &bytes,
                }],
                &ParentLinkOptions::default(),
            )
            .unwrap();
        let row = &report.parents[0];
        let ok = match (
            &row.reference,
            expected.get("parent"),
            expected.get("raises"),
        ) {
            (
                ReferenceParent::Read {
                    checksum,
                    header_type,
                    metadata,
                },
                Some(tuple),
                None,
            ) => {
                tuple[0].as_str() == Some(checksum.as_str())
                    && tuple[1].as_str() == header_type.as_deref()
                    && tuple[2].is_null()
                    && same_python_value(&metadata.to_json(), &tuple[3])
            }
            (
                ReferenceParent::Unread {
                    reason,
                    reason_exact,
                },
                Some(tuple),
                None,
            ) => {
                refused += 1;
                tuple[0].is_null()
                    && tuple[3].is_null()
                    && (!reason_exact || tuple[2].as_str() == Some(reason.as_str()))
            }
            (
                ReferenceParent::Raised {
                    python_type,
                    message,
                    message_exact,
                },
                None,
                Some(raises),
            ) => {
                let ref_type = raises["type"].as_str().unwrap();
                let type_ok = python_type == ref_type
                    || (python_type == "YAMLError"
                        && raises["yaml_class"].as_str().is_some_and(|c| {
                            c.starts_with("yaml.") && c.ends_with(&format!(".{ref_type}"))
                        }));
                type_ok && (!message_exact || raises["message"].as_str() == Some(message.as_str()))
            }
            // Read by PyYAML as other values than YAML 1.2: refused, inexact.
            (
                ReferenceParent::Raised {
                    message_exact: false,
                    ..
                },
                Some(_),
                None,
            ) => ENGINE_REFUSES.contains(&label.as_str()),
            _ => false,
        };
        if !ok {
            failures.push(format!(
                "{label}: engine {:?}\n  reference {expected}",
                row.reference
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(refused >= 12, "{refused} unread views");
}

/// Where the reference's reason depends on its construction order (two
/// integers over its limit with different digit counts), or an integer over
/// the limit may come before a non-string key, the engine says the reason
/// is not exactly the reference's; the comparison then raises inexactly, so
/// a caller that must behave as the reference falls back.
#[test]
fn order_dependent_reasons_are_inexact() {
    let manifest = manifest();
    let engine = Engine::new().unwrap();
    let genome = BASE64
        .decode(
            manifest["genomes"]["match.fhr.fa"]
                .as_str()
                .unwrap()
                .as_bytes(),
        )
        .unwrap();
    let reference = Value::Object(vec![("seqcol_id".into(), Value::String("x".into()))]);
    for line in [
        format!("x-junk: [{}, {}]", "9".repeat(4301), "9".repeat(4302)),
        format!("x-junk: {{1: x, z: {}}}", "9".repeat(4301)),
    ] {
        let bytes = [format!(";~{line}\n").as_bytes(), &genome].concat();
        let report = engine
            .verify_parent_links(
                &genome,
                &[ParentInput {
                    label: "g.fa",
                    container: Container::Fasta,
                    bytes: &bytes,
                }],
                &ParentLinkOptions::default(),
            )
            .unwrap();
        assert!(
            matches!(
                &report.parents[0].reference,
                ReferenceParent::Unread {
                    reason_exact: false,
                    ..
                }
            ),
            "{line:.40}: {:?}",
            report.parents[0].reference
        );
        let got = engine.genome_reference_result(
            &reference,
            &[GenomeInput {
                label: "g.fa",
                container: Some(Container::Fasta),
                bytes: &bytes,
            }],
        );
        assert!(
            matches!(
                got,
                Err(HeaderReportError::Raised {
                    message_exact: false,
                    ..
                })
            ),
            "{line:.40}: {got:?}"
        );
    }
}
