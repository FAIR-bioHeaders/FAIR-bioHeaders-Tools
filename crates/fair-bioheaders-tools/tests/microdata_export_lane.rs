// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tools #244 export slice: bounded metadata export from the approved
//! article table, composed from the reviewed reader (#250/#255), the W2
//! serializers (#246/#247) and the combine checksum layer (#253). The point
//! of this lane is that the export adds NO new emitter: every byte it
//! returns is the reviewed YAML/JSON serializer's or the reviewed combine
//! layer's, and the metadata-only document is kept provably distinct from a
//! checksum-bound embedded file.

use fair_bioheaders_tools::microdata::{
    Contract, Family, Limits, read_article_record, write_scope,
};
use fair_bioheaders_tools::serialize;
use fair_bioheaders_tools::{Container, Engine, ExportError, ExportFormat, Value};
use std::collections::HashMap;
use std::sync::OnceLock;

const ITEM: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json";

fn root() -> &'static serde_json::Value {
    static S: OnceLock<serde_json::Value> = OnceLock::new();
    S.get_or_init(|| {
        serde_json::from_slice(
            fair_bioheaders_tools_bundles::schema("fhr-2.1.json").expect("current schema"),
        )
        .expect("schema JSON")
    })
}

fn contract() -> Contract<'static> {
    Contract {
        current: root(),
        releases: HashMap::from([("v0.6.0", root())]),
    }
}

fn example_table() -> String {
    std::fs::read_to_string(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/example.microdata.fhr.html"
    ))
    .expect("committed example table")
}

/// A complete, schema-valid FHR record (checksum present, as an embedded
/// source carries).
fn full_record() -> Value {
    Value::Object(vec![
        (
            "schema".into(),
            Value::String("https://w3id.org/fair-bioheaders/fhr/v0.6.0".into()),
        ),
        ("schemaVersion".into(), Value::String("2.1".into())),
        (
            "taxon".into(),
            Value::Object(vec![
                ("name".into(), Value::String("Homo sapiens".into())),
                (
                    "uri".into(),
                    Value::String("https://identifiers.org/taxonomy:9606".into()),
                ),
            ]),
        ),
        (
            "genome".into(),
            Value::String("Synthetic human reference example".into()),
        ),
        ("version".into(), Value::String("0.0.1".into())),
        (
            "metadataAuthor".into(),
            Value::Array(vec![Value::Object(vec![(
                "name".into(),
                Value::String("Ada Lovelace".into()),
            )])]),
        ),
        (
            "assemblyAuthor".into(),
            Value::Array(vec![Value::Object(vec![(
                "name".into(),
                Value::String("Alan Turing".into()),
            )])]),
        ),
        ("dateCreated".into(), Value::String("2022-03-21".into())),
        ("masking".into(), Value::String("soft-masked".into())),
        (
            "checksum".into(),
            Value::String("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=".into()),
        ),
    ])
}

fn table_of(record: &Value) -> String {
    let scope = write_scope(record, ITEM).expect("write_scope");
    format!("<!doctype html><html><body>{scope}</body></html>")
}

// ------------------------------------------------------------- round trips

#[test]
fn metadata_table_metadata_round_trips_in_both_forms() {
    let engine = Engine::new().unwrap();
    let record = full_record();
    let table = table_of(&record);
    for format in [ExportFormat::MetadataYaml, ExportFormat::MetadataJson] {
        let out = engine
            .microdata_export(&table, Family::Fhr, &contract(), format, &Limits::default())
            .expect("export");
        // Metadata-only: no losses for a value the reader already preserves.
        assert!(
            out.losses.is_empty(),
            "unexpected losses {format:?}: {:?}",
            out.losses
        );
        // Re-reading the exported document gives back the same record
        // (the exact-lexeme round trip through the shared serializers).
        let container = match format {
            ExportFormat::MetadataYaml => Container::MetadataYaml,
            ExportFormat::MetadataJson => Container::MetadataJson,
        };
        let back = engine
            .read_metadata(container, &out.document)
            .expect("re-read");
        assert_eq!(back, record, "semantic round trip {format:?}");
    }
}

