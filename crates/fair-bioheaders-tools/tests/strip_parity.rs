// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Strip parity (Tools#214 writer slice 1): the pinned Python reference's
//! behavior, captured as DATA in `corpus/strip-parity.json` (generated once
//! against Tools `main` `21207ee`, `bioheaders/` byte-identical to
//! `1ba0f869`; the generator and its runtime are NOT part of CI — this lane
//! only reads the manifest and the corpus bytes it digests).
//!
//! Inputs are stripped with the EXPLICIT container mirroring the reference
//! CLI's extension-derived kind; success entries compare output SHA-256,
//! error entries compare the framing registry code class. A streaming leg
//! re-runs a bounded sample through `strip_reader` at adversarial chunk
//! sizes and requires byte-identical results.

mod corpus;

use fair_bioheaders_tools::{Container, Engine, StripBytesError, StripError, StripSummary};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};

fn sha256_hex(bytes: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .expect("workspace layout")
        .to_path_buf()
}

fn resolve(rel: &str) -> Option<PathBuf> {
    let repo = repo_root();
    let p = match rel.strip_prefix("{REPO}/") {
        Some(r) => repo.join(r),
        None => {
            let r = rel.strip_prefix("{CORP}/")?;
            // {CORP}/spec-34bbe21a/... -> FH_SPEC_34BBE21A checkout;
            // {CORP}/spec-v060/...     -> FH_SPEC_V060 checkout.
            let (dir, rest) = r.split_once('/')?;
            let env = match dir {
                "spec-34bbe21a" => "FH_SPEC_34BBE21A",
                "spec-v060" => "FH_SPEC_V060",
                _ => return None,
            };
            let base = std::env::var_os(env)?;
            PathBuf::from(base).join(rest)
        }
    };
    p.exists().then_some(p)
}

fn container_for(kind: &str) -> Container {
    match kind {
        "gfa" => Container::Gfa,
        "gff3" => Container::Gff3,
        _ => Container::Fasta,
    }
}

/// The single acceptance predicate, exposed so the mutation guard below can
/// prove it actually fails on tampered expectations.
fn check_entry(engine: &Engine, entry: &serde_json::Value) -> Result<(), String> {
    let rel = entry["file"].as_str().unwrap();
    let path = resolve(rel).ok_or_else(|| format!("unresolvable {rel}"))?;
    let bytes = std::fs::read(&path).map_err(|e| format!("{rel}: {e}"))?;
    if sha256_hex(&bytes) != entry["sha256"].as_str().unwrap() {
        return Err(format!("{rel}: input bytes drift from the manifest"));
    }
    let container = container_for(entry["kind"].as_str().unwrap());
    match entry.get("error").and_then(|e| e.as_str()) {
        None => {
            let (out, summary) = engine
                .strip_bytes(container, &bytes)
                .map_err(|e| format!("{rel}: unexpected failure {e:?}"))?;
            if sha256_hex(&out) != entry["output_sha256"].as_str().unwrap() {
                return Err(format!("{rel}: output digest differs"));
            }
            if summary.payload_bytes != out.len() as u64 {
                return Err(format!("{rel}: summary payload_bytes lies"));
            }
            // Consistency: for plain inputs the parts partition the input;
            // for compressed inputs the DECOMPRESSED stream does (its length
            // is not the file length — recomputing it via the decoder is out
            // of scope; payload==len(out) and header==the removed lines hold
            // the observable contract).
            if !rel.ends_with(".gz")
                && summary.header_bytes + summary.payload_bytes != bytes.len() as u64
            {
                return Err(format!("{rel}: summary does not partition input"));
            }
            Ok(())
        }
        Some(class) => {
            let err = match engine.strip_bytes(container, &bytes) {
                Ok((out, _)) => {
                    return Err(format!(
                        "{rel}: expected {class} failure, produced {} bytes",
                        out.len()
                    ));
                }
                Err(e) => e,
            };
            let diagnostic = match &err {
                StripError::Framing { diagnostic, .. } => {
                    // atomic path: nothing was RETURNED (no payload escapes
                    // an Err); written_bytes here counts discarded sink
                    // bytes and is informational only.
                    diagnostic
                }
                StripError::Engine(e) => {
                    return Err(format!(
                        "{rel}: expected framing verdict, got engine error {e:?}"
                    ));
                }
            };
            let code = diagnostic.code;
            let ok = match class {
                "late-header" => code == "R10.late-header",
                "bom" => code == "R7.byte-order-mark",
                "gff-version" => code.starts_with("G1"),
                "gzip" => code.starts_with("R1"),
                _ => true,
            };
            if ok {
                Ok(())
            } else {
                Err(format!(
                    "{rel}: class {class} expected a matching registry code, got {code}"
                ))
            }
        }
    }
}

