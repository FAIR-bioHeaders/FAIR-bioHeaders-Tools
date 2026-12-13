// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Tools#319 (decided 2026-12-13): of `header_bytes` and
//! `in_memory_decompressed_bytes`, a header block over both reports the limit
//! crossed first in byte order, however the input is split. Both count
//! header bytes (prefixes and line breaks included) from the start of the
//! block: `header_bytes` is crossed at header byte `header_bytes + 1`, the
//! in-memory limit, which charges each header byte `HEADER_COPIES` (3)
//! times, at header byte `in_memory_decompressed_bytes / 3 + 1`; a byte that
//! crosses both reports `LIMIT.header-bytes`.
//!
//! Every stream (verify and validate, bounded or not; strip; SeqCol, which
//! strips; vitalStats; the combine stream's first pass; convert) is fed the
//! input in pieces of every size from 1 byte to the whole input, plain and
//! gzip, and every whole-input call (bytes, reader, path) is made, at limits
//! where the header limit is crossed first, where the in-memory one is,
//! where one byte crosses both, and one byte either side of that. Metadata
//! inputs follow the same rule for `metadata_bytes` and the in-memory limit.
//! `large_inputs_agree` uses the issue's shape (a header line of 2 MiB) at
//! the engine's 64 KiB feed and 1 MiB read boundaries.

use fair_bioheaders_tools::framing::{HEADER_COPIES, header_bytes_crossed_at, memory_crossed_at};
use fair_bioheaders_tools::{
    CombineError, Container, Engine, EngineBuilder, LimitKind, Operation, Report, SeqColError,
    StripBytesError, StripError, Value, VerifyError, VitalStatsError,
};
use std::io::{Read, Write};
use std::path::PathBuf;

const HEADER: &str = "LIMIT.header-bytes";
const MEMORY: &str = "LIMIT.in-memory-decompressed-bytes";
const METADATA: &str = "LIMIT.metadata-bytes";

const FHR: &str = "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0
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

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// Letters from a small LCG, so the gzip member is not much shorter than
/// the input and its pieces cut the header line in many places.
fn noise(n: usize, seed: u64) -> String {
    let mut x = seed;
    (0..n)
        .map(|_| {
            x = x
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (b'a' + ((x >> 33) % 26) as u8) as char
        })
        .collect()
}

/// A FASTA whose header block is a short line, then one `long`-byte line
/// (line 2), then a record.
fn fasta(long: usize) -> Vec<u8> {
    let mut out = b";~short: x\n".to_vec();
    let lead = ";~note: ";
    out.extend_from_slice(lead.as_bytes());
    out.extend_from_slice(noise(long - lead.len() - 1, 7).as_bytes());
    out.push(b'\n');
    out.extend_from_slice(b">s\nACGT\n");
    out
}

fn engine(header_bytes: u64, memory: u64) -> Engine {
    EngineBuilder::new()
        .limit(LimitKind::HeaderBytes, header_bytes)
        .limit(LimitKind::InMemoryDecompressedBytes, memory)
        .build()
        .unwrap()
}

/// The code the rule expects for a header block crossing both limits.
fn expected(header_bytes: u64, memory: u64) -> &'static str {
    if header_bytes_crossed_at(header_bytes) <= memory_crossed_at(memory) {
        HEADER
    } else {
        MEMORY
    }
}

