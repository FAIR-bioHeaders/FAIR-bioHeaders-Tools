// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P3: the writers never emit a blank value under a v1.0.0
//! contract. Combine and convert validate what they write against the
//! selected schema, so a blank or empty value is refused with the schema's
//! error at its pointer, and the class edges (U+200B is text; U+FEFF,
//! U+00A0, U+0085 are space) are the schema's, not Rust's `trim`.

use fair_bioheaders_tools::{CombineError, Container, Engine};

const SEQ: &[u8] = b">s\nACGT\n";
const CHECKSUM: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

/// An FHR 3.0 metadata document with `field: value` replacing that
/// field's line (YAML double-quoted, so escapes are explicit).
fn meta(field: &str, value: &str, checksum: bool) -> Vec<u8> {
    let mut lines = vec![
        "schema: https://w3id.org/fair-bioheaders/fhr/v1.0.0".to_owned(),
        "schemaVersion: '3.0'".to_owned(),
        "genome: G".to_owned(),
        "taxon:\n  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606".to_owned(),
        "version: '1'".to_owned(),
        "metadataAuthor:\n- name: A".to_owned(),
        "assemblyAuthor:\n- name: B".to_owned(),
        "dateCreated: '2026-12-20'".to_owned(),
        "masking: soft-masked".to_owned(),
    ];
    let line = format!("{field}: {value}");
    match lines
        .iter()
        .position(|l| l.starts_with(&format!("{field}:")))
    {
        Some(i) => lines[i] = line,
        None => lines.push(line),
    }
    if checksum {
        lines.push(format!("checksum: '{CHECKSUM}'"));
    }
    let mut text = lines.join("\n");
    text.push('\n');
    text.into_bytes()
}

/// `(code, pointer)` of the single error, or `None` when written.
fn outcome(result: Result<(), CombineError>) -> Option<(String, Option<String>)> {
    match result {
        Ok(()) => None,
        Err(CombineError::Rejected(d)) => Some((d.code.to_string(), d.location.json_pointer)),
        Err(other) => panic!("{other:?}"),
    }
}

#[test]
fn combine_and_convert_refuse_blank_values() {
    let engine = Engine::new().unwrap();
    let cases: &[(&str, &str, Option<&str>)] = &[
        // Text: written.
        ("genome", r#""\u200B""#, None),
        ("genome", r#"" a ""#, None),
        ("identifier", r#"["doi:10.1/x"]"#, None),
        // Blank under the class: refused at the field.
        ("genome", r#""   ""#, Some("/genome")),
        ("version", r#""\uFEFF""#, Some("/version")),
        ("version", r#""\u00A0""#, Some("/version")),
        ("version", r#""\u0085""#, Some("/version")),
        ("version", r#""\u001F""#, Some("/version")),
        ("metadataAuthor", "[]", Some("/metadataAuthor")),
        (
            "metadataAuthor",
            r#"[{name: " "}]"#,
            Some("/metadataAuthor/0/name"),
        ),
        (
            "metadataAuthor",
            r#"[{identifier: "https://orcid.org/0000-0002-1825-0097"}]"#,
            Some("/metadataAuthor/0"),
        ),
        ("genomeSynonym", r#"["\t"]"#, Some("/genomeSynonym/0")),
        ("identifier", r#"["doi: "]"#, Some("/identifier/0")),
        ("assemblySoftware", r#"" ""#, Some("/assemblySoftware")),
    ];
    for &(field, value, pointer) in cases {
        let want = pointer.map(|p| ("SCHEMA.fhr".to_owned(), Some(p.to_owned())));
        let combined = outcome(
            engine
                .combine_bytes(
                    &meta(field, value, false),
                    Container::MetadataYaml,
                    SEQ,
                    Container::Fasta,
                )
                .map(|_| ()),
        );
        assert_eq!(combined, want, "combine {field}: {value}");
        let converted = outcome(
            engine
                .convert_bytes(
                    &meta(field, value, true),
                    Container::MetadataYaml,
                    Container::MetadataJson,
                )
                .map(|_| ()),
        );
        assert_eq!(converted, want, "convert {field}: {value}");
    }
}
