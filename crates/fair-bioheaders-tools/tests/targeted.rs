// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tools-owned targeted vectors (Tools#208 sections 2 and 4). Each case cites
//! the specification text its expectation comes from.

use fair_bioheaders_tools::{
    Container, Engine, EngineBuilder, EngineError, Layer, LayerStatus, LimitKind, NotRunReason,
    Operation, Outcome, Progress, Value, ops,
};

const FHR21: &str = "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0
schemaVersion: '2.1'
genome: Synthetic genome
taxon:
  name: Homo sapiens
  uri: https://identifiers.org/taxonomy:9606
version: '0.0.1'
metadataAuthor:
- name: A
assemblyAuthor:
- name: B
dateCreated: '2022-03-21'
masking: soft-masked
";

const FHT10: &str = "schema: https://w3id.org/fair-bioheaders/fht/v0.7.0
schemaVersion: '1.0'
transcriptome: Synthetic transcript set
assemblyType: de novo
taxon:
  name: Homo sapiens
  uri: https://identifiers.org/taxonomy:9606
version: '1.0.0'
metadataAuthor:
- name: A
dateCreated: '2026-11-10'
";

fn engine() -> Engine {
    Engine::new().unwrap()
}

/// A FASTA file with `metadata` as its header and a correct checksum.
fn fasta(metadata: &str, body: &str) -> Vec<u8> {
    let header: String = metadata.lines().map(|l| format!(";~{l}\n")).collect();
    let covered = format!("{header}{body}");
    let digest = ops::sha512_256_base64(covered.as_bytes());
    format!("{header};~checksum: {digest}\n{body}").into_bytes()
}

/// Validate a metadata file: `text` plus a canonical placeholder checksum.
fn validate_yaml(text: &str) -> fair_bioheaders_tools::Report {
    let text = format!("{text}checksum: '{}='\n", "A".repeat(43));
    engine()
        .verify_bytes(
            Operation::Validate,
            Container::MetadataYaml,
            text.as_bytes(),
        )
        .unwrap()
}

fn number(report: &fair_bioheaders_tools::Report, key: &str) -> (String, String) {
    match report.metadata.as_ref().and_then(|m| m.get(key)) {
        Some(Value::Number(n)) => (n.canonical(), n.lexeme().to_owned()),
        other => panic!("{key}: {other:?}"),
    }
}

/// Tools#208 section 4 rows 1-3 (FORMAT.md R13 text: integers are exact; R15
/// extension values may be any JSON value).
#[test]
fn integers_are_exact() {
    let cases = [
        ("2147483647", "2147483647"),
        ("2147483648", "2147483648"),
        ("3100000000", "3100000000"),
        ("9007199254740991", "9007199254740991"),
        ("9007199254740992", "9007199254740992"),
        ("9007199254740993", "9007199254740993"),
        ("-9007199254740993", "-9007199254740993"),
        ("9223372036854775807", "9223372036854775807"),
        ("9223372036854775808", "9223372036854775808"),
        ("18446744073709551616", "18446744073709551616"),
        ("-9223372036854775809", "-9223372036854775809"),
        (
            "1000000000000000000000000000000",
            "1000000000000000000000000000000",
        ),
        ("0x1F", "31"),
        ("0xFFFFFFFFFFFFFFFFFFFF", "1208925819614629174706175"),
    ];
    for (lexeme, canonical) in cases {
        let report = validate_yaml(&format!("{FHR21}x-n: {lexeme}\n"));
        assert_eq!(
            report.outcome,
            Outcome::Valid,
            "{lexeme}: {:?}",
            report.first_error()
        );
        assert_eq!(
            number(&report, "x-n"),
            (canonical.to_owned(), lexeme.to_owned())
        );
    }
}

/// Tools#208 section 4 rows 4-6.
#[test]
fn decimals_are_exact_and_r13_applies_to_the_float_path() {
    let report = validate_yaml(&format!(
        "{FHR21}x-a: 1.10\nx-b: 0.1\nx-c: 1.7976931348623157e+308\n"
    ));
    assert_eq!(report.outcome, Outcome::Valid);
    assert_eq!(number(&report, "x-a"), ("1.1".into(), "1.10".into()));
    assert_eq!(number(&report, "x-b"), ("0.1".into(), "0.1".into()));
    for bad in ["1.8e+308", ".inf", "-.inf", ".nan"] {
        let report = validate_yaml(&format!("{FHR21}x-a: {bad}\n"));
        assert_eq!(report.outcome, Outcome::Invalid, "{bad}");
        assert_eq!(report.first_error().unwrap().rule, Some("R13"), "{bad}");
    }
}

/// JSON Schema: a number with zero fractional part is an integer (`1.0`).
#[test]
fn integral_decimal_is_a_schema_integer() {
    let text = format!(
        "{FHT10}completeness:\n  completeSingle: 1.0\n  completeDuplicated: 0\n  fragmented: 0\n  missing: 0\n  total: 1\n  lineageDataset: primates_odb10\n"
    );
    let report = validate_yaml(&text);
    assert_eq!(report.outcome, Outcome::Valid, "{:?}", report.first_error());
}

/// SCHEMA-VERSIONS.md V6: a boolean is not the number 1.
#[test]
fn boolean_schema_version_is_not_fhr1() {
    let text = "schema: https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json\nschemaVersion: true\n";
    let report = validate_yaml(text);
    assert_ne!(report.selection.as_ref().map(|s| s.rule), Some("V6"));
}

