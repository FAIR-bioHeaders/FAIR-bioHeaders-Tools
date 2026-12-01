#![no_main]
//! W2 writers (Tools#214): convert, combine and vitalStats must not panic
//! on any input, and what the YAML and JSON writers write must read back
//! to the same document.
use fair_bioheaders_tools::{Container, Engine};
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

static ENGINE: OnceLock<Engine> = OnceLock::new();

const FORMS: [Container; 5] = [
    Container::MetadataYaml,
    Container::MetadataJson,
    Container::Fasta,
    Container::Gfa,
    Container::Gff3,
];

fuzz_target!(|data: &[u8]| {
    let engine = ENGINE.get_or_init(|| Engine::new().unwrap());
    for from in FORMS {
        // Engine errors and rejections are allowed; panics and aborts are not.
        let Ok(record) = engine.read_metadata(from, data) else {
            continue;
        };
        for to in FORMS {
            if let Ok(converted) = engine.convert_value(&record, to) {
                // The written document reads back and writes identically.
                let again = engine
                    .convert_bytes(&converted.output, to, to)
                    .expect("a converted document converts again");
                assert_eq!(again.output, converted.output, "{from:?} -> {to:?}");
            }
        }
        for sequence in [Container::Fasta, Container::Gfa, Container::Gff3] {
            let _ = engine.combine_value(&record, data, sequence);
        }
    }
    let _ = engine.vital_stats_bytes(data);
});
