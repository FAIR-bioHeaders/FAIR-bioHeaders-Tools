// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Combine and checksum stamp/restamp (Tools#214, W2 writer slice).
//!
//! A port of the reference `bioheaders combine` (Tools-Python
//! `bioheaders/cli.py` `_combine_from`, `combined_header`, `split_lead`):
//!
//! 1. read the metadata (YAML, JSON, or the header of a FASTA/GFA/GFF3 file,
//!    gzip/BGZF allowed) with the engine's own reader;
//! 2. require a header family the container carries (R17);
//! 3. strip the sequence's existing header block ([`crate::strip`], framing
//!    only, input decompressed);
//! 4. for GFF3, split off the `##gff-version` line, which stays first (G1);
//! 5. stamp: write the header with the placeholder checksum `A…A=`, compute
//!    SHA-512/256 over `lead + header + body` exactly as `verify` does (the
//!    one root checksum line excluded), and write the header again with that
//!    checksum;
//! 6. validate the stamped record (selection, schema, family), as the
//!    reference's `fhr_validate` does, by reading the written header back;
//! 7. output `lead + header + body`.
//!
//! Restamping is the same operation with the file's own header as the
//! metadata ([`Engine::restamp_bytes`]).
//!
//! The header bytes are [`crate::serialize::header`]'s: the reference's
//! PyYAML dump, byte for byte. Output is plain bytes. Like strip, compressed
//! sequence input is decompressed and the reference's BGZF re-encoding of
//! `.gz`/`.bgz` output paths is an application-layer step (`write_to`), not
//! done here. Default output names, `-` for standard streams and the
//! required-value warnings stay in the host CLI, as for `verify`.

use crate::Container;
use crate::diagnostics::Code;
use crate::engine::{Engine, EngineError, Operation};
use crate::framing::{Kind, is_gff3_version_line};
use crate::report::{Diagnostic, Layer, Report, Severity};
use crate::serialize::{self, SerializeError};
use crate::strip::{Cleanup, StripError, resolve_symlinks, same_file, temporary_beside};
use crate::value::Value;
use std::io::Write;
use std::path::Path;

/// The placeholder the reference stamps before hashing (`"A" * 43 + "="`).
const PLACEHOLDER: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";

/// A combined file, in memory.
#[derive(Clone, Debug)]
pub struct Combined {
    /// The output: GFF3 version line (GFF3 only), header block, payload.
    pub output: Vec<u8>,
    /// The checksum stamped into the header.
    pub checksum: String,
    /// The header type of the stamped record (`FHR`, `FHP`, `FHGFF3`, `FHT`).
    pub header_type: String,
    /// Advisory diagnostics from validating the stamped record (V5–V7, R14).
    pub warnings: Vec<Diagnostic>,
}

/// What [`Engine::combine_path`] wrote.
#[derive(Clone, Debug)]
pub struct CombineSummary {
    /// The checksum stamped into the header.
    pub checksum: String,
    /// The header type of the stamped record.
    pub header_type: String,
    /// Bytes written.
    pub output_bytes: u64,
    /// Advisory diagnostics from validating the stamped record.
    pub warnings: Vec<Diagnostic>,
}

/// Why combine produced nothing.
#[derive(Clone, Debug)]
pub enum CombineError {
    /// The inputs were rejected: the metadata did not read, its family does
    /// not fit the container, the sequence's framing failed, or the stamped
    /// record is invalid. The diagnostic carries the registry code.
    Rejected(Box<Diagnostic>),
    /// A call-level failure (I/O, invalid argument, internal).
    Engine(EngineError),
}

impl From<EngineError> for CombineError {
    fn from(error: EngineError) -> CombineError {
        CombineError::Engine(error)
    }
}

impl From<std::io::Error> for CombineError {
    fn from(error: std::io::Error) -> CombineError {
        CombineError::Engine(EngineError::Io {
            message: error.to_string(),
        })
    }
}

