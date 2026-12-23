#![no_main]
//! specs/020 P9 (contracts/migrate.md M14.2 Fuzz): `migrate` on arbitrary
//! bytes with an arbitrary patch never panics, and is never `migrated`
//! unless the output verifies under its target and keeps the payload.
//!
//! Byte 0 selects the container (byte % 7); byte 1 splits the rest: the
//! first `byte1 * len / 256` bytes are the patch document (RFC 6902 JSON),
//! the remainder the input. Byte 2 bit 0 asks for `check_only`.
use fair_bioheaders_tools::migrate::{MigrateOptions, MigrateStatus, parse_patch};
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

fuzz_target!(|data: &[u8]| {
    let engine = ENGINE.get_or_init(|| Engine::new().unwrap());
    if data.len() < 3 {
        return;
    }
    let container = CONTAINERS[data[0] as usize % CONTAINERS.len()];
    let rest = &data[3..];
    let at = data[1] as usize * rest.len() / 256;
    let (patch, input) = rest.split_at(at);
    let mut options = MigrateOptions::default();
    options.check_only = data[2] & 1 == 1;
    if !patch.is_empty() {
        match parse_patch(engine, patch) {
            Ok(operations) => options.operations = operations,
            Err(_) => {}
        }
    }
    // Usage errors, out of memory and internal errors are allowed; panics
    // and aborts are not (the engine's guard turns a panic into Internal,
    // so an Internal error is checked for its message too).
    let migration = match engine.migrate_bytes(container, input, &options) {
        Ok(m) => m,
        Err(e) => {
            let text = e.to_string();
            assert!(!text.contains("migrate bug"), "{text}");
            assert!(!text.contains("panicked"), "{text}");
            return;
        }
    };
    if migration.status != MigrateStatus::Migrated {
        assert!(migration.output.is_none());
        return;
    }
    let Some(output) = migration.output.as_deref() else {
        assert!(options.check_only);
        return;
    };
    let read = migration.container.expect("a migrated container");
    let report = engine.verify_bytes(Operation::Verify, read, output).unwrap();
    assert!(report.is_valid(), "{:?}", report.first_error());
    if read != Container::MetadataYaml && read != Container::MetadataJson {
        let before = engine.strip_bytes(read, input).unwrap().0;
        let after = engine.strip_bytes(read, output).unwrap().0;
        assert_eq!(before, after, "payload changed");
        assert_eq!(
            report.checksum.and_then(|c| c.computed),
            migration.checksum_after
        );
    }
});
