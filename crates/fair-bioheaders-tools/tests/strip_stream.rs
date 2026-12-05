// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The push-mode strip (`Engine::stripper`, specs/017 slice 1b) against the
//! pull-mode `strip_reader` and the atomic `strip_bytes`.
//!
//! For every `strip-parity.json` input, with its explicit container and with
//! `Auto`, and for EVERY chunk size from 1 byte to the whole input: feeding
//! the chunks to a `Stripper` (and the unconsumed rest again, until each
//! chunk is consumed) gives exactly what `strip_reader` gives when its
//! reader returns the same input steps (payload bytes, summary, or the
//! rejection's diagnostic and `written_bytes`), `written_bytes` is exactly
//! the payload released, no feed releases more than its budget plus one
//! step, and a stripped input gives `strip_bytes`'s payload and summary. A
//! few chunk sizes also run with tiny output budgets, so feeds stop early.
//! How much payload precedes a rejection depends on the chunk boundaries
//! (as on every streaming path); the counts are pinned.

mod corpus;

use fair_bioheaders_tools::{Container, Engine, EngineError, StripError, StripSummary, Stripper};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

fn resolve(rel: &str) -> PathBuf {
    let path = match rel.strip_prefix("{REPO}/") {
        Some(r) => Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(r),
        None => {
            let r = rel.strip_prefix("{CORP}/").expect("manifest path");
            let (dir, rest) = r.split_once('/').unwrap();
            let pin = match dir {
                "spec-34bbe21a" => &corpus::C_SOURCE,
                "spec-v060" => &corpus::C_FROZEN,
                other => panic!("unknown corpus {other}"),
            };
            corpus::locate(pin)
                .unwrap_or_else(|| panic!("{rel}: corpus missing"))
                .join(rest)
        }
    };
    assert!(path.is_file(), "{} is missing", path.display());
    path
}

/// What a strip produced, comparable across the three entry points.
#[derive(Debug, PartialEq)]
enum Outcome {
    Stripped(Vec<u8>, StripSummary),
    Rejected {
        code: String,
        message: String,
        line: Option<u64>,
        written: u64,
        released: Vec<u8>,
    },
    Failed(String),
}

fn outcome(result: Result<StripSummary, StripError>, payload: Vec<u8>) -> Outcome {
    match result {
        Ok(summary) => Outcome::Stripped(payload, summary),
        Err(StripError::Framing {
            diagnostic,
            written_bytes,
        }) => Outcome::Rejected {
            code: diagnostic.code.to_owned(),
            message: diagnostic.message.clone(),
            line: diagnostic.location.header_line,
            written: written_bytes,
            released: payload,
        },
        Err(StripError::Engine(e)) => Outcome::Failed(e.to_string()),
    }
}

/// A reader returning `data` in the `Stripper`'s input steps: each chunk of
/// `size` bytes, split into 1 KiB steps for gzip and 64 KiB ones otherwise.
struct Steps<'a> {
    data: &'a [u8],
    size: usize,
    step: usize,
    left_in_chunk: usize,
}

impl Read for Steps<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.left_in_chunk == 0 {
            self.left_in_chunk = self.data.len().min(self.size);
        }
        let n = self.left_in_chunk.min(self.step).min(buffer.len());
        buffer[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        self.left_in_chunk -= n;
        Ok(n)
    }
}

fn push(engine: &Engine, c: Container, data: &[u8], size: usize, budget: usize) -> Outcome {
    let mut stripper = match engine.stripper(c) {
        Ok(s) => s.with_output_budget(budget),
        Err(e) => return outcome(Err(e), Vec::new()),
    };
    let mut out = Vec::new();
    for chunk in data.chunks(size) {
        let mut rest = chunk;
        while !rest.is_empty() {
            let before = out.len();
            match stripper.feed(rest, &mut out) {
                Ok(n) => {
                    assert!(n > 0, "a feed of {} bytes consumed nothing", rest.len());
                    assert!(out.len() - before < budget + Stripper::MAX_STEP_OUTPUT);
                    rest = &rest[n..];
                }
                Err(e) => return outcome(Err(e), out),
            }
        }
        // Empty feeds change nothing.
        assert_eq!(stripper.feed(&[], &mut out).unwrap(), 0);
    }
    let result = stripper.finish(&mut out);
    outcome(result, out)
}

fn pull(engine: &Engine, c: Container, data: &[u8], size: usize) -> Outcome {
    let step = if data.starts_with(&[0x1f, 0x8b]) {
        1 << 10
    } else {
        1 << 16
    };
    let reader = Steps {
        data,
        size,
        step,
        left_in_chunk: 0,
    };
    let mut out = Vec::new();
    let result = engine.strip_reader(c, reader, &mut out);
    outcome(result, out)
}

/// Strips: every chunk size of every input and container (799,642), plus
/// output budgets 1 and 64 at chunk sizes 1, 7, 1024 and the whole input.
const RUNS: (usize, usize) = (799_642, 806_630);

