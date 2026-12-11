// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The push form of vitalStats (spec 017 T013e): `Engine::vital_stats_stream`
//! gives what `vital_stats_bytes` (one update of the whole input) and
//! `vital_stats_reader` give, however the input is split into chunks.
//!
//! A chunk-boundary differential: every distinct input of
//! `corpus/vitalstats-parity.json` (and each plain one again as gzip and as
//! BGZF), plus synthetic inputs that cross the 1 MiB windows (a late header
//! line and a bad base on either side of a window boundary, CRLF, many tiny
//! records, gzip members and BGZF blocks), each split into 1-byte chunks
//! (up to 64 KiB of input), at seeded random offsets with empty chunks among
//! them, between every CR and LF, inside every header line, at every gzip
//! member and BGZF block boundary and one byte either side, and at every
//! window boundary of the decompressed input and one byte either side;
//! under the default limits and under narrow header and in-memory limits.

mod corpus;

use data_encoding::BASE64;
use fair_bioheaders_tools::{
    Engine, EngineBuilder, LimitKind, VitalStats, VitalStatsError, VitalStatsStream,
};
use std::io::Write;
use std::path::{Path, PathBuf};

const WINDOW: usize = 1 << 20;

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

/// Every distinct input of the parity manifest (`None` when a corpus file
/// is missing).
fn parity_inputs() -> Option<Vec<Vec<u8>>> {
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/vitalstats-parity.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    for entry in manifest["entries"].as_array().unwrap() {
        let bytes = match entry.get("input_base64").and_then(|v| v.as_str()) {
            Some(b64) => BASE64.decode(b64.as_bytes()).unwrap(),
            None => std::fs::read(resolve(entry["file"].as_str().unwrap())?).unwrap(),
        };
        if seen.insert(corpus::sha256_hex(&bytes)) {
            out.push(bytes);
        }
    }
    Some(out)
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// BGZF-like: gzip members of at most 65,280 input bytes and an empty
/// member at the end; the member offsets too.
fn bgzf(data: &[u8]) -> (Vec<u8>, Vec<usize>) {
    let mut out = Vec::new();
    let mut offsets = Vec::new();
    for block in data.chunks(65_280).chain(std::iter::once(&[][..])) {
        offsets.push(out.len());
        out.extend_from_slice(&gzip(block));
    }
    (out, offsets)
}

fn is_gzip(data: &[u8]) -> bool {
    data.starts_with(&[0x1f, 0x8b])
}

/// A result as text: every field of the statistics, the warnings, or the
/// failure's kind and text (a framing diagnostic's code, message and line).
fn shown(result: &Result<(VitalStats, Vec<String>), VitalStatsError>) -> String {
    match result {
        Ok((stats, warnings)) => format!("ok {stats:?} {warnings:?}"),
        Err(VitalStatsError::Framing(d)) => {
            format!("framing {} {:?} {:?}", d.code, d.message, d.location)
        }
        Err(VitalStatsError::Data(m)) => format!("data {m:?}"),
        Err(VitalStatsError::Engine(e)) => format!("engine {e}"),
        Err(VitalStatsError::OutOfMemory(m)) => format!("out-of-memory {m}"),
    }
}

/// The stream's result over `pieces`, checking that once an update fails
/// every later update and the finish fail the same way.
fn streamed(
    engine: &Engine,
    pieces: &[&[u8]],
) -> Result<(VitalStats, Vec<String>), VitalStatsError> {
    let mut stream: VitalStatsStream = engine.vital_stats_stream().unwrap();
    let mut failure: Option<String> = None;
    for piece in pieces {
        match stream.update(piece) {
            Ok(()) => assert!(failure.is_none(), "an update after a failure succeeded"),
            Err(e) => {
                let text = shown(&Err(e));
                if let Some(first) = &failure {
                    assert_eq!(&text, first, "a later update fails differently");
                }
                failure = Some(text);
            }
        }
    }
    let result = stream.finish();
    if let Some(first) = &failure {
        assert_eq!(&shown(&result), first, "finish fails differently");
    }
    result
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
    // Seeded random offsets, some repeated (empty chunks).
    for round in 0..3 {
        let count = 1 + rng.below(if data.len() > 100_000 { 40 } else { 12 });
        let mut cuts: Vec<usize> = (0..count).map(|_| rng.below(data.len() + 1)).collect();
        let again = cuts[rng.below(cuts.len())];
        cuts.extend([again, again, 0, data.len()]);
        out.push((format!("random {round}"), cuts));
    }
    // Small random chunks (1 to 16 bytes, empty ones among them).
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
        // Every member boundary, and one byte either side.
        let cuts: Vec<usize> = members
            .iter()
            .flat_map(|m| [m.saturating_sub(1), *m, m + 1])
            .collect();
        out.push(("members".into(), cuts));
    } else {
        // Between every CR and LF, inside every line that starts with ';'.
        let mut crlf = Vec::new();
        let mut header = Vec::new();
        for (i, w) in data.windows(2).enumerate() {
            if w == b"\r\n" {
                crlf.push(i + 1);
            }
            if (i == 0 && w[0] == b';') || (w[0] == b'\n' && w[1] == b';') {
                let start = if i == 0 { 0 } else { i + 1 };
                let end = data[start..]
                    .iter()
                    .position(|b| *b == b'\n')
                    .map_or(data.len(), |p| start + p);
                header.extend([start + 1, start + 2, (start + end) / 2, end]);
            }
        }
        if !crlf.is_empty() {
            out.push(("crlf".into(), crlf));
        }
        if !header.is_empty() {
            out.push(("header lines".into(), header));
        }
        // Each window boundary of the (plain) input and one byte either side.
        let windows: Vec<usize> = (1..=data.len() / WINDOW)
            .flat_map(|k| [k * WINDOW - 1, k * WINDOW, k * WINDOW + 1])
            .collect();
        if !windows.is_empty() {
            out.push(("windows".into(), windows));
        }
    }
    out
}

