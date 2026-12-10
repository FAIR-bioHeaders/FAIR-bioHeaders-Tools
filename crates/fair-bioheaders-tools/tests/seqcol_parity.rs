// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! SeqCol parity (Tools#214, W6 slice A, inventory row 17): the reference
//! chain of the 2026-11-27 ruling (refget 0.14.0 + gtars 0.12.0,
//! `seqcol_digest(fasta_to_seqcol_dict(path))`), captured as DATA in
//! `corpus/seqcol-parity.json` by
//! `specs/012-w6-seqcol-digest/parity/generate_seqcol_parity.py`.
//!
//! Every entry's level-0 digest, level-1 digests and record count (and, for
//! the named synthetic cases, the level-2 arrays) must equal the
//! reference's, or its error must be the reference's `OSError` text. Each
//! input is also read a few bytes at a time, which must not change the
//! outcome. The remaining differences are pinned by class and count in
//! [`EXPECTED_DIVERGENCES`]; each is one where the engine refuses an input
//! the FHR framing rules refuse, or names a gzip error in its own words.
//!
//! The ruling's four parity vectors are checked from their committed
//! level-1 data always, and from the NCBI files when `FH_SEQCOL_NCBI` names
//! a directory holding them.

mod corpus;

use data_encoding::BASE64;
use fair_bioheaders_tools::seqcol::SeqColLevel1;
use fair_bioheaders_tools::{Engine, SeqCol, SeqColError};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// The reference's exception text for a failed read: gtars's
/// `Error processing FASTA file: ` and the I/O error.
const REFERENCE_ERROR: &str = "OSError: Error processing FASTA file: ";

/// How to regenerate the manifest, for failure messages.
const REGENERATE: &str = "if the corpus or the toolkit's FASTA files changed on purpose, regenerate \
     tests/corpus/seqcol-parity.json with \
     specs/012-w6-seqcol-digest/parity/generate_seqcol_parity.py (see its docstring) and update \
     the pinned counts here";

fn resolve(rel: &str) -> Option<PathBuf> {
    let p = match rel.strip_prefix("{REPO}/") {
        Some(r) => Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(r),
        None => {
            let (dir, rest) = rel.strip_prefix("{CORP}/")?.split_once('/')?;
            let env = match dir {
                "spec-34bbe21a" => "FH_SPEC_34BBE21A",
                "spec-v060" => "FH_SPEC_V060",
                _ => return None,
            };
            PathBuf::from(std::env::var_os(env)?).join(rest)
        }
    };
    p.exists().then_some(p)
}

/// A reader that yields at most `size` bytes per read.
struct Trickle<'a> {
    data: &'a [u8],
    size: usize,
}

impl std::io::Read for Trickle<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let n = self.data.len().min(self.size).min(buffer.len());
        buffer[..n].copy_from_slice(&self.data[..n]);
        self.data = &self.data[n..];
        Ok(n)
    }
}

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// BGZF: gzip members with the `BC` extra field, then the EOF block.
fn bgzf(data: &[u8], block: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut pieces: Vec<&[u8]> = data.chunks(block).collect();
    pieces.push(b"");
    for piece in pieces {
        let mut encoder =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        encoder.write_all(piece).unwrap();
        let body = encoder.finish().unwrap();
        let size = 12 + 6 + body.len() + 8;
        out.extend_from_slice(b"\x1f\x8b\x08\x04\x00\x00\x00\x00\x00\xff\x06\x00BC\x02\x00");
        out.extend_from_slice(&u16::try_from(size - 1).unwrap().to_le_bytes());
        out.extend_from_slice(&body);
        let mut crc = flate2::Crc::new();
        crc.update(piece);
        out.extend_from_slice(&crc.sum().to_le_bytes());
        out.extend_from_slice(&u32::try_from(piece.len()).unwrap().to_le_bytes());
    }
    out
}

