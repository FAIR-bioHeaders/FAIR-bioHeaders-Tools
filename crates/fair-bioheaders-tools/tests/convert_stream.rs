// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The bounded verify stream and the chunked convert (spec 017 T013h).
//!
//! - A bounded verify stream (`Verifier::bounded`, `try_feed`,
//!   `try_finish`) gives the unbounded stream's report, and
//!   `Engine::try_verify_bytes` gives `Engine::verify_bytes`'s, for every
//!   distinct input of the convert and combine parity manifests (the
//!   sequences again as gzip and BGZF), under Verify and Validate and named
//!   and sniffed containers, fed whole, in 1-byte chunks (small inputs), at
//!   61 bytes and 64 KiB, and at seeded random offsets with empty chunks;
//!   and synthetic inputs that exercise sniffing in place and from a held
//!   start (a one-byte first chunk, blank-led JSON, gzip split inside its
//!   magic).
//! - The chunked convert (`Engine::convert_stream`) gives
//!   `Engine::convert_bytes`'s result (output, header type and warnings, or
//!   the same failure) and so does `Engine::try_convert_bytes`, for every
//!   entry of `corpus/convert-parity.json`, however its input is split
//!   (the plain ones also as gzip and BGZF, cut at every member boundary),
//!   and `read_metadata_path` with `convert_value` on a file of it gives
//!   the same; under the default and narrow limits; plus synthetic inputs
//!   (a late header line after a body, a truncated gzip member, an empty
//!   input, metadata over `metadata_bytes`, CR-only and CRLF headers).

mod corpus;

use fair_bioheaders_tools::{
    CombineError, Container, Converted, Engine, EngineBuilder, EngineError, LimitKind, Operation,
    Progress, VerifyError,
};
use std::io::Write;
use std::path::{Path, PathBuf};

fn resolve(rel: &str) -> Option<PathBuf> {
    let p = match rel.strip_prefix("{REPO}/") {
        Some(r) => Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(r),
        None => {
            let (dir, rest) = rel.strip_prefix("{CORP}/")?.split_once('/')?;
            let env = match dir {
                "spec-34bbe21a" => "FH_SPEC_34BBE21A",
                "spec-v060" => "FH_SPEC_V060",
                _ => return None,
            };
            PathBuf::from(std::env::var_os(env)?).join(rest)
        }
    };
    p.exists().then_some(p)
}

fn container(name: &str) -> Container {
    match name {
        "yaml" => Container::MetadataYaml,
        "json" => Container::MetadataJson,
        "fasta" => Container::Fasta,
        "gfa" => Container::Gfa,
        "gff3" => Container::Gff3,
        other => panic!("unknown format {other}"),
    }
}

fn manifest(name: &str) -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("tests/corpus")
                .join(name),
        )
        .unwrap(),
    )
    .unwrap()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// BGZF-like: gzip members of at most `block` input bytes and an empty
/// member at the end; the member offsets too.
fn bgzf(data: &[u8], block: usize) -> (Vec<u8>, Vec<usize>) {
    let mut out = Vec::new();
    let mut offsets = Vec::new();
    for piece in data.chunks(block).chain(std::iter::once(&[][..])) {
        offsets.push(out.len());
        out.extend_from_slice(&gzip(piece));
    }
    (out, offsets)
}

/// A small deterministic generator (xorshift).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// Seeded cut sizes summing to `len`, empty pieces among them.
fn seeded(seed: u64, len: usize) -> Vec<usize> {
    let mut rng = Rng(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let mut sizes = Vec::new();
    let mut at = 0;
    while at < len {
        let n = match rng.next() % 5 {
            0 => 0,
            1 => 1,
            2 => (rng.next() % 17) as usize,
            _ => (rng.next() % 3000) as usize,
        }
        .min(len - at);
        sizes.push(n);
        at += n;
    }
    sizes.push(0);
    sizes
}

/// The pieces of `data` of the given sizes.
fn cut<'a>(data: &'a [u8], sizes: &[usize]) -> Vec<&'a [u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    for n in sizes {
        out.push(&data[at..at + n]);
        at += n;
    }
    assert_eq!(at, data.len());
    out
}