/// A scratch directory under the system's temporary directory ($TMPDIR),
/// removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("fh-319-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }

    fn write(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::write(&path, data).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn report_code<E: std::fmt::Debug>(report: Result<Report, E>) -> String {
    match report {
        Ok(r) => r
            .first_error()
            .map_or_else(|| "no error".to_owned(), |d| d.code.to_owned()),
        Err(e) => format!("failed: {e:?}"),
    }
}

fn strip_code<T>(r: Result<T, StripError>) -> String {
    match r {
        Ok(_) => "stripped".to_owned(),
        Err(StripError::Framing { diagnostic, .. }) => diagnostic.code.to_owned(),
        Err(e) => format!("failed: {e:?}"),
    }
}

fn seqcol_code<T>(r: Result<T, SeqColError>) -> String {
    match r {
        Ok(_) => "digested".to_owned(),
        Err(SeqColError::Framing(d)) | Err(SeqColError::Limit(d)) => d.code.to_owned(),
        Err(e) => format!("failed: {e:?}"),
    }
}

fn vital_code<T>(r: Result<T, VitalStatsError>) -> String {
    match r {
        Ok(_) => "stats".to_owned(),
        Err(VitalStatsError::Framing(d)) => d.code.to_owned(),
        Err(e) => format!("failed: {e:?}"),
    }
}

fn combine_code<T>(r: Result<T, CombineError>) -> String {
    match r {
        Ok(_) => "combined".to_owned(),
        Err(CombineError::Rejected(d)) => d.code.to_owned(),
        Err(e) => format!("failed: {e:?}"),
    }
}

/// A reader that returns at most `size` bytes a call.
struct Pieces<'a> {
    data: &'a [u8],
    size: usize,
}

impl Read for Pieces<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.data.len().min(self.size).min(buffer.len());
        buffer[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

/// Every stream's result for `input` fed in `size`-byte pieces, labelled.
fn streams(e: &Engine, record: &Value, input: &[u8], size: usize) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for (label, op) in [
        ("verify stream", Operation::Verify),
        ("validate stream", Operation::Validate),
    ] {
        let mut s = e.stream(op, Container::Fasta);
        let mut failed = None;
        for piece in input.chunks(size) {
            if let Err(err) = s.feed(piece) {
                failed = Some(format!("failed: {err:?}"));
                break;
            }
        }
        out.push((label, failed.unwrap_or_else(|| report_code(s.finish()))));
    }
    for (label, op) in [
        ("bounded verify stream", Operation::Verify),
        ("bounded validate stream", Operation::Validate),
    ] {
        let mut s = e.stream(op, Container::Fasta).bounded();
        let mut failed = None;
        for piece in input.chunks(size) {
            if let Err(err) = s.try_feed(piece) {
                failed = Some(format!("failed: {err:?}"));
                break;
            }
        }
        out.push((
            label,
            failed.unwrap_or_else(|| report_code::<VerifyError>(s.try_finish())),
        ));
    }
    // Strip, each piece's unconsumed rest fed again.
    let strip = (|| {
        let mut s = e.stripper(Container::Fasta)?;
        let mut sink = Vec::new();
        for piece in input.chunks(size) {
            let mut rest = piece;
            while !rest.is_empty() {
                let n = s.feed(rest, &mut sink)?;
                rest = &rest[n..];
                sink.clear();
            }
        }
        s.finish(&mut sink)
    })();
    out.push(("strip stream", strip_code(strip)));
    out.push((
        "seqcol (chunked reader)",
        seqcol_code(e.seqcol_reader(Pieces { data: input, size })),
    ));
    out.push((
        "verify (chunked reader)",
        report_code(e.verify_reader(
            Operation::Verify,
            Container::Fasta,
            Pieces { data: input, size },
        )),
    ));
    let vital = (|| {
        let mut s = e.vital_stats_stream()?;
        for piece in input.chunks(size) {
            s.update(piece)?;
        }
        s.finish()
    })();
    out.push(("vitalStats stream", vital_code(vital)));
    // The combine stream's first pass frames the sequence: its rejection
    // comes at a hash or at the pass's end.
    let combine = (|| {
        let mut s = e.combine_stream(record, Container::Fasta)?;
        for piece in input.chunks(size) {
            s.hash(piece)?;
        }
        s.end_hash()
    })();
    out.push(("combine stream", combine_code(combine)));
    let convert = (|| {
        let mut s = e.convert_stream(Container::Fasta, Container::MetadataYaml);
        for piece in input.chunks(size) {
            if s.feed(piece)
                .map_err(|err| CombineError::OutOfMemory(format!("{err:?}")))?
                == fair_bioheaders_tools::Progress::Complete
            {
                break;
            }
        }
        s.finish()
    })();
    out.push(("convert stream", combine_code(convert)));
    out
}

