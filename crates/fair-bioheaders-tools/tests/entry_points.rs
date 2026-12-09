// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Seeded differential test of the verify and validate entry points
//! (Tools#212 G1 follow-up, Tools#215): mutated inputs give the same report
//! through the buffer, the push stream at random splits, the reader (whole
//! and short reads), the file path, and the whole-input Validate API. The
//! property is in `differential/mod.rs`, shared with the `verify_paths` fuzz
//! target. `FH_DIFFERENTIAL_ROUNDS` raises the round count.
//! `large_inputs_agree` crosses the engine's 64 KiB feed, 1 MiB read and
//! 64 KiB sniff boundaries, which the mutated inputs never reach.

mod differential;

use differential::{CONTAINERS, MODES, Rng, check};
use fair_bioheaders_tools::{Container, Engine, ops};
use std::io::Write;
use std::path::PathBuf;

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

/// A complete FHGFF3 header (with a genome link), without its checksum.
const FHGFF3: &str = "schema: https://w3id.org/fair-bioheaders/fhgff3/v0.6.0
schemaVersion: '1.2'
annotation: Synthetic annotation
taxon:
  name: Homo sapiens
  uri: https://identifiers.org/taxonomy:9606
version: 1.0.0
metadataAuthor:
- name: A
dateCreated: '2026-10-13'
derivedFrom:
- headerType: FHR
  checksum: k7IftMpykWVPXoehiI6uhpUZr8wo4lnQUSopnjRo7kA=
  relationship: annotates
";

/// A metadata file's `checksum` is a well-formed digest of the sequence
/// file it describes; it is not computed over the metadata itself.
const DIGEST: &str = "k7IftMpykWVPXoehiI6uhpUZr8wo4lnQUSopnjRo7kA=";

/// The verified FHP protein FASTA fixture.
const FHP_FASTA: &[u8] = include_bytes!("../../../examples/fhp/example.fhp.fasta");

/// `metadata` as a header with `prefix` and a correct checksum after
/// `preamble`, then `body`.
fn file(prefix: &str, preamble: &str, metadata: &str, body: &str) -> Vec<u8> {
    let header: String = metadata.lines().map(|l| format!("{prefix}{l}\n")).collect();
    let digest = ops::sha512_256_base64(format!("{preamble}{header}{body}").as_bytes());
    format!("{preamble}{header}{prefix}checksum: {digest}\n{body}").into_bytes()
}

fn gz_at(data: &[u8], level: flate2::Compression) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), level);
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn gz(data: &[u8]) -> Vec<u8> {
    gz_at(data, flate2::Compression::fast())
}

fn gz_stored(data: &[u8]) -> Vec<u8> {
    gz_at(data, flate2::Compression::none())
}

const GFF3_BODY: &str = "chr1\t.\tgene\t1\t2\t.\t+\t.\tID=g\n##FASTA\n>chr1\nAC\n";

fn json_record() -> String {
    format!(
        r#"{{"schema": "https://w3id.org/fair-bioheaders/fhr/v0.6.0", "schemaVersion": "2.1", "genome": "g", "taxon": {{"name": "Homo sapiens", "uri": "https://identifiers.org/taxonomy:9606"}}, "version": "0.0.1", "metadataAuthor": [{{"name": "A"}}], "assemblyAuthor": [{{"name": "B"}}], "dateCreated": "2022-03-21", "masking": "soft-masked", "checksum": "{DIGEST}"}}"#
    )
}

