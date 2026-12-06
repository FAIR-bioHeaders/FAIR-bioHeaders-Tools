// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/018: a Validate of the whole input (`Engine::validate_whole`,
//! `validate_whole_path`, `validate_whole_reader`, `validate_whole_stream`) frames and decodes the input as Verify
//! does, so its framing- and YAML-layer outcome and its metadata are
//! Verify's on the same bytes, for every entry point and split; it computes
//! no digest and reports the checksum layer `not_run(not-requested)`.

use fair_bioheaders_tools::{
    Container, Engine, EngineBuilder, InputSource, Layer, LayerStatus, LimitKind, NotRunReason,
    Operation, Outcome, Progress, Report, ops,
};
use std::io::Write;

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

/// `metadata` as a header with `prefix`, a correct checksum, then `body`;
/// `preamble` comes first and is covered too (a GFF3 version line).
fn file(prefix: &str, preamble: &str, metadata: &str, body: &str) -> Vec<u8> {
    let header: String = metadata.lines().map(|l| format!("{prefix}{l}\n")).collect();
    let digest = ops::sha512_256_base64(format!("{preamble}{header}{body}").as_bytes());
    format!("{preamble}{header}{prefix}checksum: {digest}\n{body}").into_bytes()
}

fn fasta(body: &str) -> Vec<u8> {
    file(";~", "", FHR21, body)
}

