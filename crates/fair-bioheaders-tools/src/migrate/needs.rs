// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The needs report (specs/020 contracts/migrate.md M7): the working record
//! checked under the target contract, each remaining error mapped by its
//! schema path (M7.1) to a reason, with suggestions, defaults and CLI
//! options. Migrate never applies a suggestion itself.

use super::pointer::{self, Pointer};
use super::{Need, NeedReason, OperationName, SuggestedOperation, Suggestion};
use crate::binding::document::{self, Signed, Sink, text};
use crate::diagnostics::Code;
use crate::engine::Engine;
use crate::report::Diagnostic;
use crate::value::{Number, NumberKind, Value};
use jsonschema::ValidationError;
use serde_json::Value as Json;

/// One mapped error before dedupe.
struct Raw {
    pointer: String,
    reason: NeedReason,
    code: &'static str,
    message: String,
    /// Facts the suggestions need.
    facts: Facts,
}

#[derive(Default, Clone)]
struct Facts {
    /// The field is not in its object's `required` (or is a list item).
    optional: bool,
    /// `parent-checksum-non-canonical`, `number-not-representable`: the
    /// computed value.
    value: Option<Value>,
    /// `author-id-name-type`: the author's `nameType`.
    name_type: Option<String>,
}

/// The needs of `record` under the bundled contract `file` (M7), in M7's
/// order with defaults and CLI options, and the warnings of the check
/// (R14 link warnings where the contract does not state R14 by `pattern`).
pub(crate) fn target_needs(
    engine: &Engine,
    file: &str,
    header_type: &str,
    record: &Value,
) -> (Vec<Need>, Vec<Diagnostic>) {
    let schemas = engine.schemas();
    let Some((validator, root)) = schemas.compiled(file) else {
        let need = Raw {
            pointer: String::new(),
            reason: NeedReason::SchemaError,
            code: "SCHEMA.evaluation-error",
            message: format!("no bundled schema {file}"),
            facts: Facts::default(),
        };
        return (
            finish(engine, root_or_null(), vec![need], record),
            Vec::new(),
        );
    };
    let mut raw: Vec<Raw> = Vec::new();
    // R4 first (M7.1 dedupe: `R4.*` before schema codes).
    let r4 = crate::schema::all_non_canonical_checksums(record, root);
    let mut r4_pointers = Vec::new();
    for d in r4 {
        let pointer = d.location.json_pointer.clone().unwrap_or_default();
        let value = Pointer::parse(&pointer)
            .and_then(|p| pointer::get(record, &p))
            .and_then(Value::as_str)
            .map(str::to_owned);
        let recoded = value.as_deref().and_then(super::recode_checksum);
        let reason = if super::is_parent_checksum(&pointer) && recoded.is_some() {
            NeedReason::ParentChecksumNonCanonical
        } else {
            NeedReason::ValueForm
        };
        raw.push(Raw {
            pointer: pointer.clone(),
            reason,
            code: d.code,
            message: d.message,
            facts: Facts {
                optional: false,
                value: recoded.map(Value::String),
                name_type: None,
            },
        });
        r4_pointers.push(pointer);
    }
    let instance = record.to_json();
    // Where memory only grows (Wasm), the call arms room for its checks
    // (`combine::room::SchemaRoom`), as the engine's own record check does:
    // the room for checking this record, and more when it fails its
    // schema. When it does not fit the check is skipped, and
    // `migrate_record` returns the call's out-of-memory error (M12).
    let fits = !crate::combine::room::schema_skipped()
        && crate::combine::room::schema_fits(|| Some(crate::combine::check_room(record)))
        && crate::combine::room::schema_fits(|| {
            (!validator.is_valid(&instance)).then(|| {
                let (nodes, text) = crate::schema::checked_size(root, record);
                crate::combine::schema_room(nodes, text).saturating_add(quoted_room(record))
            })
        });
    if !fits {
        return (Vec::new(), Vec::new());
    }
    for error in validator.iter_errors(&instance) {
        classify(&error, root, header_type, record, &r4_pointers, &mut raw);
    }
    numbers(record, &mut String::new(), &mut raw);
    let warnings =
        crate::family::link_warnings_under(record, root, schemas.states_r14_by_pattern(file));
    (finish(engine, root, raw, record), warnings)
}