/// The splits an input is fed in: whole, 1-byte chunks (small inputs),
/// 61 bytes, 64 KiB, seeded random offsets, and `extra` cut offsets
/// (gzip member boundaries and one byte either side).
fn splits(data: &[u8], seed: u64, extra: &[usize]) -> Vec<Vec<usize>> {
    let len = data.len();
    let uniform =
        |n: usize| -> Vec<usize> { (0..len).step_by(n).map(|at| n.min(len - at)).collect() };
    let mut out = vec![vec![len], uniform(61), uniform(65536), seeded(seed, len)];
    if len <= 2048 {
        out.push(uniform(1));
    }
    if len >= 2 {
        // A one-byte first chunk, then the rest whole.
        out.push(vec![1, len - 1]);
    }
    if !extra.is_empty() {
        let mut cuts: Vec<usize> = extra
            .iter()
            .flat_map(|&at| [at.saturating_sub(1), at, at + 1])
            .filter(|&at| at <= len)
            .collect();
        cuts.sort_unstable();
        cuts.dedup();
        let mut sizes = Vec::new();
        let mut last = 0;
        for at in cuts {
            sizes.push(at - last);
            last = at;
        }
        sizes.push(len - last);
        out.push(sizes);
    }
    out
}

fn shown_report(r: Result<fair_bioheaders_tools::Report, String>) -> String {
    format!("{r:?}")
}

/// A bounded stream fed `pieces` (stopping at `Complete` for a header-only
/// Validate, as the hosts do), then finished.
fn bounded(engine: &Engine, op: Operation, c: Container, pieces: &[&[u8]]) -> String {
    let result = (|| {
        let mut stream = engine.stream(op, c).bounded();
        for piece in pieces {
            if stream.try_feed(piece).map_err(|e| e.to_string())? == Progress::Complete
                && op == Operation::Validate
            {
                break;
            }
        }
        stream.try_finish().map_err(|e| e.to_string())
    })();
    shown_report(result)
}

/// The unbounded stream fed the same pieces.
fn unbounded(engine: &Engine, op: Operation, c: Container, pieces: &[&[u8]]) -> String {
    let result = (|| {
        let mut stream = engine.stream(op, c);
        for piece in pieces {
            if stream.feed(piece).map_err(|e| e.to_string())? == Progress::Complete
                && op == Operation::Validate
            {
                break;
            }
        }
        stream.finish().map_err(|e| e.to_string())
    })();
    shown_report(result)
}

fn engines() -> Vec<(&'static str, Engine)> {
    vec![
        ("default", Engine::new().unwrap()),
        (
            "narrow",
            EngineBuilder::new()
                .limit(LimitKind::HeaderBytes, 512)
                .limit(LimitKind::YamlNodes, 40)
                .limit(LimitKind::ScalarBytes, 64)
                .build()
                .unwrap(),
        ),
    ]
}

/// The bounded read equals the unbounded one, at every split.
fn check_verify(
    engine: &Engine,
    label: &str,
    data: &[u8],
    c: Container,
    seed: u64,
    extra: &[usize],
) -> usize {
    let mut compared = 0;
    for op in [Operation::Verify, Operation::Validate] {
        let whole = shown_report(engine.verify_bytes(op, c, data).map_err(|e| e.to_string()));
        let tried = shown_report(
            engine
                .try_verify_bytes(op, c, data)
                .map_err(|e| e.to_string()),
        );
        assert_eq!(tried, whole, "{label} {op:?} {c:?}: try_verify_bytes");
        for sizes in splits(data, seed, extra) {
            let pieces = cut(data, &sizes);
            let want = unbounded(engine, op, c, &pieces);
            let got = bounded(engine, op, c, &pieces);
            assert_eq!(
                got, want,
                "{label} {op:?} {c:?}: bounded != unbounded at {sizes:?}"
            );
            compared += 1;
        }
    }
    compared
}

fn shown_converted(r: Result<Converted, CombineError>) -> String {
    match r {
        Ok(Converted {
            output,
            header_type,
            warnings,
        }) => format!(
            "written {header_type} {warnings:?} {}",
            String::from_utf8_lossy(&output)
        ),
        Err(e) => format!("{e:?}"),
    }
}

