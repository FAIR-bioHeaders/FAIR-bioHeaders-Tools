// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The entry-point differential property (Tools#212 G1 follow-up, Tools#215),
//! shared by `tests/entry_points.rs` and the `verify_paths` fuzz target
//! (which includes this file with `#[path]`).
//!
//! The same bytes give the same result (the whole report, or the same call
//! error) whichever entry point reads them:
//!
//! - Verify and Validate: `verify_bytes` (the reference); the push stream
//!   split at random points, with 1-byte and empty feeds, stopping at
//!   `Progress::Complete` or feeding on; `verify_reader` over the buffer and
//!   over a reader that returns short reads and `Interrupted`; `verify_path`
//!   over a real file. A reader that fails part way gives the same
//!   `EngineError::Io`, or (when the stream completed before the failure)
//!   the reference report.
//! - Whole-input Validate (specs/018): `validate_whole` of the bytes (the
//!   reference) and of the file as an `InputSource::Path`;
//!   `validate_whole_path`; `validate_whole_reader` over the buffer and the
//!   short-read reader; `validate_whole_stream` split as above. Its report
//!   is also Verify's on the same bytes outside the checksum layer, which it
//!   reports `not_run(not-requested)` with no digest; its outcome is
//!   Verify's when Verify's checksum layer passed, and otherwise valid
//!   exactly when it has no errors outside the checksum layer.

#![allow(dead_code)]

use fair_bioheaders_tools::{
    Container, Engine, EngineError, InputSource, Layer, LayerStatus, NotRunReason, Operation,
    Outcome, Progress, Report, Severity, Verifier,
};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Every container selector, as the `verify` fuzz target uses them (`Auto`
/// included: on a short input it sniffs only at the end).
pub const CONTAINERS: [Container; 7] = [
    Container::Auto,
    Container::Fasta,
    Container::FhpFasta,
    Container::Gfa,
    Container::Gff3,
    Container::MetadataYaml,
    Container::MetadataJson,
];

/// The operation under test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Verify,
    Validate,
    /// A Validate of the whole input (`Engine::validate_whole*`).
    WholeValidate,
}

pub const MODES: [Mode; 3] = [Mode::Verify, Mode::Validate, Mode::WholeValidate];

/// splitmix64: the split points and read lengths of one case.
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

/// The largest piece size of each pattern: 1-byte feeds, tiny, inside a
/// line or gzip header, and up to twice the engine's own 64 KiB feed.
const MAX_PIECE: [usize; 4] = [1, 16, 4096, 128 << 10];

/// Above this size the 1-byte and tiny patterns are skipped: millions of
/// feeds or reads per entry point would make a case take seconds.
const SMALL_PIECES_LIMIT: usize = 256 << 10;

/// A piece-size pattern for an input of `len` bytes.
fn pattern(rng: &mut Rng, len: usize) -> usize {
    let first = if len > SMALL_PIECES_LIMIT { 2 } else { 0 };
    MAX_PIECE[first + rng.below(MAX_PIECE.len() - first)]
}

/// The input cut into pieces at random points, empty pieces included.
pub fn pieces<'a>(rng: &mut Rng, data: &'a [u8]) -> Vec<&'a [u8]> {
    let max = pattern(rng, data.len());
    let mut out = Vec::new();
    let mut at = 0;
    while at < data.len() {
        if rng.below(8) == 0 {
            out.push(&data[at..at]);
            continue;
        }
        let end = (at + 1 + rng.below(max)).min(data.len());
        out.push(&data[at..end]);
        at = end;
    }
    if rng.below(2) == 0 {
        out.push(&data[data.len()..]);
    }
    out
}

/// A reader that returns at most a few bytes per call, and sometimes
/// `Interrupted` (which the engine retries). With `fail_at`, it fails with
/// a non-`Interrupted` error once it has returned that many bytes, instead
/// of returning the rest or end of input.
pub struct Dribble<'a> {
    data: &'a [u8],
    max: usize,
    fail_at: Option<usize>,
    read: usize,
    rng: Rng,
}

/// The message of the failing reader's error.
pub const FAILURE: &str = "injected read failure";

