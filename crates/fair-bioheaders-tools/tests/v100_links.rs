// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P5 (T027): the R14 link pattern of the v1.0.0 contracts.
//!
//! From FHR 3.0, FHP 2.0 and FHGFF3 2.0 a schema `pattern` beside
//! `format: uri` states R14 on every link field (FAIR-bioHeaders-
//! Specification docs/FORMAT.md R14), so a value it rejects gets that
//! schema error alone and no `R14.link-scheme` warning. Earlier contracts
//! keep the warning on every `format: uri` field, their patterned
//! `taxon.uri` included. Which applies follows the SELECTED contract, not
//! the record's stated `schemaVersion`.

mod corpus;

use corpus::C_V100;
use fair_bioheaders_tools::{Container, Engine, EngineBuilder, Operation, Report, Severity};
use serde_json::Value as Json;

const RAW_MAIN: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json";
const R14: &str = "links should use http or https (accepted: http, https, ftp, urn, doi, info; docs/FORMAT.md R14)";

fn w3id(release: &str) -> String {
    format!("https://w3id.org/fair-bioheaders/fhr/{release}")
}

/// A small FHR FASTA file with one `relatedLink` and the given `taxon.uri`.
fn fasta(schema: &str, version: &str, taxon: &str, link: &str) -> Vec<u8> {
    format!(
        ";~schema: {schema}\n\
         ;~schemaVersion: {version}\n\
         ;~genome: Synthetic genome\n\
         ;~taxon:\n\
         ;~  name: Homo sapiens\n\
         ;~  uri: '{taxon}'\n\
         ;~version: '1.0.0'\n\
         ;~metadataAuthor:\n\
         ;~- name: Synthetic author\n\
         ;~assemblyAuthor:\n\
         ;~- name: Synthetic author\n\
         ;~dateCreated: '2026-12-21'\n\
         ;~masking: not-masked\n\
         ;~relatedLink:\n\
         ;~- '{link}'\n\
         >c1\n\
         ACGT\n"
    )
    .into_bytes()
}

fn r14(report: &Report) -> Vec<String> {
    report
        .diagnostics
        .iter()
        .filter(|d| d.code == "R14.link-scheme")
        .map(|d| d.message.clone())
        .collect()
}

fn error_at(report: &Report, pointer: &str) -> bool {
    report.diagnostics.iter().any(|d| {
        d.severity == Severity::Error && d.location.json_pointer.as_deref() == Some(pointer)
    })
}

const NCBI: &str = "https://identifiers.org/taxonomy:9606";
const LINK: &str = "https://example.org/synthetic";

/// Links the v1.0.0 pattern rejects: a non-link scheme, a non-ASCII
/// character (percent-encode or punycode it), and an `http`/`https`/`ftp`
/// URL whose first authority character is one of `/?#:@` (or `.`, `-`).
/// Under 2.x only the scheme and the `https:///` form are warned about:
/// the others have an accepted scheme, `//` and a first character that is
/// not `/` (FORMAT.md R14, the earlier definition).
const REJECTED: [(&str, Option<&str>); 10] = [
    (
        "javascript:void(0)",
        Some("uses the URI scheme 'javascript'"),
    ),
    ("https:///x", Some("is not an absolute https URL")),
    ("http://?q", None),
    ("http://#f", None),
    ("http://:80/", None),
    ("http://@example.org/", None),
    ("ftp://.example.org/", None),
    ("https://éx.example/", None),
    ("https://example.org/café", None),
    ("doi:10.1000/é", None),
];

/// (case, engine, schema, schemaVersion, the selected contract file).
type Case<'a> = (&'a str, &'a Engine, String, &'a str, &'a str);

