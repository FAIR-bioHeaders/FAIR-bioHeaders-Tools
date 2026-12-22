// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P6 (T029): the canonical checksum pattern, the FHR `schema`
//! pattern and the R15 minor gate of the v1.0.0 contracts, under the
//! default `family-1` profile, over the pinned prepared v1.0.0 suite
//! (C-V100) and synthetic records.
//!
//! - R4: FHR 3.0, FHP 2.0 and FHGFF3 2.0 state the canonical checksum class
//!   by `pattern` on the root `checksum` and on every `derivedFrom[].checksum`.
//!   A non-canonical checksum is then one `R4.non-canonical-checksum` at its
//!   JSON Pointer, and the schema's own `pattern`/`minLength`/`maxLength`
//!   errors on that value are left out. Every non-canonical checksum is
//!   reported, not only the first. Earlier contracts keep the earlier
//!   reporting unchanged: the first non-canonical checksum only, beside the
//!   schema errors their 43-character pattern gives.
//! - FHR `schema`: FHR 3.0 constrains it to a FAIR-bioHeaders FHR URL, so a
//!   V5 value stating `'3.0'` selects FHR 3.0 and is invalid at `/schema`.
//! - R15: the minor gate (`R15.extension-not-in-version`) is a contract that
//!   spans minors; the v1.0.0 contracts list one, and an extension field is
//!   allowed in every record they read.
//!
//! Which applies follows the SELECTED contract, not the stated
//! `schemaVersion`.

mod corpus;

use corpus::C_V100;
use fair_bioheaders_tools::{Container, Engine, EngineBuilder, Operation, Report, Severity};
use serde_json::Value as Json;

const R4: &str = "R4.non-canonical-checksum";
const R4_MESSAGE: &str = "R4: checksum must be canonical base64 SHA-512/256";
/// FHR 3.0 `schema`.
const FHR_SCHEMA: &str = r"^(https://raw\.githubusercontent\.com/FAIR-bioHeaders/(FHR|FAIR-bioHeaders)-Specification/(main|v[0-9]+\.[0-9]+\.[0-9]+)/fhr\.json|https://w3id\.org/fair-bioheaders/fhr/v[0-9]+\.[0-9]+\.[0-9]+/?)$";
const RAW_MAIN: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json";
const RAW_MAIN_OLD: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json";
/// A canonical checksum, and the same digest with an unused bit set.
const GOOD: &str = "Z1p/siczUlN/N+lDB5Kg6vFRrztGErgLw9H4MfVfZeU=";
const ODD: &str = "Z1p/siczUlN/N+lDB5Kg6vFRrztGErgLw9H4MfVfZeV=";

/// Python's `repr` of a pattern string, as the engine's messages show it.
fn repr(pattern: &str) -> String {
    format!("'{}'", pattern.replace('\\', "\\\\"))
}

fn mismatch(value: &str, pattern: &str) -> String {
    format!("{value} does not match {}", repr(pattern))
}

/// The not-line-feed guard beside a v1.0.0 pattern.
fn guard(value: &str) -> String {
    format!(r"{value} should not be valid under {{'pattern': '\n'}}")
}

fn w3id(kind: &str, release: &str) -> String {
    format!("https://w3id.org/fair-bioheaders/{kind}/{release}")
}

type Found = Vec<(String, Option<String>, String)>;

fn errors(report: &Report) -> Found {
    report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| {
            (
                d.code.to_string(),
                d.location.json_pointer.clone(),
                d.message.clone(),
            )
        })
        .collect()
}

fn r4(pointer: &str) -> (String, Option<String>, String) {
    (
        R4.to_owned(),
        Some(pointer.to_owned()),
        R4_MESSAGE.to_owned(),
    )
}

