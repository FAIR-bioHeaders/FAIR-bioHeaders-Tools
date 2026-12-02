// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Bounded metadata export from the approved article-table microdata
//! (Tools #244, export slice). This module COMPOSES reviewed machinery and
//! adds no new emitter or semantic engine:
//!
//! * the table is read by [`crate::microdata::read_article_record`] —
//!   typed values, order, identifiers, contract selection, resource limits
//!   and diagnostics are exactly that reader's (slice 1, PRs #250/#255);
//! * the record is validated by [`crate::convert`]'s shared no-checksum
//!   validation layer (`Engine::validate_value`), so incomplete required
//!   metadata and schema violations fail closed before any document is
//!   returned;
//! * the document bytes are written by [`crate::serialize::yaml`] /
//!   [`crate::serialize::json`] — the same emitters `convert` uses;
//! * the file-bound path delegates the checksum to
//!   [`crate::Engine::combine_value`], which computes it over the
//!   EXACT supplied sequence bytes.
//!
//! # Metadata-only versus file-bound (FORMAT.md / #244 criterion 6)
//!
//! [`Engine::microdata_export`] returns a metadata DOCUMENT (YAML/JSON). A
//! document never carries an invented checksum: the only `checksum` value it
//! can contain is one the table itself supplied verbatim. It is NOT a
//! file-bound header and must not be described or stored as verification of
//! any file.
//!
//! [`Engine::microdata_embed`] emits a file-bound FH* artifact only when the
//! caller supplies the required sequence bytes; the checksum is then a real
//! SHA-512/256 computed by the combine layer over those bytes, and the
//! result carries the [`crate::combine::Combined`] evidence. Without the
//! bytes there is nothing to verify against, so the call refuses rather than
//! stamping or claiming anything.
//!
//! # What the result preserves
//!
//! [`Exported`] carries the full [`crate::microdata::Record`] (typed values,
//! ordering, selected contract reference and root), the merged advisory
//! diagnostics of contract selection (V5–V7) and validation (R14 etc.), an
//! explicit `losses` list (documented below) and [`ExportProvenance`]
//! binding the output to: the exact input bytes (SHA-256), the caller's
//! selected contract root (SHA-256 of its canonical serialization), the
//! engine/bundle/spec/profile identities and the output format.
//!
//! # Losses
//!
//! Nothing inside the supported dialect is silently altered. The one
//! representational normalization the reference performs is number TEXT:
//! `Value::Number` keeps the source lexeme, while the reference writes
//! `str(int)` / `repr(float)` — e.g. a table cell `1.50` exports as `1.5`
//! with the same exact value. Every such difference is reported as a
//! `Loss` with its dotted path, source lexeme and written text, so a
//! consumer can decide whether a given export is byte-faithful or only
//! value-faithful. Missing, dropped or refused content is always an error,
//! never a logged loss.
//!
//! Nothing is fetched: contracts come from the caller-supplied
//! [`crate::microdata::Contract`] roots, contexts from the bundled
//! identities only.

use crate::Container;
use crate::Engine;
use crate::combine::{CombineError, Combined};
use crate::engine::EngineError;
use crate::microdata::{self, Contract, Error as MicrodataError, Family, Limits, Record};
use crate::report::{Diagnostic, Provenance};
use crate::serialize;
use crate::value::{Number, NumberKind, Value};
use sha2::{Digest, Sha256};

/// Why an export call failed, keeping the two rejection layers distinct so
/// consumers can tell table/dialect problems from metadata-contract
/// problems.
#[derive(Debug)]
pub enum ExportError {
    /// The table itself: malformed markup, ambiguous or absent scope,
    /// unsupported dialect/typing, resource limits, selection failures.
    Table(MicrodataError),
    /// The extracted record: schema validation rejections (incomplete
    /// required metadata, R14 number forms, unknown properties) or the
    /// combine layer's verdicts on the file-bound path.
    Metadata(CombineError),
}

impl std::fmt::Display for ExportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ExportError::Table(error) => write!(f, "microdata table: {error}"),
            ExportError::Metadata(CombineError::Rejected(diagnostic)) => {
                write!(
                    f,
                    "metadata contract: {} {message}",
                    diagnostic.code,
                    message = diagnostic.message
                )
            }
            ExportError::Metadata(CombineError::Engine(error)) => {
                write!(f, "metadata contract: {error}")
            }
        }
    }
}

