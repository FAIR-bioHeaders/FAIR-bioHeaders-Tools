// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P3: the writers never emit a blank value under a v1.0.0
//! contract. Combine and convert validate what they write against the
//! selected schema, so a blank or empty value is refused with the schema's
//! error at its pointer, and the class edges (U+200B is text; U+FEFF,
//! U+00A0, U+0085 are space) are the schema's, not Rust's `trim`.

use fair_bioheaders_tools::{CombineError, Container, Engine, EngineBuilder, Operation, Severity};

const SEQ: &[u8] = b">s\nACGT\n";
const CHECKSUM: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

const V1_0_0: (&str, &str) = ("https://w3id.org/fair-bioheaders/fhr/v1.0.0", "3.0");
const V0_8_0: (&str, &str) = ("https://w3id.org/fair-bioheaders/fhr/v0.8.0", "2.1");
const RAW_MAIN: (&str, &str) = (
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json",
    "2.1",
);

/// An FHR 3.0 metadata document with `field: value` replacing that
/// field's line (YAML double-quoted, so escapes are explicit).
fn meta(field: &str, value: &str, checksum: bool) -> Vec<u8> {
    meta_for(V1_0_0, field, value, checksum)
}

/// [`meta`] citing `schema` and stating `version`.
fn meta_for((schema, version): (&str, &str), field: &str, value: &str, checksum: bool) -> Vec<u8> {
    let mut lines = vec![
        format!("schema: {schema}"),
        format!("schemaVersion: '{version}'"),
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
    message(result).map(|(code, pointer, _)| (code, pointer))
}

/// `(code, pointer, message)` of the single error, or `None` when written.
fn message(result: Result<(), CombineError>) -> Option<(String, Option<String>, String)> {
    match result {
        Ok(()) => None,
        Err(CombineError::Rejected(d)) => Some((
            d.code.to_string(),
            d.location.json_pointer.clone(),
            d.message.clone(),
        )),
        Err(other) => panic!("{other:?}"),
    }
}

fn combine(engine: &Engine, metadata: &[u8]) -> Result<Vec<u8>, CombineError> {
    engine
        .combine_bytes(metadata, Container::MetadataYaml, SEQ, Container::Fasta)
        .map(|c| c.output)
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

/// Review M1: a nameless author (FHR 3.0 authors are closed objects, so the
/// author carries only allowed keys) fails on the missing `name` alone.
#[test]
fn nameless_author_needs_its_name() {
    let engine = Engine::new().unwrap();
    let value = r#"[{nameType: Personal, uri: "https://orcid.org/0000-0002-1825-0097"}]"#;
    let want = Some((
        "SCHEMA.fhr".to_owned(),
        Some("/metadataAuthor/0".to_owned()),
        "'name' is a required property".to_owned(),
    ));
    assert_eq!(
        message(combine(&engine, &meta("metadataAuthor", value, false)).map(|_| ())),
        want
    );
    assert_eq!(
        message(
            engine
                .convert_bytes(
                    &meta("metadataAuthor", value, true),
                    Container::MetadataYaml,
                    Container::MetadataJson,
                )
                .map(|_| ())
        ),
        want
    );
}

/// Review L2: FHR 2.1 has none of these rules. Cited as v0.8.0, or as
/// raw-main (rule V8 under `family-1`), the same values are written, and
/// the written file verifies with no error under every profile that reads
/// it (`python` by raw-main, `test-narrow` as v0.6.0's FHR 2.1).
#[test]
fn fhr_2_1_keeps_blank_values() {
    let family_1 = Engine::new().unwrap();
    let python = EngineBuilder::new().profile("python").build().unwrap();
    let narrow = EngineBuilder::new().profile("test-narrow").build().unwrap();
    let cases = [
        ("genome", r#""   ""#),
        ("version", r#""\uFEFF""#),
        ("metadataAuthor", "[]"),
        ("metadataAuthor", "[{nameType: Personal}]"),
        ("genomeSynonym", r#"[" "]"#),
    ];
    let errors = |engine: &Engine, bytes: &[u8]| -> Vec<String> {
        engine
            .verify_bytes(Operation::Verify, Container::Fasta, bytes)
            .unwrap()
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| format!("{} {}", d.code, d.message))
            .collect()
    };
    for (field, value) in cases {
        for cited in [V0_8_0, RAW_MAIN] {
            let written = combine(&family_1, &meta_for(cited, field, value, false))
                .unwrap_or_else(|e| panic!("{}: {field}: {value}: {e:?}", cited.0));
            assert_eq!(
                errors(&family_1, &written),
                Vec::<String>::new(),
                "{field}: {value}"
            );
            let converted = family_1.convert_bytes(
                &meta_for(cited, field, value, true),
                Container::MetadataYaml,
                Container::MetadataJson,
            );
            assert!(
                converted.is_ok(),
                "{}: {field}: {value}: {converted:?}",
                cited.0
            );
        }
        let raw = combine(&python, &meta_for(RAW_MAIN, field, value, false)).unwrap();
        assert_eq!(
            errors(&python, &raw),
            Vec::<String>::new(),
            "python {field}"
        );
        assert_eq!(
            errors(&narrow, &raw),
            Vec::<String>::new(),
            "test-narrow {field}"
        );
    }
}

/// Review L4: the instance in a schema message is the record value's
/// Python repr, a `float` as Python prints it (`1e-05`), here inside FHR
/// 3.0's `assemblySoftware` list (reached through the `anyOf`).
#[test]
fn float_instances_print_as_python() {
    let engine = Engine::new().unwrap();
    let value = "[{name: x, version: 1.0e-5}]";
    assert_eq!(
        message(combine(&engine, &meta("assemblySoftware", value, false)).map(|_| ())),
        Some((
            "SCHEMA.fhr".to_owned(),
            Some("/assemblySoftware/0/version".to_owned()),
            "1e-05 is not of type 'string'".to_owned(),
        ))
    );
}