/// Valid inputs for every container (the first six, then gzipped
/// sequence files), and near-valid ones.
fn seeds() -> Vec<Vec<u8>> {
    let mut plain = vec![
        file(";~", "", FHR, ">s\nACGT\nacgtn\n>t desc\nGG\n"),
        FHP_FASTA.to_vec(),
        file("#~", "", FHR, "S\ts1\tACGT\nL\ts1\t+\ts1\t-\t0M\n"),
        file("#~", "##gff-version 3\n", FHGFF3, GFF3_BODY),
        format!("{FHR}checksum: {DIGEST}\n").into_bytes(),
        json_record().into_bytes(),
        file(";~", "", FHR, ">s\r\nAC\r\n;~genome: late\r\n"),
        file("#~", "##gff-version 3\n", FHR, GFF3_BODY),
        FHR.as_bytes().to_vec(),
        br#"{"schema": "https://w3id.org/fair-bioheaders/fhr/v0.6.0", "genome": "g", "a": [1, 2.5, null, true]}"#.to_vec(),
        b";~a: 1\n;~a: 2\n>s\nAC\n".to_vec(),
        b"\xef\xbb\xbf;~a: \xff\n".to_vec(),
        Vec::new(),
    ];
    let gzipped: Vec<_> = plain.iter().take(4).map(|p| gz(p)).collect();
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

/// A scratch directory, removed when dropped (also on a failed assertion).
struct ScratchDir(PathBuf);

impl ScratchDir {
    fn new(name: &str) -> ScratchDir {
        let dir = std::env::temp_dir().join(format!("fh-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        ScratchDir(dir)
    }

    fn file(&self) -> PathBuf {
        self.0.join("input")
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn every_entry_point_gives_the_same_report() {
    let rounds: usize = std::env::var("FH_DIFFERENTIAL_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3000);
    let engine = Engine::new().unwrap();
    let seeds = seeds();
    let dir = ScratchDir::new("entry-points");
    let path = dir.file();
    let mut rng = Rng(0x5eed_9212);
    let mut valid = [false; CONTAINERS.len()];
    for round in 0..rounds {
        // Every mode and container in turn; the input and splits at random.
        let mode = MODES[round % MODES.len()];
        let c = (round / MODES.len()) % CONTAINERS.len();
        let seed = &seeds[rng.below(seeds.len())];
        let input = mutate(&mut rng, seed);
        let report = check(&engine, mode, CONTAINERS[c], &input, rng.next(), &path);
        valid[c] |= report.is_ok_and(|r| r.is_valid());
    }
    // The valid path of every container was compared too. Checked only at
    // the default round count or more: fewer rounds (a quick local
    // FH_DIFFERENTIAL_ROUNDS run) may miss a container's valid seed.
    if rounds >= 3000 {
        for (c, valid) in CONTAINERS.iter().zip(valid) {
            assert!(valid, "{c:?} never reached Valid");
        }
    }
}

/// Exactly `n` bytes of FASTA records (`n` at least 4), 60 bases a line.
fn fasta_body(n: usize, rng: &mut Rng) -> String {
    residues(n, rng, b"ACGT")
}

/// Exactly `n` bytes of one FASTA record of `alphabet`, 60 a line.
fn residues(n: usize, rng: &mut Rng, alphabet: &[u8]) -> String {
    let mut s = String::from(">s\n");
    while s.len() < n - 1 {
        if (s.len() - 3) % 61 == 60 {
            s.push('\n');
        } else {
            s.push(char::from(alphabet[rng.below(alphabet.len())]));
        }
    }
    s.push('\n');
    s
}

/// IUPAC nucleotide codes: random ones compress poorly at the fast level
/// (to about 0.9), so a compressed gzip of a few MiB is still over 1 MiB.
const IUPAC: &[u8] = b"ACGTURYKMSWBDHVN";

/// A FASTA file of exactly `n` bytes.
fn fasta_of(n: usize, rng: &mut Rng) -> Vec<u8> {
    let header = file(";~", "", FHR, "").len();
    file(";~", "", FHR, &fasta_body(n - header, rng))
}

/// A GFA file with one segment, of exactly `n` bytes.
fn gfa_of(n: usize, rng: &mut Rng) -> Vec<u8> {
    let header = file("#~", "", FHR, "S\ts1\t\n").len();
    let sequence: String = (0..n - header)
        .map(|_| char::from(b"ACGT"[rng.below(4)]))
        .collect();
    file("#~", "", FHR, &format!("S\ts1\t{sequence}\n"))
}

/// An FHP protein FASTA file (the fixture's header) of exactly `n` bytes.
fn fhp_of(n: usize, rng: &mut Rng) -> Vec<u8> {
    let metadata: String = std::str::from_utf8(FHP_FASTA)
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix(";~"))
        .filter(|l| !l.starts_with("checksum:"))
        .map(|l| format!("{l}\n"))
        .collect();
    let header = file(";~", "", &metadata, "").len();
    let body = residues(n - header, rng, b"ACDEFGHIKLMNPQRSTVWY");
    file(";~", "", &metadata, &body)
}

/// A GFF3 file with an `##FASTA` tail, of exactly `n` bytes.
fn gff3_of(n: usize, rng: &mut Rng) -> Vec<u8> {
    let features = "chr1\t.\tgene\t1\t2\t.\t+\t.\tID=g\n##FASTA\n";
    let header = file("#~", "##gff-version 3\n", FHGFF3, features).len();
    let body = format!("{features}{}", fasta_body(n - header, rng));
    file("#~", "##gff-version 3\n", FHGFF3, &body)
}

/// Inputs across the engine's 64 KiB feed (`FEED_CHUNK`), 1 MiB read
/// (`READ_CHUNK`, the reader's buffer) and 64 KiB sniff (`SNIFF_LIMIT`)
/// boundaries, in every mode, each read as its own container and as `Auto`.
#[test]
fn large_inputs_agree() {
    const K64: usize = 64 << 10;
    const M1: usize = 1 << 20;
    let engine = Engine::new().unwrap();
    let dir = ScratchDir::new("entry-points-large");
    let path = dir.file();
    let mut rng = Rng(0x1a29_e215);
    let mut inputs: Vec<(String, Vec<u8>, Container)> = Vec::new();
    for n in [K64 - 1, K64, K64 + 1, M1 - 1, M1 + 1, 3 * M1 + 7] {
        inputs.push((
            format!("fasta {n}"),
            fasta_of(n, &mut rng),
            Container::Fasta,
        ));
    }
    // Stored (uncompressed) gzip, so the compressed input crosses the
    // boundaries too.
    for n in [K64 + 1, M1 + 1] {
        let data = gz_stored(&fasta_of(n, &mut rng));
        inputs.push((format!("gzip fasta {n}"), data, Container::Fasta));
    }
    // Compressed multi-member gzip, both its compressed and its decoded
    // bytes crossing 64 KiB and 1 MiB: 2.5 MiB of IUPAC codes compress to
    // about 2.2 MiB, in members of 384 KiB of input each.
    let header = file(";~", "", FHR, "").len();
    let plain = file(
        ";~",
        "",
        FHR,
        &residues((5 << 19) - header, &mut rng, IUPAC),
    );
    let members: Vec<u8> = plain.chunks(384 << 10).flat_map(gz).collect();
    assert!(members.len() > M1 + K64, "{}", members.len());
    inputs.push(("gzip members".into(), members, Container::Fasta));
    for n in [K64 - 1, K64 + 1, M1 + 1] {
        inputs.push((format!("gff3 {n}"), gff3_of(n, &mut rng), Container::Gff3));
    }
    for n in [K64 + 1, M1 + 1] {
        inputs.push((format!("gfa {n}"), gfa_of(n, &mut rng), Container::Gfa));
    }
    let fhp = fhp_of(K64 + 1, &mut rng);
    inputs.push(("fhp 64 KiB + 1".into(), fhp, Container::FhpFasta));
    // Leading blank lines around the sniff limit before a JSON record.
    for n in [K64 - 1, K64, K64 + 1] {
        let data = format!("{}{}", "\n".repeat(n), json_record()).into_bytes();
        inputs.push((
            format!("json after {n} blanks"),
            data,
            Container::MetadataJson,
        ));
    }
    for (i, (name, data, container)) in inputs.iter().enumerate() {
        let container = if i % 2 == 0 {
            *container
        } else {
            Container::Auto
        };
        for mode in MODES {
            let seed = rng.next();
            let report = check(&engine, mode, container, data, seed, &path);
            // Each is valid, so the whole input is read on every path.
            assert!(
                report.as_ref().is_ok_and(|r| r.is_valid()),
                "{name}: {mode:?} {container:?}: {report:?}"
            );
        }
    }
}
