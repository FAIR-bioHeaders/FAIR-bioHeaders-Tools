// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The push form of combine (spec 017 T013f): `Engine::combine_stream`,
//! fed the sequence twice in chunks, gives what `Engine::combine_path`
//! gives for the same file (the same output bytes and summary, or the same
//! failure), however either pass is split, the two passes split
//! differently.
//!
//! A chunk-boundary differential: every entry of
//! `corpus/combine-parity.json` (its sequence plain, and the plain ones
//! again as gzip and BGZF), and synthetic inputs (GFF3 version lines split
//! at their CR and LF, CR-only and CRLF leads, a lead without a line end, a
//! line 1 longer than the header limit, which is data or a version line
//! with trailing blanks; late header lines, a truncated gzip member,
//! several megabytes across many gzip members), each pass split into
//! 1-byte chunks (small inputs), at seeded random offsets with empty chunks
//! among them, between every CR and LF, inside header lines and at every
//! gzip member and BGZF block boundary and one byte either side, with
//! output budgets from 1 byte to the default; under the default limits and
//! under narrow header limits. And the change check: a second pass that
//! differs from the first is refused, as `combine_path` refuses a file
//! that changed. The whole-input combine (`Engine::combine_value`) is
//! compared on every input too.

mod corpus;

use data_encoding::BASE64;
use fair_bioheaders_tools::{
    CombineError, CombinePhase, CombineStream, Container, Engine, EngineBuilder, EngineError,
    LimitKind, Operation, Stripper, Value,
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

/// Every distinct (metadata, its container, sequence, kind) of the combine
/// parity manifest (`None` when a corpus file is missing).
/// A metadata file, its container, a sequence file and its container.
type Input = (Vec<u8>, Container, Vec<u8>, Container);

fn parity_inputs() -> Option<Vec<Input>> {
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/combine-parity.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for entry in manifest["entries"].as_array().unwrap() {
        let s = |k: &str| entry[k].as_str().unwrap_or_default().to_owned();
        let metadata = std::fs::read(resolve(&s("metadata"))?).unwrap();
        let sequence = std::fs::read(resolve(&s("sequence"))?).unwrap();
        let key = (
            corpus::sha256_hex(&metadata),
            s("metadata_format"),
            corpus::sha256_hex(&sequence),
            s("kind"),
        );
        if seen.insert(key) {
            out.push((
                metadata,
                container(&s("metadata_format")),
                sequence,
                container(&s("kind")),
            ));
        }
    }
    Some(out)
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

fn is_gzip(data: &[u8]) -> bool {
    data.starts_with(&[0x1f, 0x8b])
}

/// A failure as text. The change check's message names the path natively
/// and the stream otherwise; both are shown as `changed`.
fn shown(error: &CombineError) -> String {
    match error {
        CombineError::Engine(EngineError::InvalidArgument { message })
            if message.contains("changed while combining") =>
        {
            "changed".to_owned()
        }
        other => format!("{other:?}"),
    }
}

/// A combine's outcome: the summary and the output, or the failure.
#[derive(Debug, PartialEq)]
enum Outcome {
    Written(String, Vec<u8>),
    Failed(String),
}

fn written(summary: &fair_bioheaders_tools::CombineSummary, output: Vec<u8>) -> Outcome {
    Outcome::Written(
        format!(
            "{} {} {} {:?}",
            summary.checksum, summary.header_type, summary.output_bytes, summary.warnings
        ),
        output,
    )
}

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Scratch {
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("combine-stream-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `combine_path` of `sequence` written to a file.
fn native(
    engine: &Engine,
    record: &Value,
    kind: Container,
    sequence: &[u8],
    dir: &Path,
) -> Outcome {
    let input = dir.join("sequence");
    let output = dir.join("output");
    std::fs::write(&input, sequence).unwrap();
    let _ = std::fs::remove_file(&output);
    match engine.combine_path(record, &input, kind, &output, &[]) {
        Ok(summary) => written(&summary, std::fs::read(&output).unwrap()),
        Err(e) => Outcome::Failed(shown(&e)),
    }
}

/// After a failure every call is a state error.
fn assert_finished(stream: &mut CombineStream) {
    assert_eq!(stream.phase(), CombinePhase::Finished);
    let state = |r: Result<(), CombineError>| {
        assert!(
            matches!(r, Err(CombineError::Engine(EngineError::State { .. }))),
            "{r:?}"
        )
    };
    state(stream.hash(b"x"));
    state(stream.end_hash());
    state(stream.write(b"x", &mut Vec::new()).map(|_| ()));
    state(stream.finish(&mut Vec::new()).map(|_| ()));
}

/// The stream's outcome: pass 1 fed `first`, pass 2 `second`, each write
/// call fed the rest of its chunk again until consumed, with `budget`.
/// Checks the bounds of each write call, and that a failed stream stays
/// failed.
fn streamed(
    engine: &Engine,
    record: &Value,
    kind: Container,
    first: &[&[u8]],
    second: &[&[u8]],
    budget: usize,
) -> Outcome {
    let mut stream = match engine.combine_stream(record, kind) {
        Ok(s) => s.with_output_budget(budget),
        Err(e) => return Outcome::Failed(shown(&e)),
    };
    let fail = |stream: &mut CombineStream, e: CombineError| {
        assert_finished(stream);
        Outcome::Failed(shown(&e))
    };
    for piece in first {
        if let Err(e) = stream.hash(piece) {
            return fail(&mut stream, e);
        }
    }
    if let Err(e) = stream.end_hash() {
        return fail(&mut stream, e);
    }
    assert_eq!(stream.phase(), CombinePhase::Writing);
    let mut output = Vec::new();
    for piece in second {
        let mut rest: &[u8] = piece;
        loop {
            let before = output.len();
            let consumed = match stream.write(rest, &mut output) {
                Ok(n) => n,
                Err(e) => return fail(&mut stream, e),
            };
            assert!(consumed <= rest.len());
            assert!(rest.is_empty() || consumed > 0, "no progress");
            // The header comes out of the first call that releases body
            // bytes; beyond it, a call is bounded by the budget.
            let header = if before == 0 { 1 << 20 } else { 0 };
            assert!(
                output.len() - before < budget + Stripper::MAX_STEP_OUTPUT + header,
                "a write released {} bytes",
                output.len() - before
            );
            rest = &rest[consumed..];
            if rest.is_empty() {
                break;
            }
        }
    }
    match stream.finish(&mut output) {
        Ok(summary) => {
            assert_eq!(stream.phase(), CombinePhase::Finished);
            written(&summary, output)
        }
        Err(e) => fail(&mut stream, e),
    }
}

/// Split `data` at `cuts` (offsets, any order, duplicates give empty chunks).
fn cut<'a>(data: &'a [u8], cuts: &[usize]) -> Vec<&'a [u8]> {
    let mut cuts: Vec<usize> = cuts.iter().map(|c| (*c).min(data.len())).collect();
    cuts.sort_unstable();
    let mut pieces = Vec::new();
    let mut at = 0;
    for c in cuts {
        pieces.push(&data[at..c]);
        at = c;
    }
    pieces.push(&data[at..]);
    pieces
}

/// xorshift64*.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// The splits of one input: (what, cut offsets).
fn splits(data: &[u8], members: &[usize], rng: &mut Rng) -> Vec<(String, Vec<usize>)> {
    let mut out = Vec::new();
    for round in 0..2 {
        let count = 1 + rng.below(if data.len() > 100_000 { 40 } else { 12 });
        let mut cuts: Vec<usize> = (0..count).map(|_| rng.below(data.len() + 1)).collect();
        let again = cuts[rng.below(cuts.len())];
        cuts.extend([again, again, 0, data.len()]);
        out.push((format!("random {round}"), cuts));
    }
    if data.len() <= 300_000 {
        let mut cuts = Vec::new();
        let mut at = 0;
        while at < data.len() {
            at += rng.below(17);
            cuts.push(at);
        }
        out.push(("small".into(), cuts));
    }
    if is_gzip(data) {
        let cuts: Vec<usize> = members
            .iter()
            .flat_map(|m| [m.saturating_sub(1), *m, m + 1])
            .collect();
        out.push(("members".into(), cuts));
    } else {
        // Between every CR and LF, after every lone CR, inside every line
        // that starts with a header or comment prefix byte.
        let mut ends = Vec::new();
        let mut lines = Vec::new();
        for (i, w) in data.windows(2).enumerate() {
            if w[0] == b'\r' {
                ends.push(i + 1);
            }
            if i == 0 && matches!(w[0], b';' | b'#' | b'>') {
                lines.extend([1, 2, 3]);
            }
            if matches!(w[0], b'\n' | b'\r') && matches!(w[1], b';' | b'#' | b'>') {
                lines.extend([i + 2, i + 3, i + 4]);
            }
        }
        if !ends.is_empty() {
            out.push(("cr".into(), ends));
        }
        if !lines.is_empty() {
            lines.truncate(3_000);
            out.push(("lines".into(), lines));
        }
    }
    out
}

/// Compare the stream with `combine_path` over the splits of `sequence`
/// (pass 2 split differently from pass 1); returns the comparisons made.
#[allow(clippy::too_many_arguments)]
fn differential(
    engine: &Engine,
    what: &str,
    record: &Value,
    kind: Container,
    sequence: &[u8],
    members: &[usize],
    rng: &mut Rng,
    dir: &Path,
    thorough: bool,
) -> usize {
    let expected = native(engine, record, kind, sequence, dir);
    let mut compared = 0;
    let mut check = |how: &str, got: Outcome| {
        if got != expected {
            let brief = |o: &Outcome| match o {
                Outcome::Written(s, out) => format!("written {s} ({} bytes)", out.len()),
                Outcome::Failed(e) => format!("failed {e}"),
            };
            panic!(
                "{what}: {how}: the stream gives {}, combine_path {}",
                brief(&got),
                brief(&expected)
            );
        }
        compared += 1;
    };
    // The whole-input combine gives the same (spec 017 T087: its dry run
    // of a gzip/BGZF sequence changes nothing whenever memory suffices).
    check(
        "combine_value",
        match engine.combine_value(record, sequence, kind) {
            Ok(c) => Outcome::Written(
                format!(
                    "{} {} {} {:?}",
                    c.checksum,
                    c.header_type,
                    c.output.len(),
                    c.warnings
                ),
                c.output,
            ),
            Err(e) => Outcome::Failed(shown(&e)),
        },
    );
    let budgets = [CombineStream::DEFAULT_OUTPUT_BUDGET, 1, 4096];
    check(
        "whole",
        streamed(engine, record, kind, &[sequence], &[sequence], budgets[0]),
    );
    if !thorough {
        return compared;
    }
    let mut ways = splits(sequence, members, rng);
    if sequence.len() <= 16 << 10 {
        ways.push(("1-byte".into(), (1..sequence.len()).collect()));
    }
    for (i, (how, cuts)) in ways.iter().enumerate() {
        // Pass 2 split another way: the next split, round robin.
        let (other, other_cuts) = &ways[(i + 1) % ways.len()];
        let budget = budgets[i % budgets.len()];
        check(
            &format!("{how} / {other} (budget {budget})"),
            streamed(
                engine,
                record,
                kind,
                &cut(sequence, cuts),
                &cut(sequence, other_cuts),
                budget,
            ),
        );
    }
    compared
}

fn example_record(engine: &Engine, path: &str, kind: Container) -> Value {
    let bytes = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(path),
    )
    .unwrap();
    engine.read_metadata(kind, &bytes).unwrap()
}

/// Synthetic inputs: (what, kind, sequence).
fn synthetic() -> Vec<(String, Container, Vec<u8>)> {
    let mut out: Vec<(String, Container, Vec<u8>)> = Vec::new();
    let mut fasta = |what: &str, data: Vec<u8>| out.push((what.into(), Container::Fasta, data));
    fasta("empty", Vec::new());
    fasta("one record", b">s\nACGT\n".to_vec());
    fasta("crlf", b">s\r\nACGT\r\n>t\r\nGG\r\n".to_vec());
    fasta("cr only", b">s\rACGT\r>t\rGG".to_vec());
    fasta("no final newline", b">s\nACGT".to_vec());
    fasta(
        "an existing header",
        b";~schema: x\n;~checksum: AAAA\n>s\nACGT\n".to_vec(),
    );
    let mut many = Vec::new();
    for i in 0..60_000 {
        many.extend_from_slice(format!(">r{i}\nACGTNNACGT\n").as_bytes());
    }
    fasta("60,000 records", many.clone());
    let mut late = many.clone();
    late.extend_from_slice(b";~late: header\n>z\nA\n");
    fasta("a late header line", late);
    let mut long = b">s\n".to_vec();
    long.extend(std::iter::repeat_n(b'A', 3 << 20));
    long.push(b'\n');
    fasta("one 3 MiB line", long);
    let gz = gzip(b">s\nACGT\n");
    fasta("truncated gzip", gz[..gz.len() - 3].to_vec());
    let mut gff = |what: &str, data: Vec<u8>| out.push((what.into(), Container::Gff3, data));
    gff(
        "gff3",
        b"##gff-version 3\nchr1\t.\tgene\t1\t9\t.\t+\t.\tID=g\n".to_vec(),
    );
    gff(
        "gff3 crlf",
        b"##gff-version 3\r\nchr1\t.\tgene\r\n".to_vec(),
    );
    gff("gff3 cr only", b"##gff-version 3\rchr1\t.\tgene\r".to_vec());
    gff("gff3 a version", b"##gff-version 3.1.26\nchr1\n".to_vec());
    gff("gff3 lead only", b"##gff-version 3".to_vec());
    gff("gff3 lead and cr", b"##gff-version 3\r".to_vec());
    gff("gff3 not a version line", b"chr1\t.\tgene\n".to_vec());
    gff("gff3 empty", Vec::new());
    gff("gff3 blank line 1", b"\n##gff-version 3\n".to_vec());
    let mut data_line = b"chr1\t".to_vec();
    data_line.extend(std::iter::repeat_n(b'x', 5_000));
    data_line.push(b'\n');
    gff("gff3 a long data line 1", data_line.clone());
    let mut trailing = b"##gff-version 3".to_vec();
    trailing.extend(std::iter::repeat_n(b' ', 5_000));
    trailing.extend_from_slice(b"\nchr1\n");
    gff("gff3 a version line with 5,000 blanks", trailing);
    let mut unended = b"chr1\t".to_vec();
    unended.extend(std::iter::repeat_n(b'y', 5_000));
    gff("gff3 a long line 1 that never ends", unended);
    let annotation = std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/r4-current/fhgff3/annotation.fhgff3.gff3"),
    )
    .unwrap();
    gff("gff3 an existing header", annotation);
    out.push((
        "gfa".into(),
        Container::Gfa,
        b"H\tVN:Z:1.0\nS\t1\tACGT\nS\t2\tGG\nL\t1\t+\t2\t+\t0M\n".to_vec(),
    ));
    out
}

