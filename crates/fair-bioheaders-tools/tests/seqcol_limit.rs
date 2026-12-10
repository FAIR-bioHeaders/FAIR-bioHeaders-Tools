// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The SeqCol collection's own limit, `seqcol_memory_bytes` (specs/019): its
//! default (2 GiB), lowering and raising it, its boundary, and that it and
//! `in_memory_decompressed_bytes` bound separate things.

use fair_bioheaders_tools::seqcol::{DOCUMENT_BYTES, RECORD_BYTES};
use fair_bioheaders_tools::{
    Container, Engine, EngineBuilder, EngineError, LimitKind, Operation, Outcome, SeqColError, ops,
};
use std::io::Write;

const FHR21: &str = "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0
schemaVersion: '2.1'
genome: Synthetic genome
taxon:
  name: Homo sapiens
  uri: https://identifiers.org/taxonomy:9606
version: '0.0.1'
metadataAuthor:
- name: A
assemblyAuthor:
- name: B
dateCreated: '2022-03-21'
masking: soft-masked
";

/// A FASTA file with `metadata` as its header and a correct checksum.
fn fasta(metadata: &str, body: &str) -> Vec<u8> {
    let header: String = metadata.lines().map(|l| format!(";~{l}\n")).collect();
    let covered = format!("{header}{body}");
    let digest = ops::sha512_256_base64(covered.as_bytes());
    format!("{header};~checksum: {digest}\n{body}").into_bytes()
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gz.write_all(data).unwrap();
    gz.finish().unwrap()
}

fn applied(engine: &Engine, name: &str) -> Option<(u64, bool)> {
    engine
        .provenance()
        .limits_applied
        .iter()
        .find(|(n, _, _)| n == name)
        .map(|(_, v, r)| (*v, *r))
}

/// The outcome of a SeqCol, whole and read through `seqcol_reader`.
fn seqcol(engine: &Engine, input: &[u8]) -> String {
    let whole = engine.seqcol_bytes(input);
    let read = engine.seqcol_reader(input);
    let show = |r: Result<fair_bioheaders_tools::SeqCol, SeqColError>| match r {
        Ok(c) => format!("ok {}", c.names.len()),
        Err(SeqColError::Limit(d)) => format!("limit {}: {}", d.code, d.message),
        Err(SeqColError::Framing(d)) => format!("framing {}", d.code),
        Err(e) => format!("{e:?}"),
    };
    let (whole, read) = (show(whole), show(read));
    assert_eq!(whole, read);
    whole
}

#[test]
fn the_kind_is_appended_with_a_2_gib_default() {
    // Appended, so the C ABI's integer kinds 0-9 keep their meaning.
    assert_eq!(LimitKind::ALL.len(), 11);
    assert_eq!(LimitKind::ALL[10], LimitKind::SeqColMemoryBytes);
    assert_eq!(LimitKind::ALL[5], LimitKind::InMemoryDecompressedBytes);
    assert_eq!(LimitKind::SeqColMemoryBytes.as_str(), "seqcol_memory_bytes");
    let engine = Engine::new().unwrap();
    assert_eq!(
        applied(&engine, "seqcol_memory_bytes"),
        Some((1 << 31, false))
    );
    // The general in-memory bound is unchanged.
    assert_eq!(
        applied(&engine, "in_memory_decompressed_bytes"),
        Some((1 << 30, false))
    );
    let names: Vec<&str> = engine
        .provenance()
        .limits_applied
        .iter()
        .map(|(n, _, _)| n.as_str())
        .collect();
    assert_eq!(names.last(), Some(&"seqcol_memory_bytes"));
}

#[test]
fn lowering_and_raising() {
    let lowered = EngineBuilder::new()
        .limit(LimitKind::SeqColMemoryBytes, 4096)
        .build()
        .unwrap();
    assert_eq!(
        applied(&lowered, "seqcol_memory_bytes"),
        Some((4096, false))
    );
    // The default itself may be set without raising.
    let same = EngineBuilder::new()
        .limit(LimitKind::SeqColMemoryBytes, 1 << 31)
        .build()
        .unwrap();
    assert_eq!(
        applied(&same, "seqcol_memory_bytes"),
        Some((1 << 31, false))
    );
    // Above the default needs raise_limit, which provenance records.
    match EngineBuilder::new()
        .limit(LimitKind::SeqColMemoryBytes, (1 << 31) + 1)
        .build()
    {
        Err(EngineError::InvalidArgument { message }) => assert_eq!(
            message,
            "limit seqcol_memory_bytes = 2147483649 is above the specification value 2147483648; \
             use raise_limit"
        ),
        other => panic!("{other:?}"),
    }
    let raised = EngineBuilder::new()
        .raise_limit(LimitKind::SeqColMemoryBytes, 3 << 30)
        .build()
        .unwrap();
    assert_eq!(
        applied(&raised, "seqcol_memory_bytes"),
        Some((3 << 30, true))
    );
    assert!(matches!(
        EngineBuilder::new()
            .limit(LimitKind::SeqColMemoryBytes, 0)
            .build(),
        Err(EngineError::InvalidArgument { .. })
    ));
}

