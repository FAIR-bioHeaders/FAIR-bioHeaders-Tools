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

use fair_bioheaders_tools::{
    CombineError, Container, Engine, EngineBuilder, FhgmContract, FhgmError, FhgmOptions,
    LimitKind, Operation, Report, SeqColError, StripBytesError, StripError, Value, VerifyError,
    VitalStatsError,
};
use std::io::{Read, Write};
use std::path::PathBuf;

const HEADER: &str = "LIMIT.header-bytes";
const MEMORY: &str = "LIMIT.in-memory-decompressed-bytes";
const METADATA: &str = "LIMIT.metadata-bytes";
const LINES: &str = "LIMIT.header-lines";
/// The copies of each header byte the in-memory limit charges.
const HEADER_COPIES: u64 = 3;

/// The header byte at which `header_bytes` H is crossed: the first past it.
fn header_at(h: u64) -> u64 {
    h + 1
}

/// The header byte at which the in-memory limit M is crossed: the first n
/// whose charge, 3n, is over M (computed here, not with the crate's
/// function: the smallest n with 3n >= M + 1).
fn memory_at(m: u64) -> u64 {
    (m + 1).div_ceil(HEADER_COPIES)
}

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
    if header_at(header_bytes) <= memory_at(memory) {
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
    streams_of(&FASTA, e, record, input, size)
}

/// How a shape is read: the container the reading calls are given (`Auto`
/// to sniff it), the one combine and convert are given, and the metadata
/// combine stamps.
struct Kinds {
    read: Container,
    named: Container,
    metadata: &'static str,
    /// Whether the writers (combine, convert) and the FASTA-only calls run
    /// too, or only verify and strip.
    all: bool,
}

const FASTA: Kinds = Kinds {
    read: Container::Fasta,
    named: Container::Fasta,
    metadata: FHR,
    all: true,
};

