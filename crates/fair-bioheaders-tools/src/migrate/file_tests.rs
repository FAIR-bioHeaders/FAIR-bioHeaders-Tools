// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! P9 tests (specs/020 contracts/migrate.md M14.2): files and streams.

use super::tests::{
    A, RAW_MAIN, TARGET, codes, engine, fhgff3_12, fhp12, fhr21, fhr30, fht10, get, json, kinds,
    needs, s, set, with_edits, with_ops,
};
use super::*;
use crate::engine::{EngineBuilder, LimitKind, Operation};
use std::io::Write as _;

const PLACEHOLDER: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

/// A file of `container` from its lead, its header lines (without the
/// prefix; one must be `checksum: <PLACEHOLDER>`) and its body, with the
/// checksum line holding the checksum the engine computes.
fn hand_made(container: Container, lead: &str, lines: &[&str], body: &str) -> Vec<u8> {
    let prefix = if container == Container::Fasta || container == Container::FhpFasta {
        ";~"
    } else {
        "#~"
    };
    let mut text = lead.to_owned();
    for line in lines {
        text.push_str(prefix);
        text.push_str(line);
        text.push('\n');
    }
    text.push_str(body);
    let engine = engine();
    let report = engine
        .verify_bytes(Operation::Verify, container, text.as_bytes())
        .unwrap();
    let computed = report.checksum.unwrap().computed.unwrap();
    text.replace(PLACEHOLDER, &computed).into_bytes()
}

fn stamped(record: &Value, container: Container, sequence: &[u8]) -> Vec<u8> {
    engine()
        .combine_value(record, sequence, container)
        .unwrap()
        .output
}

fn fasta_of(record: &Value) -> Vec<u8> {
    stamped(record, Container::Fasta, b">c1\nACGT\n")
}

fn migrate(
    engine: &Engine,
    container: Container,
    input: &[u8],
    options: &MigrateOptions,
) -> Migration {
    engine
        .migrate_bytes(container, input, options)
        .unwrap_or_else(|e| panic!("{e}"))
}

fn verify_bytes(engine: &Engine, container: Container, bytes: &[u8]) -> Report {
    engine
        .verify_bytes(Operation::Verify, container, bytes)
        .unwrap()
}

fn strip(container: Container, bytes: &[u8]) -> Vec<u8> {
    engine().strip_bytes(container, bytes).unwrap().0
}

fn header_lines(output: &[u8], prefix: &str) -> Vec<String> {
    String::from_utf8_lossy(output)
        .lines()
        .filter(|l| l.starts_with(prefix))
        .map(str::to_owned)
        .collect()
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

fn bgzf(bytes: &[u8]) -> Vec<u8> {
    // One BGZF-style member: FEXTRA with the `BC` subfield.
    let mut e = flate2::GzBuilder::new()
        .extra(vec![b'B', b'C', 2, 0, 0, 0])
        .write(Vec::new(), flate2::Compression::default());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

/// Every invariant of a `migrated` file (M10.1 to M10.3, M10.5): the
/// output verifies under the target, carries `checksum_after`, keeps the
/// payload, and migrates again as `unchanged` with no warnings.
fn assert_migrated(engine: &Engine, container: Container, input: &[u8], m: &Migration) -> Vec<u8> {
    assert_eq!(
        m.status,
        MigrateStatus::Migrated,
        "{:?} {:?}",
        m.diagnostics,
        needs(m)
    );
    let output = m.output.clone().expect("output");
    assert_eq!(m.output_bytes, output.len() as u64);
    let report = verify_bytes(engine, container, &output);
    assert!(report.is_valid(), "{:?}", report.diagnostics);
    assert_eq!(
        report.selection.as_ref().unwrap().release,
        m.target.as_ref().unwrap().release
    );
    assert_eq!(report.checksum.as_ref().unwrap().computed, m.checksum_after);
    assert_eq!(strip(container, &output), strip(container, input), "M10.2");
    // M10.5: every difference between the source record and the output's
    // is listed in changes[].
    let source = verify_bytes(engine, container, input).metadata.unwrap();
    let written = report.metadata.as_ref().unwrap();
    let mut found = Vec::new();
    differences(&source.to_json(), &written.to_json(), "", &mut found);
    for d in &found {
        assert!(
            m.changes
                .iter()
                .filter_map(|c| c.pointer.as_deref())
                .any(|p| {
                    d == p
                        || (d.starts_with(p) && d.as_bytes().get(p.len()) == Some(&b'/'))
                        || (p.starts_with(d.as_str()) && p.as_bytes().get(d.len()) == Some(&b'/'))
                }),
            "M10.5: {d} differs but is not in changes[]"
        );
    }
    let again = migrate(engine, container, &output, &MigrateOptions::default());
    assert_eq!(again.status, MigrateStatus::Unchanged, "M10.3");
    assert!(again.warnings.is_empty(), "{:?}", again.warnings);
    assert!(again.output.is_none());
    let identity = again.ledger_entry.unwrap();
    assert_eq!(identity.old, identity.new);
    assert_eq!(Some(identity.new), m.checksum_after);
    output
}

/// The pointers where `a` and `b` differ (member order aside).
fn differences(a: &serde_json::Value, b: &serde_json::Value, at: &str, out: &mut Vec<String>) {
    use serde_json::Value as Json;
    let token = |k: &str| k.replace('~', "~0").replace('/', "~1");
    match (a, b) {
        (Json::Object(x), Json::Object(y)) => {
            for (k, v) in x {
                let p = format!("{at}/{}", token(k));
                match y.get(k) {
                    Some(w) => differences(v, w, &p, out),
                    None => out.push(p),
                }
            }
            for k in y.keys().filter(|k| !x.contains_key(*k)) {
                out.push(format!("{at}/{}", token(k)));
            }
        }
        (Json::Array(x), Json::Array(y)) if x.len() == y.len() => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                differences(v, w, &format!("{at}/{i}"), out);
            }
        }
        _ if a == b => {}
        _ => out.push(at.to_owned()),
    }
}

// ---- The happy path, payload identity, idempotence, determinism ----