/// The room for the needs of a record that fails its schema, besides its
/// check's: each quotes a value as Python's `repr` does, up to six times its
/// length, and holds it in the validator's error (a message that grows), the
/// need's message twice and its diagnostic's. The record may hold edited
/// values, which the source's own room does not cover.
fn quoted_room(value: &Value) -> usize {
    let text = |s: &str| crate::yaml::py_repr_len(s).saturating_mul(6);
    match value {
        Value::String(s) => text(s),
        Value::Array(items) => items
            .iter()
            .fold(0, |sum, item| sum.saturating_add(quoted_room(item))),
        Value::Object(items) => items.iter().fold(0, |sum, (key, item)| {
            sum.saturating_add(text(key))
                .saturating_add(quoted_room(item))
        }),
        Value::Number(n) => n.text_bytes_bound().saturating_mul(6),
        Value::Null | Value::Bool(_) => 0,
    }
}

fn root_or_null() -> &'static Json {
    static NULL: Json = Json::Null;
    &NULL
}

/// The schema nodes along a keyword location, `$ref` resolved.
struct Walk<'a> {
    /// `(segment, node reached)`, the root first with segment "".
    steps: Vec<(String, Option<&'a Json>)>,
}

impl<'a> Walk<'a> {
    fn new(root: &'a Json, schema_path: &str) -> Walk<'a> {
        let mut steps = vec![(String::new(), Some(root))];
        let mut at = Some(root);
        for raw in schema_path.split('/').skip(1) {
            let segment = raw.replace("~1", "/").replace("~0", "~");
            at = at.and_then(|node| {
                if segment == "$ref" {
                    node.get("$ref")
                        .and_then(Json::as_str)
                        .and_then(|r| r.strip_prefix('#'))
                        .and_then(|p| root.pointer(p))
                } else {
                    match node {
                        Json::Object(map) => map.get(&segment),
                        Json::Array(items) => {
                            segment.parse::<usize>().ok().and_then(|i| items.get(i))
                        }
                        _ => None,
                    }
                }
            });
            steps.push((segment, at));
        }
        Walk { steps }
    }

    fn keyword(&self) -> &str {
        self.steps.last().map_or("", |(s, _)| s.as_str())
    }

    /// The schema of the failing keyword's value (the node holding the
    /// keyword).
    fn node(&self) -> Option<&'a Json> {
        let n = self.steps.len();
        (n >= 2).then(|| self.steps[n - 2].1).flatten()
    }

    /// The names under `properties`, in order.
    fn chain(&self) -> Vec<&str> {
        let mut out = Vec::new();
        for pair in self.steps.windows(2) {
            if pair[0].0 == "properties" {
                out.push(pair[1].0.as_str());
            }
        }
        out
    }

    /// The last property's name, whether `items` follows it, and the
    /// object schema that holds it (for `required`).
    fn last_property(&self) -> Option<(&str, bool, Option<&'a Json>)> {
        let at = self
            .steps
            .iter()
            .rposition(|(segment, _)| segment == "properties")?;
        let name = self.steps.get(at + 1)?.0.as_str();
        let item = self.steps[at + 2..].iter().any(|(s, _)| s == "items");
        let holder = at.checked_sub(1).and_then(|i| self.steps[i].1);
        Some((name, item, holder))
    }

    fn in_then(&self) -> bool {
        self.steps.iter().any(|(s, _)| s == "then")
    }
}

fn required_in(holder: Option<&Json>, name: &str) -> bool {
    holder
        .and_then(|h| h.get("required"))
        .and_then(Json::as_array)
        .is_some_and(|r| r.iter().any(|v| v.as_str() == Some(name)))
}

