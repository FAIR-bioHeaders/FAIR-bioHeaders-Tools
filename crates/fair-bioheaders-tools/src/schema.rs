// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! JSON Schema draft 2020-12 validation of metadata against the selected
//! bundled contract, plus the non-schema value checks the Python reference
//! applies after it (R4 and FHT C1). The engine runs the schema and R4
//! together through `Schemas::check_record`, which reports a non-canonical
//! checksum once under a contract that states R4 by `pattern` (specs/020
//! T029); `Schemas::validate` and `check_checksums` stay the plain schema
//! check and the reference's first-only R4.
//!
//! Differences from the Python reference that decision 9 (specification#296)
//! makes deliberate: `pattern` is evaluated by an ECMA-262 engine (`regress`),
//! and `format: uri` is asserted on every install.

use crate::diagnostics::Code;
use crate::report::Diagnostic;
use crate::value::{Number, Value};
use jsonschema::{Keyword, ValidationError, Validator};
use num_bigint::BigInt;
use serde_json::{Map, Value as Json};
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

/// Compiled validators for the bundled schema files an engine can select.
pub struct Schemas {
    compiled: BTreeMap<String, (Arc<Validator>, Json)>,
    /// For a record without a root checksum: each schema with `checksum`
    /// dropped from its root `required`, compiled when first needed
    /// (`None`: it is not required there, or the variant did not compile,
    /// and the schema's own validator decides). Only to tell whether such
    /// a record fails its schema by more than that before room is
    /// reserved for the failure (`combine::room::SchemaRoom`).
    documents: BTreeMap<String, OnceLock<Option<Arc<Validator>>>>,
    /// The compiled contracts that state R14 by `pattern`
    /// ([`crate::family::states_r14_by_pattern`]), decided once per schema
    /// rather than per record.
    r14_by_pattern: std::collections::BTreeSet<String>,
    /// The compiled contracts that state R4 by `pattern`
    /// ([`states_r4_by_pattern`]), decided once per schema.
    r4_by_pattern: std::collections::BTreeSet<String>,
}

impl std::fmt::Debug for Schemas {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Schemas")
            .field("files", &self.compiled.keys().collect::<Vec<_>>())
            .finish()
    }
}

struct EcmaPattern {
    regex: regress::Regex,
    source: String,
}

impl<'i> Keyword<'i> for EcmaPattern {
    fn validate(&self, instance: &'i Json) -> Result<(), ValidationError<'i>> {
        if self.is_valid(instance) {
            Ok(())
        } else {
            let text = instance.as_str().unwrap_or_default();
            Err(ValidationError::custom(format!(
                "{} does not match {}",
                crate::yaml::py_repr(text),
                crate::yaml::py_repr(&self.source)
            )))
        }
    }

    fn is_valid(&self, instance: &'i Json) -> bool {
        match instance.as_str() {
            Some(text) => self.regex.find(text).is_some(),
            None => true,
        }
    }
}

/// RFC 3339 `full-date` with years 0000–9999 (Python `is_full_date`).
pub fn is_full_date(value: &str) -> bool {
    let b = value.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| -> Option<u32> {
        let s = &value[r];
        if s.bytes().all(|c| c.is_ascii_digit()) {
            s.parse().ok()
        } else {
            None
        }
    };
    let (Some(year), Some(month), Some(day)) = (digits(0..4), digits(5..7), digits(8..10)) else {
        return false;
    };
    if !(1..=12).contains(&month) {
        return false;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let days = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month as usize - 1]
        + u32::from(month == 2 && leap);
    (1..=days).contains(&day)
}

/// The validator configuration: draft 2020-12, asserted formats, the
/// RFC 3339 `full-date` rule with years 0000-9999, and ECMA-262 `pattern`.
pub fn validator_options() -> jsonschema::ValidationOptions<'static> {
    jsonschema::options()
        .with_draft(jsonschema::Draft::Draft202012)
        .should_validate_formats(true)
        .with_format("date", is_full_date)
        .with_keyword(
            "pattern",
            |_parent: &Map<String, Json>, value: &Json, _location| {
                let source = value.as_str().unwrap_or_default().to_owned();
                let regex = regress::Regex::with_flags(&source, "u")
                    .or_else(|_| regress::Regex::new(&source))
                    .map_err(|e| {
                        ValidationError::custom(format!("invalid ECMA-262 pattern {source:?}: {e}"))
                    })?;
                Ok(Box::new(EcmaPattern { regex, source }))
            },
        )
}

impl Schemas {
    /// Compile every bundled schema.
    pub fn compile() -> Result<Schemas, String> {
        Self::compile_where(|_| true)
    }

    /// Compile the bundled schemas named in `files` (an engine's profile:
    /// `selection::profile_files`), so a contract no release of the profile
    /// carries costs that engine nothing (specs/020 P1 review M5). Every
    /// name must be bundled.
    pub fn compile_files(files: &std::collections::BTreeSet<String>) -> Result<Schemas, String> {
        for name in files {
            if fair_bioheaders_tools_bundles::schema(name).is_none() {
                return Err(format!("{name}: not bundled"));
            }
        }
        Self::compile_where(|name| files.contains(name))
    }

    fn compile_where(keep: impl Fn(&str) -> bool) -> Result<Schemas, String> {
        let mut compiled = BTreeMap::new();
        for (name, bytes) in fair_bioheaders_tools_bundles::SCHEMAS {
            if !keep(name) {
                continue;
            }
            let json: Json = serde_json::from_slice(bytes).map_err(|e| format!("{name}: {e}"))?;
            let validator = validator_options()
                .build(&json)
                .map_err(|e| format!("{name}: {e}"))?;
            compiled.insert((*name).to_owned(), (Arc::new(validator), json));
        }
        let documents = compiled
            .keys()
            .map(|k| (k.clone(), OnceLock::new()))
            .collect();
        let r14_by_pattern = compiled
            .iter()
            .filter(|(_, (_, json))| crate::family::states_r14_by_pattern(json))
            .map(|(name, _)| name.clone())
            .collect();
        let r4_by_pattern = compiled
            .iter()
            .filter(|(_, (_, json))| states_r4_by_pattern(json))
            .map(|(name, _)| name.clone())
            .collect();
        Ok(Schemas {
            compiled,
            documents,
            r14_by_pattern,
            r4_by_pattern,
        })
    }

    /// The validator of `file` with `checksum` dropped from its root
    /// `required` (see `documents`), compiled once.
    fn document_validator(&self, file: &str, schema: &Json) -> Option<&Validator> {
        self.documents
            .get(file)?
            .get_or_init(|| {
                let required = schema.get("required")?.as_array()?;
                if !required.iter().any(|k| k.as_str() == Some("checksum")) {
                    return None;
                }
                let mut variant = schema.clone();
                let kept: Vec<Json> = required
                    .iter()
                    .filter(|k| k.as_str() != Some("checksum"))
                    .cloned()
                    .collect();
                variant["required"] = Json::Array(kept);
                validator_options().build(&variant).ok().map(Arc::new)
            })
            .as_deref()
    }

    /// Whether the compiled contract `file` states R14 by `pattern`
    /// (cached at compile time; specs/020 T027).
    pub fn states_r14_by_pattern(&self, file: &str) -> bool {
        self.r14_by_pattern.contains(file)
    }

    /// Whether the compiled contract `file` states R4 by `pattern`
    /// (cached at compile time; specs/020 T029).
    pub fn states_r4_by_pattern(&self, file: &str) -> bool {
        self.r4_by_pattern.contains(file)
    }

    /// The schema check and R4 of `record` under `file`, as the engine
    /// reports them: the schema's diagnostics, then R4. `document` is a
    /// metadata-only document (`validate_document`).
    ///
    /// Under a contract that states R4 by `pattern` ([`states_r4_by_pattern`])
    /// every non-canonical checksum the contract declares is one
    /// `R4.non-canonical-checksum`, and the schema's `pattern`, `minLength`
    /// and `maxLength` errors on that value are left out (specs/020 T029,
    /// research R-04). Under every other contract the schema's diagnostics
    /// are [`Schemas::validate`]'s, followed by the first non-canonical
    /// checksum only ([`check_checksums`]), as before. One walk of the
    /// record serves both steps, so the drop and the R4 that replaces it
    /// cannot come apart.
    pub(crate) fn check_record(
        &self,
        file: &str,
        header_type: &str,
        record: &Value,
        document: bool,
    ) -> Vec<Diagnostic> {
        let plain = |schemas: &Schemas| {
            if document {
                schemas.validate_document(file, header_type, record)
            } else {
                schemas.validate(file, header_type, record)
            }
        };
        let Some((_, schema)) = self.compiled.get(file) else {
            return plain(self);
        };
        // Skipped for room (`combine::room::SchemaRoom`): the caller
        // reports that instead of this report, R4 included.
        if crate::combine::room::schema_skipped() {
            return Vec::new();
        }
        let by_pattern = self.states_r4_by_pattern(file);
        let r4 = non_canonical_checksums(record, schema, by_pattern);
        let mut out = if by_pattern {
            let dropped: std::collections::BTreeSet<String> = r4
                .iter()
                .filter_map(|d| d.location.json_pointer.clone())
                .collect();
            self.validate_record(file, header_type, record, document, Some(&dropped))
        } else {
            // Every earlier contract: exactly `validate`, then the first R4.
            plain(self)
        };
        out.extend(r4);
        out
    }

    /// The parsed schema document `file`.
    pub fn document(&self, file: &str) -> Option<&Json> {
        self.compiled.get(file).map(|(_, json)| json)
    }

    /// Validate `record` against `file`; diagnostics in the order the
    /// validator reports them, the Python `best_match` choice first. Every
    /// schema error, under every contract: a non-canonical checksum under
    /// FHR 3.0, FHP 2.0 or FHGFF3 2.0 keeps its `pattern` error here, and
    /// R4 is not run (the engine's report uses `check_record`).
    pub fn validate(&self, file: &str, header_type: &str, record: &Value) -> Vec<Diagnostic> {
        self.validate_record(file, header_type, record, false, None)
    }

    /// Metadata-only documents may omit the root checksum, without relaxing
    /// supplied checksum values, nested requirements or any other constraint.
    /// Every schema error, as [`Schemas::validate`].
    pub(crate) fn validate_document(
        &self,
        file: &str,
        header_type: &str,
        record: &Value,
    ) -> Vec<Diagnostic> {
        self.validate_record(file, header_type, record, true, None)
    }

