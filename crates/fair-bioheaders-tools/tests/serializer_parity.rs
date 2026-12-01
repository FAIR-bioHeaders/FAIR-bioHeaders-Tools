// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Serializer byte parity (Tools#214, W2): adversarial records (quoting, R12
//! look-alikes, width-80 folding, escapes, Unicode, long and multi-line keys,
//! numbers) with the SHA-256 of the reference's `output_yaml`, `output_fasta`,
//! `output_gfa` and `output_json`, captured as DATA in `corpus/serializer-parity.json` by
//! `specs/009-w2-writers/parity/generate_serializer_parity.py` (reference
//! commit and PyYAML version recorded there). No Python runs here.

mod corpus;

use fair_bioheaders_tools::framing::Kind;
use fair_bioheaders_tools::{Container, Engine, serialize};
use std::path::Path;

fn manifest() -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/serializer-parity.json"),
        )
        .expect("committed serializer parity manifest"),
    )
    .unwrap()
}

fn sha(text: &str) -> String {
    corpus::sha256_hex(text.as_bytes())
}

fn check(engine: &Engine, entry: &serde_json::Value) -> Result<(), String> {
    let input = entry["input"].as_str().unwrap();
    let record = engine
        .read_metadata(Container::MetadataJson, input.as_bytes())
        .map_err(|e| format!("{input}: does not read: {e:?}"))?;
    let forms = [
        ("yaml_sha256", serialize::yaml(&record)),
        ("fasta_sha256", serialize::header(&record, Kind::Fasta)),
        ("gfa_sha256", serialize::header(&record, Kind::Gfa)),
        ("json_sha256", serialize::json(&record)),
    ];
    for (field, text) in forms {
        let text = text.map_err(|e| format!("{input}: {e}"))?;
        if sha(&text) != entry[field].as_str().unwrap() {
            return Err(format!("{input}: {field} differs; engine wrote:\n{text}"));
        }
    }
    // GFF3 headers are the GFA form (both `#~`, `_Dumper`).
    if serialize::header(&record, Kind::Gff3) != serialize::header(&record, Kind::Gfa) {
        return Err(format!("{input}: GFF3 and GFA headers differ"));
    }
    Ok(())
}

#[test]
fn serializers_match_the_reference_byte_for_byte() {
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, manifest["count"].as_u64().unwrap());
    assert!(entries.len() >= 1150);
    let engine = Engine::new().unwrap();
    let failures: Vec<String> = entries
        .iter()
        .filter_map(|e| check(&engine, e).err())
        .collect();
    for f in failures.iter().take(15) {
        eprintln!("{f}\n");
    }
    assert!(
        failures.is_empty(),
        "{} of {} records differ",
        failures.len(),
        entries.len()
    );
}

#[test]
fn serializer_guard_fails_on_tampered_expectations() {
    let engine = Engine::new().unwrap();
    let manifest = manifest();
    let mut checked = 0;
    for original in manifest["entries"].as_array().unwrap().iter().step_by(17) {
        for field in ["yaml_sha256", "fasta_sha256", "gfa_sha256", "json_sha256"] {
            let mut tampered = original.clone();
            let good = tampered[field].as_str().unwrap().to_owned();
            let flipped = format!(
                "{}{}",
                if good.starts_with('0') { "1" } else { "0" },
                &good[1..]
            );
            tampered[field] = flipped.into();
            assert!(
                check(&engine, &tampered).is_err(),
                "tampered {field} accepted"
            );
            checked += 1;
        }
    }
    assert!(checked >= 100, "mutation sample too small: {checked}");
}