impl std::error::Error for ExportError {}

impl From<MicrodataError> for ExportError {
    fn from(error: MicrodataError) -> Self {
        ExportError::Table(error)
    }
}

impl From<CombineError> for ExportError {
    fn from(error: CombineError) -> Self {
        ExportError::Metadata(error)
    }
}

impl From<EngineError> for ExportError {
    fn from(error: EngineError) -> Self {
        ExportError::Metadata(CombineError::Engine(error))
    }
}

/// An advisory note carried by an export. Selection warnings (V5–V7) and
/// validation warnings (R14 etc.) share this shape: a stable code plus the
/// human-readable message the producing layer emitted. Severity is always
/// advisory — anything with error severity fails the call instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// Stable code (`V6`, `R14`, ...).
    pub code: String,
    /// The producing layer's message.
    pub message: String,
}

/// The metadata-document target of [`Engine::microdata_export`]. Sequence
/// containers are deliberately NOT accepted here: a metadata document is
/// not a file-bound header; use [`Engine::microdata_embed`] with the
/// sequence bytes for that.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
    /// `fhr.output_json` parity (canonical two-space JSON, exact numbers).
    MetadataJson,
    /// `fhr.output_yaml` parity (portable YAML, exact numbers, insertion
    /// order preserved).
    MetadataYaml,
}

impl ExportFormat {
    /// The stable target name recorded in provenance.
    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::MetadataJson => "metadata-json",
            ExportFormat::MetadataYaml => "metadata-yaml",
        }
    }
}

/// One documented representational normalization performed by the reference
/// serializers on this record (currently: number text, see the module
/// docs). A loss never changes an exact value.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loss {
    /// Dotted path of the value (`vitalStats.N50`, `relatedLinks[2].url`).
    pub path: String,
    /// Stable loss kind.
    pub kind: &'static str,
    /// What the table carried versus what the document writes.
    pub detail: String,
}

/// Number lexemes that serialize to a different (value-identical) Python
/// text, as one [`Loss`] per occurrence.
const NUMBER_TEXT_NORMALISED: &str = "number-text-normalised";

/// Identity of an export: inputs, contract and engine.
#[derive(Clone, Debug)]
pub struct ExportProvenance {
    /// SHA-256 of the exact table bytes the export read.
    pub source_sha256: String,
    /// SHA-256 of the caller-supplied selected contract root, serialized
    /// canonically by the engine's JSON layer.
    pub contract_sha256: String,
    /// The family whose scope was exported.
    pub family: &'static str,
    /// The contract reference the record selected (`main` or `v0.x.y`).
    pub contract: String,
    /// The `$id` of the selected contract root, when present.
    pub contract_id: Option<String>,
    /// The output format label.
    pub format: String,
    /// The engine's own identity (version, ABI, bundle, spec commit,
    /// profile, limits).
    pub engine: Provenance,
}

/// A metadata-only export document. NOT a file-bound header: no checksum
/// is computed here, because no sequence bytes were supplied.
#[derive(Debug)]
pub struct Exported<'a> {
    /// The document bytes (UTF-8 YAML or JSON).
    pub document: Vec<u8>,
    /// The full extracted record: typed values, ordering, contract.
    pub record: Record<'a>,
    /// Merged advisory diagnostics: contract-selection warnings (V5–V7)
    /// followed by validation warnings (R14 etc.).
    pub warnings: Vec<Warning>,
    /// Every representational normalization the output performs.
    pub losses: Vec<Loss>,
    /// Input/contract/engine identities for this document.
    pub provenance: ExportProvenance,
}

/// A file-bound FH* artifact emitted from the table with the required
/// sequence bytes: the checksum is real (computed over exactly those
/// bytes) and the embedded header is the validated record.
#[derive(Debug)]
pub struct Embedded<'a> {
    /// The combine layer's result (output bytes, checksum, header type,
    /// advisory warnings).
    pub combined: Combined,
    /// The full extracted record.
    pub record: Record<'a>,
    /// Merged advisory diagnostics (selection warnings followed by the
    /// combine layer's validation warnings).
    pub warnings: Vec<Warning>,
    /// Every representational normalization the header text performs.
    pub losses: Vec<Loss>,
    /// Input/contract/engine identities, format `embedded-<container>`.
    pub provenance: ExportProvenance,
    /// SHA-256 of the exact sequence bytes the checksum covers.
    pub sequence_sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn contract_digest(root: &serde_json::Value) -> String {
    // serde_json::Value without preserve_order maps keys through BTreeMap,
    // so this serialization is deterministic for a given parsed root.
    sha256_hex(serde_json::to_string(root).unwrap_or_default().as_bytes())
}

