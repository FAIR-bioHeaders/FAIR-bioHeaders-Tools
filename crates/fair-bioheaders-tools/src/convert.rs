// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Convert between metadata forms (Tools#214, W2, inventory row 6): JSON,
//! YAML and the FASTA/GFA/GFF3 header forms. HTML microdata and JSON-LD are
//! W4 and are not handled here.
//!
//! A port of the reference `bioheaders convert` (Tools-Python
//! `bioheaders/cli.py` `_convert` and `write_metadata`) for these forms:
//!
//! 1. read the metadata ([`Engine::read_metadata`]);
//! 2. validate it as `fhr_validate` does (selection, schema, checksums
//!    rule, FHT C1), on the values the reference holds (the record is read
//!    back from its own YAML, so decimals are the reference's floats);
//! 3. for a sequence form, require a header family it carries (R17);
//! 4. write `output_json`, `output_yaml`, `output_fasta`, `output_gfa` or
//!    `output_gff3`; a GFF3 output starts with `##gff-version 3` (G1), as
//!    `write_metadata` writes it.
//!
//! The record is written as read: convert does not stamp or check a
//! checksum (combine does). Output is plain UTF-8; compression and `-` are
//! the host's.
//!
//! # Warnings
//!
//! [`Converted::warnings`] holds the selection (V5–V7) and R14 link-scheme
//! warnings; the host prints each as `TYPE: warning: message`, which is the
//! reference CLI's line (checked by the convert parity lane). The reference's
//! `_warn_required_values` empty-required-value lines and the extension
//! notice for JSON-LD/HTML are the host CLI's to print, as for `verify`.
//!
//! # Where it matches the reference, and the limits
//!
//! The output matches the reference byte for byte for every input both
//! read, within the engine's limits. The engine refuses, where the
//! reference has no such limit or a different one:
//!
//! * a scalar over `scalar_bytes` (1 MiB by default; the reference has no
//!   per-scalar limit, only its 1 MiB header limit, which the engine shares);
//! * metadata files over `metadata_bytes` (64 MiB by default);
//! * more than `yaml_nodes` YAML nodes or nesting deeper than `yaml_depth`
//!   (20,000 and 64, the reference's own values);
//! * nesting past [`crate::serialize::MAX_DEPTH`] when writing (unreachable
//!   with the default reader limits).
//!
//! And it reads integers of more than 4,300 digits, which the reference
//! refuses (Python's `int` conversion limit), and writes them exactly. See
//! [`crate::serialize`] for the values only one side reads.

use crate::Container;
use crate::combine::{CombineError, metadata_of, room, serialize_error};
use crate::diagnostics::Code;
use crate::engine::{Engine, EngineError, FEED_CHUNK, Operation, Progress, Verifier, VerifyError};
use crate::framing::Kind;
use crate::report::{Diagnostic, Severity};
use crate::serialize::{self, SerializeError};
use crate::value::Value;

/// A converted document.
#[derive(Clone, Debug)]
pub struct Converted {
    /// The output document.
    pub output: Vec<u8>,
    /// The record's header type.
    pub header_type: String,
    /// Advisory diagnostics from validation (V5–V7, R14).
    pub warnings: Vec<Diagnostic>,
}

/// A chunked convert (spec 017 T013h): [`Engine::convert_bytes`] of an input
/// pushed in pieces of any size, for a sequence file that is not held
/// whole. The input is read by a bounded verify stream
/// ([`Verifier::bounded`]; an `Operation::Verify` read of a sequence
/// container, which reads to its end for the framing, as
/// [`Engine::read_metadata`] reads it; `Operation::Validate` of a metadata
/// container), and [`ConvertStream::finish`] writes the record it gives, as
/// [`Engine::convert_value`] does. The stream holds the header block (or the
/// metadata file), never the sequence.
///
/// The result is [`Engine::convert_bytes`]'s for the concatenated pieces
/// (which reads them in 64 KiB pieces) and [`Engine::read_metadata_path`]
/// with [`Engine::convert_value`]'s for a file of them, however they are
/// split, except where those two already differ: the framer's order of the
/// header-size and in-memory limits on one header line over both depends on
/// the pieces (Tools#319).
///
/// Memory that runs out is [`CombineError::OutOfMemory`], never an abort:
/// the reader's buffers grow fallibly, and in Wasm working room is reserved
/// and released before each feed, before the record is evaluated (by its
/// size, nodes and exponents), and before it is converted
/// ([`Engine::convert_room`]), with the record checks' room armed
/// (`combine::room::SchemaRoom`).
pub struct ConvertStream {
    engine: Engine,
    reader: Verifier,
    to: Container,
}

impl From<VerifyError> for CombineError {
    fn from(error: VerifyError) -> CombineError {
        match error {
            VerifyError::Engine(e) => CombineError::Engine(e),
            VerifyError::OutOfMemory(m) => CombineError::OutOfMemory(m),
        }
    }
}

