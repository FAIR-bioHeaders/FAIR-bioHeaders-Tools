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
//!   rounds, and must then be `migrated` with the same invariants.
//! - A valid vector already at the target major (or FHT) is `unchanged`.
//! - An invalid vector is `refused`, never `migrated` or `needs-input` (no
//!   laundering).
//! - JSON-LD and microdata vectors are counted as `unsupported-container`:
//!   the Rust `Container` has no variant for them (the bindings refuse them
//!   when they map a container name).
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
use std::collections::BTreeMap;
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

/// The default of every need that has one, in order, each `value_hint`
/// filled from the sweep values: one RFC 6902 document (M7).
fn defaults(needs: &[Need], source: &Json, values: &Json) -> Result<Vec<Json>, String> {
    let mut operations = Vec::new();
    for need in needs {
        let Some(d) = need.default else { continue };
        for o in &need.suggestions[d].operations {
            let mut op = json!({"op": o.op.as_str(), "path": o.path});
            if o.op == OperationName::Remove {
                operations.push(op);
                continue;
            }
            let value = match &o.value {
                Some(v) => v.to_json(),
                None => {
                    let reason = need.reason.as_str();
                    let entry = values.get(reason).ok_or_else(|| {
                        format!("no sweep value for reason {reason} at {}", need.pointer)
                    })?;
                    if reason == "author-id-name-type" {
                        let author = o.path.rsplit_once('/').map_or("", |(a, _)| a);
                        let kind = source
                            .pointer(&format!("{author}/nameType"))
                            .and_then(Json::as_str)
                            .unwrap_or("Personal");
                        entry[kind].clone()
                    } else {
                        entry.clone()
                    }
                }
            };
            op["value"] = value;
            operations.push(op);
        }
    }
    Ok(operations)
}

/// One vector: its decision for the golden, or why it fails.
fn sweep_vector(
    engine: &Engine,
    root: &Path,
    vector: &Json,
    values: &Json,
) -> Result<Json, String> {
    let format = vector["format"].as_str().unwrap();
    if OUTSIDE_ENGINE.contains(&format) {
        return Ok(json!({"status": "usage-error", "code": "unsupported-container"}));
    }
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
            while current.status == MigrateStatus::NeedsInput {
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
                let more = defaults(&current.needs, &source_json, values)?;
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

fn sweep(pin: &Pin, engine: &Engine, golden: &mut BTreeMap<String, Json>) -> Vec<String> {
    let Some(root) = corpus::locate(pin) else {
        return Vec::new();
    };
    let manifest = corpus::manifest(&root, pin);
    let values = values();
    let mut failures = Vec::new();
    let mut decisions = serde_json::Map::new();
    let vectors = manifest["vectors"].as_array().unwrap();
    for vector in vectors {
        let id = vector["id"].as_str().unwrap();
        match sweep_vector(engine, &root, vector, &values) {
            Ok(decision) => {
                decisions.insert(id.to_owned(), decision);
            }
            Err(message) => failures.push(format!("{}: {id}: {message}", pin.label)),
        }
    }
    // Every vector accounted for.
    assert_eq!(decisions.len() + failures.len(), pin.count, "{}", pin.label);
    golden.insert(pin.label.to_owned(), Json::Object(decisions));
    failures
}

#[test]
fn every_vector_through_migrate() {
    let engine = Engine::new().unwrap();
    let mut golden = BTreeMap::new();
    let mut failures = Vec::new();
    for pin in [&C_FROZEN, &C_SOURCE, &C_V100] {
        failures.extend(sweep(pin, &engine, &mut golden));
    }
    assert!(
        failures.is_empty(),
        "{} vectors fail:\n{}",
        failures.len(),
        failures.join("\n")
    );
    let path = data("sweep.json");
    let text = serde_json::to_string_pretty(&golden).unwrap() + "\n";
    let bless = std::env::var("FH_MIGRATE_SWEEP_BLESS").as_deref() == Ok("1");
    if golden.len() < 3 {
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