/// TERMS.md FHT C1 exact arithmetic; decision 12 consumer bound.
#[test]
fn fht_c1_exact_and_consumer_bound() {
    let big = "9007199254740993";
    let record = |total: &str| {
        format!(
            "{FHT10}completeness:\n  completeSingle: {big}\n  completeDuplicated: 0\n  fragmented: 0\n  missing: 0\n  total: {total}\n  lineageDataset: primates_odb10\n"
        )
    };
    assert_eq!(validate_yaml(&record(big)).outcome, Outcome::Valid);
    let wrong = validate_yaml(&record("9007199254740992"));
    assert_eq!(wrong.outcome, Outcome::Invalid);
    assert_eq!(wrong.first_error().unwrap().rule, Some("C1"));
    // The test-narrow profile has no FHT release, so its engine reads FHT URLs
    // as FHR (V5); the consumer bound is exercised through the shared operation.
    let parsed = fair_bioheaders_tools::json::load(
        &format!(
            r#"{{"completeness":{{"completeSingle":{big},"completeDuplicated":0,"fragmented":0,"missing":0,"total":{big}}}}}"#
        ),
        fair_bioheaders_tools::yaml::YamlLimits { nodes: 100, depth: 64, scalar_bytes: 1000 },
    )
    .unwrap()
    .value
    .unwrap();
    assert!(matches!(
        ops::check_fht_completeness(&parsed, Some(53)),
        ops::C1::Limit(_)
    ));
    assert!(matches!(
        ops::check_fht_completeness(&parsed, None),
        ops::C1::Ok
    ));
}

/// FORMAT.md R2 with a location; diagnostics carry the rule id.
#[test]
fn two_checksum_lines_are_r2_with_line() {
    let mut bytes = fasta(FHR21, ">s\nACGT\n");
    let extra = b";~checksum: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n";
    bytes.splice(0..0, extra.iter().copied());
    let report = engine()
        .verify_bytes(Operation::Verify, Container::Fasta, &bytes)
        .unwrap();
    assert_eq!(report.outcome, Outcome::Invalid);
    assert!(
        report
            .diagnostics
            .iter()
            .any(|d| d.rule == Some("R8") || d.rule == Some("R2"))
    );
}

/// SCHEMA-VERSIONS.md V4: unsupported, schema blocked, no fallback.
#[test]
fn unsupported_version_blocks_schema() {
    let text = FHR21.replace("fhr/v0.6.0", "fhr/v9.9.9");
    let report = validate_yaml(&text);
    assert_eq!(report.outcome, Outcome::Unsupported);
    let schema = report.layer(Layer::Schema);
    assert_eq!(schema.status, LayerStatus::NotRun);
    assert_eq!(
        schema.not_run_reason,
        Some(NotRunReason::BlockedBy(Layer::Selection))
    );
    assert!(report.selection.is_none());
}

/// Validate does not run the checksum layer and is still valid.
#[test]
fn validate_does_not_require_checksum() {
    let bytes = fasta(FHR21, ">s\nACGT\n");
    let report = engine()
        .verify_bytes(Operation::Validate, Container::Fasta, &bytes)
        .unwrap();
    assert_eq!(report.outcome, Outcome::Valid, "{:?}", report.first_error());
    assert_eq!(
        report.layer(Layer::Checksum).not_run_reason,
        Some(NotRunReason::NotRequested)
    );
    let verified = engine()
        .verify_bytes(Operation::Verify, Container::Fasta, &bytes)
        .unwrap();
    assert_eq!(verified.outcome, Outcome::Valid);
    assert_eq!(verified.checksum.unwrap().matches, Some(true));
}

/// Schema and checksum errors are both reported, in pipeline order.
#[test]
fn pipeline_order() {
    let mut bytes = fasta(&FHR21.replace("soft-masked", "maybe"), ">s\nACGT\n");
    let n = bytes.len();
    bytes[n - 2] = b'A'; // body tamper
    let report = engine()
        .verify_bytes(Operation::Verify, Container::Fasta, &bytes)
        .unwrap();
    let errors: Vec<&str> = report
        .diagnostics
        .iter()
        .filter(|d| d.severity == fair_bioheaders_tools::Severity::Error)
        .map(|d| d.code)
        .collect();
    assert_eq!(errors.first(), Some(&"SCHEMA.fhr"), "{errors:?}");
    assert!(errors.contains(&"R3.checksum-mismatch"), "{errors:?}");
}

/// FORMAT.md limits: at the bound reads, bound + 1 is a limit (never invalid).
#[test]
fn limits_at_and_over_the_bound() {
    let small = EngineBuilder::new()
        .limit(LimitKind::HeaderLines, 15)
        .build()
        .unwrap();
    let bytes = fasta(FHR21, ">s\nA\n"); // 13 metadata lines + checksum = 14 header lines
    assert_eq!(
        small
            .verify_bytes(Operation::Verify, Container::Fasta, &bytes)
            .unwrap()
            .outcome,
        Outcome::Valid
    );
    let tight = EngineBuilder::new()
        .limit(LimitKind::HeaderLines, 13)
        .build()
        .unwrap();
    let report = tight
        .verify_bytes(Operation::Verify, Container::Fasta, &bytes)
        .unwrap();
    assert_eq!(report.outcome, Outcome::Limit);
    assert_eq!(report.first_error().unwrap().code, "LIMIT.header-lines");
    let nodes = EngineBuilder::new()
        .limit(LimitKind::YamlNodes, 5)
        .build()
        .unwrap();
    let report = nodes
        .verify_bytes(
            Operation::Validate,
            Container::MetadataYaml,
            FHR21.as_bytes(),
        )
        .unwrap();
    assert_eq!(report.outcome, Outcome::Limit);
    assert_eq!(report.first_error().unwrap().code, "LIMIT.yaml-nodes");
    let meta = EngineBuilder::new()
        .limit(LimitKind::MetadataBytes, 64)
        .build()
        .unwrap();
    let report = meta
        .verify_bytes(
            Operation::Validate,
            Container::MetadataYaml,
            FHR21.as_bytes(),
        )
        .unwrap();
    assert_eq!(report.outcome, Outcome::Limit);
    assert_eq!(report.first_error().unwrap().code, "LIMIT.metadata-bytes");
}