fn type_matches(schema: &Json, instance: &Json) -> bool {
    let is = |t: &str| match t {
        "string" => instance.is_string(),
        "array" => instance.is_array(),
        "object" => instance.is_object(),
        "boolean" => instance.is_boolean(),
        "null" => instance.is_null(),
        "number" => instance.is_number(),
        "integer" => instance
            .as_number()
            .is_some_and(|n| n.is_i64() || n.is_u64()),
        _ => false,
    };
    match schema.get("type") {
        Some(Json::String(t)) => is(t),
        Some(Json::Array(ts)) => ts.iter().filter_map(Json::as_str).any(is),
        _ => false,
    }
}

/// M7.1: map one validator error (descending a failed `anyOf` into the
/// branch whose `type` matches the instance).
fn classify(
    error: &ValidationError<'_>,
    root: &Json,
    header_type: &str,
    record: &Value,
    r4_pointers: &[String],
    out: &mut Vec<Raw>,
) {
    use jsonschema::error::ValidationErrorKind as K;
    let pointer = error.instance_path().as_str().to_owned();
    let walk = Walk::new(root, error.schema_path().as_str());
    if let K::AnyOf { context } = error.kind() {
        let branches = walk
            .steps
            .last()
            .and_then(|(_, node)| *node)
            .and_then(Json::as_array);
        let chosen = branches.and_then(|branches| {
            branches
                .iter()
                .position(|branch| type_matches(branch, error.instance()))
        });
        match chosen.and_then(|i| context.get(i)) {
            Some(leaves) if !leaves.is_empty() => {
                for leaf in leaves {
                    classify(leaf, root, header_type, record, r4_pointers, out);
                }
            }
            _ => {
                let d = crate::schema::describe(error, header_type, root, record);
                out.push(Raw {
                    pointer,
                    reason: NeedReason::SchemaError,
                    code: d.code,
                    message: d.message,
                    facts: Facts::default(),
                });
            }
        }
        return;
    }
    let d = crate::schema::describe(error, header_type, root, record);
    let keyword = walk.keyword();
    let chain = walk.chain();
    let property = walk.last_property();
    let push = |out: &mut Vec<Raw>, pointer: String, reason: NeedReason, facts: Facts| {
        out.push(Raw {
            pointer,
            reason,
            code: d.code,
            message: d.message.clone(),
            facts,
        });
    };
    if let K::Required { property: missing } = error.kind() {
        let name = missing.as_str().unwrap_or_default();
        let child = pointer::child(&pointer, name);
        let reason = match (chain.last().copied(), name) {
            (Some("taxon"), "uri") => NeedReason::TaxonUriMissing,
            (Some("metadataAuthor" | "assemblyAuthor"), "name") => NeedReason::AuthorNameMissing,
            _ => NeedReason::SchemaError,
        };
        push(out, child, reason, Facts::default());
        return;
    }
    if keyword == "minItems"
        && matches!(
            chain.last().copied(),
            Some("metadataAuthor" | "assemblyAuthor")
        )
    {
        push(out, pointer, NeedReason::EmptyAuthorList, Facts::default());
        return;
    }
    let Some(text) = error.instance().as_str() else {
        push(out, pointer, NeedReason::SchemaError, Facts::default());
        return;
    };
    if !matches!(
        keyword,
        "minLength" | "maxLength" | "pattern" | "not" | "format"
    ) {
        push(out, pointer, NeedReason::SchemaError, Facts::default());
        return;
    }
    // The pattern, `minLength` and `maxLength` errors on a non-canonical
    // checksum are its R4 need (as the engine's report drops them).
    if r4_pointers.contains(&pointer) && matches!(keyword, "pattern" | "minLength" | "maxLength") {
        return;
    }
    let (name, item, holder) = property.unwrap_or(("", false, None));
    let item = item
        && pointer
            .rsplit('/')
            .next()
            .and_then(pointer::index)
            .is_some();
    let facts = Facts {
        optional: item || !required_in(holder, name),
        value: None,
        name_type: None,
    };
    let node = walk.node();
    let link = node.and_then(|n| n.get("format")).and_then(Json::as_str) == Some("uri");
    let reason = if chain == ["schema"] && header_type == "FHR" {
        NeedReason::SchemaNotFairBioheaders
    } else if crate::text::is_blank(text) && matches!(keyword, "minLength" | "pattern") {
        if item {
            NeedReason::BlankItem
        } else {
            NeedReason::BlankValue
        }
    } else if item && name == "identifier" && identifier_blank_suffix(text) {
        NeedReason::BlankItem
    } else if chain.ends_with(&["taxon", "uri"]) {
        NeedReason::TaxonUriForm
    } else if walk.in_then() && name == "uri" {
        let author = Pointer::parse(&pointer).and_then(|p| {
            let mut tokens = p.tokens().to_vec();
            tokens.pop();
            pointer::get(record, &Pointer::from_tokens(tokens)).cloned()
        });
        let name_type = author
            .as_ref()
            .and_then(|a| a.get("nameType"))
            .and_then(Value::as_str)
            .map(str::to_owned);
        push(
            out,
            pointer,
            NeedReason::AuthorIdNameType,
            Facts { name_type, ..facts },
        );
        return;
    } else if link {
        NeedReason::LinkForm
    } else if matches!(keyword, "pattern" | "not") {
        NeedReason::ValueForm
    } else {
        NeedReason::SchemaError
    };
    push(out, pointer, reason, facts);
}