#[test]
fn the_stream_equals_combine_path_however_it_is_split() {
    let Some(parity) = parity_inputs() else {
        assert!(
            std::env::var_os("FH_REQUIRE_CORPUS").is_none(),
            "the combine parity corpus is required"
        );
        return;
    };
    let scratch = Scratch::new("parity");
    let engine = Engine::new().unwrap();
    let mut rng = Rng(0x0070_13f0);
    let (mut compared, mut inputs) = (0, 0);
    let mut outcomes = std::collections::BTreeMap::<&str, usize>::new();
    for (i, (metadata, mc, sequence, kind)) in parity.iter().enumerate() {
        let what = format!("parity {i}");
        let record = match engine.read_metadata(*mc, metadata) {
            Ok(record) => record,
            Err(e) => {
                // The metadata is refused before the sequence is read, by
                // the stream as by the whole-input combine.
                let streamed = engine.combine_stream_bytes(metadata, *mc, *kind).err();
                let whole = engine.combine_bytes(metadata, *mc, sequence, *kind).err();
                assert_eq!(
                    streamed.as_ref().map(shown),
                    whole.as_ref().map(shown),
                    "{what}"
                );
                assert_eq!(streamed.as_ref().map(shown), Some(shown(&e)), "{what}");
                *outcomes.entry("metadata refused").or_default() += 1;
                compared += 1;
                continue;
            }
        };
        let mut variants = vec![(what.clone(), sequence.clone(), Vec::new())];
        if !is_gzip(sequence) && i % 3 == 0 {
            variants.push((format!("{what} gzip"), gzip(sequence), vec![0]));
            let (b, offsets) = bgzf(sequence, 997);
            variants.push((format!("{what} bgzf"), b, offsets));
        }
        for (what, input, members) in variants {
            let outcome = match native(&engine, &record, *kind, &input, &scratch.0) {
                Outcome::Written(..) => "written",
                Outcome::Failed(e) if e.starts_with("Rejected") => "rejected",
                Outcome::Failed(_) => "failure",
            };
            *outcomes.entry(outcome).or_default() += 1;
            compared += differential(
                &engine,
                &what,
                &record,
                *kind,
                &input,
                &members,
                &mut rng,
                &scratch.0,
                i % 2 == 0 || outcome != "written",
            );
            inputs += 1;
        }
    }
    eprintln!("{inputs} inputs, {compared} comparisons, outcomes {outcomes:?}");
    assert!(
        outcomes["written"] > 300 && outcomes["rejected"] > 200,
        "{outcomes:?}"
    );
    assert!(compared > 3_000, "too few comparisons: {compared}");
}

