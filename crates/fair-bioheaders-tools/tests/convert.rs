// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Convert behaviour beyond the parity manifest, on committed examples.

use fair_bioheaders_tools::{CombineError, Container, Engine};
use std::path::Path;

fn read(rel: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(rel),
    )
    .unwrap()
}

fn code(result: Result<fair_bioheaders_tools::Converted, CombineError>) -> String {
    match result {
        Err(CombineError::Rejected(d)) => d.code.to_owned(),
        other => panic!("expected a rejection, got {other:?}"),
    }
}

#[test]
fn round_trips_between_forms() {
    let engine = Engine::new().unwrap();
    let fasta = read("examples/example.fhr.fasta");
    let record = engine.read_metadata(Container::Fasta, &fasta).unwrap();
    for (to, back) in [
        (Container::MetadataJson, Container::MetadataJson),
        (Container::MetadataYaml, Container::MetadataYaml),
        (Container::Gfa, Container::Gfa),
        (Container::Fasta, Container::Fasta),
    ] {
        let out = engine.convert_value(&record, to).unwrap();
        assert_eq!(out.header_type, "FHR");
        assert_eq!(
            engine.read_metadata(back, &out.output).unwrap(),
            record,
            "{to:?}"
        );
    }
    let json = engine
        .convert_value(&record, Container::MetadataJson)
        .unwrap()
        .output;
    assert!(json.starts_with(b"{\n  \"schema\": ") && json.ends_with(b"\n}\n"));
}

#[test]
fn gff3_output_starts_with_the_version_line() {
    let engine = Engine::new().unwrap();
    let gff3 = read("examples/r4-current/fhgff3/annotation.fhgff3.gff3");
    let out = engine
        .convert_bytes(&gff3, Container::Gff3, Container::Gff3)
        .unwrap();
    assert!(out.output.starts_with(b"##gff-version 3\n#~schema: "));
    // FHGFF3 metadata cannot ride in FASTA or GFA (R17), after validation.
    for to in [Container::Fasta, Container::Gfa] {
        assert_eq!(
            code(engine.convert_bytes(&gff3, Container::Gff3, to)),
            "R17.container-mismatch"
        );
    }
    assert!(matches!(
        engine.convert_bytes(&gff3, Container::Gff3, Container::Auto),
        Err(CombineError::Engine(_))
    ));
}

#[test]
fn invalid_records_are_rejected_before_writing() {
    let engine = Engine::new().unwrap();
    let mut record = engine
        .read_metadata(Container::Fasta, &read("examples/example.fhr.fasta"))
        .unwrap();
    if let fair_bioheaders_tools::Value::Object(items) = &mut record {
        items.retain(|(k, _)| k != "checksum");
    }
    let rejected = code(engine.convert_value(&record, Container::MetadataYaml));
    assert!(rejected.starts_with("SCHEMA."), "{rejected}");
}