fn b64(value: &serde_json::Value) -> Vec<u8> {
    BASE64.decode(value.as_str().unwrap().as_bytes()).unwrap()
}

fn input(entry: &serde_json::Value) -> Result<Vec<u8>, String> {
    if let Some(data) = entry.get("input_base64") {
        return Ok(b64(data));
    }
    if let Some(recipe) = entry.get("input_repeat") {
        let mut data = b64(&recipe["head"]);
        data.extend(b64(&recipe["unit"]).repeat(recipe["times"].as_u64().unwrap() as usize));
        data.extend(b64(&recipe["tail"]));
        return Ok(match recipe["compression"].as_str() {
            Some("gzip") => gzip(&data),
            Some("bgzf") => bgzf(&data, 65280),
            _ => data,
        });
    }
    let rel = entry["file"].as_str().unwrap();
    let bytes = std::fs::read(resolve(rel).ok_or_else(|| format!("unresolvable {rel}: set FH_SPEC_V060 and FH_SPEC_34BBE21A to the pinned corpora; {REGENERATE}"))?)
        .map_err(|e| e.to_string())?;
    if corpus::sha256_hex(&bytes) != entry["sha256"].as_str().unwrap() {
        return Err(format!(
            "{rel}: input bytes drift from the manifest; {REGENERATE}"
        ));
    }
    Ok(bytes)
}

fn label(entry: &serde_json::Value) -> String {
    entry
        .get("file")
        .and_then(|f| f.as_str())
        .map(str::to_owned)
        .unwrap_or_else(|| {
            let shown = input(entry).unwrap_or_default();
            format!(
                "(synthetic) {:?}",
                String::from_utf8_lossy(&shown[..shown.len().min(60)])
            )
        })
}

fn result_json(collection: &SeqCol, arrays: bool) -> serde_json::Value {
    let level1 = collection.level1();
    let mut value = serde_json::json!({
        "count": collection.names.len(),
        "digest": level1.digest(),
        "level1": {
            "names": level1.names,
            "lengths": level1.lengths,
            "sequences": level1.sequences,
        },
    });
    if arrays {
        value["arrays"] = serde_json::json!({
            "names": collection.names,
            "lengths": collection.lengths,
            "sequences": collection.sequences,
        });
    }
    value
}

/// The engine's outcome, read `size` bytes at a time (`None`: all at once).
fn observed(engine: &Engine, bytes: &[u8], size: Option<usize>) -> Result<SeqCol, SeqColError> {
    match size {
        None => engine.seqcol_bytes(bytes),
        Some(size) => engine.seqcol_reader(Trickle { data: bytes, size }),
    }
}

/// The outcome's shape for comparing chunked reads: the collection, or the
/// error kind and its code or message.
fn outcome_key(outcome: &Result<SeqCol, SeqColError>) -> String {
    match outcome {
        Ok(c) => format!("ok {} {:?}", result_json(c, true), c.warnings),
        Err(SeqColError::Data(m)) => format!("data {m}"),
        Err(SeqColError::Framing(d)) => format!("framing {}", d.code),
        Err(SeqColError::Limit(d)) => format!("limit {}", d.code),
        Err(SeqColError::OutOfMemory(m)) => format!("out of memory {m}"),
        Err(SeqColError::Engine(e)) => format!("engine {e}"),
    }
}

/// The input, gzip decoded as far as it decodes.
fn decoded(bytes: &[u8]) -> Vec<u8> {
    if !bytes.starts_with(b"\x1f\x8b") {
        return bytes.to_vec();
    }
    let mut out = Vec::new();
    // A decoding error ends the data; what decoded before it is kept.
    let _ = std::io::Read::read_to_end(&mut flate2::read::MultiGzDecoder::new(bytes), &mut out);
    out
}