/// Compare every split (and 1-byte chunks when small, and the reader) with
/// the whole-input result; returns the number of comparisons.
fn differential(
    engine: &Engine,
    what: &str,
    data: &[u8],
    members: &[usize],
    rng: &mut Rng,
) -> usize {
    let whole = shown(&engine.vital_stats_bytes(data));
    let mut compared = 0;
    let mut check = |how: &str, got: String| {
        assert_eq!(got, whole, "{what}: {how} differs from the whole input");
        compared += 1;
    };
    check("one update", shown(&streamed(engine, &[data])));
    check("reader", shown(&engine.vital_stats_reader(data)));
    if data.len() <= 64 << 10 {
        let bytes: Vec<&[u8]> = data.chunks(1).collect();
        check("1-byte chunks", shown(&streamed(engine, &bytes)));
    }
    for (how, cuts) in splits(data, members, rng) {
        check(&how, shown(&streamed(engine, &cut(data, &cuts))));
    }
    compared
}

/// Inputs whose 1 MiB windows matter (the reference's `read_chunks`): a
/// bad base and a late header line on either side of a window boundary,
/// LF, CRLF and CR, with the outcome the windows give: a late header line
/// wins over a bad base in its own window or a later one, and loses to one
/// in an earlier window (as `vitalstats_parity.rs` pins against the
/// reference); and inputs that must compute.
fn window_inputs() -> Vec<(String, Vec<u8>, &'static str)> {
    fn make(bad_at: usize, late_at: usize, eol: &[u8]) -> (Vec<u8>, &'static str) {
        let mut out = b";~schema: x".to_vec();
        out.extend_from_slice(eol);
        out.extend_from_slice(b">r");
        out.extend_from_slice(eol);
        let (mut bad, mut late) = (Some(bad_at), Some(late_at));
        let (mut stray, mut late_line) = (None, None);
        while out.len() < 3 * WINDOW + 5000 {
            if bad.is_some_and(|b| out.len() >= b) {
                stray = Some(out.len() + 3);
                out.extend_from_slice(b"ACGX");
                out.extend_from_slice(eol);
                bad = None;
            }
            if late.is_some_and(|l| out.len() >= l) {
                // Found in the window that holds its second byte.
                late_line = Some(out.len() + 1);
                out.extend_from_slice(b";~late: 1");
                out.extend_from_slice(eol);
                late = None;
            }
            out.extend_from_slice(&b"ACGTNNacgt".repeat(8));
            out.extend_from_slice(eol);
        }
        let outcome = match (stray, late_line) {
            (None, None) => "ok",
            (Some(_), None) => "data",
            (None, Some(_)) => "framing",
            (Some(s), Some(l)) => {
                if l / WINDOW <= s / WINDOW {
                    "framing"
                } else {
                    "data"
                }
            }
        };
        (out, outcome)
    }
    let mut out = Vec::new();
    for (bad, late) in [
        (1000, WINDOW + 5000),
        (1000, 500_000),
        (WINDOW + 100, 2000),
        (WINDOW + 10, 2 * WINDOW + 10),
        (WINDOW - 90, WINDOW - 40),
        (WINDOW - 3, WINDOW - 60),
        (usize::MAX, WINDOW - 1),
        (WINDOW - 1, usize::MAX),
        (usize::MAX, usize::MAX),
    ] {
        for eol in [&b"\n"[..], b"\r\n", b"\r"] {
            let (data, outcome) = make(bad, late, eol);
            out.push((
                format!("window bad {bad} late {late} eol {eol:?}"),
                data,
                outcome,
            ));
        }
    }
    // A late header line whose ';' ends one window and '~' starts the next.
    let mut split = b">r\n".to_vec();
    while split.len() < WINDOW - 2 {
        split.extend_from_slice(b"ACGT\n");
    }
    split.truncate(WINDOW - 2);
    split.extend_from_slice(b"\n;~late: 1\nACGT\n");
    out.push((
        "late line across a window boundary".into(),
        split,
        "framing",
    ));
    // Many tiny records (the length lists grow), an empty record among them.
    let mut tiny = Vec::new();
    for i in 0..250_000 {
        tiny.extend_from_slice(if i % 1000 == 7 { b">e\n" } else { b">s\nAN\n" });
    }
    out.push(("tiny records".into(), tiny, "ok"));
    // One long line (no line ends at all after the name).
    let mut long = b">one\n".to_vec();
    long.extend(std::iter::repeat_n(b'G', 2 * WINDOW + 17));
    out.push(("one long line".into(), long, "ok"));
    out
}

