// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Seeded differential test of the verify and validate entry points
//! (Tools#212 G1 follow-up, Tools#215): mutated inputs give the same report
//! through the buffer, the push stream at random splits, the reader (whole
//! and short reads), the file path, and the whole-input Validate API. The
//! property is in `differential/mod.rs`, shared with the `verify_paths` fuzz
//! target. `FH_DIFFERENTIAL_ROUNDS` raises the round count.

mod differential;

use differential::{CONTAINERS, MODES, Rng, check};
use fair_bioheaders_tools::{Engine, ops};
use std::io::Write;

const FHR: &str = "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0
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

/// `metadata` as a header with `prefix` and a correct checksum after
/// `preamble`, then `body`.
fn file(prefix: &str, preamble: &str, metadata: &str, body: &str) -> Vec<u8> {
    let header: String = metadata.lines().map(|l| format!("{prefix}{l}\n")).collect();
    let digest = ops::sha512_256_base64(format!("{preamble}{header}{body}").as_bytes());
    format!("{preamble}{header}{prefix}checksum: {digest}\n{body}").into_bytes()
}

fn gz(data: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

/// Valid and near-valid inputs for every container, plain and gzip.
fn seeds() -> Vec<Vec<u8>> {
    let mut plain = vec![
        file(";~", "", FHR, ">s\nACGT\nacgtn\n>t desc\nGG\n"),
        file(";~", "", FHR, ">s\r\nAC\r\n;~genome: late\r\n"),
        file(
            ";~",
            "",
            "schema: https://w3id.org/fair-bioheaders/fhp/v0.6.0\nname: p\n",
            ">p1\nMKV\n",
        ),
        file("#~", "", FHR, "S\ts1\tACGT\nL\ts1\t+\ts1\t-\t0M\n"),
        file(
            "#~",
            "##gff-version 3\n",
            FHR,
            "chr1\t.\tgene\t1\t2\t.\t+\t.\tID=g\n##FASTA\n>chr1\nAC\n",
        ),
        FHR.as_bytes().to_vec(),
        br#"{"schema": "https://w3id.org/fair-bioheaders/fhr/v0.6.0", "genome": "g", "a": [1, 2.5, null, true]}"#.to_vec(),
        b";~a: 1\n;~a: 2\n>s\nAC\n".to_vec(),
        b"\xef\xbb\xbf;~a: \xff\n".to_vec(),
        Vec::new(),
    ];
    let gzipped: Vec<_> = plain.iter().take(5).map(|p| gz(p)).collect();
    let mut members = gz(&plain[0][..40]);
    members.extend(gz(&plain[0][40..]));
    members.extend(gz(b""));
    plain.extend(gzipped);
    plain.push(members);
    plain
}

const INTERESTING: &[&[u8]] = &[
    b"\n",
    b"\r",
    b"\r\n",
    b";~",
    b"#~",
    b">",
    b"\x00",
    b"\xff",
    b"checksum: ",
    b"\x1f\x8b\x08\x00",
    b"{",
    b"\xef\xbb\xbf",
    b"##gff-version 3\n",
    b"##FASTA\n",
];

/// Up to four random edits; none half the time, so valid inputs stay in.
fn mutate(rng: &mut Rng, input: &[u8]) -> Vec<u8> {
    let mut data = input.to_vec();
    if rng.below(2) == 0 {
        return data;
    }
    for _ in 0..1 + rng.below(4) {
        let at = rng.below(data.len() + 1);
        match rng.below(5) {
            0 if !data.is_empty() => {
                let i = rng.below(data.len());
                data[i] = rng.next() as u8;
            }
            1 if !data.is_empty() => {
                let end = (at + rng.below(16)).min(data.len());
                data.drain(at.min(end)..end);
            }
            2 => {
                let piece = INTERESTING[rng.below(INTERESTING.len())];
                data.splice(at..at, piece.iter().copied());
            }
            3 if !data.is_empty() => {
                let from = rng.below(data.len());
                let len = rng.below(64).min(data.len() - from);
                let copy = data[from..from + len].to_vec();
                data.splice(at..at, copy);
            }
            _ => data.truncate(at),
        }
    }
    data
}

#[test]
fn every_entry_point_gives_the_same_report() {
    let rounds: usize = std::env::var("FH_DIFFERENTIAL_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3000);
    let engine = Engine::new().unwrap();
    let seeds = seeds();
    let dir = std::env::temp_dir().join(format!("fh-entry-points-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("input");
    let mut rng = Rng(0x5eed_9212);
    for round in 0..rounds {
        // Every mode and container in turn; the input and splits at random.
        let mode = MODES[round % MODES.len()];
        let container = CONTAINERS[(round / MODES.len()) % CONTAINERS.len()];
        let seed = &seeds[rng.below(seeds.len())];
        let input = mutate(&mut rng, seed);
        check(&engine, mode, container, &input, rng.next(), &path);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
