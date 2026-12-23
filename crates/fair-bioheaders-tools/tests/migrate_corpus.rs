// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 SC-003 (contracts/migrate.md M14.3): every conformance vector
//! of the pinned corpora C-FROZEN, C-SOURCE and C-V100 through `migrate`.
//!
//! - A valid vector of a migratable contract is `migrated` or
//!   `needs-input`. `migrated` must verify under v1.0.0 with the target
//!   selected (M10.1), keep the payload (M10.2), migrate again as
//!   `unchanged` with no warnings (M10.3) and carry the checksum it states.
//!   `needs-input` is resolved by the default suggestions, each `value_hint`
//!   filled from `tests/data/migrate/sweep-values.json`, in at most three
//!   rounds, and must then be `migrated` with the same invariants. The
//!   values are keyed by the need's reason and, where fields with one
//!   reason need different replacements, by its instance pointer (an
//!   author `uri` by the author's `nameType`, a taxon URI, an ordinary
//!   link): T054a item 23 (David, 2026-12-23) keeps the public `Need`
//!   unchanged. A missing test value, or a test value that leaves its need
//!   in place, fails the vector by name.
//! - A valid vector already at the target major (or FHT) is `unchanged`.
//! - An invalid vector is `refused`, never `migrated` or `needs-input` (no
//!   laundering).
//! - JSON-LD and microdata vectors are outside this surface: the Rust
//!   `Container` has no variant for them. They are counted separately as
//!   excluded, never as passes (T054a item 25), and listed under
//!   `excluded` in the golden.
//!
//! Every decision (per vector: status, needs with their reasons and codes,
//! change kinds, diagnostic and warning codes, and the output's checksum)
//! equals the committed golden `tests/data/migrate/sweep.json`, so a change
//! in what migrate decides is a reviewed diff. `FH_MIGRATE_SWEEP_BLESS=1`
//! rewrites it, only when every corpus is present. A missing corpus fails,
//! as in the conformance harness.

mod corpus;

use corpus::{C_FROZEN, C_SOURCE, C_V100, OUTSIDE_ENGINE, Pin};
use fair_bioheaders_tools::migrate::{
    Ledger, LedgerSource, MigrateOptions, MigrateStatus, Migration, Need, OperationName,
    parse_patch,
};
use fair_bioheaders_tools::{Container, Engine, Operation, Value};
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

fn data(name: &str) -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/data/migrate")
        .join(name)
}

fn values() -> Json {
    let text = std::fs::read_to_string(data("sweep-values.json")).unwrap();
    serde_json::from_str::<Json>(&text).unwrap()["values"].clone()
}

fn strip(engine: &Engine, container: Container, bytes: &[u8]) -> Vec<u8> {
    engine.strip_bytes(container, bytes).unwrap().0
}

/// The pointers where `a` and `b` differ (member order aside): a member
/// only one has, a scalar that differs, an array whose length differs.
fn differences(a: &Json, b: &Json, at: &str, out: &mut Vec<String>) {
    match (a, b) {
        (Json::Object(x), Json::Object(y)) => {
            for (k, v) in x {
                let p = format!("{at}/{}", k.replace('~', "~0").replace('/', "~1"));
                match y.get(k) {
                    Some(w) => differences(v, w, &p, out),
                    None => out.push(p),
                }
            }
            for k in y.keys().filter(|k| !x.contains_key(*k)) {
                out.push(format!("{at}/{}", k.replace('~', "~0").replace('/', "~1")));
            }
        }
        (Json::Array(x), Json::Array(y)) if x.len() == y.len() => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                differences(v, w, &format!("{at}/{i}"), out);
            }
        }
        _ if a == b => {}
        _ => out.push(at.to_owned()),
    }
}