#[test]
fn an_fhr_2_1_fasta_file_migrates() {
    let engine = engine();
    let input = fasta_of(&fhr21());
    let options = MigrateOptions {
        label: Some("genome.fhr.fa".into()),
        ..MigrateOptions::default()
    };
    let m = migrate(&engine, Container::Fasta, &input, &options);
    let output = assert_migrated(&engine, Container::Fasta, &input, &m);
    assert_eq!(
        kinds(&m),
        ["schema", "schemaVersion", "header-rewritten", "checksum"]
    );
    assert_eq!(m.container, Some(Container::Fasta));
    assert_eq!(m.compression, Some(Compression::Plain));
    let entry = m.ledger_entry.as_ref().unwrap();
    assert_eq!(entry.file.as_deref(), Some("genome.fhr.fa"));
    assert_eq!(entry.header_type, "FHR");
    assert_eq!(Some(&entry.old), m.checksum_before.as_ref());
    assert_eq!(Some(&entry.new), m.checksum_after.as_ref());
    assert!(m.checksum_verified);
    // The document: every key, with the P9 fields.
    let doc: serde_json::Value = serde_json::from_str(&m.to_json(&engine)).unwrap();
    assert_eq!(doc["container"], "fasta");
    assert_eq!(doc["compression"], "plain");
    assert_eq!(doc["output_bytes"], output.len());
    assert_eq!(doc["source"]["schema_version"], "2.1");
    assert_eq!(doc["checksum"]["after"], m.checksum_after.clone().unwrap());
    let rewritten = doc["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "header-rewritten")
        .unwrap();
    assert!(rewritten["lines_before"].as_u64().unwrap() > 0);
    // Determinism (M10.3): the same call twice.
    let twice = migrate(&engine, Container::Fasta, &input, &options);
    assert_eq!(twice.output, m.output);
    assert_eq!(twice.to_json(&engine), m.to_json(&engine));
}

#[test]
fn the_m15_1_worked_example() {
    let engine = engine();
    let input = hand_made(
        Container::Fasta,
        "",
        &[
            &format!("schema: {RAW_MAIN}"),
            "schemaVersion: '2.1'",
            "genome: Synthetic genome",
            "taxon:",
            "  name: Homo sapiens",
            "  uri: https://identifiers.org/taxonomy:09606",
            "version: '1.0.0'",
            "# curated by @alice",
            "metadataAuthor:",
            "- name: A. Person",
            "assemblyAuthor:",
            "- name: A. Person",
            "dateCreated: '2026-12-20'",
            "masking: not-masked",
            "documentation: >-",
            "  contigs > 1000 bp,",
            "  contact someone@example.org",
            &format!("checksum: {PLACEHOLDER}"),
        ],
        ">Contig1\nACGT\n",
    );
    let m = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    let output = assert_migrated(&engine, Container::Fasta, &input, &m);
    let checksum = m.checksum_after.clone().unwrap();
    assert_eq!(
        header_lines(&output, ";~"),
        [
            ";~schema: https://w3id.org/fair-bioheaders/fhr/v1.0.0".to_owned(),
            ";~schemaVersion: '3.0'".into(),
            ";~genome: Synthetic genome".into(),
            ";~taxon:".into(),
            ";~  name: Homo sapiens".into(),
            ";~  uri: https://identifiers.org/taxonomy:9606".into(),
            ";~version: 1.0.0".into(),
            ";~metadataAuthor:".into(),
            ";~- name: A. Person".into(),
            ";~assemblyAuthor:".into(),
            ";~- name: A. Person".into(),
            ";~dateCreated: '2026-12-20'".into(),
            ";~masking: not-masked".into(),
            r#";~documentation: "contigs \x3E 1000 bp, contact someone\x40example.org""#.into(),
            format!(";~checksum: {checksum}"),
        ]
    );
    assert!(output.ends_with(b">Contig1\nACGT\n"));
    assert_eq!(
        kinds(&m),
        [
            "schema",
            "schemaVersion",
            "taxon-uri",
            "marker-escaped",
            "block-scalar-requoted",
            "comment-removed",
            "header-rewritten",
            "checksum"
        ]
    );
    let change = |kind: ChangeKind| m.changes.iter().find(|c| c.kind == kind).unwrap();
    let marker = change(ChangeKind::MarkerEscaped);
    assert_eq!(
        (marker.pointer.as_deref(), marker.count),
        (Some("/documentation"), Some(2))
    );
    let block = change(ChangeKind::BlockScalarRequoted);
    assert_eq!(
        (block.pointer.as_deref(), block.indicator.as_deref()),
        (Some("/documentation"), Some(">-"))
    );
    let comment = change(ChangeKind::CommentRemoved);
    assert_eq!(
        (comment.line, comment.text.as_deref()),
        (Some(8), Some("# curated by @alice"))
    );
    let rewritten = change(ChangeKind::HeaderRewritten);
    assert_eq!(
        (rewritten.lines_before, rewritten.lines_after),
        (Some(18), Some(15))
    );
    assert_eq!(codes(&m.warnings), ["MIGRATE.comment-removed"]);
    let mut source = codes(&m.source_warnings);
    source.dedup();
    assert_eq!(source, ["V8.earlier-major", "R11.record-marker"]);
    // No raw marker on any header line.
    for line in header_lines(&output, ";~") {
        assert!(!line[2..].contains(['>', '@']), "{line}");
    }
}

#[test]
fn a_literal_block_scalar_is_written_as_the_pinned_five_lines() {
    let engine = engine();
    let mut lines: Vec<String> = vec![
        format!("schema: {RAW_MAIN}"),
        "schemaVersion: '2.1'".into(),
        "genome: Synthetic genome".into(),
        "taxon: {name: Homo sapiens, uri: 'https://identifiers.org/taxonomy:9606'}".into(),
        "version: 1.0.0".into(),
        "metadataAuthor: [{name: A. Person}]".into(),
        "assemblyAuthor: [{name: A. Person}]".into(),
        "dateCreated: '2026-12-20'".into(),
        "masking: not-masked".into(),
        "documentation: |".into(),
        "  line1".into(),
        "  line2 # not a comment".into(),
        "x-note: a   # trailing comment".into(),
    ];
    lines.push(format!("checksum: {PLACEHOLDER}"));
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let input = hand_made(Container::Fasta, "", &refs, ">c1\nACGT\n");
    let m = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    let output = assert_migrated(&engine, Container::Fasta, &input, &m);
    let text = String::from_utf8(output).unwrap();
    assert!(
        text.contains(
            ";~documentation: 'line1\n;~\n;~  line2 # not a comment\n;~\n;~  '\n;~x-note: a\n"
        ),
        "{text}"
    );
    let comments: Vec<_> = m
        .changes
        .iter()
        .filter(|c| c.kind == ChangeKind::CommentRemoved)
        .map(|c| (c.line, c.text.clone()))
        .collect();
    assert_eq!(
        comments,
        [(Some(13), Some("# trailing comment".to_owned()))]
    );
    let block = m
        .changes
        .iter()
        .find(|c| c.kind == ChangeKind::BlockScalarRequoted)
        .unwrap();
    assert_eq!(block.indicator.as_deref(), Some("|"));
}

#[test]
fn comment_lines_before_the_header_are_kept_after_the_new_header() {
    let engine = engine();
    let stamped = fasta_of(&fhr21());
    // An ordinary `;` line with `>` before the header block (R10 allows it).
    let mut input = b"; ordinary comment > kept\n".to_vec();
    input.extend_from_slice(&stamped);
    let input = {
        let text = String::from_utf8(input).unwrap();
        let report = verify_bytes(&engine, Container::Fasta, text.as_bytes());
        let stated = report.checksum.as_ref().unwrap().stated.clone().unwrap();
        let computed = report.checksum.as_ref().unwrap().computed.clone().unwrap();
        text.replace(&stated, &computed).into_bytes()
    };
    let m = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    let output = assert_migrated(&engine, Container::Fasta, &input, &m);
    let text = String::from_utf8(output).unwrap();
    let header_end = text.find(";~checksum:").unwrap();
    let comment = text.find("; ordinary comment > kept\n").unwrap();
    assert!(comment > header_end, "{text}");
}

#[test]
fn gfa_and_gff3_values_with_markers_are_not_escaped() {
    let engine = engine();
    let mut record = fhr21();
    set(&mut record, "/documentation", s("a > b @ c"));
    let input = stamped(&record, Container::Gfa, b"H\tVN:Z:1.0\nS\t1\tACGT\n");
    let m = migrate(&engine, Container::Gfa, &input, &MigrateOptions::default());
    let output = assert_migrated(&engine, Container::Gfa, &input, &m);
    assert!(!kinds(&m).contains(&"marker-escaped"));
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("#~documentation: a > b @ c\n")
    );

    let mut record = fhgff3_12();
    set(&mut record, "/documentation", s("a > b"));
    let body = b"##gff-version 3\nctg1\t.\tgene\t1\t4\t.\t+\t.\tID=g1\n";
    let input = stamped(&record, Container::Gff3, body);
    let m = migrate(&engine, Container::Gff3, &input, &MigrateOptions::default());
    let output = assert_migrated(&engine, Container::Gff3, &input, &m);
    assert!(output.starts_with(
        b"##gff-version 3\n#~schema: https://w3id.org/fair-bioheaders/fhgff3/v1.0.0\n"
    ));
    assert!(
        String::from_utf8(output)
            .unwrap()
            .contains("#~documentation: a > b\n")
    );
    assert_eq!(codes(&m.warnings), ["MIGRATE.parent-unmapped"]);
}

#[test]
fn auto_sniffs_the_container() {
    let engine = engine();
    let input = fasta_of(&fhr21());
    let plain = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    let auto = migrate(&engine, Container::Auto, &input, &MigrateOptions::default());
    assert_eq!(auto.output, plain.output);
    assert_eq!(auto.container, Some(Container::Fasta));
}

// ---- Checksums: never migrated over bytes that do not verify ----

#[test]
fn tampered_payload_and_header_are_refused() {
    let engine = engine();
    let input = fasta_of(&fhr21());
    let text = String::from_utf8(input).unwrap();
    let payload = text.replace("ACGT", "ACGA");
    let header = text.replace("Synthetic genome", "Synthetic genomf");
    let two_lines = text.replacen(";~checksum:", ";~checksum: x\n;~checksum:", 1);
    let options = [
        MigrateOptions::default(),
        with_edits(vec![Edit::parse_set("/genome=Other").unwrap()]),
    ];
    for tampered in [&payload, &header, &two_lines] {
        for options in &options {
            let m = migrate(&engine, Container::Fasta, tampered.as_bytes(), options);
            assert_eq!(m.status, MigrateStatus::Refused, "{tampered}");
            assert!(m.output.is_none() && m.ledger_entry.is_none());
            assert!(m.checksum_after.is_none());
            assert_ne!(codes(&m.diagnostics)[0], "MIGRATE.needs-input");
        }
    }
    let m = migrate(
        &engine,
        Container::Fasta,
        payload.as_bytes(),
        &MigrateOptions::default(),
    );
    assert_eq!(
        codes(&m.diagnostics),
        ["MIGRATE.checksum-mismatch", "R3.checksum-mismatch"]
    );
}

// ---- Compression ----

#[test]
fn gzip_and_bgzf_inputs_give_the_plain_output() {
    let engine = engine();
    let input = fasta_of(&fhr21());
    let plain = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    for (packed, compression) in [
        (gzip(&input), Compression::Gzip),
        (bgzf(&input), Compression::Bgzf),
    ] {
        let m = migrate(
            &engine,
            Container::Fasta,
            &packed,
            &MigrateOptions::default(),
        );
        assert_eq!(m.status, MigrateStatus::Migrated);
        assert_eq!(m.output, plain.output);
        assert_eq!(m.compression, Some(compression));
        assert_eq!(
            strip(Container::Fasta, m.output.as_deref().unwrap()),
            strip(Container::Fasta, &packed)
        );
    }
    // Truncated gzip: refused with the R1 code.
    let packed = gzip(&input);
    let truncated = &packed[..packed.len() - 9];
    let m = migrate(
        &engine,
        Container::Fasta,
        truncated,
        &MigrateOptions::default(),
    );
    assert_eq!(m.status, MigrateStatus::Refused);
    assert!(
        m.diagnostics.iter().any(|d| d.code.starts_with("R1.")),
        "{:?}",
        codes(&m.diagnostics)
    );
}

// ---- Metadata inputs (A6', A7) ----

#[test]
fn metadata_yaml_with_a_comment_a_block_scalar_and_a_bom() {
    let engine = engine();
    let text = format!(
        "\u{feff}# a comment\nschema: {RAW_MAIN}\nschemaVersion: '2.1'\ngenome: Synthetic genome\n\
         taxon: {{name: Homo sapiens, uri: 'https://identifiers.org/taxonomy:9606'}}\nversion: 1.0.0\n\
         metadataAuthor: [{{name: A. Person}}]\nassemblyAuthor: [{{name: A. Person}}]\n\
         dateCreated: '2026-12-20'\nmasking: not-masked\ndocumentation: >\n  folded\n  text\n\
         checksum: {PLACEHOLDER}\n"
    );
    for input in [text.clone().into_bytes(), gzip(text.as_bytes())] {
        let m = migrate(
            &engine,
            Container::MetadataYaml,
            &input,
            &MigrateOptions::default(),
        );
        assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", m.diagnostics);
        assert_eq!(
            kinds(&m),
            [
                "schema",
                "schemaVersion",
                "checksum-kept",
                "block-scalar-requoted",
                "comment-removed",
                "bom-removed",
                "document-rewritten"
            ]
        );
        assert!(m.ledger_entry.is_none() && m.checksum_after.is_none());
        let output = m.output.clone().unwrap();
        assert_eq!(
            output,
            crate::serialize::yaml(m.record.as_ref().unwrap())
                .unwrap()
                .into_bytes()
        );
        let comment = m
            .changes
            .iter()
            .find(|c| c.kind == ChangeKind::CommentRemoved)
            .unwrap();
        assert_eq!(comment.line, Some(1));
        assert_eq!(
            codes(&m.warnings),
            ["MIGRATE.checksum-not-recomputed", "MIGRATE.comment-removed"]
        );
        let again = migrate(
            &engine,
            Container::MetadataYaml,
            &output,
            &MigrateOptions::default(),
        );
        assert_eq!(again.status, MigrateStatus::Unchanged);
    }
    // Auto sniffs it as YAML metadata too.
    let m = migrate(
        &engine,
        Container::Auto,
        text.as_bytes(),
        &MigrateOptions::default(),
    );
    assert_eq!(m.container, Some(Container::MetadataYaml));
    assert_eq!(m.status, MigrateStatus::Migrated);
}

#[test]
fn metadata_json_is_rewritten_only() {
    let engine = engine();
    let mut record = fhr21();
    set(&mut record, "/checksum", s(PLACEHOLDER));
    let text = format!("  {}  \n", record.to_json());
    let m = migrate(
        &engine,
        Container::MetadataJson,
        text.as_bytes(),
        &MigrateOptions::default(),
    );
    assert_eq!(m.status, MigrateStatus::Migrated);
    assert_eq!(
        kinds(&m),
        [
            "schema",
            "schemaVersion",
            "checksum-kept",
            "document-rewritten"
        ]
    );
    let output = m.output.unwrap();
    assert!(output.starts_with(b"{"));
    assert_eq!(m.output_bytes, output.len() as u64);
}