/// Whether a `;~` line follows a record line (lines split at LF, CRLF and
/// CR, as FHR framing splits them): FORMAT.md R10.
fn late_header(bytes: &[u8]) -> bool {
    let data = decoded(bytes);
    let mut seen_record = false;
    for line in data.split(|&b| b == b'\n' || b == b'\r') {
        if line.starts_with(b">") {
            seen_record = true;
        } else if seen_record && line.starts_with(b";~") {
            return true;
        }
    }
    false
}

/// Whether a `;~` line before the first record ends in CR alone (lines
/// split at LF, CRLF and CR, as FHR framing splits them).
fn cr_header(bytes: &[u8]) -> bool {
    let data = decoded(bytes);
    let mut rest = &data[..];
    while !rest.is_empty() && !rest.starts_with(b">") {
        let end = rest
            .iter()
            .position(|&b| b == b'\r' || b == b'\n')
            .unwrap_or(rest.len());
        let lone_cr = rest.get(end) == Some(&b'\r') && rest.get(end + 1) != Some(&b'\n');
        if lone_cr && rest.starts_with(b";~") {
            return true;
        }
        let skip = match (rest.get(end), rest.get(end + 1)) {
            (Some(b'\r'), Some(b'\n')) => 2,
            (Some(_), _) => 1,
            (None, _) => 0,
        };
        rest = &rest[end + skip..];
    }
    false
}

/// Compare one entry; `Ok(None)` is exact parity, `Ok(Some(class))` a
/// documented divergence of that class.
fn check(engine: &Engine, entry: &serde_json::Value) -> Result<Option<&'static str>, String> {
    let bytes = input(entry)?;
    let got = observed(engine, &bytes, None);
    for size in [1, 2, 3, 7, 64, 65_537] {
        let chunked = observed(engine, &bytes, Some(size));
        if outcome_key(&chunked) != outcome_key(&got) {
            return Err(format!(
                "{}: reading {size} bytes at a time changes the outcome",
                label(entry)
            ));
        }
    }
    let differs = |got: String| {
        Err(format!(
            "{}: differs\n  engine:    {got}\n  reference: {entry}",
            label(entry)
        ))
    };
    // The lone-CR warning: exactly when what follows the header has a line
    // ending of CR alone.
    if let Ok(collection) = &got {
        let (payload, _) = engine
            .strip_bytes(fair_bioheaders_tools::Container::Fasta, &bytes)
            .map_err(|e| format!("strip: {e:?}"))?;
        let lone = payload
            .iter()
            .enumerate()
            .any(|(i, &b)| b == b'\r' && payload.get(i + 1) != Some(&b'\n'));
        let warned = collection.warnings == [fair_bioheaders_tools::seqcol::LONE_CR];
        if lone != warned || (!lone && !collection.warnings.is_empty()) {
            return Err(format!(
                "{}: lone CR {lone}, warnings {:?}",
                label(entry),
                collection.warnings
            ));
        }
    }
    let expected_error = entry.get("error").and_then(|e| e.as_str());
    let not_utf8 = format!(
        "{REFERENCE_ERROR}{}",
        fair_bioheaders_tools::seqcol::NOT_UTF8
    );
    match (&got, expected_error) {
        (Ok(collection), _) => {
            let observed = result_json(collection, entry.get("arrays").is_some());
            if expected_error.is_none() && expected_result(entry) == observed {
                return Ok(None);
            }
            // Where the engine reads a different FASTA than the reference,
            // it must give the reference's result on the FHR payload (gzip
            // decoded, the header's `;~` lines removed), and the reason must
            // be one of these.
            let Some(payload) = entry.get("payload") else {
                return differs(observed.to_string());
            };
            if expected_result(payload) != observed {
                return differs(format!("{observed} (payload {payload})"));
            }
            let padded = bytes.starts_with(b"\x1f\x8b") && bytes.ends_with(b"\0");
            match expected_error {
                // NUL padding after the final gzip member: FORMAT.md R1
                // allows it; gtars's MultiGzDecoder reads it as the start of
                // another member.
                Some(error)
                    if padded
                        && (error == format!("{REFERENCE_ERROR}invalid gzip header")
                            || error == format!("{REFERENCE_ERROR}unexpected end of file")) =>
                {
                    Ok(Some("gzip-nul-padding"))
                }
                // Bytes that are not UTF-8 inside the FHR header, which the
                // strip stage removes unread; the reference reads them.
                Some(error) if error == not_utf8 => Ok(Some("header-not-utf8")),
                // An FHR header line ending in CR alone: the strip stage
                // removes it (CR ends a line in FHR framing), where gtars,
                // whose lines end at LF only, reads it and what follows on
                // its line as a line before the first record, and ignores it.
                None if cr_header(&bytes) => Ok(Some("cr-only-header")),
                _ => differs(format!("{observed} (payload {payload})")),
            }
        }
        (Err(SeqColError::Data(message)), Some(error)) => {
            if error != format!("{REFERENCE_ERROR}{message}") {
                return differs(format!("data error {message}"));
            }
            Ok(None)
        }
        // Both refuse a bad gzip stream; the message is the engine's.
        (Err(SeqColError::Framing(d)), Some(error))
            if d.code.starts_with("R1.gzip") && error.starts_with(REFERENCE_ERROR) =>
        {
            Ok(Some("gzip-message"))
        }
        // FHR framing the reference does not know: a late header line or a
        // byte order mark before the header (FORMAT.md R10, R7). The
        // reference reads the late line as sequence and ignores a first line
        // that starts with the mark.
        (Err(SeqColError::Framing(d)), None)
            if (d.code == "R10.late-header" && late_header(&bytes))
                || (d.code == "R7.byte-order-mark"
                    && decoded(&bytes).starts_with(b"\xef\xbb\xbf")) =>
        {
            Ok(Some(d.code))
        }
        _ => differs(outcome_key(&got)),
    }
}