/// M10.5: every difference between the source record and the output's is
/// listed in `changes[]` (a change at the pointer, an ancestor or a
/// descendant of it).
fn check_listed(source: &Json, output: &Json, m: &Migration) -> Result<(), String> {
    let mut found = Vec::new();
    differences(source, output, "", &mut found);
    let pointers: Vec<&str> = m
        .changes
        .iter()
        .filter_map(|c| c.pointer.as_deref())
        .collect();
    let covers = |d: &str, p: &str| {
        d == p
            || (d.starts_with(p) && d.as_bytes().get(p.len()) == Some(&b'/'))
            || (p.starts_with(d) && p.as_bytes().get(d.len()) == Some(&b'/'))
    };
    let missing: Vec<&String> = found
        .iter()
        .filter(|d| !pointers.iter().any(|p| covers(d, p)))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "record differences not in changes[] (M10.5): {missing:?}"
        ))
    }
}

/// The invariants of a `migrated` file (M10.1 to M10.3, M10.5).
fn check_migrated(
    engine: &Engine,
    container: Container,
    input: &[u8],
    m: &Migration,
) -> Result<(), String> {
    let output = m.output.as_deref().ok_or("no output")?;
    let report = engine
        .verify_bytes(Operation::Verify, container, output)
        .map_err(|e| e.to_string())?;
    if !report.is_valid() {
        return Err(format!("output invalid: {:?}", report.first_error()));
    }
    let target = m.target.as_ref().ok_or("no target")?;
    let selection = report.selection.as_ref().ok_or("output unselected")?;
    if (selection.header_type.as_str(), selection.release.as_str())
        != (target.header_type.as_str(), target.release.as_str())
    {
        return Err(format!("output selects {}", selection.release));
    }
    if report.checksum.as_ref().and_then(|c| c.computed.clone()) != m.checksum_after {
        return Err("checksum_after is not the output's checksum".into());
    }
    let source = engine
        .verify_bytes(Operation::Verify, container, input)
        .map_err(|e| e.to_string())?;
    let json =
        |r: &fair_bioheaders_tools::Report| r.metadata.as_ref().map_or(Json::Null, Value::to_json);
    check_listed(&json(&source), &json(&report), m)?;
    if strip(engine, container, output) != strip(engine, container, input) {
        return Err("payload changed (M10.2)".into());
    }
    let again = engine
        .migrate_bytes(container, output, &MigrateOptions::default())
        .map_err(|e| e.to_string())?;
    if again.status != MigrateStatus::Unchanged || !again.warnings.is_empty() {
        return Err(format!(
            "second migration {} with {} warnings (M10.3)",
            again.status,
            again.warnings.len()
        ));
    }
    Ok(())
}

/// Whether the instance pointer `path` matches `pattern`, token by token,
/// where a `*` token matches an array index.
fn pointer_matches(pattern: &str, path: &str) -> bool {
    let (p, q): (Vec<&str>, Vec<&str>) = (pattern.split('/').collect(), path.split('/').collect());
    p.len() == q.len()
        && p.iter().zip(&q).all(|(a, b)| {
            a == b || (*a == "*" && !b.is_empty() && b.bytes().all(|c| c.is_ascii_digit()))
        })
}

/// The test value for a `value_hint` at `path` of a need with `reason`
/// (T054a item 23): an entry of the values file is a value, or an object
/// with `by_pointer` (instance-pointer patterns) and `default`; a chosen
/// value may be `{"by_name_type": {...}}`, picked by the author's
/// `nameType` (`Personal` when absent). Nothing found is an error.
fn sweep_value(values: &Json, reason: &str, path: &str, source: &Json) -> Result<Json, String> {
    let entry = values
        .get(reason)
        .ok_or_else(|| format!("no sweep value for reason {reason} at {path}"))?;
    let keyed = entry
        .as_object()
        .is_some_and(|o| o.contains_key("by_pointer") || o.contains_key("default"));
    if !keyed {
        return Ok(entry.clone());
    }
    let chosen = entry
        .get("by_pointer")
        .and_then(Json::as_object)
        .and_then(|m| {
            m.iter()
                .find(|(pattern, _)| pointer_matches(pattern, path))
                .map(|(_, v)| v)
        })
        .or_else(|| entry.get("default"))
        .ok_or_else(|| {
            format!("no sweep value for reason {reason} at {path} (no pattern, no default)")
        })?;
    match chosen.get("by_name_type") {
        Some(by) => {
            let author = path.rsplit_once('/').map_or("", |(a, _)| a);
            let kind = source
                .pointer(&format!("{author}/nameType"))
                .and_then(Json::as_str)
                .unwrap_or("Personal");
            by.get(kind).cloned().ok_or_else(|| {
                format!("no sweep value for reason {reason} at {path} for nameType {kind}")
            })
        }
        None => Ok(chosen.clone()),
    }
}

