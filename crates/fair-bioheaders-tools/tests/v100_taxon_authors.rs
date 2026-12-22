// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P4 (T025, T026): `taxon.uri` forms, ORCID/ROR by `nameType`
//! and the FHGFF3 `##species` cross-check under the default `family-1`
//! profile, over the pinned prepared v1.0.0 suite (C-V100).
//!
//! The forms and the identifier rules come from the bundled v1.0.0 JSON
//! Schemas; each rejecting vector yields its errors at the instance's JSON
//! Pointer in the engine's jsonschema message form, and for an author whose
//! `uri` contradicts its `nameType` the error is the `then` branch's
//! pattern, not an `allOf` wrapper. Accepted forms are valid with no error,
//! and an FHGFF3 2.0 file citing the OBO PURL next to an NCBI `##species`
//! carries no spurious directive warning; an ITIS `taxon.uri` next to an
//! NCBI `##species` carries the mixed-authority warning (T026b).
//!
//! The `##species` forms apply only when the selected contract is FHGFF3
//! 2.0; `species_forms_follow_the_selected_contract` pins which contract
//! each profile and citation selects and the warning that follows.

mod corpus;

use corpus::C_V100;
use fair_bioheaders_tools::{Container, Engine, EngineBuilder, Operation, Severity};
use serde_json::Value as Json;

/// `taxon.uri` in FHR 3.0, FHP 2.0 and FHGFF3 2.0.
const TAXON: &str = r"^(?:(?:https://identifiers\.org/taxonomy:|https?://purl\.obolibrary\.org/obo/NCBITaxon_|https://www\.ncbi\.nlm\.nih\.gov/Taxonomy/Browser/wwwtax\.cgi\?id=|https://www\.itis\.gov/servlet/SingleRpt/SingleRpt\?search_topic=TSN&search_value=)[1-9][0-9]*|https://www\.ncbi\.nlm\.nih\.gov/datasets/taxonomy/[1-9][0-9]*/)$";
/// The `then` pattern for a `Personal` author.
const ORCID: &str = r"^https://orcid\.org/[0-9]{4}-[0-9]{4}-[0-9]{4}-[0-9]{3}[0-9X]$";
/// The `then` pattern for an `Organizational` author.
const ROR: &str = r"^https://ror\.org/0[0-9a-hjkmnp-tv-z]{6}[0-9]{2}$";
/// Any author `uri`: an ORCID iD or a ROR identifier.
const AGENT: &str = r"^https://(?:orcid\.org/[0-9]{4}-[0-9]{4}-[0-9]{4}-[0-9]{3}[0-9X]|ror\.org/0[0-9a-hjkmnp-tv-z]{6}[0-9]{2})$";

/// Python's `repr` of a pattern string, as the engine's messages show it.
fn repr(pattern: &str) -> String {
    format!("'{}'", pattern.replace('\\', "\\\\"))
}

fn mismatch(value: &str, pattern: &str) -> String {
    format!("{value} does not match {}", repr(pattern))
}

/// The not-line-feed guard beside a v1.0.0 pattern
/// (FAIR-bioHeaders/FAIR-bioHeaders-Specification#331 at 896341a).
fn guard(value: &str) -> String {
    format!(r"{value} should not be valid under {{'pattern': '\n'}}")
}

type Found = Vec<(String, Option<String>, String)>;