/// An `identifier` item blank after its `prefix:` (M7.1 `blank-item`).
fn identifier_blank_suffix(text: &str) -> bool {
    match text.split_once(':') {
        Some((prefix, rest)) => {
            !prefix.is_empty()
                && prefix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                && crate::text::is_blank(rest)
        }
        None => false,
    }
}

/// M5.2: every decimal whose written form reads back as another number.
fn numbers(value: &Value, path: &mut String, out: &mut Vec<Raw>) {
    match value {
        Value::Number(n) if n.kind() == NumberKind::Decimal => {
            let written = crate::serialize::number_text(n, crate::serialize::NumberFormat::Json)
                .ok()
                .and_then(|text| Number::parse_json(&text).ok());
            let same = written
                .as_ref()
                .is_some_and(|w| w.canonical() == n.canonical());
            if !same {
                let message = match &written {
                    Some(w) => format!(
                        "the decimal {} would be written as {} (binary64), which is another number",
                        n.lexeme(),
                        if w.is_negative_zero() {
                            "-0.0".to_owned()
                        } else {
                            w.canonical()
                        }
                    ),
                    None => format!(
                        "the decimal {} is outside binary64 and cannot be written",
                        n.lexeme()
                    ),
                };
                out.push(Raw {
                    pointer: path.clone(),
                    reason: NeedReason::NumberNotRepresentable,
                    code: crate::diagnostics::entry(Code::MigrateNeedsInput).code,
                    message,
                    facts: Facts {
                        value: written.map(Value::Number),
                        ..Facts::default()
                    },
                });
            }
        }
        Value::Array(items) => {
            for (i, item) in items.iter().enumerate() {
                let len = path.len();
                path.push('/');
                path.push_str(&i.to_string());
                numbers(item, path, out);
                path.truncate(len);
            }
        }
        Value::Object(items) => {
            for (key, item) in items {
                let len = path.len();
                path.push('/');
                path.push_str(&pointer::escape(key));
                numbers(item, path, out);
                path.truncate(len);
            }
        }
        _ => {}
    }
}

fn op(
    op: OperationName,
    path: &str,
    value: Option<Value>,
    hint: Option<&str>,
) -> SuggestedOperation {
    SuggestedOperation {
        op,
        path: path.to_owned(),
        value,
        value_hint: hint.map(str::to_owned),
    }
}