/// The result fields of a manifest entry (or its `payload`).
fn expected_result(entry: &serde_json::Value) -> serde_json::Value {
    let mut expected = serde_json::Map::new();
    for key in ["count", "digest", "level1", "arrays"] {
        if let Some(v) = entry.get(key) {
            expected.insert(key.to_owned(), v.clone());
        }
    }
    serde_json::Value::Object(expected)
}

/// The manifest's entry count; a regenerated manifest with a different
/// total must update this.
const EXPECTED_ENTRIES: usize = 1185;

/// Entries with exact parity: the reference's digests and count, or its
/// error text.
const EXPECTED_EXACT: usize = 1118;

/// Every documented divergence, by class, with its exact count (spec 012
/// research R3).
const EXPECTED_DIVERGENCES: &[(&str, usize)] = &[
    ("R10.late-header", 23),
    ("R7.byte-order-mark", 7),
    ("cr-only-header", 23),
    ("gzip-message", 8),
    ("gzip-nul-padding", 3),
    ("header-not-utf8", 3),
];

/// The manifest indices of the divergent entries, by class.
const DIVERGENT_ENTRIES: &[(&str, &[usize])] = &[
    (
        "R10.late-header",
        &[
            16, 35, 89, 160, 163, 169, 211, 227, 295, 316, 389, 390, 511, 527, 620, 623, 629, 671,
            692, 744, 760, 871, 872,
        ],
    ),
    ("R7.byte-order-mark", &[66, 250, 348, 550, 783, 873, 874]),
    (
        "cr-only-header",
        &[
            101, 111, 260, 375, 431, 442, 472, 563, 793, 916, 917, 962, 984, 985, 999, 1032, 1074,
            1106, 1107, 1145, 1148, 1151, 1167,
        ],
    ),
    ("gzip-message", &[226, 410, 413, 526, 759, 875, 876, 878]),
    ("gzip-nul-padding", &[412, 414, 877]),
    ("header-not-utf8", &[42, 323, 870]),
];

