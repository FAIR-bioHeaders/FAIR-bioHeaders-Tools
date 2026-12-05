// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The push-mode strip (`Engine::stripper`, specs/017 slice 1b) against the
//! pull-mode `strip_reader` and the atomic `strip_bytes`.
//!
//! For every `strip-parity.json` input, with its explicit container and with
//! `Auto`, and for EVERY chunk size from 1 byte to the whole input: feeding
//! the chunks to a `Stripper` gives exactly what `strip_reader` gives when
//! its reader returns the same chunks (payload bytes, summary, or the
//! rejection's diagnostic and `written_bytes`), `written_bytes` is exactly
//! the payload released, and a stripped input gives `strip_bytes`'s payload
//! and summary. How much payload precedes a rejection depends on the chunk
//! boundaries (as on every streaming path); the test prints how often.

mod corpus;

use fair_bioheaders_tools::{Container, Engine, StripError, StripSummary};
use std::io::Read;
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

struct Trickle<'a> {
    data: &'a [u8],
    size: usize,
}

impl Read for Trickle<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.data.len().min(self.size).min(buffer.len());
        buffer[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn push(engine: &Engine, c: Container, data: &[u8], size: usize) -> Outcome {
    let mut stripper = match engine.stripper(c) {
        Ok(s) => s,
        Err(e) => return outcome(Err(e), Vec::new()),
    };
    let mut out = Vec::new();
    for chunk in data.chunks(size) {
        if let Err(e) = stripper.feed(chunk, &mut out) {
            return outcome(Err(e), out);
        }
        // Empty feeds change nothing.
        stripper.feed(&[], &mut out).unwrap();
    }
    let result = stripper.finish(&mut out);
    outcome(result, out)
}

fn pull(engine: &Engine, c: Container, data: &[u8], size: usize) -> Outcome {
    let mut out = Vec::new();
    let result = engine.strip_reader(c, Trickle { data, size }, &mut out);
    outcome(result, out)
}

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
    for entry in entries {
        let rel = entry["file"].as_str().unwrap();
        let data = std::fs::read(resolve(rel)).unwrap();
        let explicit = match entry["kind"].as_str().unwrap() {
            "gfa" => Container::Gfa,
            "gff3" => Container::Gff3,
            _ => Container::Fasta,
        };
        for c in [explicit, Container::Auto] {
            let whole = match engine.strip_bytes(c, &data) {
                Ok((payload, summary)) => Some((payload, summary)),
                Err(_) => None,
            };
            let mut written = std::collections::BTreeSet::new();
            for size in 1..=data.len().max(1) {
                let pushed = push(&engine, c, &data, size);
                assert_eq!(
                    pushed,
                    pull(&engine, c, &data, size),
                    "{rel} {c:?} chunk {size}"
                );
                match (&pushed, &whole) {
                    (Outcome::Stripped(p, s), Some((wp, ws))) => {
                        assert!(
                            p == wp && s == ws,
                            "{rel} {c:?} chunk {size}: != strip_bytes"
                        );
                    }
                    (Outcome::Stripped(..), None) | (_, Some(_)) => {
                        panic!("{rel} {c:?} chunk {size}: stream and strip_bytes disagree")
                    }
                    (
                        Outcome::Rejected {
                            written: w,
                            released,
                            ..
                        },
                        None,
                    ) => {
                        assert_eq!(*w, released.len() as u64, "{rel} {c:?} chunk {size}");
                        written.insert(*w);
                    }
                    (Outcome::Failed(_), None) => {}
                }
                runs += 1;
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
        "{runs} streamed strips; {rejected_inputs} rejected inputs; written_bytes varies with the chunk size for {}: {varying:#?}",
        varying.len()
    );
    assert!(runs > 400_000, "{runs}");
}

#[test]
fn a_finished_stripper_refuses_more_input() {
    let engine = Engine::new().unwrap();
    let mut s = engine.stripper(Container::Fasta).unwrap();
    let mut out = Vec::new();
    s.feed(b";~a: b\n>s\nAC", &mut out).unwrap();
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
        Err(StripError::Engine(
            fair_bioheaders_tools::EngineError::State { .. }
        ))
    ));
    assert!(matches!(
        s.finish(&mut out),
        Err(StripError::Engine(
            fair_bioheaders_tools::EngineError::State { .. }
        ))
    ));
    assert!(matches!(
        engine.stripper(Container::MetadataYaml),
        Err(StripError::Engine(
            fair_bioheaders_tools::EngineError::InvalidArgument { .. }
        ))
    ));
}
