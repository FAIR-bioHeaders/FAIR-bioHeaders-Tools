// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P2 (review M1): the microdata export selects by the engine's
//! own profile. Under the default `family-1`, raw-main reads as v1.0.0, a
//! versioned v1.0.0 citation is supported and a raw-main record stating an
//! earlier major reads as v0.8.0 by rule V8; under `python` all three behave
//! exactly as before.

use fair_bioheaders_tools::microdata::{Family, Limits, write_scope};
use fair_bioheaders_tools::{Engine, EngineBuilder, ExportFormat, Value};

const RAW_MAIN: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json";
const V1_0_0: &str = "https://w3id.org/fair-bioheaders/fhr/v1.0.0";

fn record(schema: &str, version: &str) -> Value {
    let text = |s: &str| Value::String(s.into());
    let author = |name: &str| Value::Array(vec![Value::Object(vec![("name".into(), text(name))])]);
    Value::Object(vec![
        ("schema".into(), text(schema)),
        ("schemaVersion".into(), text(version)),
        (
            "taxon".into(),
            Value::Object(vec![
                ("name".into(), text("Homo sapiens")),
                ("uri".into(), text("https://identifiers.org/taxonomy:9606")),
            ]),
        ),
        ("genome".into(), text("Synthetic human reference example")),
        ("version".into(), text("0.0.1")),
        ("metadataAuthor".into(), author("Ada Lovelace")),
        ("assemblyAuthor".into(), author("Alan Turing")),
        ("dateCreated".into(), text("2022-03-21")),
        ("masking".into(), text("soft-masked")),
    ])
}

fn table(schema: &str, version: &str) -> String {
    let scope = write_scope(&record(schema, version), RAW_MAIN).expect("write_scope");
    format!("<!doctype html><html><body>{scope}</body></html>")
}

fn schema_id(file: &str) -> String {
    let json: serde_json::Value =
        serde_json::from_slice(fair_bioheaders_tools_bundles::schema(file).unwrap()).unwrap();
    json["$id"].as_str().unwrap().to_owned()
}

/// `(contract, $id of the selected root, warning codes)` of a YAML export.
fn export(
    engine: &Engine,
    schema: &str,
    version: &str,
) -> Result<(String, String, Vec<String>), String> {
    engine
        .microdata_export_family(
            &table(schema, version),
            Family::Fhr,
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .map(|out| {
            (
                out.provenance.contract.clone(),
                out.provenance.contract_id.clone().unwrap_or_default(),
                out.warnings.iter().map(|w| w.code.clone()).collect(),
            )
        })
        .map_err(|e| e.to_string())
}

#[test]
fn family_1_exports_by_its_own_profile() {
    let engine = Engine::new().unwrap();
    assert_eq!(engine.provenance().profile_id, "family-1");
    let fhr3 = schema_id("fhr-3.0.json");
    let fhr21 = schema_id("fhr-2.1.json");
    assert_eq!(
        export(&engine, RAW_MAIN, "3.0").unwrap(),
        ("main".into(), fhr3.clone(), vec![])
    );
    assert_eq!(
        export(&engine, V1_0_0, "3.0").unwrap(),
        ("v1.0.0".into(), fhr3, vec![])
    );
    assert_eq!(
        export(&engine, RAW_MAIN, "2.1").unwrap(),
        ("v0.8.0".into(), fhr21, vec!["V8.earlier-major".to_owned()])
    );
}

#[test]
fn python_exports_as_before() {
    let engine = EngineBuilder::new().profile("python").build().unwrap();
    let fhr21 = schema_id("fhr-2.1.json");
    assert_eq!(
        export(&engine, RAW_MAIN, "2.1").unwrap(),
        ("main".into(), fhr21, vec![])
    );
    let unsupported = export(&engine, V1_0_0, "3.0").unwrap_err();
    assert!(unsupported.contains("unsupported"), "{unsupported}");
    let invalid = export(&engine, RAW_MAIN, "3.0").unwrap_err();
    assert!(invalid.contains("'3.0' is not one of"), "{invalid}");
}