/// The ruling's parity vectors (FAIR-bioHeaders-Specification#296, comment
/// 7219639426), kept here as well as in the manifest so that a changed
/// manifest cannot change them.
const RULING: [(&str, usize, &str); 4] = [
    ("GCF_001277935.1", 6, "xbRRdgZ5pbSmZ_l1QFtR7nXSQD4CXTbo"),
    ("GCA_001277935.1", 6, "LX2hYGpo9-GsgJTGPzBdwPbS2VECZ5JS"),
    (
        "GCA_000005115.1",
        13_749,
        "JpZUOWCdrUxBuclH0rbvPszL9b8HpHZj",
    ),
    ("GCA_047716325.1", 10, "MFlSSCVb1NsqfKB9Xzk-qiqMxb-a17Um"),
];

fn manifest() -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/seqcol-parity.json"),
        )
        .expect("committed SeqCol parity manifest"),
    )
    .unwrap()
}

#[test]
fn seqcol_matches_the_reference() {
    if corpus::locate(&corpus::C_SOURCE).is_none() || corpus::locate(&corpus::C_FROZEN).is_none() {
        return;
    }
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len() as u64, manifest["count"].as_u64().unwrap());
    let engine = Engine::new().unwrap();
    let mut failures = Vec::new();
    let mut divergences: BTreeMap<&str, usize> = BTreeMap::new();
    let mut divergent: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    let mut exact = 0;
    for (index, entry) in entries.iter().enumerate() {
        match check(&engine, entry) {
            Ok(None) => exact += 1,
            Ok(Some(class)) => {
                *divergences.entry(class).or_default() += 1;
                divergent.entry(class).or_default().push(index);
            }
            Err(f) => failures.push(f),
        }
    }
    for f in failures.iter().take(20) {
        eprintln!("{f}\n");
    }
    eprintln!("exact {exact}, divergences {divergences:?}\n{divergent:?}");
    assert!(
        failures.is_empty(),
        "{} of {} entries differ",
        failures.len(),
        entries.len()
    );
    assert_eq!(
        entries.len(),
        EXPECTED_ENTRIES,
        "the manifest's entry count changed: update EXPECTED_ENTRIES"
    );
    let expected: BTreeMap<&str, usize> = EXPECTED_DIVERGENCES.iter().copied().collect();
    assert_eq!(
        divergences, expected,
        "divergence counts changed; {REGENERATE}"
    );
    // And which entries diverge, so that two entries swapping classes fail.
    let pinned: BTreeMap<&str, Vec<usize>> = DIVERGENT_ENTRIES
        .iter()
        .map(|&(class, indices)| (class, indices.to_vec()))
        .collect();
    assert_eq!(divergent, pinned, "divergent entries changed; {REGENERATE}");
    assert_eq!(exact, EXPECTED_EXACT, "exact-parity count changed");
    // The corpus covers what it claims to cover.
    let with = |predicate: &dyn Fn(&[u8]) -> bool| {
        entries
            .iter()
            .filter(|e| e.get("error").is_none() && input(e).is_ok_and(|b| predicate(&b)))
            .count()
    };
    assert!(
        with(&|b| b.starts_with(b";~")) >= 300,
        "too few plain FHR-headed results"
    );
    assert!(
        with(&|b| b.starts_with(b"\x1f\x8b")) >= 50,
        "too few gzip/BGZF results"
    );
    assert!(
        with(&|b| b.windows(2).any(|w| w == b"\r\n")) >= 50,
        "too few CRLF results"
    );
    assert!(
        entries.iter().filter(|e| e.get("arrays").is_some()).count() >= 30,
        "too few entries with arrays"
    );
}