/// Specification#330: a change states `-0.0` with its sign, as the source
/// and the output have it, in every form a record is written in.
#[test]
fn a_change_keeps_the_sign_of_a_negative_zero() {
    let engine = engine();
    let mut record = fhr21();
    set(&mut record, "/checksum", s(PLACEHOLDER));
    set(&mut record, "/x-old", s("OLD"));
    let old = "[-0.0, 0.0, -0]";
    let json = record.to_json().to_string().replace(r#""OLD""#, old);
    let yaml = format!("{}x-old: {old}\n", {
        let mut record = record.clone();
        let Value::Object(items) = &mut record else {
            panic!("an object")
        };
        items.retain(|(key, _)| key != "x-old");
        crate::serialize::yaml(&record).unwrap()
    });
    let options = with_ops(
        r#"[{"op":"replace","path":"/x-old","value":{"n":[-0.0, 0.0, -0.00e5, -0, -1.50]}}]"#,
    );
    for (container, text) in [
        (Container::MetadataJson, json),
        (Container::MetadataYaml, yaml),
    ] {
        let m = migrate(&engine, container, text.as_bytes(), &options);
        let document = m.to_json(&engine);
        assert_eq!(document, m.to_json_value(&engine).to_string());
        assert!(
            document.contains(r#""from":[-0.0,0.0,0],"to":{"n":[-0.0,0.0,-0.0,0,-1.5]}"#),
            "{document}"
        );
        let output = String::from_utf8(m.output.unwrap()).unwrap();
        assert_eq!(output.matches("-0.0").count(), 2, "{output}");
    }
}

// ---- check_only ----

#[test]
fn check_only_reports_what_a_real_run_would() {
    let engine = engine();
    let input = fasta_of(&fhr21());
    let real = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    let check = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions {
            check_only: true,
            ..MigrateOptions::default()
        },
    );
    assert_eq!(check.status, MigrateStatus::Migrated);
    assert!(check.output.is_none());
    assert_eq!(check.output_bytes, real.output_bytes);
    assert_eq!(check.checksum_after, real.checksum_after);
    assert_eq!(check.ledger_entry, real.ledger_entry);
    assert_eq!(kinds(&check), kinds(&real));
    // Review thread #381 (fuzz migrate.rs:210): the stream form of a
    // check gives no pass 2 and no output (`None`, never `Some(empty)`),
    // as `migrate_bytes` does, for a file and for metadata.
    for (container, bytes) in [
        (Container::Fasta, input.clone()),
        (
            Container::MetadataJson,
            fhr21().to_json().to_string().into_bytes(),
        ),
    ] {
        let options = MigrateOptions {
            check_only: true,
            ..MigrateOptions::default()
        };
        let mut stream = engine.migrate_stream(container, options.clone()).unwrap();
        stream.hash(&bytes).unwrap();
        let MigratePhase::Done(m) = stream.end_hash().unwrap() else {
            panic!("a check has no second pass")
        };
        assert_eq!(m.status, MigrateStatus::Migrated);
        assert!(m.output.is_none());
        let bytes_form = migrate(&engine, container, &bytes, &options);
        assert!(bytes_form.output.is_none());
        assert_eq!(m.to_json(&engine), bytes_form.to_json(&engine));
    }
}

// ---- Step 9, the ledger, and the FHR -> FHP -> FHGFF3 round trip ----

#[test]
fn a_returned_entry_that_conflicts_with_the_ledger_is_a_usage_error() {
    let engine = engine();
    let input = fasta_of(&fhr21());
    let old = verify_bytes(&engine, Container::Fasta, &input)
        .checksum
        .unwrap()
        .computed
        .unwrap();
    let mut ledger = Ledger::new();
    ledger
        .insert(LedgerEntry::new(None, "FHR", old.clone(), A))
        .unwrap();
    let options = MigrateOptions {
        ledger: vec![LedgerSource::new("ledger.json", ledger.to_json())],
        ..MigrateOptions::default()
    };
    let e = engine
        .migrate_bytes(Container::Fasta, &input, &options)
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::LedgerConflict));
    // The error document names the source the call had read (M9.2).
    let doc: serde_json::Value = serde_json::from_str(&e.to_json(&engine)).unwrap();
    assert_eq!(doc["status"], "usage-error");
    assert_eq!(doc["source"]["header_type"], "FHR");
    assert_eq!(doc["container"], "fasta");
    assert_eq!(doc["compression"], "plain");
}

#[test]
fn a_ledger_round_trip_fhr_fhp_fhgff3_and_an_fht_pair() {
    let engine = engine();
    let genome = fasta_of(&fhr21());
    let parent = migrate(
        &engine,
        Container::Fasta,
        &genome,
        &MigrateOptions {
            label: Some("genome.fhr.fa".into()),
            ..MigrateOptions::default()
        },
    );
    let new_genome = assert_migrated(&engine, Container::Fasta, &genome, &parent);
    let entry = parent.ledger_entry.clone().unwrap();
    let mut ledger = Ledger::new();
    ledger.insert(entry.clone()).unwrap();
    let options = MigrateOptions {
        ledger: vec![LedgerSource::new("ledger.json", ledger.to_json())],
        ..MigrateOptions::default()
    };
    let proteins = fasta_of(&fhp12(&[&entry.old]));
    let mut annotation_record = fhgff3_12();
    set(
        &mut annotation_record,
        "/derivedFrom/0/checksum",
        s(&entry.old),
    );
    let annotation = stamped(
        &annotation_record,
        Container::Gff3,
        b"##gff-version 3\nctg1\t.\tgene\t1\t4\t.\t+\t.\tID=g1\n",
    );
    for (container, child) in [
        (Container::Fasta, &proteins),
        (Container::Gff3, &annotation),
    ] {
        let m = migrate(&engine, container, child, &options);
        let output = assert_migrated(&engine, container, child, &m);
        let relinked = m
            .changes
            .iter()
            .find(|c| c.kind == ChangeKind::ParentChecksum)
            .unwrap();
        assert_eq!(relinked.to, Some(s(&entry.new)));
        assert!(!codes(&m.warnings).contains(&"MIGRATE.parent-unmapped"));
        let record = verify_bytes(&engine, container, &output).metadata.unwrap();
        assert_eq!(
            get(&record, "/derivedFrom/0/checksum"),
            Some(&s(&entry.new))
        );
        // verify-links with the migrated parent reports a match.
        let links = engine
            .verify_parent_links(
                &output,
                &[crate::ParentInput::new("genome.fhr.fa", &new_genome)],
                &crate::ParentLinkOptions::default(),
            )
            .unwrap();
        assert!(links.all_checked_pass(), "{:?}", links.diagnostics);
    }
    // Without the ledger: FHP migrates with parent-unmapped; FHT is unchanged.
    let m = migrate(
        &engine,
        Container::Fasta,
        &proteins,
        &MigrateOptions::default(),
    );
    assert_eq!(codes(&m.warnings), ["MIGRATE.parent-unmapped"]);
    // T054a item 24 (David, 2026-12-23): FHT 1.0 cites only FHT parents
    // (`headerType` is the constant "FHT"), so an FHT child of the FHR
    // genome is not contract-valid. The FHT relationship is an FHT parent
    // and its FHT child, both already current (M3.3): the parent is
    // unchanged with its identity entry; the child, with that entry in the
    // ledger, is unchanged with no parent warning, and verify-links
    // matches it to the parent.
    let fht_parent = fasta_of(&fht10(A));
    let p = migrate(
        &engine,
        Container::Fasta,
        &fht_parent,
        &MigrateOptions {
            label: Some("transcripts.fht.fa".into()),
            ..MigrateOptions::default()
        },
    );
    assert_eq!(p.status, MigrateStatus::Unchanged);
    let identity = p.ledger_entry.clone().unwrap();
    assert!(identity.is_identity() && identity.header_type == "FHT");
    let fht_child = fasta_of(&fht10(&identity.old));
    let mut ledger = Ledger::new();
    ledger.insert(identity).unwrap();
    let options = MigrateOptions {
        ledger: vec![LedgerSource::new("ledger.json", ledger.to_json())],
        ..MigrateOptions::default()
    };
    let m = migrate(&engine, Container::Fasta, &fht_child, &options);
    assert_eq!(m.status, MigrateStatus::Unchanged);
    assert!(m.warnings.is_empty());
    assert!(m.ledger_entry.unwrap().is_identity());
    let links = engine
        .verify_parent_links(
            &fht_child,
            &[crate::ParentInput::new("transcripts.fht.fa", &fht_parent)],
            &crate::ParentLinkOptions::default(),
        )
        .unwrap();
    assert!(links.all_checked_pass(), "{:?}", links.diagnostics);
}

// ---- Limits (M12) ----

#[test]
fn the_written_header_over_header_bytes_is_refused_by_the_limit() {
    // Raw markers (a warning under FHR 2.1), escaped by the writer: three
    // bytes more each.
    let lines = [
        format!("schema: {RAW_MAIN}"),
        "schemaVersion: '2.1'".into(),
        "genome: Synthetic genome".into(),
        "taxon: {name: Homo sapiens, uri: 'https://identifiers.org/taxonomy:9606'}".into(),
        "version: 1.0.0".into(),
        "metadataAuthor: [{name: A. Person}]".into(),
        "assemblyAuthor: [{name: A. Person}]".into(),
        "dateCreated: '2026-12-20'".into(),
        "masking: not-masked".into(),
        format!("documentation: 'x{}'", ">".repeat(200)),
        format!("checksum: {PLACEHOLDER}"),
    ];
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let input = hand_made(Container::Fasta, "", &refs, ">c1\nACGT\n");
    let header = engine()
        .strip_bytes(Container::Fasta, &input)
        .unwrap()
        .1
        .header_bytes;
    // Room for the source header, not for its 200 escapes (3 bytes each).
    let tight = EngineBuilder::new()
        .limit(LimitKind::HeaderBytes, header + 100)
        .build()
        .unwrap();
    let m = migrate(&tight, Container::Fasta, &input, &MigrateOptions::default());
    assert_eq!(m.status, MigrateStatus::Refused, "{:?}", m.diagnostics);
    assert_eq!(codes(&m.diagnostics), ["LIMIT.header-bytes"]);
    assert!(m.refused_by_limit());
    assert!(m.output.is_none());
}

