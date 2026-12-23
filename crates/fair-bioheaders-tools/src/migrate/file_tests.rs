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
    let again = migrate(engine, container, &output, &MigrateOptions::default());
    assert_eq!(again.status, MigrateStatus::Unchanged, "M10.3");
    assert!(again.warnings.is_empty(), "{:?}", again.warnings);
    assert!(again.output.is_none());
    let identity = again.ledger_entry.unwrap();
    assert_eq!(identity.old, identity.new);
    assert_eq!(Some(identity.new), m.checksum_after);
    output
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
fn a_ledger_round_trip_fhr_fhp_fhgff3_and_fht() {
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
    // FHT 1.0 states only FHT parents (`headerType` is the constant
    // "FHT"), so the FHT child cites the genome's checksum as an FHT one;
    // M3.3 relinks it all the same.
    let transcripts = fasta_of(&fht10(&entry.old));
    for (container, child) in [
        (Container::Fasta, &proteins),
        (Container::Gff3, &annotation),
        (Container::Fasta, &transcripts),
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
        if container == Container::Fasta && child == &transcripts {
            continue;
        }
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
    let m = migrate(
        &engine,
        Container::Fasta,
        &transcripts,
        &MigrateOptions::default(),
    );
    assert_eq!(m.status, MigrateStatus::Unchanged);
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
    input: &[u8],
    hash_chunk: usize,
    write_chunk: usize,
    budget: usize,
) -> (Migration, Vec<u8>) {
    let mut stream = engine
        .migrate_stream(Container::Fasta, MigrateOptions::default())
        .unwrap()
        .with_output_budget(budget);
    for piece in input.chunks(hash_chunk) {
        stream.hash(piece).unwrap();
    }
    match stream.end_hash().unwrap() {
        MigratePhase::Done(m) => (*m, Vec::new()),
        MigratePhase::Write => {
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
        let (m, out) = run_stream(&engine, &input, hash, write, budget);
        assert_eq!(out, expected, "{hash} {write} {budget}");
        assert_eq!(m.to_json(&engine), bytes.to_json(&engine));
    }
    // Gzip pushed in pieces.
    let packed = gzip(&input);
    let (m, out) = run_stream(&engine, &packed, 1000, 333, 4096);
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
    assert!(matches!(stream.end_hash().unwrap(), MigratePhase::Write));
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

// ---- The path form ----

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fh-migrate-p9-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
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
    let _ = std::fs::remove_dir_all(&dir);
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
    let _ = std::fs::remove_dir_all(&dir);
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
    let _ = std::fs::remove_dir_all(&dir);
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
    paths.output = Some(dir.clone());
    assert!(
        engine
            .migrate_path(Container::Fasta, &paths, &MigrateOptions::default())
            .is_err()
    );
    let _ = std::fs::remove_dir_all(&dir);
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
            matches!(e, MigrateError::Engine(EngineError::Io { .. })),
            "{e}"
        );
        assert_eq!(std::fs::read(&out).unwrap(), b"before");
    }
    let _ = std::fs::remove_dir_all(&dir);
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