#[test]
fn the_committed_example_table_matches_the_shared_serializers_byte_for_byte() {
    // No new emitter: the exported bytes are exactly what serialize::{yaml,
    // json} produce for the record the reviewed reader extracts.
    let engine = Engine::new().unwrap();
    let table = example_table();
    let record =
        read_article_record(&table, Family::Fhr, &contract(), &Limits::default()).expect("read");
    let yaml = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect("yaml export");
    assert_eq!(
        yaml.document,
        serialize::yaml(&record.value).expect("yaml").into_bytes()
    );
    let json = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataJson,
            &Limits::default(),
        )
        .expect("json export");
    assert_eq!(
        json.document,
        serialize::json(&record.value).expect("json").into_bytes()
    );
}

#[test]
fn export_preserves_ordering_types_and_identifiers() {
    let engine = Engine::new().unwrap();
    let out = engine
        .microdata_export(
            &example_table(),
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataJson,
            &Limits::default(),
        )
        .expect("export");
    // Order preserved exactly (Object is a Vec of pairs).
    let Value::Object(items) = &out.record.value else {
        panic!("object")
    };
    let keys: Vec<&str> = items.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys[0], "schema");
    assert_eq!(keys[1], "schemaVersion");
    assert!(keys.contains(&"vitalStats"));
    // An integer stays an integer (not coerced to float); a nested array of
    // objects survives.
    let vs = items.iter().find(|(k, _)| k == "vitalStats").unwrap();
    let Value::Object(stats) = &vs.1 else {
        panic!("vitalStats object")
    };
    let n50 = &stats.iter().find(|(k, _)| k == "N50").unwrap().1;
    match n50 {
        Value::Number(n) => assert!(n.is_integral(), "N50 stays integral"),
        other => panic!("N50 must be a number, got {other:?}"),
    }
    // Contract selection preserved (the record's own schema property binds
    // it, nothing fetched).
    assert_eq!(out.record.contract, "v0.6.0");
    assert_eq!(out.provenance.contract, "v0.6.0");
    // VitalStats integer identity: 16, not 16.0.
    let text = String::from_utf8(out.document).unwrap();
    assert!(text.contains("\"N50\": 16"), "{text}");
    assert!(
        !text.contains("\"N50\": 16.0"),
        "integer must not become float"
    );
}

#[test]
fn escaping_survives_the_export() {
    let engine = Engine::new().unwrap();
    let mut record = full_record();
    if let Value::Object(items) = &mut record {
        items.retain(|(k, _)| k != "genome");
        items.push((
            "genome".into(),
            Value::String("a > b @ c & d \"quoted\"".into()),
        ));
    }
    let table = table_of(&record);
    let out = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataJson,
            &Limits::default(),
        )
        .expect("export");
    // The document decodes the entities and R11 escapes back to the raw
    // characters (visible cell text was never the source).
    let text = String::from_utf8(out.document).unwrap();
    assert!(text.contains("a > b @ c & d \\\"quoted\\\""), "{text}");
    let back = engine
        .read_metadata(Container::MetadataJson, String::into_bytes(text).as_slice())
        .unwrap();
    assert_eq!(
        back.get("genome"),
        Some(&Value::String("a > b @ c & d \"quoted\"".into()))
    );
}

// ------------------------------------------------- metadata-only vs embedded