/// The ruling's vectors from their committed level-1 data: level 1 to
/// level 0 for all four, and level 2 to level 1 for the three whose arrays
/// are committed. Runs everywhere.
#[test]
fn ruling_vectors_from_committed_data() {
    let manifest = manifest();
    let ruling = manifest["ruling"].as_array().unwrap();
    assert_eq!(ruling.len(), RULING.len());
    let mut with_arrays = 0;
    for (entry, (accession, count, digest)) in ruling.iter().zip(RULING) {
        assert_eq!(entry["accession"], accession);
        assert_eq!(entry["count"].as_u64().unwrap() as usize, count);
        assert_eq!(entry["digest"], digest);
        let level1 = SeqColLevel1 {
            names: entry["level1"]["names"].as_str().unwrap().to_owned(),
            lengths: entry["level1"]["lengths"].as_str().unwrap().to_owned(),
            sequences: entry["level1"]["sequences"].as_str().unwrap().to_owned(),
        };
        assert_eq!(level1.digest(), digest, "{accession}: level 1 to level 0");
        if let Some(arrays) = entry.get("arrays") {
            let strings = |key: &str| -> Vec<String> {
                arrays[key]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_str().unwrap().to_owned())
                    .collect()
            };
            let collection = SeqCol {
                names: strings("names"),
                lengths: arrays["lengths"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|v| v.as_u64().unwrap())
                    .collect(),
                sequences: strings("sequences"),
                warnings: Vec::new(),
            };
            assert_eq!(collection.names.len(), count);
            assert_eq!(
                collection.level1(),
                level1,
                "{accession}: level 2 to level 1"
            );
            with_arrays += 1;
        }
    }
    assert_eq!(with_arrays, 3);
}

/// The ruling's vectors from the NCBI files, when `FH_SEQCOL_NCBI` names a
/// directory holding them (as fetched from NCBI; the manifest records each
/// file's md5 and sha256). The files are not in CI.
#[test]
fn ruling_vectors_from_ncbi_files() {
    let Some(directory) = std::env::var_os("FH_SEQCOL_NCBI") else {
        eprintln!("FH_SEQCOL_NCBI not set: the NCBI files are not checked");
        return;
    };
    let manifest = manifest();
    let engine = Engine::new().unwrap();
    for (entry, (accession, count, digest)) in
        manifest["ruling"].as_array().unwrap().iter().zip(RULING)
    {
        let path = PathBuf::from(&directory).join(entry["file"].as_str().unwrap());
        let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        assert_eq!(
            corpus::sha256_hex(&bytes),
            entry["sha256"].as_str().unwrap()
        );
        let collection = engine
            .seqcol_reader(std::fs::File::open(&path).unwrap())
            .unwrap_or_else(|e| panic!("{accession}: {e:?}"));
        assert_eq!(collection.names.len(), count, "{accession}");
        assert_eq!(collection.digest(), digest, "{accession}");
        assert_eq!(
            result_json(&collection, false)["level1"],
            entry["level1"],
            "{accession}"
        );
        eprintln!("{accession}: {count} sequences, {digest}");
    }
}