impl From<StripError> for CombineError {
    fn from(error: StripError) -> CombineError {
        match error {
            StripError::Framing { diagnostic, .. } => CombineError::Rejected(diagnostic),
            StripError::Engine(e) => CombineError::Engine(e),
        }
    }
}

fn rejected(diagnostic: Diagnostic) -> CombineError {
    CombineError::Rejected(Box::new(diagnostic))
}

fn sequence_kind(container: Container) -> Result<Kind, CombineError> {
    match container {
        Container::Fasta | Container::FhpFasta | Container::Gfa | Container::Gff3 => {
            Ok(container.kind().expect("sequence container"))
        }
        other => Err(CombineError::Engine(EngineError::InvalidArgument {
            message: format!(
                "combine needs an explicit sequence container (fasta, fhp-fasta, gfa or gff3), not {}",
                other.as_str()
            ),
        })),
    }
}

/// The first error of `report` in `layers`, if any.
fn first_error(report: &Report, layers: &[Layer]) -> Option<Diagnostic> {
    report
        .diagnostics
        .iter()
        .find(|d| d.severity == Severity::Error && layers.contains(&d.layer))
        .cloned()
}

/// The GFF3 lead line (terminator included) and where the rest starts, as
/// the reference's `split_lead` finds it: up to the first CR or LF, a CRLF
/// pair kept together; the whole body when there is no line end.
fn split_lead(body: &[u8]) -> Result<usize, CombineError> {
    let end = match body.iter().position(|b| *b == b'\n' || *b == b'\r') {
        Some(i) if body[i] == b'\r' && body.get(i + 1) == Some(&b'\n') => i + 2,
        Some(i) => i + 1,
        None => body.len(),
    };
    if !is_gff3_version_line(&body[..end]) {
        return Err(rejected(Diagnostic::new(
            Code::G1BadVersionLine,
            "GFF3 must begin with ##gff-version 3, optionally with a .x.y version \
             (FAIR-bioHeaders-Specification docs/FHGFF3.md G1)",
        )));
    }
    Ok(end)
}

/// `record` with its root `checksum` set (in place when present, else last).
fn with_checksum(record: &Value, checksum: &str) -> Value {
    let Value::Object(items) = record else {
        unreachable!("records are objects")
    };
    let mut items = items.clone();
    match items.iter_mut().find(|(k, _)| k == "checksum") {
        Some((_, value)) => *value = Value::String(checksum.to_owned()),
        None => items.push(("checksum".to_owned(), Value::String(checksum.to_owned()))),
    }
    Value::Object(items)
}

/// A serializer failure as a rejection: R13 for a non-finite number, the
/// YAML depth limit for nesting past [`serialize::MAX_DEPTH`].
pub(crate) fn serialize_error(
    engine: &Engine,
    record: &Value,
    error: SerializeError,
) -> CombineError {
    let kind = engine.record_header_type(record);
    let code = match error {
        SerializeError::NonFinite { .. } => Code::R13NonFinite,
        SerializeError::TooDeep { .. } => Code::LimitYamlDepth,
    };
    rejected(Diagnostic::new(code, format!("{kind}: {error}")))
}

/// The stamping state shared by the in-memory and path entry points.
struct Stamp<'a> {
    engine: &'a Engine,
    container: Container,
    kind: Kind,
    record: Value,
    header_type: String,
}