fn alt(operations: Vec<SuggestedOperation>, lossy: bool, review: bool) -> Suggestion {
    let mechanical = operations
        .iter()
        .all(|o| o.op == OperationName::Remove || o.value.is_some());
    Suggestion {
        operations,
        mechanical,
        lossy,
        review,
    }
}

const NON_BLANK: &str = "a non-blank value";
const LINK: &str = "a link in printable ASCII with an accepted scheme (http, https or ftp with //, or urn:, doi: or \
                    info:): percent-encode other characters and write the host in punycode";
const TAXON: &str = "an accepted taxon URL, e.g. https://identifiers.org/taxonomy:<taxid> (also \
                     http(s)://purl.obolibrary.org/obo/NCBITaxon_<taxid>, \
                     https://www.ncbi.nlm.nih.gov/datasets/taxonomy/<taxid>/, \
                     https://www.ncbi.nlm.nih.gov/Taxonomy/Browser/wwwtax.cgi?id=<taxid>, or an ITIS TSN as \
                     https://www.itis.gov/servlet/SingleRpt/SingleRpt?search_topic=TSN&search_value=<TSN>); \
                     the taxid has no leading zero";

/// The alternatives of one need (M7.1 table), the first being the default.
fn suggestions(engine: &Engine, root: &Json, raw: &Raw, record: &Value) -> Vec<Suggestion> {
    use NeedReason as R;
    use OperationName::{Add, Remove, Replace};
    let p = raw.pointer.as_str();
    let f = &raw.facts;
    match raw.reason {
        R::BlankValue => {
            let mut out = vec![alt(
                vec![op(Replace, p, None, Some(NON_BLANK))],
                false,
                true,
            )];
            if f.optional {
                out.push(alt(vec![op(Remove, p, None, None)], false, false));
            }
            out
        }
        R::BlankItem => vec![
            alt(vec![op(Remove, p, None, None)], false, false),
            alt(vec![op(Replace, p, None, Some(NON_BLANK))], false, true),
        ],
        R::ValueForm => {
            let mut out = vec![alt(
                vec![op(
                    Replace,
                    p,
                    None,
                    Some("a value of the form the target contract accepts"),
                )],
                true,
                true,
            )];
            if f.optional {
                out.push(alt(vec![op(Remove, p, None, None)], true, false));
            }
            out
        }
        R::EmptyAuthorList => vec![alt(
            vec![op(
                Add,
                &format!("{p}/-"),
                None,
                Some("an author object with a non-blank name, e.g. {\"name\": \"A. Person\"}"),
            )],
            false,
            true,
        )],
        R::AuthorNameMissing => vec![alt(
            vec![op(Add, p, None, Some("the author's name"))],
            false,
            true,
        )],
        R::TaxonUriMissing => vec![alt(vec![op(Add, p, None, Some(TAXON))], false, true)],
        R::TaxonUriForm => vec![alt(vec![op(Replace, p, None, Some(TAXON))], true, true)],
        R::AuthorIdNameType => {
            let (hint, other) = match f.name_type.as_deref() {
                Some("Organizational") => (
                    "the organization's ROR identifier, https://ror.org/<id>",
                    "Personal",
                ),
                _ => (
                    "the person's ORCID iD, https://orcid.org/<id>",
                    "Organizational",
                ),
            };
            let author = p.rsplit_once('/').map_or("", |(a, _)| a);
            vec![
                alt(vec![op(Replace, p, None, Some(hint))], true, true),
                alt(vec![op(Remove, p, None, None)], true, false),
                alt(
                    vec![op(
                        Replace,
                        &format!("{author}/nameType"),
                        Some(Value::String(other.to_owned())),
                        None,
                    )],
                    true,
                    true,
                ),
            ]
        }
        R::LinkForm => {
            let mut out = vec![alt(vec![op(Replace, p, None, Some(LINK))], true, true)];
            if f.optional {
                out.push(alt(vec![op(Remove, p, None, None)], true, false));
            }
            out
        }
        R::SchemaNotFairBioheaders => {
            let url = Value::String(super::w3id("FHR", &target_release_of(engine)));
            let old = pointer::get(record, &Pointer::parse(p).expect("a pointer")).cloned();
            let mut out = Vec::new();
            if let Some(Value::String(old)) = &old {
                if related_link_accepts(root, old) {
                    let keep = match record.get("relatedLink") {
                        Some(Value::Array(_)) => Some(op(
                            Add,
                            "/relatedLink/-",
                            Some(Value::String(old.clone())),
                            None,
                        )),
                        None => Some(op(
                            Add,
                            "/relatedLink",
                            Some(Value::Array(vec![Value::String(old.clone())])),
                            None,
                        )),
                        Some(_) => None,
                    };
                    if let Some(keep) = keep {
                        out.push(alt(
                            vec![keep, op(Replace, p, Some(url.clone()), None)],
                            false,
                            false,
                        ));
                    }
                }
            }
            out.push(alt(vec![op(Replace, p, Some(url), None)], true, false));
            out
        }
        R::ParentChecksumNonCanonical => match &f.value {
            Some(v) => vec![alt(
                vec![op(Replace, p, Some(v.clone()), None)],
                false,
                true,
            )],
            None => Vec::new(),
        },
        R::NumberNotRepresentable => match &f.value {
            Some(v) => vec![alt(
                vec![op(Replace, p, Some(v.clone()), None)],
                true,
                false,
            )],
            None => Vec::new(),
        },
        R::SchemaError => Vec::new(),
    }
}