#[test]
fn the_stream_equals_combine_path_on_synthetic_inputs() {
    let scratch = Scratch::new("synthetic");
    let engines = [
        ("default", Engine::new().unwrap()),
        (
            "narrow",
            EngineBuilder::new()
                .limit(LimitKind::HeaderBytes, 4_000)
                .limit(LimitKind::HeaderLines, 200)
                .limit(LimitKind::InMemoryDecompressedBytes, 8_000)
                .build()
                .unwrap(),
        ),
    ];
    let mut rng = Rng(0x0070_13f1);
    let (mut compared, mut inputs) = (0, 0);
    let mut outcomes = std::collections::BTreeMap::<String, usize>::new();
    for (name, engine) in &engines {
        let fhr = example_record(engine, "examples/example.fhr.fasta", Container::Fasta);
        let fhgff3 = example_record(
            engine,
            "examples/r4-current/fhgff3/annotation.fhgff3.gff3",
            Container::Gff3,
        );
        for (what, kind, plain) in synthetic() {
            let record = if kind == Container::Gff3 {
                &fhgff3
            } else {
                &fhr
            };
            let (b, offsets) = bgzf(&plain, 65_280);
            let (small, small_offsets) = bgzf(&plain, 1_000);
            for (variant, input, members) in [
                ("plain", plain.clone(), Vec::new()),
                ("gzip", gzip(&plain), vec![0]),
                ("bgzf", b, offsets),
                ("small blocks", small, small_offsets),
            ] {
                if what.starts_with("truncated") && variant != "plain" {
                    continue;
                }
                let label = format!("{name} {what} {variant}");
                let outcome = match native(engine, record, kind, &input, &scratch.0) {
                    Outcome::Written(..) => "written".to_owned(),
                    Outcome::Failed(e) => e.chars().take(60).collect(),
                };
                *outcomes.entry(format!("{what}: {outcome}")).or_default() += 1;
                compared += differential(
                    engine, &label, record, kind, &input, &members, &mut rng, &scratch.0, true,
                );
                inputs += 1;
            }
        }
    }
    eprintln!("{inputs} inputs, {compared} comparisons");
    for (k, v) in &outcomes {
        eprintln!("  {v:3} {k}");
    }
    // The shapes that matter were reached.
    let seen = |what: &str, prefix: &str| {
        assert!(
            outcomes
                .iter()
                .any(|(k, _)| k.starts_with(&format!("{what}: {prefix}"))),
            "{what}: no outcome starting {prefix:?}: {outcomes:?}"
        )
    };
    seen("one record", "written");
    seen("gff3 lead only", "Rejected");
    seen("gff3 lead and cr", "written");
    seen("gff3 cr only", "written");
    seen("gff3 not a version line", "Rejected");
    seen("gff3 a long data line 1", "Rejected");
    seen("gff3 a long line 1 that never ends", "Rejected");
    seen("gff3 a version line with 5,000 blanks", "written");
    seen("gff3 a version line with 5,000 blanks", "Rejected");
    seen("a late header line", "Rejected");
    seen("truncated gzip", "Rejected");
    assert!(compared > 1_000, "too few comparisons: {compared}");
}