fn selection_warnings(record: &Record) -> Vec<Warning> {
    record
        .warnings
        .iter()
        .map(|(code, message)| Warning {
            code: (*code).to_owned(),
            message: message.clone(),
        })
        .collect()
}

fn validation_warnings(diagnostics: Vec<Diagnostic>) -> Vec<Warning> {
    diagnostics
        .into_iter()
        .map(|d| Warning {
            code: d.code.to_owned(),
            message: d.message,
        })
        .collect()
}

#[derive(Clone, Copy)]
enum NumberTextFormat {
    Json,
    Yaml,
}

fn emitted_number_text(number: &Number, format: NumberTextFormat) -> Option<String> {
    match number.kind() {
        NumberKind::Int => number.to_bigint().map(|value| value.to_string()),
        NumberKind::Decimal => {
            if number.overflows_binary64() {
                return None;
            }
            let (value, _) = number.as_f64();
            let negative_zero = number.lexeme().trim_start().starts_with('-') && value == 0.0;
            let mut written =
                serialize::py_float_repr(if negative_zero { -0.0 } else { value }).to_lowercase();
            if matches!(format, NumberTextFormat::Yaml)
                && !written.contains('.')
                && written.contains('e')
            {
                written = written.replacen('e', ".0e", 1);
            }
            Some(written)
        }
    }
}

fn value_change(value: &Value, path: &str, format: NumberTextFormat) -> Option<String> {
    match value {
        Value::Object(items) => items.iter().find_map(|(key, item)| {
            let child = if path.is_empty() {
                key.clone()
            } else {
                format!("{path}.{key}")
            };
            value_change(item, &child, format)
        }),
        Value::Array(items) => items
            .iter()
            .enumerate()
            .find_map(|(index, item)| value_change(item, &format!("{path}[{index}]"), format)),
        Value::Number(number) => {
            let written = emitted_number_text(number, format)?;
            let emitted = Number::parse_json(&written).ok()?;
            (emitted != *number).then(|| {
                format!(
                    "{}: source number {:?} would be emitted as {:?}, changing its exact value",
                    if path.is_empty() { "(root)" } else { path },
                    number.lexeme(),
                    written
                )
            })
        }
        _ => None,
    }
}

/// Walk a value and report every value-preserving number-text normalization
/// for the selected emitter. The emitters refuse non-finite and over-deep
/// values outright; here they are skipped (the export call fails elsewhere).
fn scan_losses(value: &Value, path: &str, format: NumberTextFormat, out: &mut Vec<Loss>) {
    match value {
        Value::Object(items) => {
            for (key, item) in items {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                scan_losses(item, &child, format, out);
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                scan_losses(item, &format!("{path}[{index}]"), format, out);
            }
        }
        Value::Number(number) => {
            if let Some(detail) = normalised_number_text(number, format) {
                out.push(Loss {
                    path: if path.is_empty() {
                        "(root)".to_owned()
                    } else {
                        path.to_owned()
                    },
                    kind: NUMBER_TEXT_NORMALISED,
                    detail,
                });
            }
        }
        _ => {}
    }
}

fn normalised_number_text(number: &Number, format: NumberTextFormat) -> Option<String> {
    let written = emitted_number_text(number, format)?;
    let lexeme = number.lexeme();
    (written != lexeme).then(|| {
        format!("table carried {lexeme:?}, the document writes {written:?} (same exact value)")
    })
}

fn check_number_values(value: &Value, format: NumberTextFormat) -> Result<(), ExportError> {
    if let Some(message) = value_change(value, "", format) {
        return Err(ExportError::Metadata(CombineError::Engine(
            EngineError::InvalidArgument { message },
        )));
    }
    Ok(())
}

