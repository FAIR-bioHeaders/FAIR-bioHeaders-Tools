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
//! and an FHGFF3 2.0 file citing the OBO PURL, NCBI Datasets or ITIS form
//! carries no spurious `##species` warning.

mod corpus;

use corpus::C_V100;
use fair_bioheaders_tools::{Engine, Severity};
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
        "fhgff3-fhgff3v2-taxon-itis",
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
            // `format: uri` rejects the line feed too, and is reported first.
            vec![
                r"'https://identifiers.org/taxonomy:9606\n' is not a 'uri'".to_owned(),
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
        // and both patterns.
        (
            "fasta-fhr3-author-uri-trailing-newline",
            "SCHEMA.fhr",
            "/metadataAuthor/0/uri",
            vec![
                r"'https://orcid.org/0000-0002-1825-0097\n' is not a 'uri'".to_owned(),
                mismatch(r"'https://orcid.org/0000-0002-1825-0097\n'", AGENT),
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