    /// `dropped`: the pointers of the checksums R4 reports in place of the
    /// schema's `pattern`, `minLength` and `maxLength` errors
    /// (`check_record`).
    fn validate_record(
        &self,
        file: &str,
        header_type: &str,
        record: &Value,
        allow_absent_checksum: bool,
        dropped: Option<&std::collections::BTreeSet<String>>,
    ) -> Vec<Diagnostic> {
        let Some((validator, schema)) = self.compiled.get(file) else {
            return vec![Diagnostic::new(
                Code::SchemaEvaluation,
                format!("no bundled schema {file}"),
            )];
        };
        // Where memory only grows (Wasm), a call may have armed room for
        // this check (`combine::room::SchemaRoom`): skipped when it does
        // not fit, and the caller reports that instead of this report.
        if crate::combine::room::schema_skipped() {
            return Vec::new();
        }
        let instance = record.to_json();
        // A record that fails without its checksum is probed again by a
        // validator that does not require one (built only then): the
        // checksum's absence alone is one error (and in a metadata-only
        // document none, filtered out below), not a failure to reserve the
        // failing room for. Combine reads metadata without a checksum as a
        // rule; it charged every such file 4 KiB a node (a valid 330 KB
        // file of 13,500 nodes needed 57 MiB).
        if !crate::combine::room::schema_fits(|| {
            let fails = !validator.is_valid(&instance)
                && (record.get("checksum").is_some()
                    || self
                        .document_validator(file, schema)
                        .is_none_or(|probe| !probe.is_valid(&instance)));
            fails.then(|| {
                let (nodes, text) = checked_size(schema, record);
                crate::combine::schema_room(nodes, text)
                    .saturating_add(crate::combine::escaped_room(record))
            })
        }) {
            return Vec::new();
        }
        let mut errors: Vec<(usize, Diagnostic)> = Vec::new();
        for error in validator.iter_errors(&instance) {
            if dropped.is_some_and(|d| d.contains(error.instance_path().as_str()))
                && matches!(
                    error.schema_path().as_str().rsplit('/').next(),
                    Some("pattern" | "minLength" | "maxLength")
                )
            {
                continue;
            }
            if allow_absent_checksum
                && record.get("checksum").is_none()
                && error.instance_path().as_str().is_empty()
                && matches!(error.kind(), jsonschema::error::ValidationErrorKind::Required { property }
                    if property.as_str() == Some("checksum"))
            {
                continue;
            }
            let depth = error.instance_path().iter().count();
            let weak = matches!(
                error.kind(),
                jsonschema::error::ValidationErrorKind::AnyOf { .. }
                    | jsonschema::error::ValidationErrorKind::OneOfNotValid { .. }
                    | jsonschema::error::ValidationErrorKind::OneOfMultipleValid { .. }
            );
            // Python `best_match`: a failed `anyOf`/`oneOf` is reported as
            // its most relevant branch error (specs/020 P3 review L3).
            let shown = best_match_descent(&error, schema);
            let diagnostic = describe(shown, header_type, schema, record);
            // A descended branch error is a plain keyword error of a
            // described field (the bundled `anyOf`/`oneOf` branches carry no
            // extension-key `not` or `additionalProperties` with
            // `patternProperties`), so it keeps the contract's schema code,
            // not an R15 one (review NIT-1).
            debug_assert!(
                std::ptr::eq(shown, &error) || !diagnostic.code.starts_with("R15"),
                "descended error took {}",
                diagnostic.code
            );
            errors.push((depth * 2 + usize::from(weak), diagnostic));
        }
        // best_match: the shallowest error, preferring non-anyOf/oneOf; stable.
        if let Some(best) = errors
            .iter()
            .enumerate()
            .min_by_key(|(i, (rank, _))| (*rank, *i))
            .map(|(i, _)| i)
        {
            let first = errors.remove(best);
            errors.insert(0, first);
        }
        errors.into_iter().map(|(_, d)| d).collect()
    }
}

/// The nodes and text of `record` that `schema` checks, for the room a
/// failing check needs (`combine::room::SchemaRoom`). Most bundled schemas
/// are a closed object (`additionalProperties: false`) whose extension
/// fields take any value and whose other root keywords look only at keys
/// or at described fields: below an unknown or extension field the
/// validator then reports nothing and quotes nothing (an unknown field is
/// one error, naming its key), so only the fields the schema describes are
/// counted whole, and every other field is its key. A schema with any
/// other root keyword (an `anyOf` or `not` at the root quotes, and may
/// copy, the whole record) counts the whole record.
pub(crate) fn checked_size(schema: &Json, record: &Value) -> (usize, usize) {
    let whole = || crate::combine::record_size(record);
    let (Value::Object(entries), Some(properties)) =
        (record, schema.get("properties").and_then(Json::as_object))
    else {
        return whole();
    };
    if !keys_only(schema, properties) {
        return whole();
    }
    let mut nodes = 1usize;
    let mut text = 0usize;
    for (key, value) in entries {
        nodes = nodes.saturating_add(1);
        text = text.saturating_add(key.len());
        if properties.contains_key(key) {
            let (n, t) = crate::combine::record_size(value);
            nodes = nodes.saturating_add(n);
            text = text.saturating_add(t);
        }
    }
    (nodes, text)
}

/// Whether `schema`'s root reports nothing below a field it does not
/// describe ([`checked_size`]): closed, extension fields free (a pattern
/// whose schema is only a description), and every other root keyword one
/// that looks at keys or at described fields (`required`, `propertyNames`,
/// and `allOf` entries of those or of `properties` and `if`/`then`/`else`
/// made of them).
fn keys_only(schema: &Json, properties: &Map<String, Json>) -> bool {
    fn part(value: &Json, properties: &Map<String, Json>) -> bool {
        let Some(object) = value.as_object() else {
            return false;
        };
        object.iter().all(|(keyword, v)| match keyword.as_str() {
            "description" | "required" | "propertyNames" => true,
            "properties" => v
                .as_object()
                .is_some_and(|p| p.keys().all(|k| properties.contains_key(k))),
            "if" | "then" | "else" => part(v, properties),
            _ => false,
        })
    }
    let Some(root) = schema.as_object() else {
        return false;
    };
    root.iter().all(|(keyword, v)| match keyword.as_str() {
        "$schema" | "$id" | "$defs" | "definitions" | "title" | "description" | "type"
        | "required" | "propertyNames" | "properties" => true,
        "additionalProperties" => matches!(v, Json::Bool(false)),
        "patternProperties" => v.as_object().is_some_and(|patterns| {
            patterns.values().all(|p| {
                p.as_object()
                    .is_some_and(|o| o.keys().all(|k| k == "description"))
            })
        }),
        "allOf" => v
            .as_array()
            .is_some_and(|entries| entries.iter().all(|e| part(e, properties))),
        _ => false,
    })
}

fn default_code(header_type: &str) -> Code {
    match header_type {
        "FHP" => Code::P1Schema,
        "FHGFF3" => Code::G2Schema,
        "FHT" => Code::SchemaFht,
        _ => Code::SchemaFhr,
    }
}