/// The convert stream fed `pieces` until the end or `Complete`.
fn streamed(engine: &Engine, from: Container, to: Container, pieces: &[&[u8]]) -> String {
    let result = (|| {
        let mut stream = engine.convert_stream(from, to);
        for piece in pieces {
            if stream.feed(piece)? == Progress::Complete {
                break;
            }
        }
        stream.finish()
    })();
    shown_converted(result)
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("convert-stream-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The chunked convert equals `convert_bytes` (and `try_convert_bytes`) at
/// every split, and the native file read with `convert_value` (one read).
#[allow(clippy::too_many_arguments)]
fn check_convert(
    engine: &Engine,
    label: &str,
    data: &[u8],
    from: Container,
    to: Container,
    seed: u64,
    extra: &[usize],
    dir: &Path,
) -> usize {
    let whole = shown_converted(engine.convert_bytes(data, from, to));
    assert_eq!(
        shown_converted(engine.try_convert_bytes(data, from, to)),
        whole,
        "{label} -> {to:?}: try_convert_bytes"
    );
    let file = dir.join("input");
    std::fs::write(&file, data).unwrap();
    let from_file = shown_converted(
        engine
            .read_metadata_path(from, &file)
            .and_then(|record| engine.convert_value(&record, to)),
    );
    assert_eq!(from_file, whole, "{label} -> {to:?}: from a file");
    let mut compared = 2;
    for sizes in splits(data, seed, extra) {
        let got = streamed(engine, from, to, &cut(data, &sizes));
        assert_eq!(got, whole, "{label} -> {to:?}: stream at {sizes:?}");
        compared += 1;
    }
    compared
}

#[test]
fn bounded_verify_and_chunked_convert_match_the_whole_input() {
    let convert = manifest("convert-parity.json");
    let combine = manifest("combine-parity.json");
    let scratch = Scratch::new("parity");
    let (verify_compared, convert_compared) = std::thread::scope(|scope| {
        let mut tasks = Vec::new();
        for (name, engine) in engines() {
            let convert = &convert;
            let combine = &combine;
            let dir = scratch.0.join(name);
            tasks.push(scope.spawn(move || {
                std::fs::create_dir_all(&dir).unwrap();
                let mut verified = 0;
                let mut converted = 0;
                let mut inputs = std::collections::BTreeSet::new();
                let mut missing = 0;
                for (i, entry) in convert["entries"].as_array().unwrap().iter().enumerate() {
                    let s = |k: &str| entry[k].as_str().unwrap_or_default();
                    let Some(path) = resolve(s("input")) else {
                        missing += 1;
                        continue;
                    };
                    let data = std::fs::read(path).unwrap();
                    let (from, to) = (container(s("input_format")), container(s("output_format")));
                    let label = format!("{name} convert/{i} {}", s("input"));
                    converted +=
                        check_convert(&engine, &label, &data, from, to, i as u64, &[], &dir);
                    let fresh =
                        inputs.insert((corpus::sha256_hex(&data), s("input_format").to_owned()));
                    if fresh {
                        verified += check_verify(&engine, &label, &data, from, i as u64, &[]);
                        if !matches!(from, Container::MetadataYaml | Container::MetadataJson) {
                            verified += check_verify(
                                &engine,
                                &label,
                                &data,
                                Container::Auto,
                                i as u64,
                                &[],
                            );
                        }
                    }
                    // A third of the plain inputs again as gzip and BGZF, cut at
                    // every member boundary.
                    if fresh && i % 3 == 0 && !data.starts_with(&[0x1f, 0x8b]) {
                        let packed = gzip(&data);
                        converted += check_convert(
                            &engine,
                            &format!("{label} gzip"),
                            &packed,
                            from,
                            to,
                            i as u64 + 1,
                            &[],
                            &dir,
                        );
                        let (packed, members) = bgzf(&data, 97);
                        converted += check_convert(
                            &engine,
                            &format!("{label} bgzf"),
                            &packed,
                            from,
                            to,
                            i as u64 + 2,
                            &members,
                            &dir,
                        );
                        verified +=
                            check_verify(&engine, &label, &packed, from, i as u64, &members);
                    }
                }
                for (i, entry) in combine["entries"].as_array().unwrap().iter().enumerate() {
                    let s = |k: &str| entry[k].as_str().unwrap_or_default();
                    let Some(path) = resolve(s("sequence")) else {
                        missing += 1;
                        continue;
                    };
                    let data = std::fs::read(path).unwrap();
                    if !inputs.insert((corpus::sha256_hex(&data), s("kind").to_owned())) {
                        continue;
                    }
                    let c = container(s("kind"));
                    let label = format!("{name} combine/{i} {}", s("sequence"));
                    verified += check_verify(&engine, &label, &data, c, i as u64, &[]);
                    converted += check_convert(
                        &engine,
                        &label,
                        &data,
                        c,
                        Container::MetadataYaml,
                        i as u64,
                        &[],
                        &dir,
                    );
                }
                (verified, converted, missing)
            }));
        }
        let mut totals = (0, 0);
        for task in tasks {
            let (verified, converted, missing) = task.join().unwrap();
            if missing > 0 {
                assert!(
                    std::env::var_os("FH_REQUIRE_CORPUS").is_none(),
                    "{missing} corpus inputs are missing"
                );
            }
            totals.0 += verified;
            totals.1 += converted;
        }
        totals
    });
    println!(
        "bounded verify: {verify_compared} comparisons; chunked convert: {convert_compared} comparisons"
    );
}

/// Synthetic inputs: the in-place sniffing paths and the stream's edges.
#[test]
fn synthetic_inputs() {
    let scratch = Scratch::new("synthetic");
    let header = b";~schema: https://w3id.org/fair-bioheaders/fhr/v1.0.0\n;~genome: x\n".to_vec();
    let body = |n: usize| -> Vec<u8> {
        let mut out = b">s\n".to_vec();
        for i in 0..n {
            out.extend_from_slice(b"ACGTNacgtn"[..1 + i % 10].as_ref());
            out.push(b'\n');
        }
        out
    };
    let with = |parts: &[&[u8]]| parts.concat();
    let late = with(&[&header, &body(4000), b";~late: x\n"]);
    let truncated = {
        let g = gzip(&with(&[&header, &body(4000)]));
        g[..g.len() - 5].to_vec()
    };
    let json = with(&[&[b' '; 70_000][..], b"{\"schema\": \"x\"}\n"]);
    let mut inputs: Vec<(&str, Vec<u8>, Container)> = vec![
        ("empty", Vec::new(), Container::Fasta),
        ("empty metadata", Vec::new(), Container::MetadataYaml),
        ("one byte", b";".to_vec(), Container::Fasta),
        ("header only", header.clone(), Container::Fasta),
        ("fasta", with(&[&header, &body(3000)]), Container::Fasta),
        ("no header", body(100), Container::Fasta),
        ("late header", late.clone(), Container::Fasta),
        ("late header gzip", gzip(&late), Container::Fasta),
        ("truncated gzip", truncated, Container::Fasta),
        (
            "crlf",
            with(&[&header, &body(50)])
                .iter()
                .flat_map(|&b| {
                    if b == b'\n' {
                        vec![b'\r', b'\n']
                    } else {
                        vec![b]
                    }
                })
                .collect(),
            Container::Fasta,
        ),
        (
            "cr only",
            with(&[&header, &body(50)])
                .iter()
                .map(|&b| if b == b'\n' { b'\r' } else { b })
                .collect(),
            Container::Fasta,
        ),
        ("blank-led json", json.clone(), Container::MetadataJson),
        ("blank-led json gzip", gzip(&json), Container::MetadataJson),
        (
            "yaml",
            b"schema: https://w3id.org/fair-bioheaders/fhr/v1.0.0\ngenome: x\n".to_vec(),
            Container::MetadataYaml,
        ),
        (
            "bom yaml",
            with(&[b"\xef\xbb\xbf", b"schema: x\n"]),
            Container::MetadataYaml,
        ),
        (
            "gff3",
            with(&[
                b"##gff-version 3\n#~schema: x\n",
                b"chr1\t.\tgene\t1\t2\t.\t+\t.\tID=g\n",
            ]),
            Container::Gff3,
        ),
        (
            "gfa",
            with(&[b"#~schema: x\n", b"S\t1\tACGT\n"]),
            Container::Gfa,
        ),
        // Review of #322 (H1): compared native directives of 64 KiB (the
        // most kept), invalid UTF-8 and ASCII, an FHGFF3 record whose
        // warnings quote them, and a directive line past the cap.
        (
            "gff3 directives 0xff",
            directive_gff3(0xff, 65536),
            Container::Gff3,
        ),
        (
            "gff3 directives ascii",
            directive_gff3(b'a', 65536),
            Container::Gff3,
        ),
        (
            "gff3 directives past the cap",
            directive_gff3(0xff, 65537),
            Container::Gff3,
        ),
        (
            "long header line",
            with(&[b";~k: ", &vec![b'v'; 200_000], b"\n>s\nACGT\n"]),
            Container::Fasta,
        ),
        (
            "many header lines",
            (0..5000)
                .flat_map(|i| format!(";~k{i}: v\n").into_bytes())
                .chain(b">s\nA\n".iter().copied())
                .collect(),
            Container::Fasta,
        ),
    ];
    let more: Vec<(&str, Vec<u8>, Container)> = inputs
        .iter()
        .filter(|(_, d, _)| !d.is_empty() && !d.starts_with(&[0x1f, 0x8b]))
        .map(|(n, d, c)| (*n, gzip(d), *c))
        .collect();
    inputs.extend(more);
    let small_metadata = EngineBuilder::new()
        .limit(LimitKind::MetadataBytes, 512)
        .build()
        .unwrap();
    let mut verified = 0;
    let mut converted = 0;
    for (name, engine) in engines()
        .into_iter()
        .chain([("small-metadata", small_metadata)])
    {
        let dir = scratch.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        for (i, (label, data, c)) in inputs.iter().enumerate() {
            let label = format!(
                "{name} {label}{}",
                if data.starts_with(&[0x1f, 0x8b]) {
                    " gzip"
                } else {
                    ""
                }
            );
            verified += check_verify(&engine, &label, data, *c, i as u64, &[]);
            verified += check_verify(&engine, &label, data, Container::Auto, i as u64, &[]);
            // A gzip input cut inside its magic.
            verified += check_verify(&engine, &label, data, Container::Auto, i as u64, &[1]);
            for to in [
                Container::MetadataYaml,
                Container::MetadataJson,
                Container::Fasta,
                Container::Gff3,
            ] {
                converted += check_convert(&engine, &label, data, *c, to, i as u64, &[1], &dir);
            }
        }
    }
    println!("synthetic: bounded verify {verified}, chunked convert {converted} comparisons");
}

/// GFF3 with the four compared native directive lines, each `len` bytes
/// (`byte` values), and an FHGFF3 record whose warnings quote them.
fn directive_gff3(byte: u8, len: usize) -> Vec<u8> {
    let mut out = b"##gff-version 3\n".to_vec();
    for name in [
        &b"##species"[..],
        b"##genome-build",
        b"#!genome-build-accession",
        b"#!genome-build",
    ] {
        let mut line = vec![byte; len];
        line[..name.len()].copy_from_slice(name);
        line[name.len()] = b' ';
        line[len - 1] = b'\n';
        out.extend_from_slice(&line);
    }
    out.extend_from_slice(
        b"#~schema: https://w3id.org/fair-bioheaders/fhgff3/v0.4.0\n#~schemaVersion: '1.0'\n\
          #~taxon:\n#~  uri: https://identifiers.org/taxonomy:9606\n#~genomeReference:\n\
          #~  accession: GCA_1\nctg1\ts\tgene\t1\t2\t.\t+\t.\tID=g1\n",
    );
    out
}

/// Review of #322 (L2): a bounded stream is read only with `try_feed` and
/// `try_finish`, an unbounded one only with `feed` and `finish`; the other
/// pair is `EngineError::State`, so a report is never read from a bounded
/// input that ran out of memory.
#[test]
fn a_bounded_stream_refuses_the_unbounded_calls() {
    let engine = Engine::new().unwrap();
    let state = |e: &EngineError| matches!(e, EngineError::State { .. });
    let mut bounded = engine.stream(Operation::Verify, Container::Fasta).bounded();
    assert!(state(&bounded.feed(b";~a: b\n").unwrap_err()));
    assert!(state(&bounded.finish().unwrap_err()));
    let mut unbounded = engine.stream(Operation::Verify, Container::Fasta);
    assert!(matches!(
        unbounded.try_feed(b";~a: b\n"),
        Err(VerifyError::Engine(EngineError::State { .. }))
    ));
    assert!(matches!(
        unbounded.try_finish(),
        Err(VerifyError::Engine(EngineError::State { .. }))
    ));
    // Empty pieces and pieces after the verdict are read as before.
    let mut stream = engine.stream(Operation::Verify, Container::Fasta).bounded();
    for piece in [&b""[..], b";~a: b\n", b"", b">s\nACGT\n", b""] {
        assert_eq!(stream.try_feed(piece).unwrap(), Progress::NeedMore);
    }
    let report = stream.try_finish().unwrap();
    let whole = engine
        .verify_bytes(Operation::Verify, Container::Fasta, b";~a: b\n>s\nACGT\n")
        .unwrap();
    assert_eq!(format!("{report:?}"), format!("{whole:?}"));
}

/// A failed read answers `Complete`, and later pieces change nothing.
#[test]
fn a_failed_read_is_complete() {
    let engine = Engine::new().unwrap();
    let mut stream = engine.convert_stream(Container::Fasta, Container::MetadataYaml);
    assert_eq!(
        stream.feed(b";~a: b\n>s\nACGT\n").unwrap(),
        Progress::NeedMore
    );
    assert_eq!(stream.feed(b";~late: x\n").unwrap(), Progress::Complete);
    assert_eq!(stream.feed(b";~a: b\n").unwrap(), Progress::Complete);
    match stream.finish() {
        Err(CombineError::Rejected(d)) => assert_eq!(d.code, "R10.late-header"),
        other => panic!("{other:?}"),
    }
}