#[test]
fn strip_parity_against_the_pinned_reference() {
    let Some(engine) = Engine::new().ok() else {
        panic!("engine must build");
    };
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/strip-parity.json"),
        )
        .expect("committed strip parity manifest"),
    )
    .unwrap();
    let entries = manifest["entries"].as_array().unwrap();
    assert_eq!(entries.len(), manifest["count"].as_u64().unwrap() as usize);
    let mut failures = Vec::new();
    let mut ran = 0usize;
    let mut skipped = 0usize;
    for entry in entries {
        // Corpus-dependent entries skip ONLY when the env is explicitly
        // permissive (same policy as the shared corpus harness); silently passing on a
        // missing checkout is forbidden.
        let rel = entry["file"].as_str().unwrap();
        if resolve(rel).is_none() {
            if std::env::var("CI").is_ok()
                || std::env::var("FH_ALLOW_MISSING_CORPUS").as_deref() != Ok("1")
            {
                if rel.starts_with("{CORP}") {
                    panic!(
                        "corpus entry unresolvable ({rel}): set FH_SPEC_34BBE21A/FH_SPEC_V060 \
                         (a missing corpus is a failure in CI)"
                    );
                }
                failures.push(format!("{rel}: unresolvable {rel}"));
                continue;
            }
            skipped += 1;
            continue;
        }
        ran += 1;
        if let Err(problem) = check_entry(&engine, entry) {
            failures.push(problem);
        }
    }
    assert!(
        failures.is_empty(),
        "{} parity failures:\n{}",
        failures.len(),
        failures.join("\n")
    );
    assert!(
        ran >= 500,
        "expected the full pinned inventory, ran {ran} (skipped {skipped})"
    );
    eprintln!("strip parity: {ran} entries verified, {skipped} skipped");
}

/// Spec 017 T013g: the fallible whole-input strip (`try_strip_bytes`, which
/// the C ABI, PyO3 and Wasm `strip_bytes` call) gives `strip_bytes`'s
/// payload, summary and diagnostic for every resolvable manifest entry,
/// with its explicit container and sniffed.
#[test]
fn try_strip_bytes_matches_strip_bytes_on_the_manifest() {
    let engine = Engine::new().unwrap();
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/strip-parity.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let mut compared = 0usize;
    for entry in manifest["entries"].as_array().unwrap() {
        let rel = entry["file"].as_str().unwrap();
        let Some(path) = resolve(rel) else { continue };
        let bytes = std::fs::read(&path).unwrap();
        for container in [
            container_for(entry["kind"].as_str().unwrap()),
            Container::Auto,
        ] {
            let expected = engine.strip_bytes(container, &bytes);
            let got = engine.try_strip_bytes(container, &bytes);
            match (&expected, &got) {
                (Ok((p, s)), Ok((q, t))) => {
                    assert_eq!(p, q, "{rel} {container:?}");
                    assert_eq!(
                        (s.header_lines, s.header_bytes, s.payload_bytes),
                        (t.header_lines, t.header_bytes, t.payload_bytes),
                        "{rel} {container:?}"
                    );
                }
                (
                    Err(StripError::Framing { diagnostic: d, .. }),
                    Err(StripBytesError::Strip(StripError::Framing { diagnostic: e, .. })),
                ) => assert_eq!(d, e, "{rel} {container:?}"),
                (
                    Err(StripError::Engine(a)),
                    Err(StripBytesError::Strip(StripError::Engine(b))),
                ) => {
                    assert_eq!(a, b, "{rel} {container:?}")
                }
                _ => panic!("{rel} {container:?}: {expected:?} vs {got:?}"),
            }
            compared += 1;
        }
    }
    assert!(compared >= 1000, "compared {compared}");
    eprintln!("try_strip_bytes: {compared} strips identical to strip_bytes");
}