/// A second pass that is not the first is refused at the finish (the
/// output released is then wrong), as `combine_path` refuses a file that
/// changed between its reads; one that fails to frame is a rejection.
#[test]
fn a_second_pass_that_differs_is_refused() {
    let engine = Engine::new().unwrap();
    let record = example_record(&engine, "examples/example.fhr.fasta", Container::Fasta);
    let first: &[u8] = b">s\nACGT\n";
    let same = streamed(
        &engine,
        &record,
        Container::Fasta,
        &[first],
        &[first],
        1 << 20,
    );
    assert!(matches!(same, Outcome::Written(..)), "{same:?}");
    for second in [
        &b">s\nACGA\n"[..],
        b">s\nACGTT\n",
        b">s\n",
        b"",
        &gzip(b">s\nACGA\n"),
    ] {
        let got = streamed(
            &engine,
            &record,
            Container::Fasta,
            &[first],
            &[second],
            1 << 20,
        );
        assert_eq!(got, Outcome::Failed("changed".into()), "{second:?}");
    }
    // The same bytes compressed are the same stripped stream.
    let got = streamed(
        &engine,
        &record,
        Container::Fasta,
        &[first],
        &[&gzip(first)],
        1 << 20,
    );
    assert_eq!(got, same);
    // A late header in the second pass only: a rejection.
    let got = streamed(
        &engine,
        &record,
        Container::Fasta,
        &[first],
        &[b">s\nACGT\n;~x: y\n"],
        1 << 20,
    );
    assert!(
        matches!(&got, Outcome::Failed(e) if e.starts_with("Rejected")),
        "{got:?}"
    );
    // The message.
    let mut stream = engine.combine_stream(&record, Container::Fasta).unwrap();
    stream.hash(first).unwrap();
    stream.end_hash().unwrap();
    stream.write(b">s\nACGA\n", &mut Vec::new()).unwrap();
    match stream.finish(&mut Vec::new()) {
        Err(CombineError::Engine(EngineError::InvalidArgument { message })) => assert_eq!(
            message,
            "the sequence changed while combining (the second pass differs from the first)"
        ),
        other => panic!("{other:?}"),
    }
}