#[test]
fn link_warnings_follow_the_selected_contract() {
    let family = Engine::new().expect("engine");
    let python = EngineBuilder::new().profile("python").build().unwrap();
    let cases: Vec<Case> = vec![
        (
            "family-1 v1.0.0 '3.0'",
            &family,
            w3id("v1.0.0"),
            "'3.0'",
            "fhr-3.0.json",
        ),
        (
            "family-1 raw-main '3.0'",
            &family,
            RAW_MAIN.into(),
            "'3.0'",
            "fhr-3.0.json",
        ),
        // A pinned v1.0.0 citation selects FHR 3.0 whatever the record states.
        (
            "family-1 v1.0.0 '2.1'",
            &family,
            w3id("v1.0.0"),
            "'2.1'",
            "fhr-3.0.json",
        ),
        // V8: raw-main stating an earlier major reads that major.
        (
            "family-1 raw-main '2.1' (V8)",
            &family,
            RAW_MAIN.into(),
            "'2.1'",
            "fhr-2.1.json",
        ),
        (
            "family-1 v0.6.0 '2.1'",
            &family,
            w3id("v0.6.0"),
            "'2.1'",
            "fhr-2.1.json",
        ),
        (
            "family-1 v0.4.0 '2.0'",
            &family,
            w3id("v0.4.0"),
            "'2.0'",
            "fhr-2.0.json",
        ),
        // The `python` profile reads raw-main as v0.8.0, even for '3.0'.
        (
            "python raw-main '3.0'",
            &python,
            RAW_MAIN.into(),
            "'3.0'",
            "fhr-2.1.json",
        ),
        (
            "python raw-main '2.1'",
            &python,
            RAW_MAIN.into(),
            "'2.1'",
            "fhr-2.1.json",
        ),
    ];
    let mut wrong: Vec<String> = Vec::new();
    for (case, engine, schema, version, expected_file) in cases {
        let by_pattern = expected_file == "fhr-3.0.json";
        let run = |taxon: &str, link: &str| {
            engine
                .verify_bytes(
                    Operation::Validate,
                    Container::Fasta,
                    &fasta(&schema, version, taxon, link),
                )
                .expect("report")
        };
        let accepted = run(NCBI, LINK);
        let file = accepted.selection.as_ref().map(|s| s.schema_file.as_str());
        if file != Some(expected_file) {
            wrong.push(format!(
                "{case}: selected {file:?}, expected {expected_file}"
            ));
            continue;
        }
        if !r14(&accepted).is_empty() {
            wrong.push(format!(
                "{case}: R14 on accepted links {:?}",
                r14(&accepted)
            ));
        }
        for (link, old_problem) in REJECTED {
            let report = run(NCBI, link);
            let got = r14(&report);
            let expected: Vec<String> = match (by_pattern, old_problem) {
                (true, _) | (false, None) => vec![],
                (false, Some(problem)) => vec![format!("relatedLink[0] {problem}; {R14}")],
            };
            if got != expected {
                wrong.push(format!(
                    "{case} {link:?}: R14 {got:?}, expected {expected:?}"
                ));
            }
            // Under FHR 3.0 the pattern's error stands alone at the link.
            if by_pattern && !error_at(&report, "/relatedLink/0") {
                wrong.push(format!("{case} {link:?}: no error at /relatedLink/0"));
            }
        }
        // `taxon.uri` carries a pattern in every FHR contract; only under 3.0
        // does that pattern state R14, so 2.x keeps the warning beside its
        // schema error.
        let report = run("javascript:void(0)", LINK);
        let expected: Vec<String> = if by_pattern {
            vec![]
        } else {
            vec![format!("taxon.uri uses the URI scheme 'javascript'; {R14}")]
        };
        if r14(&report) != expected {
            wrong.push(format!(
                "{case} taxon.uri: R14 {:?}, expected {expected:?}",
                r14(&report)
            ));
        }
        if !error_at(&report, "/taxon/uri") {
            wrong.push(format!("{case} taxon.uri: no error at /taxon/uri"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The C-V100 vectors: no vector whose selected contract is a v1.0.0 major
/// carries an `R14.link-scheme` warning; every R14 vector agrees with the
/// manifest (each rejecting one under a v1.0.0 major); and the FHR 2.0
/// vector `fasta-link-scheme-warning` keeps its warning.
#[test]
fn v100_link_vectors_have_no_r14_warning() {
    let pin = &C_V100;
    let Some(root) = corpus::locate(pin) else {
        return;
    };
    let manifest = corpus::manifest(&root, pin);
    let engine = Engine::new().expect("engine");
    let mut wrong: Vec<String> = Vec::new();
    let mut rejecting = 0;
    for vector in manifest["vectors"].as_array().unwrap() {
        let id = vector["id"].as_str().unwrap();
        let Some(container) = corpus::container_for(vector["format"].as_str().unwrap()) else {
            continue;
        };
        let bytes = std::fs::read(
            root.join("conformance")
                .join(vector["file"].as_str().unwrap()),
        )
        .unwrap();
        let report = engine
            .verify_bytes(Operation::Verify, container, &bytes)
            .expect("report");
        let file = report.selection.as_ref().map(|s| s.schema_file.clone());
        let v100 = matches!(
            file.as_deref(),
            Some("fhr-3.0.json" | "fhp-2.0.json" | "fhgff3-2.0.json")
        );
        let warned = !r14(&report).is_empty();
        if v100 && warned {
            wrong.push(format!("{id} ({file:?}): R14 warnings {:?}", r14(&report)));
        }
        let r14_vector = vector.get("rule").and_then(Json::as_str) == Some("R14")
            || vector["rules"]
                .as_array()
                .is_some_and(|rules| rules.iter().any(|r| r == "R14"));
        if r14_vector {
            if let Err(e) = corpus::check_vector(&engine, &root, vector) {
                wrong.push(format!("{id}: {e}"));
            }
            if vector["expected"] == "invalid" {
                rejecting += 1;
                if !v100 {
                    wrong.push(format!("{id}: selected {file:?}, not a v1.0.0 contract"));
                }
            }
        }
        if id == "fasta-link-scheme-warning" && (v100 || !warned) {
            wrong.push(format!("{id} ({file:?}): expected the 2.x R14 warning"));
        }
    }
    assert_eq!(rejecting, 21, "rejecting R14 vectors at the C-V100 pin");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