impl<'a> Stamp<'a> {
    fn new(
        engine: &'a Engine,
        record: &Value,
        container: Container,
    ) -> Result<Stamp<'a>, CombineError> {
        let kind = sequence_kind(container)?;
        if !matches!(record, Value::Object(_)) {
            return Err(rejected(Diagnostic::new(
                Code::InputNotObject,
                "FHR metadata must be an object with string keys",
            )));
        }
        let header_type = engine.record_header_type(record);
        if let Some(d) = crate::family::check_container(kind, &header_type, engine.fht_available())
        {
            return Err(rejected(d));
        }
        Ok(Stamp {
            engine,
            container,
            kind,
            record: record.clone(),
            header_type,
        })
    }

    fn header(&self, checksum: &str) -> Result<Vec<u8>, CombineError> {
        let record = with_checksum(&self.record, checksum);
        serialize::header(&record, self.kind)
            .map(String::into_bytes)
            .map_err(|e| serialize_error(self.engine, &record, e))
    }

    /// A checksum stream already fed `lead` and the placeholder header.
    fn hasher(&self, lead: &[u8]) -> Result<crate::Verifier, CombineError> {
        let mut verifier = self.engine.stream(Operation::Verify, self.container);
        verifier.feed(lead)?;
        verifier.feed(&self.header(PLACEHOLDER)?)?;
        Ok(verifier)
    }

    /// The computed checksum of a finished checksum stream.
    fn checksum(&self, verifier: crate::Verifier) -> Result<String, CombineError> {
        let report = verifier.finish()?;
        if let Some(computed) = report.checksum.as_ref().and_then(|c| c.computed.clone()) {
            return Ok(computed);
        }
        Err(rejected(
            first_error(&report, &[Layer::Framing, Layer::Checksum]).unwrap_or_else(|| {
                Diagnostic::new(
                    Code::R2ChecksumLines,
                    "Expected exactly one scalar checksum header line",
                )
            }),
        ))
    }

    /// The final header for `checksum`, validated like `fhr_validate`.
    fn finish(
        &self,
        lead: &[u8],
        checksum: &str,
    ) -> Result<(Vec<u8>, Vec<Diagnostic>), CombineError> {
        let header = self.header(checksum)?;
        let mut check = Vec::with_capacity(lead.len() + header.len());
        check.extend_from_slice(lead);
        check.extend_from_slice(&header);
        let report = self
            .engine
            .verify_bytes(Operation::Validate, self.container, &check)?;
        if let Some(d) = report
            .diagnostics
            .iter()
            .find(|d| d.severity == Severity::Error)
        {
            return Err(rejected(d.clone()));
        }
        let warnings = report
            .diagnostics
            .into_iter()
            .filter(|d| d.severity == Severity::Warning)
            .collect();
        Ok((header, warnings))
    }
}

impl Engine {
    /// Read a metadata record the way the reference's `read_metadata` does:
    /// a YAML or JSON file, or the header of a FASTA/GFA/GFF3 file (which is
    /// read to its end, so framing errors anywhere count). Only reading has
    /// to succeed; the record is validated after stamping.
    pub fn read_metadata(&self, container: Container, input: &[u8]) -> Result<Value, CombineError> {
        let op = if container.kind().is_some() {
            Operation::Verify
        } else {
            Operation::Validate
        };
        let report = self.verify_bytes(op, container, input)?;
        if let Some(d) = first_error(&report, &[Layer::Framing, Layer::Yaml]) {
            return Err(rejected(d));
        }
        report.metadata.ok_or_else(|| {
            rejected(Diagnostic::new(
                Code::InputNotObject,
                "FHR metadata must be an object with string keys",
            ))
        })
    }

    /// Combine `record` with `sequence` (any existing header is replaced),
    /// stamping the checksum. `sequence` may be gzip/BGZF; the output is
    /// plain. `container` is the sequence's: `Fasta`, `FhpFasta`, `Gfa` or
    /// `Gff3` (no sniffing: the reference takes it from the command).
    pub fn combine_value(
        &self,
        record: &Value,
        sequence: &[u8],
        container: Container,
    ) -> Result<Combined, CombineError> {
        crate::engine::guard(|| {
            let stamp = Stamp::new(self, record, container)?;
            let (body, _) = self.strip_bytes(container, sequence)?;
            let split = if stamp.kind == Kind::Gff3 {
                split_lead(&body)?
            } else {
                0
            };
            let (lead, rest) = body.split_at(split);
            let mut hasher = stamp.hasher(lead)?;
            hasher.feed(rest)?;
            let checksum = stamp.checksum(hasher)?;
            let (header, warnings) = stamp.finish(lead, &checksum)?;
            let mut output = Vec::with_capacity(body.len() + header.len());
            output.extend_from_slice(lead);
            output.extend_from_slice(&header);
            output.extend_from_slice(rest);
            Ok(Combined {
                output,
                checksum,
                header_type: stamp.header_type,
                warnings,
            })
        })
    }