#[test]
fn stripper_equals_strip_reader_at_every_chunk_size() {
    let engine = Engine::new().unwrap();
    let manifest: serde_json::Value = serde_json::from_slice(
        &std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/strip-parity.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 577);
    let (mut runs, mut rejected_inputs, mut varying) = (0usize, 0usize, Vec::new());
    let (mut gzip_inputs, mut default_runs) = (0usize, 0usize);
    for entry in entries {
        let rel = entry["file"].as_str().unwrap();
        let data = std::fs::read(resolve(rel)).unwrap();
        if data.starts_with(&[0x1f, 0x8b]) {
            gzip_inputs += 1;
        }
        let explicit = match entry["kind"].as_str().unwrap() {
            "gfa" => Container::Gfa,
            "gff3" => Container::Gff3,
            _ => Container::Fasta,
        };
        for c in [explicit, Container::Auto] {
            let whole = engine.strip_bytes(c, &data).ok();
            let mut written = std::collections::BTreeSet::new();
            let len = data.len().max(1);
            for size in 1..=len {
                let budgets: &[usize] = if [1, 7, 1024, len].contains(&size) {
                    &[Stripper::DEFAULT_OUTPUT_BUDGET, 1, 64]
                } else {
                    &[Stripper::DEFAULT_OUTPUT_BUDGET]
                };
                for &budget in budgets {
                    let at = format!("{rel} {c:?} chunk {size} budget {budget}");
                    let pushed = push(&engine, c, &data, size, budget);
                    assert_eq!(pushed, pull(&engine, c, &data, size), "{at}");
                    match (&pushed, &whole) {
                        (Outcome::Stripped(p, s), Some((wp, ws))) => {
                            assert!(p == wp && s == ws, "{at}: != strip_bytes");
                        }
                        (Outcome::Stripped(..), None) | (_, Some(_)) => {
                            panic!("{at}: stream and strip_bytes disagree")
                        }
                        (
                            Outcome::Rejected {
                                written: w,
                                released,
                                ..
                            },
                            None,
                        ) => {
                            assert_eq!(*w, released.len() as u64, "{at}");
                            written.insert(*w);
                        }
                        (Outcome::Failed(_), None) => {}
                    }
                    runs += 1;
                    if budget == Stripper::DEFAULT_OUTPUT_BUDGET {
                        default_runs += 1;
                    }
                }
            }
            if !written.is_empty() {
                rejected_inputs += 1;
                if written.len() > 1 {
                    varying.push(format!("{rel} {c:?}: {written:?}"));
                }
            }
        }
    }
    println!(
        "{runs} streamed strips ({gzip_inputs} gzip inputs); {rejected_inputs} rejected inputs; \
         written_bytes varies with the chunk size for {}: {varying:#?}",
        varying.len()
    );
    assert_eq!(
        ((default_runs, runs), rejected_inputs, varying.len()),
        (RUNS, 62, 48),
        "pinned: strips, rejected (input, container) pairs, pairs whose written_bytes varies"
    );
}

/// A highly compressible gzip (hundreds to one): one large compressed chunk
/// still releases at most the budget plus one step per feed.
#[test]
fn a_feed_releases_a_bounded_amount_whatever_the_ratio() {
    let line = [b'N'; 80];
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    encoder.write_all(b";~a: b\n>chr\n").unwrap();
    let lines = (64 << 20) / 81;
    for _ in 0..lines {
        encoder.write_all(&line).unwrap();
        encoder.write_all(b"\n").unwrap();
    }
    let gz = encoder.finish().unwrap();
    let payload = 5 + lines as u64 * 81;
    assert!(gz.len() < (1 << 20), "{} compressed bytes", gz.len());
    let engine = Engine::new().unwrap();
    for c in [Container::Fasta, Container::Auto] {
        let mut s = engine.stripper(c).unwrap();
        let (mut released, mut feeds, mut largest) = (0u64, 0usize, 0usize);
        let mut rest = &gz[..];
        while !rest.is_empty() {
            let mut out = Vec::new();
            let n = s.feed(rest, &mut out).unwrap();
            largest = largest.max(out.len());
            released += out.len() as u64;
            feeds += 1;
            rest = &rest[n..];
        }
        let mut out = Vec::new();
        let summary = s.finish(&mut out).unwrap();
        released += out.len() as u64;
        assert_eq!((released, summary.payload_bytes), (payload, payload));
        assert!(
            largest < Stripper::DEFAULT_OUTPUT_BUDGET + Stripper::MAX_STEP_OUTPUT,
            "{largest}"
        );
        // Each feed but the last released at least the budget.
        assert!(feeds >= 30, "{feeds} feeds");
    }
}

#[test]
fn a_finished_stripper_refuses_more_input() {
    let engine = Engine::new().unwrap();
    let mut s = engine.stripper(Container::Fasta).unwrap();
    let mut out = Vec::new();
    assert_eq!(s.feed(b";~a: b\n>s\nAC", &mut out).unwrap(), 12);
    assert_eq!(out, b">s\nAC");
    // Here the rejecting chunk releases nothing (the framer rejects before
    // passing the chunk on), so written_bytes counts the earlier release.
    let err = s.feed(b"GT\n;~late: x\n", &mut out).unwrap_err();
    assert!(
        matches!(
            err,
            StripError::Framing {
                written_bytes: 5,
                ..
            }
        ),
        "{err:?}"
    );
    assert_eq!(out, b">s\nAC");
    assert!(matches!(
        s.feed(b">t\n", &mut out),
        Err(StripError::Engine(EngineError::State { .. }))
    ));
    assert!(matches!(
        s.finish(&mut out),
        Err(StripError::Engine(EngineError::State { .. }))
    ));
    assert!(matches!(
        engine.stripper(Container::MetadataYaml),
        Err(StripError::Engine(EngineError::InvalidArgument { .. }))
    ));
}