/// Calls out of order are state errors that finish the stream.
#[test]
fn calls_out_of_order_are_state_errors() {
    let engine = Engine::new().unwrap();
    let record = example_record(&engine, "examples/example.fhr.fasta", Container::Fasta);
    let state = |r: Result<(), CombineError>, text: &str| match r {
        Err(CombineError::Engine(EngineError::State { message })) => {
            assert_eq!(message, text)
        }
        other => panic!("{other:?}"),
    };
    let new = || engine.combine_stream(&record, Container::Fasta).unwrap();
    let mut s = new();
    state(
        s.write(b"x", &mut Vec::new()).map(|_| ()),
        "the first pass is not over",
    );
    assert_finished(&mut s);
    let mut s = new();
    state(
        s.finish(&mut Vec::new()).map(|_| ()),
        "the first pass is not over",
    );
    let mut s = new();
    s.hash(b">s\nA\n").unwrap();
    s.end_hash().unwrap();
    assert!(s.checksum().is_some());
    state(s.hash(b"x"), "the first pass is over");
    assert_finished(&mut s);
    let mut s = new();
    s.end_hash().unwrap();
    state(s.end_hash(), "the first pass is over");
    let mut s = new();
    s.hash(b">s\nA\n").unwrap();
    s.end_hash().unwrap();
    s.finish(&mut Vec::new()).unwrap_err();
    state(s.hash(b""), "the combine stream is finished");
    // Empty sequence, both passes empty: written.
    let mut s = new();
    s.hash(b"").unwrap();
    s.end_hash().unwrap();
    let mut out = Vec::new();
    assert_eq!(s.write(b"", &mut out).unwrap(), 0);
    let summary = s.finish(&mut out).unwrap();
    assert_eq!(summary.output_bytes, out.len() as u64);
    assert!(out.starts_with(b";~"));
    // A record the container does not carry is refused at the start.
    let gff3 = example_record(
        &engine,
        "examples/r4-current/fhgff3/annotation.fhgff3.gff3",
        Container::Gff3,
    );
    assert!(matches!(
        engine.combine_stream(&gff3, Container::Fasta),
        Err(CombineError::Rejected(_))
    ));
    assert!(matches!(
        engine.combine_stream(&record, Container::MetadataYaml),
        Err(CombineError::Engine(EngineError::InvalidArgument { .. }))
    ));
}