    /// `bioheaders combine METADATA SEQUENCE` in memory: `metadata` is read
    /// with [`Engine::read_metadata`] from `metadata_container`.
    pub fn combine_bytes(
        &self,
        metadata: &[u8],
        metadata_container: Container,
        sequence: &[u8],
        container: Container,
    ) -> Result<Combined, CombineError> {
        let record = crate::engine::guard(|| self.read_metadata(metadata_container, metadata))?;
        self.combine_value(&record, sequence, container)
    }

    /// Restamp a file: its own header is the metadata (checksum replaced).
    pub fn restamp_bytes(
        &self,
        container: Container,
        input: &[u8],
    ) -> Result<Combined, CombineError> {
        self.combine_bytes(input, container, input, container)
    }

    /// Combine into a file, all-or-nothing, streaming the sequence twice
    /// (hash, then write), as the reference does. The second pass hashes
    /// what it writes again and fails, leaving the output untouched, when
    /// that checksum differs from the first pass's (the input changed
    /// between the passes), so a stamped checksum always matches the bytes
    /// written. The output is written to
    /// a temporary file beside it that replaces it only on success; a
    /// symbolic-link output is followed and kept; an output that is one of
    /// the inputs is refused (as the reference's "Output must differ from
    /// the input files"); an existing non-regular output (a device or FIFO)
    /// is written in place, like the reference.
    pub fn combine_path(
        &self,
        record: &Value,
        sequence: &Path,
        container: Container,
        output: &Path,
        inputs: &[&Path],
    ) -> Result<CombineSummary, CombineError> {
        crate::engine::guard(|| {
            self.combine_path_inner(record, sequence, container, output, inputs)
        })
    }

    fn combine_path_inner(
        &self,
        record: &Value,
        sequence: &Path,
        container: Container,
        output: &Path,
        inputs: &[&Path],
    ) -> Result<CombineSummary, CombineError> {
        let stamp = Stamp::new(self, record, container)?;
        let source = std::fs::metadata(sequence)?;
        if source.is_dir() {
            return Err(invalid(format!(
                "input {} is a directory",
                sequence.display()
            )));
        }
        let mut sources = vec![(sequence, source)];
        for path in inputs {
            if let Ok(meta) = std::fs::metadata(path) {
                sources.push((path, meta));
            }
        }
        let refuse = |target: &Path, meta: &std::fs::Metadata| -> Result<(), CombineError> {
            if sources.iter().any(|(p, m)| same_file(p, m, target, meta)) {
                return Err(invalid(
                    "Output must differ from the input files".to_owned(),
                ));
            }
            Ok(())
        };
        // Pass 1: hash lead + placeholder header + stripped body.
        let mut sink = Pass::new(&stamp, None)?;
        let stripped = self.strip_reader(container, std::fs::File::open(sequence)?, &mut sink);
        if let Some(e) = sink.error.take() {
            return Err(e);
        }
        stripped?;
        let checksum = stamp.checksum(sink.take_hasher()?)?;
        let lead = sink.lead.clone();
        let (header, warnings) = stamp.finish(&lead, &checksum)?;
        #[cfg(test)]
        tests::between_passes();
        // Pass 2: write lead + header + stripped body, hashing it again.
        let write = |writer: &mut dyn Write| -> Result<u64, CombineError> {
            let mut pass = Pass::new(&stamp, Some((writer, &header)))?;
            let stripped = self.strip_reader(container, std::fs::File::open(sequence)?, &mut pass);
            if let Some(e) = pass.error.take() {
                return Err(e);
            }
            stripped?;
            let (written, rehashed) = pass.finish_writing()?;
            if stamp.checksum(rehashed)? != checksum {
                return Err(invalid(format!(
                    "input {} changed while combining (its checksum differs between \
                     the two reads); nothing was written",
                    sequence.display()
                )));
            }
            Ok(written)
        };
        let output_bytes = match std::fs::metadata(output) {
            Ok(meta) if !meta.is_file() => {
                refuse(output, &meta)?;
                let mut file = std::fs::OpenOptions::new().write(true).open(output)?;
                write(&mut file)?
            }
            Ok(_) | Err(_) => {
                let resolved = resolve_symlinks(output)?;
                let existing = std::fs::metadata(&resolved).ok();
                if let Some(meta) = &existing {
                    refuse(&resolved, meta)?;
                }
                let (temporary, file) = temporary_beside(&resolved)?;
                let cleanup = Cleanup(Some(temporary.clone()));
                if let Some(meta) = &existing {
                    file.set_permissions(meta.permissions())?;
                }
                let mut writer = std::io::BufWriter::new(file);
                let written = write(&mut writer)?;
                let file = writer.into_inner().map_err(|e| e.into_error())?;
                file.sync_all()?;
                drop(file);
                std::fs::rename(&temporary, &resolved)?;
                cleanup.disarm();
                written
            }
        };
        Ok(CombineSummary {
            checksum,
            header_type: stamp.header_type,
            output_bytes,
            warnings,
        })
    }
}