fn ensure_selected_schema(engine: &Engine, record: &Record) -> Result<(), ExportError> {
    if engine.selected_schema_matches(&record.value, record.schema) {
        return Ok(());
    }
    Err(ExportError::Metadata(CombineError::Engine(
        EngineError::InvalidArgument {
            message:
                "the caller-selected microdata schema does not match the engine's bundled validator"
                    .to_owned(),
        },
    )))
}

impl Engine {
    /// Export one article-table record as a metadata DOCUMENT (YAML/JSON).
    /// Metadata-only by construction: no checksum is computed or invented
    /// (the table may carry one as an ordinary supplied value), and the
    /// result must not be presented as file verification.
    pub fn microdata_export<'a>(
        &self,
        text: &str,
        family: Family,
        contract: &Contract<'a>,
        format: ExportFormat,
        limits: &Limits,
    ) -> Result<Exported<'a>, ExportError> {
        crate::engine::guard(|| {
            let record = microdata::read_article_record(text, family, contract, limits)?;
            ensure_selected_schema(self, &record)?;
            let number_format = match format {
                ExportFormat::MetadataJson => NumberTextFormat::Json,
                ExportFormat::MetadataYaml => NumberTextFormat::Yaml,
            };
            check_number_values(&record.value, number_format)?;
            // Schema validation FIRST (inside `validate_value`): incomplete
            // required metadata or invalid values fail closed before any
            // document is returned.
            let mut warnings = selection_warnings(&record);
            warnings.extend(validation_warnings(
                self.validate_metadata_document(&record.value, record.schema)?,
            ));
            let document = match format {
                ExportFormat::MetadataJson => serialize::json(&record.value),
                ExportFormat::MetadataYaml => serialize::yaml(&record.value),
            }
            .map_err(|error| crate::combine::serialize_error(self, &record.value, error))?;
            let mut losses = Vec::new();
            scan_losses(&record.value, "", number_format, &mut losses);
            let provenance =
                self.export_provenance(text.as_bytes(), &record, format.label().to_owned());
            Ok(Exported {
                document: document.into_bytes(),
                record,
                warnings,
                losses,
                provenance,
            })
        })
    }

    /// Emit a file-bound FH* artifact from the table: the record must pass
    /// the same validation, and the checksum is computed by the combine
    /// layer over the EXACT `sequence` bytes. No sequence, no artifact —
    /// this call cannot fabricate or carry forward a checksum.
    pub fn microdata_embed<'a>(
        &self,
        text: &str,
        family: Family,
        contract: &Contract<'a>,
        sequence: &[u8],
        container: Container,
        limits: &Limits,
    ) -> Result<Embedded<'a>, ExportError> {
        crate::engine::guard(|| {
            if container.kind().is_none() || matches!(container, Container::Auto) {
                return Err(ExportError::Metadata(CombineError::Engine(
                    EngineError::InvalidArgument {
                        message: format!(
                            "microdata_embed needs an explicit sequence container, got {:?}",
                            container.as_str()
                        ),
                    },
                )));
            }
            let record = microdata::read_article_record(text, family, contract, limits)?;
            ensure_selected_schema(self, &record)?;
            check_number_values(&record.value, NumberTextFormat::Yaml)?;
            let mut warnings = selection_warnings(&record);
            let combined = self.combine_value(&record.value, sequence, container)?;
            warnings.extend(validation_warnings(combined.warnings.clone()));
            let mut losses = Vec::new();
            scan_losses(&record.value, "", NumberTextFormat::Yaml, &mut losses);
            let provenance = self.export_provenance(
                text.as_bytes(),
                &record,
                format!("embedded-{}", container.as_str()),
            );
            Ok(Embedded {
                combined,
                record,
                warnings,
                losses,
                provenance,
                sequence_sha256: sha256_hex(sequence),
            })
        })
    }

    fn export_provenance(
        &self,
        source: &[u8],
        record: &Record,
        format: String,
    ) -> ExportProvenance {
        ExportProvenance {
            source_sha256: sha256_hex(source),
            contract_sha256: contract_digest(record.schema),
            family: record.family.name(),
            contract: record.contract.clone(),
            contract_id: record
                .schema
                .get("$id")
                .and_then(|v| v.as_str())
                .map(str::to_owned),
            format,
            engine: self.provenance().clone(),
        }
    }
}