#[test]
fn metadata_only_export_never_invents_a_checksum() {
    let engine = Engine::new().unwrap();
    // A supplied checksum passes through unchanged; separate regressions
    // below cover checksum-free metadata without any placeholder.
    let out = engine
        .microdata_export(
            &example_table(),
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect("export");
    let Value::Object(items) = &out.record.value else {
        panic!("object")
    };
    let carried = items.iter().find(|(k, _)| k == "checksum").unwrap();
    assert!(
        matches!(&carried.1, Value::String(s) if s == "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="),
        "the checksum is the table's own value, verbatim"
    );
    // And the metadata document is NOT a file-bound header: verifying it as
    // FASTA/GFA must fail (there is no framed header over sequence bytes).
    let verify = engine.verify_bytes(
        fair_bioheaders_tools::Operation::Verify,
        Container::MetadataYaml,
        &out.document,
    );
    let report = verify.expect("metadata doc parses as metadata");
    // The checksum layer is explicitly not-run for a metadata container.
    assert!(
        report.checksum.is_none(),
        "a metadata document is never a checksum verification"
    );
}

#[test]
fn embedded_export_stamps_a_real_checksum_over_the_supplied_bytes() {
    let engine = Engine::new().unwrap();
    let table = table_of(&full_record());
    let sequence = b">scaffold_1 synthetic\nACGTACGTACGTacgt\n";
    let embedded = engine
        .microdata_embed(
            &table,
            Family::Fhr,
            &contract(),
            sequence,
            Container::Fasta,
            &Limits::default(),
        )
        .expect("embed");
    // Real SHA-512/256 over the covered bytes (the exact-byte coverage of
    // FORMAT.md, not a raw-sequence hash the caller could precompute): the
    // authoritative evidence is the whole-file Verify below. Combine
    // REPLACES the table's carried placeholder rather than echoing it.
    assert_ne!(
        embedded.combined.checksum, "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        "the table placeholder must not survive into a file-bound header"
    );
    // The stamped digest is a function of the supplied bytes: the same
    // table over a DIFFERENT sequence must carry a different checksum
    // (and the whole-file verify below is the authoritative pass check).
    let other = engine
        .microdata_embed(
            &table,
            Family::Fhr,
            &contract(),
            b">scaffold_1 x\nGGGGAAAA\n",
            Container::Fasta,
            &Limits::default(),
        )
        .expect("embed alt");
    assert_ne!(other.combined.checksum, embedded.combined.checksum);
    // The embedded artifact verifies as a real FH* file.
    let report = engine
        .verify_bytes(
            fair_bioheaders_tools::Operation::Verify,
            Container::Fasta,
            &embedded.combined.output,
        )
        .expect("verify");
    assert_eq!(
        report.outcome,
        fair_bioheaders_tools::Outcome::Valid,
        "round-tripped file verifies: {:?}",
        report.diagnostics
    );
    // Negative control on the binding itself: one tampered payload byte
    // must fail the checksum layer — the digest is genuinely carried by
    // the bytes, and a claim of verification without them is impossible.
    let mut tampered = embedded.combined.output.clone();
    let last = tampered.len() - 2;
    tampered[last] = if tampered[last] == b'A' { b'C' } else { b'A' };
    let report = engine
        .verify_bytes(
            fair_bioheaders_tools::Operation::Verify,
            Container::Fasta,
            &tampered,
        )
        .expect("parse");
    assert_eq!(
        report.outcome,
        fair_bioheaders_tools::Outcome::Invalid,
        "tamper must fail"
    );
    assert!(
        report.checksum.and_then(|c| c.matches) == Some(false),
        "the failure must be the checksum layer: {:?}",
        report.diagnostics
    );
    assert_eq!(embedded.sequence_sha256, {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(sequence))
    });
}

#[test]
fn embedded_export_requires_the_sequence_bytes() {
    let engine = Engine::new().unwrap();
    let table = table_of(&full_record());
    // A metadata container cannot be embedded (nothing to bind a checksum
    // to); the export refuses rather than emitting an unverified file.
    let error = engine
        .microdata_embed(
            &table,
            Family::Fhr,
            &contract(),
            b"ignored",
            Container::MetadataJson,
            &Limits::default(),
        )
        .expect_err("metadata container is not a sequence");
    assert!(
        matches!(error, ExportError::Metadata(_)),
        "wrong layer: {error}"
    );
}

// --------------------------------------------------------------- negatives

#[test]
fn incomplete_required_metadata_fails_before_any_document() {
    let engine = Engine::new().unwrap();
    let mut record = full_record();
    if let Value::Object(items) = &mut record {
        items.retain(|(k, _)| k != "masking"); // drop a required field
    }
    let table = table_of(&record);
    let error = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect_err("incomplete metadata");
    assert!(
        matches!(error, ExportError::Metadata(_)),
        "contract layer: {error}"
    );
}