#[test]
fn lines_among_the_header_lines_count_against_header_bytes() {
    let mut text = String::new();
    let stamped = String::from_utf8(fasta_of(&fhr21())).unwrap();
    let (first, rest) = stamped.split_once('\n').unwrap();
    text.push_str(first);
    text.push('\n');
    for _ in 0..50 {
        text.push_str("; a comment line among the header lines\n");
    }
    text.push_str(rest);
    let report = verify_bytes(&engine(), Container::Fasta, text.as_bytes());
    let c = report.checksum.unwrap();
    let input = text
        .replace(&c.stated.unwrap(), &c.computed.unwrap())
        .into_bytes();
    let header = engine()
        .strip_bytes(Container::Fasta, &input)
        .unwrap()
        .1
        .header_bytes;
    let tight = EngineBuilder::new()
        .limit(LimitKind::HeaderBytes, header + 200)
        .build()
        .unwrap();
    assert!(verify_bytes(&tight, Container::Fasta, &input).is_valid());
    let m = migrate(&tight, Container::Fasta, &input, &MigrateOptions::default());
    assert_eq!(codes(&m.diagnostics), ["LIMIT.header-bytes"]);
    assert!(m.refused_by_limit());
    let raised = EngineBuilder::new()
        .limit(LimitKind::HeaderBytes, header + 4000)
        .build()
        .unwrap();
    let m = migrate(
        &raised,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    assert_migrated(&raised, Container::Fasta, &input, &m);
}

// ---- The stream form ----

fn run_stream(
    engine: &Engine,
    container: Container,
    input: &[u8],
    hash_chunk: usize,
    write_chunk: usize,
    budget: usize,
) -> (Migration, Vec<u8>) {
    let mut stream = engine
        .migrate_stream(container, MigrateOptions::default())
        .unwrap()
        .with_output_budget(budget);
    for piece in input.chunks(hash_chunk) {
        stream.hash(piece).unwrap();
    }
    match stream.end_hash().unwrap() {
        MigratePhase::Done(m) => (*m, Vec::new()),
        MigratePhase::Write { .. } => {
            let mut out = Vec::new();
            for piece in input.chunks(write_chunk) {
                let mut rest = piece;
                while !rest.is_empty() {
                    let n = stream.write(rest, &mut out).unwrap();
                    assert!(n > 0);
                    rest = &rest[n..];
                }
            }
            let m = stream.finish(&mut out).unwrap();
            (m, out)
        }
    }
}

#[test]
fn the_stream_gives_migrate_bytes_output_however_split() {
    let engine = engine();
    let mut record = fhr21();
    set(&mut record, "/documentation", s("a > b"));
    let sequence: Vec<u8> = (0..3000)
        .flat_map(|i| format!(">c{i}\nACGTACGTACGT\n").into_bytes())
        .collect();
    let input = stamped(&record, Container::Fasta, &sequence);
    let bytes = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    let expected = bytes.output.clone().unwrap();
    for (hash, write, budget) in [
        (1, 7, 1),
        (7, 1, 64 << 10),
        (64 << 10, 64 << 10, 1),
        (input.len(), input.len(), 64 << 10),
    ] {
        let (m, out) = run_stream(&engine, Container::Fasta, &input, hash, write, budget);
        assert_eq!(out, expected, "{hash} {write} {budget}");
        assert_eq!(m.to_json(&engine), bytes.to_json(&engine));
    }
    // Gzip pushed in pieces.
    let packed = gzip(&input);
    let (m, out) = run_stream(&engine, Container::Fasta, &packed, 1000, 333, 4096);
    assert_eq!(out, expected);
    assert_eq!(m.compression, Some(Compression::Gzip));
}

#[test]
fn a_second_pass_that_differs_is_input_changed() {
    let engine = engine();
    let input = fasta_of(&fhr21());
    let mut stream = engine
        .migrate_stream(Container::Fasta, MigrateOptions::default())
        .unwrap();
    stream.hash(&input).unwrap();
    assert!(matches!(
        stream.end_hash().unwrap(),
        MigratePhase::Write { .. }
    ));
    let changed = String::from_utf8(input).unwrap().replace("ACGT", "ACGA");
    let mut out = Vec::new();
    let mut rest = changed.as_bytes();
    while !rest.is_empty() {
        let n = stream.write(rest, &mut out).unwrap();
        rest = &rest[n..];
    }
    let m = stream.finish(&mut out).unwrap();
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(codes(&m.diagnostics), ["MIGRATE.input-changed"]);
    assert!(m.ledger_entry.is_none() && m.checksum_after.is_none());
    // The stream is finished.
    assert!(stream.finish(&mut out).is_err());
}

/// T054a item 28 (David, 2026-12-23): a change to the header lines alone
/// between the passes is detected and refused, separately from a changed
/// payload (above): pass 2 compares the whole input, not only the stripped
/// stream.
#[test]
fn a_header_only_change_between_the_passes_is_input_changed() {
    let engine = engine();
    let input = fasta_of(&fhr21());
    let text = String::from_utf8(input.clone()).unwrap();
    // The same length, on a header line only; the payload is untouched.
    let changed = text.replace("genome: Synthetic genome", "genome: Synthetic genomf");
    assert_ne!(changed, text);
    assert_eq!(
        strip(Container::Fasta, changed.as_bytes()),
        strip(Container::Fasta, &input)
    );
    let mut stream = engine
        .migrate_stream(Container::Fasta, MigrateOptions::default())
        .unwrap();
    stream.hash(&input).unwrap();
    assert!(matches!(
        stream.end_hash().unwrap(),
        MigratePhase::Write { .. }
    ));
    let mut out = Vec::new();
    let mut rest = changed.as_bytes();
    while !rest.is_empty() {
        let n = stream.write(rest, &mut out).unwrap();
        rest = &rest[n..];
    }
    let m = stream.finish(&mut out).unwrap();
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(codes(&m.diagnostics), ["MIGRATE.input-changed"]);
    assert!(m.ledger_entry.is_none() && m.checksum_after.is_none());
    // The path form too.
    let dir = scratch("header-changed");
    let path = dir.join("in.fa");
    std::fs::write(&path, &input).unwrap();
    let out = dir.join("out.fa");
    let mut paths = MigratePaths::new(&path);
    paths.output = Some(out.clone());
    super::file::tests_hook::change_between_passes(&path, changed.into_bytes());
    let pending = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap();
    assert_eq!(
        codes(&pending.migration.diagnostics),
        ["MIGRATE.input-changed"]
    );
    pending.commit().unwrap();
    assert!(!out.exists() && strays(&dir).is_empty());
}

/// Pass 1 fed `first`, pass 2 `second`, through the stream form.
fn two_feeds(engine: &Engine, container: Container, first: &[u8], second: &[u8]) -> Migration {
    let mut stream = engine
        .migrate_stream(container, MigrateOptions::default())
        .unwrap();
    stream.hash(first).unwrap();
    assert!(matches!(
        stream.end_hash().unwrap(),
        MigratePhase::Write { .. }
    ));
    let mut out = Vec::new();
    let mut rest = second;
    while !rest.is_empty() {
        let n = stream.write(rest, &mut out).unwrap();
        rest = &rest[n..];
    }
    stream.finish(&mut out).unwrap()
}

/// T054a item 28, after review: the whole-input digest is of the raw bytes
/// as fed, so a header-only change is caught under gzip and BGZF, a change
/// of length on a header line and a GFF3 header line are caught (the GFF3
/// lead too, though the stripped stream holds it),
/// and the same input under another compression in pass 2 is a change too.
#[test]
fn header_only_changes_are_caught_in_every_form() {
    let engine = engine();
    let input = fasta_of(&fhr21());
    let text = String::from_utf8(input.clone()).unwrap();
    let same_length = text
        .replace("genome: Synthetic genome", "genome: Synthetic genomf")
        .into_bytes();
    let longer = text
        .replace("genome: Synthetic genome", "genome: Synthetic genome two")
        .into_bytes();
    assert_ne!(longer.len(), input.len());
    for changed in [&same_length, &longer] {
        assert_eq!(
            strip(Container::Fasta, changed),
            strip(Container::Fasta, &input)
        );
    }
    let refused = |m: &Migration, what: &str| {
        assert_eq!(m.status, MigrateStatus::Refused, "{what}");
        assert_eq!(codes(&m.diagnostics), ["MIGRATE.input-changed"], "{what}");
        assert!(
            m.ledger_entry.is_none() && m.checksum_after.is_none(),
            "{what}"
        );
    };
    refused(
        &two_feeds(&engine, Container::Fasta, &input, &longer),
        "a longer header line",
    );
    for (pack, name) in [(gzip as fn(&[u8]) -> Vec<u8>, "gzip"), (bgzf, "BGZF")] {
        for changed in [&same_length, &longer] {
            refused(
                &two_feeds(&engine, Container::Fasta, &pack(&input), &pack(changed)),
                name,
            );
        }
        // The same records under another compression in pass 2.
        refused(
            &two_feeds(&engine, Container::Fasta, &pack(&input), &input),
            name,
        );
        // The same packed bytes: migrated, as the plain input.
        let m = two_feeds(&engine, Container::Fasta, &pack(&input), &pack(&input));
        assert_eq!(m.status, MigrateStatus::Migrated, "{name}");
    }
    // GFF3: a change to the lead line before the header lines. The lead is
    // in the stripped stream, so the stripped-stream digest catches this
    // one as well; it pins that the lead is compared at all.
    let gff3 = gff3_with_directives(0);
    let gff3_text = String::from_utf8(gff3.clone()).unwrap();
    let lead_end = gff3_text.find("#~").unwrap();
    assert!(lead_end > 0, "a GFF3 lead: {gff3_text}");
    let mut changed = gff3_text[..lead_end].replace("3", "3.1.26");
    changed.push_str(&gff3_text[lead_end..]);
    assert_ne!(changed, gff3_text);
    refused(
        &two_feeds(&engine, Container::Gff3, &gff3, changed.as_bytes()),
        "a GFF3 lead line",
    );
    // GFF3: a header line alone, outside the stripped stream: only the
    // whole-input digest sees it.
    let changed = gff3_text.replace("Synthetic annotation", "Synthetic annotatioo");
    assert_ne!(changed, gff3_text);
    assert_eq!(
        strip(Container::Gff3, changed.as_bytes()),
        strip(Container::Gff3, &gff3)
    );
    refused(
        &two_feeds(&engine, Container::Gff3, &gff3, changed.as_bytes()),
        "a GFF3 header line",
    );
}

/// T054a item 26 (David, 2026-12-23): `comment-removed` gives the physical
/// file line (LF, CRLF and a lone CR each end a line; U+0085, U+2028 and
/// U+2029 are content), and `marker-escaped` counts markers in member
/// names as well as values.
#[test]
fn comment_lines_are_file_lines_and_member_names_count_markers() {
    let engine = engine();
    for eol in ["\n", "\r\n", "\r"] {
        let lines = [
            format!("schema: {RAW_MAIN}"),
            "schemaVersion: '2.1'".into(),
            "genome: Synthetic genome".into(),
            "taxon: {name: Homo sapiens, uri: 'https://identifiers.org/taxonomy:9606'}".into(),
            "version: 1.0.0".into(),
            "metadataAuthor: [{name: A. Person}]".into(),
            "assemblyAuthor: [{name: A. Person}]".into(),
            "dateCreated: '2026-12-20'".into(),
            "masking: not-masked".into(),
            "x-a: {'k>e': 'v@w'}".into(),
            "# a comment".into(),
            format!("checksum: {PLACEHOLDER}"),
        ];
        // A lead comment line first: the comment is on file line 12.
        // (U+0085, U+2028 and U+2029 cannot be on a header line, R6; that
        // they are content is the side scan's test, style.rs.)
        let mut text = format!("; lead{eol}");
        for line in &lines {
            text.push_str(";~");
            text.push_str(line);
            text.push_str(eol);
        }
        text.push_str(">c1");
        text.push_str(eol);
        text.push_str("ACGT");
        text.push_str(eol);
        let report = engine
            .verify_bytes(Operation::Verify, Container::Fasta, text.as_bytes())
            .unwrap();
        let computed = report.checksum.unwrap().computed.unwrap();
        let input = text.replace(PLACEHOLDER, &computed).into_bytes();
        let m = migrate(
            &engine,
            Container::Fasta,
            &input,
            &MigrateOptions::default(),
        );
        assert_eq!(
            m.status,
            MigrateStatus::Migrated,
            "{eol:?}: {:?}",
            m.diagnostics
        );
        let comment = m
            .changes
            .iter()
            .find(|c| c.kind == ChangeKind::CommentRemoved)
            .unwrap();
        assert_eq!(
            (comment.line, comment.text.as_deref()),
            (Some(12), Some("# a comment")),
            "{eol:?}"
        );
        let marker = m
            .changes
            .iter()
            .find(|c| c.kind == ChangeKind::MarkerEscaped)
            .unwrap();
        assert_eq!(
            (marker.pointer.as_deref(), marker.count),
            (Some("/x-a/k>e"), Some(2)),
            "{eol:?}"
        );
    }
}

/// T054a item 21 (David, 2026-12-23): when the working record has needs and
/// the written header would also be over `header_bytes`, the result is
/// `needs-input`: the header is not final until the needs are resolved.
/// The written-header limit is checked once the result would otherwise be
/// `migrated`.
#[test]
fn needs_win_over_the_written_header_limit() {
    let lines = [
        format!("schema: {RAW_MAIN}"),
        "schemaVersion: '2.1'".into(),
        "genome: Synthetic genome".into(),
        "taxon: {name: Homo sapiens, uri: 'https://identifiers.org/taxonomy:9606'}".into(),
        "version: 1.0.0".into(),
        "metadataAuthor: [{name: A. Person}]".into(),
        "assemblyAuthor: [{name: A. Person}]".into(),
        "dateCreated: '2026-12-20'".into(),
        "masking: not-masked".into(),
        format!("documentation: 'x{}'", ">".repeat(200)),
        format!("checksum: {PLACEHOLDER}"),
    ];
    let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
    let input = hand_made(Container::Fasta, "", &refs, ">c1\nACGT\n");
    let header = engine()
        .strip_bytes(Container::Fasta, &input)
        .unwrap()
        .1
        .header_bytes;
    let tight = EngineBuilder::new()
        .limit(LimitKind::HeaderBytes, header + 100)
        .build()
        .unwrap();
    let options = MigrateOptions {
        operations: parse_patch(&tight, br#"[{"op":"remove","path":"/taxon/uri"}]"#).unwrap(),
        ..MigrateOptions::default()
    };
    let m = migrate(&tight, Container::Fasta, &input, &options);
    assert_eq!(m.status, MigrateStatus::NeedsInput, "{:?}", m.diagnostics);
    assert!(!m.refused_by_limit());
    assert_eq!(
        m.needs
            .iter()
            .map(|n| (n.pointer.as_str(), n.reason.as_str()))
            .collect::<Vec<_>>(),
        [("/taxon/uri", "taxon-uri-missing")]
    );
    // Resolved, the same input is refused by the limit (as above).
    let m = migrate(&tight, Container::Fasta, &input, &MigrateOptions::default());
    assert_eq!(codes(&m.diagnostics), ["LIMIT.header-bytes"]);
}

// ---- The path form ----

/// A scratch directory, deleted when dropped (a failed test too).
struct Scratch(std::path::PathBuf);

impl std::ops::Deref for Scratch {
    type Target = std::path::Path;
    fn deref(&self) -> &std::path::Path {
        &self.0
    }
}

impl AsRef<std::path::Path> for Scratch {
    fn as_ref(&self) -> &std::path::Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // A read-only subdirectory left by a failed test is made writable.
        #[cfg(unix)]
        if let Ok(entries) = std::fs::read_dir(&self.0) {
            use std::os::unix::fs::PermissionsExt;
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|t| t.is_dir()) {
                    let _ = std::fs::set_permissions(
                        entry.path(),
                        std::fs::Permissions::from_mode(0o755),
                    );
                }
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(name: &str) -> Scratch {
    let dir = std::env::temp_dir().join(format!("fh-migrate-p9-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Scratch(dir)
}

fn strays(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".fhmigrate-"))
        .collect()
}

#[test]
fn migrate_path_writes_only_on_commit() {
    let engine = engine();
    let dir = scratch("commit");
    let input = dir.join("in.fa");
    std::fs::write(&input, fasta_of(&fhr21())).unwrap();
    let out = dir.join("out.fa");
    let mut paths = MigratePaths::new(&input);
    paths.output = Some(out.clone());
    let expected = migrate(
        &engine,
        Container::Fasta,
        &std::fs::read(&input).unwrap(),
        &MigrateOptions::default(),
    );
    // Dropped without commit: nothing.
    let pending = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap();
    assert_eq!(pending.migration.status, MigrateStatus::Migrated);
    assert!(!out.exists());
    assert_eq!(strays(&dir).len(), 1);
    drop(pending);
    assert!(!out.exists() && strays(&dir).is_empty());
    // Committed: the bytes of migrate_bytes.
    let m = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(
        std::fs::read(&out).unwrap(),
        expected.output.clone().unwrap()
    );
    assert!(m.output.is_none());
    assert_eq!(m.to_json(&engine), {
        let mut e = expected.clone();
        e.output = None;
        e.to_json(&engine)
    });
    assert!(strays(&dir).is_empty());
    // A needs-input result commits nothing.
    let mut record = fhr21();
    set(&mut record, "/metadataAuthor", json("[]"));
    std::fs::write(&input, fasta_of(&record)).unwrap();
    std::fs::remove_file(&out).unwrap();
    let m = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(m.status, MigrateStatus::NeedsInput);
    assert!(!out.exists() && strays(&dir).is_empty());
}

#[test]
fn migrate_path_options_and_paths() {
    let engine = engine();
    let dir = scratch("options");
    let input = dir.join("in.fa");
    std::fs::write(&input, fasta_of(&fhr21())).unwrap();
    let mut paths = MigratePaths::new(&input);
    // No output without check_only, and an output with it.
    let e = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::BadOptions));
    let check = MigrateOptions {
        check_only: true,
        ..MigrateOptions::default()
    };
    let m = engine
        .migrate_path(Container::Fasta, &paths, &check)
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(m.status, MigrateStatus::Migrated);
    assert!(m.checksum_after.is_some());
    paths.output = Some(dir.join("out.fa"));
    let e = engine
        .migrate_path(Container::Fasta, &paths, &check)
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::BadOptions));
    // The output is the input.
    paths.output = Some(input.clone());
    let e = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::SameFile));
}