fn target_release_of(engine: &Engine) -> String {
    super::target_release(engine, "FHR").map_or_else(|| "v1.0.0".to_owned(), |(r, _)| r)
}

/// Whether `value` passes the target's `relatedLink` item schema (its
/// pattern and `format`), so alternative (a) cannot create a new need.
fn related_link_accepts(root: &Json, value: &str) -> bool {
    let Some(items) = root.pointer("/properties/relatedLink/items") else {
        return false;
    };
    crate::schema::validator_options()
        .build(items)
        .is_ok_and(|v| v.is_valid(&Json::String(value.to_owned())))
}

/// A placeholder the CLI form shows for a `value_hint`.
fn placeholder(reason: NeedReason) -> &'static str {
    match reason {
        NeedReason::TaxonUriMissing | NeedReason::TaxonUriForm => "<taxon URL>",
        NeedReason::AuthorNameMissing => "<author name>",
        NeedReason::AuthorIdNameType => "<ORCID iD or ROR identifier>",
        NeedReason::LinkForm => "<link>",
        _ => "<value>",
    }
}

/// Quote `text` for a POSIX shell when it holds anything but safe
/// characters.
fn shell(text: &str) -> String {
    let safe = !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"_-./:=@%+,".contains(&b));
    if safe {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', "'\\''"))
    }
}

/// The operations of one alternative as a `--patch` document, each value as
/// the report states it (a decimal `-0.0` keeps its sign).
struct Patch<'a>(NeedReason, &'a [SuggestedOperation]);

impl document::Walk for Patch<'_> {
    fn walk<S: Sink>(&self, sink: &mut S) -> Result<(), S::Error> {
        sink.begin_array()?;
        for o in self.1 {
            sink.begin_object()?;
            sink.key("op")?;
            sink.string(o.op.as_str())?;
            sink.key("path")?;
            sink.string(&o.path)?;
            if o.op != OperationName::Remove {
                sink.key("value")?;
                match &o.value {
                    Some(value) => document::Walk::walk(&Signed(value), sink)?,
                    None => sink.string(placeholder(self.0))?,
                }
            }
            sink.end_object()?;
        }
        sink.end_array()
    }
}

