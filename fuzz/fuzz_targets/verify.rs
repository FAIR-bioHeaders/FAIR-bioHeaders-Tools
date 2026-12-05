#![no_main]
//! Verification never panics, and a push stream fed in pieces gives the same
//! report as the whole input, for every container (Tools#214: gzip errors,
//! the GFF3 line-1 check and `Auto` sniffing each depended on the pieces).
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
        if let (Ok(whole), Ok(chunked)) = (whole, chunked) {
            assert_eq!(whole, chunked, "{container:?}, chunk size {size}");
        }
    }
});