/// The comparison notices a changed expectation of every kind: digest,
/// level-1 digest, count, array element, error text, success swapped for
/// failure and back, and a payload result.
#[test]
fn seqcol_guard_fails_on_tampered_expectations() {
    if corpus::locate(&corpus::C_SOURCE).is_none() || corpus::locate(&corpus::C_FROZEN).is_none() {
        return;
    }
    let engine = Engine::new().unwrap();
    let manifest = manifest();
    let entries = manifest["entries"].as_array().unwrap();
    let flip = |text: &str| -> String {
        let mut chars: Vec<char> = text.chars().collect();
        let last = chars.len() - 1;
        chars[last] = if chars[last] == 'A' { 'B' } else { 'A' };
        chars.into_iter().collect()
    };
    let mut checked = 0;
    for original in entries
        .iter()
        .filter(|e| e.get("digest").is_some() && check(&engine, e) == Ok(None))
        .step_by(7)
    {
        let mut tampered = original.clone();
        tampered["digest"] = flip(original["digest"].as_str().unwrap()).into();
        assert!(check(&engine, &tampered).is_err());
        for key in ["names", "lengths", "sequences"] {
            let mut tampered = original.clone();
            tampered["level1"][key] = flip(original["level1"][key].as_str().unwrap()).into();
            assert!(check(&engine, &tampered).is_err(), "level1 {key}");
        }
        let mut tampered = original.clone();
        tampered["count"] = (original["count"].as_u64().unwrap() + 1).into();
        assert!(check(&engine, &tampered).is_err());
        let mut failing = original.clone();
        for key in ["count", "digest", "level1", "arrays"] {
            failing.as_object_mut().unwrap().remove(key);
        }
        failing["error"] = format!("{REFERENCE_ERROR}stream did not contain valid UTF-8").into();
        assert!(check(&engine, &failing).is_err());
        checked += 1;
    }
    assert!(checked >= 100, "mutation sample too small: {checked}");
    let mut arrays = 0;
    for original in entries.iter().filter(|e| {
        e.get("arrays")
            .is_some_and(|a| !a["names"].as_array().unwrap().is_empty())
            && check(&engine, e) == Ok(None)
    }) {
        for key in ["names", "sequences"] {
            let mut tampered = original.clone();
            let first = original["arrays"][key][0].as_str().unwrap();
            tampered["arrays"][key][0] = format!("{first}x").into();
            assert!(check(&engine, &tampered).is_err(), "arrays {key}");
        }
        let mut tampered = original.clone();
        let first = original["arrays"]["lengths"][0].as_u64().unwrap();
        tampered["arrays"]["lengths"][0] = (first + 1).into();
        assert!(check(&engine, &tampered).is_err(), "arrays lengths");
        arrays += 1;
    }
    assert!(arrays >= 20, "array mutation sample too small: {arrays}");
    let mut errors = 0;
    for original in entries.iter().filter(|e| {
        e.get("error")
            .and_then(|m| m.as_str())
            .is_some_and(|m| m.ends_with("valid UTF-8"))
            && e.get("payload").is_none()
    }) {
        let mut tampered = original.clone();
        tampered["error"] = format!("{}.", original["error"].as_str().unwrap()).into();
        assert!(check(&engine, &tampered).is_err());
        let mut succeeding = original.clone();
        succeeding.as_object_mut().unwrap().remove("error");
        succeeding["count"] = 0.into();
        assert!(check(&engine, &succeeding).is_err());
        errors += 1;
    }
    assert!(errors >= 8, "error mutation sample too small: {errors}");
    let mut payloads = 0;
    // The successes that diverge (an error the engine also reports, such as
    // a bad FHCRC, may carry a payload result too; it is not compared).
    for original in entries.iter().filter(|e| {
        e.get("payload").is_some()
            && matches!(
                check(&engine, e),
                Ok(Some(
                    "cr-only-header" | "gzip-nul-padding" | "header-not-utf8"
                ))
            )
    }) {
        let mut tampered = original.clone();
        tampered["payload"]["digest"] =
            flip(original["payload"]["digest"].as_str().unwrap()).into();
        assert!(
            check(&engine, &tampered).is_err(),
            "payload {}",
            label(original)
        );
        let mut removed = original.clone();
        removed.as_object_mut().unwrap().remove("payload");
        assert!(check(&engine, &removed).is_err());
        payloads += 1;
    }
    assert_eq!(payloads, 29, "payload entries");
}