/// Every whole-input call's result (bytes, and a file of them by path).
fn whole(e: &Engine, record: &Value, input: &[u8], dir: &Scratch) -> Vec<(&'static str, String)> {
    let file = dir.write("input", input);
    let output = dir.0.join("output");
    let out = vec![
        (
            "verify_bytes",
            report_code(e.verify_bytes(Operation::Verify, Container::Fasta, input)),
        ),
        (
            "validate verify_bytes",
            report_code(e.verify_bytes(Operation::Validate, Container::Fasta, input)),
        ),
        (
            "try_verify_bytes",
            report_code(e.try_verify_bytes(Operation::Verify, Container::Fasta, input)),
        ),
        (
            "verify_path",
            report_code(e.verify_path(Operation::Verify, Container::Fasta, &file)),
        ),
        (
            "validate verify_path",
            report_code(e.verify_path(Operation::Validate, Container::Fasta, &file)),
        ),
        (
            "strip_bytes",
            strip_code(e.strip_bytes(Container::Fasta, input)),
        ),
        (
            "try_strip_bytes",
            match e.try_strip_bytes(Container::Fasta, input) {
                Err(StripBytesError::Strip(s)) => strip_code::<()>(Err(s)),
                Ok(_) => "stripped".to_owned(),
                Err(other) => format!("failed: {other:?}"),
            },
        ),
        (
            "strip_path",
            strip_code(e.strip_path(Container::Fasta, &file, &output)),
        ),
        ("seqcol_bytes", seqcol_code(e.seqcol_bytes(input))),
        (
            "seqcol (file)",
            seqcol_code(e.seqcol_reader(std::fs::File::open(&file).unwrap())),
        ),
        ("vital_stats_bytes", vital_code(e.vital_stats_bytes(input))),
        (
            "vital_stats_reader (file)",
            vital_code(e.vital_stats_reader(std::fs::File::open(&file).unwrap())),
        ),
        (
            "combine_bytes",
            combine_code(e.combine_bytes(
                FHR.as_bytes(),
                Container::MetadataYaml,
                input,
                Container::Fasta,
            )),
        ),
        (
            "combine_stream_bytes",
            combine_code(
                e.combine_stream_bytes(FHR.as_bytes(), Container::MetadataYaml, Container::Fasta)
                    .and_then(|mut s| {
                        s.hash(input)?;
                        s.end_hash()
                    }),
            ),
        ),
        (
            "combine_path",
            combine_code(e.combine_path(record, &file, Container::Fasta, &output, &[])),
        ),
        (
            "convert_bytes",
            combine_code(e.convert_bytes(input, Container::Fasta, Container::MetadataYaml)),
        ),
        (
            "try_convert_bytes",
            combine_code(e.try_convert_bytes(input, Container::Fasta, Container::MetadataYaml)),
        ),
        (
            "read_metadata_path",
            combine_code(e.read_metadata_path(Container::Fasta, &file)),
        ),
    ];
    let _ = std::fs::remove_file(&output);
    out
}