#[test]
fn an_input_that_changes_between_the_passes_is_refused() {
    let engine = engine();
    let dir = scratch("changed");
    let input = dir.join("in.fa");
    let bytes = fasta_of(&fhr21());
    std::fs::write(&input, &bytes).unwrap();
    let out = dir.join("out.fa");
    let mut paths = MigratePaths::new(&input);
    paths.output = Some(out.clone());
    let changed = String::from_utf8(bytes).unwrap().replace("ACGT", "ACGA");
    super::file::tests_hook::change_between_passes(&input, changed.into_bytes());
    let pending = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap();
    assert_eq!(pending.migration.status, MigrateStatus::Refused);
    assert_eq!(
        codes(&pending.migration.diagnostics),
        ["MIGRATE.input-changed"]
    );
    pending.commit().unwrap();
    assert!(!out.exists() && strays(&dir).is_empty());
}

#[cfg(unix)]
#[test]
fn a_symbolic_link_output_has_its_target_replaced() {
    let engine = engine();
    let dir = scratch("symlink");
    let input = dir.join("in.fa");
    std::fs::write(&input, fasta_of(&fhr21())).unwrap();
    let real = dir.join("real.fa");
    std::fs::write(&real, b"before").unwrap();
    let link = dir.join("link.fa");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let mut paths = MigratePaths::new(&input);
    paths.output = Some(link.clone());
    let m = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(m.status, MigrateStatus::Migrated);
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    let expected = migrate(
        &engine,
        Container::Fasta,
        &std::fs::read(&input).unwrap(),
        &MigrateOptions::default(),
    );
    assert_eq!(std::fs::read(&real).unwrap(), expected.output.unwrap());
    // A directory as the output is refused before anything is written.
    paths.output = Some(dir.to_path_buf());
    let e = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::BadOptions), "{e}");
}

/// An input that is a directory is the usage error `bad-options` (exit 2),
/// not an engine error, and nothing is written.
#[test]
fn a_directory_input_is_bad_options() {
    let engine = engine();
    let dir = scratch("dir-input");
    let out = dir.join("out.fa");
    let mut paths = MigratePaths::new(dir.to_path_buf());
    paths.output = Some(out.clone());
    let e = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::BadOptions), "{e}");
    assert!(e.engine_error().is_none());
    let document: serde_json::Value = serde_json::from_str(&e.to_json(&engine)).unwrap();
    assert_eq!(document["status"], "usage-error");
    assert_eq!(document["error"]["kind"], "usage");
    assert!(!out.exists());
}

/// A directory input that cannot be opened (as Windows refuses to open any
/// directory as a file: access denied) is still `bad-options`, not an I/O
/// error. Here a directory without permissions (unless the tests run as
/// root, where it opens and the check after opening decides).
#[cfg(unix)]
#[test]
fn a_directory_input_that_cannot_be_opened_is_bad_options() {
    use std::os::unix::fs::PermissionsExt;
    let engine = engine();
    let dir = scratch("dir-input-closed");
    let input = dir.join("closed");
    std::fs::create_dir(&input).unwrap();
    std::fs::set_permissions(&input, std::fs::Permissions::from_mode(0o000)).unwrap();
    let mut paths = MigratePaths::new(input.clone());
    paths.output = Some(dir.join("out.fa"));
    let result = engine.migrate_path(Container::Fasta, &paths, &MigrateOptions::default());
    std::fs::set_permissions(&input, std::fs::Permissions::from_mode(0o755)).unwrap();
    let e = result.unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::BadOptions), "{e}");
    assert!(e.to_string().contains("is a directory"), "{e}");
}

