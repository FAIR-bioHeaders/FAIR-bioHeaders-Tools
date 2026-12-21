// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/020 P2 (review M1): the microdata export selects by the engine's
//! own profile. Under the default `family-1`, raw-main reads as v1.0.0, a
//! versioned v1.0.0 citation is supported and a raw-main record stating an
//! earlier major reads as v0.8.0 by rule V8; under `python` all three behave
//! exactly as before. Review round 2: untyped numeric-looking
//! `schemaVersion` text selects as the string validation sees (M-A), and a
//! profile whose current release ships no schema for a family refuses
//! instead of panicking (M-B).

use fair_bioheaders_tools::microdata::{Family, Limits, write_scope};
use fair_bioheaders_tools::{Container, Engine, EngineBuilder, ExportFormat, Value};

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

/// The same table with `schemaVersion` written untyped (no
/// `data-fhr-type`), so the reader's untyped branch converts it.
fn untyped_table(schema: &str, version: &str) -> String {
    const TYPED: &str = r#"itemprop="schemaVersion" data-fhr-type="string""#;
    let typed = table(schema, version);
    assert_eq!(typed.matches(TYPED).count(), 1, "{typed}");
    typed.replace(TYPED, r#"itemprop="schemaVersion""#)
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
    export_table(engine, &table(schema, version))
}

fn export_table(engine: &Engine, html: &str) -> Result<(String, String, Vec<String>), String> {
    engine
        .microdata_export_family(
            html,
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

/// Review round 2, M-A: untyped `2.1`/`2.0` stays the string validation
/// sees, so selection and validation agree (V8 under family-1, main under
/// python), for export and embed alike.
#[test]
fn untyped_schema_version_selects_as_validated() {
    let family_1 = Engine::new().unwrap();
    let python = EngineBuilder::new().profile("python").build().unwrap();
    let fhr21 = schema_id("fhr-2.1.json");
    for version in ["2.1", "2.0"] {
        let html = untyped_table(RAW_MAIN, version);
        assert_eq!(
            export_table(&family_1, &html).unwrap(),
            (
                "v0.8.0".into(),
                fhr21.clone(),
                vec!["V8.earlier-major".to_owned()]
            ),
            "{version}"
        );
        let embedded = family_1
            .microdata_embed_family(
                &html,
                Family::Fhr,
                b">s\nACGT\n",
                Container::Fasta,
                &Limits::default(),
            )
            .unwrap_or_else(|e| panic!("{version}: {e}"));
        assert_eq!(embedded.provenance.contract, "v0.8.0", "{version}");
        assert_eq!(
            export_table(&python, &html).unwrap(),
            ("main".into(), fhr21.clone(), vec![]),
            "{version}"
        );
    }
}

/// Review round 2, M-A: untyped text whose number is exactly 1 (`1`,
/// `1.0`, `1e0`) still binds rule V6, as the reference does.
#[test]
fn untyped_one_binds_v6() {
    for engine in [
        Engine::new().unwrap(),
        EngineBuilder::new().profile("python").build().unwrap(),
    ] {
        for version in ["1", "1.0", "1e0"] {
            let got = export_table(&engine, &untyped_table(RAW_MAIN, version));
            let profile = &engine.provenance().profile_id;
            match got {
                Ok((contract, _, warnings)) => {
                    assert_ne!(contract, "main", "{profile} {version}");
                    assert!(
                        warnings.iter().any(|w| w.starts_with("V6")),
                        "{profile} {version}: {warnings:?}"
                    );
                }
                Err(e) => panic!("{profile} {version}: {e}"),
            }
        }
    }
}

/// Review round 2, M-B: `test-narrow` ships no FHT schema; FHT export and
/// embed refuse with the FHT read gate's message instead of panicking.
#[test]
fn test_narrow_fht_is_unsupported_not_a_panic() {
    let engine = EngineBuilder::new().profile("test-narrow").build().unwrap();
    let html = table(RAW_MAIN, "2.1");
    let export = engine
        .microdata_export_family(
            &html,
            Family::Fht,
            ExportFormat::MetadataYaml,
            &Limits::default(),
        )
        .map(|_| ())
        .unwrap_err()
        .to_string();
    let embed = engine
        .microdata_embed_family(
            &html,
            Family::Fht,
            b">s\nACGT\n",
            Container::Fasta,
            &Limits::default(),
        )
        .map(|_| ())
        .unwrap_err()
        .to_string();
    for message in [export, embed] {
        assert!(
            message.contains("FHT microdata reading is served by its own binding port"),
            "{message}"
        );
    }
}