fn assert_all(results: &[(&'static str, String)], want: &str, context: &str) {
    for (label, got) in results {
        assert_eq!(got, want, "{label}: {context}");
    }
}

/// The header limits as (`header_bytes`, `in_memory_decompressed_bytes`):
/// header first, in-memory first, one byte crossing both (twice: the
/// in-memory limit rounds down), and one byte either side of that.
const LIMITS: [(u64, u64); 6] = [
    (300, 2700), // header byte 301, in-memory byte 901
    (900, 900),  // in-memory byte 301, header byte 901
    (300, 900),  // both at byte 301
    (300, 902),  // both at byte 301 (902 / 3 = 300)
    (300, 903),  // header byte 301, in-memory byte 302
    (300, 899),  // in-memory byte 300, header byte 301
];

#[test]
fn the_crossing_points() {
    assert_eq!(HEADER_COPIES, 3);
    assert_eq!(header_bytes_crossed_at(300), 301);
    assert_eq!(memory_crossed_at(900), 301);
    assert_eq!(memory_crossed_at(902), 301);
    assert_eq!(memory_crossed_at(903), 302);
    assert_eq!(memory_crossed_at(899), 300);
    assert_eq!(header_bytes_crossed_at(u64::MAX), u64::MAX);
    assert_eq!(memory_crossed_at(u64::MAX), u64::MAX / 3 + 1);
    let wanted: Vec<_> = LIMITS.iter().map(|(h, m)| expected(*h, *m)).collect();
    assert_eq!(wanted, [HEADER, MEMORY, HEADER, HEADER, HEADER, MEMORY]);
}

/// Every stream, at every piece size from 1 byte to the whole input, plain
/// and gzip, and every whole-input call give the limit crossed first.
#[test]
fn every_piece_size_reports_the_first_limit_crossed() {
    let plain = fasta(1100);
    let gz = gzip(&plain);
    let dir = Scratch::new("sweep");
    for (header_bytes, memory) in LIMITS {
        let e = engine(header_bytes, memory);
        let record = e
            .read_metadata(Container::MetadataYaml, FHR.as_bytes())
            .unwrap();
        let want = expected(header_bytes, memory);
        for (transport, input) in [("plain", &plain), ("gzip", &gz)] {
            let context = format!("{transport}, header_bytes {header_bytes}, memory {memory}");
            assert_all(&whole(&e, &record, input, &dir), want, &context);
            for size in 1..=input.len() {
                assert_all(
                    &streams(&e, &record, input, size),
                    want,
                    &format!("{context}, pieces of {size}"),
                );
            }
        }
    }
}

/// The rule counts the whole header block: a short line before the long one
/// is charged too, and the line reported is the one where the limit is
/// crossed.
#[test]
fn the_reported_line_is_where_the_first_limit_is_crossed() {
    let plain = fasta(1100);
    for (header_bytes, memory) in LIMITS {
        let e = engine(header_bytes, memory);
        for size in [1, 2, 3, 11, 12, 300, 301, plain.len()] {
            let mut s = e.stream(Operation::Verify, Container::Fasta);
            for piece in plain.chunks(size) {
                s.feed(piece).unwrap();
            }
            let report = s.finish().unwrap();
            let first = report.first_error().unwrap();
            assert_eq!(first.code, expected(header_bytes, memory));
            assert_eq!(
                first.location.header_line,
                Some(2),
                "{header_bytes} {memory} {size}"
            );
            // The messages name the limits, never the bytes counted.
            let message = if first.code == HEADER {
                format!(
                    "FHR header lines exceed the {} MiB size limit",
                    header_bytes >> 20
                )
            } else {
                format!(
                    "FHR header lines held in memory ({HEADER_COPIES} copies) exceed the \
                     in-memory limit of {memory} bytes"
                )
            };
            assert_eq!(first.message, message);
        }
    }
}

/// The issue's shape: a 2 MiB header line, the default `header_bytes` (1
/// MiB) and an in-memory limit of 70,000 bytes (crossed at header byte
/// 23,334), read whole (64 KiB feeds), by path (1 MiB reads) and in pieces
/// of 1 MiB and more; and in-memory limits that cross with the default
/// `header_bytes` at 1 MiB + 1, or one byte either side of it.
#[test]
fn large_inputs_agree() {
    let plain = fasta(2 << 20);
    let gz = gzip(&plain);
    let dir = Scratch::new("large");
    let mib = 1u64 << 20;
    for (header_bytes, memory) in [
        (mib, 70_000),         // in-memory at header byte 23,334
        (mib, 3 * mib),        // both at 1 MiB + 1
        (mib, 3 * mib + 2),    // both at 1 MiB + 1 (rounded down)
        (mib, 3 * mib + 3),    // header at 1 MiB + 1, in-memory a byte later
        (mib, 3 * mib - 1),    // in-memory at 1 MiB, a byte before the header
        (65_536, 3 * mib + 2), // header at 64 KiB + 1
    ] {
        let e = engine(header_bytes, memory);
        let record = e
            .read_metadata(Container::MetadataYaml, FHR.as_bytes())
            .unwrap();
        let want = expected(header_bytes, memory);
        for (transport, input) in [("plain", &plain), ("gzip", &gz)] {
            let context = format!("{transport}, header_bytes {header_bytes}, memory {memory}");
            assert_all(&whole(&e, &record, input, &dir), want, &context);
            let len = input.len();
            for size in [
                4096,
                65_536,
                65_537,
                1 << 20,
                (1 << 20) + 1,
                3 << 20,
                len - 1,
                len,
            ] {
                assert_all(
                    &streams(&e, &record, input, size.clamp(1, len)),
                    want,
                    &format!("{context}, pieces of {size}"),
                );
            }
        }
    }
}

/// Metadata inputs: `metadata_bytes` and the in-memory limit both count the
/// bytes held, so the one crossed first is reported (`metadata_bytes` when
/// one byte crosses both), whole or in pieces of any size.
#[test]
fn metadata_reports_the_first_limit_crossed() {
    let mut yaml = FHR.as_bytes().to_vec();
    yaml.extend_from_slice(format!("description: {}\n", noise(700, 3)).as_bytes());
    let gz = gzip(&yaml);
    let dir = Scratch::new("metadata");
    for (metadata, memory, want) in [
        (400, 600, METADATA),
        (600, 400, MEMORY),
        (400, 400, METADATA),
        (401, 400, MEMORY),
        (400, 401, METADATA),
    ] {
        let e = EngineBuilder::new()
            .limit(LimitKind::MetadataBytes, metadata)
            .limit(LimitKind::InMemoryDecompressedBytes, memory)
            .build()
            .unwrap();
        for (transport, input) in [("plain", &yaml), ("gzip", &gz)] {
            let context = format!("{transport}, metadata {metadata}, memory {memory}");
            let file = dir.write("metadata.yaml", input);
            for op in [Operation::Verify, Operation::Validate] {
                let c = Container::MetadataYaml;
                assert_eq!(report_code(e.verify_bytes(op, c, input)), want, "{context}");
                assert_eq!(report_code(e.verify_path(op, c, &file)), want, "{context}");
                for size in 1..=input.len() {
                    let mut s = e.stream(op, c);
                    for piece in input.chunks(size) {
                        s.feed(piece).unwrap();
                    }
                    assert_eq!(report_code(s.finish()), want, "{context}, pieces of {size}");
                    let mut s = e.stream(op, c).bounded();
                    for piece in input.chunks(size) {
                        s.try_feed(piece).unwrap();
                    }
                    assert_eq!(
                        report_code::<VerifyError>(s.try_finish()),
                        want,
                        "{context}, pieces of {size}"
                    );
                }
            }
            for size in [1, 7, 400, input.len()] {
                let mut s = e.convert_stream(Container::MetadataYaml, Container::MetadataJson);
                for piece in input.chunks(size) {
                    s.feed(piece).unwrap();
                }
                assert_eq!(
                    combine_code(s.finish()),
                    want,
                    "{context}, pieces of {size}"
                );
            }
            assert_eq!(
                combine_code(e.read_metadata_path(Container::MetadataYaml, &file)),
                want,
                "{context}"
            );
        }
    }
}

#[test]
fn dump_old() {
    let dir = Scratch::new("dump");
    for (long, h, m) in [
        (2usize << 20, 1u64 << 20, 70_000u64),
        (1100, 900, 900),
        (1100, 300, 899),
    ] {
        let plain = fasta(long);
        let e = engine(h, m);
        let record = e
            .read_metadata(Container::MetadataYaml, FHR.as_bytes())
            .unwrap();
        for (t, input) in [("plain", plain.clone()), ("gzip", gzip(&plain))] {
            for (label, got) in whole(&e, &record, &input, &dir) {
                eprintln!("DUMP {long} {h} {m} {t} {label}: {got}");
            }
        }
    }
}