/// An engine invalid argument becomes `bad-options`.
#[test]
fn an_engine_invalid_argument_is_bad_options() {
    let e = MigrateError::from(EngineError::InvalidArgument {
        message: "x: replaced during the call".into(),
    });
    assert_eq!(e.usage_code(), Some(UsageCode::BadOptions));
    assert!(e.engine_error().is_none());
}

#[test]
fn current_files_are_unchanged_with_their_identity_entry() {
    let engine = engine();
    let current = fasta_of(&fhr30());
    let transcripts = fasta_of(&fht10(PLACEHOLDER));
    for input in [&current, &transcripts] {
        let m = migrate(&engine, Container::Fasta, input, &MigrateOptions::default());
        assert_eq!(m.status, MigrateStatus::Unchanged, "{:?}", m.diagnostics);
        assert!(m.output.is_none());
        let entry = m.ledger_entry.unwrap();
        assert_eq!(entry.old, entry.new);
    }
    // A no-op set stays unchanged; a changing one is already-current.
    let noop = with_edits(vec![Edit::parse_set("/genome=Synthetic genome").unwrap()]);
    let m = migrate(&engine, Container::Fasta, &current, &noop);
    assert_eq!(m.status, MigrateStatus::Unchanged);
    let e = engine
        .migrate_bytes(
            Container::Fasta,
            &current,
            &with_edits(vec![Edit::parse_set("/genome=Other").unwrap()]),
        )
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::AlreadyCurrent));
}

#[cfg(unix)]
#[test]
fn a_read_only_directory_is_an_io_error_and_the_output_is_untouched() {
    use std::os::unix::fs::PermissionsExt;
    let engine = engine();
    let dir = scratch("readonly");
    let input = dir.join("in.fa");
    std::fs::write(&input, fasta_of(&fhr21())).unwrap();
    let locked = dir.join("locked");
    std::fs::create_dir(&locked).unwrap();
    let out = locked.join("out.fa");
    std::fs::write(&out, b"before").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let mut paths = MigratePaths::new(&input);
    paths.output = Some(out.clone());
    let result = engine.migrate_path(Container::Fasta, &paths, &MigrateOptions::default());
    // Root can write anywhere; the check means nothing then.
    let root = std::fs::write(locked.join("probe"), b"").is_ok();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    if !root {
        let e = result.unwrap_err();
        assert!(
            matches!(e.engine_error(), Some(EngineError::Io { .. })),
            "{e}"
        );
        assert_eq!(std::fs::read(&out).unwrap(), b"before");
    }
}

// ---- Usage errors keep their place; operations on files ----

#[test]
fn operations_on_a_file_and_their_errors() {
    let engine = engine();
    let mut record = fhr21();
    set(&mut record, "/metadataAuthor", json("[]"));
    let input = fasta_of(&record);
    let m = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    assert_eq!(m.status, MigrateStatus::NeedsInput);
    assert!(m.output.is_none() && m.ledger_entry.is_none());
    let m = migrate(
        &engine,
        Container::Fasta,
        &input,
        &with_ops(
            r#"[{"op":"add","path":"/metadataAuthor/-","value":{"name":"Genome Centre","nameType":"Organizational"}}]"#,
        ),
    );
    let output = assert_migrated(&engine, Container::Fasta, &input, &m);
    assert_eq!(kinds(&m)[0], "operation");
    assert_eq!(m.operations_applied, 1);
    // `/checksum` is reserved for a file input; a pointer that does not
    // resolve is a usage error whose document names the source.
    let e = engine
        .migrate_bytes(
            Container::Fasta,
            &input,
            &with_ops(r#"[{"op":"replace","path":"/checksum","value":"x"}]"#),
        )
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::ReservedPointer));
    let e = engine
        .migrate_bytes(
            Container::Fasta,
            &input,
            &with_ops(r#"[{"op":"remove","path":"/nothing"}]"#),
        )
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::PointerNotFound));
    let doc: serde_json::Value = serde_json::from_str(&e.to_json(&engine)).unwrap();
    assert_eq!(doc["source"]["schema_version"], "2.1");
    // Rerunning the append on the output: never a no-op (M15.2).
    let e = engine
        .migrate_bytes(
            Container::Fasta,
            &output,
            &with_ops(r#"[{"op":"add","path":"/metadataAuthor/-","value":{"name":"Genome Centre","nameType":"Organizational"}}]"#),
        )
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::AlreadyCurrent));
    let target = migrate(
        &engine,
        Container::Fasta,
        &output,
        &MigrateOptions::default(),
    );
    assert_eq!(target.target.unwrap().schema.as_deref(), Some(TARGET));
}

// ---- Review of P9: held lines, Wasm room, paths, streams ----

/// `text` with its stated root checksum replaced by the computed one.
fn restamped(container: Container, text: &str) -> Vec<u8> {
    let report = verify_bytes(&engine(), container, text.as_bytes());
    let c = report.checksum.unwrap();
    text.replace(&c.stated.unwrap(), &c.computed.unwrap())
        .into_bytes()
}

fn tight(extra: u64, input: &[u8], container: Container) -> Engine {
    let header = engine()
        .strip_bytes(container, input)
        .unwrap()
        .1
        .header_bytes;
    EngineBuilder::new()
        .limit(LimitKind::HeaderBytes, header + extra)
        .build()
        .unwrap()
}

/// An FHGFF3 1.2 file whose header lines are followed by `directives`
/// `##sequence-region` lines, then one feature.
fn gff3_with_directives(directives: usize) -> Vec<u8> {
    let mut body = String::from("##gff-version 3\n");
    for i in 0..directives {
        body.push_str(&format!("##sequence-region ctg{i} 1 1000000\n"));
    }
    body.push_str("ctg1\t.\tgene\t1\t4\t.\t+\t.\tID=g1\n");
    stamped(&fhgff3_12(), Container::Gff3, body.as_bytes())
}

#[test]
fn gff3_directives_after_the_header_lines_are_not_held() {
    // M5.3, M12: directives after the last header line stay where they
    // are; only lines before or among the header lines count against
    // `header_bytes`. Here the directives are far over it.
    let input = gff3_with_directives(2000);
    let engine = tight(1000, &input, Container::Gff3);
    let m = migrate(&engine, Container::Gff3, &input, &MigrateOptions::default());
    let output = assert_migrated(&engine, Container::Gff3, &input, &m);
    assert!(output.starts_with(b"##gff-version 3\n#~"));
    // Gzip too, and pushed in small pieces.
    let packed = gzip(&input);
    let z = migrate(
        &engine,
        Container::Gff3,
        &packed,
        &MigrateOptions::default(),
    );
    assert_eq!(z.output.as_deref(), Some(&output[..]));
    let (s, out) = run_stream(&engine, Container::Gff3, &packed, 97, 31, 1);
    assert_eq!(out, output);
    assert_eq!(s.status, MigrateStatus::Migrated);
    // The same for a FASTA with comment lines after its header lines.
    let fasta = String::from_utf8(fasta_of(&fhr21())).unwrap();
    let (header, records) = fasta.split_at(fasta.find(">c1").unwrap());
    let text = format!(
        "{header}{}{records}",
        "; a comment after the header\n".repeat(500)
    );
    let input = restamped(Container::Fasta, &text);
    let engine = tight(200, &input, Container::Fasta);
    let m = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    assert_migrated(&engine, Container::Fasta, &input, &m);
}

#[test]
fn gff3_directives_among_the_header_lines_over_the_limit_are_refused() {
    // A header line after directives over the limit: those directives
    // are among the header lines, and held (LIMIT.header-bytes, exit 4).
    let text = String::from_utf8(gff3_with_directives(0)).unwrap();
    let mut lines: Vec<&str> = text.lines().collect();
    let directives = "##sequence-region ctg 1 1000000\n".repeat(2000);
    let last_header = lines.iter().rposition(|l| l.starts_with("#~")).unwrap();
    let moved = lines.remove(last_header);
    let at = lines.iter().position(|l| l.starts_with("ctg1")).unwrap();
    lines.insert(at, moved);
    let mut rebuilt = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i == at {
            rebuilt.push_str(&directives);
        }
        rebuilt.push_str(line);
        rebuilt.push('\n');
    }
    // The checksum line moved after the directives.
    let input = restamped(Container::Gff3, &rebuilt);
    let header = engine()
        .strip_bytes(Container::Gff3, &input)
        .unwrap()
        .1
        .header_bytes;
    let engine = tight(1000, &input, Container::Gff3);
    assert!(verify_bytes(&engine, Container::Gff3, &input).is_valid());
    let m = migrate(&engine, Container::Gff3, &input, &MigrateOptions::default());
    assert_eq!(codes(&m.diagnostics), ["LIMIT.header-bytes"]);
    assert!(m.refused_by_limit());
    // Raised to hold them: migrated, the directives after the new header.
    let raised = EngineBuilder::new()
        .limit(
            LimitKind::HeaderBytes,
            header + directives.len() as u64 + 1000,
        )
        .build()
        .unwrap();
    let m = migrate(&raised, Container::Gff3, &input, &MigrateOptions::default());
    assert_migrated(&raised, Container::Gff3, &input, &m);
    // Gzip: the inflated directives reach the limit, not OutOfMemory.
    let packed = gzip(&input);
    let m = migrate(
        &engine,
        Container::Gff3,
        &packed,
        &MigrateOptions::default(),
    );
    assert_eq!(codes(&m.diagnostics), ["LIMIT.header-bytes"]);
}