fn gz(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// BGZF-like: one member per `block` bytes, then the empty EOF block.
fn bgzf(data: &[u8], block: usize) -> Vec<u8> {
    let mut out = Vec::new();
    for piece in data.chunks(block) {
        out.extend(gz(piece));
    }
    out.extend(gz(b""));
    out
}

/// A member with an FHCRC header CRC (damaged when `bad`).
fn fhcrc(data: &[u8], bad: bool) -> Vec<u8> {
    let plain = gz(data);
    let mut header = plain[..10].to_vec();
    header[3] |= 2;
    let mut crc = flate2::Crc::new();
    crc.update(&header);
    let mut sum = (crc.sum() & 0xffff) as u16;
    if bad {
        sum ^= 1;
    }
    let mut out = header;
    out.extend(sum.to_le_bytes());
    out.extend_from_slice(&plain[10..]);
    out
}

/// A late `;~` line in a FASTA body at about `at` bytes, after `newline`.
fn late_at(at: usize, newline: &str) -> Vec<u8> {
    let filler = "ACGT\n".repeat(at / 5);
    fasta(&format!(">s\n{filler}{newline};~genome: late\n"))
}

/// The inputs: valid ones and every framing, transport and YAML failure.
fn inputs() -> Vec<(String, Vec<u8>, Container)> {
    let big = "ACGTACGTAC\n".repeat(200_000); // 2.2 MB of body
    let mut v: Vec<(String, Vec<u8>, Container)> = Vec::new();
    let mut add = |name: &str, data: Vec<u8>, c: Container| v.push((name.into(), data, c));
    let valid = fasta(">s\nACGT\n");
    add("valid", valid.clone(), Container::Fasta);
    add("valid-auto", valid.clone(), Container::Auto);
    add("valid-big", fasta(&format!(">s\n{big}")), Container::Fasta);
    add("header-only", fasta(""), Container::Fasta);
    add("no-header", b">s\nACGT\n".to_vec(), Container::Fasta);
    add("empty", Vec::new(), Container::Fasta);
    add("short-auto", b";~a: 1\n".to_vec(), Container::Auto);
    let mut tampered = fasta(">s\nACGT\n");
    let n = tampered.len();
    tampered[n - 2] = b'A';
    add("tampered-payload", tampered.clone(), Container::Fasta);
    add("tampered-payload-gzip", gz(&tampered), Container::Fasta);
    add("late-lf", late_at(0, ""), Container::Fasta);
    add(
        "late-cr",
        fasta(">s\nAC\r;~genome: late\n"),
        Container::Fasta,
    );
    add(
        "late-crlf",
        fasta(">s\r\nAC\r\n;~genome: late\r\n"),
        Container::Fasta,
    );
    add("late-deep", late_at(3 << 20, ""), Container::Fasta);
    add("late-deep-auto", late_at(3 << 20, ""), Container::Auto);
    add("late-gzip", gz(&late_at(3 << 20, "")), Container::Fasta);
    add(
        "late-bgzf",
        bgzf(&late_at(1 << 18, ""), 0xff00),
        Container::Fasta,
    );
    add(
        "late-gfa",
        file("#~", "", FHR21, "S\ts1\tACGT\n#~genome: late\n"),
        Container::Gfa,
    );
    add(
        "late-gff3",
        file(
            "#~",
            "##gff-version 3\n",
            FHR21,
            "chr1\t.\tgene\t1\t2\t.\t+\t.\tID=g\n#~genome: late\n",
        ),
        Container::Gff3,
    );
    add(
        "valid-gfa",
        file("#~", "", FHR21, "S\ts1\tACGT\n"),
        Container::Gfa,
    );
    add(
        "valid-gff3",
        file(
            "#~",
            "##gff-version 3\n",
            FHR21,
            "chr1\t.\tgene\t1\t2\t.\t+\t.\tID=g\n",
        ),
        Container::Gff3,
    );
    add(
        "gff3-bad-version",
        b"##gff-version 2\n#~a: 1\n".to_vec(),
        Container::Gff3,
    );
    let mut bom = b"\xef\xbb\xbf".to_vec();
    bom.extend(&valid);
    add("bom", bom, Container::Fasta);
    add(
        "yaml-duplicate-key",
        b";~a: 1\n;~a: 2\n>s\nAC\n".to_vec(),
        Container::Fasta,
    );
    add(
        "invalid-utf8-header",
        b";~a: \xff\n>s\nAC\n".to_vec(),
        Container::Fasta,
    );
    add("gzip", gz(&valid), Container::Fasta);
    add("gzip-auto", gz(&valid), Container::Auto);
    add(
        "bgzf",
        bgzf(&fasta(&format!(">s\n{big}")), 0xff00),
        Container::Fasta,
    );
    let mut members = gz(&valid[..40]);
    members.extend(gz(&valid[40..]));
    add("members", members.clone(), Container::Fasta);
    let mut padded = members.clone();
    padded.extend([0u8; 7]);
    add("nul-padding", padded, Container::Fasta);
    let mut trailing = members.clone();
    trailing.extend(b"x");
    add("trailing-garbage", trailing, Container::Fasta);
    add(
        "truncated",
        members[..members.len() - 4].to_vec(),
        Container::Fasta,
    );
    let mut bad_crc = gz(&fasta(&format!(">s\n{big}")));
    let n = bad_crc.len();
    bad_crc[n - 8] ^= 0xff;
    add("crc-mismatch-after-header", bad_crc, Container::Fasta);
    let mut bad_size = gz(&valid);
    let n = bad_size.len();
    bad_size[n - 1] ^= 0x01;
    add("isize-mismatch", bad_size, Container::Fasta);
    add("fhcrc", fhcrc(&valid, false), Container::Fasta);
    add("fhcrc-bad", fhcrc(&valid, true), Container::Fasta);
    // Invalid deflate data after the header block (a stored block, then
    // the reserved block type 3).
    let body = fasta(">s\nACGT\n");
    let mut member = vec![0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 0xff, 0];
    let length = u16::try_from(body.len()).unwrap();
    member.extend(length.to_le_bytes());
    member.extend((!length).to_le_bytes());
    member.extend_from_slice(&body);
    member.push(0b111);
    add("bad-deflate-after-header", member, Container::Fasta);
    v
}

/// Everything of a report that is not the checksum layer.
fn projection(report: &Report) -> String {
    let layers: Vec<_> = report
        .layers
        .iter()
        .filter(|l| l.layer != Layer::Checksum)
        .collect();
    let diagnostics: Vec<_> = report
        .diagnostics
        .iter()
        .filter(|d| d.layer != Layer::Checksum && d.code != "NOTRUN.required-layer")
        .collect();
    format!(
        "{layers:?}\n{diagnostics:?}\n{:?}\n{:?}\n{:?}",
        report.metadata, report.selection, report.container
    )
}

/// Every entry point and split of a whole-input Validate of `data`.
fn whole_reports(
    e: &Engine,
    data: &[u8],
    c: Container,
    path: &std::path::Path,
) -> Vec<(String, Report)> {
    let mut out = vec![
        (
            "bytes".to_string(),
            e.validate_whole(c, InputSource::Bytes(data)).unwrap(),
        ),
        (
            "path".to_string(),
            e.validate_whole(c, InputSource::Path(path)).unwrap(),
        ),
        (
            "path-reader".to_string(),
            e.validate_whole_path(c, path).unwrap(),
        ),
        (
            "reader".to_string(),
            e.validate_whole_reader(c, data).unwrap(),
        ),
    ];
    // Odd sizes for every input, large ones included (#289/#291: a split
    // inside a line, a gzip member header or trailer, or the header block's
    // end), and every size up to 64 for the small ones.
    let mut sizes = vec![1, 7, 63, 4093, 4096, 65_537, 1 << 20, data.len().max(1)];
    if data.len() <= 4096 {
        sizes.extend(2..=data.len().min(64));
    }
    for size in sizes {
        let mut stream = e.validate_whole_stream(c);
        let mut verify = e.stream(Operation::Verify, c);
        let (mut first, mut verify_first) = (None, None);
        for (i, chunk) in data.chunks(size).enumerate() {
            if stream.feed(chunk).unwrap() == Progress::Complete && first.is_none() {
                first = Some(i);
            }
            if verify.feed(chunk).unwrap() == Progress::Complete && verify_first.is_none() {
                verify_first = Some(i);
            }
        }
        // Complete at the same chunk as Verify on the same split, and only
        // after a failure.
        assert_eq!(first, verify_first, "chunk {size}");
        let report = stream.finish().unwrap();
        if first.is_some() {
            assert_ne!(report.outcome, Outcome::Valid, "chunk {size}");
        }
        out.push((format!("stream {size}"), report));
    }
    out
}

#[test]
fn validate_whole_matches_verify_outside_the_checksum_layer() {
    let e = Engine::new().unwrap();
    let dir = std::env::temp_dir().join(format!("fh-whole-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, data, c) in inputs() {
        let path = dir.join(&name);
        std::fs::write(&path, &data).unwrap();
        let verify = e.verify_bytes(Operation::Verify, c, &data).unwrap();
        let expected = projection(&verify);
        for (entry, report) in whole_reports(&e, &data, c, &path) {
            assert_eq!(projection(&report), expected, "{name} {entry}");
            assert_eq!(report.checksum, None, "{name} {entry}");
            let checksum = report.layer(Layer::Checksum);
            assert_eq!(checksum.status, LayerStatus::NotRun, "{name} {entry}");
            assert_eq!(
                checksum.not_run_reason,
                Some(NotRunReason::NotRequested),
                "{name} {entry}"
            );
            // Verify's only extra findings are in the checksum layer.
            let verify_rest = verify.diagnostics.iter().any(|d| {
                d.severity == fair_bioheaders_tools::Severity::Error
                    && d.layer != Layer::Checksum
                    && d.code != "NOTRUN.required-layer"
            });
            if !verify_rest && verify.layer(Layer::Framing).status == LayerStatus::Pass {
                assert_eq!(report.outcome, Outcome::Valid, "{name} {entry}");
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without body findings, a whole-input Validate is the header-only
/// Validate; with them, header-only Validate stays valid (unchanged) while
/// the whole-input one reports them.
#[test]
fn validate_whole_adds_only_body_findings_to_validate() {
    let e = Engine::new().unwrap();
    let body_findings = [
        ("crc-mismatch-after-header", "R1.gzip-crc-mismatch"),
        ("trailing-garbage", "R1.gzip-trailing-garbage"),
        ("truncated", "R1.gzip-truncated"),
        ("isize-mismatch", "R1.gzip-length-mismatch"),
        ("bad-deflate-after-header", "R1.gzip-bad-data"),
    ];
    for (name, data, c) in inputs() {
        let header_only = e.verify_bytes(Operation::Validate, c, &data).unwrap();
        let whole = e.validate_whole(c, InputSource::Bytes(&data)).unwrap();
        let late = name
            .starts_with("late-")
            .then_some((name.as_str(), "R10.late-header"));
        match body_findings
            .iter()
            .copied()
            .find(|(n, _)| *n == name)
            .or(late)
        {
            Some((_, code)) => {
                // Header-only Validate never sees the body finding (some
                // inputs fail it for header reasons, such as an FHR header
                // in a GFF3).
                assert!(
                    !header_only
                        .diagnostics
                        .iter()
                        .any(|d| d.layer == Layer::Framing),
                    "{name}"
                );
                assert_eq!(whole.outcome, Outcome::Invalid, "{name}");
                let first = whole.first_error().unwrap();
                if code == "R1.gzip-trailing-garbage" {
                    assert_eq!(first.rule, Some("R1"), "{name}");
                } else {
                    assert_eq!(first.code, code, "{name}");
                }
            }
            None => assert_eq!(
                format!(
                    "{:?}",
                    (
                        &whole.outcome,
                        &whole.layers,
                        &whole.diagnostics,
                        &whole.metadata
                    )
                ),
                format!(
                    "{:?}",
                    (
                        &header_only.outcome,
                        &header_only.layers,
                        &header_only.diagnostics,
                        &header_only.metadata
                    )
                ),
                "{name}"
            ),
        }
    }
}

/// Validate-only's payload behaviour stays separate from verify's: a
/// tampered payload under a valid header is valid without the checksum and
/// a checksum mismatch (R3) with it.
#[test]
fn tampered_payload_is_valid_without_the_checksum() {
    let e = Engine::new().unwrap();
    for (name, data, c) in inputs() {
        if !name.starts_with("tampered-payload") {
            continue;
        }
        let whole = e.validate_whole(c, InputSource::Bytes(&data)).unwrap();
        assert_eq!(whole.outcome, Outcome::Valid, "{name}");
        let verify = e.verify_bytes(Operation::Verify, c, &data).unwrap();
        assert_eq!(
            verify.first_error().unwrap().code,
            "R3.checksum-mismatch",
            "{name}"
        );
    }
}

/// Limits are framing-layer outcomes in both, and refusals of a path that is
/// not a regular file are the same as for every other path read.
#[test]
fn limits_and_paths() {
    let e = EngineBuilder::new()
        .limit(LimitKind::HeaderBytes, 64)
        .build()
        .unwrap();
    let data = fasta(">s\nACGT\n");
    let verify = e
        .verify_bytes(Operation::Verify, Container::Fasta, &data)
        .unwrap();
    let whole = e
        .validate_whole(Container::Fasta, InputSource::Bytes(&data))
        .unwrap();
    assert_eq!(whole.outcome, Outcome::Limit);
    assert_eq!(projection(&whole), projection(&verify));
    let dir = std::env::temp_dir();
    // An `InputSource` path must name a regular file, as in a batch.
    assert!(matches!(
        e.validate_whole(Container::Fasta, InputSource::Path(&dir)),
        Err(fair_bioheaders_tools::EngineError::InvalidArgument { .. })
    ));
    let missing = dir.join(format!("fh-whole-missing-{}", std::process::id()));
    assert!(matches!(
        e.validate_whole(Container::Fasta, InputSource::Path(&missing)),
        Err(fair_bioheaders_tools::EngineError::Io { .. })
    ));
    // `validate_whole_path` opens and reads a path as `verify_path` does.
    for path in [&dir, &missing] {
        let whole = e.validate_whole_path(Container::Fasta, path);
        for op in [Operation::Validate, Operation::Verify] {
            let other = e.verify_path(op, Container::Fasta, path);
            assert_eq!(
                format!("{:?}", whole.as_ref().err()),
                format!("{:?}", other.as_ref().err()),
                "{}",
                path.display()
            );
        }
    }
}

/// A FIFO and a character device are read by `validate_whole_path` as by
/// `verify_path`: to their end.
#[cfg(unix)]
#[test]
fn validate_whole_path_reads_what_verify_path_reads() {
    let e = Engine::new().unwrap();
    let null = std::path::Path::new("/dev/null");
    let whole = e.validate_whole_path(Container::Fasta, null).unwrap();
    let verify = e
        .verify_path(Operation::Verify, Container::Fasta, null)
        .unwrap();
    assert_eq!(projection(&whole), projection(&verify));

    let dir = std::env::temp_dir().join(format!("fh-whole-fifo-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let fifo = dir.join("fifo");
    let status = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(status.success());
    for (name, data, c) in inputs() {
        if data.len() > 1 << 16 {
            continue;
        }
        let writer = {
            let (fifo, data) = (fifo.clone(), data.clone());
            std::thread::spawn(move || {
                let mut f = std::fs::OpenOptions::new().write(true).open(fifo).unwrap();
                // The reader may stop at a failure; a broken pipe is fine.
                let _ = f.write_all(&data);
            })
        };
        let whole = e.validate_whole_path(c, &fifo).unwrap();
        writer.join().unwrap();
        let verify = e.verify_bytes(Operation::Verify, c, &data).unwrap();
        assert_eq!(projection(&whole), projection(&verify), "{name}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
