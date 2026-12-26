// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! P8 unit tests (specs/020 contracts/migrate.md M14.1). The record
//! transform is driven by the engine's own reports of metadata documents
//! (`Validate`) and of FASTA files stamped by `combine` (`Verify`).

use super::*;
use crate::engine::{EngineBuilder, Operation};
use crate::value::Number;

pub(super) const RAW_MAIN: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json";
pub(super) const TARGET: &str = "https://w3id.org/fair-bioheaders/fhr/v1.0.0";
pub(super) const ROOT: &str = "caPY59m/5GoHrL9jOutg0Il2fM0uDvhKgWBB6iWE6aE=";
pub(super) const A: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const C: &str = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCA=";
/// Non-canonical: the 43rd character has non-zero unused bits.
const B_NON: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=";
/// The canonical encoding of the same digest.
const B_CANON: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBA=";

pub(super) fn engine() -> Engine {
    Engine::new().unwrap()
}

pub(super) fn json(text: &str) -> Value {
    crate::json::load(
        text,
        crate::yaml::YamlLimits {
            nodes: 100_000,
            depth: 100,
            scalar_bytes: 1 << 20,
        },
    )
    .unwrap()
    .value
    .unwrap()
}

pub(super) fn s(text: &str) -> Value {
    Value::String(text.to_owned())
}

pub(super) fn fhr21() -> Value {
    json(&format!(
        r#"{{"schema": "{RAW_MAIN}", "schemaVersion": "2.1", "genome": "Synthetic genome",
            "taxon": {{"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"}},
            "version": "1.0.0", "metadataAuthor": [{{"name": "A. Person"}}],
            "assemblyAuthor": [{{"name": "A. Person"}}], "dateCreated": "2026-12-20",
            "masking": "not-masked", "checksum": "{ROOT}"}}"#
    ))
}

pub(super) fn fhp(version: &str, schema: &str, parents: &[&str]) -> Value {
    let parents: Vec<String> = parents
        .iter()
        .map(|c| {
            format!(
                r#"{{"headerType": "FHR", "checksum": "{c}", "relationship": "translatedFrom"}}"#
            )
        })
        .collect();
    json(&format!(
        r#"{{"schema": "{schema}", "schemaVersion": "{version}", "proteome": "Synthetic proteins",
            "sourceType": "predicted",
            "taxon": {{"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"}},
            "version": "1.0.0", "metadataAuthor": [{{"name": "A. Person"}}], "dateCreated": "2026-12-20",
            "derivedFrom": [{}], "checksum": "{ROOT}"}}"#,
        parents.join(",")
    ))
}

pub(super) fn fhp12(parents: &[&str]) -> Value {
    fhp(
        "1.2",
        "https://w3id.org/fair-bioheaders/fhp/v0.8.0",
        parents,
    )
}

pub(super) fn fhgff3_12() -> Value {
    json(&format!(
        r#"{{"schema": "https://w3id.org/fair-bioheaders/fhgff3/v0.8.0", "schemaVersion": "1.2",
            "annotation": "Synthetic annotation",
            "taxon": {{"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"}},
            "version": "1.0.0", "metadataAuthor": [{{"name": "A. Person"}}], "dateCreated": "2026-12-20",
            "derivedFrom": [{{"headerType": "FHR", "checksum": "{A}", "relationship": "annotates"}}],
            "checksum": "{ROOT}"}}"#
    ))
}

pub(super) fn fhr30() -> Value {
    let mut record = fhr21();
    set(&mut record, "/schema", s(TARGET));
    set(&mut record, "/schemaVersion", s("3.0"));
    record
}

pub(super) fn fht10(parent: &str) -> Value {
    json(&format!(
        r#"{{"schema": "https://w3id.org/fair-bioheaders/fht/v0.7.0", "schemaVersion": "1.0",
            "transcriptome": "Synthetic transcripts", "assemblyType": "de novo",
            "taxon": {{"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"}},
            "version": "1.0.0", "metadataAuthor": [{{"name": "A. Person"}}], "dateCreated": "2026-12-20",
            "derivedFrom": [{{"headerType": "FHT", "checksum": "{parent}", "relationship": "filteredFrom"}}],
            "checksum": "{ROOT}"}}"#
    ))
}

pub(super) fn set(record: &mut Value, pointer: &str, value: Value) {
    let path = Pointer::parse(pointer).unwrap();
    let unlimited = YamlLimits {
        nodes: u64::MAX,
        depth: u64::MAX,
        scalar_bytes: u64::MAX,
    };
    let mut budget = limits::Budget::new(record, false, unlimited).unwrap();
    pointer::apply_edits(record, &[Edit::Set { path, value }], &mut budget).unwrap();
}

/// Options holding values deeper than the stack allows: dropped (also
/// while a failed assertion unwinds) without recursion.
struct DeepOptions(MigrateOptions);

impl DeepOptions {
    fn dismantle_operations(&mut self) {
        for operation in self.0.operations.drain(..) {
            match operation {
                PatchOperation::Add { value, .. }
                | PatchOperation::Replace { value, .. }
                | PatchOperation::Test { value, .. } => dismantle(value),
                _ => {}
            }
        }
    }
}

impl Drop for DeepOptions {
    fn drop(&mut self) {
        self.dismantle_operations();
        for edit in self.0.edits.drain(..) {
            if let Edit::Set { value, .. } = edit {
                dismantle(value);
            }
        }
    }
}

/// A value deeper than the stack allows, dismantled on drop.
pub(crate) struct Deep(pub(crate) Value);

impl Drop for Deep {
    fn drop(&mut self) {
        dismantle(std::mem::replace(&mut self.0, Value::Null));
    }
}

/// Drop `value` without recursion (a value deeper than the stack allows).
pub(crate) fn dismantle(value: Value) {
    let mut stack = vec![value];
    while let Some(value) = stack.pop() {
        match value {
            Value::Array(items) => stack.extend(items),
            Value::Object(items) => stack.extend(items.into_iter().map(|(_, v)| v)),
            _ => {}
        }
    }
}

pub(super) fn get<'a>(record: &'a Value, pointer: &str) -> Option<&'a Value> {
    pointer::get(record, &Pointer::parse(pointer).unwrap())
}

/// The engine's report of `record` as a metadata JSON document.
fn metadata(engine: &Engine, record: &Value) -> Report {
    let text = record.to_json().to_string();
    engine
        .verify_bytes(
            Operation::Validate,
            Container::MetadataJson,
            text.as_bytes(),
        )
        .unwrap()
}

/// `record` stamped onto a FASTA file by combine, and its `Verify` report.
fn fasta_bytes(engine: &Engine, record: &Value) -> Vec<u8> {
    engine
        .combine_value(record, b">c1\nACGT\n", Container::Fasta)
        .unwrap()
        .output
}

fn fasta(engine: &Engine, record: &Value) -> Report {
    verify(engine, &fasta_bytes(engine, record))
}

fn verify(engine: &Engine, bytes: &[u8]) -> Report {
    engine
        .verify_bytes(Operation::Verify, Container::Fasta, bytes)
        .unwrap()
}

fn run(
    engine: &Engine,
    report: &Report,
    options: &MigrateOptions,
) -> Result<Migration, MigrateError> {
    let prepared = prepare(engine, options, &mut every_step)?;
    migrate_record(engine, &prepared, options, report)
}

fn ok(engine: &Engine, report: &Report, options: &MigrateOptions) -> Migration {
    run(engine, report, options).unwrap()
}

fn usage(r: Result<Migration, MigrateError>) -> UsageCode {
    match r {
        Err(e) => e.usage_code().unwrap_or_else(|| panic!("{e:?}")),
        Ok(m) => panic!("expected a usage error, got {:?}", m.status),
    }
}

pub(super) fn with_ops(patch: &str) -> MigrateOptions {
    MigrateOptions {
        operations: parse_patch_value(&json(patch)).unwrap(),
        ..MigrateOptions::default()
    }
}

pub(super) fn with_edits(edits: Vec<Edit>) -> MigrateOptions {
    MigrateOptions {
        edits,
        ..MigrateOptions::default()
    }
}

fn with_ledger(entries: &[(&str, &str)]) -> MigrateOptions {
    let mut ledger = Ledger::new();
    for (old, new) in entries {
        ledger
            .insert(LedgerEntry::new(
                Some("parent.fa".into()),
                "FHR",
                *old,
                *new,
            ))
            .unwrap();
    }
    MigrateOptions {
        ledger: vec![LedgerSource::new("ledger.json", ledger.to_json())],
        ..MigrateOptions::default()
    }
}

pub(super) fn kinds(m: &Migration) -> Vec<&'static str> {
    m.changes.iter().map(|c| c.kind.as_str()).collect()
}

pub(super) fn codes(list: &[Diagnostic]) -> Vec<&'static str> {
    list.iter().map(|d| d.code).collect()
}

pub(super) fn needs(m: &Migration) -> Vec<(String, &'static str)> {
    m.needs
        .iter()
        .map(|n| (n.pointer.clone(), n.reason.as_str()))
        .collect()
}

fn need<'a>(m: &'a Migration, pointer: &str, reason: NeedReason) -> &'a Need {
    m.needs
        .iter()
        .find(|n| n.pointer == pointer && n.reason == reason)
        .unwrap_or_else(|| panic!("no {reason} at {pointer}: {:?}", needs(m)))
}

/// The default of every need, in order, each `value_hint` filled with
/// `fill(need)`: one RFC 6902 document (M7 joint application), given to
/// the same migration as its operations.
fn defaults_patch(m: &Migration, fill: impl Fn(&Need) -> Value) -> MigrateOptions {
    let mut operations = Vec::new();
    for n in &m.needs {
        let Some(d) = n.default else { continue };
        for o in &n.suggestions[d].operations {
            let path = Pointer::parse(&o.path).unwrap();
            let value = o.value.clone().unwrap_or_else(|| fill(n));
            operations.push(match o.op {
                OperationName::Add => PatchOperation::Add { path, value },
                OperationName::Replace => PatchOperation::Replace { path, value },
                OperationName::Remove => PatchOperation::Remove { path },
                other => panic!("{other}"),
            });
        }
    }
    MigrateOptions {
        operations,
        ..MigrateOptions::default()
    }
}

// ---- Statuses and the happy path ----

#[test]
fn an_fhr_2_1_metadata_record_migrates() {
    let engine = engine();
    let m = ok(
        &engine,
        &metadata(&engine, &fhr21()),
        &MigrateOptions::new(),
    );
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", m.needs);
    assert_eq!(kinds(&m), ["schema", "schemaVersion", "checksum-kept"]);
    let record = m.record.as_ref().unwrap();
    assert_eq!(get(record, "/schema"), Some(&s(TARGET)));
    // A2: always the string.
    assert_eq!(get(record, "/schemaVersion"), Some(&s("3.0")));
    assert_eq!(codes(&m.warnings), ["MIGRATE.checksum-not-recomputed"]);
    assert_eq!(codes(&m.source_warnings), ["V8.earlier-major"]);
    assert!(m.ledger_entry.is_none());
    let target = m.target.as_ref().unwrap();
    assert_eq!(
        (target.release.as_str(), target.schema_version.as_str()),
        ("v1.0.0", "3.0")
    );
    // The migrated record is valid under FHR 3.0.
    let again = ok(&engine, &metadata(&engine, record), &MigrateOptions::new());
    assert_eq!(again.status, MigrateStatus::Unchanged);
    assert!(again.warnings.is_empty());
}

#[test]
fn a_fasta_file_migrates_on_the_record_level() {
    let engine = engine();
    let report = fasta(&engine, &fhr21());
    assert!(report.is_valid(), "{:?}", report.diagnostics);
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Migrated);
    assert!(m.checksum_verified);
    assert_eq!(
        m.checksum_before.as_deref(),
        report.checksum.as_ref().unwrap().stated.as_deref()
    );
    // A5 and A6 are P9's: only the record-level changes here.
    assert_eq!(kinds(&m), ["schema", "schemaVersion"]);
    assert!(m.warnings.is_empty());
    assert!(m.output.is_none() && m.checksum_after.is_none() && m.ledger_entry.is_none());
}