/// Memory does not grow with the sequence: 64 MiB through both passes in
/// 1 MiB chunks, gzip too, with a write's output bounded.
#[test]
fn a_large_sequence_streams_in_bounded_calls() {
    let engine = Engine::new().unwrap();
    let record = example_record(&engine, "examples/example.fhr.fasta", Container::Fasta);
    let mut plain = Vec::with_capacity(64 << 20);
    let line = b"ACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTACGTAC\n";
    plain.extend_from_slice(b">chr1\n");
    while plain.len() < 64 << 20 {
        plain.extend_from_slice(line);
    }
    for input in [plain.clone(), gzip(&plain)] {
        let mut stream = engine.combine_stream(&record, Container::Fasta).unwrap();
        for chunk in input.chunks(1 << 20) {
            stream.hash(chunk).unwrap();
        }
        stream.end_hash().unwrap();
        let mut total = 0u64;
        let mut digest = <sha2::Sha256 as sha2::Digest>::new();
        let mut largest = 0;
        for chunk in input.chunks(1 << 20) {
            let mut rest = chunk;
            while !rest.is_empty() {
                let mut out = Vec::new();
                let n = stream.write(rest, &mut out).unwrap();
                rest = &rest[n..];
                largest = largest.max(out.len());
                total += out.len() as u64;
                sha2::Digest::update(&mut digest, &out);
            }
        }
        let mut out = Vec::new();
        let summary = stream.finish(&mut out).unwrap();
        total += out.len() as u64;
        sha2::Digest::update(&mut digest, &out);
        let whole = engine
            .combine_value(&record, &input, Container::Fasta)
            .unwrap();
        assert_eq!(summary.output_bytes, total);
        assert_eq!(total, whole.output.len() as u64);
        assert_eq!(
            BASE64.encode(&sha2::Digest::finalize(digest)),
            BASE64.encode(&<sha2::Sha256 as sha2::Digest>::digest(&whole.output))
        );
        assert_eq!(summary.checksum, whole.checksum);
        assert!(
            largest < (2 << 20) + Stripper::MAX_STEP_OUTPUT,
            "a write released {largest} bytes"
        );
    }
}