#[test]
fn gzip_comment_lines_among_the_header_lines_reach_the_limit_not_memory() {
    // Megabytes of comment lines between two header lines, gzip-packed
    // into a few kilobytes: the held lines stop at the limit (M12).
    let fasta = String::from_utf8(fasta_of(&fhr21())).unwrap();
    let (first, rest) = fasta.split_once('\n').unwrap();
    let text = format!("{first}\n{}{rest}", ";\n".repeat(3 << 20));
    let input = restamped(Container::Fasta, &text);
    let packed = gzip(&input);
    assert!(packed.len() < 64 << 10);
    let engine = tight(200, &input, Container::Fasta);
    let m = migrate(
        &engine,
        Container::Fasta,
        &packed,
        &MigrateOptions::default(),
    );
    assert_eq!(codes(&m.diagnostics), ["LIMIT.header-bytes"]);
    assert!(m.refused_by_limit());
    // T054a item 21: the held lines are a hard resource limit, so they
    // refuse a record with needs too (unlike the written-header limit)...
    let options = MigrateOptions {
        operations: parse_patch(&engine, br#"[{"op":"remove","path":"/taxon/uri"}]"#).unwrap(),
        ..MigrateOptions::default()
    };
    let m = migrate(&engine, Container::Fasta, &packed, &options);
    assert_eq!(m.status, MigrateStatus::Refused, "{:?}", m.needs);
    assert_eq!(codes(&m.diagnostics), ["LIMIT.header-bytes"]);
    assert!(m.needs.is_empty());
    assert!(m.refused_by_limit());
    // ... and win over an operation that would be a usage error.
    let options = MigrateOptions {
        operations: parse_patch(&engine, br#"[{"op":"remove","path":"/no-such-field"}]"#).unwrap(),
        ..MigrateOptions::default()
    };
    let usage = migrate(&engine, Container::Fasta, &packed, &options);
    assert_eq!(codes(&usage.diagnostics), ["LIMIT.header-bytes"]);
    assert!(usage.refused_by_limit());
    // The result is filled as any other (review N1): checksum, source
    // warnings and target as with default options.
    let plain = migrate(
        &engine,
        Container::Fasta,
        &packed,
        &MigrateOptions::default(),
    );
    assert!(plain.checksum_before.is_some() && plain.checksum_verified);
    assert!(plain.target.is_some());
    for m in [&usage, &plain] {
        assert_eq!(m.checksum_before, plain.checksum_before);
        assert!(m.checksum_verified);
        assert_eq!(m.target, plain.target);
        assert_eq!(codes(&m.source_warnings), codes(&plain.source_warnings));
        assert_eq!(m.source, plain.source);
    }
    let doc: serde_json::Value = serde_json::from_str(&usage.to_json(&engine)).unwrap();
    assert_eq!(doc["checksum"]["verified"], true);
    assert!(doc["checksum"]["before"].is_string() && doc["target"].is_object());
    // An already-current record (M3.3, step 4) is refused by the limit
    // too, with no identity ledger entry: the limit is decided before M3.3.
    let fasta = String::from_utf8(fasta_of(&fhr30())).unwrap();
    let (first, rest) = fasta.split_once('\n').unwrap();
    let text = format!("{first}\n{}{rest}", ";\n".repeat(3 << 20));
    let input = restamped(Container::Fasta, &text);
    // The record is already current: without the comment lines it is
    // unchanged, with its identity entry.
    let m = migrate(
        &engine,
        Container::Fasta,
        fasta.as_bytes(),
        &MigrateOptions::default(),
    );
    assert_eq!(m.status, MigrateStatus::Unchanged, "{:?}", m.diagnostics);
    assert!(m.ledger_entry.is_some());
    let engine = tight(200, &input, Container::Fasta);
    let m = migrate(
        &engine,
        Container::Fasta,
        &gzip(&input),
        &MigrateOptions::default(),
    );
    assert_eq!(m.status, MigrateStatus::Refused, "{:?}", m.diagnostics);
    assert_eq!(codes(&m.diagnostics), ["LIMIT.header-bytes"]);
    assert!(m.refused_by_limit());
    assert!(m.ledger_entry.is_none());
}

/// The held-lines limit against what M3.1 decides before it (review N2,
/// N3): a step-2 usage error is returned whatever the size of the held
/// lines, and an M4 refusal of a tampered file stays the M4 refusal
/// (exit 1), not `LIMIT.header-bytes`.
#[test]
fn step_2_and_m4_come_before_the_held_lines_limit() {
    let fasta = String::from_utf8(fasta_of(&fhr21())).unwrap();
    let (first, rest) = fasta.split_once('\n').unwrap();
    let comment = "; a comment line among the header lines\n";
    // Far over (6 MiB, gzip) and just over (100 bytes).
    let big = restamped(
        Container::Fasta,
        &format!("{first}\n{}{rest}", ";\n".repeat(3 << 20)),
    );
    let small = restamped(
        Container::Fasta,
        &format!("{first}\n{}{rest}", comment.repeat(10)),
    );
    let small_engine = tight(10 * comment.len() as u64 - 100, &small, Container::Fasta);
    let cases = [
        (
            "6 MiB",
            tight(200, &big, Container::Fasta),
            gzip(&big),
            big.clone(),
        ),
        ("100 bytes", small_engine, small.clone(), small.clone()),
    ];
    let reserved = with_edits(vec![Edit::parse_set(&format!("/checksum={A}")).unwrap()]);
    for (size, engine, input, plain) in &cases {
        // The limit applies at this size.
        let m = migrate(engine, Container::Fasta, input, &MigrateOptions::default());
        assert_eq!(codes(&m.diagnostics), ["LIMIT.header-bytes"], "{size}");
        // Step 2: reserved-pointer.
        let e = engine
            .migrate_bytes(Container::Fasta, input, &reserved)
            .unwrap_err();
        assert_eq!(
            e.usage_code(),
            Some(UsageCode::ReservedPointer),
            "{size}: {e}"
        );
        // Step 2: no-target (a profile without the target, same limit).
        let header_bytes = engine.limit(LimitKind::HeaderBytes).unwrap();
        let python = EngineBuilder::new()
            .profile("python")
            .limit(LimitKind::HeaderBytes, header_bytes)
            .build()
            .unwrap();
        let e = python
            .migrate_bytes(Container::Fasta, input, &MigrateOptions::default())
            .unwrap_err();
        assert_eq!(e.usage_code(), Some(UsageCode::NoTarget), "{size}: {e}");
        // M4: a tampered payload stays the checksum refusal.
        let text = String::from_utf8(plain.clone()).unwrap();
        let tampered = text.replace("ACGT", "ACGA");
        assert_ne!(tampered, text);
        let tampered = if input == plain {
            tampered.into_bytes()
        } else {
            gzip(tampered.as_bytes())
        };
        let m = migrate(
            engine,
            Container::Fasta,
            &tampered,
            &MigrateOptions::default(),
        );
        assert_eq!(m.status, MigrateStatus::Refused, "{size}");
        assert_eq!(
            codes(&m.diagnostics),
            ["MIGRATE.checksum-mismatch", "R3.checksum-mismatch"],
            "{size}"
        );
        assert!(!m.refused_by_limit(), "{size}");
        assert!(m.output.is_none() && m.ledger_entry.is_none());
    }
}

#[test]
fn a_reserved_pointer_under_auto_is_returned_before_the_payload() {
    // M3.1 step 2: decided from the header, before the payload is read.
    let engine = engine();
    let input = fasta_of(&fhr21());
    let at = input.windows(3).position(|w| w == b">c1").unwrap();
    let options = with_edits(vec![Edit::parse_set(&format!("/checksum={A}")).unwrap()]);
    let mut stream = engine.migrate_stream(Container::Auto, options).unwrap();
    let e = stream.hash(&input[..at + 3]).unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::ReservedPointer), "{e}");
    let doc: serde_json::Value = serde_json::from_str(&e.to_json(&engine)).unwrap();
    assert_eq!(doc["container"], "fasta");
}

#[test]
fn every_error_document_names_the_source_once_selection_ran() {
    // M9.2: an out-of-memory or internal error carries the source too.
    let engine = engine();
    let input = fasta_of(&fhr21());
    let report = verify_bytes(&engine, Container::Fasta, &input);
    let seen = Migration::read_from(&report).unwrap();
    for e in [
        MigrateError::out_of_memory("no room").with_context(&seen),
        MigrateError::engine(EngineError::Internal {
            message: "x".into(),
        })
        .with_context(&seen),
    ] {
        let doc: serde_json::Value = serde_json::from_str(&e.to_json(&engine)).unwrap();
        assert_eq!(doc["source"]["header_type"], "FHR", "{doc}");
        assert_eq!(doc["container"], "fasta");
    }
}

#[test]
fn bgzf_with_several_blocks_and_multi_member_gzip() {
    let engine = engine();
    let sequence: Vec<u8> = (0..20000)
        .flat_map(|i| format!(">c{i}\nACGTTGCA{i}\n").into_bytes())
        .collect();
    let input = stamped(&fhr21(), Container::Fasta, &sequence);
    let plain = migrate(
        &engine,
        Container::Fasta,
        &input,
        &MigrateOptions::default(),
    );
    // Real BGZF: blocks of at most 64 KiB, BSIZE set, then the EOF block.
    let mut blocks = Vec::new();
    for piece in input.chunks(60_000) {
        let mut block = bgzf(piece);
        let size = u16::try_from(block.len() - 1).unwrap();
        block[16..18].copy_from_slice(&size.to_le_bytes());
        blocks.extend_from_slice(&block);
    }
    blocks.extend_from_slice(&[
        0x1f, 0x8b, 0x08, 0x04, 0, 0, 0, 0, 0, 0xff, 0x06, 0, 0x42, 0x43, 0x02, 0, 0x1b, 0, 0x03,
        0, 0, 0, 0, 0, 0, 0, 0, 0,
    ]);
    assert!(input.len() > 3 * 60_000);
    let multi = {
        let (a, b) = input.split_at(input.len() / 3);
        let mut m = gzip(a);
        m.extend_from_slice(&gzip(b));
        m
    };
    for (packed, compression) in [(blocks, Compression::Bgzf), (multi, Compression::Gzip)] {
        let m = migrate(
            &engine,
            Container::Fasta,
            &packed,
            &MigrateOptions::default(),
        );
        assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", m.diagnostics);
        assert_eq!(m.compression, Some(compression));
        assert_eq!(m.output, plain.output);
        let (s, out) = run_stream(&engine, Container::Fasta, &packed, 4093, 65536, 1 << 20);
        assert_eq!(Some(out), plain.output);
        assert_eq!(s.to_json(&engine), m.to_json(&engine));
    }
}

#[test]
fn gzip_truncated_anywhere_is_never_migrated() {
    let engine = engine();
    let packed = gzip(&fasta_of(&fhr21()));
    for cut in [
        1,
        2,
        10,
        11,
        20,
        packed.len() / 2,
        packed.len() - 8,
        packed.len() - 1,
    ] {
        match engine.migrate_bytes(Container::Fasta, &packed[..cut], &MigrateOptions::default()) {
            Ok(m) => {
                assert_eq!(m.status, MigrateStatus::Refused, "cut {cut}");
                assert!(m.output.is_none());
            }
            Err(e) => assert!(
                e.engine_error()
                    .is_none_or(|e| !matches!(e, EngineError::Internal { .. })),
                "cut {cut}: {e}"
            ),
        }
    }
}

