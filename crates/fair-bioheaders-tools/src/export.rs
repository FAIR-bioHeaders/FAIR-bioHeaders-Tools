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
//! * the record is validated by the shared metadata-document validation
//!   layer ([`Engine::validate_metadata_document`]), so incomplete required
//!   metadata and schema violations fail closed before any document is
//!   returned;
//! * the document bytes are written by [`crate::serialize::yaml`] /
//!   [`crate::serialize::json`] — the same emitters `convert` uses;
//! * the file-bound path delegates the checksum to
//!   [`crate::Engine::combine_value`], which computes it with combine
//!   semantics over the emitted artifact's content (an existing header block
//!   in the sequence is stripped and gzip/BGZF input is decoded first);
//!   the separate `sequence_sha256` on [`Embedded`] is the digest of the
//!   supplied buffer as given, framing included.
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
//! SHA-512/256 computed by the combine layer over the emitted artifact's
//! content (combine semantics: an existing header block is stripped and
//! gzip/BGZF input decoded first, exactly as `bioheaders combine` stamps a
//! file), and the result carries the [`crate::combine::Combined`] evidence
//! plus the supplied buffer's own SHA-256 as `sequence_sha256`. Without the
//! bytes there is nothing to verify against, so the call refuses rather than
//! stamping or claiming anything.
//!
//! # What the result preserves
//!
//! [`Exported`] carries the full [`crate::microdata::Record`] (typed values,
//! ordering, selected contract reference and root), the merged advisory
//! diagnostics of contract selection (V5–V8) and validation (R14 etc.), an
//! explicit `losses` list (documented below) and [`ExportProvenance`]
//! binding the output to: the exact input bytes (SHA-256), the caller's
//! selected contract root (SHA-256 of its compact, insertion-ordered JSON serialization), the
//! engine/bundle/spec/profile identities and the output format.
//!
//! # Losses
//!
//! No exact numeric value may change: exports that would round or underflow
//! are refused before returning an artifact. Within that boundary, the one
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
use crate::value::{Number, Value};
use sha2::{Digest, Sha256};

/// Why an export failed: table/dialect, metadata contract, or an exact
/// numeric value that the reference serializer would change.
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
            // Not a verdict on the record: memory ran out writing it out.
            ExportError::Metadata(CombineError::OutOfMemory(message)) => {
                write!(f, "{message}")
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

/// An advisory note carried by an export. Selection warnings (V5–V8) and
/// validation warnings (R14 etc.) share this shape: a stable code plus the
/// human-readable message the producing layer emitted. Severity is always
/// advisory — anything with error severity fails the call instead.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Warning {
    /// Stable diagnostic code from the shared engine.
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
    /// SHA-256 of the caller-supplied selected contract root's compact JSON.
    /// Insertion order is preserved; this is not a canonical-JSON digest.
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
    /// Merged advisory diagnostics: contract-selection warnings (V5–V8)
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
    /// SHA-256 of the exact caller-supplied input, including any existing
    /// header or compression framing, before combine strips/decompresses it.
    /// This input identity is distinct from the emitted artifact's checksum.
    pub sequence_sha256: String,
}

fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn contract_digest(root: &serde_json::Value) -> String {
    // The workspace enables preserve_order: compact JSON retains the
    // supplied root's insertion order. This is not canonical JSON and a
    // reordered root may have a different provenance digest.
    sha256_hex(
        serde_json::to_string(root)
            .expect("JSON schema root serializes")
            .as_bytes(),
    )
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

/// Walk a value and report every number whose written Python text differs
/// from the source lexeme. The emitters refuse non-finite and over-deep
/// values outright; here they are skipped (the export call fails elsewhere
/// with a diagnostic, never a silent loss).
fn scan_losses(
    value: &Value,
    path: &str,
    format: serialize::NumberFormat,
    out: &mut Vec<Loss>,
) -> Result<(), ExportError> {
    match value {
        Value::Object(items) => {
            for (key, item) in items {
                let child = if path.is_empty() {
                    key.clone()
                } else {
                    format!("{path}.{key}")
                };
                scan_losses(item, &child, format, out)?;
            }
        }
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                scan_losses(item, &format!("{path}[{index}]"), format, out)?;
            }
        }
        Value::Number(number) => {
            if let Some(detail) = normalised_number_text(number, path, format)? {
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
    Ok(())
}

fn normalised_number_text(
    number: &Number,
    path: &str,
    format: serialize::NumberFormat,
) -> Result<Option<String>, ExportError> {
    // The complete emitter has already checked all numbers and depth. Use
    // its own scalar function, including YAML's exponent spelling.
    let written = serialize::number_text(number, format).expect("numbers checked by emitter");
    let emitted = Number::parse_json(&written).expect("finite emitter number is JSON-compatible");
    if number.canonical() != emitted.canonical() {
        return Err(ExportError::Metadata(CombineError::Engine(
            EngineError::InvalidArgument {
                message: format!(
                    "numeric value at {path} would change from {} to {written}; export refused",
                    number.lexeme(),
                ),
            },
        )));
    }
    let lexeme = number.lexeme();
    Ok((written != lexeme).then(|| {
        format!("table carried {lexeme:?}, the document writes {written:?} (same exact value)")
    }))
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
            let record = microdata::read_article_record_in(
                text,
                family,
                contract,
                limits,
                self.selector().profile(),
            )?;
            // Prepare bounded serializer text, but return no artifact until
            // exact numeric preservation and selected-root validation pass.
            let document = match format {
                ExportFormat::MetadataJson => serialize::json(&record.value),
                ExportFormat::MetadataYaml => serialize::yaml(&record.value),
            }
            .map_err(|error| crate::combine::serialize_error(self, &record.value, error))?;
            let mut losses = Vec::new();
            scan_losses(
                &record.value,
                "",
                match format {
                    ExportFormat::MetadataJson => serialize::NumberFormat::Json,
                    ExportFormat::MetadataYaml => serialize::NumberFormat::Yaml,
                },
                &mut losses,
            )?;
            // The shared validator already returns selection warnings with
            // canonical engine codes; Record retains the reader's own notes.
            let warnings =
                validation_warnings(self.validate_metadata_document(&record.value, record.schema)?);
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
    /// metadata-document validation (an absent checksum is allowed), and the
    /// checksum is computed and validated by the combine layer with combine
    /// semantics — over the emitted artifact's content after an existing
    /// header block is stripped and gzip/BGZF input decoded, not over the
    /// raw supplied bytes (whose own digest is returned separately as
    /// [`Embedded::sequence_sha256`]). No sequence, no artifact —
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
            let record = microdata::read_article_record_in(
                text,
                family,
                contract,
                limits,
                self.selector().profile(),
            )?;
            let mut warnings = Vec::new();
            // Check bounded emission and exact-number preservation first.
            // A missing checksum is allowed in metadata; combine supplies and
            // validates the real derived checksum before returning an artifact.
            serialize::yaml(&record.value)
                .map_err(|e| crate::combine::serialize_error(self, &record.value, e))?;
            let mut losses = Vec::new();
            scan_losses(
                &record.value,
                "",
                serialize::NumberFormat::Yaml,
                &mut losses,
            )?;
            warnings.extend(validation_warnings(
                self.validate_metadata_document(&record.value, record.schema)?,
            ));
            let combined = self.combine_value(&record.value, sequence, container)?;
            for warning in validation_warnings(combined.warnings.clone()) {
                if !warnings.contains(&warning) {
                    warnings.push(warning);
                }
            }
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

/// Build a [`Contract`] for `family` from the compiled-in bundle under the
/// `python` profile (the toolkit 0.13 baseline), so callers (notably the
/// PyO3/Python binding) do not have to assemble schema roots by hand. See
/// [`build_microdata_contract_for`] for another profile.
pub fn build_microdata_contract(family: Family) -> Contract<'static> {
    let profile = crate::selection::Profile::load("python").expect("python profile");
    // The python profile's current release (v0.8.0) ships every family's
    // schema, FHT included (bundle_integrity pins its bytes).
    build_microdata_contract_for(family, &profile).expect("python ships every family")
}

/// Build a [`Contract`] for `family` under `profile`: the `current` root is
/// the profile's current release; `releases` holds every release of the
/// profile that ships a schema for `family` (a prepared release outside the
/// profile stays unsupported, specs/020). Each schema root is parsed once
/// per process and shared by every contract that names it: the leaked roots
/// are bounded by the bundle's schema file count, not by calls.
///
/// A profile whose current release ships no schema for `family` (e.g.
/// `test-narrow` and FHT) is an unsupported-microdata error, the FHT read
/// gate's for FHT (review round 2, M-B), never a panic.
pub fn build_microdata_contract_for(
    family: Family,
    profile: &crate::selection::Profile,
) -> Result<Contract<'static>, MicrodataError> {
    use crate::selection::Bundle;
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};

    static BUNDLE: OnceLock<Bundle> = OnceLock::new();
    static ROOTS: OnceLock<Mutex<HashMap<String, &'static serde_json::Value>>> = OnceLock::new();
    let bundle = BUNDLE.get_or_init(Bundle::load);
    // Only the files the profile can name are parsed (specs/020 review M5).
    let root = |file: &str| -> Option<&'static serde_json::Value> {
        let mut roots = ROOTS
            .get_or_init(|| Mutex::new(HashMap::new()))
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(json) = roots.get(file) {
            return Some(*json);
        }
        let bytes = fair_bioheaders_tools_bundles::schema(file)?;
        let json: &'static serde_json::Value =
            Box::leak(Box::new(serde_json::from_slice(bytes).ok()?));
        roots.insert(file.to_owned(), json);
        Some(json)
    };

    let family_name = family.name();
    let current_file = bundle
        .releases
        .get(&profile.current_release)
        .and_then(|files| files.get(family_name))
        .and_then(|file| root(file))
        .ok_or_else(|| {
            if family == Family::Fht {
                crate::microdata::fht_read_unsupported()
            } else {
                MicrodataError::unsupported(format!(
                    "profile {:?} ships no current {family_name} schema",
                    profile.id
                ))
            }
        })?;
    let current = current_file;

    let mut releases: HashMap<&'static str, &'static serde_json::Value> = HashMap::new();
    for (release, files) in &bundle.releases {
        if !profile.releases.contains(release) {
            continue;
        }
        if let Some(json) = files.get(family_name).and_then(|file| root(file)) {
            releases.insert(release.as_str(), json);
        }
    }

    Ok(Contract { current, releases })
}

impl Engine {
    /// Export one article-table record as a metadata DOCUMENT, building the
    /// contract from the compiled-in bundle for `family`. This is the
    /// Python-facing entry point; the lower-level [`Engine::microdata_export`]
    /// takes an explicit contract.
    pub fn microdata_export_family(
        &self,
        text: &str,
        family: Family,
        format: ExportFormat,
        limits: &Limits,
    ) -> Result<Exported<'static>, ExportError> {
        let contract = build_microdata_contract_for(family, self.selector().profile())?;
        self.microdata_export(text, family, &contract, format, limits)
    }

    /// Emit a file-bound FH* artifact from the table, building the contract
    /// from the compiled-in bundle for `family`. Python-facing entry point.
    pub fn microdata_embed_family(
        &self,
        text: &str,
        family: Family,
        sequence: &[u8],
        container: Container,
        limits: &Limits,
    ) -> Result<Embedded<'static>, ExportError> {
        let contract = build_microdata_contract_for(family, self.selector().profile())?;
        self.microdata_embed(text, family, &contract, sequence, container, limits)
    }
}