/// Review of #318 (low): a huge output budget is not reserved up front: a
/// gzip sequence (and a plain one, and a strip stream) with `usize::MAX`
/// combines as with the default, the buffer sized as the default sizes it.
#[test]
fn a_huge_output_budget_is_not_reserved_up_front() {
    let engine = Engine::new().unwrap();
    let record = example_record(&engine, "examples/example.fhr.fasta", Container::Fasta);
    let dir = Scratch::new("huge-budget");
    let plain = b">s\nACGT\nACGT\n".repeat(1000);
    for input in [plain.clone(), gzip(&plain)] {
        let mut stream = engine
            .combine_stream(&record, Container::Fasta)
            .unwrap()
            .with_output_budget(usize::MAX);
        stream.hash(&input).unwrap();
        stream.end_hash().unwrap();
        let mut output = Vec::new();
        assert_eq!(stream.write(&input, &mut output).unwrap(), input.len());
        let summary = stream.finish(&mut output).unwrap();
        assert_eq!(
            written(&summary, output),
            native(&engine, &record, Container::Fasta, &input, &dir.0)
        );
        let mut stripper = engine
            .stripper(Container::Fasta)
            .unwrap()
            .with_output_budget(usize::MAX);
        assert!(stripper.reserve_feed(&input));
        let mut payload = Vec::new();
        assert_eq!(stripper.feed(&input, &mut payload).unwrap(), input.len());
        stripper.finish(&mut payload).unwrap();
        assert_eq!(payload, plain);
    }
}