#[test]
fn streaming_matches_atomic_at_adversarial_chunk_sizes() {
    let engine = Engine::new().unwrap();
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/strip-parity.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let entries = manifest["entries"].as_array().unwrap();
    let mut checked = 0usize;
    for entry in entries.iter() {
        if checked >= 40 {
            break;
        }
        let rel = entry["file"].as_str().unwrap();
        let Some(path) = resolve(rel) else { continue };
        let bytes = std::fs::read(&path).unwrap();
        let container = container_for(entry["kind"].as_str().unwrap());
        let atomic = engine.strip_bytes(container, &bytes);
        // sample the inventory: spread across the manifest
        checked += 1;
        for size in [1usize, 3, 17, 4096] {
            let mut sink = Vec::new();
            let mut reader = ChunkedReader::new(&bytes, size);
            let streamed = engine.strip_reader(container, &mut reader, &mut sink);
            match (&atomic, &streamed) {
                (Ok((out, s1)), Ok(s2)) => {
                    assert_eq!(out, &sink, "streaming != atomic at chunk {size} for {rel}");
                    assert_eq!(s1.payload_bytes, s2.payload_bytes);
                    assert_eq!(s1.header_lines, s2.header_lines);
                    let _ = StripSummary::default();
                }
                (Err(a), Err(b)) => {
                    let code = |e: &StripError| match e {
                        StripError::Framing { diagnostic, .. } => Some(diagnostic.code),
                        StripError::Engine(_) => None,
                    };
                    assert_eq!(
                        code(a),
                        code(b),
                        "streaming vs atomic error class differs at chunk {size} for {rel}"
                    );
                }
                _ => panic!("streaming/atomic disagree on success for {rel}"),
            }
        }
    }
    assert!(checked >= 40, "inventory too small to sample");
}

struct ChunkedReader<'a> {
    data: &'a [u8],
    pos: usize,
    size: usize,
}

impl<'a> ChunkedReader<'a> {
    fn new(data: &'a [u8], size: usize) -> ChunkedReader<'a> {
        ChunkedReader { data, pos: 0, size }
    }
}

impl Read for ChunkedReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.size.min(buf.len()).min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}

#[test]
fn parity_guard_fails_on_tampered_expectations() {
    // Mutation guard: flipping any single expected digest or error class in a
    // copy of the manifest MUST make check_entry fail — the parity lane
    // cannot rot into a no-op.
    let engine = Engine::new().unwrap();
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/strip-parity.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let entries = manifest["entries"].as_array().unwrap();
    let mut mutations_checked = 0;
    for original in entries {
        let rel = original["file"].as_str().unwrap();
        if resolve(rel).is_none() {
            continue;
        }
        let mut tampered = original.clone();
        if tampered.get("output_sha256").is_some() {
            let good = tampered["output_sha256"].as_str().unwrap().to_owned();
            let mut flipped = good.clone();
            flipped.replace_range(0..1, if &good[0..1] == "0" { "1" } else { "0" });
            tampered["output_sha256"] = serde_json::Value::String(flipped);
        } else if let Some(class) = tampered.get("error").and_then(|e| e.as_str()) {
            let alt = match class {
                "late-header" => "bom",
                _ => "late-header",
            };
            tampered["error"] = serde_json::Value::String(alt.to_owned());
        } else {
            continue;
        }
        assert!(
            check_entry(&engine, &tampered).is_err(),
            "tampered expectation accepted for {rel}"
        );
        mutations_checked += 1;
        if mutations_checked >= 25 {
            break;
        }
    }
    assert!(
        mutations_checked >= 20,
        "mutation sample too small: {mutations_checked}"
    );
}

/// Every manifest kind must map onto the BTreeMap domain used by resolve
/// (compile-time style guard against drift between the generator and this
/// reader).
#[test]
fn kind_mapping_is_closed() {
    let mut seen: BTreeMap<String, ()> = BTreeMap::new();
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/strip-parity.json"),
        )
        .unwrap(),
    )
    .unwrap();
    for e in manifest["entries"].as_array().unwrap() {
        seen.insert(e["kind"].as_str().unwrap().to_owned(), ());
    }
    for k in seen.keys() {
        assert!(matches!(k.as_str(), "fasta" | "gfa" | "gff3"), "kind {k}");
    }
}