#[test]
fn fhp_and_fhgff3_citations_are_rewritten() {
    let engine = engine();
    let options = with_ledger(&[(A, C)]);
    let m = ok(&engine, &metadata(&engine, &fhp12(&[A])), &options);
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
    let record = m.record.as_ref().unwrap();
    assert_eq!(
        get(record, "/schema"),
        Some(&s("https://w3id.org/fair-bioheaders/fhp/v1.0.0"))
    );
    assert_eq!(get(record, "/schemaVersion"), Some(&s("2.0")));
    let m = ok(&engine, &metadata(&engine, &fhgff3_12()), &options);
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
    let record = m.record.as_ref().unwrap();
    assert_eq!(
        get(record, "/schema"),
        Some(&s("https://w3id.org/fair-bioheaders/fhgff3/v1.0.0"))
    );
    assert_eq!(get(record, "/schemaVersion"), Some(&s("2.0")));
    assert_eq!(get(record, "/derivedFrom/0/checksum"), Some(&s(C)));
}

// ---- A1 ----

#[test]
fn a1_rewrites_every_fair_bioheaders_citation() {
    let engine = engine();
    for schema in [
        RAW_MAIN,
        "https://raw.githubusercontent.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/main/fhr.json",
        "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/v0.8.0/fhr.json",
        "https://w3id.org/fair-bioheaders/fhr/v0.8.0",
        "https://w3id.org/fair-bioheaders/fhr/v0.8.0/",
        "https://w3id.org/fair-bioheaders/fhr/v0.5.0",
    ] {
        let mut record = fhr21();
        set(&mut record, "/schema", s(schema));
        let m = ok(&engine, &metadata(&engine, &record), &MigrateOptions::new());
        assert_eq!(
            m.status,
            MigrateStatus::Migrated,
            "{schema}: {:?}",
            m.diagnostics
        );
        let change = &m.changes[0];
        assert_eq!(change.kind, ChangeKind::Schema, "{schema}");
        assert_eq!(change.from, Some(s(schema)));
        assert_eq!(change.to, Some(s(TARGET)));
    }
}

#[test]
fn a1_leaves_a_v5_value_and_needs_input() {
    let engine = engine();
    let mut record = fhr21();
    set(
        &mut record,
        "/schema",
        s("https://example.org/my-profile.json"),
    );
    let m = ok(&engine, &metadata(&engine, &record), &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::NeedsInput);
    assert_eq!(
        needs(&m),
        [("/schema".to_owned(), "schema-not-fair-bioheaders")]
    );
    let n = &m.needs[0];
    assert_eq!(n.code, "SCHEMA.fhr");
    assert_eq!(n.default, Some(0));
    assert_eq!(n.suggestions.len(), 2);
    // (a) keeps the old value as a link (no relatedLink yet: a one-item array).
    let a = &n.suggestions[0];
    assert!(a.mechanical && !a.lossy && !a.review);
    assert_eq!(a.operations[0].op, OperationName::Add);
    assert_eq!(a.operations[0].path, "/relatedLink");
    assert_eq!(
        a.operations[0].value,
        Some(Value::Array(vec![s("https://example.org/my-profile.json")]))
    );
    assert_eq!(a.operations[1].value, Some(s(TARGET)));
    // (b) drops it.
    let b = &n.suggestions[1];
    assert!(b.mechanical && b.lossy);
    assert_eq!(n.cli[1], format!("--set /schema={TARGET}"));
    assert_eq!(
        n.cli[0],
        format!(
            "--set-json /relatedLink='[\"https://example.org/my-profile.json\"]' --set /schema={TARGET}"
        )
    );
    assert_eq!(codes(&m.diagnostics), ["MIGRATE.needs-input"]);
    assert!(m.record.is_none());
    // With a relatedLink list, (a) appends (M15.5's form).
    set(
        &mut record,
        "/relatedLink",
        Value::Array(vec![s("https://example.org/")]),
    );
    let m = ok(&engine, &metadata(&engine, &record), &MigrateOptions::new());
    assert_eq!(
        m.needs[0].cli[0],
        format!(
            "--set-json /relatedLink/-='\"https://example.org/my-profile.json\"' --set /schema={TARGET}"
        )
    );
    // Applying the default migrates, and keeps the old value as a link.
    let report = metadata(&engine, &record);
    let m = ok(&engine, &report, &defaults_patch(&m, |_| unreachable!()));
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
    assert_eq!(
        get(m.record.as_ref().unwrap(), "/relatedLink"),
        Some(&json(
            r#"["https://example.org/", "https://example.org/my-profile.json"]"#
        ))
    );
}

#[test]
fn a1_offers_no_link_alternative_for_a_value_that_is_not_a_link() {
    let engine = engine();
    let mut record = fhr21();
    set(&mut record, "/schema", s("my-profile"));
    let report = metadata(&engine, &record);
    assert!(report.is_valid(), "{:?}", report.diagnostics);
    let m = ok(&engine, &report, &MigrateOptions::new());
    let n = need(&m, "/schema", NeedReason::SchemaNotFairBioheaders);
    assert_eq!(n.suggestions.len(), 1);
    assert!(n.suggestions[0].lossy);
}

#[test]
fn a_caller_replacing_schema_migrates_a_v5_record() {
    let engine = engine();
    let mut record = fhr21();
    set(
        &mut record,
        "/schema",
        s("https://example.org/my-profile.json"),
    );
    let options = with_edits(vec![
        Edit::parse_set(&format!("/schema={RAW_MAIN}")).unwrap(),
    ]);
    let m = ok(&engine, &metadata(&engine, &record), &options);
    assert_eq!(m.status, MigrateStatus::Migrated);
    assert_eq!(
        kinds(&m),
        ["operation", "schema", "schemaVersion", "checksum-kept"]
    );
    assert_eq!(m.operations_applied, 1);
}

// ---- A3 ----

#[test]
fn a3_drops_leading_zeros_only_from_identifiers_org() {
    let engine = engine();
    let mut record = fhr21();
    set(
        &mut record,
        "/taxon/uri",
        s("https://identifiers.org/taxonomy:09606"),
    );
    let m = ok(&engine, &metadata(&engine, &record), &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Migrated);
    let change = m
        .changes
        .iter()
        .find(|c| c.kind == ChangeKind::TaxonUri)
        .unwrap();
    assert_eq!(change.to, Some(s("https://identifiers.org/taxonomy:9606")));
    for zero in ["0", "000"] {
        let mut record = fhr21();
        set(
            &mut record,
            "/taxon/uri",
            s(&format!("https://identifiers.org/taxonomy:{zero}")),
        );
        let m = ok(&engine, &metadata(&engine, &record), &MigrateOptions::new());
        assert!(!kinds(&m).contains(&"taxon-uri"));
        assert_eq!(needs(&m), [("/taxon/uri".to_owned(), "taxon-uri-form")]);
        let n = &m.needs[0];
        assert!(n.suggestions[0].lossy && n.suggestions[0].review && !n.suggestions[0].mechanical);
        assert_eq!(n.cli, ["--set /taxon/uri=<taxon URL>"]);
    }
    // A caller-supplied http form is the caller's to fix; other forms untouched.
    for uri in [
        "http://identifiers.org/taxonomy:9606",
        "https://www.ncbi.nlm.nih.gov/Taxonomy/Browser/wwwtax.cgi?id=09606",
    ] {
        let options = with_edits(vec![Edit::parse_set(&format!("/taxon/uri={uri}")).unwrap()]);
        let m = ok(&engine, &metadata(&engine, &fhr21()), &options);
        assert_eq!(
            needs(&m),
            [("/taxon/uri".to_owned(), "taxon-uri-form")],
            "{uri}"
        );
        assert!(!kinds(&m).contains(&"taxon-uri"));
    }
}

// ---- Reserved pointers ----

#[test]
fn reserved_pointers() {
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    for patch in [
        r#"[{"op":"replace","path":"/schemaVersion","value":"3.0"}]"#,
        r#"[{"op":"add","path":"/schemaVersion/x","value":1}]"#,
        r#"[{"op":"remove","path":""}]"#,
    ] {
        assert_eq!(
            usage(run(&engine, &report, &with_ops(patch))),
            UsageCode::ReservedPointer,
            "{patch}"
        );
    }
    assert_eq!(
        usage(run(
            &engine,
            &report,
            &with_edits(vec![Edit::parse_remove("/schemaVersion").unwrap()])
        )),
        UsageCode::ReservedPointer
    );
    // `/checksum`: the caller's for metadata, migrate's for a file.
    let checksum = with_ops(&format!(
        r#"[{{"op":"replace","path":"/checksum","value":"{C}"}}]"#
    ));
    let m = ok(&engine, &report, &checksum);
    assert_eq!(get(m.record.as_ref().unwrap(), "/checksum"), Some(&s(C)));
    let file = fasta(&engine, &fhr21());
    assert_eq!(
        usage(run(&engine, &file, &checksum)),
        UsageCode::ReservedPointer
    );
    // `/schema` is allowed (above, a_caller_replacing_schema_migrates_a_v5_record).
}

#[test]
fn too_many_operations_are_bad_options() {
    let engine = EngineBuilder::new()
        .limit(LimitKind::YamlNodes, 3)
        .build()
        .unwrap();
    let options = with_ops(
        r#"[{"op":"test","path":"/a","value":1},{"op":"test","path":"/a","value":1},
            {"op":"test","path":"/a","value":1},{"op":"test","path":"/a","value":1}]"#,
    );
    assert_eq!(
        prepare(&engine, &options, &mut every_step)
            .unwrap_err()
            .usage_code(),
        Some(UsageCode::BadOptions)
    );
}

#[test]
fn a_patch_value_with_duplicate_keys_is_refused() {
    let engine = engine();
    let text = br#"[{"op":"add","path":"/x-a","value":{"k":1,"k":2}}]"#;
    assert_eq!(
        parse_patch(&engine, text).unwrap_err().usage_code(),
        Some(UsageCode::BadOperation)
    );
    let text = br#"[{"op":"add","path":"/x-a","value":NaN}]"#;
    assert_eq!(
        parse_patch(&engine, text).unwrap_err().usage_code(),
        Some(UsageCode::BadOperation)
    );
}