#[test]
fn ambiguous_and_absent_scope_fail_closed() {
    let engine = Engine::new().unwrap();
    // Absent scope.
    let error = engine
        .microdata_export(
            "<p>nothing here</p>",
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect_err("no scope");
    assert!(matches!(error, ExportError::Table(_)), "{error}");
    // Ambiguous: two article scopes in one document.
    let doubled = format!(
        "<!doctype html><html><body><div itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{ITEM}</span></div>\
         <div itemscope itemtype=\"{ITEM}\"><span itemprop=\"schema\">{ITEM}</span></div></body></html>"
    );
    let error = engine
        .microdata_export(
            &doubled,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect_err("ambiguous scope");
    assert!(matches!(error, ExportError::Table(_)), "{error}");
}

#[test]
fn unsupported_selection_and_extension_fields_are_refused() {
    let engine = Engine::new().unwrap();
    // Unknown contract reference (v0.6.0 present, v9.9.9 not) → Table error.
    let bad = format!(
        "<!doctype html><html><body><div itemscope itemtype=\"{ITEM}\">\
         <span itemprop=\"schema\">https://w3id.org/fair-bioheaders/fhr/v9.9.9</span></div></body></html>"
    );
    let error = engine
        .microdata_export(
            &bad,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect_err("unsupported selection");
    assert!(matches!(error, ExportError::Table(_)), "{error}");
    // Extension fields (x-) are refused by the reader (M5).
    let ext = format!(
        "<!doctype html><html><body><div itemscope itemtype=\"{ITEM}\">\
         <span itemprop=\"schema\">https://w3id.org/fair-bioheaders/fhr/v0.6.0</span>\
         <span itemprop=\"x-thing\">nope</span></div></body></html>"
    );
    let error = engine
        .microdata_export(
            &ext,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect_err("no extension fields in microdata");
    assert!(matches!(error, ExportError::Table(_)), "{error}");
}

#[test]
fn resource_limits_are_enforced_and_reported_as_table_errors() {
    let engine = Engine::new().unwrap();
    let tiny = Limits {
        max_html_chars: 16,
        ..Limits::default()
    };
    let error = engine
        .microdata_export(
            &example_table(),
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &tiny,
        )
        .expect_err("size limit");
    match error {
        ExportError::Table(e) => assert_eq!(
            e.kind,
            fair_bioheaders_tools::MicrodataErrorKind::Limit,
            "{e}"
        ),
        other => panic!("wrong layer: {other}"),
    }
}

// ------------------------------------------------------- losses & provenance

#[test]
fn number_text_normalisation_is_reported_as_a_loss_not_silenced() {
    let engine = Engine::new().unwrap();
    // vitalStats.gcContent is a schema `number`. Carry the equivalent
    // decimal lexeme "37.50": the value is exact, but the reference writes
    // repr(float) "37.5" — export must report the text change, never hide
    // it (and the example table's canonical "37.5" carries no loss).
    let table = example_table().replace(
        "<span itemprop=\"gcContent\" data-fhr-type=\"number\">37.5</span>",
        "<span itemprop=\"gcContent\" data-fhr-type=\"number\">37.50</span>",
    );
    assert_ne!(table, example_table(), "fixture must actually carry 37.50");
    let out = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect("export");
    assert_eq!(
        out.losses.len(),
        1,
        "exactly the normalised gcContent: {:?}",
        out.losses
    );
    let loss = &out.losses[0];
    assert_eq!(loss.kind, "number-text-normalised");
    assert_eq!(loss.path, "vitalStats.gcContent");
    assert!(
        loss.detail.contains("37.50") && loss.detail.contains("37.5"),
        "{loss:?}"
    );
    // The YAML writes the canonical repr.
    let text = String::from_utf8(out.document).unwrap();
    assert!(text.contains("gcContent: 37.5\n"), "{text}");
    assert!(!text.contains("37.50"), "{text}");

    // Canonical input → no losses. And provenance always binds the exact
    // input bytes and contract root.
    let plain = engine
        .microdata_export(
            &example_table(),
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect("plain export");
    assert!(plain.losses.is_empty(), "{:?}", plain.losses);
    assert_eq!(plain.provenance.source_sha256, {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(example_table().as_bytes()))
    });
    assert!(!plain.provenance.contract_sha256.is_empty());
    assert_eq!(plain.provenance.family, "FHR");
    assert_eq!(plain.provenance.format, "metadata-yaml");
}

fn without_checksum() -> Value {
    let mut record = full_record();
    if let Value::Object(items) = &mut record {
        items.retain(|(key, _)| key != "checksum");
    }
    record
}

fn gc_table(lexeme: &str) -> String {
    let table = example_table();
    let changed = table.replace(
        "<span itemprop=\"gcContent\" data-fhr-type=\"number\">37.5</span>",
        &format!("<span itemprop=\"gcContent\" data-fhr-type=\"number\">{lexeme}</span>"),
    );
    assert_ne!(
        changed, table,
        "the regression must change its source bytes"
    );
    changed
}

#[test]
fn exports_refuse_exact_numeric_value_changes_before_returning_artifacts() {
    let engine = Engine::new().unwrap();
    for lexeme in [
        "37.500000000000001",
        "1e-400",
        "-1e-400",
        "100.000000000000001",
    ] {
        let table = gc_table(lexeme);
        for format in [ExportFormat::MetadataJson, ExportFormat::MetadataYaml] {
            let error = engine
                .microdata_export(&table, Family::Fhr, &contract(), format, &Limits::default())
                .expect_err("rounding/underflow must not silently change a value");
            assert!(
                error
                    .to_string()
                    .contains("numeric value at vitalStats.gcContent would change"),
                "{error}"
            );
        }
        let error = engine
            .microdata_embed(
                &table,
                Family::Fhr,
                &contract(),
                b">x\nACGT\n",
                Container::Fasta,
                &Limits::default(),
            )
            .expect_err("embedded numeric value changes must also be refused");
        assert!(
            error
                .to_string()
                .contains("numeric value at vitalStats.gcContent would change"),
            "{error}"
        );
    }
    // Compare exact source and written decimal values, not binary64
    // representability: the shared emitter still writes 0.1 as 0.1.
    for format in [ExportFormat::MetadataJson, ExportFormat::MetadataYaml] {
        let out = engine
            .microdata_export(
                &gc_table("0.1"),
                Family::Fhr,
                &contract(),
                format,
                &Limits::default(),
            )
            .expect("the emitted decimal value is unchanged");
        assert!(out.losses.is_empty());
    }
}

#[test]
fn caller_selected_contract_must_match_the_actual_bundled_validator() {
    let engine = Engine::new().unwrap();
    let mut stricter = root().clone();
    stricter["required"]
        .as_array_mut()
        .unwrap()
        .push(serde_json::json!("notInTheTable"));
    let selected = Contract {
        current: &stricter,
        releases: HashMap::from([("v0.6.0", &stricter)]),
    };
    for format in [ExportFormat::MetadataJson, ExportFormat::MetadataYaml] {
        let error = engine
            .microdata_export(
                &example_table(),
                Family::Fhr,
                &selected,
                format,
                &Limits::default(),
            )
            .expect_err("must not claim validation against an altered caller root");
        assert!(
            error
                .to_string()
                .contains("caller-selected contract does not match bundled validator"),
            "{error}"
        );
    }
    let error = engine
        .microdata_embed(
            &example_table(),
            Family::Fhr,
            &selected,
            b">x\nACGT\n",
            Container::Fasta,
            &Limits::default(),
        )
        .expect_err("embed must bind the same actual validator");
    assert!(
        error
            .to_string()
            .contains("caller-selected contract does not match bundled validator"),
        "{error}"
    );
}

#[test]
fn loss_accounting_uses_each_target_emitters_number_text() {
    let engine = Engine::new().unwrap();
    let table = gc_table("1e-07");
    let json = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataJson,
            &Limits::default(),
        )
        .unwrap();
    assert!(json.losses.is_empty(), "JSON writes the source spelling");
    assert!(String::from_utf8(json.document).unwrap().contains("1e-07"));
    let yaml = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .unwrap();
    assert_eq!(yaml.losses.len(), 1);
    assert_eq!(yaml.losses[0].kind, "number-text-normalised");
    assert!(yaml.losses[0].detail.contains("1.0e-07"));
    assert!(
        String::from_utf8(yaml.document)
            .unwrap()
            .contains("1.0e-07")
    );
    let embedded = engine
        .microdata_embed(
            &table,
            Family::Fhr,
            &contract(),
            b">x\nACGT\n",
            Container::Fasta,
            &Limits::default(),
        )
        .unwrap();
    assert_eq!(embedded.losses, yaml.losses);
    assert!(
        String::from_utf8(embedded.combined.output)
            .unwrap()
            .contains("1.0e-07")
    );
}

#[test]
fn checksum_free_metadata_exports_without_fabricating_a_value() {
    let engine = Engine::new().unwrap();
    let record = without_checksum();
    assert!(
        engine.validate_value(&record).is_err(),
        "ordinary validation remains strict"
    );
    for format in [ExportFormat::MetadataJson, ExportFormat::MetadataYaml] {
        let out = engine
            .microdata_export(
                &table_of(&record),
                Family::Fhr,
                &contract(),
                format,
                &Limits::default(),
            )
            .expect("checksum-free metadata download");
        let container = match format {
            ExportFormat::MetadataJson => Container::MetadataJson,
            ExportFormat::MetadataYaml => Container::MetadataYaml,
        };
        let back = engine.read_metadata(container, &out.document).unwrap();
        assert_eq!(back, record);
        assert!(back.get("checksum").is_none());
        assert!(out.record.value.get("checksum").is_none());
        let strict = engine
            .verify_bytes(
                fair_bioheaders_tools::Operation::Validate,
                container,
                &out.document,
            )
            .unwrap();
        assert_eq!(
            strict.outcome,
            fair_bioheaders_tools::Outcome::Invalid,
            "no global relaxation of header contracts"
        );
    }
}

#[test]
fn metadata_checksum_exception_preserves_other_constraints_and_supplied_checksums() {
    let engine = Engine::new().unwrap();
    let mut missing = without_checksum();
    if let Value::Object(items) = &mut missing {
        items.retain(|(key, _)| key != "masking");
    }
    let mut bad_checksum = full_record();
    if let Value::Object(items) = &mut bad_checksum {
        items
            .iter_mut()
            .find(|(key, _)| key == "checksum")
            .unwrap()
            .1 = Value::String("not-a-checksum".into());
    }
    for record in [missing, bad_checksum] {
        for format in [ExportFormat::MetadataJson, ExportFormat::MetadataYaml] {
            assert!(matches!(
                engine.microdata_export(
                    &table_of(&record),
                    Family::Fhr,
                    &contract(),
                    format,
                    &Limits::default(),
                ),
                Err(ExportError::Metadata(_))
            ));
        }
    }
}

#[test]
fn checksum_free_table_is_stamped_and_the_derived_checksum_is_validated() {
    let engine = Engine::new().unwrap();
    let record = without_checksum();
    let embedded = engine
        .microdata_embed(
            &table_of(&record),
            Family::Fhr,
            &contract(),
            b">x\nACGT\n",
            Container::Fasta,
            &Limits::default(),
        )
        .expect("combine derives the absent checksum");
    assert!(
        embedded.record.value.get("checksum").is_none(),
        "extracted metadata is not rewritten"
    );
    let report = engine
        .verify_bytes(
            fair_bioheaders_tools::Operation::Verify,
            Container::Fasta,
            &embedded.combined.output,
        )
        .unwrap();
    assert_eq!(report.outcome, fair_bioheaders_tools::Outcome::Valid);
    assert_eq!(report.checksum.unwrap().matches, Some(true));
}

#[test]
fn metadata_only_export_accepts_missing_checksum_in_json_and_yaml() {
    let engine = Engine::new().unwrap();
    let mut record = full_record();
    if let Value::Object(items) = &mut record {
        items.retain(|(key, _)| key != "checksum");
    }
    let table = table_of(&record);
    for (format, container) in [
        (ExportFormat::MetadataJson, Container::MetadataJson),
        (ExportFormat::MetadataYaml, Container::MetadataYaml),
    ] {
        let out = engine
            .microdata_export(&table, Family::Fhr, &contract(), format, &Limits::default())
            .expect("checksum-free metadata export");
        assert!(
            out.record.value.get("checksum").is_none(),
            "validation must not add a checksum to the record"
        );
        let back = engine
            .read_metadata(container, &out.document)
            .expect("re-read checksum-free document");
        assert!(
            back.get("checksum").is_none(),
            "output must not contain a fabricated checksum"
        );
    }
}

#[test]
fn embedded_export_derives_a_missing_checksum() {
    let engine = Engine::new().unwrap();
    let mut record = full_record();
    if let Value::Object(items) = &mut record {
        items.retain(|(key, _)| key != "checksum");
    }
    let embedded = engine
        .microdata_embed(
            &table_of(&record),
            Family::Fhr,
            &contract(),
            b">scaffold_1\nACGT\n",
            Container::Fasta,
            &Limits::default(),
        )
        .expect("combine derives the missing checksum");
    assert_ne!(
        embedded.combined.checksum,
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
    );
    assert!(
        embedded.record.value.get("checksum").is_none(),
        "the source record remains unchanged"
    );
}

#[test]
fn number_text_loss_uses_the_selected_emitter_and_rejects_value_changes() {
    let engine = Engine::new().unwrap();
    let table = example_table().replace(
        "<span itemprop=\"gcContent\" data-fhr-type=\"number\">37.5</span>",
        "<span itemprop=\"gcContent\" data-fhr-type=\"number\">1e-07</span>",
    );
    assert_ne!(table, example_table(), "fixture must carry 1e-07");
    let json = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataJson,
            &Limits::default(),
        )
        .expect("JSON export");
    assert!(
        json.losses.is_empty(),
        "JSON writes the source number text unchanged: {:?}",
        json.losses
    );
    let yaml = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &contract(),
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .expect("YAML export");
    assert_eq!(yaml.losses.len(), 1);
    assert_eq!(yaml.losses[0].kind, "number-text-normalised");
    assert!(
        yaml.losses[0].detail.contains("1.0e-07"),
        "{:?}",
        yaml.losses[0]
    );

    for changed in ["37.500000000000001", "1e-400"] {
        let table = example_table().replace(
            "<span itemprop=\"gcContent\" data-fhr-type=\"number\">37.5</span>",
            &format!("<span itemprop=\"gcContent\" data-fhr-type=\"number\">{changed}</span>"),
        );
        for format in [ExportFormat::MetadataJson, ExportFormat::MetadataYaml] {
            let error = engine
                .microdata_export(&table, Family::Fhr, &contract(), format, &Limits::default())
                .expect_err("numeric value changes must fail");
            assert!(
                matches!(error, ExportError::Metadata(_)),
                "wrong error layer for {changed}: {error}"
            );
        }
        let error = engine
            .microdata_embed(
                &table,
                Family::Fhr,
                &contract(),
                b">scaffold_1\nACGT\n",
                Container::Fasta,
                &Limits::default(),
            )
            .expect_err("embedded numeric value changes must fail");
        assert!(
            matches!(error, ExportError::Metadata(_)),
            "wrong embed error layer for {changed}: {error}"
        );
    }
}

#[test]
fn export_rejects_a_caller_schema_that_differs_from_the_bundled_validator() {
    let engine = Engine::new().unwrap();
    let mut changed_root = root().clone();
    changed_root["required"]
        .as_array_mut()
        .expect("schema required list")
        .push(serde_json::Value::String("reviewRequired".to_owned()));
    let changed_contract = Contract {
        current: root(),
        releases: HashMap::from([("v0.6.0", &changed_root)]),
    };
    let table = example_table();
    let error = engine
        .microdata_export(
            &table,
            Family::Fhr,
            &changed_contract,
            ExportFormat::MetadataJson,
            &Limits::default(),
        )
        .expect_err("caller-selected schema differs from validator");
    assert!(
        matches!(error, ExportError::Metadata(_)),
        "wrong error layer: {error}"
    );
    let error = engine
        .microdata_embed(
            &table,
            Family::Fhr,
            &changed_contract,
            b">scaffold_1\nACGT\n",
            Container::Fasta,
            &Limits::default(),
        )
        .expect_err("embed must reject a different selected schema");
    assert!(
        matches!(error, ExportError::Metadata(_)),
        "wrong embed error layer: {error}"
    );
}

#[test]
fn metadata_export_preserves_configured_engine_reader_limits() {
    use fair_bioheaders_tools::{CombineError, EngineBuilder, LimitKind};
    for (kind, bound) in [
        (LimitKind::YamlDepth, 1),
        (LimitKind::YamlNodes, 1),
        (LimitKind::ScalarBytes, 8),
        (LimitKind::MetadataBytes, 8),
    ] {
        let engine = EngineBuilder::new().limit(kind, bound).build().unwrap();
        let table = example_table();
        let record =
            read_article_record(&table, Family::Fhr, &contract(), &Limits::default()).unwrap();
        assert!(
            engine.validate_value(&record.value).is_err(),
            "fixture must exceed {kind:?}"
        );
        for format in [ExportFormat::MetadataYaml, ExportFormat::MetadataJson] {
            let error = engine
                .microdata_export(&table, Family::Fhr, &contract(), format, &Limits::default())
                .expect_err("export must preserve configured engine limits");
            match error {
                ExportError::Metadata(CombineError::Rejected(d)) => {
                    assert!(d.code.starts_with("LIMIT."), "{kind:?}: {d:?}")
                }
                other => panic!("{kind:?}: expected limit diagnostic, got {other}"),
            }
        }
        let error = engine
            .microdata_embed(
                &table,
                Family::Fhr,
                &contract(),
                b">x\nACGT\n",
                Container::Fasta,
                &Limits::default(),
            )
            .expect_err("embed must preserve the same engine limits");
        assert!(
            matches!(error, ExportError::Metadata(CombineError::Rejected(d)) if d.code.starts_with("LIMIT."))
        );
    }
}

#[test]
fn export_and_embed_report_shared_selection_warnings_once() {
    let engine = Engine::new().unwrap();
    let legacy_root: serde_json::Value =
        serde_json::from_slice(fair_bioheaders_tools_bundles::schema("fhr-1.json").unwrap())
            .unwrap();
    let selected = Contract {
        current: root(),
        releases: HashMap::from([("v0.3.1", &legacy_root)]),
    };
    let mut record = full_record();
    if let Value::Object(items) = &mut record {
        items.iter_mut().find(|(key, _)| key == "schema").unwrap().1 = Value::String(ITEM.into());
        items
            .iter_mut()
            .find(|(key, _)| key == "schemaVersion")
            .unwrap()
            .1 = Value::Number(fair_bioheaders_tools::Number::parse_int("1").unwrap());
    }
    let table = table_of(&record);
    for format in [ExportFormat::MetadataJson, ExportFormat::MetadataYaml] {
        let out = engine
            .microdata_export(&table, Family::Fhr, &selected, format, &Limits::default())
            .unwrap();
        assert_eq!(
            out.warnings
                .iter()
                .filter(|w| w.code.starts_with("V6"))
                .count(),
            1,
            "{:?}",
            out.warnings
        );
    }
    let out = engine
        .microdata_embed(
            &table,
            Family::Fhr,
            &selected,
            b">x\nACGT\n",
            Container::Fasta,
            &Limits::default(),
        )
        .unwrap();
    assert_eq!(
        out.warnings
            .iter()
            .filter(|w| w.code.starts_with("V6"))
            .count(),
        1,
        "{:?}",
        out.warnings
    );
}

#[test]
fn embedded_sequence_provenance_hashes_physical_input_before_transformations() {
    use sha2::{Digest, Sha256};
    use std::io::Write;
    let engine = Engine::new().unwrap();
    let payload = b">x\nACGT\n";
    let headed = engine
        .combine_value(&full_record(), payload, Container::Fasta)
        .unwrap()
        .output;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(&headed).unwrap();
    let compressed = encoder.finish().unwrap();
    for supplied in [headed, compressed] {
        let out = engine
            .microdata_embed(
                &table_of(&full_record()),
                Family::Fhr,
                &contract(),
                &supplied,
                Container::Fasta,
                &Limits::default(),
            )
            .unwrap();
        assert_eq!(
            out.sequence_sha256,
            format!("{:x}", Sha256::digest(&supplied))
        );
        assert_ne!(
            out.sequence_sha256,
            format!("{:x}", Sha256::digest(payload))
        );
        let report = engine
            .verify_bytes(
                fair_bioheaders_tools::Operation::Verify,
                Container::Fasta,
                &out.combined.output,
            )
            .unwrap();
        assert_eq!(report.outcome, fair_bioheaders_tools::Outcome::Valid);
    }
}

#[test]
fn bundled_contracts_reuse_release_names_and_schema_storage() {
    use fair_bioheaders_tools::export::build_microdata_contract;

    for family in [Family::Fhr, Family::Fhp, Family::Fhgff3] {
        let first = build_microdata_contract(family);
        assert!(!first.releases.is_empty());
        for _ in 0..16 {
            let again = build_microdata_contract(family);
            assert!(std::ptr::eq(first.current, again.current));
            assert_eq!(first.releases.len(), again.releases.len());
            for (&release, schema) in &first.releases {
                let (&other_release, other_schema) =
                    again.releases.get_key_value(release).expect("same release");
                assert!(std::ptr::eq(release, other_release), "{release}");
                assert!(std::ptr::eq(*schema, *other_schema), "{release}");
            }
        }
    }
}