impl<'a> Dribble<'a> {
    pub fn new(data: &'a [u8], rng: &mut Rng) -> Dribble<'a> {
        let max = pattern(rng, data.len());
        Dribble {
            data,
            max,
            fail_at: None,
            read: 0,
            rng: Rng(rng.next()),
        }
    }

    /// A reader that fails at byte `at` (at most `data.len()`).
    pub fn failing_at(data: &'a [u8], at: usize, rng: &mut Rng) -> Dribble<'a> {
        let mut reader = Dribble::new(data, rng);
        reader.fail_at = Some(at.min(data.len()));
        reader
    }
}

impl Read for Dribble<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.rng.below(16) == 0 {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let mut available = self.data.len();
        if let Some(at) = self.fail_at {
            if self.read == at {
                return Err(std::io::Error::other(FAILURE));
            }
            available = at - self.read;
        }
        let n = (1 + self.rng.below(self.max)).min(buf.len()).min(available);
        buf[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        self.read += n;
        Ok(n)
    }
}

/// A scratch file holding the input, removed when dropped (also when a
/// check panics and unwinds; a fuzz target aborts instead, leaving at most
/// its one per-process file).
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn write(path: &Path, data: &[u8]) -> Scratch {
        let scratch = Scratch(path.to_owned());
        std::fs::write(path, data).unwrap();
        scratch
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Feed `pieces` to `stream`, stopping at the first error, and at
/// `Progress::Complete` when `stop` is set; then finish.
fn feed(mut stream: Verifier, pieces: &[&[u8]], stop: bool) -> Result<Report, EngineError> {
    for piece in pieces {
        if stream.feed(piece)? == Progress::Complete && stop {
            break;
        }
    }
    stream.finish()
}

/// Everything of a report that is not the checksum layer (as in
/// `tests/validate_whole.rs`); the outcome is checked separately.
pub fn projection(report: &Report) -> String {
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

/// A whole-input Validate report against Verify's on the same bytes.
fn whole_matches_verify(label: &str, whole: &Report, verify: &Report) {
    assert_eq!(
        projection(whole),
        projection(verify),
        "{label}: whole-input Validate vs Verify outside the checksum layer"
    );
    assert_eq!(whole.checksum, None, "{label}");
    let checksum = whole.layer(Layer::Checksum);
    assert_eq!(checksum.status, LayerStatus::NotRun, "{label}");
    assert_eq!(
        checksum.not_run_reason,
        Some(NotRunReason::NotRequested),
        "{label}"
    );
    if verify.layer(Layer::Checksum).status == LayerStatus::Pass {
        assert_eq!(
            whole.outcome, verify.outcome,
            "{label}: outcome, with Verify's checksum passed"
        );
    } else {
        let errors = whole.diagnostics.iter().any(|d| {
            d.severity == Severity::Error
                && d.layer != Layer::Checksum
                && d.code != "NOTRUN.required-layer"
        });
        assert_eq!(
            whole.outcome == Outcome::Valid,
            !errors,
            "{label}: outcome {:?} with errors outside the checksum layer: {errors}",
            whole.outcome
        );
    }
}

/// A reader that failed part way: the I/O error, with no path and no OS
/// error number; or, when the stream completed before the failure (a
/// header-only Validate, or after a failure), the reference report.
fn failed_read(
    label: &str,
    entry: &str,
    result: Result<Report, EngineError>,
    expected: &Result<Report, EngineError>,
) {
    match result {
        Err(EngineError::Io {
            message,
            os_error,
            path,
        }) => {
            assert_eq!(
                (message.as_str(), os_error, path),
                (FAILURE, None, None),
                "{label}: {entry}"
            );
        }
        other => assert_eq!(&other, expected, "{label}: {entry} vs bytes"),
    }
}

/// Check the property for `data` read as `container` under `mode`, with
/// split points and read lengths drawn from `seed`. `file` is a scratch
/// path: `data` is written there for the path entry points and removed
/// afterwards. Panics, naming the entry point, on any difference. Returns
/// the reference result.
pub fn check(
    engine: &Engine,
    mode: Mode,
    container: Container,
    data: &[u8],
    seed: u64,
    file: &Path,
) -> Result<Report, EngineError> {
    let mut rng = Rng(seed);
    let pieces = pieces(&mut rng, data);
    let stop = rng.below(2) == 0;
    let dribble = Dribble::new(data, &mut rng);
    let fail_at = rng.below(data.len() + 1);
    let failing = Dribble::failing_at(data, fail_at, &mut rng);
    let _scratch = Scratch::write(file, data);
    let label = format!(
        "{mode:?} {container:?} seed {seed:#x}, {} pieces (stop at Complete: {stop}), \
         read failure at {fail_at}, {} input bytes",
        pieces.len(),
        data.len()
    );
    let (expected, others, failed) = match mode {
        Mode::Verify | Mode::Validate => {
            let op = if mode == Mode::Verify {
                Operation::Verify
            } else {
                Operation::Validate
            };
            let expected = engine.verify_bytes(op, container, data);
            let others = vec![
                ("stream", feed(engine.stream(op, container), &pieces, stop)),
                ("reader", engine.verify_reader(op, container, data)),
                (
                    "short-read reader",
                    engine.verify_reader(op, container, dribble),
                ),
                ("path", engine.verify_path(op, container, file)),
            ];
            let failed = engine.verify_reader(op, container, failing);
            (expected, others, failed)
        }
        Mode::WholeValidate => {
            let expected = engine.validate_whole(container, InputSource::Bytes(data));
            let others = vec![
                (
                    "stream",
                    feed(engine.validate_whole_stream(container), &pieces, stop),
                ),
                (
                    "source path",
                    engine.validate_whole(container, InputSource::Path(file)),
                ),
                ("path", engine.validate_whole_path(container, file)),
                ("reader", engine.validate_whole_reader(container, data)),
                (
                    "short-read reader",
                    engine.validate_whole_reader(container, dribble),
                ),
            ];
            let failed = engine.validate_whole_reader(container, failing);
            let verify = engine.verify_bytes(Operation::Verify, container, data);
            match (&expected, &verify) {
                (Ok(whole), Ok(verify)) => whole_matches_verify(&label, whole, verify),
                (Err(a), Err(b)) => assert_eq!(a, b, "{label}: whole-input Validate vs Verify"),
                _ => panic!("{label}: whole-input Validate vs Verify: {expected:?} / {verify:?}"),
            }
            (expected, others, failed)
        }
    };
    for (entry, result) in others {
        assert_eq!(result, expected, "{label}: {entry} vs bytes");
    }
    failed_read(&label, "failing reader", failed, &expected);
    expected
}