/// When an input has both a framing error and bytes that are not UTF-8, the
/// framing error wins wherever it is, however the input is read and whether
/// or not it is gzip. And the lone-CR cases of research R3.
#[test]
fn error_precedence_and_lone_cr() {
    let engine = Engine::new().unwrap();
    let kind = |input: &[u8], size: Option<usize>| match observed(&engine, input, size) {
        Ok(c) => format!("ok {} {:?}", c.names.len(), c.warnings),
        Err(SeqColError::Data(m)) => format!("data {m}"),
        Err(SeqColError::Framing(d)) => format!("framing {}", d.code),
        Err(SeqColError::Limit(d)) => format!("limit {}", d.code),
        Err(SeqColError::OutOfMemory(m)) => format!("out of memory {m}"),
        Err(SeqColError::Engine(e)) => format!("engine {e}"),
    };
    let not_utf8 = format!("data {}", fair_bioheaders_tools::seqcol::NOT_UTF8);
    let lone = format!("{:?}", [fair_bioheaders_tools::seqcol::LONE_CR]);
    let cases: [(&[u8], String); 5] = [
        (
            b">a\nAC\xff\n;~late: 1\nGT\n",
            "framing R10.late-header".into(),
        ),
        (
            b">a\nAC\n;~late: 1\nGT\xff\n",
            "framing R10.late-header".into(),
        ),
        (b">a\nAC\xff;~x\nGT\n", not_utf8),
        // A CR-terminated header line after a lone CR: the header is
        // stripped, and gtars reads `\r>a` as one line before any record.
        (b"\r;~x\n>a\nAC\n", format!("ok 0 {lone}")),
        // A `;~` after a lone CR inside a record is a late header line.
        (b">a\rAC\r;~x\r", "framing R10.late-header".into()),
    ];
    for (input, expected) in cases {
        for data in [input.to_vec(), gzip(input), bgzf(input, 3)] {
            for size in [None, Some(1), Some(2), Some(7)] {
                assert_eq!(kind(&data, size), expected, "{input:?} {size:?}");
            }
        }
    }
}

/// A small gzip of a huge name, or of many records, or of a long
/// whitespace run inside a sequence line, does not exhaust memory: the
/// first two stop at the `seqcol_memory_bytes` limit (a limit
/// rejection, however the input is split), the third is hashed as it is
/// read. A framing error later in the input still wins.
#[test]
fn decompression_bombs_stop_at_the_limit() {
    use fair_bioheaders_tools::LimitKind;
    let max = 1 << 20;
    let engine = fair_bioheaders_tools::EngineBuilder::new()
        .limit(LimitKind::SeqColMemoryBytes, max)
        .build()
        .unwrap();
    let mut name = b">".to_vec();
    name.resize(64 << 20, b'a');
    name.extend_from_slice(b"\nACGT\n");
    let records = b">r\nA\n".repeat(20_000);
    let mut late = records.clone();
    late.extend_from_slice(b";~late: 1\n");
    let kind = |input: &[u8], size: Option<usize>| match observed(&engine, input, size) {
        Ok(c) => format!("ok {}", c.names.len()),
        Err(SeqColError::Limit(d)) => {
            assert!(
                d.message
                    .contains(&format!("seqcol_memory_bytes limit of {max} bytes")),
                "{}",
                d.message
            );
            format!("limit {}", d.code)
        }
        Err(SeqColError::Framing(d)) => format!("framing {}", d.code),
        Err(SeqColError::Data(m)) => format!("data {m}"),
        Err(SeqColError::OutOfMemory(m)) => format!("out of memory {m}"),
        Err(SeqColError::Engine(e)) => format!("engine {e}"),
    };
    let limit = "limit LIMIT.seqcol-memory-bytes";
    for (input, expected) in [
        (&name, limit),
        (&records, limit),
        (&late, "framing R10.late-header"),
    ] {
        let data = gzip(input);
        assert!(data.len() < input.len() / 50, "a high-ratio gzip");
        for size in [None, Some(65_536), Some(1 << 20)] {
            assert_eq!(kind(&data, size), expected, "{size:?}");
        }
    }
    // 64 MiB of spaces inside a sequence line under a 1 MiB limit.
    let mut spaces = b">r\nA".to_vec();
    spaces.resize(64 << 20, b' ');
    spaces.extend_from_slice(b"C\n");
    let c = engine.seqcol_bytes(&gzip(&spaces)).unwrap();
    assert_eq!(c.lengths, [spaces.len() as u64 - 4]);
}