#[test]
fn gff3_and_crlf_streams_split_across_the_held_lines() {
    let engine = engine();
    let gff3 = gff3_with_directives(300);
    let crlf = String::from_utf8(fasta_of(&fhr21()))
        .unwrap()
        .replace('\n', "\r\n");
    let crlf = restamped(Container::Fasta, &crlf);
    for (container, input) in [(Container::Gff3, gff3), (Container::Fasta, crlf)] {
        let expected = migrate(&engine, container, &input, &MigrateOptions::default());
        assert_eq!(
            expected.status,
            MigrateStatus::Migrated,
            "{:?}",
            expected.diagnostics
        );
        for (hash, write, budget) in [(1, 1, 1), (2, 3, 5), (7, 13, 64), (333, 1, 1 << 16)] {
            let (m, out) = run_stream(&engine, container, &input, hash, write, budget);
            assert_eq!(Some(out), expected.output, "{container:?} {hash} {write}");
            assert_eq!(m.to_json(&engine), expected.to_json(&engine));
        }
    }
}

#[test]
fn metadata_streams_and_a_changed_second_read() {
    let engine = engine();
    let text = "# a comment\nschema: https://w3id.org/fair-bioheaders/fhr/v0.8.0\n";
    let mut record = fhr21();
    set(
        &mut record,
        "/schema",
        s("https://w3id.org/fair-bioheaders/fhr/v0.8.0"),
    );
    let yaml = format!(
        "{text}{}",
        crate::serialize::yaml(&record)
            .unwrap()
            .lines()
            .filter(|l| !l.starts_with("schema:"))
            .map(|l| format!("{l}\n"))
            .collect::<String>()
    );
    let input = yaml.into_bytes();
    let expected = migrate(
        &engine,
        Container::MetadataYaml,
        &input,
        &MigrateOptions::default(),
    );
    assert_eq!(
        expected.status,
        MigrateStatus::Migrated,
        "{:?}",
        expected.diagnostics
    );
    for (hash, write, budget) in [(1, 1, 1), (17, 5, 3), (input.len(), input.len(), 1 << 16)] {
        let (m, out) = run_stream(
            &engine,
            Container::MetadataYaml,
            &input,
            hash,
            write,
            budget,
        );
        assert_eq!(Some(out), expected.output);
        assert_eq!(m.to_json(&engine), expected.to_json(&engine));
    }
    // A second read that differs: refused, nothing released.
    let mut stream = engine
        .migrate_stream(Container::MetadataYaml, MigrateOptions::default())
        .unwrap();
    stream.hash(&input).unwrap();
    assert!(matches!(
        stream.end_hash().unwrap(),
        MigratePhase::Write { .. }
    ));
    let mut changed = input.clone();
    *changed.last_mut().unwrap() = b' ';
    let mut out = Vec::new();
    stream.write(&changed, &mut out).unwrap();
    let m = stream.finish(&mut out).unwrap();
    assert_eq!(codes(&m.diagnostics), ["MIGRATE.input-changed"]);
    assert!(out.is_empty());
}

#[test]
fn the_output_budget_applies_after_the_first_pass_too() {
    let engine = engine();
    let sequence: Vec<u8> = (0..30000)
        .flat_map(|i| format!(">c{i}\nACGTACGTACGT\n").into_bytes())
        .collect();
    let input = stamped(&fhr21(), Container::Fasta, &sequence);
    let mut stream = engine
        .migrate_stream(Container::Fasta, MigrateOptions::default())
        .unwrap();
    stream.hash(&input).unwrap();
    let MigratePhase::Write { output_bytes } = stream.end_hash().unwrap() else {
        panic!("migrates")
    };
    let mut stream = stream.with_output_budget(1);
    assert!(format!("{stream:?}").contains("writing"));
    let mut out = Vec::new();
    let n = stream.write(&input, &mut out).unwrap();
    assert!(n < input.len(), "a budget of one byte stops early");
    let mut rest = &input[n..];
    while !rest.is_empty() {
        let n = stream.write(rest, &mut out).unwrap();
        rest = &rest[n..];
    }
    let m = stream.finish(&mut out).unwrap();
    assert_eq!(out.len() as u64, output_bytes);
    assert_eq!(m.output_bytes, output_bytes);
}

#[cfg(any(unix, windows))]
#[test]
fn an_input_replaced_by_a_rename_between_the_passes_is_input_changed() {
    let engine = engine();
    let dir = scratch("replaced");
    let input = dir.join("in.fa");
    std::fs::write(&input, fasta_of(&fhr21())).unwrap();
    let mut paths = MigratePaths::new(&input);
    paths.output = Some(dir.join("out.fa"));
    // The same bytes: only the file is another.
    super::file::tests_hook::set(
        super::file::tests_hook::Moment::BetweenPasses,
        &input,
        super::file::tests_hook::Change::Replace(std::fs::read(&input).unwrap()),
    );
    let m = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(codes(&m.diagnostics), ["MIGRATE.input-changed"]);
    assert!(!dir.join("out.fa").exists() && strays(&dir).is_empty());
}

#[cfg(any(unix, windows))]
#[test]
fn an_output_that_becomes_the_input_is_same_file() {
    let engine = engine();
    let dir = scratch("swapped");
    let input = dir.join("in.fa");
    let original = fasta_of(&fhr21());
    std::fs::write(&input, &original).unwrap();
    let out = dir.join("out.fa");
    if !super::file::tests_hook::symlink(&input, &out) {
        return;
    }
    std::fs::remove_file(&out).unwrap();
    let mut paths = MigratePaths::new(&input);
    paths.output = Some(out.clone());
    // Swapped in between the passes: refused before anything is written.
    super::file::tests_hook::set(
        super::file::tests_hook::Moment::BetweenPasses,
        &input,
        super::file::tests_hook::Change::LinkOutputToInput,
    );
    let e = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::SameFile), "{e}");
    assert_eq!(std::fs::read(&input).unwrap(), original);
    assert!(strays(&dir).is_empty());
    // Swapped in after the passes, before commit: nothing is renamed.
    std::fs::remove_file(&out).unwrap();
    let pending = engine
        .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
        .unwrap();
    assert!(super::file::tests_hook::symlink(&input, &out));
    let e = pending.commit().unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::SameFile), "{e}");
    assert_eq!(std::fs::read(&input).unwrap(), original);
    assert!(strays(&dir).is_empty());
}

#[test]
fn a_source_failing_in_its_first_piece_under_auto_holds_no_copy() {
    // A BOM-led FASTA fails the source read in its first piece, before the
    // strip pipeline has sniffed the container: the raw copy is dropped.
    let engine = engine();
    let mut input = b"\xef\xbb\xbf".to_vec();
    input.extend_from_slice(&fasta_of(&fhr21()));
    let mut stream = engine
        .migrate_stream(Container::Auto, MigrateOptions::default())
        .unwrap();
    assert!(stream.holds_raw());
    stream.hash(&input).unwrap();
    assert!(!stream.holds_raw());
    let MigratePhase::Done(m) = stream.end_hash().unwrap() else {
        panic!("not migrated")
    };
    assert_eq!(m.status, MigrateStatus::Refused, "{:?}", m.diagnostics);
}

/// The shared file-safety cases that need a hook (specs/021
/// contracts/host-file-safety.md FS-7, FS-12); `tests/file_safety.rs` runs
/// the rest.
/// A change waits for the input it was set for, and is not lost.
#[test]
fn a_test_change_is_for_one_input_and_is_not_replaced() {
    use super::file::tests_hook;
    let engine = engine();
    let dir = scratch("hook");
    let migrate = |input: &std::path::Path, out: &str| {
        let mut paths = MigratePaths::new(input);
        paths.output = Some(dir.join(out));
        let m = engine
            .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
            .unwrap();
        codes(&m.commit().unwrap().diagnostics).contains(&"MIGRATE.input-changed")
    };
    let (one, other) = (dir.join("one.fa"), dir.join("other.fa"));
    for input in [&one, &other] {
        std::fs::write(input, fasta_of(&fhr21())).unwrap();
    }
    tests_hook::change_between_passes(&one, b">s\nACGT\n".to_vec());
    assert!(!migrate(&other, "a.fa") && !tests_hook::done());
    let second = std::panic::catch_unwind(|| {
        tests_hook::change_between_passes(&other, Vec::new());
    });
    assert!(second.is_err());
    // The first is still the one that waits.
    assert!(!migrate(&other, "b.fa") && !tests_hook::done());
    assert!(migrate(&one, "c.fa") && tests_hook::done());
}

#[path = "../../tests/file_safety_cases/mod.rs"]
#[cfg_attr(not(any(unix, windows)), allow(dead_code))]
mod file_safety_cases;

#[cfg(any(unix, windows))]
#[test]
fn every_race_case_that_holds_here_passes() {
    use super::file::tests_hook::{self, Change, Moment};
    use file_safety_cases::{Outcome, Scratch, applicable, differences, path, set_up, text, tree};
    let engine = engine();
    let source = fasta_of(&fhr21());
    let mut ran = std::collections::BTreeMap::new();
    for case in applicable(true) {
        let id = text(&case, "id");
        let scratch = Scratch::new(id);
        let dir = &scratch.0;
        set_up(dir, &case);
        let call = &case["call"];
        assert_eq!(
            (text(call, "op"), &call["migrates"]),
            ("migrate-file", &true.into())
        );
        let input = path(dir, &call["input"]);
        std::fs::write(&input, &source).unwrap();
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(path(dir, &call["output"]));
        let before = tree(dir);
        // A replacement has the same bytes: only the file is another.
        let (moment, change) = match text(&case, "hook") {
            "replace-input-after-check" => (Moment::AfterCheck, Change::Replace(source.clone())),
            "replace-input-between-passes" => {
                (Moment::BetweenPasses, Change::Replace(source.clone()))
            }
            "make-output-the-input-before-commit" => {
                (Moment::BeforeCommit, Change::LinkOutputToInput)
            }
            other => panic!("unknown hook {other}"),
        };
        tests_hook::set(moment, &input, change);
        let result = engine
            .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
            .and_then(|pending| pending.commit());
        assert!(tests_hook::done(), "{id}: the hook did not run");
        let outcome = Outcome::new(match &result {
            Ok(m) if codes(&m.diagnostics) == ["MIGRATE.input-changed"] => "input-changed".into(),
            Ok(m) => format!("the status {}", m.status),
            Err(e) if e.usage_code() == Some(UsageCode::SameFile) => "same-file".into(),
            Err(e) => e.to_string(),
        });
        let found = differences(dir, &case, &before, &outcome, None, &|_, _| false);
        assert!(ran.insert((id.to_owned(), "migrate_path"), found).is_none());
    }
    assert_eq!(ran.len(), applicable(true).len());
    file_safety_cases::judge(&ran);
}