#[test]
fn the_stream_equals_the_whole_input_however_it_is_split() {
    let Some(parity) = parity_inputs() else {
        assert!(
            std::env::var_os("FH_REQUIRE_CORPUS").is_none(),
            "the vitalStats parity corpus is required"
        );
        return;
    };
    let engines = [
        ("default", Engine::new().unwrap()),
        (
            "narrow",
            EngineBuilder::new()
                .limit(LimitKind::HeaderBytes, 200)
                .limit(LimitKind::HeaderLines, 3)
                .limit(LimitKind::InMemoryDecompressedBytes, 300)
                .build()
                .unwrap(),
        ),
    ];
    let mut rng = Rng(0x0070_13e5);
    let mut compared = 0;
    let mut inputs = 0;
    let mut outcomes = std::collections::BTreeMap::<&str, usize>::new();
    for (name, engine) in &engines {
        for (i, data) in parity.iter().enumerate() {
            let mut variants = vec![(format!("{name} parity {i}"), data.clone(), Vec::new())];
            if !is_gzip(data) && (*name == "default" || i % 4 == 0) {
                variants.push((format!("{name} parity {i} gzip"), gzip(data), vec![0]));
                let (b, offsets) = bgzf(data);
                variants.push((format!("{name} parity {i} bgzf"), b, offsets));
            }
            for (what, input, members) in variants {
                let kind = match engine.vital_stats_bytes(&input) {
                    Ok(_) => "computed",
                    Err(VitalStatsError::Framing(_)) => "rejected",
                    Err(VitalStatsError::Data(_)) => "no-stats",
                    Err(_) => "failure",
                };
                *outcomes.entry(kind).or_default() += 1;
                compared += differential(engine, &what, &input, &members, &mut rng);
                inputs += 1;
            }
        }
    }
    let engine = Engine::new().unwrap();
    for (what, plain, _) in window_inputs() {
        compared += differential(&engine, &what, &plain, &[], &mut rng);
        let gz = gzip(&plain);
        compared += differential(&engine, &format!("{what} gzip"), &gz, &[0], &mut rng);
        let (b, offsets) = bgzf(&plain);
        compared += differential(&engine, &format!("{what} bgzf"), &b, &offsets, &mut rng);
        inputs += 3;
    }
    eprintln!("{inputs} inputs, {compared} comparisons, outcomes {outcomes:?}");
    // Pinned: a changed manifest or generator must update these.
    assert_eq!(parity.len(), 608, "distinct parity inputs");
    assert!(outcomes["computed"] > 600 && outcomes["rejected"] > 100 && outcomes["no-stats"] > 200);
    assert!(compared > 10_000, "too few comparisons: {compared}");
}