#[test]
fn the_boundary_through_the_engine() {
    // 1,000 records with 1-byte names, plain and gzip, whole and read.
    let records = b">r\nA\n".repeat(1_000);
    let fits = DOCUMENT_BYTES + 1_000 * (RECORD_BYTES + 2) + 8;
    for input in [records.clone(), gzip(&records)] {
        let at = EngineBuilder::new()
            .limit(LimitKind::SeqColMemoryBytes, fits)
            .build()
            .unwrap();
        assert_eq!(seqcol(&at, &input), "ok 1000");
        let below = EngineBuilder::new()
            .limit(LimitKind::SeqColMemoryBytes, fits - 1)
            .build()
            .unwrap();
        let max = fits - 1;
        assert_eq!(
            seqcol(&below, &input),
            format!(
                "limit LIMIT.seqcol-memory-bytes: the sequence collection needs more than the \
                 seqcol_memory_bytes limit of {max} bytes at record 1000 (each record counts \
                 {RECORD_BYTES} bytes and twice its name's bytes as JSON); raise the \
                 seqcol_memory_bytes limit to compute it"
            )
        );
    }
}

#[test]
fn in_memory_decompressed_bytes_no_longer_bounds_a_collection() {
    // 20,000 records (about 5.2 MB as counted) under a 64 KiB
    // in_memory_decompressed_bytes: computed, plain and gzip.
    let records = b">r\nA\n".repeat(20_000);
    let small_memory = EngineBuilder::new()
        .limit(LimitKind::InMemoryDecompressedBytes, 64 << 10)
        .build()
        .unwrap();
    for input in [records.clone(), gzip(&records)] {
        assert_eq!(seqcol(&small_memory, &input), "ok 20000");
    }
    // It still bounds the FHR header lines the strip stage holds before the
    // collection starts: the framer's limit, its code and message unchanged.
    let mut header = String::new();
    for i in 0..600 {
        header.push_str(&format!(";~key{i}: {}\n", "v".repeat(40)));
    }
    header.push_str(">s\nACGT\n");
    let out = seqcol(&small_memory, header.as_bytes());
    assert_eq!(out, "framing LIMIT.in-memory-decompressed-bytes");
}

#[test]
fn seqcol_memory_bytes_does_not_bound_anything_else() {
    // A tiny seqcol_memory_bytes changes no verify report and no buffered-input
    // bound: only provenance differs.
    let tiny = EngineBuilder::new()
        .limit(LimitKind::SeqColMemoryBytes, 1)
        .build()
        .unwrap();
    let default = Engine::new().unwrap();
    let body = format!(">s\n{}\n", "ACGT".repeat(1 << 16));
    let file = fasta(FHR21, &body);
    for op in [Operation::Validate, Operation::Verify] {
        for input in [file.clone(), gzip(&file)] {
            let a = tiny.verify_bytes(op, Container::Fasta, &input).unwrap();
            let b = default.verify_bytes(op, Container::Fasta, &input).unwrap();
            assert_eq!(a.outcome, Outcome::Valid);
            assert_eq!(a.outcome, b.outcome);
            assert_eq!(a.diagnostics, b.diagnostics);
            assert_eq!(a.layers, b.layers);
        }
    }
    // in_memory_decompressed_bytes still gives its own code for buffered
    // metadata, whatever seqcol_memory_bytes is.
    for seqcol_memory_bytes in [1, 1 << 31] {
        let e = EngineBuilder::new()
            .limit(LimitKind::InMemoryDecompressedBytes, 100)
            .limit(LimitKind::SeqColMemoryBytes, seqcol_memory_bytes)
            .build()
            .unwrap();
        let report = e
            .verify_bytes(Operation::Verify, Container::MetadataYaml, FHR21.as_bytes())
            .unwrap();
        assert_eq!(
            report.first_error().unwrap().code,
            "LIMIT.in-memory-decompressed-bytes"
        );
    }
    // And a tiny seqcol_memory_bytes stops even one record.
    assert!(seqcol(&tiny, b">r\nA\n").starts_with("limit LIMIT.seqcol-memory-bytes: "));
}