/// [`streams`] for any container.
fn streams_of(
    k: &Kinds,
    e: &Engine,
    record: &Value,
    input: &[u8],
    size: usize,
) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let fasta = k.all && k.named == Container::Fasta;
    for (label, op) in [
        ("verify stream", Operation::Verify),
        ("validate stream", Operation::Validate),
    ] {
        let mut s = e.stream(op, k.read);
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
        let mut s = e.stream(op, k.read).bounded();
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
        let mut s = e.stripper(k.read)?;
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
    if fasta {
        out.push((
            "seqcol (chunked reader)",
            seqcol_code(e.seqcol_reader(Pieces { data: input, size })),
        ));
    }
    out.push((
        "verify (chunked reader)",
        report_code(e.verify_reader(Operation::Verify, k.read, Pieces { data: input, size })),
    ));
    if fasta {
        let vital = (|| {
            let mut s = e.vital_stats_stream()?;
            for piece in input.chunks(size) {
                s.update(piece)?;
            }
            s.finish()
        })();
        out.push(("vitalStats stream", vital_code(vital)));
    }
    if k.all {
        // The combine stream's first pass frames the sequence: its rejection
        // comes at a hash or at the pass's end.
        let combine = (|| {
            let mut s = e.combine_stream(record, k.named)?;
            for piece in input.chunks(size) {
                s.hash(piece)?;
            }
            s.end_hash()
        })();
        out.push(("combine stream", combine_code(combine)));
        let convert = (|| {
            let mut s = e.convert_stream(k.named, Container::MetadataYaml);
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
    }
    out
}

/// Every whole-input call's result (bytes, and a file of them by path).
fn whole(e: &Engine, record: &Value, input: &[u8], dir: &Scratch) -> Vec<(&'static str, String)> {
    whole_of(&FASTA, e, record, input, dir)
}

/// [`whole`] for any container.
fn whole_of(
    k: &Kinds,
    e: &Engine,
    record: &Value,
    input: &[u8],
    dir: &Scratch,
) -> Vec<(&'static str, String)> {
    let fasta = k.all && k.named == Container::Fasta;
    let file = dir.write("input", input);
    let output = dir.0.join("output");
    let mut out = vec![
        (
            "verify_bytes",
            report_code(e.verify_bytes(Operation::Verify, k.read, input)),
        ),
        (
            "validate verify_bytes",
            report_code(e.verify_bytes(Operation::Validate, k.read, input)),
        ),
        (
            "try_verify_bytes",
            report_code(e.try_verify_bytes(Operation::Verify, k.read, input)),
        ),
        (
            "verify_path",
            report_code(e.verify_path(Operation::Verify, k.read, &file)),
        ),
        (
            "validate verify_path",
            report_code(e.verify_path(Operation::Validate, k.read, &file)),
        ),
        ("strip_bytes", strip_code(e.strip_bytes(k.read, input))),
        (
            "try_strip_bytes",
            match e.try_strip_bytes(k.read, input) {
                Err(StripBytesError::Strip(s)) => strip_code::<()>(Err(s)),
                Ok(_) => "stripped".to_owned(),
                Err(other) => format!("failed: {other:?}"),
            },
        ),
        (
            "strip_path",
            strip_code(e.strip_path(k.read, &file, &output)),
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
                k.metadata.as_bytes(),
                Container::MetadataYaml,
                input,
                k.named,
            )),
        ),
        (
            "combine_stream_bytes",
            combine_code(
                e.combine_stream_bytes(k.metadata.as_bytes(), Container::MetadataYaml, k.named)
                    .and_then(|mut s| {
                        s.hash(input)?;
                        s.end_hash()
                    }),
            ),
        ),
        (
            "combine_path",
            combine_code(e.combine_path(record, &file, k.named, &output, &[])),
        ),
        (
            "convert_bytes",
            combine_code(e.convert_bytes(input, k.named, Container::MetadataYaml)),
        ),
        (
            "try_convert_bytes",
            combine_code(e.try_convert_bytes(input, k.named, Container::MetadataYaml)),
        ),
        (
            "read_metadata_path",
            combine_code(e.read_metadata_path(k.named, &file)),
        ),
    ];
    let _ = std::fs::remove_file(&output);
    if !fasta {
        out.retain(|(label, _)| !label.starts_with("seqcol") && !label.starts_with("vital"));
    }
    if !k.all {
        out.retain(|(label, _)| {
            ["verify", "validate", "try_verify", "strip", "try_strip"]
                .iter()
                .any(|p| label.starts_with(p))
        });
    }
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
    assert_eq!(header_at(300), 301);
    assert_eq!([899, 900, 902, 903].map(memory_at), [300, 301, 301, 302]);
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

const FHGFF3: &str = "schema: https://w3id.org/fair-bioheaders/fhgff3/v0.6.0
schemaVersion: '1.2'
annotation: Synthetic annotation
taxon:
  name: Homo sapiens
  uri: https://identifiers.org/taxonomy:9606
version: 1.0.0
metadataAuthor:
- name: A
dateCreated: '2026-10-13'
";

#[derive(Clone, Copy, Debug)]
enum Eol {
    Lf,
    Crlf,
    Cr,
}

impl Eol {
    fn bytes(self) -> &'static [u8] {
        match self {
            Eol::Lf => b"\n",
            Eol::Crlf => b"\r\n",
            Eol::Cr => b"\r",
        }
    }
}

/// An input built from segments, each a header line or not (comment,
/// blank, version and record lines): the oracle counts header bytes by it,
/// independently of the framer.
struct Shape {
    file: Vec<u8>,
    /// The file offset (0-based) of each header byte, in order.
    offsets: Vec<usize>,
    /// The 1-based file line (every line counted: version, comment, blank)
    /// of each header byte, in order.
    lines: Vec<u64>,
    /// The header byte count at the end of each header line.
    line_ends: Vec<u64>,
    /// The ordinal of the long header line's first byte and its length.
    long: (u64, u64),
}