fn is_extension_key(key: &str) -> bool {
    let mut chars = key.strip_prefix("x-").map(str::chars);
    let Some(chars) = chars.as_mut() else {
        return false;
    };
    match chars.next() {
        Some(c) if c.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

fn quoted(keys: &[String]) -> String {
    keys.iter()
        .map(|k| crate::yaml::py_repr(k))
        .collect::<Vec<_>>()
        .join(", ")
}

const EXTENSION_RULE: &str = "FAIR-bioHeaders-Specification docs/FORMAT.md R15";

fn unknown_field_message(keys: &[String]) -> String {
    format!(
        "unknown field {}: not a field of this schema, and not an extension field (x- followed by a letter or digit, \
         then letters, digits, _, . or -) ({EXTENSION_RULE})",
        quoted(keys)
    )
}

/// Python `jsonschema.exceptions.best_match`'s descent: a failed `anyOf`
/// or `oneOf` is replaced by the most relevant error of its branches
/// (`relevance`: deepest path, then earliest path, then a weak keyword,
/// then one whose schema's `type` matches the instance), repeatedly, and
/// kept when the two most relevant branch errors tie. A blank `name` in
/// FHR 3.0's `assemblySoftware` list is then reported at
/// `/assemblySoftware/0/name`, as `best_match` does (specs/020 P3 review
/// L3). The FHGFF3 genome-link `anyOf` keeps its own message.
fn best_match_descent<'e, 'i>(
    error: &'e ValidationError<'i>,
    root: &Json,
) -> &'e ValidationError<'i> {
    use jsonschema::error::ValidationErrorKind as K;
    // Only a failed `anyOf`/`oneOf` descends; test the kind before
    // serialising its keyword schema (review NIT-2).
    if !matches!(error.kind(), K::AnyOf { .. } | K::OneOfNotValid { .. })
        || mentions(root, error.schema_path().as_str(), "genomeReference")
    {
        return error;
    }
    let mut best = error;
    loop {
        let context = match best.kind() {
            K::AnyOf { context } | K::OneOfNotValid { context } => context,
            _ => return best,
        };
        let mut ranked: Vec<(Relevance, &ValidationError<'static>)> = context
            .iter()
            .flatten()
            .map(|e| (relevance(e, root), e))
            .collect();
        if ranked.is_empty() {
            return best;
        }
        ranked.sort_by(|a, b| a.0.cmp(&b.0));
        if ranked.len() >= 2 && ranked[0].0 == ranked[1].0 {
            return best;
        }
        best = ranked[0].1;
    }
}

/// Python `relevance` as `nsmallest` orders it (smaller is better).
///
/// Paths compare as `PySeg`s; siblings never mix a key and an index at
/// one position (one parent value is an object or an array), so the
/// variant order cannot matter, as Python's `deque` comparison would
/// raise there.
type Relevance = (std::cmp::Reverse<usize>, Vec<PySeg>, bool, bool);

fn relevance(error: &ValidationError<'_>, root: &Json) -> Relevance {
    use jsonschema::error::ValidationErrorKind as K;
    let path = pointer_to_segments(error.instance_path());
    let weak = matches!(
        error.kind(),
        K::AnyOf { .. } | K::OneOfNotValid { .. } | K::OneOfMultipleValid { .. }
    );
    (
        // `-len(error.path)`: deeper first.
        std::cmp::Reverse(path.len()),
        path,
        // `validator not in weak`: False (weak) sorts first, as in Python.
        !weak,
        // `not error._matches_type()`.
        !matches_type(error, root),
    )
}

/// `ValidationError._matches_type`: the failing keyword's schema has a
/// `type` the instance is.
fn matches_type(error: &ValidationError<'_>, root: &Json) -> bool {
    let schema_path = error.schema_path().as_str();
    let Some(cut) = schema_path.rfind('/') else {
        return false;
    };
    let Some(expected) = root
        .pointer(&schema_path[..cut])
        .and_then(|s| s.get("type"))
    else {
        return false;
    };
    let instance = error.instance();
    let is = |t: &str| match t {
        "string" => instance.is_string(),
        "object" => instance.is_object(),
        "array" => instance.is_array(),
        "boolean" => instance.is_boolean(),
        "null" => instance.is_null(),
        "number" => instance.is_number(),
        "integer" => instance.as_number().is_some_and(|n| {
            n.is_i64() || n.is_u64() || n.as_f64().is_some_and(|f| f.fract() == 0.0)
        }),
        _ => false,
    };
    match expected {
        Json::String(t) => is(t),
        Json::Array(ts) => ts.iter().filter_map(Json::as_str).any(is),
        _ => false,
    }
}

pub(crate) fn describe(
    error: &ValidationError<'_>,
    header_type: &str,
    root: &Json,
    record: &Value,
) -> Diagnostic {
    use jsonschema::error::ValidationErrorKind as K;
    let pointer = error.instance_path().as_str().to_owned();
    let at_root = pointer.is_empty();
    let schema_at = resolve_pointer(root, error.schema_path().as_str());
    let (code, message) = match error.kind() {
        // Unreachable until `K::PropertyNames` is unwrapped here: jsonschema
        // reports a `propertyNames` failure as `K::PropertyNames { error }`,
        // never as the inner `K::Not`, so an extension key currently falls
        // through to the default arm (specs/020 tasks.md follow-up). The
        // toolkit-parity path, `python_error`, does unwrap it.
        // The R15 minor gate (`R15.extension-not-in-version`) applies only
        // under a contract that accepts more than one minor
        // ([`spans_minors`]; specs/020 T029, research R-04). Dead in this
        // path until T028b unwraps `K::PropertyNames` here; the live gate is
        // `python_error`'s (header report, convert, combine).
        K::Not { schema } if schema == &serde_json::json!({"pattern": "^x-"}) && spans_minors(root) => {
            let key = error.instance().as_str().unwrap_or_default().to_owned();
            if !is_extension_key(&key) {
                (Code::R15UnknownField, unknown_field_message(&[key]))
            } else {
                (
                    Code::R15NotAllowed,
                    format!(
                        "{}: extension fields (x- keys) are not allowed in a record that states the older schemaVersion; \
                         state the version that adds them (FHR '2.1', FHP and FHGFF3 '1.1') ({EXTENSION_RULE})",
                        crate::yaml::py_repr(&key)
                    ),
                )
            }
        }
        // R15's key guard. Unreachable until `K::PropertyNames` is unwrapped
        // here (see the `^x-` arm above). The same `not` beside a value's
        // `pattern` (the v1.0.0 trailing-line-feed guard) is reachable and
        // is an ordinary schema error (the default arm).
        K::Not { schema }
            if schema == &serde_json::json!({"pattern": "\n"})
                && error.schema_path().as_str().contains("/propertyNames/") =>
        {
            let key = error.instance().as_str().unwrap_or_default();
            (Code::R15UnknownField, format!("the key {} contains a line feed ({EXTENSION_RULE})", crate::yaml::py_repr(key)))
        }
        K::AdditionalProperties { unexpected } => {
            let parent = schema_at.and_then(|_| parent_schema(root, error.schema_path().as_str()));
            let has_patterns = parent.is_some_and(|p| p.get("patternProperties").is_some());
            let has_schema_version = parent.is_some_and(|p| p.get("properties").and_then(|v| v.get("schemaVersion")).is_some());
            if has_patterns {
                (Code::R15UnknownField, unknown_field_message(unexpected))
            } else if at_root && has_schema_version && !unexpected.is_empty() && unexpected.iter().all(|k| is_extension_key(k)) {
                (
                    Code::R15NotAllowed,
                    format!(
                        "{}: this schema has no extension fields (x- keys); cite a v0.5.0 or later schema and state its \
                         schemaVersion (FHR '2.1', FHP and FHGFF3 '1.1') ({EXTENSION_RULE})",
                        quoted(unexpected)
                    ),
                )
            } else {
                (default_code(header_type), python_message(error, root, record))
            }
        }
        K::AnyOf { .. } if error.schema_path().as_str().contains("anyOf") && mentions(root, error.schema_path().as_str(), "genomeReference") => (
            default_code(header_type),
            "no genome link: give a derivedFrom item with headerType FHR and relationship annotates, or a genomeReference \
             with accession and seqcol_id (FAIR-bioHeaders-Specification docs/FHGFF3.md G2)"
                .to_owned(),
        ),
        K::Not { schema } if schema.to_string().contains("Annotates") || mentions(root, error.schema_path().as_str(), "Annotates") => {
            (default_code(header_type), "more than one derivedFrom item has the relationship annotates".to_owned())
        }
        _ => (default_code(header_type), python_message(error, root, record)),
    };
    Diagnostic::new(code, message).at_pointer(pointer)
}

/// Whether the contract `root` accepts more than one minor: its root
/// `schemaVersion` lists several values (FHR 2.1 `'2.0'`/`'2.1'`, FHP and
/// FHGFF3 1.1 and 1.2). Only there can a record state an older minor that
/// lacks extension fields, so only there is the R15 minor gate
/// (`R15.extension-not-in-version`) reported. The v1.0.0 contracts (FHR
/// 3.0, FHP 2.0, FHGFF3 2.0) list one minor and allow extension fields in
/// every record (specs/020 FR-010). Read from the selected contract's
/// bytes, not the record's stated `schemaVersion`.
pub(crate) fn spans_minors(root: &Json) -> bool {
    root.pointer("/properties/schemaVersion/enum")
        .and_then(Json::as_array)
        .is_some_and(|versions| versions.len() > 1)
}

/// A message in the shape of Python `jsonschema` (informative only).
///
/// The failing instance is shown as [`py_value_repr`] of the record's value
/// (Python's `float` repr, e.g. `1e-05`), the repr the toolkit-parity path
/// (`python_error`) uses; other values (`enum` options, keys) as
/// [`python_literal`].
fn python_message(error: &ValidationError<'_>, root: &Json, record: &Value) -> String {
    use jsonschema::error::ValidationErrorKind as K;
    let shown = |v: &Json| python_literal(v);
    // Rendered only by the arms that print the instance (review MEDIUM-1):
    // a root-level `required` or `additionalProperties` error must not repr
    // the whole record, x- extensions included, which neither the
    // extension-size accounting nor the Wasm schema room covers.
    let instance = || -> String {
        #[cfg(test)]
        tests::INSTANCE_REPRS.with(|n| n.set(n.get() + 1));
        // A `propertyNames` error is about a key: its instance is the key,
        // while its instance path is the object's (review NIT-3), so the
        // record value there would be the whole object.
        if error.schema_path().as_str().contains("/propertyNames/") {
            return python_literal(error.instance());
        }
        let path = pointer_to_segments(error.instance_path());
        value_at(record, &path)
            .map(py_value_repr)
            .unwrap_or_else(|| python_literal(error.instance()))
    };
    match error.kind() {
        K::Required { property } => format!("{} is a required property", shown(property)),
        K::Type { kind } => format!("{} is not of type {}", instance(), type_names(kind)),
        K::Enum { options } => format!("{} is not one of {}", instance(), shown(options)),
        K::Constant { expected_value } => format!("{} was expected", shown(expected_value)),
        K::Format { format } => format!("{} is not a {}", instance(), crate::yaml::py_repr(format)),
        K::Pattern { pattern } => format!(
            "{} does not match {}",
            instance(),
            crate::yaml::py_repr(pattern)
        ),
        K::Custom { message, .. } => message.clone(),
        K::AdditionalProperties { unexpected } => {
            let verb = if unexpected.len() == 1 { "was" } else { "were" };
            format!(
                "Additional properties are not allowed ({} {verb} unexpected)",
                quoted(unexpected)
            )
        }
        K::MinLength { .. } => format!("{} should be non-empty", instance()),
        K::MinItems { .. } => format!("{} should be non-empty", instance()),
        // Python `jsonschema`'s wording, as the toolkit-parity path
        // (`python_error`) already writes it (specs/020 P3). Reached when
        // `best_match_descent` finds no single most relevant branch.
        K::AnyOf { .. } | K::OneOfNotValid { .. } => {
            format!("{} is not valid under any of the given schemas", instance())
        }
        K::OneOfMultipleValid { context } => {
            // Python lists the later valid branches, then the first one.
            let branches = root
                .pointer(error.schema_path().as_str())
                .and_then(Json::as_array);
            match branches {
                Some(branches) => {
                    let valid: Vec<&Json> = branches
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| context.get(*i).is_none_or(Vec::is_empty))
                        .map(|(_, b)| b)
                        .collect();
                    let ordered = valid.iter().skip(1).chain(valid.first());
                    let reprs: Vec<String> = ordered.map(|b| python_literal(b)).collect();
                    format!("{} is valid under each of {}", instance(), reprs.join(", "))
                }
                None => error.to_string(),
            }
        }
        K::Minimum { limit } => {
            format!("{} is less than the minimum of {}", instance(), limit)
        }
        K::Maximum { limit } => format!("{} is greater than the maximum of {}", instance(), limit),
        // Python's wording, as `python_error` writes it: the v1.0.0
        // trailing-line-feed guard `not: {pattern: "\n"}` beside a pattern.
        K::Not { schema } => format!(
            "{} should not be valid under {}",
            instance(),
            python_literal(schema)
        ),
        _ => error.to_string(),
    }
}

fn type_names(kind: &jsonschema::error::TypeKind) -> String {
    use jsonschema::error::TypeKind;
    match kind {
        TypeKind::Single(t) => crate::yaml::py_repr(&t.to_string()),
        TypeKind::Multiple(ts) => {
            let names: Vec<String> = ts
                .iter()
                .map(|t| crate::yaml::py_repr(&t.to_string()))
                .collect();
            format!("[{}]", names.join(", "))
        }
    }
}

/// Python `repr` of a JSON value as `jsonschema` shows instances.
pub fn python_literal(value: &Json) -> String {
    match value {
        Json::Null => "None".into(),
        Json::Bool(true) => "True".into(),
        Json::Bool(false) => "False".into(),
        Json::Number(n) => n.to_string(),
        Json::String(s) => crate::yaml::py_repr(s),
        Json::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(python_literal)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Json::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", crate::yaml::py_repr(k), python_literal(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

fn resolve_pointer<'a>(root: &'a Json, pointer: &str) -> Option<&'a Json> {
    root.pointer(pointer)
}

/// The schema object that holds the failing keyword (`.../additionalProperties` → `...`).
fn parent_schema<'a>(root: &'a Json, schema_path: &str) -> Option<&'a Json> {
    let cut = schema_path.rfind('/')?;
    let parent = &schema_path[..cut];
    let found = root.pointer(parent);
    if found.is_some() {
        return found;
    }
    // Paths through $ref name the keyword, not the resolved location; fall back
    // to the root when the keyword is reached through a reference.
    Some(root)
}

fn mentions(root: &Json, schema_path: &str, word: &str) -> bool {
    root.pointer(schema_path)
        .is_some_and(|v| v.to_string().contains(word))
}

/// R4 over checksum properties declared by the selected contract
/// (`check_checksums`): unknown and extension fields stay opaque. The first
/// non-canonical checksum only, as the Python reference reports it, under
/// every contract. The engine's report goes through `Schemas::check_record`,
/// which reports every one under a contract that states R4 by `pattern`.
pub fn check_checksums(record: &Value, schema: &Json) -> Option<Diagnostic> {
    non_canonical_checksums(record, schema, false)
        .into_iter()
        .next()
}

/// Every non-canonical checksum `schema` declares in `record`, once each, in
/// the order the contract's properties are walked (specs/020 migrate M4.1:
/// the engine's own check under the earlier contracts stops at the first).
pub(crate) fn all_non_canonical_checksums(record: &Value, schema: &Json) -> Vec<Diagnostic> {
    non_canonical_checksums(record, schema, true)
}

/// The R4 diagnostics of `record` under `schema`: the first non-canonical
/// checksum, or with `all` each one once, in the order the contract's
/// properties are walked (a value reached through several `allOf`, `if`
/// or `then` branches is reported once).
fn non_canonical_checksums(record: &Value, schema: &Json, all: bool) -> Vec<Diagnostic> {
    struct Walk {
        all: bool,
        out: Vec<Diagnostic>,
        seen: std::collections::BTreeSet<String>,
    }
    impl Walk {
        fn done(&self) -> bool {
            !self.all && !self.out.is_empty()
        }
    }
    fn visit(value: &Value, part: &Json, root: &Json, path: &mut Vec<String>, walk: &mut Walk) {
        if walk.done() {
            return;
        }
        let Some(part_map) = part.as_object() else {
            return;
        };
        if let Some(Json::String(reference)) = part_map.get("$ref") {
            if let Some(rest) = reference.strip_prefix("#/") {
                let pointer = format!("/{rest}");
                if let Some(resolved) = root.pointer(&pointer) {
                    visit(value, resolved, root, path, walk);
                }
            }
        }
        match value {
            Value::Object(items) => {
                if let Some(Json::Object(properties)) = part_map.get("properties") {
                    for (key, definition) in properties {
                        if walk.done() {
                            return;
                        }
                        if key.starts_with("x-") {
                            continue;
                        }
                        let Some((_, child)) = items.iter().find(|(k, _)| k == key) else {
                            continue;
                        };
                        if key == "checksum" {
                            if let Value::String(text) = child {
                                if !crate::checksum::is_canonical_base64_digest(text.as_bytes()) {
                                    let mut pointer = path.clone();
                                    pointer.push(key.clone());
                                    let pointer = to_pointer(&pointer);
                                    if walk.seen.insert(pointer.clone()) {
                                        walk.out.push(
                                            Diagnostic::new(
                                                Code::R4NonCanonical,
                                                "R4: checksum must be canonical base64 SHA-512/256",
                                            )
                                            .at_pointer(pointer),
                                        );
                                    }
                                }
                                continue;
                            }
                        }
                        path.push(key.clone());
                        visit(child, definition, root, path, walk);
                        path.pop();
                    }
                }
            }
            Value::Array(items) => {
                if let Some(item_schema @ Json::Object(_)) = part_map.get("items") {
                    for (index, child) in items.iter().enumerate() {
                        path.push(index.to_string());
                        visit(child, item_schema, root, path, walk);
                        path.pop();
                    }
                }
            }
            _ => {}
        }
        for keyword in ["allOf", "anyOf", "oneOf"] {
            if let Some(Json::Array(branches)) = part_map.get(keyword) {
                for branch in branches {
                    visit(value, branch, root, path, walk);
                }
            }
        }
        for keyword in ["if", "then", "else"] {
            if let Some(branch) = part_map.get(keyword) {
                visit(value, branch, root, path, walk);
            }
        }
    }
    let mut walk = Walk {
        all,
        out: Vec::new(),
        seen: Default::default(),
    };
    visit(record, schema, schema, &mut Vec::new(), &mut walk);
    walk.out
}