#[test]
fn the_window_outcomes_are_the_references() {
    let engine = Engine::new().unwrap();
    let mut seen = std::collections::BTreeMap::<&str, usize>::new();
    for (what, data, outcome) in window_inputs() {
        for input in [data.clone(), gzip(&data)] {
            let result = shown(&engine.vital_stats_bytes(&input));
            let ok = match outcome {
                "framing" => result.starts_with("framing R10"),
                "data" => result.starts_with("data ") && result.contains("holds 'X'"),
                _ => result.starts_with("ok "),
            };
            assert!(ok, "{what}: expected {outcome}, got {result}");
        }
        *seen.entry(outcome).or_default() += 1;
    }
    assert!(
        seen["framing"] >= 10 && seen["data"] >= 6 && seen["ok"] >= 4,
        "{seen:?}"
    );
}

#[test]
fn a_failed_stream_stays_failed() {
    let engine = Engine::new().unwrap();
    // A verdict found while pushing: every later update and the finish
    // give it again, and nothing more is read.
    let mut stream = engine.vital_stats_stream().unwrap();
    stream.update(b">s\nACGT\n;~late: x\n").unwrap();
    let first = stream.update(&[b'A'; WINDOW]).unwrap_err();
    assert!(matches!(first, VitalStatsError::Framing(_)), "{first:?}");
    let again = stream.update(b"ACGT").unwrap_err();
    assert_eq!(shown(&Err(again)), shown(&Err(first.clone())));
    assert_eq!(shown(&stream.finish()), shown(&Err(first)));
    // A data error.
    let mut stream = engine.vital_stats_stream().unwrap();
    stream.update(b"ACGT\n").unwrap();
    let first = stream.update(&[b'\n'; WINDOW]).unwrap_err();
    assert!(matches!(&first, VitalStatsError::Data(m) if m.contains("before the first")));
    assert!(
        stream.update(&[]).is_err(),
        "an empty update after a failure"
    );
    assert_eq!(shown(&stream.finish()), shown(&Err(first)));
    // A stream dropped at any point is fine.
    let mut stream = engine.vital_stats_stream().unwrap();
    stream.update(&gzip(b">s\nACGT\n")[..7]).unwrap();
    drop(stream);
    // Empty input, and only empty chunks.
    let empty = shown(&engine.vital_stats_bytes(b""));
    assert!(empty.contains("no '>' records"), "{empty}");
    assert_eq!(shown(&streamed(&engine, &[b"", b""])), empty);
    assert_eq!(shown(&streamed(&engine, &[])), empty);
    // A truncated gzip member is found at the finish.
    let gz = gzip(b">s\nACGT\n");
    let truncated = &gz[..gz.len() - 3];
    let whole = shown(&engine.vital_stats_bytes(truncated));
    assert!(whole.starts_with("framing R1"), "{whole}");
    assert_eq!(
        shown(&streamed(&engine, &truncated.chunks(1).collect::<Vec<_>>())),
        whole
    );
}

#[test]
fn a_large_chunk_after_a_one_byte_one_is_not_copied_whole() {
    // The transport is decided by two bytes; a one-byte first chunk is
    // buffered, and the next chunk must not be appended to that buffer
    // whole. Equivalent results either way; this checks it also works for
    // gzip and plain inputs whose first chunk is one byte.
    let engine = Engine::new().unwrap();
    let mut plain = b">s\n".to_vec();
    plain.extend(std::iter::repeat_n(b'A', 3 * WINDOW));
    plain.push(b'\n');
    for data in [plain.clone(), gzip(&plain)] {
        let whole = shown(&engine.vital_stats_bytes(&data));
        assert!(whole.starts_with("ok "), "{whole}");
        assert_eq!(shown(&streamed(&engine, &[&data[..1], &data[1..]])), whole);
        assert_eq!(
            shown(&streamed(
                &engine,
                &[&data[..1], &[], &data[1..2], &data[2..]]
            )),
            whole
        );
    }
}
