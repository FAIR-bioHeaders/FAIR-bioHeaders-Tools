// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Combine and restamp behaviour beyond the parity manifest: GFF3 leads,
//! compressed input, rejection order, restamp idempotence and the path
//! entry point's refusals. Inputs are the toolkit's committed examples.

use fair_bioheaders_tools::{CombineError, Container, Engine, Operation, Outcome};
use std::io::Write;
use std::path::{Path, PathBuf};

fn repo(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(rel)
}

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(repo(rel)).unwrap()
}

fn rejected(result: Result<fair_bioheaders_tools::Combined, CombineError>) -> String {
    match result {
        Err(CombineError::Rejected(d)) => d.code.to_owned(),
        other => panic!("expected a rejection, got {other:?}"),
    }
}

fn verifies(engine: &Engine, container: Container, bytes: &[u8]) {
    let report = engine
        .verify_bytes(Operation::Verify, container, bytes)
        .unwrap();
    assert_eq!(report.outcome, Outcome::Valid, "{:?}", report.first_error());
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

#[test]
fn restamp_is_idempotent_and_verifies() {
    let engine = Engine::new().unwrap();
    for (rel, container) in [
        ("examples/example.fhr.fasta", Container::Fasta),
        ("examples/example.fhr.gfa", Container::Gfa),
        (
            "examples/r4-current/fhgff3/annotation.fhgff3.gff3",
            Container::Gff3,
        ),
    ] {
        let once = engine.restamp_bytes(container, &read(rel)).unwrap();
        verifies(&engine, container, &once.output);
        let twice = engine.restamp_bytes(container, &once.output).unwrap();
        assert_eq!(once.output, twice.output, "{rel}");
        assert_eq!(once.checksum, twice.checksum);
    }
}

#[test]
fn gff3_lead_keeps_its_terminator() {
    let engine = Engine::new().unwrap();
    let file = read("examples/r4-current/fhgff3/annotation.fhgff3.gff3");
    let record = engine.read_metadata(Container::Gff3, &file).unwrap();
    for terminator in ["\n", "\r\n", "\r"] {
        let body = format!(
            "##gff-version 3.1.26{terminator}chr1\t.\tgene\t1\t10\t.\t+\t.\tID=g1{terminator}"
        );
        let combined = engine
            .combine_value(&record, body.as_bytes(), Container::Gff3)
            .unwrap();
        let lead = format!("##gff-version 3.1.26{terminator}#~");
        assert!(
            combined.output.starts_with(lead.as_bytes()),
            "{terminator:?}"
        );
        assert!(
            combined
                .output
                .ends_with(format!("ID=g1{terminator}").as_bytes())
        );
        if terminator != "\r" {
            verifies(&engine, Container::Gff3, &combined.output);
        }
    }
    let code = rejected(engine.combine_value(&record, b"chr1\t.\tgene\n", Container::Gff3));
    assert!(code.starts_with("G1."), "{code}");
}

#[test]
fn compressed_sequence_input_gives_plain_output() {
    let engine = Engine::new().unwrap();
    let file = read("examples/example.fhr.fasta");
    let plain = engine.restamp_bytes(Container::Fasta, &file).unwrap();
    let record = engine.read_metadata(Container::Fasta, &file).unwrap();
    let from_gzip = engine
        .combine_value(&record, &gzip(&file), Container::Fasta)
        .unwrap();
    assert_eq!(plain.output, from_gzip.output);
    // Compressed metadata reads too.
    let record_gz = engine
        .read_metadata(Container::Fasta, &gzip(&file))
        .unwrap();
    assert_eq!(record, record_gz);
}

#[test]
fn family_is_checked_before_the_sequence_is_read() {
    let engine = Engine::new().unwrap();
    let record = engine
        .read_metadata(Container::Fasta, &read("examples/example.fhr.fasta"))
        .unwrap();
    // A GFF3 container for FHR metadata: R17, even with an unreadable body.
    assert_eq!(
        rejected(engine.combine_value(&record, b"\xef\xbb\xbfjunk", Container::Gff3)),
        "R17.container-mismatch"
    );
    // A late header in the sequence: R10.
    let late = b">seq\nACGT\n;~schema: x\n";
    assert_eq!(
        rejected(engine.combine_value(&record, late, Container::Fasta)),
        "R10.late-header"
    );
    // Records must be objects; containers must be explicit sequence containers.
    let array = fair_bioheaders_tools::Value::Array(vec![]);
    assert_eq!(
        rejected(engine.combine_value(&array, b">s\nA\n", Container::Fasta)),
        "INPUT.not-an-object"
    );
    for container in [Container::Auto, Container::MetadataJson] {
        assert!(matches!(
            engine.combine_value(&record, b">s\nA\n", container),
            Err(CombineError::Engine(_))
        ));
    }
}

/// Review of #305 (L1): the sequence's errors come before the header's,
/// as in the reference (which strips first), even when the header cannot
/// be written: a record nested past the YAML depth limit, read by an
/// engine that allows that depth in JSON, with a bad sequence.
#[test]
fn sequence_errors_come_before_the_header_s() {
    // The 1,100-deep record needs more stack than a test thread has in a
    // debug build.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(sequence_errors_come_before_the_header_s_on_a_big_stack)
        .unwrap()
        .join()
        .unwrap();
}

fn sequence_errors_come_before_the_header_s_on_a_big_stack() {
    use fair_bioheaders_tools::{EngineBuilder, LimitKind};
    let engine = EngineBuilder::new()
        .raise_limit(LimitKind::YamlDepth, 5000)
        .build()
        .unwrap();
    let json = format!(
        "{{\"schema\":\"x\",\"d\":{}{}}}",
        "[".repeat(1100),
        "]".repeat(1100)
    );
    let combine = |sequence: &[u8], container| {
        engine.combine_bytes(
            json.as_bytes(),
            Container::MetadataJson,
            sequence,
            container,
        )
    };
    for (sequence, container, code) in [
        (
            &b">a\nAC\n;~late: 1\n"[..],
            Container::Fasta,
            "R10.late-header",
        ),
        (
            b"\xef\xbb\xbf>a\nAC\n",
            Container::Fasta,
            "R7.byte-order-mark",
        ),
        (b"\x1f\x8b\x08\x00", Container::Fasta, "R1.gzip-truncated"),
    ] {
        assert_eq!(rejected(combine(sequence, container)), code, "{sequence:?}");
    }
    // A clean sequence gets the header's own error.
    let header_error = rejected(combine(b">a\nAC\n", Container::Fasta));
    assert!(header_error.starts_with("LIMIT."), "{header_error}");
}

#[test]
fn invalid_once_stamped_is_rejected() {
    let engine = Engine::new().unwrap();
    let mut record = engine
        .read_metadata(Container::Fasta, &read("examples/example.fhr.fasta"))
        .unwrap();
    if let fair_bioheaders_tools::Value::Object(items) = &mut record {
        items.retain(|(k, _)| k != "taxon");
    }
    let code = rejected(engine.combine_value(&record, b">s\nACGT\n", Container::Fasta));
    assert!(code.starts_with("SCHEMA."), "{code}");
}

#[test]
fn path_entry_point_matches_and_refuses_inputs_as_output() {
    let engine = Engine::new().unwrap();
    let dir = std::env::temp_dir().join(format!("fh-combine-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let sequence = dir.join("seq.fasta");
    std::fs::write(&sequence, read("examples/example.fhr.fasta")).unwrap();
    let record = engine
        .read_metadata(Container::Fasta, &read("examples/example.fhr.fasta"))
        .unwrap();
    let expected = engine
        .restamp_bytes(Container::Fasta, &read("examples/example.fhr.fasta"))
        .unwrap();
    // Output replaced atomically, existing permissions kept.
    let out = dir.join("out.fasta");
    std::fs::write(&out, b"old").unwrap();
    let summary = engine
        .combine_path(&record, &sequence, Container::Fasta, &out, &[])
        .unwrap();
    assert_eq!(std::fs::read(&out).unwrap(), expected.output);
    assert_eq!(summary.output_bytes, expected.output.len() as u64);
    assert_eq!(summary.checksum, expected.checksum);
    // The sequence itself, or another named input, is refused and untouched.
    let before = std::fs::read(&sequence).unwrap();
    assert!(matches!(
        engine.combine_path(&record, &sequence, Container::Fasta, &sequence, &[]),
        Err(CombineError::Engine(_))
    ));
    assert_eq!(std::fs::read(&sequence).unwrap(), before);
    let metadata = dir.join("meta.yaml");
    std::fs::write(&metadata, b"x").unwrap();
    assert!(matches!(
        engine.combine_path(
            &record,
            &sequence,
            Container::Fasta,
            &metadata,
            &[&metadata]
        ),
        Err(CombineError::Engine(_))
    ));
    // A rejection leaves no output and no temporary file.
    let bad = dir.join("bad.fasta");
    std::fs::write(&bad, b">seq\nACGT\n;~late: 1\n").unwrap();
    let missing = dir.join("never.fasta");
    assert!(matches!(
        engine.combine_path(&record, &bad, Container::Fasta, &missing, &[]),
        Err(CombineError::Rejected(_))
    ));
    assert!(!missing.exists());
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names.len(), 4, "{names:?}");
    let _ = std::fs::remove_dir_all(&dir);
}