/// Review of #318 (P3-1): a GFF3 line 1 around the lead's cap (the header
/// limit + 16 bytes), ending in a lone CR, a CRLF or an LF, split at every
/// byte in pass 1, gives `combine_path`'s outcome: a lone CR at the end of
/// a chunk must not decide the line differently from one mid-chunk.
#[test]
fn a_gff3_line_1_near_the_lead_cap_however_it_is_split() {
    let scratch = Scratch::new("lead-cap");
    let mut compared = 0;
    for header_bytes in [64u64, 300] {
        let engine = EngineBuilder::new()
            .limit(LimitKind::HeaderBytes, header_bytes)
            .build()
            .unwrap();
        // Read at the default limits: the header is past these, so the
        // line 1's verdict (which comes first) is what is compared.
        let record = example_record(
            &Engine::new().unwrap(),
            "examples/r4-current/fhgff3/annotation.fhgff3.gff3",
            Container::Gff3,
        );
        let hb = header_bytes as usize;
        for pad in [
            hb - 20,
            hb - 16,
            hb - 15,
            hb - 14,
            hb,
            hb + 1,
            hb + 2,
            hb + 16,
        ] {
            for end in ["\r", "\r\n", "\n"] {
                let sequence = format!(
                    "##gff-version 3{}{end}chr1\ts\tgene\t1\t2\t.\t+\t.\tID=g1\n",
                    " ".repeat(pad - 15)
                )
                .into_bytes();
                let expected = native(&engine, &record, Container::Gff3, &sequence, &scratch.0);
                // The framer under it (the verify and strip streams) too.
                let framed = |pieces: &[&[u8]]| {
                    let mut verifier = engine.stream(Operation::Verify, Container::Gff3);
                    let mut stripper = engine.stripper(Container::Gff3).unwrap();
                    let mut out = Vec::new();
                    let mut stripped = Ok(());
                    for piece in pieces {
                        verifier.feed(piece).unwrap();
                        if stripped.is_ok() {
                            stripped = stripper.feed(piece, &mut out).map(|_| ());
                        }
                    }
                    if stripped.is_ok() {
                        stripped = stripper.finish(&mut out).map(|_| ());
                    }
                    let codes: Vec<String> = verifier
                        .finish()
                        .unwrap()
                        .diagnostics
                        .iter()
                        .map(|d| d.code.to_string())
                        .collect();
                    // `written_bytes` depends on the split (documented).
                    let stripped = match stripped {
                        Ok(()) => "stripped".to_owned(),
                        Err(fair_bioheaders_tools::StripError::Framing { diagnostic, .. }) => {
                            diagnostic.code.to_string()
                        }
                        Err(e) => format!("{e:?}"),
                    };
                    (codes, stripped)
                };
                let whole = framed(&[&sequence]);
                for at in 0..=sequence.len() {
                    let (a, b) = sequence.split_at(at);
                    assert_eq!(
                        framed(&[a, b]),
                        whole,
                        "framed: header_bytes {header_bytes}, line 1 of {pad} bytes + {end:?}, split at {at}"
                    );
                    let got = streamed(
                        &engine,
                        &record,
                        Container::Gff3,
                        &[a, b],
                        &[&sequence],
                        1 << 20,
                    );
                    assert_eq!(
                        got, expected,
                        "header_bytes {header_bytes}, line 1 of {pad} bytes + {end:?}, split at {at}"
                    );
                    compared += 1;
                }
            }
        }
    }
    eprintln!("{compared} comparisons");
}