/// The default of every need that has one, in order, each `value_hint`
/// filled from the sweep values: one RFC 6902 document (M7), and the
/// (pointer, reason) of each need it supplies.
#[allow(clippy::type_complexity)]
fn defaults(
    needs: &[Need],
    source: &Json,
    values: &Json,
) -> Result<(Vec<Json>, HashSet<(String, &'static str)>), String> {
    let mut operations = Vec::new();
    let mut supplied = HashSet::new();
    for need in needs {
        let Some(d) = need.default else { continue };
        supplied.insert((need.pointer.clone(), need.reason.as_str()));
        for o in &need.suggestions[d].operations {
            let mut op = json!({"op": o.op.as_str(), "path": o.path});
            if o.op == OperationName::Remove {
                operations.push(op);
                continue;
            }
            let value = match &o.value {
                Some(v) => v.to_json(),
                None => sweep_value(values, need.reason.as_str(), &o.path, source)?,
            };
            op["value"] = value;
            operations.push(op);
        }
    }
    Ok((operations, supplied))
}

/// What the sweep made of one vector.
enum Outcome {
    /// Its decision, for the golden.
    Decided(Json),
    /// Outside this surface (JSON-LD, microdata): neither a pass nor a
    /// failure (T054a item 25).
    Excluded,
}

/// One vector: its decision for the golden, or why it fails.
fn sweep_vector(
    engine: &Engine,
    root: &Path,
    vector: &Json,
    values: &Json,
) -> Result<Outcome, String> {
    let format = vector["format"].as_str().unwrap();
    if OUTSIDE_ENGINE.contains(&format) {
        return Ok(Outcome::Excluded);
    }
    decide(engine, root, vector, values).map(Outcome::Decided)
}

fn decide(engine: &Engine, root: &Path, vector: &Json, values: &Json) -> Result<Json, String> {
    let format = vector["format"].as_str().unwrap();
    let container = corpus::container_for(format).unwrap();
    let bytes = std::fs::read(
        root.join("conformance")
            .join(vector["file"].as_str().unwrap()),
    )
    .unwrap();
    let expected = vector["expected"].as_str().unwrap();
    let source = engine
        .verify_bytes(Operation::Verify, container, &bytes)
        .unwrap();
    let source_json = source.metadata.as_ref().map_or(Json::Null, Value::to_json);
    let m = match engine.migrate_bytes(container, &bytes, &MigrateOptions::default()) {
        Ok(m) => m,
        Err(e) => {
            return match e.usage_code() {
                Some(code) => Ok(json!({"status": "usage-error", "code": code.as_str()})),
                None => Err(format!("call failed: {e}")),
            };
        }
    };
    let decision = |m: &Migration| {
        json!({
            "status": m.status.as_str(),
            "needs": m.needs.iter().map(|n| json!([n.pointer, n.reason.as_str(), n.code])).collect::<Vec<_>>(),
            "changes": m.changes.iter().map(|c| c.kind.as_str()).collect::<Vec<_>>(),
            "diagnostics": m.diagnostics.iter().map(|d| d.code).filter(|c| c.starts_with("MIGRATE.") || c.starts_with("LIMIT.")).collect::<Vec<_>>(),
            "warnings": m.warnings.iter().map(|d| d.code).collect::<Vec<_>>(),
            "checksum_after": m.checksum_after,
        })
    };
    let mut out = decision(&m);
    if expected == "invalid" {
        if m.status != MigrateStatus::Refused {
            return Err(format!("an invalid vector is {} (no laundering)", m.status));
        }
        return Ok(out);
    }
    match m.status {
        MigrateStatus::Migrated => check_migrated(engine, container, &bytes, &m)?,
        MigrateStatus::Unchanged => {
            let kind = m.target.as_ref().map(|t| t.header_type.as_str());
            let release = m.target.as_ref().map(|t| t.release.as_str());
            if !(kind == Some("FHT") || release == Some("v1.0.0")) {
                return Err(format!("unchanged but not current ({release:?})"));
            }
        }
        MigrateStatus::Refused => {
            // A valid vector is refused only as an unsupported source (FHR
            // 1, a draft) or when the engine judges it invalid under its
            // profile (a historical expectation the crosswalk retired).
            let summary = m.diagnostics.first().map(|d| d.code);
            if summary != Some("MIGRATE.unsupported-source") && source.is_valid() {
                return Err(format!("a valid source is refused: {summary:?}"));
            }
        }
        MigrateStatus::NeedsInput => {
            if m.needs.is_empty() {
                return Err("needs-input without needs".into());
            }
            let mut operations: Vec<Json> = Vec::new();
            let mut current = m;
            let mut rounds = 0;
            let mut supplied: HashSet<(String, &'static str)> = HashSet::new();
            while current.status == MigrateStatus::NeedsInput {
                // A need the last round supplied a value for must be gone.
                let uncleared: Vec<_> = current
                    .needs
                    .iter()
                    .filter(|n| supplied.contains(&(n.pointer.clone(), n.reason.as_str())))
                    .map(|n| (&n.pointer, n.reason))
                    .collect();
                if !uncleared.is_empty() {
                    return Err(format!(
                        "a supplied value did not clear its need: {uncleared:?}"
                    ));
                }
                rounds += 1;
                if rounds > 3 {
                    return Err(format!(
                        "still needs input after three rounds: {:?}",
                        current
                            .needs
                            .iter()
                            .map(|n| (&n.pointer, n.reason))
                            .collect::<Vec<_>>()
                    ));
                }
                let (more, this_round) = defaults(&current.needs, &source_json, values)?;
                supplied = this_round;
                if more.is_empty() {
                    return Err(format!(
                        "a need has no default and none covers it: {:?}",
                        current
                            .needs
                            .iter()
                            .map(|n| (&n.pointer, n.reason))
                            .collect::<Vec<_>>()
                    ));
                }
                operations.extend(more);
                let patch = Json::Array(operations.clone()).to_string();
                let mut options = MigrateOptions::default();
                options.operations =
                    parse_patch(engine, patch.as_bytes()).map_err(|e| e.to_string())?;
                current = engine
                    .migrate_bytes(container, &bytes, &options)
                    .map_err(|e| format!("supplying the defaults: {e}"))?;
            }
            if current.status != MigrateStatus::Migrated {
                return Err(format!("supplied, then {}", current.status));
            }
            check_migrated(engine, container, &bytes, &current)?;
            out["rounds"] = json!(rounds);
            let supplied = decision(&current);
            out["supplied"] = supplied["changes"].clone();
            out["supplied_checksum_after"] = supplied["checksum_after"].clone();
        }
        _ => return Err(format!("unknown status {}", m.status)),
    }
    Ok(out)
}

fn sweep(
    pin: &Pin,
    engine: &Engine,
    golden: &mut BTreeMap<String, Json>,
    excluded: &mut BTreeMap<String, Json>,
) -> Vec<String> {
    let Some(root) = corpus::locate(pin) else {
        return Vec::new();
    };
    let manifest = corpus::manifest(&root, pin);
    let values = values();
    let mut failures = Vec::new();
    let mut decisions = serde_json::Map::new();
    let mut outside: Vec<Json> = Vec::new();
    let vectors = manifest["vectors"].as_array().unwrap();
    for vector in vectors {
        let id = vector["id"].as_str().unwrap();
        match sweep_vector(engine, &root, vector, &values) {
            Ok(Outcome::Decided(decision)) => {
                decisions.insert(id.to_owned(), decision);
            }
            Ok(Outcome::Excluded) => outside.push(Json::String(id.to_owned())),
            Err(message) => failures.push(format!("{}: {id}: {message}", pin.label)),
        }
    }
    // Every vector accounted for: decided, excluded or failed.
    assert_eq!(
        decisions.len() + outside.len() + failures.len(),
        pin.count,
        "{}",
        pin.label
    );
    eprintln!(
        "{}: {} decided, {} excluded (JSON-LD, microdata: outside this surface), {} failed",
        pin.label,
        decisions.len(),
        outside.len(),
        failures.len()
    );
    golden.insert(pin.label.to_owned(), Json::Object(decisions));
    excluded.insert(pin.label.to_owned(), Json::Array(outside));
    failures
}

#[test]
fn every_vector_through_migrate() {
    let engine = Engine::new().unwrap();
    let mut golden = BTreeMap::new();
    let mut excluded = BTreeMap::new();
    let mut failures = Vec::new();
    for pin in [&C_FROZEN, &C_SOURCE, &C_V100] {
        failures.extend(sweep(pin, &engine, &mut golden, &mut excluded));
    }
    assert!(
        failures.is_empty(),
        "{} vectors fail:\n{}",
        failures.len(),
        failures.join("\n")
    );
    let path = data("sweep.json");
    let pins = golden.len();
    let mut document: serde_json::Map<String, Json> = golden.into_iter().collect();
    document.insert(
        "excluded".to_owned(),
        Json::Object(excluded.into_iter().collect()),
    );
    let text = serde_json::to_string_pretty(&document).unwrap() + "\n";
    let bless = std::env::var("FH_MIGRATE_SWEEP_BLESS").as_deref() == Ok("1");
    if pins < 3 {
        // A corpus allowed missing (FH_ALLOW_MISSING_CORPUS=1): the golden
        // cannot be compared, nor rewritten without that corpus's part.
        assert!(
            !bless,
            "FH_MIGRATE_SWEEP_BLESS=1 with a corpus missing would drop its decisions: refused"
        );
        return;
    }
    if bless {
        std::fs::write(&path, &text).unwrap();
    }
    let committed = std::fs::read_to_string(&path).unwrap_or_default();
    assert!(
        committed == text,
        "migrate's decisions differ from tests/data/migrate/sweep.json; review the diff and rerun \
         with FH_MIGRATE_SWEEP_BLESS=1"
    );
}

/// M14.3 ledger chain: an FHR 2.1 parent, then FHP and FHGFF3 children of
/// the shapes of the C-V100 canonical-parent vectors, restamped against the
/// parent's real checksum. The parent migrates with a ledger, then each
/// child; each child cites the parent's new checksum and verify-links
/// matches it.
#[test]
fn a_ledger_chain_from_corpus_shapes() {
    let engine = Engine::new().unwrap();
    let Some(root) = corpus::locate(&C_V100) else {
        return;
    };
    let manifest = corpus::manifest(&root, &C_V100);
    let read = |id: &str| -> (Container, Vec<u8>) {
        let vector = manifest["vectors"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["id"] == id)
            .unwrap_or_else(|| panic!("{id}"));
        let container = corpus::container_for(vector["format"].as_str().unwrap()).unwrap();
        let bytes = std::fs::read(
            root.join("conformance")
                .join(vector["file"].as_str().unwrap()),
        )
        .unwrap();
        (container, bytes)
    };
    // The parent: the C-V100 raw-main FHR vector stating 2.1 (V8).
    let (fasta, parent) = read("fasta-schema-raw-main-version-2-1-raw-record-markers");
    let migrated = engine
        .migrate_bytes(fasta, &parent, &{
            let mut o = MigrateOptions::default();
            o.label = Some("genome.fhr.fa".into());
            o
        })
        .unwrap();
    assert_eq!(migrated.status, MigrateStatus::Migrated);
    check_migrated(&engine, fasta, &parent, &migrated).unwrap();
    let markers = migrated
        .changes
        .iter()
        .filter(|c| c.kind.as_str() == "marker-escaped")
        .map(|c| (c.pointer.clone().unwrap(), c.count.unwrap()))
        .collect::<Vec<_>>();
    assert_eq!(markers, [("/documentation".to_owned(), 2)]);
    let entry = migrated.ledger_entry.clone().unwrap();
    let mut ledger = Ledger::default();
    ledger.insert(entry.clone()).unwrap();
    let mut options = MigrateOptions::default();
    options.ledger = vec![LedgerSource::new("ledger.json", ledger.to_json())];
    let new_parent = migrated.output.clone().unwrap();
    for id in [
        "fhp-fasta-schema-canonical-raw-main-canonical-parent",
        "fhgff3-schema-raw-main-canonical-parent",
    ] {
        let (container, bytes) = read(id);
        // Restamp the child against the parent's real (old) checksum.
        let record = engine.read_metadata(container, &bytes).unwrap();
        let text = record
            .to_json()
            .to_string()
            .replace("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=", &entry.old);
        let record = engine
            .read_metadata(Container::MetadataJson, text.as_bytes())
            .unwrap();
        let child = engine
            .combine_value(&record, &bytes, container)
            .unwrap()
            .output;
        let m = engine.migrate_bytes(container, &child, &options).unwrap();
        assert_eq!(m.status, MigrateStatus::Migrated, "{id}: {:?}", m.needs);
        check_migrated(&engine, container, &child, &m).unwrap();
        assert!(
            m.changes
                .iter()
                .any(|c| c.kind.as_str() == "parent-checksum"),
            "{id}"
        );
        let links = engine
            .verify_parent_links(
                m.output.as_deref().unwrap(),
                &[fair_bioheaders_tools::ParentInput::new(
                    "genome.fhr.fa",
                    &new_parent,
                )],
                &fair_bioheaders_tools::ParentLinkOptions::default(),
            )
            .unwrap();
        assert!(links.all_checked_pass(), "{id}: {:?}", links.diagnostics);
    }
}

/// T054a item 23: fields with one reason get different replacements by
/// their instance pointer, and a missing value is an explicit failure.
#[test]
fn sweep_values_distinguish_fields_with_one_reason() {
    let values = values();
    let personal = json!({"metadataAuthor": [{"name": "A", "nameType": "Personal"}]});
    let organization = json!({"assemblyAuthor": [{"name": "O", "nameType": "Organizational"}]});
    let orcid = json!("https://orcid.org/0000-0002-1825-0097");
    let ror = json!("https://ror.org/03yrm5c26");
    let link = |path: &str, source: &Json| sweep_value(&values, "link-form", path, source);
    assert_eq!(link("/metadataAuthor/0/uri", &personal).unwrap(), orcid);
    assert_eq!(link("/assemblyAuthor/0/uri", &organization).unwrap(), ror);
    // A taxon URI's need is `taxon-uri-form`, never `link-form`.
    assert_eq!(
        sweep_value(&values, "taxon-uri-form", "/taxon/uri", &Json::Null).unwrap(),
        json!("https://identifiers.org/taxonomy:9606")
    );
    assert_eq!(
        link("/relatedLink/3", &Json::Null).unwrap(),
        json!("https://example.org/")
    );
    assert_eq!(
        link("/assemblySoftware/0/uri", &Json::Null).unwrap(),
        json!("https://example.org/")
    );
    assert_eq!(
        sweep_value(
            &values,
            "author-id-name-type",
            "/assemblyAuthor/0/uri",
            &organization
        )
        .unwrap(),
        ror
    );
    // No value: an error naming the reason and pointer, never a guess.
    let err = sweep_value(
        &values,
        "author-id-name-type",
        "/relatedLink/0",
        &Json::Null,
    )
    .unwrap_err();
    assert!(
        err.contains("author-id-name-type") && err.contains("/relatedLink/0"),
        "{err}"
    );
    let err = sweep_value(&values, "schema-error", "/x", &Json::Null).unwrap_err();
    assert!(err.contains("no sweep value"), "{err}");
    assert!(pointer_matches("/a/*/b", "/a/12/b"));
    assert!(!pointer_matches("/a/*/b", "/a/x/b") && !pointer_matches("/a/*", "/a/1/b"));
}

/// T054a item 23, after review: the pointer-keyed sweep values clear the
/// needs they are keyed for. The corpus reaches only `link-form` at
/// `/relatedLink/*` (every source contract fixes an author `uri` to an
/// ORCID iD, and a taxon URI's need is `taxon-uri-form`, not `link-form`),
/// so the other keys are reached here: a synthetic FHR 2.1 FASTA with a
/// taxon URI the target refuses (`taxonomy:0`, `taxon-uri-form`), and a
/// first operation that writes an author `uri` that is no link (`link-form`,
/// no `nameType`: the ORCID value), an organization with an ORCID iD
/// (`author-id-name-type`: the ROR value) and a link that is no URL
/// (`link-form`: the default). The sweep's defaults, after those
/// operations, clear every need: the result is `migrated`.
#[test]
fn the_pointer_keyed_sweep_values_clear_real_needs() {
    let engine = Engine::new().unwrap();
    let values = values();
    let record = json!({
        "schema": "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json",
        "schemaVersion": "2.1",
        "genome": "Synthetic genome",
        "taxon": {"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:0"},
        "version": "1.0.0",
        "metadataAuthor": [{"name": "A. Person"}],
        "assemblyAuthor": [{"name": "A. Person"}],
        "dateCreated": "2026-12-20",
        "masking": "not-masked",
        "checksum": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="
    });
    let value = engine
        .read_metadata(Container::MetadataJson, record.to_string().as_bytes())
        .unwrap();
    let bytes = engine
        .combine_value(&value, b">c1\nACGT\n", Container::Fasta)
        .unwrap()
        .output;
    let mut operations = vec![
        json!({"op": "add", "path": "/metadataAuthor/0/uri", "value": "javascript:void(0)"}),
        json!({"op": "add", "path": "/assemblyAuthor/-", "value": {
            "name": "An Institute", "nameType": "Organizational",
            "uri": "https://orcid.org/0000-0002-1825-0097"
        }}),
        json!({"op": "add", "path": "/relatedLink", "value": ["https://exa mple.org/"]}),
    ];
    // The record the sweep sees, for `nameType`.
    let mut working = record.clone();
    working["metadataAuthor"][0]["uri"] = json!("javascript:void(0)");
    working["assemblyAuthor"]
        .as_array_mut()
        .unwrap()
        .push(operations[1]["value"].clone());
    working["relatedLink"] = json!(["https://exa mple.org/"]);
    let run = |operations: &[Json]| {
        let mut options = MigrateOptions::default();
        options.operations = parse_patch(
            &engine,
            Json::Array(operations.to_vec()).to_string().as_bytes(),
        )
        .unwrap();
        engine
            .migrate_bytes(Container::Fasta, &bytes, &options)
            .unwrap()
    };
    let m = run(&operations);
    assert_eq!(m.status, MigrateStatus::NeedsInput, "{:?}", m.diagnostics);
    let found: HashSet<(String, &str)> = m
        .needs
        .iter()
        .map(|n| (n.pointer.clone(), n.reason.as_str()))
        .collect();
    for expected in [
        ("/metadataAuthor/0/uri", "link-form"),
        ("/assemblyAuthor/1/uri", "author-id-name-type"),
        ("/taxon/uri", "taxon-uri-form"),
        ("/relatedLink/0", "link-form"),
    ] {
        assert!(
            found.contains(&(expected.0.to_owned(), expected.1)),
            "{expected:?} not in {found:?}"
        );
    }
    let (supplied, _) = defaults(&m.needs, &working, &values).unwrap();
    let supplied_value = |path: &str| {
        supplied
            .iter()
            .find(|o| o["path"] == path)
            .map(|o| o["value"].clone())
    };
    assert_eq!(
        supplied_value("/metadataAuthor/0/uri"),
        Some(json!("https://orcid.org/0000-0002-1825-0097"))
    );
    assert_eq!(
        supplied_value("/assemblyAuthor/1/uri"),
        Some(json!("https://ror.org/03yrm5c26"))
    );
    assert_eq!(
        supplied_value("/taxon/uri"),
        Some(json!("https://identifiers.org/taxonomy:9606"))
    );
    assert_eq!(
        supplied_value("/relatedLink/0"),
        Some(json!("https://example.org/"))
    );
    operations.extend(supplied);
    let m = run(&operations);
    assert_eq!(
        m.status,
        MigrateStatus::Migrated,
        "{:?}",
        m.needs
            .iter()
            .map(|n| (&n.pointer, n.reason))
            .collect::<Vec<_>>()
    );
    check_migrated(&engine, Container::Fasta, &bytes, &m).unwrap();
}