/// A header block of three header lines (the second long) with a comment
/// line and a blank line between the first two, in `kind`'s syntax.
fn shape(kind: Container, eol: Eol) -> Shape {
    let e = eol.bytes();
    let line = |t: &str| [t.as_bytes(), e].concat();
    let prefix = if kind == Container::Fasta { ";~" } else { "#~" };
    let comment = if kind == Container::Fasta {
        "; comment"
    } else {
        "# comment"
    };
    let mut segments: Vec<(Vec<u8>, bool)> = Vec::new();
    if kind == Container::Gff3 {
        segments.push((line("##gff-version 3"), false));
    }
    segments.push((line(&format!("{prefix}a: b")), true));
    segments.push((line(comment), false));
    segments.push((line("  "), false));
    segments.push((line(&format!("{prefix}note: {}", noise(100, 5))), true));
    segments.push((line(&format!("{prefix}z: y")), true));
    segments.push((
        match kind {
            Container::Fasta => [line(">s"), line("ACGT")].concat(),
            Container::Gfa => line("S\t1\tACGT"),
            _ => line("chr1\t.\tgene\t1\t4\t.\t+\t.\tID=g"),
        },
        false,
    ));
    let mut shape = Shape {
        file: Vec::new(),
        offsets: Vec::new(),
        lines: Vec::new(),
        line_ends: Vec::new(),
        long: (0, 0),
    };
    // Every segment before the record is one line.
    for (index, (bytes, header)) in segments.iter().enumerate() {
        if *header {
            shape
                .lines
                .extend(std::iter::repeat_n(index as u64 + 1, bytes.len()));
            if bytes.windows(5).any(|w| w == b"note:") {
                shape.long = (shape.offsets.len() as u64 + 1, bytes.len() as u64);
            }
            shape
                .offsets
                .extend(shape.file.len()..shape.file.len() + bytes.len());
            shape.line_ends.push(shape.offsets.len() as u64);
        }
        shape.file.extend_from_slice(bytes);
    }
    shape
}

/// The limit the rule reports for `shape` under (H, M, L), or `None`: each
/// limit is crossed at a header byte (H + 1; the first n with 3n > M; the
/// last byte of header line L + 1), the earliest is reported, and on a tie
/// header-bytes, then the in-memory limit, then header-lines. With the code
/// comes the crossing byte's ordinal; its line is `shape.lines[at - 1]`.
fn oracle(shape: &Shape, h: u64, m: u64, l: Option<u64>) -> Option<(&'static str, u64)> {
    let total = shape.offsets.len() as u64;
    let mut crossed = vec![(header_at(h), 0, HEADER), (memory_at(m), 1, MEMORY)];
    if let Some(&end) = l.and_then(|l| shape.line_ends.get(l as usize)) {
        crossed.push((end, 2, LINES));
    }
    crossed
        .into_iter()
        .filter(|(at, _, _)| *at <= total)
        .min()
        .map(|(at, _, code)| (code, at))
}

