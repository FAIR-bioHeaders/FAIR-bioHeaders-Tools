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
//! checksum (combine does). Output is plain UTF-8; compression, `-` and the
//! required-value and extension warnings are the host's.

use crate::Container;
use crate::combine::CombineError;
use crate::diagnostics::Code;
use crate::engine::{Engine, EngineError, Operation};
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

fn rejected(diagnostic: Diagnostic) -> CombineError {
    CombineError::Rejected(Box::new(diagnostic))
}

fn serialize_error(engine: &Engine, record: &Value, error: SerializeError) -> CombineError {
    let kind = engine.record_header_type(record);
    rejected(Diagnostic::new(
        Code::R13NonFinite,
        format!("{kind}: {error}"),
    ))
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
}