fn invalid(message: String) -> CombineError {
    CombineError::Engine(EngineError::InvalidArgument { message })
}

/// A strip sink for one pass: it holds back the GFF3 lead line, then
/// hashes lead, placeholder header and body (both passes) and, in pass 2,
/// also writes lead, final header and body. The pass-2 checksum must equal
/// pass 1's.
struct Pass<'s, 'w> {
    stamp: &'s Stamp<'s>,
    lead: Vec<u8>,
    lead_done: bool,
    hasher: Option<crate::Verifier>,
    writer: Option<(&'w mut dyn Write, &'w [u8])>,
    written: u64,
    error: Option<CombineError>,
}

impl<'s, 'w> Pass<'s, 'w> {
    fn new(
        stamp: &'s Stamp<'s>,
        writer: Option<(&'w mut dyn Write, &'w Vec<u8>)>,
    ) -> Result<Pass<'s, 'w>, CombineError> {
        Ok(Pass {
            stamp,
            lead: Vec::new(),
            lead_done: false,
            hasher: None,
            writer: writer.map(|(w, h)| (w, h.as_slice())),
            written: 0,
            error: None,
        })
    }

    /// Start the body: the lead is complete (or there is none).
    fn start(&mut self) -> Result<(), CombineError> {
        if self.stamp.kind == Kind::Gff3 {
            split_lead(&self.lead)?;
        }
        if let Some((writer, header)) = &mut self.writer {
            writer.write_all(&self.lead)?;
            writer.write_all(header)?;
            self.written += (self.lead.len() + header.len()) as u64;
        }
        self.hasher = Some(self.stamp.hasher(&self.lead)?);
        self.lead_done = true;
        Ok(())
    }

    fn body(&mut self, data: &[u8]) -> Result<(), CombineError> {
        if data.is_empty() {
            return Ok(());
        }
        // A framing failure stops the stream; the checksum reports it.
        self.hasher.as_mut().expect("started").feed(data)?;
        if let Some((writer, _)) = &mut self.writer {
            writer.write_all(data)?;
            self.written += data.len() as u64;
        }
        Ok(())
    }

    fn push(&mut self, mut data: &[u8]) -> Result<(), CombineError> {
        if !self.lead_done && self.stamp.kind != Kind::Gff3 {
            self.start()?;
        }
        if !self.lead_done {
            // The lead ends at the first CR or LF; a CR needs one more byte
            // to know whether an LF follows.
            while !data.is_empty() && !self.lead_done {
                if self.lead.last() == Some(&b'\r') {
                    if data[0] == b'\n' {
                        self.lead.push(b'\n');
                        data = &data[1..];
                    }
                    self.start()?;
                    break;
                }
                let byte = data[0];
                self.lead.push(byte);
                data = &data[1..];
                if byte == b'\n' {
                    self.start()?;
                }
            }
        }
        if self.lead_done {
            self.body(data)?;
        }
        Ok(())
    }