impl ConvertStream {
    /// Feed one piece: [`Progress::Complete`] once the read has failed (the
    /// conversion will be rejected; later pieces are not read), otherwise
    /// [`Progress::NeedMore`]. A feed only reads, so it never rejects: its
    /// errors are the reader's. A call failure leaves the stream unusable.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Progress, VerifyError> {
        self.reader.try_feed(chunk)
    }

    /// End of input: the converted document, or the rejection.
    pub fn finish(self) -> Result<Converted, CombineError> {
        let ConvertStream { engine, reader, to } = self;
        // As `convert_bytes` reads: a panic reading the record or reserving
        // its room is a call failure (`guard`), not an unwind.
        let record = crate::engine::guard(|| -> Result<Value, CombineError> {
            let record = metadata_of(reader.try_finish()?)?;
            crate::combine::reserve_room(
                if room::RESERVED {
                    engine.convert_room(&record)
                } else {
                    0
                },
                "convert the record",
            )?;
            Ok(record)
        })?;
        let schema = room::SchemaRoom::arm();
        let converted = engine.convert_value(&record, to);
        if let Some(bytes) = schema.fault() {
            return Err(crate::combine::schema_out_of_memory(bytes, "the record"));
        }
        converted
    }
}

fn rejected(diagnostic: Diagnostic) -> CombineError {
    CombineError::Rejected(Box::new(diagnostic))
}

impl Engine {
    /// Validate a record as the reference's `fhr_validate` does and return
    /// the advisory diagnostics.
    pub fn validate_value(&self, record: &Value) -> Result<Vec<Diagnostic>, CombineError> {
        crate::engine::guard(|| {
            let text = serialize::yaml(record).map_err(|e| serialize_error(self, record, e))?;
            let report = self.verify_bytes(
                Operation::Validate,
                Container::MetadataYaml,
                text.as_bytes(),
            )?;
            if let Some(d) = report
                .diagnostics
                .iter()
                .find(|d| d.severity == Severity::Error)
            {
                return Err(rejected(d.clone()));
            }
            Ok(report
                .diagnostics
                .into_iter()
                .filter(|d| d.severity == Severity::Warning)
                .collect())
        })
    }

    /// Write `record` in `to`: `MetadataJson`, `MetadataYaml`, `Fasta`,
    /// `FhpFasta`, `Gfa` or `Gff3`, after validating it.
    pub fn convert_value(&self, record: &Value, to: Container) -> Result<Converted, CombineError> {
        crate::engine::guard(|| {
            if !matches!(record, Value::Object(_)) {
                return Err(rejected(Diagnostic::new(
                    Code::InputNotObject,
                    "FHR metadata must be an object with string keys",
                )));
            }
            if to == Container::Auto {
                return Err(CombineError::Engine(EngineError::InvalidArgument {
                    message: "convert needs an explicit output container".to_owned(),
                }));
            }
            let warnings = self.validate_value(record)?;
            let header_type = self.record_header_type(record);
            let write = |result: Result<String, SerializeError>| {
                result.map_err(|e| serialize_error(self, record, e))
            };
            let text = match to {
                Container::MetadataJson => write(serialize::json(record))?,
                Container::MetadataYaml => write(serialize::yaml(record))?,
                sequence => {
                    let kind = sequence.kind().expect("a sequence container");
                    if let Some(d) =
                        crate::family::check_container(kind, &header_type, self.fht_available())
                    {
                        return Err(rejected(d));
                    }
                    let header = write(serialize::header(record, kind))?;
                    if kind == Kind::Gff3 {
                        format!("##gff-version 3\n{header}")
                    } else {
                        header
                    }
                }
            };
            Ok(Converted {
                output: text.into_bytes(),
                header_type,
                warnings,
            })
        })
    }

    /// `bioheaders convert`: read `input` from `from` (a metadata file or a
    /// sequence file's header, gzip/BGZF allowed) and write it in `to`.
    pub fn convert_bytes(
        &self,
        input: &[u8],
        from: Container,
        to: Container,
    ) -> Result<Converted, CombineError> {
        let record = crate::engine::guard(|| self.read_metadata(from, input))?;
        self.convert_value(&record, to)
    }

    /// A chunked convert of an input of container `from` (a metadata file,
    /// or a sequence file whose header is read) into `to`: see
    /// [`ConvertStream`].
    pub fn convert_stream(&self, from: Container, to: Container) -> ConvertStream {
        let op = if from.kind().is_some() {
            Operation::Verify
        } else {
            Operation::Validate
        };
        ConvertStream {
            engine: self.clone(),
            reader: self.stream(op, from).bounded(),
            to,
        }
    }

    /// [`Engine::convert_bytes`] in bounded memory: the [`ConvertStream`]
    /// fed the input in the 64 KiB pieces [`Engine::convert_bytes`] reads it
    /// in, so the result is its result whenever memory suffices, and memory
    /// that runs out is [`CombineError::OutOfMemory`].
    pub fn try_convert_bytes(
        &self,
        input: &[u8],
        from: Container,
        to: Container,
    ) -> Result<Converted, CombineError> {
        let mut stream = self.convert_stream(from, to);
        for chunk in input.chunks(FEED_CHUNK) {
            if stream.feed(chunk)? == Progress::Complete {
                break;
            }
        }
        stream.finish()
    }
}