/// The canonical R4 class as a JSON Schema `pattern`: 42 base64
/// characters, one of the 16 that leave the unused bits clear, then `=`
/// (FAIR-bioHeaders-Specification docs/FORMAT.md R4, FHR 3.0, FHP 2.0 and
/// FHGFF3 2.0). Under ECMA-262 with `minLength`/`maxLength` 44 beside it
/// it accepts exactly what [`crate::checksum::is_canonical_base64_digest`]
/// accepts.
pub(crate) const CANONICAL_CHECKSUM_PATTERN: &str = "^[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$";

/// Whether a header contract states R4 by `pattern`: it declares at least
/// one `checksum` property, and every one of them (the root checksum and
/// the `derivedFrom[].checksum` of each parent definition, after `$ref`)
/// carries exactly [`CANONICAL_CHECKSUM_PATTERN`]. Of the bundled
/// contracts that is FHR 3.0, FHP 2.0 and FHGFF3 2.0 (v1.0.0). Earlier
/// contracts pattern the checksum as 43 base64 characters and `=`, which
/// admits a non-canonical value; FHT 1.0 patterns its parents canonically
/// but not its own checksum, so it keeps the earlier reporting too.
///
/// Read from the selected contract's bytes, never from the record's
/// stated `schemaVersion` (specs/020 R-04).
pub(crate) fn states_r4_by_pattern(schema: &Json) -> bool {
    fn walk(node: &Json, root: &Json, seen: &mut bool, depth: usize) -> bool {
        if depth > 64 {
            return false;
        }
        match node {
            Json::Object(map) => {
                if let Some(Json::Object(properties)) = map.get("properties") {
                    if let Some(checksum) = properties.get("checksum") {
                        // A `$ref` with a sibling `pattern` applies both;
                        // only a lone canonical pattern counts.
                        if checksum.get("$ref").is_some() && checksum.get("pattern").is_some() {
                            return false;
                        }
                        let resolved = match checksum.get("$ref").and_then(Json::as_str) {
                            Some(r) => r
                                .strip_prefix('#')
                                .and_then(|p| root.pointer(p))
                                .unwrap_or(checksum),
                            None => checksum,
                        };
                        if resolved.get("pattern").and_then(Json::as_str)
                            != Some(CANONICAL_CHECKSUM_PATTERN)
                        {
                            return false;
                        }
                        *seen = true;
                    }
                }
                map.values().all(|v| walk(v, root, seen, depth + 1))
            }
            Json::Array(items) => items.iter().all(|v| walk(v, root, seen, depth + 1)),
            _ => true,
        }
    }
    let mut seen = false;
    walk(schema, schema, &mut seen, 0) && seen
}

fn to_pointer(path: &[String]) -> String {
    path.iter()
        .map(|p| format!("/{}", p.replace('~', "~0").replace('/', "~1")))
        .collect()
}

/// One element of a Python `jsonschema` `absolute_path`.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum PySeg {
    /// An object key.
    Key(String),
    /// An array index.
    Index(usize),
}

impl PySeg {
    fn cmp_py(&self, other: &PySeg) -> std::cmp::Ordering {
        match (self, other) {
            (PySeg::Key(a), PySeg::Key(b)) => a.cmp(b),
            (PySeg::Index(a), PySeg::Index(b)) => a.cmp(b),
            // Python cannot compare the two; one instance has only one kind
            // of child, so this does not arise. Keep a total order.
            (PySeg::Index(_), PySeg::Key(_)) => std::cmp::Ordering::Less,
            (PySeg::Key(_), PySeg::Index(_)) => std::cmp::Ordering::Greater,
        }
    }
}

/// `ValidationError.json_path` of an `absolute_path`.
pub(crate) fn json_path(path: &[PySeg]) -> String {
    let mut out = String::from("$");
    for seg in path {
        match seg {
            // `_JSON_PATH_COMPATIBLE_PROPERTY_PATTERN`, `^[a-zA-Z][a-zA-Z0-9_]*$`
            // by `re.match`, whose `$` also matches before one final line
            // feed; any other key is quoted, with `\\` and `'` escaped.
            PySeg::Key(k) if json_path_identifier(k) => {
                out.push('.');
                out.push_str(k);
            }
            PySeg::Key(k) => {
                out.push_str("['");
                out.push_str(&k.replace('\\', "\\\\").replace('\'', "\\'"));
                out.push_str("']");
            }
            PySeg::Index(i) => {
                out.push('[');
                out.push_str(&i.to_string());
                out.push(']');
            }
        }
    }
    out
}