/// FR-031 / review 6088963147 finding 3: `in_memory_decompressed_bytes`
/// bounds the header lines a sequence read retains, counted with their
/// copies (`HEADER_COPIES`), while body bytes still stream with no total cap.
#[test]
fn memory_limit_bounds_retained_sequence_headers() {
    use fair_bioheaders_tools::framing::HEADER_COPIES;
    use std::io::Write;
    // A 4 MiB body: far over every memory bound used below.
    let body = format!(">s\n{}\n", "ACGT".repeat(1 << 20));
    let bytes = fasta(FHR21, &body);
    let header_bytes = bytes
        .split_inclusive(|b| *b == b'\n')
        .take_while(|l| l.starts_with(b";~"))
        .map(<[u8]>::len)
        .sum::<usize>() as u64;
    let needed = header_bytes * HEADER_COPIES;
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(&bytes).unwrap();
    let gz = gz.finish().unwrap();
    for (limit, expected) in [(needed, Outcome::Valid), (needed - 1, Outcome::Limit)] {
        let e = EngineBuilder::new()
            .limit(LimitKind::InMemoryDecompressedBytes, limit)
            .build()
            .unwrap();
        for op in [Operation::Validate, Operation::Verify] {
            for input in [&bytes, &gz] {
                let report = e.verify_bytes(op, Container::Fasta, input).unwrap();
                assert_eq!(report.outcome, expected, "{op:?} limit {limit}");
                if expected == Outcome::Limit {
                    let first = report.first_error().unwrap();
                    assert_eq!(first.code, "LIMIT.in-memory-decompressed-bytes");
                    // The message names the limit, not the bytes counted when it
                    // was crossed, so it does not depend on how the input is split.
                    assert_eq!(
                        first.message,
                        format!(
                            "FHR header lines held in memory ({HEADER_COPIES} copies) \
                             exceed the in-memory limit of {limit} bytes"
                        )
                    );
                    assert_eq!(report.layer(Layer::Framing).status, LayerStatus::Limit);
                }
            }
        }
    }
    // The 100-byte case from the review: the equivalent metadata input and the
    // FASTA both report the in-memory limit.
    let e = EngineBuilder::new()
        .limit(LimitKind::InMemoryDecompressedBytes, 100)
        .build()
        .unwrap();
    let small = fasta(FHR21, ">s\nACGT\n");
    for (container, input) in [
        (Container::Fasta, small.as_slice()),
        (Container::MetadataYaml, FHR21.as_bytes()),
    ] {
        let report = e.verify_bytes(Operation::Verify, container, input).unwrap();
        assert_eq!(
            report.first_error().unwrap().code,
            "LIMIT.in-memory-decompressed-bytes",
            "{container:?}"
        );
    }
}

/// Serves `first` in one read, then fails every later read: any read after
/// the header block is an error.
struct HeaderThenFail {
    first: Option<Vec<u8>>,
}

impl std::io::Read for HeaderThenFail {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self.first.take() {
            Some(data) => {
                assert!(data.len() <= buf.len());
                buf[..data.len()].copy_from_slice(&data);
                Ok(data.len())
            }
            None => Err(std::io::Error::other("read after the header block")),
        }
    }
}

/// Spec User Story 5 scenario 4 / review 6088963147 finding 4: a validate-only
/// pull read stops once the header block has ended and finalises from what it
/// read (a gzip stream is not required to reach its trailer); verify still
/// reads to the end.
#[test]
fn validate_pull_reads_stop_at_the_header() {
    use std::io::Write;
    let body = format!(">s\n{}\n", "ACGT".repeat(1 << 20));
    let whole = fasta(FHR21, &body);
    // The first read carries the header block and the start of the body.
    let split = whole.windows(3).position(|w| w == b">s\n").unwrap() + 3;
    let gz = |data: &[u8]| {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    };
    // gzip: the first member holds the header block, the second the body.
    let first_member = gz(&whole[..split]);
    let cases = [("plain", whole[..split].to_vec()), ("gzip", first_member)];
    let e = engine();
    for (name, first) in cases {
        let reader = HeaderThenFail {
            first: Some(first.clone()),
        };
        let report = e
            .verify_reader(Operation::Validate, Container::Fasta, reader)
            .unwrap_or_else(|err| panic!("{name}: {err:?}"));
        assert_eq!(
            report.outcome,
            Outcome::Valid,
            "{name}: {:?}",
            report.first_error()
        );
        assert_eq!(
            report.layer(Layer::Checksum).not_run_reason,
            Some(NotRunReason::NotRequested)
        );
        let reader = HeaderThenFail { first: Some(first) };
        assert!(
            matches!(
                e.verify_reader(Operation::Verify, Container::Fasta, reader),
                Err(EngineError::Io { .. })
            ),
            "{name}: verify must keep reading"
        );
    }
    // Push hosts that stop at Complete get the same result, gzip included.
    let mut stream = e.stream(Operation::Validate, Container::Fasta);
    let first = gz(&whole[..split]);
    assert_eq!(
        stream.feed(&first).unwrap(),
        fair_bioheaders_tools::Progress::Complete
    );
    assert_eq!(stream.finish().unwrap().outcome, Outcome::Valid);
    // A header that ends exactly at the read boundary still needs the start of
    // the next line (prefix-length bytes) to know the block ended.
    let header_only = &whole[..split - 3];
    let mut stream = e.stream(Operation::Validate, Container::Fasta);
    assert_eq!(
        stream.feed(header_only).unwrap(),
        fair_bioheaders_tools::Progress::NeedMore
    );
    assert_eq!(
        stream.feed(b">s").unwrap(),
        fair_bioheaders_tools::Progress::Complete
    );
    assert_eq!(stream.finish().unwrap().outcome, Outcome::Valid);
}

