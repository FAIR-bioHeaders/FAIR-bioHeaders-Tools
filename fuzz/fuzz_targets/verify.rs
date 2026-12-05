#![no_main]
//! Verification never panics, and for FASTA a push stream fed in pieces gives
//! the same report as the whole input (Tools#214: a gzip error and a late
//! header line were reported in an order that depended on the pieces). GFF3
//! is not compared yet: its line-1 (G1) check still depends on the pieces
//! when line 1 starts with blanks (reported on Tools#214).
use fair_bioheaders_tools::{Container, Engine, Operation};
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

static ENGINE: OnceLock<Engine> = OnceLock::new();

fuzz_target!(|data: &[u8]| {
    let engine = ENGINE.get_or_init(|| Engine::new().unwrap());
    let size = data.len() % 13 + 1;
    for container in [Container::Auto, Container::Fasta, Container::Gff3, Container::MetadataYaml, Container::MetadataJson] {
        // Engine errors are allowed; panics and aborts are not.
        let whole = engine.verify_bytes(Operation::Verify, container, data);
        let mut stream = engine.stream(Operation::Verify, container);
        let mut fed = Ok(());
        for chunk in data.chunks(size) {
            if let Err(e) = stream.feed(chunk) {
                fed = Err(e);
                break;
            }
        }
        let chunked = fed.and_then(|()| stream.finish());
        if container != Container::Fasta {
            continue;
        }
        if let (Ok(whole), Ok(chunked)) = (whole, chunked) {
            assert_eq!(whole, chunked, "{container:?}, chunk size {size}");
        }
    }
});