/// The `bioheaders migrate` options of one alternative (M6.4, M7 `cli`).
/// A pointer that holds `=` cannot be named by `--set` or `--set-json`,
/// which split at the first `=` (M6.4): such an alternative is given as a
/// `--patch` document instead.
fn cli(reason: NeedReason, suggestion: &Suggestion) -> String {
    if suggestion
        .operations
        .iter()
        .any(|o| o.op != OperationName::Remove && o.path.contains('='))
    {
        return format!(
            "--patch FILE (FILE holding {}: --set cannot name a pointer that holds \"=\")",
            text(&Patch(reason, &suggestion.operations))
        );
    }
    let parts: Vec<String> = suggestion
        .operations
        .iter()
        .map(|o| {
            let path = shell(&o.path);
            let append = o.path.ends_with("/-");
            match (o.op, &o.value, &o.value_hint) {
                (OperationName::Remove, _, _) => format!("--remove {path}"),
                (_, Some(Value::String(s)), _) if !append => format!("--set {path}={}", shell(s)),
                (_, Some(v), _) => format!("--set-json {path}={}", shell(&text(&Signed(v)))),
                (_, None, _) if reason == NeedReason::EmptyAuthorList => {
                    format!("--set-json {path}='{{\"name\":\"<author name>\"}}'")
                }
                (_, None, _) => format!("--set {path}={}", placeholder(reason)),
            }
        })
        .collect();
    parts.join(" ")
}

/// M7 order: by pointer, token by token (names by code point, array
/// indices by number, highest first), then by reason.
fn order(a: &Need, b: &Need) -> std::cmp::Ordering {
    let ta = Pointer::parse(&a.pointer)
        .map(|p| p.tokens().to_vec())
        .unwrap_or_default();
    let tb = Pointer::parse(&b.pointer)
        .map(|p| p.tokens().to_vec())
        .unwrap_or_default();
    for (x, y) in ta.iter().zip(&tb) {
        let o = match (pointer::index(x), pointer::index(y)) {
            (Some(i), Some(j)) => j.cmp(&i),
            _ => x.cmp(y),
        };
        if o != std::cmp::Ordering::Equal {
            return o;
        }
    }
    ta.len()
        .cmp(&tb.len())
        .then_with(|| a.reason.as_str().cmp(b.reason.as_str()))
}

/// Dedupe by (pointer, reason), build the suggestions, order, and assign
/// defaults (M7).
///
/// A blank value is one need, `blank-value` or `blank-item`: a `value-form`
/// or `link-form` at the same pointer (a `not` or `format` keyword on the
/// same blank string; `link-form` is `value-form` for a link field) is the
/// same problem and is dropped (T054a item 17, David 2026-12-23; review
/// thread #380, needs.rs:360).
fn finish(engine: &Engine, root: &Json, raw: Vec<Raw>, record: &Value) -> Vec<Need> {
    let blank: std::collections::HashSet<String> = raw
        .iter()
        .filter(|r| matches!(r.reason, NeedReason::BlankValue | NeedReason::BlankItem))
        .map(|r| r.pointer.clone())
        .collect();
    let mut needs: Vec<Need> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for r in raw {
        if matches!(r.reason, NeedReason::ValueForm | NeedReason::LinkForm)
            && blank.contains(&r.pointer)
        {
            continue;
        }
        if !seen.insert((r.pointer.clone(), r.reason)) {
            continue;
        }
        let suggestions = suggestions(engine, root, &r, record);
        let cli = suggestions.iter().map(|s| cli(r.reason, s)).collect();
        needs.push(Need {
            pointer: r.pointer,
            reason: r.reason,
            code: r.code,
            message: r.message,
            suggestions,
            default: None,
            cli,
        });
    }
    needs.sort_by(order);
    assign_defaults(&mut needs);
    needs
}