    fn end(&mut self) -> Result<(), CombineError> {
        if !self.lead_done {
            self.start()?;
        }
        Ok(())
    }

    fn take_hasher(&mut self) -> Result<crate::Verifier, CombineError> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        self.end()?;
        Ok(self.hasher.take().expect("started"))
    }

    /// Bytes written and the checksum stream of what was written.
    fn finish_writing(mut self) -> Result<(u64, crate::Verifier), CombineError> {
        if let Some(e) = self.error.take() {
            return Err(e);
        }
        self.end()?;
        if let Some((writer, _)) = &mut self.writer {
            writer.flush()?;
        }
        Ok((self.written, self.hasher.take().expect("started")))
    }
}

impl Write for Pass<'_, '_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        if self.error.is_some() {
            return Err(std::io::Error::other("combine failed"));
        }
        match self.push(data) {
            Ok(()) => Ok(data.len()),
            Err(e) => {
                self.error = Some(e);
                Err(std::io::Error::other("combine failed"))
            }
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        static BETWEEN: RefCell<Option<Box<dyn FnMut()>>> = RefCell::new(None);
    }

    /// Runs the test's hook between the two reads of the sequence.
    pub(super) fn between_passes() {
        BETWEEN.with(|hook| {
            if let Some(f) = hook.borrow_mut().as_mut() {
                f();
            }
        });
    }

    fn record(engine: &Engine) -> Value {
        let example = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples/example.fhr.fasta");
        engine
            .read_metadata(Container::Fasta, &std::fs::read(example).unwrap())
            .unwrap()
    }

    /// The sequence is read twice; when it changes between the reads, the
    /// checksum from the first read would not match the bytes the second
    /// read writes, so combine fails and leaves the output untouched.
    #[test]
    fn input_changed_between_passes_is_refused() {
        let engine = Engine::new().unwrap();
        let record = record(&engine);
        let dir = std::env::temp_dir().join(format!("fh-combine-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let sequence = dir.join("seq.fasta");
        let out = dir.join("out.fasta");
        let run = |change: Option<&'static [u8]>| {
            std::fs::write(&sequence, b">s\nACGT\n").unwrap();
            let target = sequence.clone();
            BETWEEN.with(|hook| {
                *hook.borrow_mut() = change.map(|bytes| {
                    Box::new(move || std::fs::write(&target, bytes).unwrap()) as Box<dyn FnMut()>
                });
            });
            let result = engine.combine_path(&record, &sequence, Container::Fasta, &out, &[]);
            BETWEEN.with(|hook| *hook.borrow_mut() = None);
            result
        };
        // Unchanged (rewritten with the same bytes): accepted.
        let summary = run(Some(b">s\nACGT\n")).unwrap();
        let expected = engine
            .combine_value(&record, b">s\nACGT\n", Container::Fasta)
            .unwrap();
        assert_eq!(summary.checksum, expected.checksum);
        assert_eq!(std::fs::read(&out).unwrap(), expected.output);
        // Changed, same length or not: refused, output and directory as before.
        for changed in [&b">s\nACGA\n"[..], b">s\nACGTT\n", b">s\n"] {
            let changed: &'static [u8] = changed;
            match run(Some(changed)) {
                Err(CombineError::Engine(EngineError::InvalidArgument { message })) => {
                    assert!(message.contains("changed while combining"), "{message}")
                }
                other => panic!("{other:?}"),
            }
            assert_eq!(std::fs::read(&out).unwrap(), expected.output);
            let mut names: Vec<_> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name())
                .collect();
            names.sort();
            assert_eq!(names, ["out.fasta", "seq.fasta"]);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