#[test]
fn v100_checksum_and_schema_by_vector() {
    let pin = &C_V100;
    let Some(root) = corpus::locate(pin) else {
        return;
    };
    let manifest = corpus::manifest(&root, pin);
    let engine = Engine::new().expect("engine");
    assert_eq!(engine.provenance().profile_id, "family-1");
    let vector = |id: &str| -> Json {
        manifest["vectors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap_or_else(|| panic!("{id} not in the manifest"))
            .clone()
    };
    let report = |id: &str| {
        corpus::check_vector(&engine, &root, &vector(id)).unwrap_or_else(|e| panic!("{id}: {e}"))
    };
    let mut wrong: Vec<String> = Vec::new();

    // Valid: canonical checksums, an extension field under FHR 3.0, the
    // accepted FHR `schema` forms.
    for id in [
        "fasta-fhr3-minimal",
        "gfa-fhr3-minimal",
        "fhp-fasta-fhp2-minimal",
        "fhgff3-fhgff3v2-minimal",
        "fasta-fhr3-extension-field",
    ] {
        let got = errors(&report(id));
        if !got.is_empty() {
            wrong.push(format!("{id}: errors {got:?}"));
        }
    }

    let other = "'https://example.org/schemas/my-fhr-profile.json'";
    let newline = r"'https://w3id.org/fair-bioheaders/fhr/v1.0.0\n'";
    let cases: Vec<(&str, Found)> = vec![
        // R4: one diagnostic per non-canonical checksum, the root's and a
        // parent's alike; no schema `pattern` error beside it.
        // The checksum line itself is checked too (R5, every version).
        (
            "fhp-fasta-fhp2-noncanonical-checksum",
            vec![r4("/checksum"), (
                "R5.checksum-line-content".to_owned(),
                None,
                "The checksum header line must hold only the checksum value: 44 canonical base64 \
                 characters, optionally quoted, with no comment, tag, tab or other text \
                 (FAIR-bioHeaders-Specification docs/FORMAT.md R4 and R5)"
                    .to_owned(),
            )],
        ),
        (
            "fhp-fasta-fhp2-noncanonical-parent",
            vec![r4("/derivedFrom/0/checksum")],
        ),
        (
            "fhgff3-fhgff3v2-noncanonical-genome-checksum",
            vec![r4("/derivedFrom/0/checksum")],
        ),
        // FHR `schema`: a V5 value stating '3.0' is read by FHR 3.0, whose
        // pattern rejects it.
        (
            "fasta-fhr3-schema-other-value",
            vec![(
                "SCHEMA.fhr".to_owned(),
                Some("/schema".to_owned()),
                mismatch(other, FHR_SCHEMA),
            )],
        ),
        (
            "fasta-fhr3-schema-trailing-newline",
            // The not-line-feed guard first, then the pattern.
            vec![
                (
                    "SCHEMA.fhr".to_owned(),
                    Some("/schema".to_owned()),
                    guard(newline),
                ),
                (
                    "SCHEMA.fhr".to_owned(),
                    Some("/schema".to_owned()),
                    mismatch(newline, FHR_SCHEMA),
                ),
            ],
        ),
    ];
    for (id, expected) in cases {
        let r = report(id);
        let got = errors(&r);
        if got != expected {
            wrong.push(format!(
                "{id}:\n  got      {got:?}\n  expected {expected:?}"
            ));
        }
        let file = r.selection.as_ref().map(|s| s.schema_file.as_str());
        if !file.is_some_and(|f| ["fhr-3.0.json", "fhp-2.0.json", "fhgff3-2.0.json"].contains(&f)) {
            wrong.push(format!("{id}: selected {file:?}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A small FHR FASTA record; `extra` lines go before the checksum line.
fn fasta(schema: &str, version: &str, checksum: &str, extra: &str) -> Vec<u8> {
    format!(
        ";~schema: '{schema}'\n\
         ;~schemaVersion: '{version}'\n\
         ;~genome: Synthetic genome\n\
         ;~taxon:\n\
         ;~  name: Homo sapiens\n\
         ;~  uri: 'https://identifiers.org/taxonomy:9606'\n\
         ;~version: '1.0.0'\n\
         ;~metadataAuthor:\n\
         ;~- name: Synthetic author\n\
         ;~assemblyAuthor:\n\
         ;~- name: Synthetic author\n\
         ;~dateCreated: '2026-12-22'\n\
         ;~masking: not-masked\n\
         {extra}\
         ;~checksum: '{checksum}'\n\
         >c1\n\
         ACGT\n"
    )
    .into_bytes()
}

/// A small FHP FASTA record with two parents.
fn fhp(schema: &str, version: &str, root: &str, parents: [&str; 2]) -> Vec<u8> {
    format!(
        ";~schema: '{schema}'\n\
         ;~schemaVersion: '{version}'\n\
         ;~proteome: Synthetic proteome\n\
         ;~sourceType: predicted\n\
         ;~taxon:\n\
         ;~  name: Homo sapiens\n\
         ;~  uri: 'https://identifiers.org/taxonomy:9606'\n\
         ;~version: '1.0.0'\n\
         ;~metadataAuthor:\n\
         ;~- name: Synthetic author\n\
         ;~dateCreated: '2026-12-22'\n\
         ;~derivedFrom:\n\
         ;~- headerType: FHR\n\
         ;~  checksum: '{}'\n\
         ;~  relationship: translatedFrom\n\
         ;~- headerType: FHR\n\
         ;~  checksum: '{}'\n\
         ;~  relationship: translatedFrom\n\
         ;~checksum: '{root}'\n\
         >p1\n\
         MKV\n",
        parents[0], parents[1]
    )
    .into_bytes()
}

fn validate(engine: &Engine, container: Container, bytes: &[u8]) -> Report {
    engine
        .verify_bytes(Operation::Validate, container, bytes)
        .expect("report")
}

/// Errors at a `checksum` pointer.
fn at_checksums(report: &Report) -> Found {
    errors(report)
        .into_iter()
        .filter(|(_, p, _)| p.as_deref().is_some_and(|p| p.ends_with("checksum")))
        .collect()
}

/// (case, engine, schema, schemaVersion, the selected contract file).
type Case<'a> = (&'a str, &'a Engine, String, &'a str, &'a str);

/// The R4 reporting and the R15 gate follow the SELECTED contract, not
/// the stated `schemaVersion`; `python` and `test-narrow` never select a
/// v1.0.0 contract and keep the earlier reporting.
#[test]
fn checksum_reporting_follows_the_selected_contract() {
    let family = Engine::new().expect("engine");
    let python = EngineBuilder::new().profile("python").build().unwrap();
    let narrow = EngineBuilder::new().profile("test-narrow").build().unwrap();
    let cases: Vec<Case> = vec![
        (
            "family-1 v1.0.0 '3.0'",
            &family,
            w3id("fhr", "v1.0.0"),
            "3.0",
            "fhr-3.0.json",
        ),
        (
            "family-1 raw-main '3.0'",
            &family,
            RAW_MAIN.into(),
            "3.0",
            "fhr-3.0.json",
        ),
        // A pinned v1.0.0 citation selects FHR 3.0 whatever is stated.
        (
            "family-1 v1.0.0 '2.1'",
            &family,
            w3id("fhr", "v1.0.0"),
            "2.1",
            "fhr-3.0.json",
        ),
        (
            "family-1 v1.0.0 '2.0'",
            &family,
            w3id("fhr", "v1.0.0"),
            "2.0",
            "fhr-3.0.json",
        ),
        // V8: raw-main stating an earlier major reads v0.8.0.
        (
            "family-1 raw-main '2.1' (V8)",
            &family,
            RAW_MAIN.into(),
            "2.1",
            "fhr-2.1.json",
        ),
        (
            "family-1 v0.8.0 '3.0'",
            &family,
            w3id("fhr", "v0.8.0"),
            "3.0",
            "fhr-2.1.json",
        ),
        (
            "family-1 v0.4.0 '2.0'",
            &family,
            w3id("fhr", "v0.4.0"),
            "2.0",
            "fhr-2.0.json",
        ),
        (
            "python raw-main '3.0'",
            &python,
            RAW_MAIN.into(),
            "3.0",
            "fhr-2.1.json",
        ),
        (
            "python v0.8.0 '2.1'",
            &python,
            w3id("fhr", "v0.8.0"),
            "2.1",
            "fhr-2.1.json",
        ),
        (
            "test-narrow raw-main '3.0'",
            &narrow,
            RAW_MAIN.into(),
            "3.0",
            "fhr-2.1.json",
        ),
    ];
    let short = &GOOD[..43];
    let mut wrong: Vec<String> = Vec::new();
    for (case, engine, schema, version, expected_file) in cases {
        let v1 = expected_file == "fhr-3.0.json";
        for (checksum, expected) in [
            (GOOD, vec![]),
            // The 2.x pattern admits the unused bit: R4 alone everywhere.
            (ODD, vec![r4("/checksum")]),
            // Too short: under 2.x the schema's `minLength` and `pattern`
            // errors and R4 (unchanged, `minLength` 44 in the engine's
            // "non-empty" wording included); under 3.0 R4 alone.
            (
                short,
                if v1 {
                    vec![r4("/checksum")]
                } else {
                    vec![
                        (
                            "SCHEMA.fhr".to_owned(),
                            Some("/checksum".to_owned()),
                            format!("'{short}' should be non-empty"),
                        ),
                        (
                            "SCHEMA.fhr".to_owned(),
                            Some("/checksum".to_owned()),
                            mismatch(&format!("'{short}'"), "^[A-Za-z0-9+/]{43}=$"),
                        ),
                        r4("/checksum"),
                    ]
                },
            ),
        ] {
            let report = validate(
                engine,
                Container::Fasta,
                &fasta(&schema, version, checksum, ""),
            );
            let file = report.selection.as_ref().map(|s| s.schema_file.as_str());
            if file != Some(expected_file) {
                wrong.push(format!(
                    "{case}: selected {file:?}, expected {expected_file}"
                ));
            }
            let got = at_checksums(&report);
            if got != expected {
                wrong.push(format!(
                    "{case} {checksum}:\n  got      {got:?}\n  expected {expected:?}"
                ));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// FHP 2.0 and FHGFF3 2.0: every non-canonical checksum is reported once,
/// the root's and each parent's; under FHP 1.2 only the first (unchanged).
#[test]
fn every_non_canonical_checksum_once() {
    let family = Engine::new().expect("engine");
    let python = EngineBuilder::new().profile("python").build().unwrap();
    let all = vec![
        r4("/derivedFrom/0/checksum"),
        r4("/derivedFrom/1/checksum"),
        r4("/checksum"),
    ];
    let mut wrong: Vec<String> = Vec::new();
    for (case, engine, schema, version, expected) in [
        (
            "FHP 2.0",
            &family,
            w3id("fhp", "v1.0.0"),
            "2.0",
            all.clone(),
        ),
        // Earlier contracts: the first in the contract's property order.
        (
            "FHP 1.2 (v0.8.0)",
            &family,
            w3id("fhp", "v0.8.0"),
            "1.2",
            vec![r4("/checksum")],
        ),
        (
            "python FHP 1.2 (raw-main)",
            &python,
            "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhp.json".into(),
            "1.2",
            vec![r4("/checksum")],
        ),
    ] {
        let report = validate(engine, Container::Fasta, &fhp(&schema, version, ODD, [ODD, ODD]));
        let mut got = at_checksums(&report);
        got.sort();
        let mut expected = expected;
        expected.sort();
        if got != expected {
            wrong.push(format!(
                "{case}:\n  got      {got:?}\n  expected {expected:?}"
            ));
        }
    }
    // One canonical parent between two that are not.
    let report = validate(
        &family,
        Container::Fasta,
        &fhp(&w3id("fhp", "v1.0.0"), "2.0", GOOD, [ODD, GOOD]),
    );
    let got = at_checksums(&report);
    if got != vec![r4("/derivedFrom/0/checksum")] {
        wrong.push(format!("FHP 2.0 one parent: {got:?}"));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// FHR 3.0 constrains `schema` to a FAIR-bioHeaders FHR URL: the accepted
/// forms are valid, and any other (V5) value stating `'3.0'` is invalid at
/// `/schema` under `family-1`. `python` reads the same V5 value as FHR 2.1
/// (v0.8.0), whose `schema` is any string.
#[test]
fn fhr_schema_pattern() {
    let family = Engine::new().expect("engine");
    let python = EngineBuilder::new().profile("python").build().unwrap();
    let mut wrong: Vec<String> = Vec::new();
    for schema in [
        w3id("fhr", "v1.0.0"),
        format!("{}/", w3id("fhr", "v1.0.0")),
        RAW_MAIN.to_owned(),
        RAW_MAIN_OLD.to_owned(),
        "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/v1.0.0/fhr.json"
            .to_owned(),
    ] {
        let report = validate(&family, Container::Fasta, &fasta(&schema, "3.0", GOOD, ""));
        let got = errors(&report);
        let file = report.selection.as_ref().map(|s| s.schema_file.clone());
        if !got.is_empty() || file.as_deref() != Some("fhr-3.0.json") {
            wrong.push(format!("{schema}: {file:?} {got:?}"));
        }
    }
    for value in [
        "https://example.org/schemas/my-fhr-profile.json",
        "fhr",
        "http://w3id.org/fair-bioheaders/fhr/v1.0.0",
        "https://w3id.org/fair-bioheaders/fhr/v1.0.0#",
        "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json?x",
        "https://raw.githubusercontent.com/someone/FAIR-bioHeaders-Specification/main/fhr.json",
    ] {
        let bytes = fasta(value, "3.0", GOOD, "");
        let report = validate(&family, Container::Fasta, &bytes);
        let file = report
            .selection
            .as_ref()
            .map(|s| (s.schema_file.clone(), s.rule));
        let expected = vec![(
            "SCHEMA.fhr".to_owned(),
            Some("/schema".to_owned()),
            mismatch(&format!("'{value}'"), FHR_SCHEMA),
        )];
        let got = errors(&report);
        if got != expected {
            wrong.push(format!(
                "family-1 {value} ({file:?}):\n  got      {got:?}\n  expected {expected:?}"
            ));
        }
        // python: FHR 2.1 reads it; `schema` is any string there, and only
        // the stated version is wrong.
        let report = validate(&python, Container::Fasta, &bytes);
        let file = report.selection.as_ref().map(|s| s.schema_file.clone());
        let at_schema: Found = errors(&report)
            .into_iter()
            .filter(|(_, p, _)| p.as_deref() == Some("/schema"))
            .collect();
        if file.as_deref() != Some("fhr-2.1.json") || !at_schema.is_empty() {
            wrong.push(format!("python {value}: {file:?} {at_schema:?}"));
        }
    }
    // A V5 value stating '2.1' reads FHR 2.1 (V8): valid.
    let report = validate(
        &family,
        Container::Fasta,
        &fasta(
            "https://example.org/schemas/my-fhr-profile.json",
            "2.1",
            GOOD,
            "",
        ),
    );
    let file = report.selection.as_ref().map(|s| s.schema_file.clone());
    if file.as_deref() != Some("fhr-2.1.json") || !errors(&report).is_empty() {
        wrong.push(format!("V5 '2.1': {file:?} {:?}", errors(&report)));
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// R15: an extension field is allowed in every record FHR 3.0 reads, the
/// stated version notwithstanding (one minor, no gate); FHR 2.1 keeps its
/// gate for a record that states `'2.0'`.
#[test]
fn minor_gate_follows_the_selected_contract() {
    let family = Engine::new().expect("engine");
    let python = EngineBuilder::new().profile("python").build().unwrap();
    let extra = ";~x-note: synthetic\n";
    let mut wrong: Vec<String> = Vec::new();
    for (case, engine, schema, version, gated) in [
        (
            "family-1 v1.0.0 '3.0'",
            &family,
            w3id("fhr", "v1.0.0"),
            "3.0",
            false,
        ),
        (
            "family-1 v1.0.0 '2.0'",
            &family,
            w3id("fhr", "v1.0.0"),
            "2.0",
            false,
        ),
        (
            "family-1 raw-main '3.0'",
            &family,
            RAW_MAIN.to_owned(),
            "3.0",
            false,
        ),
        (
            "family-1 v0.8.0 '2.0'",
            &family,
            w3id("fhr", "v0.8.0"),
            "2.0",
            true,
        ),
        (
            "family-1 v0.8.0 '2.1'",
            &family,
            w3id("fhr", "v0.8.0"),
            "2.1",
            false,
        ),
        (
            "python raw-main '2.0'",
            &python,
            RAW_MAIN.to_owned(),
            "2.0",
            true,
        ),
    ] {
        let report = validate(
            engine,
            Container::Fasta,
            &fasta(&schema, version, GOOD, extra),
        );
        let file = report.selection.as_ref().map(|s| s.schema_file.clone());
        let r15: Found = errors(&report)
            .into_iter()
            .filter(|(c, _, m)| c.starts_with("R15") || m.contains("x-note") || m.contains("^x-"))
            .collect();
        if r15.is_empty() == gated {
            wrong.push(format!("{case} ({file:?}): {r15:?}"));
        }
        if !gated && file.as_deref() == Some("fhr-3.0.json") {
            // Only the stated version can be wrong.
            let other: Found = errors(&report)
                .into_iter()
                .filter(|(_, p, _)| p.as_deref() != Some("/schemaVersion"))
                .collect();
            if !other.is_empty() {
                wrong.push(format!("{case}: {other:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