/// Tools#319 beyond one shape: FASTA, GFA and GFF3 (after its version
/// line); LF, CRLF and CR-only line breaks; a comment and a blank line in
/// the header block; the crossing byte at the block's second byte (limits
/// are positive; not in GFF3, whose line 1 `header_bytes` also bounds), a line's
/// first and second prefix bytes, mid line, its line break (both bytes of a
/// CRLF) and the next line's first byte; header first, in-memory first,
/// ties and either alone; `header_lines` crossed at the same byte or not;
/// negative controls (the block exactly at `header_bytes`, at floor(M / 3),
/// at the line limit); named and sniffed (`Auto`) containers; plain and
/// gzip; pieces cut around the crossing byte. The expected code comes from
/// the segment oracle above.
#[test]
fn every_shape_reports_the_first_limit_crossed() {
    const BIG_H: u64 = 1 << 20;
    const BIG_M: u64 = 1 << 30;
    let dir = Scratch::new("shapes");
    let plain_engine = Engine::new().unwrap();
    let mut checked = 0usize;
    let mut seen = std::collections::BTreeSet::new();
    for kind in [Container::Fasta, Container::Gfa, Container::Gff3] {
        let metadata = if kind == Container::Gff3 { FHGFF3 } else { FHR };
        let record = plain_engine
            .read_metadata(Container::MetadataYaml, metadata.as_bytes())
            .unwrap();
        for eol in [Eol::Lf, Eol::Crlf, Eol::Cr] {
            let s = shape(kind, eol);
            let total = s.offsets.len() as u64;
            let (first, len) = s.long;
            let eol_len = eol.bytes().len() as u64;
            let last = first + len - 1;
            let points = [
                2,
                first,
                first + 1,
                first + 40,
                last + 1 - eol_len,
                last,
                last + 1,
            ];
            let mut limits: Vec<(u64, u64, Option<u64>)> = Vec::new();
            for p in points {
                limits.extend([
                    (p - 1, 3 * p, None),
                    (p, 3 * (p - 1), None),
                    (p - 1, 3 * (p - 1), None),
                    (p - 1, 3 * p - 1, None),
                    (p - 1, BIG_M, None),
                    (BIG_H, 3 * (p - 1), None),
                ]);
            }
            limits.extend([
                (BIG_H, BIG_M, Some(1)),
                (last - 1, BIG_M, Some(1)),
                (BIG_H, 3 * (last - 1), Some(1)),
                (last, BIG_M, Some(1)),
                (first + 39, BIG_M, Some(1)),
                (total, 3 * total, None),
                (total, 3 * total, Some(3)),
                (total, 3 * total - 1, None),
                (total - 1, 3 * total, None),
            ]);
            // GFF3's line 1 must fit `header_bytes` to be read as a version
            // line (G1), so tiny header limits are not this rule's there.
            limits.retain(|(h, _, _)| kind != Container::Gff3 || *h >= 32);
            for (h, m, l) in limits {
                let want = oracle(&s, h, m, l);
                seen.insert(want.map(|w| w.0));
                let mut builder = EngineBuilder::new()
                    .limit(LimitKind::HeaderBytes, h)
                    .limit(LimitKind::InMemoryDecompressedBytes, m);
                if let Some(l) = l {
                    builder = builder.limit(LimitKind::HeaderLines, l);
                }
                let e = builder.build().unwrap();
                let gz = gzip(&s.file);
                for (transport, input) in [("plain", &s.file), ("gzip", &gz)] {
                    let n = input.len();
                    let mut sizes = vec![1, 2, 3, 7, 16, 17, n / 2, n - 1, n];
                    if let (Some((_, at)), "plain") = (want, transport) {
                        let off = s.offsets[at as usize - 1] + 1;
                        sizes.extend([off - 1, off, off + 1]);
                    }
                    sizes.retain(|z| (1..=n).contains(z));
                    sizes.sort_unstable();
                    sizes.dedup();
                    for read in [kind, Container::Auto] {
                        let k = Kinds {
                            read,
                            named: kind,
                            metadata,
                            all: read != Container::Auto,
                        };
                        let context = format!(
                            "{kind:?} {eol:?} {transport} read as {read:?}, H {h}, M {m}, L {l:?}"
                        );
                        // The reported line is the crossing byte's line, from
                        // the verify stream at every size and whole.
                        if let Some((_, at)) = want {
                            let line = Some(s.lines[at as usize - 1]);
                            let first_line =
                                |r: Report| r.first_error().and_then(|d| d.location.header_line);
                            let whole = e.verify_bytes(Operation::Verify, read, input).unwrap();
                            assert_eq!(first_line(whole), line, "line, verify_bytes: {context}");
                            for size in &sizes {
                                let mut stream = e.stream(Operation::Verify, read);
                                for piece in input.chunks(*size) {
                                    stream.feed(piece).unwrap();
                                }
                                assert_eq!(
                                    first_line(stream.finish().unwrap()),
                                    line,
                                    "line, verify stream in pieces of {size}: {context}"
                                );
                            }
                        }
                        let mut results = whole_of(&k, &e, &record, input, &dir);
                        for size in &sizes {
                            for (label, got) in streams_of(&k, &e, &record, input, *size) {
                                results.push((label, format!("{got} (pieces of {size})")));
                            }
                        }
                        for (label, got) in results {
                            // Combine reads its metadata under these limits
                            // and stamps a header of its own, which can cross
                            // them: only the input's limit errors (which come
                            // first) are compared.
                            if label.starts_with("combine")
                                && (want.is_none() || label.contains("bytes"))
                            {
                                continue;
                            }
                            let code = got.split(' ').next().unwrap();
                            match want {
                                Some((w, _)) => assert_eq!(code, w, "{label}: {context}: {got}"),
                                None => assert!(
                                    !code.starts_with("LIMIT.") && !code.starts_with("failed"),
                                    "{label}: {context}: {got}"
                                ),
                            }
                            checked += 1;
                        }
                    }
                }
            }
        }
    }
    assert_eq!(
        seen.into_iter().collect::<Vec<_>>(),
        [None, Some(HEADER), Some(LINES), Some(MEMORY)]
    );
    assert!(checked > 100_000, "{checked}");
}