/// Whether `jsonschema`'s `json_path` writes `key` unquoted.
fn json_path_identifier(key: &str) -> bool {
    let key = key.strip_suffix('\n').unwrap_or(key);
    key.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Python's sort of `absolute_path` lists.
pub(crate) fn cmp_py_path(a: &[PySeg], b: &[PySeg]) -> std::cmp::Ordering {
    for (x, y) in a.iter().zip(b) {
        let o = x.cmp_py(y);
        if o != std::cmp::Ordering::Equal {
            return o;
        }
    }
    a.len().cmp(&b.len())
}

/// One schema error as the reference's `header_report` sees it: the
/// `absolute_path`, `validation_message(error)`, whether `_is_link_error`
/// classifies it as a genome-link error, and whether the message is the
/// reference's text (false only for an error kind the bundled contracts do
/// not use, whose text is the engine's).
#[derive(Clone, Debug)]
pub(crate) struct PyError {
    pub path: Vec<PySeg>,
    pub message: String,
    pub link: bool,
    pub exact: bool,
}

/// Python `repr` of a metadata value, as `jsonschema` shows instances (the
/// reader's numbers are Python `int` or `float`).
pub(crate) fn py_value_repr(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Number(n) => match n.kind() {
            crate::value::NumberKind::Int => n.int_text(),
            _ => crate::serialize::py_float_repr(py_float(n)),
        },
        Value::String(s) => crate::yaml::py_repr(s),
        Value::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(py_value_repr)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Value::Object(items) => format!(
            "{{{}}}",
            items
                .iter()
                .map(|(k, v)| format!("{}: {}", crate::yaml::py_repr(k), py_value_repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// The binary64 `float` PyYAML decodes a YAML decimal to, keeping the sign
/// of a negative zero (`-0.0`), which the exact value model drops.
pub(crate) fn py_float(n: &crate::value::Number) -> f64 {
    n.to_f64()
}

fn value_at<'a>(record: &'a Value, path: &[PySeg]) -> Option<&'a Value> {
    let mut at = record;
    for seg in path {
        at = match (seg, at) {
            (PySeg::Key(k), Value::Object(items)) => &items.iter().find(|(key, _)| key == k)?.1,
            (PySeg::Index(i), Value::Array(items)) => items.get(*i)?,
            _ => return None,
        };
    }
    Some(at)
}

fn escape_token(key: &str) -> String {
    key.replace('~', "~0").replace('/', "~1")
}

/// Python `jsonschema`'s iteration order: a depth-first walk of the schema
/// in key order over the instance, numbering each (instance location,
/// keyword location) pair the first time it is reached. Keyword locations
/// are absolute in the schema document, as the Rust validator reports them
/// (a `$ref` continues at its target). `then`/`else` are reached from `if`,
/// where Python's `if` keyword yields their errors.
struct Order<'a> {
    root: &'a Json,
    seen: std::collections::HashMap<(String, String), usize>,
}

impl<'a> Order<'a> {
    fn mark(&mut self, instance: &str, keyword: &str) {
        let next = self.seen.len();
        self.seen
            .entry((instance.to_owned(), keyword.to_owned()))
            .or_insert(next);
    }

    fn walk(&mut self, schema: &'a Json, at: &str, instance: &Json, iptr: &str, depth: usize) {
        let Some(object) = schema.as_object() else {
            return;
        };
        if depth > 64 {
            return;
        }
        for (key, sub) in object {
            let kloc = format!("{at}/{}", escape_token(key));
            if matches!(key.as_str(), "then" | "else") && object.contains_key("if") {
                continue; // reached from `if`
            }
            self.mark(iptr, &kloc);
            match key.as_str() {
                "$ref" => {
                    if let Some(rest) = sub.as_str().and_then(|r| r.strip_prefix('#')) {
                        if let Some(target) = self.root.pointer(rest) {
                            self.walk(target, rest, instance, iptr, depth + 1);
                        }
                    }
                }
                "properties" => {
                    if let (Some(props), Some(inst)) = (sub.as_object(), instance.as_object()) {
                        for (name, s) in props {
                            if let Some(child) = inst.get(name) {
                                let cptr = format!("{iptr}/{}", escape_token(name));
                                self.walk(
                                    s,
                                    &format!("{kloc}/{}", escape_token(name)),
                                    child,
                                    &cptr,
                                    depth + 1,
                                );
                            }
                        }
                    }
                }
                "patternProperties" => {
                    if let (Some(patterns), Some(inst)) = (sub.as_object(), instance.as_object()) {
                        for (pattern, s) in patterns {
                            let Ok(regex) = regress::Regex::with_flags(pattern, "u") else {
                                continue;
                            };
                            for (name, child) in inst {
                                if regex.find(name).is_some() {
                                    let cptr = format!("{iptr}/{}", escape_token(name));
                                    self.walk(
                                        s,
                                        &format!("{kloc}/{}", escape_token(pattern)),
                                        child,
                                        &cptr,
                                        depth + 1,
                                    );
                                }
                            }
                        }
                    }
                }
                "additionalProperties" => {
                    if let (Some(_), Some(inst)) = (sub.as_object(), instance.as_object()) {
                        for (name, child) in inst {
                            let cptr = format!("{iptr}/{}", escape_token(name));
                            self.walk(sub, &kloc, child, &cptr, depth + 1);
                        }
                    }
                }
                "items" => {
                    if let Some(items) = instance.as_array() {
                        for (i, child) in items.iter().enumerate() {
                            self.walk(sub, &kloc, child, &format!("{iptr}/{i}"), depth + 1);
                        }
                    }
                }
                "prefixItems" => {
                    if let (Some(schemas), Some(items)) = (sub.as_array(), instance.as_array()) {
                        for (i, (s, child)) in schemas.iter().zip(items).enumerate() {
                            self.walk(
                                s,
                                &format!("{kloc}/{i}"),
                                child,
                                &format!("{iptr}/{i}"),
                                depth + 1,
                            );
                        }
                    }
                }
                "allOf" | "anyOf" | "oneOf" => {
                    if let Some(branches) = sub.as_array() {
                        for (i, s) in branches.iter().enumerate() {
                            self.walk(s, &format!("{kloc}/{i}"), instance, iptr, depth + 1);
                        }
                    }
                }
                "if" => {
                    for branch in ["then", "else"] {
                        if let Some(s) = object.get(branch) {
                            let bloc = format!("{at}/{branch}");
                            self.mark(iptr, &bloc);
                            self.walk(s, &bloc, instance, iptr, depth + 1);
                        }
                    }
                }
                "propertyNames" => {
                    if let Some(inst) = instance.as_object() {
                        for name in inst.keys() {
                            self.walk(sub, &kloc, &Json::String(name.clone()), iptr, depth + 1);
                        }
                    }
                }
                "dependentSchemas" => {
                    if let (Some(deps), Some(inst)) = (sub.as_object(), instance.as_object()) {
                        for (name, s) in deps {
                            if inst.contains_key(name) {
                                self.walk(
                                    s,
                                    &format!("{kloc}/{}", escape_token(name)),
                                    instance,
                                    iptr,
                                    depth + 1,
                                );
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

fn pointer_to_segments(error_instance: &jsonschema::paths::Location) -> Vec<PySeg> {
    error_instance
        .iter()
        .map(|seg| match seg {
            jsonschema::paths::LocationSegment::Property(k) => PySeg::Key(k.into_owned()),
            jsonschema::paths::LocationSegment::Index(i) => PySeg::Index(i),
        })
        .collect()
}

/// The reference's `GENOME_LINK_MISSING`.
pub(crate) const GENOME_LINK_MISSING: &str = "no genome link: give a derivedFrom item with headerType FHR and relationship \
annotates, or a genomeReference with accession and seqcol_id (FAIR-bioHeaders-Specification docs/FHGFF3.md G2)";

impl Schemas {
    /// Every schema error of `record` against `file`, in the reference's
    /// order (`sorted(validator.iter_errors(record), key=absolute_path)`),
    /// with `validation_message` text and `_is_link_error` (Tools-Python
    /// `bioheaders.gff3`). `None` when `file` is not bundled.
    pub(crate) fn python_errors(&self, file: &str, record: &Value) -> Option<Vec<PyError>> {
        let (validator, root) = self.compiled.get(file)?;
        let mut found = ranked_python_errors(validator, root, record, false);
        found.sort_by(|a, b| {
            cmp_py_path(&a.path, &b.path)
                .then(a.rank.cmp(&b.rank))
                .then(a.emitted.cmp(&b.emitted))
        });
        Some(found.into_iter().map(|r| r.error).collect())
    }

    /// Whether `record` is valid against `file` (false when not bundled).
    pub(crate) fn accepts(&self, file: &str, record: &Value) -> bool {
        self.compiled
            .get(file)
            .is_some_and(|(validator, _)| validator.is_valid(&record.to_json()))
    }

    /// The compiled validator and document of the bundled schema `file`.
    pub(crate) fn compiled(&self, file: &str) -> Option<(&Validator, &Json)> {
        self.compiled.get(file).map(|(v, j)| (v.as_ref(), j))
    }
}

/// One schema error with the keys the reference's orderings use: its
/// `absolute_path`, its place in Python `jsonschema`'s iteration order
/// (`rank`) and the Rust validator's emission order (`emitted`, a tie-break).
pub(crate) struct RankedError {
    pub path: Vec<PySeg>,
    pub rank: usize,
    pub emitted: usize,
    pub error: PyError,
}

/// Every error of `record` against the compiled `validator` of `root`, with
/// Python `jsonschema` text: `validation_message` text (the header report's)
/// unless `raw`, which keeps `ValidationError.message` as `jsonschema` writes it.
pub(crate) fn ranked_python_errors(
    validator: &Validator,
    root: &Json,
    record: &Value,
    raw: bool,
) -> Vec<RankedError> {
    let instance = record.to_json();
    let mut order = Order {
        root,
        seen: std::collections::HashMap::new(),
    };
    order.walk(root, "", &instance, "", 0);
    let mut found = Vec::new();
    for (emitted, error) in validator.iter_errors(&instance).enumerate() {
        let iptr = error.instance_path().as_str().to_owned();
        let kloc = error.schema_path().as_str().to_owned();
        let path = pointer_to_segments(error.instance_path());
        let rank = order.seen.get(&(iptr, kloc)).copied().unwrap_or(usize::MAX);
        let py = python_error(&error, &path, root, record, raw);
        found.push(RankedError {
            path,
            rank,
            emitted,
            error: py,
        });
    }
    found
}

/// `str(error.path)` of a top-level error: the `repr` of its `deque` path,
/// the key Tools-Python's FHGM lane sorts errors by.
pub(crate) fn py_deque_repr(path: &[PySeg]) -> String {
    let items: Vec<String> = path
        .iter()
        .map(|seg| match seg {
            PySeg::Key(k) => crate::yaml::py_repr(k),
            PySeg::Index(i) => i.to_string(),
        })
        .collect();
    format!("deque([{}])", items.join(", "))
}

/// The first error of `sorted(validator.iter_errors(record), key=lambda e:
/// str(e.path))` (a stable sort of Python's iteration order), as
/// `(error.json_path, error.message)`, with whether the text is the
/// reference's.
pub(crate) fn first_error_by_path_text(
    validator: &Validator,
    root: &Json,
    record: &Value,
) -> Option<(String, String, bool)> {
    let found = ranked_python_errors(validator, root, record, true);
    found
        .into_iter()
        .map(|r| (py_deque_repr(&r.path), r))
        .min_by(|(ka, a), (kb, b)| {
            ka.cmp(kb)
                .then(a.rank.cmp(&b.rank))
                .then(a.emitted.cmp(&b.emitted))
        })
        .map(|(_, r)| (json_path(&r.path), r.error.message, r.error.exact))
}

fn python_error(
    error: &ValidationError<'_>,
    path: &[PySeg],
    root: &Json,
    record: &Value,
    raw: bool,
) -> PyError {
    use jsonschema::error::ValidationErrorKind as K;
    // propertyNames: Python yields the inner error, at the object's path.
    let (kind_error, keyword_location): (&ValidationError<'_>, String) = match error.kind() {
        K::PropertyNames { error: inner } => (
            inner.as_ref(),
            format!(
                "{}/{}",
                error.schema_path().as_str(),
                inner.schema_path().as_str().trim_start_matches('/')
            ),
        ),
        _ => (error, error.schema_path().as_str().to_owned()),
    };
    let validator_value = root.pointer(&keyword_location);
    let instance_repr = || match kind_error.kind() {
        _ if matches!(error.kind(), K::PropertyNames { .. }) => {
            python_literal(kind_error.instance())
        }
        _ => value_at(record, path)
            .map(py_value_repr)
            .unwrap_or_else(|| python_literal(kind_error.instance())),
    };
    let mut exact = true;
    let mut extension = None;
    let message = match kind_error.kind() {
        K::Not { schema }
            if !raw && schema == &serde_json::json!({"pattern": "^x-"}) && spans_minors(root) =>
        {
            let key = kind_error
                .instance()
                .as_str()
                .unwrap_or_default()
                .to_owned();
            let text = if !is_extension_key(&key) {
                unknown_field_message(&[key])
            } else {
                format!(
                    "{}: extension fields (x- keys) are not allowed in a record that states the older schemaVersion; \
                     state the version that adds them (FHR '2.1', FHP and FHGFF3 '1.1') ({EXTENSION_RULE})",
                    crate::yaml::py_repr(&key)
                )
            };
            extension = Some(text.clone());
            text
        }
        // R15's key guard only (`kind_error` is the unwrapped `propertyNames`
        // error): the value guard beside a `pattern` is not.
        K::Not { schema }
            if !raw
                && schema == &serde_json::json!({"pattern": "\n"})
                && matches!(error.kind(), K::PropertyNames { .. }) =>
        {
            let key = kind_error.instance().as_str().unwrap_or_default();
            let text = format!(
                "the key {} contains a line feed ({EXTENSION_RULE})",
                crate::yaml::py_repr(key)
            );
            extension = Some(text.clone());
            text
        }
        K::AdditionalProperties { unexpected } => {
            let parent = keyword_location
                .rfind('/')
                .and_then(|cut| root.pointer(&keyword_location[..cut]));
            let known = parent
                .and_then(|p| p.get("properties"))
                .and_then(Json::as_object);
            let patterns = parent
                .and_then(|p| p.get("patternProperties"))
                .and_then(Json::as_object);
            let keys: Vec<String> = match value_at(record, path) {
                Some(Value::Object(items)) => items.iter().map(|(k, _)| k.clone()).collect(),
                _ => unexpected.clone(),
            };
            let not_known = |k: &String| known.is_none_or(|m| !m.contains_key(k));
            let matches_pattern = |k: &String, patterns: &Map<String, Json>| {
                patterns
                    .keys()
                    .any(|p| regress::Regex::with_flags(p, "u").is_ok_and(|r| r.find(k).is_some()))
            };
            if raw {
                // `additionalProperties` as `jsonschema` words it.
                let patterns = patterns.filter(|p| !p.is_empty());
                let mut extras: Vec<String> = keys
                    .iter()
                    .filter(|k| not_known(k))
                    .filter(|k| patterns.is_none_or(|p| !matches_pattern(k, p)))
                    .cloned()
                    .collect();
                extras.sort();
                if let Some(patterns) = patterns {
                    let mut names: Vec<&String> = patterns.keys().collect();
                    names.sort();
                    format!(
                        "{} {} not match any of the regexes: {}",
                        quoted(&extras),
                        if extras.len() == 1 { "does" } else { "do" },
                        names
                            .iter()
                            .map(|p| crate::yaml::py_repr(p))
                            .collect::<Vec<_>>()
                            .join(", ")
                    )
                } else {
                    format!(
                        "Additional properties are not allowed ({} {} unexpected)",
                        quoted(&extras),
                        if extras.len() == 1 { "was" } else { "were" }
                    )
                }
            } else if let Some(patterns) = patterns.filter(|p| !p.is_empty()) {
                let unknown: Vec<String> = keys
                    .iter()
                    .filter(|k| not_known(k))
                    .filter(|k| {
                        !patterns.keys().any(|p| {
                            regress::Regex::with_flags(p, "u").is_ok_and(|r| r.find(k).is_some())
                        })
                    })
                    .cloned()
                    .collect();
                let text = unknown_field_message(&unknown);
                extension = Some(text.clone());
                text
            } else {
                let unknown: Vec<String> = keys.iter().filter(|k| not_known(k)).cloned().collect();
                let has_version = known.is_some_and(|m| m.contains_key("schemaVersion"));
                if path.is_empty()
                    && has_version
                    && !unknown.is_empty()
                    && unknown.iter().all(|k| is_extension_key(k))
                {
                    let text = format!(
                        "{}: this schema has no extension fields (x- keys); cite a v0.5.0 or later schema and state its \
                         schemaVersion (FHR '2.1', FHP and FHGFF3 '1.1') ({EXTENSION_RULE})",
                        quoted(&unknown)
                    );
                    extension = Some(text.clone());
                    text
                } else {
                    let mut sorted = unexpected.clone();
                    sorted.sort();
                    let verb = if sorted.len() == 1 { "was" } else { "were" };
                    format!(
                        "Additional properties are not allowed ({} {verb} unexpected)",
                        quoted(&sorted)
                    )
                }
            }
        }
        K::AnyOf { .. } => format!(
            "{} is not valid under any of the given schemas",
            instance_repr()
        ),
        K::OneOfNotValid { .. } => format!(
            "{} is not valid under any of the given schemas",
            instance_repr()
        ),
        K::Not { schema } => format!(
            "{} should not be valid under {}",
            instance_repr(),
            python_literal(schema)
        ),
        K::Required { property } => format!("{} is a required property", python_literal(property)),
        K::MinProperties { limit } => format!(
            "{} {}",
            instance_repr(),
            if *limit == 1 {
                "should be non-empty"
            } else {
                "does not have enough properties"
            }
        ),
        K::Type { kind } => {
            let names = match kind {
                jsonschema::error::TypeKind::Single(t) => crate::yaml::py_repr(&t.to_string()),
                jsonschema::error::TypeKind::Multiple(ts) => ts
                    .iter()
                    .map(|t| crate::yaml::py_repr(&t.to_string()))
                    .collect::<Vec<_>>()
                    .join(", "),
            };
            format!("{} is not of type {names}", instance_repr())
        }
        K::Enum { options } => format!(
            "{} is not one of {}",
            instance_repr(),
            python_literal(options)
        ),
        K::Constant { expected_value } => {
            format!("{} was expected", python_literal(expected_value))
        }
        K::Format { format } => format!(
            "{} is not a {}",
            instance_repr(),
            crate::yaml::py_repr(format)
        ),
        K::Custom { keyword, .. } if keyword == "pattern" => {
            let pattern = validator_value.and_then(Json::as_str).unwrap_or_default();
            format!(
                "{} does not match {}",
                instance_repr(),
                crate::yaml::py_repr(pattern)
            )
        }
        K::Pattern { pattern } => format!(
            "{} does not match {}",
            instance_repr(),
            crate::yaml::py_repr(pattern)
        ),
        K::MinLength { limit } | K::MinItems { limit } => format!(
            "{} {}",
            instance_repr(),
            if *limit == 1 {
                "should be non-empty"
            } else {
                "is too short"
            }
        ),
        K::MaxLength { limit } | K::MaxItems { limit } => format!(
            "{} {}",
            instance_repr(),
            if *limit == 0 {
                "is expected to be empty"
            } else {
                "is too long"
            }
        ),
        K::Minimum { limit } => format!(
            "{} is less than the minimum of {}",
            instance_repr(),
            python_literal(limit)
        ),
        K::Maximum { limit } => format!(
            "{} is greater than the maximum of {}",
            instance_repr(),
            python_literal(limit)
        ),
        K::ExclusiveMinimum { limit } => format!(
            "{} is less than or equal to the minimum of {}",
            instance_repr(),
            python_literal(limit)
        ),
        K::ExclusiveMaximum { limit } => format!(
            "{} is greater than or equal to the maximum of {}",
            instance_repr(),
            python_literal(limit)
        ),
        K::UniqueItems => format!("{} has non-unique elements", instance_repr()),
        K::Contains => format!(
            "{} does not contain items matching the given schema",
            instance_repr()
        ),
        K::FalseSchema => format!("False schema does not allow {}", instance_repr()),
        _ => {
            exact = false;
            kind_error.to_string()
        }
    };
    // validation_message's special cases, then _is_link_error.
    let rule = validator_value.map(|v| v.to_string()).unwrap_or_default();
    let is_any_of = matches!(kind_error.kind(), K::AnyOf { .. });
    let is_not = matches!(kind_error.kind(), K::Not { .. });
    let fhr_const = matches!(kind_error.kind(), K::Constant { expected_value } if expected_value.as_ref() == &Json::String("FHR".into()))
        && path.first() == Some(&PySeg::Key("derivedFrom".into()))
        && path.last() == Some(&PySeg::Key("headerType".into()));
    let link = extension.is_none()
        && (((is_any_of || is_not) && rule.contains("genomeReference"))
            || (is_not && rule.contains("Annotates"))
            || fhr_const);
    let message = if raw || extension.is_some() {
        message
    } else if is_any_of && rule.contains("genomeReference") {
        GENOME_LINK_MISSING.to_owned()
    } else if is_not && rule.contains("Annotates") {
        "more than one derivedFrom item has the relationship annotates".to_owned()
    } else if fhr_const {
        "a derivedFrom item that annotates must name an FHR genome (headerType FHR)".to_owned()
    } else if matches!(kind_error.kind(), K::Type { kind: jsonschema::error::TypeKind::Single(t) } if t.to_string() == "string")
        && matches!(value_at(record, path), Some(Value::Number(_)))
        && matches!(path.last(), Some(PySeg::Key(k)) if k != "schemaVersion")
    {
        format!("{message}; quote the value exactly as written to keep it a string")
    } else {
        message
    };
    PyError {
        path: path.to_vec(),
        message,
        link,
        exact,
    }
}

/// The reference's `check_checksums` (R4), exactly as `header_report` runs
/// it: `$ref`, `properties` and `items` only, the first non-canonical
/// standard checksum, with its `absolute_path`.
pub(crate) fn python_check_checksums(record: &Value, schema: &Json) -> Option<Vec<PySeg>> {
    fn visit(
        value: &Value,
        part: &Json,
        root: &Json,
        path: &mut Vec<PySeg>,
        depth: usize,
    ) -> Option<Vec<PySeg>> {
        let part = part.as_object()?;
        if depth > 64 {
            return None;
        }
        if let Some(reference) = part.get("$ref").and_then(Json::as_str) {
            if let Some(rest) = reference.strip_prefix("#/") {
                let pointer = format!("/{rest}");
                if let Some(resolved) = root.pointer(&pointer) {
                    if let Some(found) = visit(value, resolved, root, path, depth + 1) {
                        return Some(found);
                    }
                }
            }
        }
        match value {
            Value::Object(items) => {
                if let Some(properties) = part.get("properties").and_then(Json::as_object) {
                    for (key, definition) in properties {
                        let Some((_, child)) = items.iter().find(|(k, _)| k == key) else {
                            continue;
                        };
                        if key.starts_with("x-") {
                            continue;
                        }
                        path.push(PySeg::Key(key.clone()));
                        if key == "checksum" {
                            if let Value::String(text) = child {
                                if !crate::checksum::is_canonical_base64_digest(text.as_bytes()) {
                                    return Some(path.clone());
                                }
                                path.pop();
                                continue;
                            }
                        }
                        if let Some(found) = visit(child, definition, root, path, depth + 1) {
                            return Some(found);
                        }
                        path.pop();
                    }
                }
            }
            Value::Array(items) => {
                if let Some(item_schema @ Json::Object(_)) = part.get("items") {
                    for (index, child) in items.iter().enumerate() {
                        path.push(PySeg::Index(index));
                        if let Some(found) = visit(child, item_schema, root, path, depth + 1) {
                            return Some(found);
                        }
                        path.pop();
                    }
                }
            }
            _ => {}
        }
        None
    }
    visit(record, schema, schema, &mut Vec::new(), 0)
}

/// The outcome of FHT C1.
pub enum C1 {
    /// Satisfied, or not applicable (schema errors stay with the schema).
    Ok,
    /// Component counts do not sum to the total.
    Fail(Diagnostic),
    /// A count exceeds the profile's consumer exact-integer bound.
    Limit(Diagnostic),
}

/// FHT C1: complete supplied integer counts must sum to `total`, computed
/// exactly; a profile with a consumer integer bound returns a limit instead
/// of deciding outside it (decision 12).
pub fn check_fht_completeness(record: &Value, consumer_bits: Option<u32>) -> C1 {
    let Some(Value::Object(_)) = record.get("completeness") else {
        return C1::Ok;
    };
    let completeness = record.get("completeness").expect("checked");
    let names = [
        "completeSingle",
        "completeDuplicated",
        "fragmented",
        "missing",
        "total",
    ];
    let mut values: Vec<BigInt> = Vec::new();
    for name in names {
        match completeness.get(name) {
            Some(Value::Number(n)) if n.is_integral() => match n.to_bigint() {
                Some(v) => values.push(v),
                None => return C1::Ok,
            },
            _ => return C1::Ok,
        }
    }
    if let Some(bits) = consumer_bits {
        let bound = (BigInt::from(1) << bits) - 1;
        let sum: BigInt = values[..4].iter().sum();
        if values
            .iter()
            .chain(std::iter::once(&sum))
            .any(|v| v > &bound || v < &(-bound.clone()))
        {
            return C1::Limit(
                Diagnostic::new(
                    Code::LimitConsumerInteger,
                    format!("C1: completeness counts exceed this consumer's exact integer range (2^{bits}-1)"),
                )
                .at_pointer("/completeness"),
            );
        }
    }
    let sum: BigInt = values[..4].iter().sum();
    if sum != values[4] {
        return C1::Fail(
            Diagnostic::new(
                Code::C1CompletenessSum,
                "C1: completeness component counts must sum to total",
            )
            .at_pointer("/completeness"),
        );
    }
    let _ = Number::parse_int;
    C1::Ok
}

#[cfg(test)]
mod tests {
    thread_local! {
        /// How often `python_message` rendered an instance repr.
        pub(super) static INSTANCE_REPRS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// Review MEDIUM-1: a root-level `required` error under FHR 3.0 does
    /// not repr the record, however large its x- extension.
    #[test]
    fn root_errors_do_not_render_the_record() {
        use crate::value::Value;
        let bytes = fair_bioheaders_tools_bundles::SCHEMAS
            .iter()
            .find(|(name, _)| *name == "fhr-3.0.json")
            .unwrap()
            .1;
        let schema: serde_json::Value = serde_json::from_slice(bytes).unwrap();
        let validator = validator_options().build(&schema).unwrap();
        let text = |s: &str| Value::String(s.into());
        let author = || Value::Array(vec![Value::Object(vec![("name".into(), text("A"))])]);
        let record = Value::Object(vec![
            (
                "schema".into(),
                text("https://w3id.org/fair-bioheaders/fhr/v1.0.0"),
            ),
            ("schemaVersion".into(), text("3.0")),
            (
                "taxon".into(),
                Value::Object(vec![
                    ("name".into(), text("H")),
                    ("uri".into(), text("https://identifiers.org/taxonomy:9606")),
                ]),
            ),
            ("version".into(), text("1")),
            ("metadataAuthor".into(), author()),
            ("assemblyAuthor".into(), author()),
            ("dateCreated".into(), text("2026-12-20")),
            ("masking".into(), text("soft-masked")),
            ("x-big".into(), text(&"x".repeat(1 << 20))),
        ]);
        let instance = record.to_json();
        let errors: Vec<_> = validator.iter_errors(&instance).collect();
        assert!(!errors.is_empty());
        INSTANCE_REPRS.with(|n| n.set(0));
        for error in &errors {
            let message = python_message(best_match_descent(error, &schema), &schema, &record);
            assert!(message.len() < 200, "{}", &message[..200]);
        }
        let required = errors
            .iter()
            .filter(|e| {
                matches!(
                    e.kind(),
                    jsonschema::error::ValidationErrorKind::Required { .. }
                )
            })
            .count();
        assert!(required >= 1);
        assert_eq!(INSTANCE_REPRS.with(std::cell::Cell::get), 0);
    }

    /// Review N1 and L3: `oneOf`/`anyOf` messages and the `best_match`
    /// descent agree with Python `jsonschema` 4.26 (outputs recorded from
    /// it): several valid `oneOf` branches are listed later ones first; an
    /// `anyOf` whose branches tie stays the `anyOf`.
    #[test]
    fn one_of_and_any_of_read_like_python() {
        use crate::value::{Number, Value};
        let first = |schema: serde_json::Value, record: &Value| -> (String, String) {
            let validator = validator_options().build(&schema).unwrap();
            let instance = record.to_json();
            let error = validator.iter_errors(&instance).next().unwrap();
            let shown = best_match_descent(&error, &schema);
            (
                shown.instance_path().as_str().to_owned(),
                python_message(shown, &schema, record),
            )
        };
        let one = Value::Number(Number::parse_int("1").unwrap());
        assert_eq!(
            first(
                serde_json::json!({"oneOf": [{"type": "integer"}, {"type": "string"}, {"type": "number"}]}),
                &one
            ),
            (
                String::new(),
                "1 is valid under each of {'type': 'number'}, {'type': 'integer'}".to_owned()
            )
        );
        let five = Value::Number(Number::parse_int("5").unwrap());
        assert_eq!(
            first(
                serde_json::json!({"anyOf": [{"type": "string", "minLength": 1}, {"type": "array"}]}),
                &five
            ),
            (
                String::new(),
                "5 is not valid under any of the given schemas".to_owned()
            )
        );
    }

    /// Review of #315: the room for a failing schema check counts below an
    /// unknown or extension field only for schemas whose root reports
    /// nothing there (every bundled schema but FHGFF3's, whose root `anyOf`
    /// and `not` quote the whole record).
    #[test]
    fn checked_size_counts_only_what_a_closed_schema_checks() {
        use crate::value::Value;
        for (name, bytes) in fair_bioheaders_tools_bundles::SCHEMAS {
            let schema: serde_json::Value = serde_json::from_slice(bytes).unwrap();
            let properties = schema["properties"].as_object().unwrap();
            assert_eq!(
                keys_only(&schema, properties),
                !name.starts_with("fhgff3"),
                "{name}"
            );
        }
        let fhr: serde_json::Value = fair_bioheaders_tools_bundles::SCHEMAS
            .iter()
            .find(|(name, _)| *name == "fhr-2.1.json")
            .map(|(_, bytes)| serde_json::from_slice(bytes).unwrap())
            .unwrap();
        let list = |n: usize| Value::Array(vec![Value::String("v".into()); n]);
        let record = Value::Object(vec![
            ("relatedLink".into(), list(10)),
            ("x".into(), list(1000)),
            ("x-big".into(), list(1000)),
        ]);
        // The root, three keys, the described list and its ten items.
        assert_eq!(checked_size(&fhr, &record), (1 + 3 + 11, 11 + 1 + 5 + 10));
    }

    /// A record without a checksum is probed for the failing room by its
    /// schema with `checksum` not required at the root (combine's metadata
    /// has none: it is not a failure to charge 4 KiB a node for); nested
    /// requirements stay.
    #[test]
    fn a_missing_root_checksum_alone_is_not_a_failure_for_room() {
        let schemas = Schemas::compile().unwrap();
        let (file, schema) = schemas
            .compiled
            .iter()
            .find(|(_, (_, json))| {
                json.get("required")
                    .and_then(Json::as_array)
                    .is_some_and(|r| r.iter().any(|k| k == "checksum"))
            })
            .map(|(file, (_, json))| (file.clone(), json.clone()))
            .expect("a bundled schema requires a root checksum");
        let probe = schemas.document_validator(&file, &schema).expect(&file);
        let variant = probe as *const Validator;
        assert!(std::ptr::eq(
            schemas.document_validator(&file, &schema).unwrap(),
            variant
        ));
        let required = |v: &Validator| {
            v.iter_errors(&serde_json::json!({}))
                .filter(|e| matches!(e.kind(), jsonschema::error::ValidationErrorKind::Required { property } if property.as_str() == Some("checksum")))
                .count()
        };
        assert_eq!(required(schemas.compiled[&file].0.as_ref()), 1, "{file}");
        assert_eq!(required(probe), 0, "{file}");
        let nested = serde_json::json!({
            "type": "object", "required": ["parent"],
            "properties": {"parent": {"type": "object", "required": ["checksum"]}}
        });
        let schemas = Schemas {
            compiled: BTreeMap::from([(
                "test.json".into(),
                (
                    Arc::new(validator_options().build(&nested).unwrap()),
                    nested.clone(),
                ),
            )]),
            documents: BTreeMap::from([("test.json".into(), OnceLock::new())]),
            r14_by_pattern: Default::default(),
            r4_by_pattern: Default::default(),
        };
        assert!(
            schemas.document_validator("test.json", &nested).is_none(),
            "not required at the root"
        );
    }

    #[test]
    fn metadata_exception_does_not_remove_nested_checksum_requirements() {
        let root = serde_json::json!({
            "type": "object", "required": ["checksum", "parent"],
            "properties": {
                "checksum": {"type": "string"},
                "parent": {"type": "object", "required": ["checksum"]}
            }
        });
        let validator = validator_options().build(&root).unwrap();
        let schemas = Schemas {
            compiled: BTreeMap::from([("test.json".into(), (Arc::new(validator), root))]),
            documents: BTreeMap::new(),
            r14_by_pattern: Default::default(),
            r4_by_pattern: Default::default(),
        };
        let record = Value::Object(vec![("parent".into(), Value::Object(vec![]))]);
        assert_eq!(schemas.validate("test.json", "FHR", &record).len(), 2);
        let errors = schemas.validate_document("test.json", "FHR", &record);
        assert_eq!(errors.len(), 1, "only the missing root checksum is exempt");
        assert!(errors[0].message.contains("checksum"));
        assert_eq!(errors[0].location.json_pointer.as_deref(), Some("/parent"));
    }

    use super::*;

    /// Decision 9: `pattern` is ECMA-262 (regress), not a translation: `\d`
    /// is ASCII and `$` matches only at the very end.
    #[test]
    fn pattern_is_evaluated_by_ecma_engine() {
        let schema = serde_json::json!({"type": "string", "pattern": "^\\d+$"});
        let validator = validator_options().build(&schema).unwrap();
        assert!(validator.is_valid(&serde_json::json!("123")));
        assert!(!validator.is_valid(&serde_json::json!("\u{663}")));
        assert!(!validator.is_valid(&serde_json::json!("123\n")));
        let instance = serde_json::json!("x");
        let err = validator.iter_errors(&instance).next().unwrap();
        assert!(
            matches!(
                err.kind(),
                jsonschema::error::ValidationErrorKind::Custom { .. }
            ),
            "{:?}",
            err.kind()
        );
    }

    #[test]
    fn full_dates() {
        assert!(is_full_date("0000-02-29"));
        assert!(is_full_date("2024-02-29"));
        assert!(!is_full_date("2023-02-29"));
        assert!(!is_full_date("2023-13-01"));
        assert!(!is_full_date("2023-1-01"));
    }

    #[test]
    fn json_path_quotes_as_jsonschema_does() {
        let key = |k: &str| PySeg::Key(k.to_owned());
        assert_eq!(
            json_path(&[key("a"), PySeg::Index(0), key("b_1")]),
            "$.a[0].b_1"
        );
        assert_eq!(json_path(&[key("x-fhgm-models")]), "$['x-fhgm-models']");
        assert_eq!(json_path(&[key("it's\\")]), "$['it\\'s\\\\']");
        // `re.match`'s `$` admits one final line feed.
        assert_eq!(json_path(&[key("a\n")]), "$.a\n");
        assert_eq!(json_path(&[key("a\n\n")]), "$['a\n\n']");
        assert_eq!(json_path(&[key("\n")]), "$['\n']");
    }

    #[test]
    fn schemas_compile_and_pattern_is_ecma() {
        let schemas = Schemas::compile().unwrap();
        let record = crate::json::load(
            r#"{"schema":"https://w3id.org/fair-bioheaders/fhr/v0.8.0","schemaVersion":"2.1","genome":"g","version":"1",
               "masking":"not-masked\n"}"#,
            crate::yaml::YamlLimits { nodes: 100, depth: 64, scalar_bytes: 1000 },
        )
        .unwrap()
        .value
        .unwrap();
        let diagnostics = schemas.validate("fhr-2.1.json", "FHR", &record);
        assert!(
            diagnostics
                .iter()
                .any(|d| d.location.json_pointer.as_deref() == Some("/masking")),
            "{diagnostics:#?}"
        );
    }

    /// The R15 key guard and the v1.0.0 value guard share the schema
    /// `{"pattern": "\n"}` (FAIR-bioHeaders/FAIR-bioHeaders-Specification#331
    /// at 896341a). In the toolkit-parity path only the `propertyNames` one
    /// reads as a key with a line feed; the one beside `masking`'s pattern
    /// keeps Python's `not` wording.
    #[test]
    fn line_feed_guards_on_keys_and_values_read_differently() {
        use crate::value::Value;
        let schemas = Schemas::compile_files(&["fhr-3.0.json".to_owned()].into()).unwrap();
        let text = |s: &str| Value::String(s.into());
        let author = || Value::Array(vec![Value::Object(vec![("name".into(), text("A"))])]);
        let record = |masking: &str, extra: Option<(&str, &str)>| {
            let mut fields = vec![
                (
                    "schema".to_owned(),
                    text("https://w3id.org/fair-bioheaders/fhr/v1.0.0"),
                ),
                ("schemaVersion".into(), text("3.0")),
                (
                    "taxon".into(),
                    Value::Object(vec![
                        ("name".into(), text("H")),
                        ("uri".into(), text("https://identifiers.org/taxonomy:9606")),
                    ]),
                ),
                ("version".into(), text("1")),
                ("metadataAuthor".into(), author()),
                ("assemblyAuthor".into(), author()),
                ("dateCreated".into(), text("2026-12-20")),
                ("masking".into(), text(masking)),
            ];
            if let Some((key, value)) = extra {
                fields.push((key.to_owned(), text(value)));
            }
            Value::Object(fields)
        };
        let messages = |record: &Value| -> Vec<String> {
            schemas
                .python_errors("fhr-3.0.json", record)
                .expect("fhr-3.0.json is compiled")
                .into_iter()
                .filter(|e| {
                    e.message.contains("line feed") || e.message.contains("should not be valid")
                })
                .map(|e| e.message)
                .collect()
        };
        assert_eq!(
            messages(&record("soft-masked\n", None)),
            [r"'soft-masked\n' should not be valid under {'pattern': '\n'}"]
        );
        let key = messages(&record("soft-masked", Some(("x-note\n", "a"))));
        assert_eq!(key.len(), 1, "{key:?}");
        assert!(
            key[0].starts_with(r"the key 'x-note\n' contains a line feed ("),
            "{key:?}"
        );
    }

    /// specs/020 T029: of the bundled contracts, exactly the v1.0.0 majors
    /// (FHR 3.0, FHP 2.0, FHGFF3 2.0) state R4 by `pattern`, and that
    /// pattern accepts exactly what the native R4 check accepts. This
    /// inventory is the guard on the exact-string gate: a re-pinned
    /// contract whose checksum pattern text changes, or a new contract,
    /// fails here rather than silently changing the R4 reporting.
    #[test]
    fn r4_by_pattern_exactly_in_the_v100_majors() {
        for (file, bytes) in fair_bioheaders_tools_bundles::SCHEMAS {
            let schema: Json = serde_json::from_slice(bytes).unwrap();
            let expected = matches!(*file, "fhr-3.0.json" | "fhp-2.0.json" | "fhgff3-2.0.json");
            assert_eq!(super::states_r4_by_pattern(&schema), expected, "{file}");
        }
        assert!(!super::states_r4_by_pattern(&serde_json::json!({})));
        // One `checksum` without the canonical pattern is enough to keep
        // the earlier reporting (FHT 1.0: canonical parents, not its own).
        assert!(!super::states_r4_by_pattern(&serde_json::json!({
            "properties": {
                "checksum": {"pattern": super::CANONICAL_CHECKSUM_PATTERN},
                "derivedFrom": {"items": {"properties": {"checksum": {"pattern": "^[A-Za-z0-9+/]{43}=$"}}}}
            }
        })));
        // A `$ref` to the canonical class with a sibling `pattern` applies
        // both, so it does not count (review N1).
        assert!(!super::states_r4_by_pattern(&serde_json::json!({
            "definitions": {"sha2": {"pattern": super::CANONICAL_CHECKSUM_PATTERN}},
            "properties": {
                "checksum": {"$ref": "#/definitions/sha2", "pattern": "^[A-Za-z0-9+/]{43}=$"}
            }
        })));
        assert!(super::states_r4_by_pattern(&serde_json::json!({
            "definitions": {"sha2": {"pattern": super::CANONICAL_CHECKSUM_PATTERN}},
            "properties": {"checksum": {"$ref": "#/definitions/sha2"}}
        })));
        let canonical = regress::Regex::with_flags(super::CANONICAL_CHECKSUM_PATTERN, "u").unwrap();
        let good = "Z1p/siczUlN/N+lDB5Kg6vFRrztGErgLw9H4MfVfZeU=";
        let probes = [
            good.to_owned(),
            good.replace("U=", "V="),
            good.replace("U=", "+="),
            format!("{good}\n"),
            good[..43].to_owned(),
            format!("{}==", &good[..42]),
            good.replace('Z', "-"),
            "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=".to_owned(),
            "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFV=".to_owned(),
        ];
        for probe in probes {
            let by_pattern = probe.chars().count() == 44 && canonical.find(&probe).is_some();
            assert_eq!(
                by_pattern,
                crate::checksum::is_canonical_base64_digest(probe.as_bytes()),
                "{probe:?}"
            );
        }
    }

    /// specs/020 T029: under a contract that states R4 by `pattern` each
    /// non-canonical checksum is one `R4.non-canonical-checksum` and the
    /// schema's errors on that value are left out; under an earlier
    /// contract only the first is reported, beside the schema's errors.
    #[test]
    fn one_r4_per_non_canonical_checksum_under_the_canonical_pattern() {
        use crate::value::Value;
        let schemas = Schemas::compile_files(
            &[
                "fhr-3.0.json".to_owned(),
                "fhr-2.1.json".to_owned(),
                "fhp-2.0.json".to_owned(),
            ]
            .into(),
        )
        .unwrap();
        let text = |s: &str| Value::String(s.into());
        let author = || Value::Array(vec![Value::Object(vec![("name".into(), text("A"))])]);
        let good = "Z1p/siczUlN/N+lDB5Kg6vFRrztGErgLw9H4MfVfZeU=";
        let odd = "Z1p/siczUlN/N+lDB5Kg6vFRrztGErgLw9H4MfVfZeV=";
        let fhr = |schema: &str, version: &str, checksum: &str| {
            Value::Object(vec![
                ("schema".to_owned(), text(schema)),
                ("schemaVersion".into(), text(version)),
                ("genome".into(), text("G")),
                (
                    "taxon".into(),
                    Value::Object(vec![
                        ("name".into(), text("H")),
                        ("uri".into(), text("https://identifiers.org/taxonomy:9606")),
                    ]),
                ),
                ("version".into(), text("1")),
                ("metadataAuthor".into(), author()),
                ("assemblyAuthor".into(), author()),
                ("dateCreated".into(), text("2026-12-20")),
                ("masking".into(), text("not-masked")),
                ("checksum".into(), text(checksum)),
            ])
        };
        let codes = |file: &str, record: &Value| -> Vec<(String, Option<String>)> {
            schemas
                .check_record(file, "FHR", record, false)
                .into_iter()
                .map(|d| (d.code.to_owned(), d.location.json_pointer))
                .collect()
        };
        let w3id = |r: &str| format!("https://w3id.org/fair-bioheaders/fhr/{r}");
        let at = |code: &str, p: &str| (code.to_owned(), Some(p.to_owned()));
        assert!(codes("fhr-3.0.json", &fhr(&w3id("v1.0.0"), "3.0", good)).is_empty());
        for checksum in [odd, &good[..43], &format!("{good}\n"), "x"] {
            assert_eq!(
                codes("fhr-3.0.json", &fhr(&w3id("v1.0.0"), "3.0", checksum)),
                [at("R4.non-canonical-checksum", "/checksum")],
                "{checksum:?}"
            );
        }
        // A non-string checksum is the schema's alone.
        let mut number = fhr(&w3id("v1.0.0"), "3.0", good);
        if let Value::Object(fields) = &mut number {
            fields.last_mut().unwrap().1 = Value::Bool(true);
        }
        assert_eq!(
            codes("fhr-3.0.json", &number),
            [at("SCHEMA.fhr", "/checksum")]
        );
        // FHR 2.1: the 43-character pattern admits the unused bit, so R4
        // alone; a short value keeps the schema errors and R4 (unchanged).
        assert_eq!(
            codes("fhr-2.1.json", &fhr(&w3id("v0.8.0"), "2.1", odd)),
            [at("R4.non-canonical-checksum", "/checksum")]
        );
        assert_eq!(
            codes("fhr-2.1.json", &fhr(&w3id("v0.8.0"), "2.1", &good[..43])),
            [
                at("SCHEMA.fhr", "/checksum"),
                at("SCHEMA.fhr", "/checksum"),
                at("R4.non-canonical-checksum", "/checksum")
            ]
        );
        // `validate` stays the plain schema check (review M1): under FHR 3.0
        // a non-canonical checksum keeps its `pattern` error there, and no
        // R4 is added.
        let plain: Vec<_> = schemas
            .validate("fhr-3.0.json", "FHR", &fhr(&w3id("v1.0.0"), "3.0", odd))
            .into_iter()
            .map(|d| (d.code.to_owned(), d.location.json_pointer, d.message))
            .collect();
        assert_eq!(
            plain,
            [(
                "SCHEMA.fhr".to_owned(),
                Some("/checksum".to_owned()),
                format!("'{odd}' does not match '{CANONICAL_CHECKSUM_PATTERN}'")
            )]
        );
        let plain_document =
            schemas.validate_document("fhr-3.0.json", "FHR", &fhr(&w3id("v1.0.0"), "3.0", odd));
        assert_eq!(plain_document.len(), 1, "{plain_document:?}");
        assert_eq!(plain_document[0].code, "SCHEMA.fhr");
    }

    /// The errors of `check_record` at a `checksum` pointer, in emission
    /// order (not sorted).
    fn at_checksums(
        schemas: &Schemas,
        file: &str,
        header_type: &str,
        record: &crate::value::Value,
        document: bool,
    ) -> Vec<(String, String)> {
        schemas
            .check_record(file, header_type, record, document)
            .into_iter()
            .filter_map(|d| {
                let p = d.location.json_pointer?;
                p.ends_with("checksum").then(|| (d.code.to_owned(), p))
            })
            .collect()
    }

    /// specs/020 T029 (review L4): FHP 2.0 and FHGFF3 2.0 report the root
    /// and each parent once, root first, then the parents in order; FHGFF3
    /// 2.0 reaches `derivedFrom` through `properties` and through an
    /// `allOf` `if`/`then`, so the walk's de-duplication is exercised. A
    /// non-string parent checksum keeps its schema `type` error; a
    /// metadata-only document without a root checksum gets the parents' R4.
    #[test]
    fn every_non_canonical_checksum_once_root_first() {
        use crate::value::Value;
        let schemas = Schemas::compile_files(
            &[
                "fhp-2.0.json".to_owned(),
                "fhgff3-2.0.json".to_owned(),
                "fhp-1.2.json".to_owned(),
            ]
            .into(),
        )
        .unwrap();
        let text = |s: &str| Value::String(s.into());
        let good = "Z1p/siczUlN/N+lDB5Kg6vFRrztGErgLw9H4MfVfZeU=";
        let odd = "Z1p/siczUlN/N+lDB5Kg6vFRrztGErgLw9H4MfVfZeV=";
        let parent = |relationship: &str, checksum: Value| {
            Value::Object(vec![
                ("headerType".to_owned(), text("FHR")),
                ("relationship".into(), text(relationship)),
                ("checksum".into(), checksum),
            ])
        };
        let record = |root: Option<&str>, parents: Vec<Value>| {
            let mut fields = vec![("derivedFrom".to_owned(), Value::Array(parents))];
            if let Some(root) = root {
                fields.insert(0, ("checksum".to_owned(), text(root)));
            }
            Value::Object(fields)
        };
        let r4 = |p: &str| ("R4.non-canonical-checksum".to_owned(), p.to_owned());
        // FHP 2.0: root, then parents 0 and 2; parent 1 is canonical.
        let fhp = record(
            Some(odd),
            vec![
                parent("translatedFrom", text(odd)),
                parent("translatedFrom", text(good)),
                parent("translatedFrom", text(odd)),
            ],
        );
        assert_eq!(
            at_checksums(&schemas, "fhp-2.0.json", "FHP", &fhp, false),
            [
                r4("/checksum"),
                r4("/derivedFrom/0/checksum"),
                r4("/derivedFrom/2/checksum")
            ]
        );
        // FHP 1.2: unchanged, the first only (no schema error: its pattern
        // admits the unused bit).
        assert_eq!(
            at_checksums(&schemas, "fhp-1.2.json", "FHP", &fhp, false),
            [r4("/checksum")]
        );
        // FHGFF3 2.0: three checksums, each once.
        let gff3 = record(
            Some(odd),
            vec![
                parent("annotates", text(odd)),
                parent("derivedFrom", text(odd)),
            ],
        );
        assert_eq!(
            at_checksums(&schemas, "fhgff3-2.0.json", "FHGFF3", &gff3, false),
            [
                r4("/checksum"),
                r4("/derivedFrom/0/checksum"),
                r4("/derivedFrom/1/checksum")
            ]
        );
        // A non-string parent checksum between two non-canonical ones.
        let mixed = record(
            Some(good),
            vec![
                parent("translatedFrom", text(odd)),
                parent("translatedFrom", Value::Bool(true)),
                parent("translatedFrom", text(odd)),
            ],
        );
        let got = at_checksums(&schemas, "fhp-2.0.json", "FHP", &mixed, false);
        assert_eq!(
            got,
            [
                ("P1.schema".to_owned(), "/derivedFrom/1/checksum".to_owned()),
                r4("/derivedFrom/0/checksum"),
                r4("/derivedFrom/2/checksum")
            ],
            "{got:?}"
        );
        // Metadata-only document: no root checksum, no `required` error for
        // it, and the parent's R4 without its `pattern` error.
        let document = record(None, vec![parent("translatedFrom", text(odd))]);
        assert_eq!(
            at_checksums(&schemas, "fhp-2.0.json", "FHP", &document, true),
            [r4("/derivedFrom/0/checksum")]
        );
        assert!(
            schemas
                .check_record("fhp-2.0.json", "FHP", &document, true)
                .iter()
                .all(|d| !d.message.contains("'checksum' is a required property")),
        );
        // The first-only reporting stays for `check_checksums`.
        assert_eq!(
            super::check_checksums(&fhp, schemas.document("fhp-2.0.json").unwrap())
                .and_then(|d| d.location.json_pointer)
                .as_deref(),
            Some("/checksum")
        );
    }

    /// specs/020 T029: every bundled contract that carries the R15 minor
    /// gate (`propertyNames: {not: {pattern: '^x-'}}` under an `if` on
    /// `schemaVersion`) spans minors, and the v1.0.0 majors do not; a gate
    /// in a single-minor contract would read as an ordinary `not` error.
    #[test]
    fn minor_gate_only_where_the_contract_spans_minors() {
        let gate = serde_json::json!({"pattern": "^x-"});
        fn has(node: &Json, gate: &Json) -> bool {
            match node {
                Json::Object(map) => {
                    map.get("not") == Some(gate) || map.values().any(|v| has(v, gate))
                }
                Json::Array(items) => items.iter().any(|v| has(v, gate)),
                _ => false,
            }
        }
        let mut spanning = Vec::new();
        for (file, bytes) in fair_bioheaders_tools_bundles::SCHEMAS {
            let schema: Json = serde_json::from_slice(bytes).unwrap();
            assert_eq!(has(&schema, &gate), super::spans_minors(&schema), "{file}");
            if super::spans_minors(&schema) {
                spanning.push(*file);
            }
        }
        spanning.sort_unstable();
        assert_eq!(
            spanning,
            [
                "fhgff3-1.1.json",
                "fhgff3-1.2.json",
                "fhp-1.1.json",
                "fhp-1.2.json",
                "fhr-2.1.json"
            ]
        );
        // A synthetic contract with the gate, once spanning two minors and
        // once listing one.
        use crate::value::Value;
        let contract = |versions: Json| {
            serde_json::json!({
                "type": "object",
                "properties": {"schemaVersion": {"type": "string", "enum": versions}},
                "patternProperties": {"^x-[A-Za-z0-9][A-Za-z0-9_.-]*$": {}},
                "additionalProperties": false,
                "allOf": [{
                    "if": {"required": ["schemaVersion"], "properties": {"schemaVersion": {"const": "1.0"}}},
                    "then": {"propertyNames": {"not": {"pattern": "^x-"}}}
                }]
            })
        };
        let record = Value::Object(vec![
            ("schemaVersion".into(), Value::String("1.0".into())),
            ("x-note".into(), Value::String("a".into())),
        ]);
        let messages = |versions: Json| -> Vec<String> {
            let root = contract(versions);
            let schemas = Schemas {
                compiled: BTreeMap::from([(
                    "test.json".into(),
                    (Arc::new(validator_options().build(&root).unwrap()), root),
                )]),
                documents: BTreeMap::new(),
                r14_by_pattern: Default::default(),
                r4_by_pattern: Default::default(),
            };
            schemas
                .python_errors("test.json", &record)
                .unwrap()
                .into_iter()
                .map(|e| e.message)
                .collect()
        };
        let spanning = messages(serde_json::json!(["1.0", "1.1"]));
        assert_eq!(spanning.len(), 1, "{spanning:?}");
        assert!(
            spanning[0].starts_with("'x-note': extension fields (x- keys) are not allowed"),
            "{spanning:?}"
        );
        let single = messages(serde_json::json!(["1.0"]));
        assert_eq!(single.len(), 1, "{single:?}");
        assert!(!single[0].contains("extension fields"), "{single:?}");
    }
}