/// The same through a path: a named pipe whose writer keeps it open after the
/// header is not waited on by validate.
#[cfg(unix)]
#[test]
fn validate_path_does_not_wait_on_an_open_pipe() {
    let dir = std::env::temp_dir().join(format!("fh-fifo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fifo = dir.join("in.fasta");
    let _ = std::fs::remove_file(&fifo);
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(status.success());
    let whole = fasta(FHR21, ">s\nACGT\n");
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let writer = {
        let fifo = fifo.clone();
        std::thread::spawn(move || {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().write(true).open(&fifo).unwrap();
            f.write_all(&whole).unwrap();
            f.flush().unwrap();
            // Hold the pipe open until validate has returned (or 30 s).
            let _ = done_rx.recv_timeout(std::time::Duration::from_secs(30));
        })
    };
    let started = std::time::Instant::now();
    let report = engine()
        .verify_path(Operation::Validate, Container::Fasta, &fifo)
        .unwrap();
    let waited = started.elapsed();
    done_tx.send(()).unwrap();
    writer.join().unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(report.outcome, Outcome::Valid);
    assert!(
        waited < std::time::Duration::from_secs(20),
        "waited {waited:?}"
    );
}

/// G1-D2 (specification#296 comment 7206358624): JSON metadata obeys the
/// FR-064 YAML node (20,000) and depth (64) limits at the same boundary as YAML.
/// Dispositioned behaviour change (FR-062): Python's `json` has no depth or
/// node bound and accepts the over-limit inputs below.
#[test]
fn json_metadata_obeys_yaml_node_and_depth_limits() {
    let json_fields = r#""schema": "https://w3id.org/fair-bioheaders/fhr/v0.6.0", "schemaVersion": "2.1", "genome": "Synthetic genome", "taxon": {"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"}, "version": "0.0.1", "metadataAuthor": [{"name": "A"}], "assemblyAuthor": [{"name": "B"}], "dateCreated": "2022-03-21", "masking": "soft-masked", "checksum": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=""#;
    let checksum = format!("checksum: '{}='\n", "A".repeat(43));
    let run = |container: Container, text: &str| {
        engine()
            .verify_bytes(Operation::Validate, container, text.as_bytes())
            .unwrap()
    };
    let mut outcomes = Vec::new();
    for levels in 56..72 {
        let nested = format!("{}1{}", "[".repeat(levels), "]".repeat(levels));
        let json = run(
            Container::MetadataJson,
            &format!("{{{json_fields}, \"x-deep\": {nested}}}"),
        );
        let yaml = run(
            Container::MetadataYaml,
            &format!("{FHR21}{checksum}x-deep: {nested}\n"),
        );
        assert_eq!(json.outcome, yaml.outcome, "{levels} levels");
        if json.outcome == Outcome::Limit {
            assert_eq!(json.first_error().unwrap().code, "LIMIT.yaml-depth");
            assert_eq!(yaml.first_error().unwrap().code, "LIMIT.yaml-depth");
        } else {
            assert_eq!(json.outcome, Outcome::Valid, "{levels} levels");
        }
        outcomes.push(json.outcome);
    }
    // One boundary inside the window: valid below, limit from there on.
    let first_limit = outcomes.iter().position(|o| *o == Outcome::Limit).unwrap();
    assert!(first_limit > 0);
    assert!(outcomes[first_limit..].iter().all(|o| *o == Outcome::Limit));
    // Nodes: 20,000 array items in an extension value exceed the node limit.
    let many = format!("[{}]", vec!["0"; 20_000].join(", "));
    let json = run(
        Container::MetadataJson,
        &format!("{{{json_fields}, \"x-many\": {many}}}"),
    );
    assert_eq!(json.outcome, Outcome::Limit);
    assert_eq!(json.first_error().unwrap().code, "LIMIT.yaml-nodes");
    let yaml = run(
        Container::MetadataYaml,
        &format!("{FHR21}{checksum}x-many: {many}\n"),
    );
    assert_eq!(yaml.first_error().unwrap().code, "LIMIT.yaml-nodes");
}

/// Raising a limit needs the explicit call and is recorded.
#[test]
fn raising_limits_is_explicit() {
    let err = EngineBuilder::new()
        .limit(LimitKind::HeaderBytes, 2 << 20)
        .build()
        .unwrap_err();
    assert!(matches!(err, EngineError::InvalidArgument { .. }));
    let raised = EngineBuilder::new()
        .raise_limit(LimitKind::HeaderBytes, 2 << 20)
        .build()
        .unwrap();
    assert!(
        raised
            .provenance()
            .limits_applied
            .iter()
            .any(|(k, v, r)| k == "header_bytes" && *v == 2 << 20 && *r)
    );
}

/// FORMAT.md R1: gzip and BGZF controls (decompressed bytes are what is hashed).
#[test]
fn gzip_members_padding_and_trailing_data() {
    use std::io::Write;
    let plain = fasta(FHR21, ">s\nACGT\n");
    let gz = |data: &[u8]| {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    };
    let (a, b) = plain.split_at(40);
    let mut members = gz(a);
    members.extend(gz(b));
    let check = |bytes: &[u8]| {
        engine()
            .verify_bytes(Operation::Verify, Container::Fasta, bytes)
            .unwrap()
    };
    assert_eq!(check(&members).outcome, Outcome::Valid);
    let mut padded = members.clone();
    padded.extend([0u8; 7]);
    assert_eq!(check(&padded).outcome, Outcome::Valid);
    let mut trailing = members.clone();
    trailing.extend(b"x");
    let report = check(&trailing);
    assert_eq!(report.outcome, Outcome::Invalid);
    assert_eq!(report.first_error().unwrap().rule, Some("R1"));
    let truncated = &members[..members.len() - 4];
    assert_eq!(
        check(truncated).first_error().unwrap().code,
        "R1.gzip-truncated"
    );
}

/// Cancellation from another handle ends the stream as cancelled.
#[test]
fn cancellation_is_not_a_verdict() {
    let e = engine();
    let mut stream = e.stream(Operation::Verify, Container::Fasta);
    let handle = stream.cancel_handle();
    stream.feed(b";~a: 1\n").unwrap();
    std::thread::spawn(move || handle.cancel()).join().unwrap();
    assert_eq!(stream.feed(b">s\n").unwrap_err(), EngineError::Cancelled);
}

/// Bytes: embedded NUL and non-UTF-8 body bytes are hashed, never decoded;
/// non-UTF-8 in a header line is R6.
#[test]
fn bytes_and_encoding() {
    let mut bytes = fasta(FHR21, "");
    let raw_body: &[u8] = b">s\nAC\0\xffGT\n";
    // Recompute with the raw body.
    let header: String = FHR21.lines().map(|l| format!(";~{l}\n")).collect();
    let mut covered = header.clone().into_bytes();
    covered.extend_from_slice(raw_body);
    let digest = ops::sha512_256_base64(&covered);
    bytes.clear();
    bytes.extend_from_slice(header.as_bytes());
    bytes.extend_from_slice(format!(";~checksum: {digest}\n").as_bytes());
    bytes.extend_from_slice(raw_body);
    let report = engine()
        .verify_bytes(Operation::Verify, Container::Fasta, &bytes)
        .unwrap();
    assert_eq!(report.outcome, Outcome::Valid, "{:?}", report.first_error());
    let bad = b";~genome: \xff\n>s\n";
    let report = engine()
        .verify_bytes(Operation::Validate, Container::Fasta, bad)
        .unwrap();
    assert_eq!(report.first_error().unwrap().rule, Some("R6"));
    let empty = engine()
        .verify_bytes(Operation::Verify, Container::Fasta, b"")
        .unwrap();
    assert_eq!(empty.outcome, Outcome::Invalid);
}

/// The engine never widens a consumer profile.
#[test]
fn narrow_profile_refuses_newer_releases() {
    let narrow = EngineBuilder::new().profile("test-narrow").build().unwrap();
    let text = FHR21.replace("fhr/v0.6.0", "fhr/v0.8.0");
    let report = narrow
        .verify_bytes(
            Operation::Validate,
            Container::MetadataYaml,
            text.as_bytes(),
        )
        .unwrap();
    assert_eq!(report.outcome, Outcome::Unsupported);
    assert_eq!(report.first_error().unwrap().code, "NOTRUN.outside-profile");
    assert!(matches!(
        EngineBuilder::new()
            .profile("test-narrow")
            .draft_lane("fht")
            .build(),
        Err(EngineError::IncompatibleProfile { .. })
    ));
}

/// Decision 9: ECMA-262 `$` matches only at the end (FHP P1 vector family).
#[test]
fn ecma_dollar_does_not_match_before_final_newline() {
    let text = FHR21.replace("masking: soft-masked", "masking: \"soft-masked\\n\"");
    let report = validate_yaml(&text);
    assert_eq!(
        report.outcome,
        Outcome::Invalid,
        "{:?}",
        report.first_error()
    );
    assert_eq!(
        report
            .first_error()
            .unwrap()
            .location
            .json_pointer
            .as_deref(),
        Some("/masking")
    );
}

/// Decision 9 (disposition 3): `format: uri` is asserted on every install.
/// Expectations follow RFC 3986 (FHR 2.1 `relatedLink` items are
/// `format: uri`); R14 makes a non-link scheme a warning, not an error.
#[test]
fn uri_format_is_asserted_deterministically() {
    for (value, valid) in [
        ("https://example.org/a", true),
        ("urn:x", true),
        ("javascript:alert(1)", true),
        ("not a uri", false),
        ("https://x/a b", false),
        ("https://ex.org/%zz", false),
    ] {
        let text = format!("{FHR21}relatedLink:\n- '{value}'\n");
        let report = validate_yaml(&text);
        assert_eq!(
            report.outcome == Outcome::Valid,
            valid,
            "{value}: {:?}",
            report.first_error()
        );
        if !valid {
            assert_eq!(
                report
                    .first_error()
                    .unwrap()
                    .location
                    .json_pointer
                    .as_deref(),
                Some("/relatedLink/0")
            );
        }
    }
    let report = validate_yaml(&format!("{FHR21}relatedLink:\n- 'javascript:alert(1)'\n"));
    assert!(report.warnings().any(|d| d.rule == Some("R14")));
}

/// Decision 9 (disposition 4): ECMA-262 `\d` is ASCII-only. No bundled contract
/// uses `\d` today, so this is pinned at the validator (schema::tests) and here
/// through the FHR 2.1 ORCID pattern's `[0-9]` with a non-ASCII digit.
#[test]
fn ecma_digits_are_ascii() {
    let text = FHR21.replace(
        "- name: A",
        "- name: A\n  uri: https://orcid.org/0000-0002-5719-402\u{0664}",
    );
    let report = validate_yaml(&text);
    assert_eq!(report.outcome, Outcome::Invalid);
}

/// Review 6091339996 finding 1 (PR #217): a metadata input over
/// `metadata_bytes` is never valid, including one that is also schema-invalid,
/// on every entry point (bytes, reader, path, push stream at several chunk
/// sizes, stopping where a host may stop), plain and gzip, Validate and Verify.
#[test]
fn metadata_limit_is_never_valid_on_any_entry_point() {
    use std::io::Write;
    let limit = 256u64;
    let limited = EngineBuilder::new()
        .limit(LimitKind::MetadataBytes, limit)
        .build()
        .unwrap();
    let pad = "y".repeat(400);
    let placeholder = format!("checksum: '{}='\n", "A".repeat(43));
    let inputs = [
        (
            "yaml-valid",
            Container::MetadataYaml,
            format!("{FHR21}{placeholder}x-pad: {pad}\n"),
            Outcome::Valid,
        ),
        (
            "yaml-schema-invalid",
            Container::MetadataYaml,
            format!("{FHR21}{placeholder}notAField: {pad}\n"),
            Outcome::Invalid,
        ),
        (
            "json-schema-invalid",
            Container::MetadataJson,
            format!("{{\"schemaVersion\": 2.0, \"notAField\": \"{pad}\"}}"),
            Outcome::Invalid,
        ),
    ];
    let gz = |data: &[u8]| {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    };
    let dir = std::env::temp_dir().join(format!("fh-metalimit-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, container, text, unlimited) in inputs {
        assert!(text.len() as u64 > limit);
        // Without the lowered limit the input reads as expected (the
        // schema-invalid ones really are malformed).
        let base = engine()
            .verify_bytes(Operation::Validate, container, text.as_bytes())
            .unwrap();
        assert_eq!(base.outcome, unlimited, "{name}: {:?}", base.first_error());
        for (transport, data) in [
            ("plain", text.clone().into_bytes()),
            ("gzip", gz(text.as_bytes())),
        ] {
            let path = dir.join(format!("{name}-{transport}"));
            std::fs::write(&path, &data).unwrap();
            for op in [Operation::Validate, Operation::Verify] {
                let label = format!("{name} {transport} {op:?}");
                let mut reports = vec![
                    ("bytes", limited.verify_bytes(op, container, &data).unwrap()),
                    (
                        "reader",
                        limited
                            .verify_reader(op, container, std::io::Cursor::new(data.clone()))
                            .unwrap(),
                    ),
                    ("path", limited.verify_path(op, container, &path).unwrap()),
                    (
                        "auto",
                        limited.verify_bytes(op, Container::Auto, &data).unwrap(),
                    ),
                ];
                for size in [1usize, 7, 64, 4096] {
                    let mut stream = limited.stream(op, container);
                    for chunk in data.chunks(size) {
                        if stream.feed(chunk).unwrap() == fair_bioheaders_tools::Progress::Complete
                        {
                            break;
                        }
                    }
                    reports.push(("stream", stream.finish().unwrap()));
                }
                for (entry, report) in reports {
                    assert_eq!(report.outcome, Outcome::Limit, "{label} {entry}");
                    assert!(!report.is_valid(), "{label} {entry}");
                    assert_eq!(
                        report.first_error().unwrap().code,
                        "LIMIT.metadata-bytes",
                        "{label} {entry}"
                    );
                    assert_eq!(
                        report.layer(Layer::Schema).status,
                        LayerStatus::NotRun,
                        "{label} {entry}"
                    );
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Decision of 2026-11-28 (Adam Wright, option A; spec Clarifications
/// 2026-11-28): Validate is header-only on every entry point. Body bytes after
/// the header block are never inspected, so a late FHR line (R10) and a
/// damaged gzip body do not change a Validate verdict, however much of the
/// body was read; Verify reads the whole input and reports them.
#[test]
fn validate_is_header_only_and_verify_catches_body_findings() {
    use std::io::Write;
    let gz = |data: &[u8]| {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    };
    let late_small = fasta(FHR21, ">s\nACGT\n;~genome: late\n");
    let late_large = fasta(
        FHR21,
        &format!(">s\n{}\n;~genome: late\n", "ACGT\n".repeat(1 << 20)),
    );
    // A gzip member whose CRC-32 trailer is damaged (body-only damage).
    let mut bad_crc = gz(&fasta(FHR21, &format!(">s\n{}\n", "ACGT".repeat(1 << 18))));
    let n = bad_crc.len();
    bad_crc[n - 8] ^= 0xff;
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        ("late-small", late_small.clone(), "R10.late-header"),
        ("late-large", late_large.clone(), "R10.late-header"),
        ("late-small-gzip", gz(&late_small), "R10.late-header"),
        ("late-large-gzip", gz(&late_large), "R10.late-header"),
        ("bad-crc-gzip", bad_crc, "R1.gzip-crc-mismatch"),
    ];
    let e = engine();
    let dir = std::env::temp_dir().join(format!("fh-headeronly-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data, verify_code) in cases {
        let path = dir.join(name);
        std::fs::write(&path, &data).unwrap();
        for container in [Container::Fasta, Container::Auto] {
            let run = |op: Operation| {
                let mut reports = vec![
                    (
                        "bytes".to_string(),
                        e.verify_bytes(op, container, &data).unwrap(),
                    ),
                    (
                        "reader".to_string(),
                        e.verify_reader(op, container, std::io::Cursor::new(data.clone()))
                            .unwrap(),
                    ),
                    (
                        "path".to_string(),
                        e.verify_path(op, container, &path).unwrap(),
                    ),
                ];
                for size in [1usize, 7, 4096, 1 << 20, data.len()] {
                    if size < 4096 && data.len() > 1 << 16 {
                        continue; // byte-sized chunks on the small inputs only
                    }
                    // A host that keeps feeding past Complete, and one that stops.
                    for stop in [false, true] {
                        let mut stream = e.stream(op, container);
                        for chunk in data.chunks(size) {
                            if stream.feed(chunk).unwrap() == Progress::Complete && stop {
                                break;
                            }
                        }
                        reports.push((
                            format!("stream {size} stop={stop}"),
                            stream.finish().unwrap(),
                        ));
                    }
                }
                reports
            };
            for (entry, report) in run(Operation::Validate) {
                assert_eq!(
                    report.outcome,
                    Outcome::Valid,
                    "{name} {container:?} validate {entry}: {:?}",
                    report.first_error()
                );
            }
            for (entry, report) in run(Operation::Verify) {
                assert_eq!(
                    report.outcome,
                    Outcome::Invalid,
                    "{name} {container:?} verify {entry}"
                );
                assert_eq!(
                    report.first_error().unwrap().code,
                    verify_code,
                    "{name} {container:?} verify {entry}"
                );
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// A reader that hands out at most `size` bytes per read.
struct Pieces<'a> {
    data: &'a [u8],
    size: usize,
}

impl std::io::Read for Pieces<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.data.len().min(self.size).min(buffer.len());
        buffer[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Tools#214 (David's supplemental fuzz report, run 47522655561, seqcol
/// target): a late FHR line in a gzip member that later holds invalid deflate
/// data gave `R1.gzip-bad-data` read whole and `R10.late-header` read in
/// pieces, because the decompression call that met the invalid data dropped
/// the bytes it had already inflated. Findings come in input order on every
/// entry point and chunking: the late line (R10) when it comes first,
/// `R1.gzip-bad-data` when the invalid data comes first; and Validate, which
/// stops at the end of the header block, is unaffected by either. vitalStats
/// keeps the reference's 1 MiB read windows (`read_chunks`): a window that
/// never completes is never framed, so in these small inputs the gzip error
/// wins there, as in the reference, for every split too.
///
/// A pinned, deliberate divergence (review of #289): for `late-then-bad`
/// the reference (Tools-Python a61e185, `fhr-fasta-validate` and
/// `fhr-fasta-strip`) says `Invalid gzip input ...: Error -3 while
/// decompressing data: invalid block type` (R1), because a zlib error loses
/// its whole 1 MiB read window. The engine reports the earlier late line
/// (R10) on verify, SeqCol and strip; a change back to R1 must fail here.
/// The parent and header-report views mark that text inexact (research R4).
#[test]
fn late_header_and_bad_deflate_report_in_input_order_for_every_split() {
    use fair_bioheaders_tools::{SeqColError, StripError, VitalStatsError};
    // A gzip member: a stored block holding `data`, then a block of the
    // reserved type 3 (invalid deflate data).
    let stored_then_invalid = |data: &[u8]| {
        let mut member = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff];
        let length = u16::try_from(data.len()).unwrap();
        member.push(0);
        member.extend(length.to_le_bytes());
        member.extend((!length).to_le_bytes());
        member.extend_from_slice(data);
        member.push(0b111);
        member
    };
    let cases = [
        (
            "late-then-bad",
            stored_then_invalid(&fasta(FHR21, ">s\nACGT\n;~genome: late\n")),
            "R10.late-header",
            "R1.gzip-bad-data",
        ),
        (
            "bad-then-late",
            stored_then_invalid(&fasta(FHR21, ">s\nACGT\n")),
            "R1.gzip-bad-data",
            "R1.gzip-bad-data",
        ),
        // Fewer than 16 decoded bytes before the fault (review of #289):
        // a named container frames them at once on every entry point.
        (
            "short-late-then-bad",
            stored_then_invalid(b">a\nA\n;~x: 1\n"),
            "R10.late-header",
            "R1.gzip-bad-data",
        ),
        // The fuzz input itself, minimised (`cargo fuzz tmin`): no FHR
        // header, a `;~` line after a record, then invalid deflate data.
        (
            "fuzz-minimised",
            include_bytes!("corpus/regression-seqcol-gzip-late-header.bin")[1..].to_vec(),
            "R10.late-header",
            "R1.gzip-bad-data",
        ),
    ];
    let e = engine();
    let dir = std::env::temp_dir().join(format!("fh-latebad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data, code, windowed) in cases {
        let path = dir.join(name);
        std::fs::write(&path, &data).unwrap();
        let mut sizes: Vec<usize> = (1..=16).collect();
        sizes.extend([64, 4096, data.len()]);
        let verify = |op: Operation| {
            let mut reports = vec![
                (
                    "bytes".to_string(),
                    e.verify_bytes(op, Container::Fasta, &data).unwrap(),
                ),
                (
                    "path".to_string(),
                    e.verify_path(op, Container::Fasta, &path).unwrap(),
                ),
            ];
            for &size in &sizes {
                reports.push((
                    format!("reader {size}"),
                    e.verify_reader(op, Container::Fasta, Pieces { data: &data, size })
                        .unwrap(),
                ));
                let mut stream = e.stream(op, Container::Fasta);
                for chunk in data.chunks(size) {
                    stream.feed(chunk).unwrap();
                }
                reports.push((format!("stream {size}"), stream.finish().unwrap()));
            }
            reports
        };
        for (entry, report) in verify(Operation::Verify) {
            assert_eq!(
                report.first_error().map(|d| d.code),
                Some(code),
                "{name} verify {entry}"
            );
        }
        if !matches!(name, "fuzz-minimised" | "short-late-then-bad") {
            for (entry, report) in verify(Operation::Validate) {
                assert_eq!(
                    report.outcome,
                    Outcome::Valid,
                    "{name} validate {entry}: {:?}",
                    report.first_error()
                );
            }
        }
        for &size in &sizes {
            let pieces = || Pieces { data: &data, size };
            match e.seqcol_reader(pieces()) {
                Err(SeqColError::Framing(d)) => assert_eq!(d.code, code, "{name} {size}"),
                other => panic!("{name} seqcol {size}: {other:?}"),
            }
            match e.vital_stats_reader(pieces()) {
                Err(VitalStatsError::Framing(d)) => {
                    assert_eq!(d.code, windowed, "{name} {size}");
                }
                other => panic!("{name} vitalStats {size}: {other:?}"),
            }
            match e.strip_reader(Container::Fasta, pieces(), Vec::new()) {
                Err(StripError::Framing { diagnostic, .. }) => {
                    assert_eq!(diagnostic.code, code, "{name} {size}");
                }
                other => panic!("{name} strip {size}: {other:?}"),
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review of #289 (finding 2; spec 011 research R4): a parent whose framing
/// fails (a late FHR line) in gzip input that also has a gzip fault may be
/// raised by the reference as that gzip fault, so its reference text is
/// inexact; without a gzip fault it stays exact. Buffer and path alike.
#[test]
fn parent_framing_failure_with_gzip_fault_is_inexact() {
    use fair_bioheaders_tools::header_report::ReferenceParent;
    use fair_bioheaders_tools::{InputSource, ParentLinkOptions, ParentSource};
    use std::io::Write;
    let late = fasta(FHR21, ">s\nACGT\n;~genome: late\n");
    let gz = |data: &[u8]| {
        let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        e.write_all(data).unwrap();
        e.finish().unwrap()
    };
    let mut late_then_bad = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff, 0];
    let length = u16::try_from(late.len()).unwrap();
    late_then_bad.extend(length.to_le_bytes());
    late_then_bad.extend((!length).to_le_bytes());
    late_then_bad.extend_from_slice(&late);
    late_then_bad.push(0b111);
    let mut late_bad_crc = gz(&late);
    let n = late_bad_crc.len();
    late_bad_crc[n - 8] ^= 0xff;
    let target = fasta(FHR21, ">s\nACGT\n");
    let e = engine();
    let dir = std::env::temp_dir().join(format!("fh-parentexact-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data, exact) in [
        ("late-then-bad-deflate", late_then_bad, false),
        ("late-bad-crc", late_bad_crc, false),
        ("late-clean-gzip", gz(&late), true),
        ("late-plain", late.clone(), true),
    ] {
        let path = dir.join(name);
        std::fs::write(&path, &data).unwrap();
        for source in [InputSource::Bytes(&data), InputSource::Path(&path)] {
            let parents = [ParentSource {
                label: name,
                container: Container::Fasta,
                source,
            }];
            let report = e
                .verify_parent_links_sources(
                    InputSource::Bytes(&target),
                    &parents,
                    &ParentLinkOptions::default(),
                )
                .unwrap();
            match &report.parents[0].reference {
                ReferenceParent::Raised {
                    message,
                    message_exact,
                    ..
                } => {
                    assert!(message.contains("after sequence data"), "{name}: {message}");
                    assert_eq!(*message_exact, exact, "{name} {source:?}");
                }
                other => panic!("{name}: {other:?}"),
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Review of #289 (5a, 5b): container sniffing (`Auto`) and the GFF3 line-1
/// check (G1) give the whole input's result for every split, on verify
/// streams and strip readers. Sniffing reads past blank lines to the first
/// other byte (up to 64 KiB), so JSON after 16 or more blank bytes is JSON
/// however it arrives; a blank-led bad version line is G1 in pieces too.
#[test]
fn sniffing_and_gff3_line_one_are_split_independent() {
    let inputs: Vec<(Container, Vec<u8>)> = vec![
        (
            Container::Auto,
            b"                    {\"a\": 1}\n".to_vec(),
        ),
        (
            Container::Auto,
            b"\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n{\"schema\":\t\"x\"}\n".to_vec(),
        ),
        (Container::Auto, b"                 \ta: 1\n".to_vec()),
        (
            Container::Auto,
            b"\xef\xbb\xbf  \n\n\n\n\n\n\n\n\n\n\n\n\n\n[1]".to_vec(),
        ),
        (Container::Auto, b"   \n".to_vec()),
        (
            Container::Gff3,
            b"\t\t\t\t##gff-version 3x\n##sequence-region\n".to_vec(),
        ),
        (
            Container::Gff3,
            b"  ##gff-version 3\n#~a: 1\nchr1\t.\n".to_vec(),
        ),
        (Container::Gff3, b"\t##gff-versio".to_vec()),
        // Review of #291: line 1 settled by a blank last piece is data, so
        // the `#~` line after it is late (R10), as in the reference.
        (Container::Gff3, b" \t ##\n#~schema: x\n".to_vec()),
        (Container::Gff3, b"  ##\n#~aaaaaa".to_vec()),
    ];
    let strip_key =
        |r: Result<fair_bioheaders_tools::StripSummary, fair_bioheaders_tools::StripError>| match r
        {
            Ok(summary) => format!("ok {summary:?}"),
            Err(fair_bioheaders_tools::StripError::Framing { diagnostic, .. }) => {
                format!("framing {}", diagnostic.code)
            }
            Err(other) => format!("{other:?}"),
        };
    let e = engine();
    for (container, data) in inputs {
        let label = String::from_utf8_lossy(&data).into_owned();
        let whole = e.verify_bytes(Operation::Verify, container, &data).unwrap();
        let whole_strip = strip_key(e.strip_bytes(container, &data).map(|x| x.1));
        for size in 1..=data.len() {
            let mut stream = e.stream(Operation::Verify, container);
            for chunk in data.chunks(size) {
                stream.feed(chunk).unwrap();
            }
            assert_eq!(
                stream.finish().unwrap(),
                whole,
                "{label:?} verify chunk {size}"
            );
            let strip = e.strip_reader(container, Pieces { data: &data, size }, Vec::new());
            assert_eq!(
                strip_key(strip),
                whole_strip,
                "{label:?} strip chunk {size}"
            );
        }
    }
}

/// Review of #291 (findings 2 and 4): the sniffing bound and a GFF3 line 1
/// over the header-bytes limit, at sizes around 64 KiB, for verify and
/// strip. Blanks up to 65,535 bytes then JSON sniff as JSON; from 65,536
/// blank bytes sniffing stops (YAML). A 2 MB data line 1 passes every split.
#[test]
fn sniff_limit_and_long_gff3_line_one_at_large_splits() {
    let strip_key =
        |r: Result<fair_bioheaders_tools::StripSummary, fair_bioheaders_tools::StripError>| match r
        {
            Ok(summary) => format!("ok {summary:?}"),
            Err(fair_bioheaders_tools::StripError::Framing { diagnostic, .. }) => {
                format!("framing {}", diagnostic.code)
            }
            Err(other) => format!("{other:?}"),
        };
    let mut inputs: Vec<(Container, Vec<u8>, Option<Container>)> = Vec::new();
    for (blanks, sniffed) in [
        (65_535usize, Container::MetadataJson),
        (65_536, Container::MetadataYaml),
        (65_537, Container::MetadataYaml),
    ] {
        let mut data = vec![b'\n'; blanks];
        data.extend_from_slice(b"{\"a\": 1}\n");
        inputs.push((Container::Auto, data, Some(sniffed)));
    }
    let mut long = b"chr1\t".to_vec();
    long.extend(std::iter::repeat_n(b'A', 2_000_000));
    long.extend_from_slice(b"\nchr2\n");
    inputs.push((Container::Gff3, long, None));
    let e = engine();
    for (container, data, sniffed) in inputs {
        let whole = e.verify_bytes(Operation::Verify, container, &data).unwrap();
        if let Some(sniffed) = sniffed {
            assert_eq!(whole.container, sniffed, "{} bytes", data.len());
        }
        let whole_strip = strip_key(e.strip_bytes(container, &data).map(|x| x.1));
        for size in [1usize, 7, 4096, 65_535, 65_536, 65_537, data.len()] {
            if size == 1 && data.len() > 100_000 {
                continue;
            }
            let mut stream = e.stream(Operation::Verify, container);
            for chunk in data.chunks(size) {
                stream.feed(chunk).unwrap();
            }
            assert_eq!(
                stream.finish().unwrap(),
                whole,
                "{} bytes, chunk {size}",
                data.len()
            );
            let strip = e.strip_reader(container, Pieces { data: &data, size }, Vec::new());
            assert_eq!(
                strip_key(strip),
                whole_strip,
                "{} bytes, strip chunk {size}",
                data.len()
            );
        }
    }
}
