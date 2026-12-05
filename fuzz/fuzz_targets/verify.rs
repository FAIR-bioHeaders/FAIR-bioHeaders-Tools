#![no_main]
//! Verification never panics, and a push stream fed in pieces gives the same
//! outcome as the whole input: the same report, or an error both ways. This
//! holds for Verify and Validate and for every container (Tools#214: gzip
//! errors, the GFF3 line-1 check and `Auto` sniffing each depended on the
//! pieces).
//!
//! Input: two selector bytes, then the data. The chunk size is 1-256 when
//! the second byte is 0, else up to about 128 KiB.
use fair_bioheaders_tools::{Container, Engine, Operation};
use libfuzzer_sys::fuzz_target;
use std::sync::OnceLock;

static ENGINE: OnceLock<Engine> = OnceLock::new();

const CONTAINERS: [Container; 7] = [
    Container::Auto,
    Container::Fasta,
    Container::FhpFasta,
    Container::Gfa,
    Container::Gff3,
    Container::MetadataYaml,
    Container::MetadataJson,
];

fuzz_target!(|input: &[u8]| {
    let [lo, hi, data @ ..] = input else {
        return;
    };
    let size = if *hi == 0 {
        usize::from(*lo) + 1
    } else {
        (usize::from(*hi) << 9) | usize::from(*lo)
    };
    let engine = ENGINE.get_or_init(|| Engine::new().unwrap());
    for op in [Operation::Verify, Operation::Validate] {
        for container in CONTAINERS {
            // Engine errors are allowed; panics and aborts are not.
            let whole = engine.verify_bytes(op, container, data);
            let mut stream = engine.stream(op, container);
            let mut fed = Ok(());
            for chunk in data.chunks(size) {
                if let Err(e) = stream.feed(chunk) {
                    fed = Err(e);
                    break;
                }
            }
            let chunked = fed.and_then(|()| stream.finish());
            assert_eq!(
                whole.is_ok(),
                chunked.is_ok(),
                "{op:?} {container:?}, chunk size {size}: {whole:?} / {chunked:?}"
            );
            if let (Ok(whole), Ok(chunked)) = (whole, chunked) {
                assert_eq!(whole, chunked, "{op:?} {container:?}, chunk size {size}");
            }
        }
    }
});