/// Combine's generated header (the record stamped into the output) is
/// framed under the same limits: past them its rejection is the one a
/// verify of the whole stamped file gives, and that is the limit crossed
/// first.
#[test]
fn combines_generated_header_reports_the_first_limit_crossed() {
    let plain = Engine::new().unwrap();
    let mut yaml = FHR.to_owned();
    yaml.push_str(&format!("description: {}\n", noise(1100, 9)));
    let record = plain
        .read_metadata(Container::MetadataYaml, yaml.as_bytes())
        .unwrap();
    let body = b">s\nACGT\n";
    for (h, m) in LIMITS {
        let e = engine(h, m);
        let want = expected(h, m);
        let whole = e.combine_value(&record, body, Container::Fasta);
        assert_eq!(combine_code(whole), want, "combine_value {h} {m}");
        for size in [1, 3, body.len()] {
            let streamed = (|| {
                let mut s = e.combine_stream(&record, Container::Fasta)?;
                for piece in body.chunks(size) {
                    s.hash(piece)?;
                }
                s.end_hash()
            })();
            assert_eq!(
                combine_code(streamed),
                want,
                "combine stream {h} {m} {size}"
            );
        }
        let dir = Scratch::new("generated");
        let file = dir.write("seq.fa", body);
        let out = dir.0.join("out.fa");
        assert_eq!(
            combine_code(e.combine_path(&record, &file, Container::Fasta, &out, &[])),
            want,
            "combine_path {h} {m}"
        );
    }
}

/// The FHGM model check frames its carrier under the reader's limits,
/// `in_memory_decompressed_bytes` included (Tools#319), so it reports the
/// limit a verify of the carrier reports.
#[test]
fn fhgm_reports_the_first_limit_crossed() {
    let mut carrier = b"##gff-version 3\n#~short: x\n#~note: ".to_vec();
    carrier.extend_from_slice(noise(1100, 13).as_bytes());
    carrier.extend_from_slice(b"\nchr1\t.\tgene\t1\t4\t.\t+\t.\tID=g\n");
    for (h, m, want) in [
        (900, 900, Some(MEMORY)),
        (300, 2700, Some(HEADER)),
        (300, 900, Some(HEADER)),
        (300, 899, Some(MEMORY)),
        (1 << 20, 900, Some(MEMORY)),
        (1 << 20, 1 << 30, None),
    ] {
        let e = engine(h, m);
        let verify = report_code(e.verify_bytes(Operation::Verify, Container::Gff3, &carrier));
        let fhgm = e.fhgm_check_models(
            &carrier,
            &[],
            FhgmOptions {
                enabled: true,
                contract: FhgmContract::Native,
            },
        );
        let fhgm = match fhgm {
            Err(FhgmError::Limit(d)) => d.code.to_owned(),
            other => format!("{:?}", other.map(|_| "report")),
        };
        match want {
            Some(w) => {
                assert_eq!(verify, w, "verify {h} {m}");
                assert_eq!(fhgm, w, "fhgm {h} {m}");
            }
            None => assert!(!fhgm.starts_with("LIMIT."), "fhgm {h} {m}: {fhgm}"),
        }
    }
}