#[test]
fn v100_taxon_and_author_identifiers_by_vector() {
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
    let by = |r: &fair_bioheaders_tools::Report, severity: Severity| -> Found {
        r.diagnostics
            .iter()
            .filter(|d| d.severity == severity)
            .map(|d| {
                (
                    d.code.to_string(),
                    d.location.json_pointer.clone(),
                    d.message.clone(),
                )
            })
            .collect()
    };
    // Collected, so one run shows every difference.
    let mut wrong: Vec<String> = Vec::new();

    // Accepted forms: valid, no error; FHGFF3 2.0 without a directive warning.
    for id in [
        "fasta-fhr3-taxon-obo-purl",
        "fasta-fhr3-taxon-obo-purl-https",
        "fasta-fhr3-taxon-ncbi-datasets",
        "fasta-fhr3-taxon-ncbi-browser",
        "fasta-fhr3-taxon-itis",
        "fasta-fhr3-taxon-uri-only",
        "gfa-fhr3-taxon-itis",
        "fhp-fasta-fhp2-taxon-itis",
        "fhp-fasta-fhp2-taxon-obo-purl-https",
        "fhgff3-fhgff3v2-taxon-obo-purl",
        "fhgff3-fhgff3v2-taxon-ncbi-datasets",
        "fasta-fhr3-author-identifiers",
        "fhp-fasta-fhp2-author-identifiers",
    ] {
        let r = report(id);
        let errors = by(&r, Severity::Error);
        if !errors.is_empty() {
            wrong.push(format!("{id}: errors {errors:?}"));
        }
        let directive: Found = by(&r, Severity::Warning)
            .into_iter()
            .filter(|(code, _, _)| code == "FHGFF3.directive-mismatch")
            .collect();
        if !directive.is_empty() {
            wrong.push(format!("{id}: ##species warnings {directive:?}"));
        }
    }
    // T026b (Tools#362): the ITIS vector cites TSN 180092 next to an NCBI
    // `##species` (taxid 9606): valid, with the mixed-authority warning.
    {
        let id = "fhgff3-fhgff3v2-taxon-itis";
        let r = report(id);
        let errors = by(&r, Severity::Error);
        if !errors.is_empty() {
            wrong.push(format!("{id}: errors {errors:?}"));
        }
        let directive: Vec<String> = by(&r, Severity::Warning)
            .into_iter()
            .filter(|(code, _, _)| code == "FHGFF3.directive-mismatch")
            .map(|(_, _, m)| m)
            .collect();
        let expected = not_comparable(ITIS, ITIS_A, "180092", NCBI, NCBI_A, "9606");
        if directive != expected {
            wrong.push(format!(
                "{id}: ##species warnings {directive:?}, expected {expected:?}"
            ));
        }
    }
    // Of the FHGFF3 vectors, only OBO and ITIS carry a `##species` line;
    // the Datasets form is compared in `family.rs`
    // (`species_cross_check_v100_forms`) and below.
    for id in [
        "fhgff3-fhgff3v2-taxon-obo-purl",
        "fhgff3-fhgff3v2-taxon-itis",
    ] {
        let bytes = std::fs::read(
            root.join("conformance")
                .join(vector(id)["file"].as_str().unwrap()),
        )
        .unwrap();
        if !bytes.windows(10).any(|w| w == b"##species ") {
            wrong.push(format!("{id}: no ##species line to compare"));
        }
    }

    let required = "'uri' is a required property".to_owned();
    let taxon = |value: &str| mismatch(value, TAXON);
    let cases: Vec<(&str, &str, &str, Vec<String>)> = vec![
        // taxon.uri: required, and only the six forms with a taxid >= 1.
        (
            "fasta-fhr3-taxon-without-uri",
            "SCHEMA.fhr",
            "/taxon",
            vec![required.clone()],
        ),
        (
            "fhp-fasta-fhp2-taxon-without-uri",
            "P1.schema",
            "/taxon",
            vec![required.clone()],
        ),
        (
            "fhgff3-fhgff3v2-taxon-without-uri",
            "G2.schema",
            "/taxon",
            vec![required.clone()],
        ),
        (
            "fasta-fhr3-taxon-uri-leading-zero",
            "SCHEMA.fhr",
            "/taxon/uri",
            vec![taxon("'https://identifiers.org/taxonomy:09606'")],
        ),
        (
            "fhp-fasta-fhp2-taxon-uri-leading-zero",
            "P1.schema",
            "/taxon/uri",
            vec![taxon("'https://identifiers.org/taxonomy:09606'")],
        ),
        (
            "fhgff3-fhgff3v2-taxon-uri-leading-zero",
            "G2.schema",
            "/taxon/uri",
            vec![taxon("'https://identifiers.org/taxonomy:09606'")],
        ),
        (
            "fasta-fhr3-taxon-uri-other-form",
            "SCHEMA.fhr",
            "/taxon/uri",
            vec![taxon("'https://www.ncbi.nlm.nih.gov/taxonomy/9606'")],
        ),
        (
            "fhp-fasta-fhp2-taxon-uri-other-form",
            "P1.schema",
            "/taxon/uri",
            vec![taxon("'https://www.uniprot.org/taxonomy/9606'")],
        ),
        (
            "fhgff3-fhgff3v2-taxon-uri-other-form",
            "G2.schema",
            "/taxon/uri",
            vec![taxon("'https://www.uniprot.org/taxonomy/9606'")],
        ),
        (
            "fasta-fhr3-taxon-uri-zero",
            "SCHEMA.fhr",
            "/taxon/uri",
            vec![taxon("'https://identifiers.org/taxonomy:0'")],
        ),
        (
            "fasta-fhr3-taxon-uri-upper-case-scheme",
            "SCHEMA.fhr",
            "/taxon/uri",
            vec![taxon("'HTTPS://identifiers.org/taxonomy:9606'")],
        ),
        (
            "fasta-fhr3-taxon-uri-itis-leading-zero",
            "SCHEMA.fhr",
            "/taxon/uri",
            vec![taxon(
                "'https://www.itis.gov/servlet/SingleRpt/SingleRpt?search_topic=TSN&search_value=0180092'",
            )],
        ),
        (
            "fasta-fhr3-taxon-uri-datasets-without-slash",
            "SCHEMA.fhr",
            "/taxon/uri",
            vec![taxon(
                "'https://www.ncbi.nlm.nih.gov/datasets/taxonomy/9606'",
            )],
        ),
        (
            "fasta-fhr3-taxon-uri-trailing-newline",
            "SCHEMA.fhr",
            "/taxon/uri",
            // `format: uri` rejects the line feed too, and is reported
            // first; then the not-line-feed guard beside the pattern
            // (FAIR-bioHeaders/FAIR-bioHeaders-Specification#331).
            vec![
                r"'https://identifiers.org/taxonomy:9606\n' is not a 'uri'".to_owned(),
                guard(r"'https://identifiers.org/taxonomy:9606\n'"),
                taxon(r"'https://identifiers.org/taxonomy:9606\n'"),
            ],
        ),
        // Author identifiers: the `then` pattern names the one that applies.
        (
            "fasta-fhr3-orcid-organizational",
            "SCHEMA.fhr",
            "/metadataAuthor/0/uri",
            vec![mismatch("'https://orcid.org/0000-0002-1825-0097'", ROR)],
        ),
        (
            "fhp-fasta-fhp2-orcid-organizational",
            "P1.schema",
            "/metadataAuthor/0/uri",
            vec![mismatch("'https://orcid.org/0000-0002-1825-0097'", ROR)],
        ),
        (
            "fhgff3-fhgff3v2-orcid-organizational",
            "G2.schema",
            "/metadataAuthor/0/uri",
            vec![mismatch("'https://orcid.org/0000-0002-1825-0097'", ROR)],
        ),
        (
            "fasta-fhr3-ror-personal",
            "SCHEMA.fhr",
            "/metadataAuthor/0/uri",
            vec![mismatch("'https://ror.org/000000098'", ORCID)],
        ),
        (
            "fhp-fasta-fhp2-ror-personal",
            "P1.schema",
            "/metadataAuthor/0/uri",
            vec![mismatch("'https://ror.org/000000098'", ORCID)],
        ),
        (
            "fhgff3-fhgff3v2-ror-personal",
            "G2.schema",
            "/metadataAuthor/0/uri",
            vec![mismatch("'https://ror.org/000000098'", ORCID)],
        ),
        // Without `nameType` only the ORCID-or-ROR pattern applies.
        (
            "fasta-fhr3-author-uri-other",
            "SCHEMA.fhr",
            "/metadataAuthor/0/uri",
            vec![mismatch("'https://example.org/people/synthetic'", AGENT)],
        ),
        // A `Personal` author's uri with a line feed fails `format: uri`
        // and both patterns, each after its not-line-feed guard.
        (
            "fasta-fhr3-author-uri-trailing-newline",
            "SCHEMA.fhr",
            "/metadataAuthor/0/uri",
            vec![
                r"'https://orcid.org/0000-0002-1825-0097\n' is not a 'uri'".to_owned(),
                guard(r"'https://orcid.org/0000-0002-1825-0097\n'"),
                mismatch(r"'https://orcid.org/0000-0002-1825-0097\n'", AGENT),
                guard(r"'https://orcid.org/0000-0002-1825-0097\n'"),
                mismatch(r"'https://orcid.org/0000-0002-1825-0097\n'", ORCID),
            ],
        ),
    ];
    for (id, code, pointer, messages) in cases {
        let r = report(id);
        let expected: Found = messages
            .into_iter()
            .map(|m| (code.to_owned(), Some(pointer.to_owned()), m))
            .collect();
        let got = by(&r, Severity::Error);
        if got != expected {
            wrong.push(format!(
                "{id}:\n  got      {got:?}\n  expected {expected:?}"
            ));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const OBO: &str = "http://purl.obolibrary.org/obo/NCBITaxon_9606";
const ITIS: &str =
    "https://www.itis.gov/servlet/SingleRpt/SingleRpt?search_topic=TSN&search_value=180092";
const NCBI: &str = "https://identifiers.org/taxonomy:9606";
const RAW_MAIN: &str = "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhgff3.json";

/// A small FHGFF3 file: `version` is the `schemaVersion` line's YAML value
/// (`None` leaves it out).
fn gff3(schema: &str, version: Option<&str>, uri: &str, species: &str) -> Vec<u8> {
    let version = version
        .map(|v| format!("#~schemaVersion: {v}\n"))
        .unwrap_or_default();
    format!(
        "##gff-version 3\n\
         #~schema: {schema}\n\
         {version}\
         #~annotation: Synthetic annotation\n\
         #~taxon:\n\
         #~  name: Homo sapiens\n\
         #~  uri: '{uri}'\n\
         #~version: '1.0.0'\n\
         #~metadataAuthor:\n\
         #~- name: Synthetic author\n\
         #~dateCreated: '2026-12-21'\n\
         ##species {species}\n\
         ctg1\tsynthetic\tgene\t1\t20\t.\t+\t.\tID=gene1\n"
    )
    .into_bytes()
}

fn not_compared(species: &str) -> Vec<String> {
    vec![format!(
        "taxon not compared with ##species {species} (no NCBI Taxonomy ID found in one of them)"
    )]
}

/// The "not compared" warning under FHGFF3 2.0, where ITIS is read too.
fn not_compared_v1(species: &str) -> Vec<String> {
    vec![format!(
        "taxon not compared with ##species {species} (no NCBI Taxonomy ID or ITIS TSN found in one of them)"
    )]
}

/// (identifier name, authority name) in the mixed-authority warning.
type Named = (&'static str, &'static str);
const ITIS_A: Named = ("ITIS TSN", "ITIS");
const NCBI_A: Named = ("NCBI Taxonomy ID", "NCBI Taxonomy");

/// The mixed-authority warning.
fn not_comparable(
    uri: &str,
    (header_id, header_authority): Named,
    header: &str,
    species: &str,
    (native_id, native_authority): Named,
    native: &str,
) -> Vec<String> {
    vec![format!(
        "taxon {uri} ({header_id} {header}) and ##species {species} ({native_id} {native}) are not \
         directly comparable: {header_authority} and {native_authority} are separate authorities \
         and no mapping between them is inferred"
    )]
}

fn itis(tsn: &str) -> String {
    format!("https://www.itis.gov/servlet/SingleRpt/SingleRpt?search_topic=TSN&search_value={tsn}")
}

/// (case, engine, schema, schemaVersion, the selected contract file).
type Case<'a> = (
    &'a str,
    &'a Engine,
    String,
    Option<&'a str>,
    Option<&'a str>,
);

/// specs/020 P4 review (M1, M2, L1, L2): the OBO read and the ITIS skip
/// follow the SELECTED contract, not the stated `schemaVersion`. Only
/// `fhgff3-2.0.json` turns them on; every other selection (earlier
/// releases, V8, a pinned v0.8.0, another profile, Unsupported,
/// OutsideProfile) keeps main's comparison, which matches the Python
/// toolkit's `cross_check`. The header report agrees with verify.
#[test]
fn species_forms_follow_the_selected_contract() {
    let w3id = |release: &str| format!("https://w3id.org/fair-bioheaders/fhgff3/{release}");
    let family = Engine::new().expect("engine");
    let python = EngineBuilder::new().profile("python").build().unwrap();
    let narrow = EngineBuilder::new().profile("test-narrow").build().unwrap();
    let cases: Vec<Case> = vec![
        (
            "family-1 v1.0.0 '2.0'",
            &family,
            w3id("v1.0.0"),
            Some("'2.0'"),
            Some("fhgff3-2.0.json"),
        ),
        (
            "family-1 raw-main '2.0'",
            &family,
            RAW_MAIN.into(),
            Some("'2.0'"),
            Some("fhgff3-2.0.json"),
        ),
        (
            "family-1 raw-main unquoted 2.0",
            &family,
            RAW_MAIN.into(),
            Some("2.0"),
            Some("fhgff3-2.0.json"),
        ),
        (
            "family-1 raw-main no version",
            &family,
            RAW_MAIN.into(),
            None,
            Some("fhgff3-2.0.json"),
        ),
        (
            "family-1 raw-main '1.9'",
            &family,
            RAW_MAIN.into(),
            Some("'1.9'"),
            Some("fhgff3-2.0.json"),
        ),
        (
            "family-1 raw-main '1.2' (V8)",
            &family,
            RAW_MAIN.into(),
            Some("'1.2'"),
            Some("fhgff3-1.2.json"),
        ),
        (
            "family-1 v0.8.0 '2.0'",
            &family,
            w3id("v0.8.0"),
            Some("'2.0'"),
            Some("fhgff3-1.2.json"),
        ),
        (
            "family-1 v1.0.0 '1.2'",
            &family,
            w3id("v1.0.0"),
            Some("'1.2'"),
            Some("fhgff3-2.0.json"),
        ),
        (
            "family-1 v99.0.0 (Unsupported)",
            &family,
            w3id("v99.0.0"),
            Some("'2.0'"),
            None,
        ),
        (
            "python v1.0.0 (OutsideProfile)",
            &python,
            w3id("v1.0.0"),
            Some("'2.0'"),
            None,
        ),
        (
            "python raw-main '2.0'",
            &python,
            RAW_MAIN.into(),
            Some("'2.0'"),
            Some("fhgff3-1.2.json"),
        ),
        (
            "python v0.8.0 '2.0'",
            &python,
            w3id("v0.8.0"),
            Some("'2.0'"),
            Some("fhgff3-1.2.json"),
        ),
        (
            "test-narrow raw-main '2.0'",
            &narrow,
            RAW_MAIN.into(),
            Some("'2.0'"),
            Some("fhgff3-1.2.json"),
        ),
        (
            "test-narrow v1.0.0 (OutsideProfile)",
            &narrow,
            w3id("v1.0.0"),
            Some("'2.0'"),
            None,
        ),
    ];
    let mut wrong: Vec<String> = Vec::new();
    for (case, engine, schema, version, expected_file) in cases {
        let v1 = expected_file == Some("fhgff3-2.0.json");
        // (taxon.uri, ##species, the expected directive warnings).
        for (uri, species, expected) in [
            (OBO, NCBI, if v1 { vec![] } else { not_compared(NCBI) }),
            (
                ITIS,
                NCBI,
                if v1 {
                    not_comparable(ITIS, ITIS_A, "180092", NCBI, NCBI_A, "9606")
                } else {
                    not_compared(NCBI)
                },
            ),
            (ITIS, ITIS, if v1 { vec![] } else { not_compared(ITIS) }),
            (NCBI, OBO, if v1 { vec![] } else { not_compared(OBO) }),
            (NCBI, NCBI, vec![]),
        ] {
            let bytes = gff3(&schema, version, uri, species);
            let report = engine
                .verify_bytes(Operation::Validate, Container::Gff3, &bytes)
                .expect("report");
            let file = report.selection.as_ref().map(|s| s.schema_file.as_str());
            if file != expected_file {
                wrong.push(format!(
                    "{case}: selected {file:?}, expected {expected_file:?}"
                ));
            }
            let got: Vec<String> = report
                .diagnostics
                .iter()
                .filter(|d| d.code == "FHGFF3.directive-mismatch")
                .map(|d| d.message.clone())
                .collect();
            if got != expected {
                wrong.push(format!(
                    "{case} {uri} / {species}: verify {got:?}, expected {expected:?}"
                ));
            }
            match engine.gff3_header_report("synthetic.gff3", &bytes, None) {
                Ok(r) if r.warnings == expected => {}
                Ok(r) => wrong.push(format!(
                    "{case} {uri} / {species}: header report {:?}, expected {expected:?}",
                    r.warnings
                )),
                Err(e) => wrong.push(format!("{case}: header report error {e:?}")),
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// specs/020 T026b (Tools#362): under the selected FHGFF3 2.0 contract,
/// verify and the header report compare ITIS TSNs, report ITIS next to NCBI
/// as not directly comparable (also when the numbers coincide) and never
/// map one onto the other; under FHGFF3 1.2 (V8) the wording is the
/// toolkit's `cross_check` unchanged. All are warnings.
#[test]
fn itis_species_comparison_in_verify_and_header_report() {
    let engine = Engine::new().expect("engine");
    let v100 = "https://w3id.org/fair-bioheaders/fhgff3/v1.0.0";
    let other = itis("180091");
    let itis_9606 = itis("9606");
    let prefixed = format!("{}&id=9606", itis("1"));
    let mismatch = |uri: &str, a: &str, species: &str, b: &str| {
        vec![format!(
            "taxon {uri} (ITIS TSN {a}) differs from ##species {species} (ITIS TSN {b})"
        )]
    };
    // (schema, schemaVersion, taxon.uri, ##species, expected warnings).
    let cases: Vec<(&str, &str, &str, &str, Vec<String>)> = vec![
        // Matching.
        (v100, "'2.0'", ITIS, ITIS, vec![]),
        // Mismatching, each way.
        (
            v100,
            "'2.0'",
            ITIS,
            &other,
            mismatch(ITIS, "180092", &other, "180091"),
        ),
        (
            v100,
            "'2.0'",
            &other,
            ITIS,
            mismatch(&other, "180091", ITIS, "180092"),
        ),
        // Mixed authority: ITIS vs a plain NCBI id and the OBO PURL, each way.
        (
            v100,
            "'2.0'",
            ITIS,
            NCBI,
            not_comparable(ITIS, ITIS_A, "180092", NCBI, NCBI_A, "9606"),
        ),
        (
            v100,
            "'2.0'",
            ITIS,
            OBO,
            not_comparable(ITIS, ITIS_A, "180092", OBO, NCBI_A, "9606"),
        ),
        (
            v100,
            "'2.0'",
            NCBI,
            ITIS,
            not_comparable(NCBI, NCBI_A, "9606", ITIS, ITIS_A, "180092"),
        ),
        (
            v100,
            "'2.0'",
            OBO,
            ITIS,
            not_comparable(OBO, NCBI_A, "9606", ITIS, ITIS_A, "180092"),
        ),
        // Mixed authority with coinciding numbers, each way.
        (
            v100,
            "'2.0'",
            &itis_9606,
            NCBI,
            not_comparable(&itis_9606, ITIS_A, "9606", NCBI, NCBI_A, "9606"),
        ),
        (
            v100,
            "'2.0'",
            NCBI,
            &itis_9606,
            not_comparable(NCBI, NCBI_A, "9606", &itis_9606, ITIS_A, "9606"),
        ),
        // No recognised identifier on one side.
        (
            v100,
            "'2.0'",
            ITIS,
            "Homo sapiens",
            not_compared_v1("Homo sapiens"),
        ),
        // An ITIS-prefixed value with a trailing `&id=` is not read as NCBI.
        (v100, "'2.0'", NCBI, &prefixed, not_compared_v1(&prefixed)),
        // The NCBI comparison is unchanged.
        (
            v100,
            "'2.0'",
            NCBI,
            "https://identifiers.org/taxonomy:10090",
            vec![format!(
                "taxon {NCBI} (taxonomy ID 9606) differs from ##species \
                 https://identifiers.org/taxonomy:10090 (taxonomy ID 10090)"
            )],
        ),
        // FHGFF3 1.2 (V8): ITIS is not read; the wording is unchanged.
        (RAW_MAIN, "'1.2'", ITIS, ITIS, not_compared(ITIS)),
        (RAW_MAIN, "'1.2'", &itis_9606, NCBI, not_compared(NCBI)),
    ];
    let mut wrong: Vec<String> = Vec::new();
    for (schema, version, uri, species, expected) in cases {
        let bytes = gff3(schema, Some(version), uri, species);
        let report = engine
            .verify_bytes(Operation::Verify, Container::Gff3, &bytes)
            .expect("report");
        let directive: Vec<_> = report
            .diagnostics
            .iter()
            .filter(|d| d.code == "FHGFF3.directive-mismatch")
            .collect();
        if directive.iter().any(|d| d.severity != Severity::Warning) {
            wrong.push(format!("{uri} / {species}: not a warning {directive:?}"));
        }
        let got: Vec<String> = directive.iter().map(|d| d.message.clone()).collect();
        if got != expected {
            wrong.push(format!(
                "{schema} {version} {uri} / {species}: verify {got:?}, expected {expected:?}"
            ));
        }
        match engine.gff3_header_report("synthetic.gff3", &bytes, None) {
            Ok(r) if r.warnings == expected => {}
            Ok(r) => wrong.push(format!(
                "{schema} {version} {uri} / {species}: header report {:?}, expected {expected:?}",
                r.warnings
            )),
            Err(e) => wrong.push(format!("{uri} / {species}: header report error {e:?}")),
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