/// Defaults (M7): at most one per pointer; none where an earlier default
/// touches the pointer or an ancestor of it (writes or removes it).
pub(super) fn assign_defaults(needs: &mut [Need]) {
    let mut touched: Vec<Pointer> = Vec::new();
    for need in needs.iter_mut() {
        if need.suggestions.is_empty() {
            continue;
        }
        let Some(at) = Pointer::parse(&need.pointer) else {
            continue;
        };
        if touched.iter().any(|t| t.covers(&at)) {
            continue;
        }
        need.default = Some(0);
        for o in &need.suggestions[0].operations {
            if let Some(p) = Pointer::parse(&o.path) {
                touched.push(p);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn suggestion(op: OperationName, path: &str, value: Option<Value>) -> Suggestion {
        alt(
            vec![SuggestedOperation {
                op,
                path: path.into(),
                value,
                value_hint: None,
            }],
            false,
            false,
        )
    }

    #[test]
    fn shell_quotes_what_a_posix_shell_would_split_or_expand() {
        assert_eq!(shell("/taxon/uri"), "/taxon/uri");
        assert_eq!(shell("a b"), "'a b'");
        assert_eq!(shell("it's"), "'it'\\''s'");
        assert_eq!(shell("$HOME"), "'$HOME'");
        assert_eq!(shell(""), "''");
        let s = suggestion(
            OperationName::Replace,
            "/genome",
            Some(Value::String("A. Person's genome".into())),
        );
        assert_eq!(
            cli(NeedReason::BlankValue, &s),
            "--set /genome='A. Person'\\''s genome'"
        );
        let s = suggestion(OperationName::Remove, "/my key/0", None);
        assert_eq!(cli(NeedReason::BlankItem, &s), "--remove '/my key/0'");
    }

    #[test]
    fn a_pointer_with_an_equals_sign_is_given_as_a_patch() {
        let s = suggestion(
            OperationName::Replace,
            "/x-a=b",
            Some(Value::String("v".into())),
        );
        let line = cli(NeedReason::ValueForm, &s);
        assert!(line.starts_with("--patch FILE"), "{line}");
        assert!(line.contains(r#""path":"/x-a=b""#), "{line}");
        // `--remove` takes the whole argument: an `=` is fine there.
        let s = suggestion(OperationName::Remove, "/x-a=b", None);
        assert_eq!(cli(NeedReason::ValueForm, &s), "--remove /x-a=b");
    }

    /// `-1e-400` is written `-0.0`: its message and suggested value agree.
    #[test]
    fn a_negative_number_that_underflows_is_said_to_be_written_as_negative_zero() {
        for (lexeme, written) in [("-1e-400", "-0.0"), ("1e-400", "0")] {
            let value = Value::Number(Number::parse_decimal(lexeme).unwrap());
            let mut out = Vec::new();
            numbers(&value, &mut "/x-n".to_owned(), &mut out);
            assert_eq!(out.len(), 1);
            assert!(
                out[0].message.contains(&format!(
                    "{lexeme} would be written as {written} (binary64)"
                )),
                "{}",
                out[0].message
            );
            let s = suggestion(OperationName::Replace, "/x-n", out[0].facts.value.clone());
            let sign = if written == "0" { "" } else { "-" };
            assert_eq!(cli(out[0].reason, &s), format!("--set-json /x-n={sign}0.0"));
        }
    }

    /// A suggested command states a decimal `-0.0` as the report and the
    /// output do, however deep it is, in both forms.
    #[test]
    fn a_suggested_command_keeps_the_sign_of_a_negative_zero() {
        let number = |lexeme: &str| Value::Number(Number::parse_decimal(lexeme).unwrap());
        let zeros = || {
            Some(Value::Object(vec![(
                "n".into(),
                Value::Array(vec![number("-0.0"), number("0.0"), number("-0.00e5")]),
            )]))
        };
        let s = suggestion(OperationName::Replace, "/x-n", zeros());
        assert_eq!(
            cli(NeedReason::ValueForm, &s),
            r#"--set-json /x-n='{"n":[-0.0,0.0,-0.0]}'"#
        );
        let s = suggestion(OperationName::Replace, "/x-a=b", zeros());
        assert_eq!(
            cli(NeedReason::ValueForm, &s),
            "--patch FILE (FILE holding \
             [{\"op\":\"replace\",\"path\":\"/x-a=b\",\"value\":{\"n\":[-0.0,0.0,-0.0]}}]: \
             --set cannot name a pointer that holds \"=\")"
        );
    }
}