#[test]
fn operations_that_do_not_apply_are_usage_errors() {
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    assert_eq!(
        usage(run(
            &engine,
            &report,
            &with_ops(r#"[{"op":"remove","path":"/genomeSynonym/7"}]"#)
        )),
        UsageCode::PointerNotFound
    );
    assert_eq!(
        usage(run(
            &engine,
            &report,
            &with_ops(r#"[{"op":"test","path":"/genome","value":"x"}]"#)
        )),
        UsageCode::TestFailed
    );
}

// ---- Refusal (M4) ----

#[test]
fn a_tampered_file_is_refused_whatever_the_options() {
    let engine = engine();
    let mut bytes = fasta_bytes(&engine, &fhr21());
    let last = bytes.len() - 2;
    bytes[last] = if bytes[last] == b'T' { b'A' } else { b'T' };
    let report = verify(&engine, &bytes);
    for options in [
        MigrateOptions::new(),
        with_edits(vec![Edit::parse_set("/genome=Other").unwrap()]),
    ] {
        let m = ok(&engine, &report, &options);
        assert_eq!(m.status, MigrateStatus::Refused);
        assert_eq!(
            codes(&m.diagnostics),
            ["MIGRATE.checksum-mismatch", "R3.checksum-mismatch"]
        );
        assert!(!m.refused_by_limit() && m.record.is_none() && m.ledger_entry.is_none());
    }
}

#[test]
fn schema_and_checksum_failing_together_summarise_as_checksum_mismatch() {
    let engine = engine();
    let bytes = fasta_bytes(&engine, &fhr21());
    let text = String::from_utf8(bytes)
        .unwrap()
        .replace("masking: not-masked", "masking: bogus");
    let report = verify(&engine, text.as_bytes());
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(m.diagnostics[0].code, "MIGRATE.checksum-mismatch");
    assert!(codes(&m.diagnostics).contains(&"R3.checksum-mismatch"));
    assert!(codes(&m.diagnostics).contains(&"SCHEMA.fhr"));
}

#[test]
fn an_invalid_source_is_refused() {
    let engine = engine();
    let mut record = fhr21();
    set(&mut record, "/masking", s("bogus"));
    let m = ok(&engine, &metadata(&engine, &record), &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(
        codes(&m.diagnostics),
        ["MIGRATE.source-invalid", "SCHEMA.fhr"]
    );
    assert_eq!(m.diagnostics[0].layer, Layer::Schema);
    // A v1.0.0 citation stating 2.1: invalid under its own contract.
    let mut record = fhr21();
    set(&mut record, "/schema", s(TARGET));
    let m = ok(&engine, &metadata(&engine, &record), &MigrateOptions::new());
    assert_eq!(m.diagnostics[0].code, "MIGRATE.source-invalid");
    assert!(
        m.diagnostics[0]
            .message
            .contains("cite the earlier release"),
        "{}",
        m.diagnostics[0].message
    );
}

#[test]
fn fhr_1_and_draft_sources_are_unsupported() {
    let engine = engine();
    let fhr1 = json(&format!(
        r#"{{"schema": "{RAW_MAIN}", "schemaVersion": 1, "genome": "g",
            "taxon": {{"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"}},
            "version": "1", "metadataAuthor": [{{"name": "A"}}], "assemblyAuthor": [{{"name": "A"}}],
            "dateCreated": "2026-12-20", "masking": "not-masked", "checksum": "{ROOT}"}}"#
    ));
    let m = ok(&engine, &metadata(&engine, &fhr1), &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(m.diagnostics[0].code, "MIGRATE.unsupported-source");
    assert_eq!(m.diagnostics[0].layer, Layer::Selection);
    let drafts = EngineBuilder::new().draft_lane("fht").build().unwrap();
    let mut draft = fht10(A);
    set(
        &mut draft,
        "/schema",
        s("https://raw.githubusercontent.com/FAIR-bioHeaders/FHT-Specification/main/fht.json"),
    );
    let m = ok(&drafts, &metadata(&drafts, &draft), &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(m.diagnostics[0].code, "MIGRATE.unsupported-source");
}

#[test]
fn a_profile_without_the_target_is_no_target() {
    for profile in ["python", "test-narrow"] {
        let engine = EngineBuilder::new().profile(profile).build().unwrap();
        assert_eq!(
            usage(run(
                &engine,
                &metadata(&engine, &fhr21()),
                &MigrateOptions::new()
            )),
            UsageCode::NoTarget,
            "{profile}"
        );
    }
}

#[test]
fn fhgm_carriers_are_refused_source_or_working() {
    let engine = engine();
    let options = with_edits(vec![Edit::Set {
        path: Pointer::parse("/x-fhgm-models").unwrap(),
        value: json(r#"[{"model": "x"}]"#),
    }]);
    let m = ok(&engine, &metadata(&engine, &fhgff3_12()), &options);
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(codes(&m.diagnostics), ["MIGRATE.fhgm-carrier"]);
    assert_eq!(m.diagnostics[0].layer, Layer::Model);
    assert!(m.changes.is_empty());
}

#[test]
fn a_limit_refusal_stands_alone() {
    let engine = EngineBuilder::new()
        .limit(LimitKind::YamlNodes, 30)
        .build()
        .unwrap();
    let report = metadata(&engine, &fhr21());
    assert!(report.is_valid(), "{:?}", report.diagnostics);
    let items: Vec<String> = (0..40).map(|i| format!("\"s{i}\"")).collect();
    let options = with_ops(&format!(
        r#"[{{"op":"add","path":"/genomeSynonym","value":[{}]}}]"#,
        items.join(",")
    ));
    let m = ok(&engine, &report, &options);
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(codes(&m.diagnostics), ["LIMIT.yaml-nodes"]);
    assert!(m.refused_by_limit());
    // A source refused by a limit.
    let tight = EngineBuilder::new()
        .limit(LimitKind::YamlNodes, 5)
        .build()
        .unwrap();
    let m = ok(&tight, &metadata(&tight, &fhr21()), &MigrateOptions::new());
    assert!(m.refused_by_limit(), "{:?}", m.diagnostics);
    assert!(m.diagnostics.iter().all(|d| d.code.starts_with("LIMIT.")));
}

// ---- M4.1 ----

#[test]
fn non_canonical_parents_are_needs_with_the_canonical_value() {
    let engine = engine();
    let record = fhp12(&[B_NON, B_NON]);
    let report = metadata(&engine, &record);
    // The engine reports the first R4 only.
    assert_eq!(
        codes(
            &report
                .diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Error)
                .cloned()
                .collect::<Vec<_>>()
        ),
        ["R4.non-canonical-checksum"]
    );
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::NeedsInput, "{:?}", m.diagnostics);
    assert_eq!(
        needs(&m),
        [
            (
                "/derivedFrom/1/checksum".to_owned(),
                "parent-checksum-non-canonical"
            ),
            (
                "/derivedFrom/0/checksum".to_owned(),
                "parent-checksum-non-canonical"
            ),
        ]
    );
    let n = &m.needs[0];
    assert_eq!(n.code, "R4.non-canonical-checksum");
    assert_eq!(n.suggestions[0].operations[0].value, Some(s(B_CANON)));
    assert!(n.suggestions[0].mechanical && n.suggestions[0].review && !n.suggestions[0].lossy);
    assert_eq!(n.cli, [format!("--set /derivedFrom/1/checksum={B_CANON}")]);
    // Applying the suggestions: migrated.
    let m = ok(&engine, &report, &defaults_patch(&m, |_| unreachable!()));
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
    let _ = record;
}

#[test]
fn non_canonical_parents_with_another_error_are_refused_with_every_r4() {
    let engine = engine();
    let mut record = fhp12(&[B_NON, B_NON]);
    set(&mut record, "/sourceType", s("bogus"));
    let m = ok(&engine, &metadata(&engine, &record), &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(m.diagnostics[0].code, "MIGRATE.source-invalid");
    let r4: Vec<_> = m
        .diagnostics
        .iter()
        .filter(|d| d.code == "R4.non-canonical-checksum")
        .filter_map(|d| d.location.json_pointer.clone())
        .collect();
    assert_eq!(r4.len(), 2, "{:?}", m.diagnostics);
}

#[test]
fn other_parent_spellings_and_current_sources_are_refused() {
    let engine = engine();
    for bad in [
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB-=",
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=",
    ] {
        let m = ok(
            &engine,
            &metadata(&engine, &fhp12(&[bad])),
            &MigrateOptions::new(),
        );
        assert_eq!(m.status, MigrateStatus::Refused, "{bad}");
    }
    let current = fhp(
        "2.0",
        "https://w3id.org/fair-bioheaders/fhp/v1.0.0",
        &[B_NON],
    );
    let m = ok(
        &engine,
        &metadata(&engine, &current),
        &MigrateOptions::new(),
    );
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(m.diagnostics[0].code, "MIGRATE.source-invalid");
}

#[test]
fn a_non_canonical_root_checksum_is_refused() {
    let engine = engine();
    // Metadata: source-invalid, with the hint.
    let mut record = fhr21();
    set(&mut record, "/checksum", s(B_NON));
    let m = ok(&engine, &metadata(&engine, &record), &MigrateOptions::new());
    assert_eq!(m.diagnostics[0].code, "MIGRATE.source-invalid");
    assert!(m.diagnostics[0].message.contains("run combine"));
    // File: the canonical checksum line rewritten non-canonically (the same
    // digest) fails R4 and R3.
    let bytes = fasta_bytes(&engine, &fhr21());
    let report = verify(&engine, &bytes);
    let stated = report.checksum.as_ref().unwrap().stated.clone().unwrap();
    let last = stated.as_bytes()[42];
    let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let position = alphabet.iter().position(|b| *b == last).unwrap();
    let mut changed = stated.clone().into_bytes();
    changed[42] = alphabet[position + 1];
    let changed = String::from_utf8(changed).unwrap();
    assert_eq!(recode_checksum(&changed).as_deref(), Some(stated.as_str()));
    let text = String::from_utf8(bytes).unwrap().replace(&stated, &changed);
    let m = ok(
        &engine,
        &verify(&engine, text.as_bytes()),
        &MigrateOptions::new(),
    );
    assert_eq!(m.diagnostics[0].code, "MIGRATE.checksum-mismatch");
    // T054a item 1 (David, 2026-12-23): R4 is the non-canonical encoding,
    // R5 the checksum line that does not hold a canonical value, and R3 is
    // reserved for an actual mismatch: the same digest is no mismatch.
    let all = codes(&m.diagnostics);
    assert!(
        all.contains(&"R4.non-canonical-checksum") && all.contains(&"R5.checksum-line-content"),
        "{all:?}"
    );
    assert!(!all.contains(&"R3.checksum-mismatch"), "{all:?}");
}

#[test]
fn recode_accepts_unused_bits_only_in_the_canonical_shape() {
    assert_eq!(recode_checksum(B_NON).as_deref(), Some(B_CANON));
    assert_eq!(recode_checksum(B_CANON).as_deref(), Some(B_CANON));
    assert_eq!(recode_checksum(A).as_deref(), Some(A));
    assert!(recode_checksum("BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB_=").is_none());
    assert!(recode_checksum("BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB").is_none());
    assert!(recode_checksum("BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=").is_none());
}

// ---- A4, A4' and the ledger ----

#[test]
fn a4_relinks_an_exact_match() {
    let engine = engine();
    let m = ok(
        &engine,
        &metadata(&engine, &fhp12(&[A])),
        &with_ledger(&[(A, C)]),
    );
    let change = m
        .changes
        .iter()
        .find(|c| c.kind == ChangeKind::ParentChecksum)
        .unwrap();
    assert_eq!(change.pointer.as_deref(), Some("/derivedFrom/0/checksum"));
    assert_eq!(
        (change.from.clone(), change.to.clone()),
        (Some(s(A)), Some(s(C)))
    );
    assert!(!codes(&m.warnings).contains(&"MIGRATE.parent-unmapped"));
}

#[test]
fn a_value_equal_to_new_or_an_identity_entry_is_untouched_without_warning() {
    let engine = engine();
    for ledger in [&[(A, C)][..], &[(C, C)][..]] {
        let m = ok(
            &engine,
            &metadata(&engine, &fhp12(&[C])),
            &with_ledger(ledger),
        );
        assert_eq!(m.status, MigrateStatus::Migrated);
        assert!(!kinds(&m).contains(&"parent-checksum"));
        assert!(
            !codes(&m.warnings).contains(&"MIGRATE.parent-unmapped"),
            "{ledger:?}"
        );
    }
}

#[test]
fn an_unmapped_canonical_parent_warns() {
    let engine = engine();
    let m = ok(
        &engine,
        &metadata(&engine, &fhp12(&[A])),
        &MigrateOptions::new(),
    );
    assert_eq!(m.status, MigrateStatus::Migrated);
    let w = m
        .warnings
        .iter()
        .find(|d| d.code == "MIGRATE.parent-unmapped")
        .unwrap();
    assert_eq!(
        w.location.json_pointer.as_deref(),
        Some("/derivedFrom/0/checksum")
    );
    assert_eq!(w.severity, Severity::Warning);
}

#[test]
fn a4_prime_matches_through_the_canonical_encoding() {
    let engine = engine();
    let report = metadata(&engine, &fhp12(&[B_NON]));
    let m = ok(&engine, &report, &with_ledger(&[(B_CANON, C)]));
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
    let change = m
        .changes
        .iter()
        .find(|c| c.kind == ChangeKind::ParentChecksumRecoded)
        .unwrap();
    assert_eq!(
        (change.from.clone(), change.to.clone()),
        (Some(s(B_NON)), Some(s(C)))
    );
    assert!(codes(&m.warnings).contains(&"MIGRATE.parent-checksum-recoded"));
    // With an identity entry: the canonical spelling of the same digest.
    let m = ok(&engine, &report, &with_ledger(&[(B_CANON, B_CANON)]));
    assert_eq!(m.status, MigrateStatus::Migrated);
    assert_eq!(
        get(m.record.as_ref().unwrap(), "/derivedFrom/0/checksum"),
        Some(&s(B_CANON))
    );
    assert!(kinds(&m).contains(&"parent-checksum-recoded"));
}

#[test]
fn a_ledger_conflict_is_found_on_read() {
    let engine = engine();
    let mut a = Ledger::new();
    a.insert(LedgerEntry::new(None, "FHR", A, C)).unwrap();
    let mut b = Ledger::new();
    b.insert(LedgerEntry::new(None, "FHR", A, B_CANON)).unwrap();
    let options = MigrateOptions {
        ledger: vec![
            LedgerSource::new("a.json", a.to_json()),
            LedgerSource::new("b.json", b.to_json()),
        ],
        ..MigrateOptions::default()
    };
    assert_eq!(
        prepare(&engine, &options, &mut every_step)
            .unwrap_err()
            .usage_code(),
        Some(UsageCode::LedgerConflict)
    );
}

// ---- Already current (M3.3) ----

#[test]
fn already_current_records_are_unchanged_and_operations_act_as_tests() {
    let engine = engine();
    let report = metadata(&engine, &fhr30());
    assert!(report.is_valid(), "{:?}", report.diagnostics);
    let noop = [
        with_edits(vec![Edit::parse_set("/genome=Synthetic genome").unwrap()]),
        with_ops(r#"[{"op":"replace","path":"/version","value":"1.0.0"}]"#),
        with_ops(r#"[{"op":"test","path":"/version","value":"1.0.0"}]"#),
        with_ops(r#"[{"op":"add","path":"/genome","value":"Synthetic genome"}]"#),
    ];
    for options in &noop {
        let m = ok(&engine, &report, options);
        assert_eq!(m.status, MigrateStatus::Unchanged);
        // M9: the caller's (no-op) operations are listed.
        assert_eq!(kinds(&m), ["operation"]);
        assert_eq!(m.operations_applied, 1);
        assert!(m.warnings.is_empty() && m.ledger_entry.is_none());
    }
    let changing = [
        with_ops(r#"[{"op":"add","path":"/metadataAuthor/-","value":{"name":"B"}}]"#),
        with_ops(r#"[{"op":"add","path":"/metadataAuthor/0","value":{"name":"B"}}]"#),
        with_ops(r#"[{"op":"remove","path":"/masking"}]"#),
        with_ops(
            r#"[{"op":"replace","path":"/taxon","value":{"uri":"https://identifiers.org/taxonomy:9606","name":"Homo sapiens"}}]"#,
        ),
        with_edits(vec![Edit::parse_set("/genome=Other").unwrap()]),
    ];
    for options in &changing {
        assert_eq!(
            usage(run(&engine, &report, options)),
            UsageCode::AlreadyCurrent
        );
    }
    // `1` replaced by `1.0` changes the number's kind.
    let mut record = fhr30();
    set(&mut record, "/vitalStats", json(r#"{"N50": 1}"#));
    let report = metadata(&engine, &record);
    assert_eq!(
        usage(run(
            &engine,
            &report,
            &with_ops(r#"[{"op":"replace","path":"/vitalStats/N50","value":1.0}]"#)
        )),
        UsageCode::AlreadyCurrent
    );
    // A remove of an absent pointer is pointer-not-found.
    assert_eq!(
        usage(run(
            &engine,
            &report,
            &with_edits(vec![Edit::parse_remove("/funding").unwrap()])
        )),
        UsageCode::PointerNotFound
    );
}

#[test]
fn an_unchanged_file_returns_its_identity_entry() {
    let engine = engine();
    let report = fasta(&engine, &fhr30());
    let options = MigrateOptions {
        label: Some("genome.fa".into()),
        ..MigrateOptions::default()
    };
    let m = ok(&engine, &report, &options);
    assert_eq!(m.status, MigrateStatus::Unchanged);
    let entry = m.ledger_entry.unwrap();
    let stated = report.checksum.unwrap().stated.unwrap();
    assert_eq!(
        entry,
        LedgerEntry::new(Some("genome.fa".into()), "FHR", stated.clone(), stated)
    );
}

#[test]
fn a_ledger_match_relinks_a_current_child_and_fht() {
    let engine = engine();
    let options = with_ledger(&[(A, C)]);
    for record in [
        fhp("2.0", "https://w3id.org/fair-bioheaders/fhp/v1.0.0", &[A]),
        fht10(A),
    ] {
        let report = metadata(&engine, &record);
        assert!(report.is_valid(), "{:?}", report.diagnostics);
        let m = ok(&engine, &report, &options);
        assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
        assert_eq!(kinds(&m), ["parent-checksum", "checksum-kept"]);
        // Without a ledger: unchanged, and no parent-unmapped warning.
        let m = ok(&engine, &report, &MigrateOptions::new());
        assert_eq!(m.status, MigrateStatus::Unchanged);
        assert!(m.warnings.is_empty());
    }
}

// ---- Needs mapping (M7) ----

fn fhr21_with(edits: &[(&str, Value)]) -> (Value, Report, Engine) {
    let engine = engine();
    let mut record = fhr21();
    for (p, v) in edits {
        set(&mut record, p, v.clone());
    }
    let report = metadata(&engine, &record);
    (record, report, engine)
}

#[test]
fn m15_2_missing_taxon_uri_and_empty_author_list() {
    let engine = engine();
    let mut record = fhr21();
    set(&mut record, "/taxon", json(r#"{"name": "Homo sapiens"}"#));
    set(&mut record, "/metadataAuthor", json("[]"));
    let report = metadata(&engine, &record);
    assert!(report.is_valid(), "{:?}", report.diagnostics);
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::NeedsInput);
    assert_eq!(
        needs(&m),
        [
            ("/metadataAuthor".to_owned(), "empty-author-list"),
            ("/taxon/uri".to_owned(), "taxon-uri-missing"),
        ]
    );
    assert_eq!(
        m.needs[0].cli,
        ["--set-json /metadataAuthor/-='{\"name\":\"<author name>\"}'"]
    );
    assert_eq!(m.needs[1].cli, ["--set /taxon/uri=<taxon URL>"]);
    assert_eq!(m.needs[1].code, "SCHEMA.fhr");
    assert_eq!(
        m.needs[1].suggestions[0].operations[0].op,
        OperationName::Add
    );
    assert!(m.needs[1].suggestions[0].operations[0].value_hint.is_some());
    assert!(m.needs.iter().all(|n| n.default == Some(0)));
    let options = with_edits(vec![
        Edit::Set {
            path: Pointer::parse("/metadataAuthor/-").unwrap(),
            value: json(r#"{"name":"Genome Centre","nameType":"Organizational"}"#),
        },
        Edit::parse_set("/taxon/uri=https://identifiers.org/taxonomy:9606").unwrap(),
    ]);
    let m = ok(&engine, &report, &options);
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
    assert_eq!(&kinds(&m)[..2], ["operation", "operation"]);
}

#[test]
fn blank_values_and_items() {
    let (record, report, engine) = fhr21_with(&[
        ("/genome", s("   ")),
        ("/taxon/name", s("\u{feff}")),
        ("/genomeSynonym", json(r#"["a", " ", "b", ""]"#)),
        ("/instrument", json(r#"["x"]"#)),
        ("/documentation", s(" a ")),
    ]);
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(
        needs(&m),
        [
            ("/genome".to_owned(), "blank-value"),
            ("/genomeSynonym/3".to_owned(), "blank-item"),
            ("/genomeSynonym/1".to_owned(), "blank-item"),
            ("/taxon/name".to_owned(), "blank-value"),
        ]
    );
    // Required: replace only; optional: replace or remove.
    let genome = need(&m, "/genome", NeedReason::BlankValue);
    assert_eq!(genome.suggestions.len(), 1);
    assert!(genome.suggestions[0].review && !genome.suggestions[0].lossy);
    let name = need(&m, "/taxon/name", NeedReason::BlankValue);
    assert_eq!(name.suggestions.len(), 2);
    assert!(name.suggestions[1].mechanical && !name.suggestions[1].lossy);
    let item = need(&m, "/genomeSynonym/1", NeedReason::BlankItem);
    assert_eq!(item.suggestions[0].operations[0].op, OperationName::Remove);
    assert_eq!(item.cli[0], "--remove /genomeSynonym/1");
    // Never trimmed, never removed by migrate.
    assert!(m.record.is_none());
    assert_eq!(get(&record, "/documentation"), Some(&s(" a ")));
    // The defaults apply jointly, highest index first.
    let m = ok(&engine, &report, &defaults_patch(&m, |_| s("Test value")));
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
    let out = m.record.as_ref().unwrap();
    assert_eq!(get(out, "/genomeSynonym"), Some(&json(r#"["a", "b"]"#)));
    assert_eq!(get(out, "/documentation"), Some(&s(" a ")));
}

#[test]
fn zero_width_space_is_text() {
    let (_, report, engine) = fhr21_with(&[("/genome", s("\u{200b}"))]);
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
}

#[test]
fn value_form_and_identifier_items() {
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    let options = with_edits(vec![Edit::Set {
        path: Pointer::parse("/identifier").unwrap(),
        value: json(r#"["doi:a\rb", "doi: ", "x:1"]"#),
    }]);
    let m = ok(&engine, &report, &options);
    assert_eq!(
        needs(&m),
        [
            ("/identifier/1".to_owned(), "blank-item"),
            ("/identifier/0".to_owned(), "value-form"),
        ]
    );
    let n = need(&m, "/identifier/0", NeedReason::ValueForm);
    assert!(n.suggestions[0].lossy && n.suggestions[0].review);
    assert_eq!(n.suggestions[1].operations[0].op, OperationName::Remove);
    assert!(n.suggestions[1].lossy);
}

#[test]
fn author_uri_link_form_and_name_type_are_told_apart() {
    let engine = engine();
    let options = with_edits(vec![Edit::Set {
        path: Pointer::parse("/metadataAuthor/0").unwrap(),
        value: json(
            r#"{"name": "A. Person", "nameType": "Organizational", "uri": "https://orcid.org/0000-0002-1825-0097"}"#,
        ),
    }]);
    let m = ok(&engine, &metadata(&engine, &fhr21()), &options);
    assert_eq!(
        needs(&m),
        [("/metadataAuthor/0/uri".to_owned(), "author-id-name-type")]
    );
    let n = &m.needs[0];
    assert_eq!(n.suggestions.len(), 3);
    assert_eq!(
        n.suggestions[2].operations[0].path,
        "/metadataAuthor/0/nameType"
    );
    assert_eq!(n.suggestions[2].operations[0].value, Some(s("Personal")));
    let s2 = &n.suggestions[2];
    assert!(s2.mechanical && s2.lossy && s2.review);
    let options = with_edits(vec![Edit::Set {
        path: Pointer::parse("/metadataAuthor/0").unwrap(),
        value: json(r#"{"name": "A. Person", "uri": "javascript:void(0)"}"#),
    }]);
    let m = ok(&engine, &metadata(&engine, &fhr21()), &options);
    assert_eq!(
        needs(&m),
        [("/metadataAuthor/0/uri".to_owned(), "link-form")]
    );
}

#[test]
fn link_fields_dedupe_format_and_pattern() {
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    let options = with_edits(vec![Edit::Set {
        path: Pointer::parse("/relatedLink").unwrap(),
        value: json(r#"["https://exa mple.org/"]"#),
    }]);
    let m = ok(&engine, &report, &options);
    assert_eq!(needs(&m), [("/relatedLink/0".to_owned(), "link-form")]);
    let n = &m.needs[0];
    assert_eq!(n.suggestions.len(), 2);
    assert_eq!(
        n.cli,
        ["--set /relatedLink/0=<link>", "--remove /relatedLink/0"]
    );
}

#[test]
fn two_needs_at_one_pointer_have_one_default_and_a_need_under_a_removal_has_none() {
    let engine = engine();
    // A blank author uri with nameType Personal: link-form and
    // author-id-name-type at one pointer.
    let options = with_edits(vec![Edit::Set {
        path: Pointer::parse("/metadataAuthor/0").unwrap(),
        value: json(r#"{"name": "A", "nameType": "Personal", "uri": "javascript:x"}"#),
    }]);
    let m = ok(&engine, &metadata(&engine, &fhr21()), &options);
    assert_eq!(
        needs(&m),
        [
            ("/metadataAuthor/0/uri".to_owned(), "author-id-name-type"),
            ("/metadataAuthor/0/uri".to_owned(), "link-form"),
        ]
    );
    assert_eq!(m.needs[0].default, Some(0));
    assert_eq!(m.needs[1].default, None);
    // A need under a pointer an earlier default removes (or writes) gets
    // none; the M7.1 defaults never remove a value with children, so the
    // rule is shown on the assignment itself.
    let removal = |pointer: &str, op: OperationName| Need {
        pointer: pointer.to_owned(),
        reason: NeedReason::BlankItem,
        code: "SCHEMA.fhr",
        message: String::new(),
        suggestions: vec![Suggestion {
            operations: vec![SuggestedOperation {
                op,
                path: pointer.to_owned(),
                value: None,
                value_hint: None,
            }],
            mechanical: true,
            lossy: false,
            review: false,
        }],
        default: None,
        cli: Vec::new(),
    };
    let mut list = vec![
        removal("/a/1", OperationName::Remove),
        removal("/a/1/b", OperationName::Remove),
        removal("/a/0", OperationName::Remove),
        removal("/c", OperationName::Replace),
        removal("/c/d", OperationName::Replace),
    ];
    needs::assign_defaults(&mut list);
    let defaults: Vec<_> = list.iter().map(|n| n.default).collect();
    assert_eq!(defaults, [Some(0), None, Some(0), Some(0), None]);
}

#[test]
fn any_of_descends_into_the_branch_of_the_instance_type() {
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    let case = |value: &str| {
        let options = with_edits(vec![Edit::Set {
            path: Pointer::parse("/assemblySoftware").unwrap(),
            value: json(value),
        }]);
        ok(&engine, &report, &options)
    };
    let m = case(r#"[{"name": "hifiasm"}, {"name": " "}]"#);
    assert_eq!(
        needs(&m),
        [("/assemblySoftware/1/name".to_owned(), "blank-value")]
    );
    // The value first, then the defaults, as one patch.
    let mut options = defaults_patch(&m, |_| s("Test value"));
    options.operations.insert(
        0,
        PatchOperation::Add {
            path: Pointer::parse("/assemblySoftware").unwrap(),
            value: json(r#"[{"name": "hifiasm"}, {"name": " "}]"#),
        },
    );
    let fixed = ok(&engine, &report, &options);
    assert_eq!(fixed.status, MigrateStatus::Migrated, "{:?}", needs(&fixed));
    assert_eq!(
        get(fixed.record.as_ref().unwrap(), "/assemblySoftware/0/name"),
        Some(&s("hifiasm"))
    );
    let m = case(r#"[{"name": "a", "commandLineOption": ["-x", " "]}]"#);
    assert_eq!(
        needs(&m),
        [(
            "/assemblySoftware/0/commandLineOption/1".to_owned(),
            "blank-item"
        )]
    );
    let m = case(r#"[{"name": "a", "uri": "javascript:void(0)"}]"#);
    assert_eq!(
        needs(&m),
        [("/assemblySoftware/0/uri".to_owned(), "link-form")]
    );
    let m = case(r#"" ""#);
    assert_eq!(needs(&m), [("/assemblySoftware".to_owned(), "blank-value")]);
    assert_eq!(
        m.needs[0].suggestions.len(),
        2,
        "optional: replace or remove"
    );
    let m = case(r#"{"name": "a"}"#);
    assert_eq!(
        needs(&m),
        [("/assemblySoftware".to_owned(), "schema-error")]
    );
    assert!(m.needs[0].suggestions.is_empty() && m.needs[0].default.is_none());
    // The pointers equal the engine's descended anyOf diagnostic (#361).
    let mut record = fhr30();
    set(
        &mut record,
        "/assemblySoftware",
        json(r#"[{"name": "hifiasm"}, {"name": " "}]"#),
    );
    let engine_report = metadata(&engine, &record);
    let pointers: Vec<_> = engine_report
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .filter_map(|d| d.location.json_pointer.clone())
        .collect();
    assert!(
        pointers.iter().all(|p| p == "/assemblySoftware/1/name"),
        "{pointers:?}"
    );
}

#[test]
fn needs_are_ordered_highest_index_first_then_by_reason() {
    let (_, report, engine) = fhr21_with(&[
        ("/genomeSynonym", json(r#"[" ", "a", " "]"#)),
        ("/instrument", json(r#"[" "]"#)),
    ]);
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(
        needs(&m),
        [
            ("/genomeSynonym/2".to_owned(), "blank-item"),
            ("/genomeSynonym/0".to_owned(), "blank-item"),
            ("/instrument/0".to_owned(), "blank-item"),
        ]
    );
    assert_eq!(codes(&m.diagnostics), ["MIGRATE.needs-input"; 3]);
    assert_eq!(
        m.diagnostics[0].location.json_pointer.as_deref(),
        Some("/genomeSynonym/2")
    );
}

// ---- Numbers (M5.2) ----

#[test]
fn a_decimal_the_writer_would_round_needs_input_and_integers_pass() {
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    let options = with_ops(
        r#"[{"op":"add","path":"/vitalStats","value":{"gcContent":0.1000000000000000055511151231257827}}]"#,
    );
    let m = ok(&engine, &report, &options);
    assert_eq!(
        needs(&m),
        [(
            "/vitalStats/gcContent".to_owned(),
            "number-not-representable"
        )]
    );
    let n = &m.needs[0];
    assert_eq!(
        n.suggestions[0].operations[0].value,
        Some(Value::Number(Number::parse_json("0.1").unwrap()))
    );
    assert!(n.suggestions[0].mechanical && n.suggestions[0].lossy);
    // T054a item 2 (David, 2026-12-23): `MIGRATE.needs-input`, and never
    // silently rounded: nothing is written.
    assert_eq!(n.code, "MIGRATE.needs-input");
    assert_eq!(m.status, MigrateStatus::NeedsInput);
    assert_eq!(codes(&m.diagnostics), ["MIGRATE.needs-input"]);
    assert!(m.record.is_none() && m.output.is_none());
    let digits = "7".repeat(5000);
    let options = with_ops(&format!(
        r#"[{{"op":"add","path":"/vitalStats","value":{{"totalBasePairs":{digits}}}}}]"#
    ));
    let m = ok(&engine, &report, &options);
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
}

// ---- Options and documents ----

#[test]
fn options_documents_parse_and_refuse_unknown_keys() {
    let engine = engine();
    let text = br#"{"operations": [{"op": "test", "path": "/genome", "value": "g"}],
                    "edits": [{"op": "set", "path": "/version", "value": "2"}, {"op": "remove", "path": "/funding"}],
                    "ledger": [{"source": "l.json", "document": ""}],
                    "check_only": true, "label": "genome.fa"}"#;
    let options = MigrateOptions::from_json(&engine, text).unwrap();
    assert_eq!(options.operations.len(), 1);
    assert_eq!(options.edits.len(), 2);
    assert_eq!(options.ledger[0].source, "l.json");
    assert!(options.check_only);
    assert_eq!(options.label.as_deref(), Some("genome.fa"));
    for bad in [
        &br#"{"in_place": true}"#[..],
        br#"{"edits": [{"op": "replace", "path": "/a", "value": 1}]}"#,
        br#"{"check_only": 1}"#,
        br#"[]"#,
    ] {
        assert_eq!(
            MigrateOptions::from_json(&engine, bad)
                .unwrap_err()
                .usage_code(),
            Some(UsageCode::BadOptions)
        );
    }
}

#[test]
fn an_options_part_is_read_on_its_own() {
    // The PyO3 binding's `operations`, `edits` and `ledger` arguments
    // (P11 review item 3): each part is one JSON value under the options
    // limits, named in messages, with positions from the start of its text.
    let engine = engine();
    let options = MigrateOptions::from_part_json(
        &engine,
        "operations",
        br#"[{"op": "test", "path": "/genome", "value": "g"}]"#,
    )
    .unwrap();
    assert_eq!(options.operations.len(), 1);
    let edits = MigrateOptions::from_part_json(
        &engine,
        "edits",
        br#"[{"op": "remove", "path": "/funding"}]"#,
    )
    .unwrap();
    assert_eq!(edits.edits.len(), 1);
    let ledger =
        MigrateOptions::from_part_json(&engine, "ledger", br#"[{"source": "l", "document": ""}]"#)
            .unwrap();
    assert_eq!(ledger.ledger[0].source, "l");
    for (key, bad) in [
        ("operations", &br#"[], "check_only": true"#[..]),
        ("edits", b"[,]"),
        ("ledger", b""),
        ("operations", b"{}"),
        ("check_only", b"true"),
    ] {
        let e = MigrateOptions::from_part_json(&engine, key, bad).unwrap_err();
        assert_eq!(e.usage_code(), Some(UsageCode::BadOptions), "{key} {bad:?}");
        assert!(e.to_string().contains(key), "{e}");
        assert!(!e.to_string().contains("options document"), "{e}");
    }
    let e = MigrateOptions::from_part_json(&engine, "edits", b"[,]").unwrap_err();
    assert!(e.to_string().contains("line 1 column 2"), "{e}");
    let tight = EngineBuilder::new()
        .limit(LimitKind::MetadataBytes, 8)
        .build()
        .unwrap();
    assert!(MigrateOptions::from_part_json(&tight, "edits", b"[      ]").is_ok());
    let e = MigrateOptions::from_part_json(&tight, "edits", b"[       ]").unwrap_err();
    assert_eq!(e.usage_code(), Some(UsageCode::BadOptions));
    assert!(
        e.to_string()
            .contains("edits is over the metadata_bytes limit"),
        "{e}"
    );
}

#[test]
fn the_document_has_every_top_level_key_in_snake_case() {
    let engine = engine();
    let m = ok(
        &engine,
        &metadata(&engine, &fhr21()),
        &MigrateOptions::new(),
    );
    let document: serde_json::Value = serde_json::from_str(&m.to_json(&engine)).unwrap();
    let keys: Vec<&str> = document
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(
        keys,
        [
            "report_version",
            "operation",
            "status",
            "container",
            "compression",
            "source",
            "target",
            "checksum",
            "changes",
            "operations_applied",
            "needs",
            "source_warnings",
            "warnings",
            "diagnostics",
            "ledger_entry",
            "output_bytes",
            "error",
            "provenance"
        ]
    );
    assert_eq!(document["report_version"], "1.0");
    assert_eq!(document["status"], "migrated");
    assert_eq!(document["container"], "metadata-json");
    assert_eq!(document["source"]["schema_version"], "2.1");
    assert_eq!(document["source"]["rule"], "V8");
    assert_eq!(document["target"]["schema"], TARGET);
    assert_eq!(document["changes"][1]["kind"], "schemaVersion");
    assert_eq!(document["changes"][1]["from"], "2.1");
    assert_eq!(document["source_warnings"][0]["json_pointer"], "/schema");
    assert_eq!(document["provenance"]["profile_id"], "family-1");
    let error = MigrateError::usage(
        UsageCode::PointerNotFound,
        Some("/genomeSynonym/7".into()),
        "x",
    );
    let document: serde_json::Value = serde_json::from_str(&error.to_json(&engine)).unwrap();
    assert_eq!(document["status"], "usage-error");
    assert_eq!(document["error"]["kind"], "usage");
    assert_eq!(document["error"]["code"], "pointer-not-found");
    assert_eq!(document["error"]["pointer"], "/genomeSynonym/7");
    assert_eq!(document.as_object().unwrap().len(), keys.len());
}

#[test]
fn the_same_call_twice_gives_the_same_document() {
    let engine = engine();
    let report = metadata(&engine, &fhp12(&[A]));
    let a = ok(&engine, &report, &MigrateOptions::new()).to_json(&engine);
    let b = ok(&engine, &report, &MigrateOptions::new()).to_json(&engine);
    assert_eq!(a, b);
}

#[test]
fn vocabularies_are_listed() {
    let all = vocabularies();
    let names: Vec<&str> = all.iter().map(|(k, _)| *k).collect();
    assert_eq!(
        names,
        [
            "migrateStatus",
            "migrateUsageCodes",
            "migrateNeedReasons",
            "migrateChangeKinds",
            "migrateOperationNames",
            "migrateErrorKinds",
            "migrateCompression"
        ]
    );
    assert_eq!(all[6].1, ["plain", "gzip", "bgzf"]);
    assert_eq!(
        all[0].1,
        [
            "migrated",
            "unchanged",
            "needs-input",
            "refused",
            "usage-error",
            "error"
        ]
    );
    assert_eq!(all[1].1.len(), 12);
    assert_eq!(all[2].1.len(), 13);
    assert_eq!(all[3].1.len(), 14);
}

// ---- Review follow-ups (limits, checksum, current records, documents) ----

#[test]
fn adversarial_compositions_are_refused_on_a_small_stack() {
    // M12 never-trap: unchecked, these operations would nest the working
    // record about 18,000 levels deep, and copying, comparing or dropping
    // it would overflow a 2 MiB stack.
    std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(|| {
            let engine = engine();
            let report = metadata(&engine, &fhr21());
            let chain = |n: usize| {
                let mut v = s("x");
                for _ in 0..n {
                    v = Value::Object(vec![("a".into(), v)]);
                }
                v
            };
            let mut operations = Vec::new();
            let mut path = String::from("/x-a");
            for _ in 0..300 {
                operations.push(PatchOperation::Add {
                    path: Pointer::parse(&path).unwrap(),
                    value: chain(60),
                });
                path.push_str(&"/a".repeat(60));
            }
            let options = MigrateOptions {
                operations,
                ..MigrateOptions::default()
            };
            let m = ok(&engine, &report, &options);
            assert_eq!(m.status, MigrateStatus::Refused);
            assert_eq!(codes(&m.diagnostics), ["LIMIT.yaml-depth"]);
            assert!(m.refused_by_limit());
            // Values built in Rust, 100,000 levels deep, as an operation and
            // as an edit: measured without recursion, refused by the limit.
            let deep = || {
                let mut v = Value::Null;
                for _ in 0..100_000 {
                    v = Value::Array(vec![v]);
                }
                v
            };
            // Held by guards that dismantle them, so a failed assertion
            // unwinds without a recursive drop.
            let mut options = DeepOptions(MigrateOptions {
                operations: vec![PatchOperation::Add {
                    path: Pointer::parse("/x-b").unwrap(),
                    value: deep(),
                }],
                edits: vec![Edit::Set {
                    path: Pointer::parse("/x-c").unwrap(),
                    value: deep(),
                }],
                ..MigrateOptions::default()
            });
            let m = ok(&engine, &report, &options.0);
            assert_eq!(codes(&m.diagnostics), ["LIMIT.yaml-depth"]);
            options.dismantle_operations();
            let m = ok(&engine, &report, &options.0);
            assert_eq!(codes(&m.diagnostics), ["LIMIT.yaml-depth"]);
            drop(options);
            // A wide value: counted, refused at yaml_nodes, not copied.
            let wide = Value::Array(vec![Value::Null; 1_000_000]);
            let options = MigrateOptions {
                operations: vec![PatchOperation::Add {
                    path: Pointer::parse("/x-d").unwrap(),
                    value: wide,
                }],
                ..MigrateOptions::default()
            };
            let m = ok(&engine, &report, &options);
            assert_eq!(codes(&m.diagnostics), ["LIMIT.yaml-nodes"]);
        })
        .unwrap()
        .join()
        .unwrap();
}

#[test]
fn the_node_limit_counts_keys_in_a_yaml_container_only() {
    let bytes = fasta_bytes(&engine(), &fhr21());
    let text = fhr21().to_json().to_string();
    for container in [Container::Fasta, Container::MetadataJson] {
        let read = |engine: &Engine| match container {
            Container::Fasta => verify(engine, &bytes),
            _ => engine
                .verify_bytes(Operation::Validate, container, text.as_bytes())
                .unwrap(),
        };
        let limited = |n: u64| {
            EngineBuilder::new()
                .limit(LimitKind::YamlNodes, n)
                .build()
                .unwrap()
        };
        // The smallest `yaml_nodes` the reader accepts: the source is at it.
        let at = (5..100)
            .find(|&n| read(&limited(n)).is_valid())
            .expect("a limit that reads");
        let engine = limited(at);
        let report = read(&engine);
        let m = ok(&engine, &report, &MigrateOptions::new());
        assert_eq!(m.status, MigrateStatus::Migrated, "{container:?} at {at}");
        // One node more: a string replaced by a one-item list.
        let one_more = with_ops(r#"[{"op":"replace","path":"/genome","value":["g"]}]"#);
        let m = ok(&engine, &report, &one_more);
        assert_eq!(
            codes(&m.diagnostics),
            ["LIMIT.yaml-nodes"],
            "{container:?} at {at}"
        );
        assert!(m.refused_by_limit());
        // The same count at step 7, for a record the operations did not
        // grow but the limit check sees whole.
        assert!(
            record_limit(
                &engine,
                report.metadata.as_ref().unwrap(),
                container != Container::MetadataJson
            )
            .is_none()
        );
        assert!(
            record_limit(
                &limited(at - 1),
                report.metadata.as_ref().unwrap(),
                container != Container::MetadataJson
            )
            .is_some()
        );
    }
}

#[test]
fn depth_and_scalar_limits_of_the_working_record() {
    let engine = EngineBuilder::new()
        .limit(LimitKind::YamlDepth, 4)
        .limit(LimitKind::ScalarBytes, 100)
        .build()
        .unwrap();
    let report = metadata(&engine, &fhr21());
    assert!(report.is_valid(), "{:?}", report.diagnostics);
    let fits = ok(
        &engine,
        &report,
        &with_ops(r#"[{"op":"add","path":"/taxon/x-a","value":{"b":"c"}}]"#),
    );
    assert_ne!(
        fits.status,
        MigrateStatus::Refused,
        "{:?}",
        fits.diagnostics
    );
    let m = ok(
        &engine,
        &report,
        &with_ops(r#"[{"op":"add","path":"/taxon/x-a","value":{"b":{"c":"d"}}}]"#),
    );
    assert_eq!(codes(&m.diagnostics), ["LIMIT.yaml-depth"]);
    let long = "x".repeat(101);
    let m = ok(
        &engine,
        &report,
        &with_edits(vec![Edit::Set {
            path: Pointer::parse("/genome").unwrap(),
            value: s(&long),
        }]),
    );
    assert_eq!(codes(&m.diagnostics), ["LIMIT.scalar-bytes"]);
    // A member name from the pointer is a scalar too.
    let m = ok(
        &engine,
        &report,
        &with_edits(vec![Edit::Set {
            path: Pointer::parse(&format!("/x-{long}")).unwrap(),
            value: s("v"),
        }]),
    );
    assert_eq!(codes(&m.diagnostics), ["LIMIT.scalar-bytes"]);
    assert!(m.refused_by_limit());
}

#[test]
fn options_documents_over_the_limits() {
    let tight = EngineBuilder::new()
        .limit(LimitKind::MetadataBytes, 300)
        .limit(LimitKind::ScalarBytes, 100)
        .build()
        .unwrap();
    let long = "x".repeat(150);
    let over_scalar = format!(r#"[{{"op":"add","path":"/x-a","value":"{long}"}}]"#);
    let over_bytes = format!(
        r#"[{{"op":"add","path":"/x-a","value":"{}"}}]"#,
        "x".repeat(400)
    );
    // Over metadata_bytes: bad-options (M3.1 step 1), as a patch and as
    // an options document.
    assert_eq!(
        parse_patch(&tight, over_bytes.as_bytes())
            .unwrap_err()
            .usage_code(),
        Some(UsageCode::BadOptions)
    );
    let options_over = format!(r#"{{"operations": {over_bytes}}}"#);
    assert_eq!(
        MigrateOptions::from_json(&tight, options_over.as_bytes())
            .unwrap_err()
            .usage_code(),
        Some(UsageCode::BadOptions)
    );
    // Over the reader's depth: bad-options too.
    let deep = format!(
        r#"[{{"op":"add","path":"/x-a","value":{}1{}}}]"#,
        "[".repeat(80),
        "]".repeat(80)
    );
    assert_eq!(
        parse_patch(&engine(), deep.as_bytes())
            .unwrap_err()
            .usage_code(),
        Some(UsageCode::BadOptions)
    );
    // A value over scalar_bytes reads (the options' scalars are held to
    // metadata_bytes, for a ledger's text) and is refused by the record
    // limit when it applies (M12: LIMIT, exit 4).
    let operations = parse_patch(&tight, over_scalar.as_bytes()).unwrap();
    let options = MigrateOptions::from_json(
        &tight,
        format!(r#"{{"operations": {over_scalar}}}"#).as_bytes(),
    )
    .unwrap();
    assert_eq!(options.operations, operations);
    let engine = EngineBuilder::new()
        .limit(LimitKind::ScalarBytes, 100)
        .build()
        .unwrap();
    let m = ok(&engine, &metadata(&engine, &fhr21()), &options);
    assert_eq!(codes(&m.diagnostics), ["LIMIT.scalar-bytes"]);
}

#[test]
fn a_file_input_needs_a_verified_checksum_and_a_known_contract() {
    let engine = engine();
    let bytes = fasta_bytes(&engine, &fhr21());
    // A report from another pipeline: the checksum layer did not run.
    let report = engine
        .verify_bytes(Operation::Validate, Container::Fasta, &bytes)
        .unwrap();
    assert!(report.metadata.is_some());
    assert_ne!(report.layer(Layer::Checksum).status, LayerStatus::Pass);
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(m.diagnostics[0].code, "MIGRATE.checksum-mismatch");
    assert!(!m.checksum_verified);
    // A selection of a contract the profile does not know: unselected.
    let mut report = metadata(&engine, &fhr21());
    report.selection.as_mut().unwrap().schema_file = "no-such-contract.json".into();
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(codes(&m.diagnostics), ["MIGRATE.source-invalid"]);
}

#[test]
fn the_m4_1_exception_does_not_hold_with_a_checksum_failure() {
    let engine = engine();
    let bytes = fasta_bytes(&engine, &fhp12(&[A, A]));
    // Both parents rewritten in place: non-canonical, and the checksum no
    // longer verifies.
    let text = String::from_utf8(bytes).unwrap().replace(A, B_NON);
    let report = verify(&engine, text.as_bytes());
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(m.diagnostics[0].code, "MIGRATE.checksum-mismatch");
    let r4 = m
        .diagnostics
        .iter()
        .filter(|d| d.code == "R4.non-canonical-checksum")
        .count();
    assert_eq!(r4, 2, "every R4 is listed: {:?}", codes(&m.diagnostics));
    assert!(codes(&m.diagnostics).contains(&"R3.checksum-mismatch"));
}

#[test]
fn one_parent_from_the_ledger_and_one_a_need() {
    let engine = engine();
    let report = metadata(&engine, &fhp12(&[A, B_NON]));
    let m = ok(&engine, &report, &with_ledger(&[(A, C)]));
    assert_eq!(m.status, MigrateStatus::NeedsInput);
    assert_eq!(
        needs(&m),
        [(
            "/derivedFrom/1/checksum".to_owned(),
            "parent-checksum-non-canonical"
        )]
    );
    assert_eq!(
        kinds(&m),
        [
            "schema",
            "schemaVersion",
            "parent-checksum",
            "checksum-kept"
        ]
    );
    let mut options = defaults_patch(&m, |_| unreachable!());
    options.ledger = with_ledger(&[(A, C)]).ledger;
    let m = ok(&engine, &report, &options);
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
    let record = m.record.as_ref().unwrap();
    assert_eq!(get(record, "/derivedFrom/0/checksum"), Some(&s(C)));
    assert_eq!(get(record, "/derivedFrom/1/checksum"), Some(&s(B_CANON)));
}

#[test]
fn a_v5_schema_with_a_bad_link_has_two_needs_and_two_defaults() {
    let engine = engine();
    let mut record = fhr21();
    set(
        &mut record,
        "/schema",
        s("https://example.org/my-profile.json"),
    );
    let report = metadata(&engine, &record);
    // The 3.0 link rule fails a link (written by an operation here).
    let bad =
        with_ops(r#"[{"op":"add","path":"/relatedLink","value":["https://example.org/a b"]}]"#);
    let m = ok(&engine, &report, &bad);
    assert_eq!(m.status, MigrateStatus::NeedsInput);
    assert_eq!(
        needs(&m),
        [
            ("/relatedLink/0".to_owned(), "link-form"),
            ("/schema".to_owned(), "schema-not-fair-bioheaders")
        ]
    );
    assert!(m.needs.iter().all(|n| n.default == Some(0)));
    // (a) appends to the list.
    assert_eq!(
        m.needs[1].suggestions[0].operations[0].path,
        "/relatedLink/-"
    );
    // The defaults, applied after the same operation, migrate (M7 joint
    // application).
    let mut options = bad.clone();
    options
        .operations
        .extend(defaults_patch(&m, |_| s("https://example.org/a%20b")).operations);
    let m = ok(&engine, &report, &options);
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
    assert_eq!(
        get(m.record.as_ref().unwrap(), "/relatedLink"),
        Some(&json(
            r#"["https://example.org/a%20b", "https://example.org/my-profile.json"]"#
        ))
    );
}

#[test]
fn caller_operations_come_first_on_a_current_record() {
    let engine = engine();
    let test_version = with_ops(r#"[{"op":"test","path":"/version","value":"1.0.0"}]"#);
    let m = ok(&engine, &metadata(&engine, &fhr30()), &test_version);
    assert_eq!(m.status, MigrateStatus::Unchanged);
    assert_eq!(kinds(&m), ["operation"]);
    let mut options = with_ledger(&[(A, C)]);
    options.operations = test_version.operations.clone();
    let current = fhp("2.0", "https://w3id.org/fair-bioheaders/fhp/v1.0.0", &[A]);
    let m = ok(&engine, &metadata(&engine, &current), &options);
    assert_eq!(m.status, MigrateStatus::Migrated);
    assert_eq!(kinds(&m), ["operation", "parent-checksum", "checksum-kept"]);
    // L8: the target of a current record is its own citation.
    assert_eq!(
        m.target.as_ref().unwrap().schema.as_deref(),
        Some("https://w3id.org/fair-bioheaders/fhp/v1.0.0")
    );
    let m = ok(
        &engine,
        &metadata(&engine, &fht10(A)),
        &MigrateOptions::new(),
    );
    assert_eq!(
        m.target.as_ref().unwrap().schema.as_deref(),
        Some("https://w3id.org/fair-bioheaders/fht/v0.7.0")
    );
}

#[test]
fn a_check_without_room_is_out_of_memory() {
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    let options = MigrateOptions::new();
    let prepared = prepare(&engine, &options, &mut every_step).unwrap();
    let room = crate::combine::room::arm_for_test();
    crate::combine::room::growth_failed(1);
    let result = migrate_record(&engine, &prepared, &options, &report);
    drop(room);
    assert!(
        matches!(result, Err(MigrateError::OutOfMemory { .. })),
        "{result:?}"
    );
}

#[test]
fn out_of_memory_message_is_displays_text_without_its_prefix() {
    let e = MigrateError::out_of_memory("ran out");
    assert_eq!(e.out_of_memory_message(), Some("ran out"));
    assert_eq!(e.to_string(), "out of memory: ran out");
    for e in [
        MigrateError::bad_options("out of memory: no"),
        MigrateError::engine(EngineError::Internal {
            message: "out of memory: no".into(),
        }),
    ] {
        assert_eq!(e.out_of_memory_message(), None, "{e}");
    }
}

#[test]
fn error_documents_for_io_internal_and_memory() {
    let engine = engine();
    let document = |e: &MigrateError| -> serde_json::Value {
        serde_json::from_str(&e.to_json(&engine)).unwrap()
    };
    let io = MigrateError::engine(EngineError::io_at(
        std::path::Path::new("out.fa"),
        &std::io::Error::other("disk full"),
    ));
    let d = document(&io);
    assert_eq!(d["status"], "error");
    assert_eq!(d["error"]["kind"], "io");
    assert!(d["error"]["code"].is_null() && d["error"]["pointer"].is_null());
    assert!(
        d["error"]["message"]
            .as_str()
            .unwrap()
            .contains("disk full")
    );
    let internal = MigrateError::engine(EngineError::Internal {
        message: "boom".into(),
    });
    assert_eq!(document(&internal)["error"]["kind"], "internal");
    let memory = MigrateError::out_of_memory("no room");
    assert_eq!(document(&memory)["error"]["kind"], "out-of-memory");
    // A usage error's message does not repeat its code.
    let usage = MigrateError::usage(
        UsageCode::TestFailed,
        Some("/a".into()),
        "the value differs",
    );
    let d = document(&usage);
    assert_eq!(d["error"]["message"], "the value differs");
    assert_eq!(d["error"]["code"], "test-failed");
}

#[test]
fn an_unsniffed_container_is_null() {
    let engine = engine();
    let report = engine
        .verify_bytes(Operation::Verify, Container::Auto, b"no header here\n")
        .unwrap();
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Refused);
    let d: serde_json::Value = serde_json::from_str(&m.to_json(&engine)).unwrap();
    if report.container == Container::Auto {
        assert!(d["container"].is_null(), "{}", d["container"]);
    }
}

#[test]
fn fht_under_the_python_profile() {
    let engine = EngineBuilder::new().profile("python").build().unwrap();
    let report = metadata(&engine, &fht10(A));
    // The python profile has FHT 1.0 (v0.7.0): already current, so there
    // is no target to lack (no `no-target`), and nothing applies.
    assert_eq!(
        report.selection.as_ref().map(|s| s.release.as_str()),
        Some("v0.7.0")
    );
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Unchanged);
    assert!(m.diagnostics.is_empty() && m.needs.is_empty());
    let target = m.target.as_ref().unwrap();
    assert_eq!(
        (target.header_type.as_str(), target.release.as_str()),
        ("FHT", "v0.7.0")
    );
    // A ledger match still relinks it.
    let m = ok(&engine, &report, &with_ledger(&[(A, C)]));
    assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
}

#[test]
fn remove_then_add_on_a_current_record_is_judged_by_the_result() {
    // T054a item 16: the structural comparison of M3.3 decides.
    let engine = engine();
    let report = metadata(&engine, &fhr30());
    let restored = with_ops(
        r#"[{"op":"remove","path":"/metadataAuthor/0"},
            {"op":"add","path":"/metadataAuthor/0","value":{"name":"A. Person"}}]"#,
    );
    let m = ok(&engine, &report, &restored);
    assert_eq!(m.status, MigrateStatus::Unchanged);
    assert_eq!(kinds(&m), ["operation", "operation"]);
    let moved = with_ops(
        r#"[{"op":"remove","path":"/genome"},
            {"op":"add","path":"/genome","value":"Synthetic genome"}]"#,
    );
    assert_eq!(
        usage(run(&engine, &report, &moved)),
        UsageCode::AlreadyCurrent
    );
}

#[test]
fn an_unverified_checksum_says_so() {
    let engine = engine();
    let bytes = fasta_bytes(&engine, &fhr21());
    let report = engine
        .verify_bytes(Operation::Validate, Container::Fasta, &bytes)
        .unwrap();
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.diagnostics[0].code, "MIGRATE.checksum-mismatch");
    assert!(
        m.diagnostics[0].message.contains("was not verified"),
        "{}",
        m.diagnostics[0].message
    );
    // A checksum that ran and failed "does not verify".
    let mut bytes = bytes;
    let last = bytes.len() - 2;
    bytes[last] = if bytes[last] == b'T' { b'A' } else { b'T' };
    let m = ok(&engine, &verify(&engine, &bytes), &MigrateOptions::new());
    assert!(m.diagnostics[0].message.contains("does not verify"));
}

// ---- T054a items 1 to 20 (David's decisions, 2026-12-23) ----

#[test]
fn an_absent_fhr_schema_is_schema_error() {
    // Item 3: a working record without `schema` (the source requires it,
    // so only an operation removes it) is `schema-error`, not
    // `schema-not-fair-bioheaders`; A1 does not apply.
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    let m = ok(
        &engine,
        &report,
        &with_ops(r#"[{"op":"remove","path":"/schema"}]"#),
    );
    assert_eq!(m.status, MigrateStatus::NeedsInput);
    assert_eq!(needs(&m), [("/schema".to_owned(), "schema-error")]);
    assert!(m.needs[0].suggestions.is_empty() && m.needs[0].default.is_none());
    assert!(!kinds(&m).contains(&"schema"));
}

#[test]
fn removal_is_offered_only_for_optional_fields_and_items() {
    // Item 4: a required field's value-form need offers `replace` only;
    // an optional field or a list item offers `remove` too.
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    let m = ok(
        &engine,
        &report,
        &with_ops(r#"[{"op":"replace","path":"/masking","value":"bogus"}]"#),
    );
    let n = need(&m, "/masking", NeedReason::ValueForm);
    assert_eq!(n.suggestions.len(), 1);
    assert_eq!(n.suggestions[0].operations[0].op, OperationName::Replace);
    let m = ok(
        &engine,
        &report,
        &with_ops(r#"[{"op":"add","path":"/scholarlyArticle","value":"a\nb"}]"#),
    );
    let n = need(&m, "/scholarlyArticle", NeedReason::ValueForm);
    assert_eq!(n.suggestions.len(), 2);
    assert_eq!(n.suggestions[1].operations[0].op, OperationName::Remove);
}

#[test]
fn a_malformed_parent_checksum_is_value_form_on_a_migratable_record_only() {
    // Item 5: a caller-written parent checksum outside M4.1's shape has no
    // canonical value: `value-form`, not `parent-checksum-non-canonical`.
    let engine = engine();
    let report = metadata(&engine, &fhp12(&[A]));
    for bad in [
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB-=",
        "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
    ] {
        let m = ok(
            &engine,
            &report,
            &with_edits(vec![Edit::Set {
                path: Pointer::parse("/derivedFrom/0/checksum").unwrap(),
                value: s(bad),
            }]),
        );
        assert_eq!(
            needs(&m),
            [("/derivedFrom/0/checksum".to_owned(), "value-form")],
            "{bad}"
        );
    }
    // The exception is for an eligible migratable source only: a source
    // stating such a value is refused, and so is an already-current
    // record with a non-canonical one (other_parent_spellings_...).
    let m = ok(
        &engine,
        &metadata(
            &engine,
            &fhp12(&["BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB-="]),
        ),
        &MigrateOptions::new(),
    );
    assert_eq!(m.status, MigrateStatus::Refused);
}

#[test]
fn an_already_current_record_keeps_its_own_schema_as_target() {
    // Item 6: a valid current record is `unchanged`, its target is its own
    // contract with its own `schema` (not a synthesised w3id URL), and
    // FHT (no migration target) is never `no-target`.
    let engine = engine();
    let mut record = fhr30();
    set(&mut record, "/schema", s(RAW_MAIN));
    let report = metadata(&engine, &record);
    assert!(report.is_valid(), "{:?}", report.diagnostics);
    let m = ok(&engine, &report, &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Unchanged);
    assert_eq!(m.target.as_ref().unwrap().schema.as_deref(), Some(RAW_MAIN));
    let fht = fht10(A);
    let m = ok(&engine, &metadata(&engine, &fht), &MigrateOptions::new());
    assert_eq!(m.status, MigrateStatus::Unchanged);
    let target = m.target.as_ref().unwrap();
    assert_eq!(target.header_type, "FHT");
    assert_eq!(
        target.schema.as_deref(),
        Some("https://w3id.org/fair-bioheaders/fht/v0.7.0")
    );
}

#[test]
fn a_limit_while_operations_apply_wins_over_a_later_usage_error() {
    // Item 12: the first limit passed while the operations and edits
    // apply refuses (exit 4), before a later step-5 usage error.
    let engine = EngineBuilder::new()
        .limit(LimitKind::ScalarBytes, 100)
        .build()
        .unwrap();
    let report = metadata(&engine, &fhr21());
    let long = "x".repeat(101);
    let limit_first = with_ops(&format!(
        r#"[{{"op":"add","path":"/x-a","value":"{long}"}},{{"op":"remove","path":"/no-such"}}]"#
    ));
    let m = ok(&engine, &report, &limit_first);
    assert_eq!(codes(&m.diagnostics), ["LIMIT.scalar-bytes"]);
    assert!(m.refused_by_limit());
    // In the other order the usage error comes first.
    let usage_first = with_ops(&format!(
        r#"[{{"op":"remove","path":"/no-such"}},{{"op":"add","path":"/x-a","value":"{long}"}}]"#
    ));
    assert_eq!(
        usage(run(&engine, &report, &usage_first)),
        UsageCode::PointerNotFound
    );
}

#[test]
fn a_transient_peak_while_edits_apply_is_a_limit() {
    // Item 12: the running record is checked, so a transient high counts.
    // `set`s run before removals (M6.3): adding a ten-item list before
    // removing another passes the limit the final record would fit.
    let mut record = fhr21();
    set(&mut record, "/x-old", json("[0,0,0,0,0,0,0,0,0,0]"));
    let text = record.to_json().to_string();
    let read = |engine: &Engine| {
        engine
            .verify_bytes(
                Operation::Validate,
                Container::MetadataJson,
                text.as_bytes(),
            )
            .unwrap()
    };
    let limited = |n: u64| {
        EngineBuilder::new()
            .limit(LimitKind::YamlNodes, n)
            .build()
            .unwrap()
    };
    let at = (10..200)
        .find(|&n| read(&limited(n)).is_valid())
        .expect("a limit that reads");
    let engine = limited(at);
    let report = read(&engine);
    let edits = with_edits(vec![
        Edit::parse_remove("/x-old").unwrap(),
        Edit::Set {
            path: Pointer::parse("/x-new").unwrap(),
            value: json("[0,0,0,0,0,0,0,0,0,0]"),
        },
    ]);
    let m = ok(&engine, &report, &edits);
    assert_eq!(codes(&m.diagnostics), ["LIMIT.yaml-nodes"]);
    assert!(m.refused_by_limit());
    // As operations in remove-then-add order the peak is never reached.
    let operations = with_ops(
        r#"[{"op":"remove","path":"/x-old"},{"op":"add","path":"/x-new","value":[0,0,0,0,0,0,0,0,0,0]}]"#,
    );
    let m = ok(&engine, &report, &operations);
    assert!(!m.refused_by_limit(), "{:?}", m.diagnostics);
}

#[test]
fn options_and_patch_limits_at_and_over_each() {
    // Item 13: the options and patch documents are at most
    // `metadata_bytes`, at most five times `yaml_nodes` nodes, and nest
    // below `yaml_depth + 3` (the top level at depth 0). Over any of them:
    // `bad-options`. Strings may be as long as `metadata_bytes`.
    let bad = |r: Result<Vec<PatchOperation>, MigrateError>| {
        r.unwrap_err().usage_code() == Some(UsageCode::BadOptions)
    };
    let bad_options = |r: Result<MigrateOptions, MigrateError>| {
        r.unwrap_err().usage_code() == Some(UsageCode::BadOptions)
    };
    // Bytes.
    let cap = 400usize;
    let bytes = EngineBuilder::new()
        .limit(LimitKind::MetadataBytes, cap as u64)
        .build()
        .unwrap();
    let patch = |len: usize| {
        let base = r#"[{"op":"add","path":"/x-a","value":""}]"#.len();
        format!(
            r#"[{{"op":"add","path":"/x-a","value":"{}"}}]"#,
            "y".repeat(len - base)
        )
    };
    assert_eq!(patch(cap).len(), cap);
    assert!(parse_patch(&bytes, patch(cap).as_bytes()).is_ok());
    assert!(bad(parse_patch(&bytes, patch(cap + 1).as_bytes())));
    let options = |len: usize| {
        let base = r#"{"operations":[{"op":"add","path":"/x-a","value":""}]}"#.len();
        format!(
            r#"{{"operations":[{{"op":"add","path":"/x-a","value":"{}"}}]}}"#,
            "y".repeat(len - base)
        )
    };
    assert!(MigrateOptions::from_json(&bytes, options(cap).as_bytes()).is_ok());
    assert!(bad_options(MigrateOptions::from_json(
        &bytes,
        options(cap + 1).as_bytes()
    )));
    // Nodes: the patch array, the operation, its op and path, the value
    // array and k nulls (member names are not nodes): 5 + k.
    let n = 20u64;
    let nodes = EngineBuilder::new()
        .limit(LimitKind::YamlNodes, n)
        .build()
        .unwrap();
    let wide = |k: u64| {
        format!(
            r#"[{{"op":"add","path":"/x-a","value":[{}]}}]"#,
            vec!["null"; k as usize].join(",")
        )
    };
    assert!(parse_patch(&nodes, wide(5 * n - 5).as_bytes()).is_ok());
    assert!(bad(parse_patch(&nodes, wide(5 * n - 4).as_bytes())));
    // As an options document: one more node (the top-level object).
    let wide_options = |k: u64| format!(r#"{{"operations":{}}}"#, wide(k));
    assert!(MigrateOptions::from_json(&nodes, wide_options(5 * n - 6).as_bytes()).is_ok());
    assert!(bad_options(MigrateOptions::from_json(
        &nodes,
        wide_options(5 * n - 5).as_bytes()
    )));
    // Depth: the value is at depth 2 in a patch; d brackets put the
    // innermost null at 2 + d.
    let depth = 4u64;
    let deep_engine = EngineBuilder::new()
        .limit(LimitKind::YamlDepth, depth)
        .build()
        .unwrap();
    let deep = |d: u64| {
        format!(
            r#"[{{"op":"add","path":"/x-a","value":{}null{}}}]"#,
            "[".repeat(d as usize),
            "]".repeat(d as usize)
        )
    };
    assert!(parse_patch(&deep_engine, deep(depth).as_bytes()).is_ok());
    assert!(bad(parse_patch(&deep_engine, deep(depth + 1).as_bytes())));
    let deep_options = |d: u64| format!(r#"{{"operations":{}}}"#, deep(d));
    assert!(MigrateOptions::from_json(&deep_engine, deep_options(depth - 1).as_bytes()).is_ok());
    assert!(bad_options(MigrateOptions::from_json(
        &deep_engine,
        deep_options(depth).as_bytes()
    )));
    // A malformed patch stays bad-operation.
    assert_eq!(
        parse_patch(&engine(), b"[{\"op\":\"add\"")
            .unwrap_err()
            .usage_code(),
        Some(UsageCode::BadOperation)
    );
}

#[test]
fn options_limits_saturate() {
    // Item 13: overflow-safe arithmetic. Raised to `u64::MAX`, the limits
    // saturate instead of overflowing (a panic in a debug build).
    let engine = EngineBuilder::new()
        .raise_limit(LimitKind::YamlNodes, u64::MAX)
        .raise_limit(LimitKind::YamlDepth, u64::MAX)
        .raise_limit(LimitKind::MetadataBytes, u64::MAX)
        .build()
        .unwrap();
    let limits = document_limits(&engine);
    assert_eq!(
        (limits.nodes, limits.depth, limits.scalar_bytes),
        (u64::MAX, u64::MAX, u64::MAX)
    );
    let patch = br#"[{"op":"add","path":"/x-a","value":[1,{"b":2}]}]"#;
    assert_eq!(parse_patch(&engine, patch).unwrap().len(), 1);
    let options = br#"{"operations":[{"op":"test","path":"/genome","value":"g"}],"edits":[]}"#;
    assert!(MigrateOptions::from_json(&engine, options).is_ok());
    assert!(
        prepare(
            &engine,
            &with_ops(r#"[{"op":"test","path":"/a","value":1}]"#),
            &mut every_step,
        )
        .is_ok()
    );
}

#[test]
fn remove_and_add_on_a_current_record_keeps_integrity_and_reserved_fields() {
    // Item 16: judged by the result, but a reserved pointer is still
    // reserved and a checksum that does not verify still refuses.
    let engine = engine();
    let report = metadata(&engine, &fhr30());
    let pair = with_ops(
        r#"[{"op":"remove","path":"/schemaVersion"},{"op":"add","path":"/schemaVersion","value":"3.0"}]"#,
    );
    assert_eq!(
        usage(run(&engine, &report, &pair)),
        UsageCode::ReservedPointer
    );
    let file = fasta(&engine, &fhr30());
    let stated = file.checksum.as_ref().unwrap().stated.clone().unwrap();
    let pair = with_ops(&format!(
        r#"[{{"op":"remove","path":"/checksum"}},{{"op":"add","path":"/checksum","value":"{stated}"}}]"#
    ));
    assert_eq!(
        usage(run(&engine, &file, &pair)),
        UsageCode::ReservedPointer
    );
    let mut bytes = fasta_bytes(&engine, &fhr30());
    let last = bytes.len() - 2;
    bytes[last] = if bytes[last] == b'T' { b'A' } else { b'T' };
    let restored = with_ops(
        r#"[{"op":"remove","path":"/genome"},{"op":"add","path":"/genome","value":"Synthetic genome"}]"#,
    );
    let m = ok(&engine, &verify(&engine, &bytes), &restored);
    assert_eq!(m.status, MigrateStatus::Refused);
    assert_eq!(m.diagnostics[0].code, "MIGRATE.checksum-mismatch");
}

#[test]
fn a_blank_value_is_one_need_whatever_else_it_fails() {
    // Item 17 (and review thread #380, needs.rs:360): a blank value that
    // also fails `not` or `format` is one blank need, not also value-form
    // or link-form.
    let engine = engine();
    let report = metadata(&engine, &fhr21());
    let cases = [
        ("/scholarlyArticle", s("\n"), "blank-value"),
        ("/identifier", json(r#"["\n"]"#), "blank-item"),
        ("/relatedLink", json(r#"["\n"]"#), "blank-item"),
        ("/relatedLink", json(r#"[" "]"#), "blank-item"),
        ("/assemblyProtocol", s(" "), "blank-value"),
    ];
    for (pointer, value, reason) in cases {
        let m = ok(
            &engine,
            &report,
            &with_edits(vec![Edit::Set {
                path: Pointer::parse(pointer).unwrap(),
                value: value.clone(),
            }]),
        );
        let at = if matches!(value, Value::Array(_)) {
            format!("{pointer}/0")
        } else {
            pointer.to_owned()
        };
        assert_eq!(needs(&m), [(at, reason)], "{pointer} {value:?}");
    }
}

#[test]
fn append_and_index_edits_of_one_array_against_the_record() {
    // Item 20: an append and a `set` of an index of the same array are
    // `bad-options`, decided against R0 (the record the operations left);
    // an append with a removal of an index is allowed, and its result does
    // not depend on the command-line order.
    let engine = engine();
    let mut record = fhr21();
    set(&mut record, "/genomeSynonym", json(r#"["a", "b", "c"]"#));
    let report = metadata(&engine, &record);
    let clash = with_edits(vec![
        Edit::parse_set("/genomeSynonym/-=d").unwrap(),
        Edit::parse_set("/genomeSynonym/0=z").unwrap(),
    ]);
    assert_eq!(usage(run(&engine, &report, &clash)), UsageCode::BadOptions);
    // `/x-l` is an array only in R0 (an operation made it): still refused.
    let mut via_operation = with_ops(r#"[{"op":"add","path":"/x-l","value":["p","q"]}]"#);
    via_operation.edits = vec![
        Edit::parse_set("/x-l/-=r").unwrap(),
        Edit::parse_set("/x-l/1=s").unwrap(),
    ];
    assert_eq!(
        usage(run(&engine, &report, &via_operation)),
        UsageCode::BadOptions
    );
    // An object in R0: its members "-" and "1" are two members.
    let mut object = with_ops(r#"[{"op":"add","path":"/x-l","value":{}}]"#);
    object.edits = via_operation.edits.clone();
    let m = ok(&engine, &report, &object);
    assert_eq!(
        get(m.record.as_ref().unwrap(), "/x-l"),
        Some(&json(r#"{"-": "r", "1": "s"}"#))
    );
    // Append with an index removal, in either order: the same record.
    let mut results = Vec::new();
    for edits in [
        vec![
            Edit::parse_set("/genomeSynonym/-=d").unwrap(),
            Edit::parse_remove("/genomeSynonym/1").unwrap(),
        ],
        vec![
            Edit::parse_remove("/genomeSynonym/1").unwrap(),
            Edit::parse_set("/genomeSynonym/-=d").unwrap(),
        ],
    ] {
        let m = ok(&engine, &report, &with_edits(edits));
        assert_eq!(m.status, MigrateStatus::Migrated, "{:?}", needs(&m));
        results.push(m.record.clone().unwrap());
    }
    assert_eq!(
        get(&results[0], "/genomeSynonym"),
        Some(&json(r#"["a", "c", "d"]"#))
    );
    assert_eq!(results[0], results[1]);
}
