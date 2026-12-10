// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The W6 exports (ABI 0.5): SeqCol, the `genomeReference` D-08 comparison
//! and the FHGM model checks.
//!
//! Every entry of the three W6 parity manifests (`seqcol-parity.json`,
//! `genome-reference-parity.json`, `fhgm-parity.json` in
//! `fair-bioheaders-tools/tests/corpus/`) runs through the Rust API and the
//! C ABI. Each result is projected field by field into one canonical text,
//! and the C projection must equal the Rust API's. The Rust API's agreement
//! with the reference is the engine's parity tests'. Arguments, NULLs,
//! handles and statuses are checked too.

use data_encoding::BASE64;
use fair_bioheaders_tools::fhgm::gate_value_enabled;
use fair_bioheaders_tools::header_report::container_for_name;
use fair_bioheaders_tools::{
    Container, Diagnostic, Engine, FhgmContract, FhgmError, FhgmOptions, FhgmReport, GenomeInput,
    GenomeReferenceResult, HeaderReportError, SeqCol, SeqColError,
};
use fhcore::*;
use serde_json::{Value as Json, json};
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::ptr;

fn bytes_of(p: *const u8, n: usize) -> Vec<u8> {
    if n == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(p, n) }.to_vec()
    }
}

fn text_of(p: *const u8, n: usize) -> String {
    String::from_utf8(bytes_of(p, n)).expect("UTF-8 output")
}

fn c_engine() -> *mut fh_engine {
    let mut e = ptr::null_mut();
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, &mut err) },
        FH_OK
    );
    e
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .unwrap()
        .to_path_buf()
}

fn resolve(rel: &str) -> Option<PathBuf> {
    let p = match rel.strip_prefix("{REPO}/") {
        Some(r) => repo().join(r),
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

fn corpus_missing_allowed() -> bool {
    std::env::var("CI").is_err() && std::env::var("FH_ALLOW_MISSING_CORPUS").as_deref() == Ok("1")
}

fn manifest(name: &str) -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            repo()
                .join("crates/fair-bioheaders-tools/tests/corpus")
                .join(name),
        )
        .unwrap(),
    )
    .unwrap()
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A corpus file's bytes, checked against the manifest's digest; None when
/// the corpus is absent and that is allowed (never in CI).
fn corpus_file(rel: &str, sha256: &str) -> Option<Vec<u8>> {
    match resolve(rel) {
        Some(path) => {
            let bytes = std::fs::read(path).unwrap();
            assert_eq!(sha256_hex(&bytes), sha256, "{rel}: drift from the manifest");
            Some(bytes)
        }
        None if corpus_missing_allowed() => None,
        None => panic!("unresolvable {rel}: set FH_SPEC_34BBE21A/FH_SPEC_V060"),
    }
}

const LAYERS: [&str; 7] = [
    "framing",
    "yaml",
    "selection",
    "schema",
    "family",
    "checksum",
    "model",
];

/// A diagnostic as `[severity, code, rule, layer, line, offset, len,
/// pointer, message]`, absent values null.
fn rust_diag(d: &Diagnostic) -> Json {
    json!([
        if d.severity == fair_bioheaders_tools::Severity::Error {
            "error"
        } else {
            "warning"
        },
        d.code,
        d.rule,
        d.layer.as_str(),
        d.location.header_line,
        d.location.byte_offset,
        d.location.byte_len,
        d.location.json_pointer,
        d.message,
    ])
}

type TextFn<T> = unsafe extern "C" fn(*const T, i32, *mut *const u8, *mut usize) -> fh_rc;
type IntFn<T> = unsafe extern "C" fn(*const T, i32, *mut i64) -> fh_rc;

fn c_diag<T>(r: *const T, text: TextFn<T>, int: IntFn<T>) -> Json {
    let t = |field: i32| {
        let mut p = ptr::null();
        let mut n = 0;
        match unsafe { text(r, field, &mut p, &mut n) } {
            FH_OK => {
                assert_eq!(unsafe { *p.add(n) }, 0, "trailing NUL");
                Json::from(text_of(p, n))
            }
            FH_E_RANGE => Json::Null,
            rc => panic!("diag text {field}: {rc}"),
        }
    };
    let i = |field: i32| {
        let mut v = 0i64;
        assert_eq!(unsafe { int(r, field, &mut v) }, FH_OK);
        v
    };
    let opt = |v: i64| if v < 0 { Json::Null } else { Json::from(v) };
    assert_eq!(
        unsafe { text(r, 4, &mut ptr::null(), &mut 0) },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(unsafe { int(r, 6, &mut 0) }, FH_E_INVALID_ARGUMENT);
    json!([
        if i(FH_DIAG_SEVERITY) == 0 {
            "error"
        } else {
            "warning"
        },
        t(FH_DIAG_CODE),
        t(FH_DIAG_RULE),
        LAYERS[i(FH_DIAG_LAYER) as usize],
        opt(i(FH_DIAG_LINE)),
        opt(i(FH_DIAG_BYTE_OFFSET)),
        opt(i(FH_DIAG_BYTE_LEN)),
        t(FH_DIAG_JSON_POINTER),
        t(FH_DIAG_MESSAGE),
    ])
}

// ------------------------------------------------------------ the golden file

const GOLDEN: &str = "crates/fair-bioheaders-tools/tests/corpus/w6-abi-projection.json";

/// The canonical projection text: compact JSON, keys in insertion order.
/// `crates/fair-bioheaders-tools-python/tests/test_w6.py` builds the same
/// text from the Python results.
fn canonical(projection: &Json) -> String {
    serde_json::to_string(projection).unwrap()
}

/// Compare (or, with FH_REGENERATE_PROJECTION=1, record) the Rust API's
/// projection digests for one manifest.
fn golden(section: &str, digests: Vec<Option<String>>) {
    let path = repo().join(GOLDEN);
    let mut doc: Json = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| json!({}));
    if std::env::var("FH_REGENERATE_PROJECTION").as_deref() == Ok("1") {
        assert!(
            std::env::var("FH_ALLOW_MISSING_CORPUS").is_err(),
            "regenerating needs every corpus"
        );
        doc["about"] = "SHA-256 of each W6 manifest entry's canonical result projection \
                        (compact JSON; crates/fair-bioheaders-tools-capi/tests/w6_abi.rs and \
                        crates/fair-bioheaders-tools-python/tests/test_w6.py build it); in \
                        manifest order, null for an entry not run"
            .into();
        doc[section] = digests
            .into_iter()
            .map(Json::from)
            .collect::<Vec<_>>()
            .into();
        std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap() + "\n").unwrap();
        return;
    }
    let want = doc[section]
        .as_array()
        .unwrap_or_else(|| panic!("{GOLDEN} has no {section}"));
    assert_eq!(want.len(), digests.len(), "{section}: entry count");
    let differ: Vec<usize> = want
        .iter()
        .zip(&digests)
        .enumerate()
        .filter(|(_, (w, d))| match d {
            Some(d) => w.as_str() != Some(d.as_str()),
            // Not run: a missing corpus (allowed locally only), or an entry
            // never run (null in the file).
            None => !w.is_null() && !corpus_missing_allowed(),
        })
        .map(|(i, _)| i)
        .collect();
    assert!(
        differ.is_empty(),
        "{section}: the Rust API's projection differs from {GOLDEN} at entries {differ:?}"
    );
}

// ------------------------------------------------------------- SeqCol

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

/// BGZF, as seqcol_parity.rs writes it: gzip members of `block` input bytes
/// with the `BC` extra field, then the empty EOF member.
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

fn seqcol_input(entry: &serde_json::Value) -> Option<Vec<u8>> {
    let b64 = |v: &serde_json::Value| BASE64.decode(v.as_str().unwrap().as_bytes()).unwrap();
    if let Some(data) = entry.get("input_base64") {
        return Some(b64(data));
    }
    if let Some(recipe) = entry.get("input_repeat") {
        let mut data = b64(&recipe["head"]);
        data.extend(b64(&recipe["unit"]).repeat(recipe["times"].as_u64().unwrap() as usize));
        data.extend(b64(&recipe["tail"]));
        return Some(match recipe["compression"].as_str() {
            Some("gzip") => gzip(&data),
            Some("bgzf") => bgzf(&data, 65280),
            Some(other) => panic!("compression {other}"),
            None => data,
        });
    }
    corpus_file(
        entry["file"].as_str().unwrap(),
        entry["sha256"].as_str().unwrap(),
    )
}

fn rust_seqcol(result: &Result<SeqCol, SeqColError>) -> Json {
    let mut out = json!({
        "status": "computed", "digest": null, "level1": null, "records": [],
        "warnings": [], "message": null, "diagnostic": null,
    });
    match result {
        Ok(c) => {
            let l1 = c.level1();
            out["digest"] = l1.digest().into();
            out["level1"] = json!([l1.names, l1.lengths, l1.sequences]);
            out["records"] = (0..c.names.len())
                .map(|i| json!([c.names[i], c.lengths[i], c.sequences[i]]))
                .collect();
            out["warnings"] = json!(c.warnings);
        }
        Err(SeqColError::Framing(d) | SeqColError::Limit(d)) => {
            out["status"] = "rejected".into();
            out["diagnostic"] = rust_diag(d);
        }
        Err(SeqColError::Data(m)) => {
            out["status"] = "not-utf8".into();
            out["message"] = m.as_str().into();
        }
        Err(SeqColError::OutOfMemory(m)) => panic!("out of memory {m}"),
        Err(SeqColError::Engine(e)) => panic!("engine error {e}"),
    }
    out
}

fn c_seqcol(r: *const fh_seqcol) -> Json {
    let mut p = ptr::null();
    let mut n = 0;
    let mut out = json!({
        "status": "computed", "digest": null, "level1": null, "records": [],
        "warnings": [], "message": null, "diagnostic": null,
    });
    unsafe {
        match fh_seqcol_status(r) {
            FH_SEQCOL_COMPUTED => {
                assert_eq!(fh_seqcol_digest(r, &mut p, &mut n), FH_OK);
                assert_eq!(*p.add(n), 0, "trailing NUL");
                out["digest"] = text_of(p, n).into();
                let mut l1 = Vec::new();
                for a in [FH_SEQCOL_NAMES, FH_SEQCOL_LENGTHS, FH_SEQCOL_SEQUENCES] {
                    assert_eq!(fh_seqcol_level1(r, a, &mut p, &mut n), FH_OK);
                    l1.push(text_of(p, n));
                }
                assert_eq!(
                    fh_seqcol_level1(r, 3, &mut p, &mut n),
                    FH_E_INVALID_ARGUMENT
                );
                assert_eq!(
                    fh_seqcol_level1(r, -1, &mut p, &mut n),
                    FH_E_INVALID_ARGUMENT
                );
                out["level1"] = json!(l1);
                let count = fh_seqcol_count(r);
                let mut records = Vec::new();
                for i in 0..count {
                    assert_eq!(fh_seqcol_name_at(r, i, &mut p, &mut n), FH_OK);
                    let name = text_of(p, n);
                    let mut length = 0u64;
                    assert_eq!(fh_seqcol_length_at(r, i, &mut length), FH_OK);
                    assert_eq!(fh_seqcol_sequence_at(r, i, &mut p, &mut n), FH_OK);
                    records.push(json!([name, length, text_of(p, n)]));
                }
                out["records"] = records.into();
                assert_eq!(fh_seqcol_name_at(r, count, &mut p, &mut n), FH_E_RANGE);
                let mut length = 0u64;
                assert_eq!(fh_seqcol_length_at(r, count, &mut length), FH_E_RANGE);
                assert_eq!(fh_seqcol_sequence_at(r, count, &mut p, &mut n), FH_E_RANGE);
                let mut warnings = Vec::new();
                for i in 0..fh_seqcol_warning_count(r) {
                    assert_eq!(fh_seqcol_warning_at(r, i, &mut p, &mut n), FH_OK);
                    warnings.push(text_of(p, n));
                }
                out["warnings"] = json!(warnings);
                assert_eq!(fh_seqcol_message(r, &mut p, &mut n), FH_E_RANGE);
                assert_eq!(fh_seqcol_diag_text(r, 0, &mut p, &mut n), FH_E_RANGE);
            }
            FH_SEQCOL_REJECTED => {
                out["status"] = "rejected".into();
                assert_eq!(fh_seqcol_digest(r, &mut p, &mut n), FH_E_RANGE);
                assert_eq!(fh_seqcol_level1(r, 0, &mut p, &mut n), FH_E_RANGE);
                assert_eq!(fh_seqcol_count(r), 0);
                assert_eq!(fh_seqcol_message(r, &mut p, &mut n), FH_E_RANGE);
                out["diagnostic"] = c_diag(r, fh_seqcol_diag_text, fh_seqcol_diag_int);
            }
            FH_SEQCOL_NOT_UTF8 => {
                out["status"] = "not-utf8".into();
                assert_eq!(fh_seqcol_digest(r, &mut p, &mut n), FH_E_RANGE);
                assert_eq!(fh_seqcol_message(r, &mut p, &mut n), FH_OK);
                out["message"] = text_of(p, n).into();
                let mut v = 0i64;
                assert_eq!(fh_seqcol_diag_int(r, 0, &mut v), FH_E_RANGE);
            }
            other => panic!("status {other}"),
        }
    }
    out
}

#[test]
fn seqcol_c_equals_rust_for_every_manifest_entry() {
    let m = manifest("seqcol-parity.json");
    let entries = m["entries"].as_array().unwrap();
    let engine = Engine::new().unwrap();
    let e = c_engine();
    let mut compared = 0;
    let mut digests = Vec::new();
    for entry in entries {
        let Some(input) = seqcol_input(entry) else {
            digests.push(None);
            continue;
        };
        let want = canonical(&rust_seqcol(&engine.seqcol_bytes(&input)));
        digests.push(Some(sha256_hex(want.as_bytes())));
        let mut r = ptr::null_mut();
        let mut err = ptr::null_mut();
        let rc =
            unsafe { fh_engine_seqcol_bytes(e, input.as_ptr(), input.len(), &mut r, &mut err) };
        assert_eq!(rc, FH_OK, "{entry}");
        assert!(err.is_null());
        let got = canonical(&c_seqcol(r));
        unsafe { fh_seqcol_free(r) };
        assert_eq!(got, want, "{entry}");
        compared += 1;
    }
    if std::env::var("CI").is_ok() || !corpus_missing_allowed() {
        assert_eq!(compared, entries.len(), "every entry compared");
    }
    golden("seqcol", digests);
    unsafe { fh_engine_free(e) };
}

#[test]
fn seqcol_file_streams_and_arguments_are_checked() {
    let e = c_engine();
    let fasta = b";~a: 1\n>chr1 desc\nacgt\n>chr2\nNN\n";
    let dir = std::env::temp_dir().join(format!("fhcore-w6-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("x.fa");
    std::fs::write(&path, fasta).unwrap();
    let path_bytes = path.to_str().unwrap().as_bytes();
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    unsafe {
        assert_eq!(
            fh_engine_seqcol_file(e, path_bytes.as_ptr(), path_bytes.len(), &mut r, &mut err),
            FH_OK
        );
        let from_file = c_seqcol(r);
        fh_seqcol_free(r);
        assert_eq!(
            fh_engine_seqcol_bytes(e, fasta.as_ptr(), fasta.len(), &mut r, &mut err),
            FH_OK
        );
        assert_eq!(c_seqcol(r), from_file);
        assert_eq!(from_file["records"][0][0], "chr1");
        assert_eq!(from_file["records"][0][1], 4);
        fh_seqcol_free(r);
        // gzip and BGZF (multi-member, 3-byte blocks), as bytes and as a
        // streamed file, give the plain result.
        for (name, data) in [("x.fa.gz", gzip(fasta)), ("x.fa.bgz", bgzf(fasta, 3))] {
            assert_eq!(
                fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err),
                FH_OK
            );
            assert_eq!(c_seqcol(r), from_file, "{name} bytes");
            fh_seqcol_free(r);
            let compressed = dir.join(name);
            std::fs::write(&compressed, &data).unwrap();
            let p = compressed.to_str().unwrap().as_bytes();
            assert_eq!(
                fh_engine_seqcol_file(e, p.as_ptr(), p.len(), &mut r, &mut err),
                FH_OK
            );
            assert_eq!(c_seqcol(r), from_file, "{name} file");
            fh_seqcol_free(r);
        }
        // A missing file is FH_E_IO with an error.
        let missing = dir.join("missing.fa");
        let missing = missing.to_str().unwrap().as_bytes();
        assert_eq!(
            fh_engine_seqcol_file(e, missing.as_ptr(), missing.len(), &mut r, &mut err),
            FH_E_IO
        );
        assert!(r.is_null());
        assert_eq!(fh_error_code(err), FH_E_IO);
        fh_error_free(err);
        // NULLs and handles.
        assert_eq!(
            fh_engine_seqcol_bytes(e, ptr::null(), 1, &mut r, ptr::null_mut()),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_seqcol_bytes(e, ptr::null(), 0, ptr::null_mut(), ptr::null_mut()),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_seqcol_bytes(ptr::null(), ptr::null(), 0, &mut r, ptr::null_mut()),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_seqcol_file(e, ptr::null(), 1, &mut r, ptr::null_mut()),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_seqcol_file(e, ptr::null(), 0, &mut r, ptr::null_mut()),
            FH_E_INVALID_ARGUMENT
        );
        assert_eq!(
            fh_engine_seqcol_file(e, b"".as_ptr(), 0, &mut r, ptr::null_mut()),
            FH_E_INVALID_ARGUMENT
        );
        // An empty buffer is a collection with no records.
        assert_eq!(
            fh_engine_seqcol_bytes(e, ptr::null(), 0, &mut r, &mut err),
            FH_OK
        );
        assert_eq!(fh_seqcol_status(r), FH_SEQCOL_COMPUTED);
        assert_eq!(fh_seqcol_count(r), 0);
        let mut p = ptr::null();
        let mut n = 0;
        assert_eq!(fh_seqcol_digest(r, ptr::null_mut(), &mut n), FH_E_NULL_ARG);
        assert_eq!(
            fh_seqcol_level1(r, 0, &mut p, ptr::null_mut()),
            FH_E_NULL_ARG
        );
        assert_eq!(fh_seqcol_length_at(r, 0, ptr::null_mut()), FH_E_NULL_ARG);
        fh_seqcol_free(r);
        // A released or foreign handle.
        assert_eq!(fh_seqcol_status(r), -1);
        assert_eq!(fh_seqcol_count(r), 0);
        assert_eq!(fh_seqcol_digest(r, &mut p, &mut n), FH_E_INVALID_HANDLE);
        fh_seqcol_free(r);
        fh_seqcol_free(ptr::null_mut());
        assert_eq!(fh_seqcol_status(ptr::null()), -1);
        assert_eq!(fh_seqcol_status(e.cast()), -1);
        // Framing rejection and not-UTF-8 are statuses.
        let late = b">s\nACGT\n;~a: 1\n";
        assert_eq!(
            fh_engine_seqcol_bytes(e, late.as_ptr(), late.len(), &mut r, &mut err),
            FH_OK
        );
        assert_eq!(fh_seqcol_status(r), FH_SEQCOL_REJECTED);
        fh_seqcol_free(r);
        let latin1 = b">s\nAC\xe9GT\n";
        assert_eq!(
            fh_engine_seqcol_bytes(e, latin1.as_ptr(), latin1.len(), &mut r, &mut err),
            FH_OK
        );
        assert_eq!(fh_seqcol_status(r), FH_SEQCOL_NOT_UTF8);
        fh_seqcol_free(r);
        fh_engine_free(e);
    }
    std::fs::remove_dir_all(dir).unwrap();
}

// ------------------------------------------------------------- D-08

fn genome_bytes(
    m: &serde_json::Value,
    entry: &serde_json::Value,
) -> Option<Vec<(String, Vec<u8>)>> {
    let mut out = Vec::new();
    for label in entry["parents"].as_array().unwrap() {
        let label = label.as_str().unwrap();
        let bytes = if let Some(corpus) = entry.get("corpus").and_then(|c| c.get(label)) {
            corpus_file(
                corpus["file"].as_str().unwrap(),
                corpus["sha256"].as_str().unwrap(),
            )?
        } else {
            let base = label.rsplit('/').next().unwrap();
            BASE64
                .decode(m["genomes"][base].as_str().unwrap().as_bytes())
                .unwrap()
        };
        out.push((label.to_owned(), bytes));
    }
    Some(out)
}

fn rust_genome(result: &Result<GenomeReferenceResult, HeaderReportError>) -> Json {
    let mut out = json!({
        "status": "report", "match": null, "detail": null, "matched": [],
        "raised": null, "diagnostic": null,
    });
    match result {
        Ok(r) => {
            out["match"] = r.status.as_str().into();
            out["detail"] = r.detail.as_str().into();
            out["matched"] = json!(r.matched);
        }
        Err(HeaderReportError::Raised {
            python_type,
            message,
            message_exact,
        }) => {
            out["status"] = "raised".into();
            out["raised"] = json!([python_type, message, message_exact]);
        }
        Err(HeaderReportError::Limit(d)) => {
            out["status"] = "limit".into();
            out["diagnostic"] = rust_diag(d);
        }
        Err(HeaderReportError::Engine(e)) => panic!("engine error {e}"),
    }
    out
}

const MATCHES: [&str; 3] = ["matched", "not matched", "not checked"];

fn c_genome(r: *const fh_genome_reference) -> Json {
    let mut p = ptr::null();
    let mut n = 0;
    let mut out = json!({
        "status": "report", "match": null, "detail": null, "matched": [],
        "raised": null, "diagnostic": null,
    });
    unsafe {
        match fh_genome_reference_status(r) {
            FH_GENOME_REFERENCE_OK => {
                let mut code = -9;
                assert_eq!(
                    fh_genome_reference_match(r, &mut code, &mut p, &mut n),
                    FH_OK
                );
                out["match"] = MATCHES[code as usize].into();
                out["detail"] = text_of(p, n).into();
                let mut matched = Vec::new();
                for i in 0..fh_genome_reference_matched_count(r) {
                    let mut index = 0usize;
                    assert_eq!(fh_genome_reference_matched_at(r, i, &mut index), FH_OK);
                    matched.push(index);
                }
                let mut index = 0usize;
                assert_eq!(
                    fh_genome_reference_matched_at(r, matched.len(), &mut index),
                    FH_E_RANGE
                );
                out["matched"] = json!(matched);
                assert_eq!(
                    fh_genome_reference_raised(r, 0, &mut p, &mut n, ptr::null_mut()),
                    FH_E_RANGE
                );
                assert_eq!(
                    fh_genome_reference_diag_text(r, 0, &mut p, &mut n),
                    FH_E_RANGE
                );
            }
            FH_GENOME_REFERENCE_RAISED => {
                out["status"] = "raised".into();
                let mut exact = -1;
                assert_eq!(
                    fh_genome_reference_raised(r, FH_HR_RAISED_TYPE, &mut p, &mut n, &mut exact),
                    FH_OK
                );
                let kind = text_of(p, n);
                assert_eq!(
                    fh_genome_reference_raised(
                        r,
                        FH_HR_RAISED_MESSAGE,
                        &mut p,
                        &mut n,
                        ptr::null_mut()
                    ),
                    FH_OK
                );
                out["raised"] = json!([kind, text_of(p, n), exact == 1]);
                assert_eq!(
                    fh_genome_reference_raised(r, 2, &mut p, &mut n, ptr::null_mut()),
                    FH_E_INVALID_ARGUMENT
                );
                let mut code = 0;
                assert_eq!(
                    fh_genome_reference_match(r, &mut code, &mut p, &mut n),
                    FH_E_RANGE
                );
                assert_eq!(fh_genome_reference_matched_count(r), 0);
                let mut v = 0i64;
                assert_eq!(fh_genome_reference_diag_int(r, 0, &mut v), FH_E_RANGE);
            }
            FH_GENOME_REFERENCE_LIMIT => {
                out["status"] = "limit".into();
                out["diagnostic"] = c_diag(
                    r,
                    fh_genome_reference_diag_text,
                    fh_genome_reference_diag_int,
                );
            }
            other => panic!("status {other}"),
        }
    }
    out
}

fn c_genome_run(
    e: *const fh_engine,
    ref_c: i32,
    reference: &[u8],
    genomes: &[(String, i32, Vec<u8>)],
) -> (fh_rc, *mut fh_genome_reference) {
    c_genome_run_from(e, ref_c, reference, genomes, None)
}

/// [`c_genome_run`], with each genome written to a file in `files` and
/// added as a file slot (ABI 0.6) when given.
fn c_genome_run_from(
    e: *const fh_engine,
    ref_c: i32,
    reference: &[u8],
    genomes: &[(String, i32, Vec<u8>)],
    files: Option<&Path>,
) -> (fh_rc, *mut fh_genome_reference) {
    unsafe {
        let mut set = ptr::null_mut();
        assert_eq!(fh_parent_set_new(&mut set), FH_OK);
        for (k, (label, c, bytes)) in genomes.iter().enumerate() {
            let rc = match files {
                None => fh_parent_set_add(
                    set,
                    label.as_ptr(),
                    label.len(),
                    *c,
                    bytes.as_ptr(),
                    bytes.len(),
                    ptr::null_mut(),
                ),
                Some(dir) => {
                    let path = dir.join(k.to_string());
                    std::fs::write(&path, bytes).unwrap();
                    let path = path.to_str().unwrap();
                    fh_parent_set_add_file(
                        set,
                        label.as_ptr(),
                        label.len(),
                        *c,
                        path.as_ptr(),
                        path.len(),
                        ptr::null_mut(),
                    )
                }
            };
            assert_eq!(rc, FH_OK);
        }
        let mut r = ptr::null_mut();
        let mut err = ptr::null_mut();
        let rc = fh_engine_genome_reference_result(
            e,
            ref_c,
            reference.as_ptr(),
            reference.len(),
            set,
            &mut r,
            &mut err,
        );
        fh_parent_set_free(set);
        if rc == FH_OK {
            assert!(err.is_null());
        } else {
            assert_eq!(fh_error_code(err), rc);
            fh_error_free(err);
        }
        (rc, r)
    }
}

#[test]
fn genome_reference_c_equals_rust_for_every_manifest_entry() {
    let m = manifest("genome-reference-parity.json");
    let entries = m["entries"].as_array().unwrap();
    let engine = Engine::new().unwrap();
    let e = c_engine();
    let files = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("w6-genome-files");
    let _ = std::fs::remove_dir_all(&files);
    std::fs::create_dir_all(&files).unwrap();
    let mut compared = 0;
    let mut digests = Vec::new();
    for entry in entries {
        let Some(genomes) = genome_bytes(&m, entry) else {
            digests.push(None);
            continue;
        };
        let reference = m["references"][entry["reference"].as_u64().unwrap() as usize].to_string();
        let value = engine
            .read_document_value(Container::MetadataJson, reference.as_bytes())
            .unwrap();
        let inputs: Vec<GenomeInput<'_>> = genomes
            .iter()
            .map(|(label, bytes)| GenomeInput {
                label,
                container: container_for_name(label),
                bytes,
            })
            .collect();
        let want = canonical(&rust_genome(
            &engine.genome_reference_result(&value, &inputs),
        ));
        digests.push(Some(sha256_hex(want.as_bytes())));
        let c_inputs: Vec<(String, i32, Vec<u8>)> = genomes
            .iter()
            .map(|(l, b)| (l.clone(), FH_C_AUTO, b.clone()))
            .collect();
        let (rc, r) = c_genome_run(e, FH_C_METADATA_JSON, reference.as_bytes(), &c_inputs);
        assert_eq!(rc, FH_OK, "{entry}");
        let got = canonical(&c_genome(r));
        unsafe { fh_genome_reference_free(r) };
        assert_eq!(got, want, "{entry}");
        // The same genomes as file slots (ABI 0.6).
        let (rc, r) = c_genome_run_from(
            e,
            FH_C_METADATA_JSON,
            reference.as_bytes(),
            &c_inputs,
            Some(&files),
        );
        assert_eq!(rc, FH_OK, "{entry}");
        let got = canonical(&c_genome(r));
        unsafe { fh_genome_reference_free(r) };
        assert_eq!(got, want, "file slots, {entry}");
        compared += 1;
    }
    if std::env::var("CI").is_ok() || !corpus_missing_allowed() {
        assert_eq!(compared, entries.len(), "every entry compared");
    }
    golden("genome_reference", digests);
    unsafe { fh_engine_free(e) };
    let _ = std::fs::remove_dir_all(&files);
}

/// A genome file slot that cannot be read (missing, a directory) is
/// FH_E_IO and no result; one the reference does not read (an unsupported
/// name) is never opened.
#[test]
fn genome_reference_file_slots_that_cannot_be_read() {
    let e = c_engine();
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("w6-genome-io");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let reference = br#"{"accession": "GCF_000001405.40"}"#;
    let missing = dir.join("missing.fhr.fa");
    for (label, path, want) in [
        ("missing.fhr.fa", &missing, FH_E_IO),
        ("dir.fhr.fa", &dir, FH_E_INVALID_ARGUMENT),
        ("missing.txt", &missing, FH_OK),
    ] {
        let path = path.to_str().unwrap();
        unsafe {
            let mut set = ptr::null_mut();
            assert_eq!(fh_parent_set_new(&mut set), FH_OK);
            assert_eq!(
                fh_parent_set_add_file(
                    set,
                    label.as_ptr(),
                    label.len(),
                    FH_C_AUTO,
                    path.as_ptr(),
                    path.len(),
                    ptr::null_mut()
                ),
                FH_OK
            );
            let mut r = ptr::null_mut();
            let mut err = ptr::null_mut();
            let rc = fh_engine_genome_reference_result(
                e,
                FH_C_METADATA_JSON,
                reference.as_ptr(),
                reference.len(),
                set,
                &mut r,
                &mut err,
            );
            assert_eq!(rc, want, "{label}");
            if rc == FH_OK {
                fh_genome_reference_free(r);
            } else {
                assert!(r.is_null());
                assert_eq!(fh_error_code(err), want);
                let (mut p, mut n) = (ptr::null(), 0);
                fh_error_message(err, &mut p, &mut n);
                assert!(text_of(p, n).contains(path), "{label}");
                fh_error_free(err);
            }
            fh_parent_set_free(set);
        }
    }
    unsafe { fh_engine_free(e) };
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn genome_reference_arguments_and_containers() {
    let e = c_engine();
    let genome = b";~schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\n>s\nACGT\n".to_vec();
    let reference = br#"{"accession": "GCF_1", "seqcol_id": "x"}"#;
    unsafe {
        // FH_C_AUTO reads by name; an unsupported name is never read.
        let (rc, r) = c_genome_run(
            e,
            FH_C_METADATA_JSON,
            reference,
            &[("g.txt".into(), FH_C_AUTO, genome.clone())],
        );
        assert_eq!(rc, FH_OK);
        assert_eq!(c_genome(r)["detail"], "no FHR genome supplied");
        fh_genome_reference_free(r);
        // An explicit container overrides the name.
        let explicit = c_genome_run(
            e,
            FH_C_METADATA_JSON,
            reference,
            &[("g.txt".into(), FH_C_FASTA, genome.clone())],
        );
        assert_eq!(explicit.0, FH_OK);
        let engine = Engine::new().unwrap();
        let value = engine
            .read_document_value(Container::MetadataJson, reference)
            .unwrap();
        let want = rust_genome(&engine.genome_reference_result(
            &value,
            &[GenomeInput {
                label: "g.txt",
                container: Some(Container::Fasta),
                bytes: &genome,
            }],
        ));
        assert_eq!(c_genome(explicit.1), want);
        fh_genome_reference_free(explicit.1);
        // YAML documents, any root type.
        let (rc, r) = c_genome_run(
            e,
            FH_C_METADATA_YAML,
            b"accession: GCF_1\nseqcol_id: x\n",
            &[],
        );
        assert_eq!(rc, FH_OK);
        assert_eq!(fh_genome_reference_status(r), FH_GENOME_REFERENCE_OK);
        fh_genome_reference_free(r);
        // Metadata containers for a genome, a bad reference container or
        // document: invalid arguments, no result.
        for (ref_c, doc, c) in [
            (FH_C_METADATA_JSON, &reference[..], FH_C_METADATA_YAML),
            (FH_C_FASTA, &reference[..], FH_C_AUTO),
            (FH_C_AUTO, &reference[..], FH_C_AUTO),
            (FH_C_METADATA_JSON, &b"{"[..], FH_C_AUTO),
            (FH_C_METADATA_JSON, &b"\xff"[..], FH_C_AUTO),
            (FH_C_METADATA_JSON, &b"\xef\xbb\xbf{}"[..], FH_C_AUTO),
        ] {
            let (rc, r) = c_genome_run(e, ref_c, doc, &[("g.fa".into(), c, genome.clone())]);
            assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{ref_c} {doc:?} {c}");
            assert!(r.is_null());
        }
        // A reader limit in the reference document is the comparison's
        // limit status, as a genome's is (review of #279).
        for (ref_c, doc) in [
            (
                FH_C_METADATA_JSON,
                format!("{}{}", "[".repeat(10_000), "]".repeat(10_000)),
            ),
            (FH_C_METADATA_YAML, format!("{}1\n", "- ".repeat(5_000))),
        ] {
            let (rc, r) = c_genome_run(
                e,
                ref_c,
                doc.as_bytes(),
                &[("g.fa".into(), FH_C_AUTO, genome.clone())],
            );
            assert_eq!(rc, FH_OK, "{ref_c}");
            assert_eq!(fh_genome_reference_status(r), FH_GENOME_REFERENCE_LIMIT);
            let diagnostic = c_diag(
                r,
                fh_genome_reference_diag_text,
                fh_genome_reference_diag_int,
            );
            assert!(
                diagnostic[1]
                    .as_str()
                    .is_some_and(|c| c.starts_with("LIMIT.")),
                "{diagnostic}"
            );
            fh_genome_reference_free(r);
        }
        // NULLs and handles.
        let mut r = ptr::null_mut();
        assert_eq!(
            fh_engine_genome_reference_result(
                e,
                FH_C_METADATA_JSON,
                ptr::null(),
                1,
                ptr::null(),
                &mut r,
                ptr::null_mut()
            ),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_genome_reference_result(
                e,
                FH_C_METADATA_JSON,
                reference.as_ptr(),
                reference.len(),
                ptr::null(),
                ptr::null_mut(),
                ptr::null_mut()
            ),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_genome_reference_result(
                e,
                FH_C_METADATA_JSON,
                reference.as_ptr(),
                reference.len(),
                e.cast(),
                &mut r,
                ptr::null_mut()
            ),
            FH_E_INVALID_HANDLE
        );
        assert_eq!(
            fh_engine_genome_reference_result(
                e,
                FH_C_METADATA_JSON,
                reference.as_ptr(),
                reference.len(),
                ptr::null(),
                &mut r,
                ptr::null_mut()
            ),
            FH_OK
        );
        let mut code = 0;
        let mut p = ptr::null();
        let mut n = 0;
        assert_eq!(
            fh_genome_reference_match(r, ptr::null_mut(), &mut p, &mut n),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_genome_reference_match(r, &mut code, &mut p, &mut n),
            FH_OK
        );
        assert_eq!(
            fh_genome_reference_matched_at(r, 0, ptr::null_mut()),
            FH_E_NULL_ARG
        );
        fh_genome_reference_free(r);
        assert_eq!(fh_genome_reference_status(r), -1);
        assert_eq!(fh_genome_reference_matched_count(r), 0);
        assert_eq!(
            fh_genome_reference_match(r, &mut code, &mut p, &mut n),
            FH_E_INVALID_HANDLE
        );
        fh_genome_reference_free(r);
        fh_genome_reference_free(ptr::null_mut());
        // A string reference: the reference raises AttributeError on .get.
        let (rc, r) = c_genome_run(
            e,
            FH_C_METADATA_JSON,
            b"\"GCF_1\"",
            &[(
                "g.fa".into(),
                FH_C_AUTO,
                b";~schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\n;~seqcol_id: x\n>s\nA\n"
                    .to_vec(),
            )],
        );
        assert_eq!(rc, FH_OK);
        let shown = c_genome(r);
        fh_genome_reference_free(r);
        let value = engine
            .read_document_value(Container::MetadataJson, b"\"GCF_1\"")
            .unwrap();
        let bytes =
            b";~schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\n;~seqcol_id: x\n>s\nA\n";
        let want = rust_genome(&engine.genome_reference_result(
            &value,
            &[GenomeInput {
                label: "g.fa",
                container: Some(Container::Fasta),
                bytes,
            }],
        ));
        assert_eq!(shown, want);
        fh_engine_free(e);
    }
}

// ------------------------------------------------------------- FHGM

fn blob(m: &serde_json::Value, digest: &str) -> Vec<u8> {
    let packed = BASE64
        .decode(m["blobs"][digest].as_str().expect("blob").as_bytes())
        .unwrap();
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(&packed[..])
        .read_to_end(&mut out)
        .unwrap();
    assert_eq!(sha256_hex(&out), digest, "blob digest");
    out
}

const VERDICTS: [&str; 3] = ["pass", "reject", "not-run"];
const CHECKSUMS: [&str; 3] = ["verify", "stale", "not-run"];

fn fhgm_empty() -> Json {
    json!({
        "status": "report", "report": null, "inexact": [], "divergences": [],
        "message": null, "raised": null, "diagnostic": null,
    })
}

fn rust_rules(
    rules: &std::collections::BTreeMap<String, fair_bioheaders_tools::fhgm::RuleEvidence>,
) -> Json {
    rules
        .iter()
        .map(|(name, e)| json!([name, e.status.as_str(), e.reason]))
        .collect()
}

fn rust_fhgm(result: &Result<FhgmReport, FhgmError>) -> Json {
    let mut out = fhgm_empty();
    match result {
        Ok(r) => {
            out["report"] = json!({
                "label": r.label,
                "contract": r.contract.to_string(),
                "model": r.model.as_str(),
                "header": r.header.as_str(),
                "checksum": r.checksum.as_str(),
                "feature": r.feature.as_str(),
                "feature_reason": r.feature_reason,
                "rule": r.rule,
                "reason": r.reason,
                "base": r.base,
                "base_sha256": r.base_sha256,
                "records": r.records,
                "history": r.history,
                "disclosure": r.disclosure,
                "rules": rust_rules(&r.rules),
                "snapshots": r.snapshots.iter().map(|s| json!([s.subject, rust_rules(&s.rules)])).collect::<Vec<_>>(),
                "pointers": r.pointers.iter().map(|p| json!([p.model_id, p.verdict, p.detail])).collect::<Vec<_>>(),
                "warnings": r.warnings,
                "text": r.text(),
            });
            out["inexact"] = json!(r.inexact);
            out["divergences"] = json!(r.divergences);
        }
        Err(FhgmError::Lane(m)) => {
            out["status"] = "lane".into();
            out["message"] = m.as_str().into();
        }
        Err(FhgmError::Raised {
            python_type,
            message,
            message_exact,
            divergences,
        }) => {
            out["status"] = "raised".into();
            out["raised"] = json!([python_type, message, message_exact]);
            out["divergences"] = json!(divergences);
        }
        Err(FhgmError::Limit(d)) => {
            out["status"] = "limit".into();
            out["diagnostic"] = rust_diag(d);
        }
        Err(FhgmError::Engine(e)) => panic!("engine error {e}"),
    }
    out
}

fn c_list(
    r: *const fh_fhgm,
    count: unsafe extern "C" fn(*const fh_fhgm) -> usize,
    at: unsafe extern "C" fn(*const fh_fhgm, usize, *mut *const u8, *mut usize) -> fh_rc,
) -> Json {
    let mut p = ptr::null();
    let mut n = 0;
    let k = unsafe { count(r) };
    let items: Vec<String> = (0..k)
        .map(|i| {
            assert_eq!(unsafe { at(r, i, &mut p, &mut n) }, FH_OK);
            text_of(p, n)
        })
        .collect();
    assert_eq!(unsafe { at(r, k, &mut p, &mut n) }, FH_E_RANGE);
    json!(items)
}

fn c_rules(r: *const fh_fhgm, snapshot: i64) -> Json {
    let mut name = ptr::null();
    let mut name_n = 0;
    let mut p = ptr::null();
    let mut n = 0;
    let count = unsafe { fh_fhgm_rule_count(r, snapshot) };
    let mut rules = Vec::new();
    for i in 0..count {
        let mut status = -1;
        assert_eq!(
            unsafe {
                fh_fhgm_rule_at(
                    r,
                    snapshot,
                    i,
                    &mut name,
                    &mut name_n,
                    &mut status,
                    &mut p,
                    &mut n,
                )
            },
            FH_OK
        );
        rules.push(json!([
            text_of(name, name_n),
            VERDICTS[status as usize],
            text_of(p, n)
        ]));
    }
    let mut status = -1;
    assert_eq!(
        unsafe {
            fh_fhgm_rule_at(
                r,
                snapshot,
                count,
                ptr::null_mut(),
                ptr::null_mut(),
                &mut status,
                &mut p,
                &mut n,
            )
        },
        FH_E_RANGE
    );
    json!(rules)
}

fn c_fhgm(r: *const fh_fhgm) -> Json {
    let mut out = fhgm_empty();
    let mut p = ptr::null();
    let mut n = 0;
    unsafe {
        match fh_fhgm_status(r) {
            FH_FHGM_REPORT => {
                let layer = |l: i32| {
                    let mut v = -1;
                    assert_eq!(fh_fhgm_layer(r, l, &mut v), FH_OK);
                    v as usize
                };
                let mut v = 0;
                assert_eq!(fh_fhgm_layer(r, 4, &mut v), FH_E_INVALID_ARGUMENT);
                let text = |field: i32| {
                    let mut p = ptr::null();
                    let mut n = 0;
                    match fh_fhgm_text(r, field, &mut p, &mut n) {
                        FH_OK => Json::from(text_of(p, n)),
                        FH_E_RANGE => Json::Null,
                        rc => panic!("text {field}: {rc}"),
                    }
                };
                assert_eq!(fh_fhgm_text(r, 9, &mut p, &mut n), FH_E_INVALID_ARGUMENT);
                let mut records = 0u64;
                let records = match fh_fhgm_records(r, &mut records) {
                    FH_OK => Json::from(records),
                    FH_E_RANGE => Json::Null,
                    rc => panic!("records {rc}"),
                };
                let mut history = 0u64;
                assert_eq!(fh_fhgm_history(r, &mut history), FH_OK);
                let snapshots = fh_fhgm_snapshot_count(r);
                let snapshot_list: Vec<Json> = (0..snapshots)
                    .map(|i| {
                        assert_eq!(fh_fhgm_snapshot_subject(r, i, &mut p, &mut n), FH_OK);
                        json!([text_of(p, n), c_rules(r, i as i64)])
                    })
                    .collect();
                assert_eq!(
                    fh_fhgm_snapshot_subject(r, snapshots, &mut p, &mut n),
                    FH_E_RANGE
                );
                assert_eq!(fh_fhgm_rule_count(r, snapshots as i64), 0);
                assert_eq!(fh_fhgm_rule_count(r, -2), 0);
                let pointers: Vec<Json> = (0..fh_fhgm_pointer_count(r))
                    .map(|i| {
                        let mut fields = Vec::new();
                        for f in [
                            FH_FHGM_POINTER_MODEL_ID,
                            FH_FHGM_POINTER_VERDICT,
                            FH_FHGM_POINTER_DETAIL,
                        ] {
                            assert_eq!(fh_fhgm_pointer(r, i, f, &mut p, &mut n), FH_OK);
                            fields.push(text_of(p, n));
                        }
                        assert_eq!(
                            fh_fhgm_pointer(r, i, 3, &mut p, &mut n),
                            FH_E_INVALID_ARGUMENT
                        );
                        json!(fields)
                    })
                    .collect();
                assert_eq!(
                    fh_fhgm_pointer(r, pointers.len(), 0, &mut p, &mut n),
                    FH_E_RANGE
                );
                out["report"] = json!({
                    "label": text(FH_FHGM_LABEL),
                    "contract": text(FH_FHGM_CONTRACT),
                    "model": VERDICTS[layer(FH_FHGM_MODEL)],
                    "header": VERDICTS[layer(FH_FHGM_HEADER)],
                    "checksum": CHECKSUMS[layer(FH_FHGM_CHECKSUM)],
                    "feature": VERDICTS[layer(FH_FHGM_FEATURE)],
                    "feature_reason": text(FH_FHGM_FEATURE_REASON),
                    "rule": text(FH_FHGM_RULE),
                    "reason": text(FH_FHGM_REASON),
                    "base": text(FH_FHGM_BASE),
                    "base_sha256": text(FH_FHGM_BASE_SHA256),
                    "records": records,
                    "history": history,
                    "disclosure": text(FH_FHGM_DISCLOSURE),
                    "rules": c_rules(r, FH_FHGM_CARRIER),
                    "snapshots": snapshot_list,
                    "pointers": pointers,
                    "warnings": c_list(r, fh_fhgm_warning_count, fh_fhgm_warning_at),
                    "text": text(FH_FHGM_TEXT),
                });
                out["inexact"] = c_list(r, fh_fhgm_inexact_count, fh_fhgm_inexact_at);
                out["divergences"] = c_list(r, fh_fhgm_divergence_count, fh_fhgm_divergence_at);
                assert_eq!(fh_fhgm_message(r, &mut p, &mut n), FH_E_RANGE);
                assert_eq!(
                    fh_fhgm_raised(r, 0, &mut p, &mut n, ptr::null_mut()),
                    FH_E_RANGE
                );
                assert_eq!(fh_fhgm_diag_text(r, 0, &mut p, &mut n), FH_E_RANGE);
            }
            FH_FHGM_LANE => {
                out["status"] = "lane".into();
                assert_eq!(fh_fhgm_message(r, &mut p, &mut n), FH_OK);
                out["message"] = text_of(p, n).into();
                let mut v = 0;
                assert_eq!(fh_fhgm_layer(r, 0, &mut v), FH_E_RANGE);
                assert_eq!(fh_fhgm_text(r, 0, &mut p, &mut n), FH_E_RANGE);
                assert_eq!(fh_fhgm_rule_count(r, FH_FHGM_CARRIER), 0);
                assert_eq!(fh_fhgm_divergence_count(r), 0);
            }
            FH_FHGM_RAISED => {
                out["status"] = "raised".into();
                let mut exact = -1;
                assert_eq!(
                    fh_fhgm_raised(r, FH_HR_RAISED_TYPE, &mut p, &mut n, &mut exact),
                    FH_OK
                );
                let kind = text_of(p, n);
                assert_eq!(
                    fh_fhgm_raised(r, FH_HR_RAISED_MESSAGE, &mut p, &mut n, ptr::null_mut()),
                    FH_OK
                );
                out["raised"] = json!([kind, text_of(p, n), exact == 1]);
                out["divergences"] = c_list(r, fh_fhgm_divergence_count, fh_fhgm_divergence_at);
                assert_eq!(
                    fh_fhgm_raised(r, 2, &mut p, &mut n, ptr::null_mut()),
                    FH_E_INVALID_ARGUMENT
                );
                let mut history = 0;
                assert_eq!(fh_fhgm_history(r, &mut history), FH_E_RANGE);
            }
            FH_FHGM_LIMIT => {
                out["status"] = "limit".into();
                out["diagnostic"] = c_diag(r, fh_fhgm_diag_text, fh_fhgm_diag_int);
            }
            other => panic!("status {other}"),
        }
    }
    out
}

fn c_fhgm_run(
    e: *const fh_engine,
    data: &[u8],
    prior: &[Vec<u8>],
    contract: i32,
    flags: u32,
) -> (fh_rc, *mut fh_fhgm) {
    let pointers: Vec<*const u8> = prior.iter().map(|p| p.as_ptr()).collect();
    let lengths: Vec<usize> = prior.iter().map(Vec::len).collect();
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_engine_fhgm_check_models(
            e,
            data.as_ptr(),
            data.len(),
            if prior.is_empty() {
                ptr::null()
            } else {
                pointers.as_ptr()
            },
            if prior.is_empty() {
                ptr::null()
            } else {
                lengths.as_ptr()
            },
            prior.len(),
            contract,
            flags,
            &mut r,
            &mut err,
        )
    };
    if rc != FH_OK {
        unsafe { fh_error_free(err) };
    }
    (rc, r)
}

#[test]
fn fhgm_c_equals_rust_for_every_manifest_entry() {
    let m = manifest("fhgm-parity.json");
    let entries = m["entries"].as_array().unwrap();
    let engine = Engine::new().unwrap();
    let e = c_engine();
    let mut compared = 0;
    let mut selection_refused = 0;
    let mut marked = 0;
    let mut marked_raises = 0;
    let mut digests = Vec::new();
    for entry in entries {
        let data = blob(&m, entry["input"].as_str().unwrap());
        let prior: Vec<Vec<u8>> = entry["predecessors"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| blob(&m, d.as_str().unwrap()))
            .collect();
        let enabled = gate_value_enabled(entry["enabled"].as_str());
        let contract = match FhgmContract::from_selection(entry["contract"].as_str()) {
            Ok(c) => c,
            Err(_) => {
                // An unknown selection never reaches the engine call: the
                // C caller passes FH_FHGM_NATIVE or FH_FHGM_DRAFT only.
                selection_refused += 1;
                digests.push(None);
                continue;
            }
        };
        let views: Vec<&[u8]> = prior.iter().map(Vec::as_slice).collect();
        let rust = engine.fhgm_check_models(&data, &views, FhgmOptions { enabled, contract });
        if matches!(&rust, Ok(r) if !r.divergences.is_empty()) {
            marked += 1;
        }
        if matches!(&rust, Err(FhgmError::Raised { divergences, .. }) if !divergences.is_empty()) {
            marked_raises += 1;
        }
        let want = canonical(&rust_fhgm(&rust));
        digests.push(Some(sha256_hex(want.as_bytes())));
        let (rc, r) = c_fhgm_run(
            e,
            &data,
            &prior,
            match contract {
                FhgmContract::Native => FH_FHGM_NATIVE,
                FhgmContract::Draft => FH_FHGM_DRAFT,
            },
            if enabled { FH_FHGM_ENABLED } else { 0 },
        );
        assert_eq!(rc, FH_OK, "{}", entry["id"]);
        let got = canonical(&c_fhgm(r));
        unsafe { fh_fhgm_free(r) };
        assert_eq!(got, want, "{}", entry["id"]);
        compared += 1;
    }
    assert_eq!(
        compared + selection_refused,
        entries.len(),
        "every entry accounted for"
    );
    assert!(
        compared >= 1700 && selection_refused < 50,
        "{compared} {selection_refused}"
    );
    assert!(marked > 0, "the divergence marker is projected");
    assert!(
        marked_raises > 0,
        "a raise's divergence marks are projected"
    );
    golden("fhgm", digests);
    unsafe { fh_engine_free(e) };
}

#[test]
fn fhgm_arguments_and_handles() {
    let e = c_engine();
    unsafe {
        // A closed lane is a status with the reference's text.
        let (rc, r) = c_fhgm_run(e, b"##gff-version 3\n", &[], FH_FHGM_NATIVE, 0);
        assert_eq!(rc, FH_OK);
        assert_eq!(fh_fhgm_status(r), FH_FHGM_LANE);
        let mut p = ptr::null();
        let mut n = 0;
        assert_eq!(fh_fhgm_message(r, &mut p, &mut n), FH_OK);
        assert!(text_of(p, n).contains("BIOHEADERS_EXPERIMENTAL_FHGM=1"));
        assert_eq!(fh_fhgm_message(r, ptr::null_mut(), &mut n), FH_E_NULL_ARG);
        fh_fhgm_free(r);
        assert_eq!(fh_fhgm_status(r), -1);
        assert_eq!(fh_fhgm_message(r, &mut p, &mut n), FH_E_INVALID_HANDLE);
        assert_eq!(fh_fhgm_warning_count(r), 0);
        fh_fhgm_free(r);
        fh_fhgm_free(ptr::null_mut());
        // An open lane over a plain GFF3: a report.
        let (rc, r) = c_fhgm_run(e, b"##gff-version 3\n", &[], FH_FHGM_DRAFT, FH_FHGM_ENABLED);
        assert_eq!(rc, FH_OK);
        assert_eq!(fh_fhgm_status(r), FH_FHGM_REPORT);
        let mut v = 0;
        assert_eq!(
            fh_fhgm_layer(r, FH_FHGM_MODEL, ptr::null_mut()),
            FH_E_NULL_ARG
        );
        assert_eq!(fh_fhgm_layer(r, -1, &mut v), FH_E_INVALID_ARGUMENT);
        assert_eq!(fh_fhgm_records(r, ptr::null_mut()), FH_E_NULL_ARG);
        assert_eq!(fh_fhgm_history(r, ptr::null_mut()), FH_E_NULL_ARG);
        let mut status = 0;
        assert_eq!(
            fh_fhgm_rule_at(
                r,
                FH_FHGM_CARRIER,
                0,
                ptr::null_mut(),
                &mut n,
                &mut status,
                &mut p,
                &mut n
            ),
            FH_E_NULL_ARG
        );
        assert_eq!(fh_fhgm_warning_count(r), 1, "the historical replay warns");
        fh_fhgm_free(r);
        // Bad flags, contract, NULLs.
        for (contract, flags) in [(FH_FHGM_NATIVE, 2), (2, FH_FHGM_ENABLED), (-1, 0)] {
            let (rc, r) = c_fhgm_run(e, b"", &[], contract, flags);
            assert_eq!(rc, FH_E_INVALID_ARGUMENT);
            assert!(r.is_null());
        }
        let mut r = ptr::null_mut();
        assert_eq!(
            fh_engine_fhgm_check_models(
                e,
                ptr::null(),
                1,
                ptr::null(),
                ptr::null(),
                0,
                0,
                0,
                &mut r,
                ptr::null_mut()
            ),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_fhgm_check_models(
                e,
                ptr::null(),
                0,
                ptr::null(),
                ptr::null(),
                1,
                0,
                0,
                &mut r,
                ptr::null_mut()
            ),
            FH_E_NULL_ARG
        );
        let pointers = [ptr::null::<u8>()];
        let lengths = [3usize];
        assert_eq!(
            fh_engine_fhgm_check_models(
                e,
                ptr::null(),
                0,
                pointers.as_ptr(),
                lengths.as_ptr(),
                1,
                0,
                0,
                &mut r,
                ptr::null_mut()
            ),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_fhgm_check_models(
                e,
                ptr::null(),
                0,
                ptr::null(),
                ptr::null(),
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut()
            ),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_fhgm_check_models(
                ptr::null(),
                ptr::null(),
                0,
                ptr::null(),
                ptr::null(),
                0,
                0,
                0,
                &mut r,
                ptr::null_mut()
            ),
            FH_E_NULL_ARG
        );
        fh_engine_free(e);
    }
}

#[test]
fn abi_is_0_7() {
    assert_eq!((fh_abi_major(), fh_abi_minor()), (0, 7));
}

/// `fh_fhgm_bundle` (ABI 0.5) is the Rust API's text for each contract: the
/// bundled registry entry verbatim, and the SHA-256 of the bytes this build
/// carries for every file it names, which are the digests the rows record.
#[test]
fn fhgm_bundle_is_the_engine_copy() {
    let registry: Json = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../fair-bioheaders-tools-bundles/data/fhgm/registry.json"),
        )
        .unwrap(),
    )
    .unwrap();
    for (contract, c, key) in [
        (FhgmContract::Native, FH_FHGM_NATIVE, "modelContracts"),
        (FhgmContract::Draft, FH_FHGM_DRAFT, "drafts"),
    ] {
        let (mut p, mut n) = (ptr::null(), 0usize);
        assert_eq!(unsafe { fh_fhgm_bundle(c, &mut p, &mut n) }, FH_OK);
        let text = std::str::from_utf8(unsafe { std::slice::from_raw_parts(p, n) }).unwrap();
        assert_eq!(unsafe { *p.add(n) }, 0, "NUL-terminated");
        assert_eq!(text, fair_bioheaders_tools::fhgm_bundle_json(contract));
        let bundle: Json = serde_json::from_str(text).unwrap();
        let entry = &registry[key]["FHGM"];
        assert_eq!(bundle["entry"], *entry);
        let mut rows: Vec<&Json> = entry["files"].as_object().unwrap().values().collect();
        rows.extend(entry["bases"].as_array().unwrap());
        assert_eq!(rows.len(), 4);
        for row in rows {
            let file = row["file"].as_str().unwrap();
            assert_eq!(bundle["sha256"][file], row["sha256"], "{file}");
        }
    }
    let (mut p, mut n) = (ptr::null(), 0usize);
    assert_eq!(
        unsafe { fh_fhgm_bundle(2, &mut p, &mut n) },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { fh_fhgm_bundle(FH_FHGM_NATIVE, ptr::null_mut(), &mut n) },
        FH_E_NULL_ARG
    );
}

/// `FH_LIMIT_SEQCOL_MEMORY_BYTES` (ABI 0.7, specs/019): an engine whose options set
/// `kind`s to these values (raised when `raise`), or the call error.
fn engine_with_limits(limits: &[(i32, u64, bool)]) -> Result<*mut fh_engine, String> {
    let mut o = ptr::null_mut();
    unsafe {
        assert_eq!(fh_options_new(&mut o), FH_OK);
        for &(kind, value, raise) in limits {
            let rc = if raise {
                fh_options_raise_limit(o, kind, value)
            } else {
                fh_options_set_limit(o, kind, value)
            };
            assert_eq!(rc, FH_OK);
        }
        let (mut e, mut err) = (ptr::null_mut(), ptr::null_mut());
        let rc = fh_engine_new(o, &mut e, &mut err);
        fh_options_free(o);
        if rc == FH_OK {
            return Ok(e);
        }
        let (mut p, mut n) = (ptr::null(), 0);
        fh_error_message(err, &mut p, &mut n);
        let text = text_of(p, n);
        fh_error_free(err);
        Err(format!("{rc}: {text}"))
    }
}

/// The SeqCol of `data`: its status, its record count and its diagnostic's
/// code and message (if rejected).
fn c_seqcol_outcome(e: *const fh_engine, data: &[u8]) -> (i32, usize, Option<(String, String)>) {
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    unsafe {
        assert_eq!(
            fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err),
            FH_OK
        );
        let status = fh_seqcol_status(r);
        let count = fh_seqcol_count(r);
        let diag = (status == FH_SEQCOL_REJECTED).then(|| {
            let text = |field| {
                let (mut p, mut n) = (ptr::null(), 0);
                assert_eq!(fh_seqcol_diag_text(r, field, &mut p, &mut n), FH_OK);
                text_of(p, n)
            };
            (text(FH_DIAG_CODE), text(FH_DIAG_MESSAGE))
        });
        fh_seqcol_free(r);
        (status, count, diag)
    }
}

/// The applied limits of `e`, from a verify result's provenance.
fn c_limits_applied(e: *const fh_engine) -> Json {
    let data = b">s\nA\n";
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    unsafe {
        assert_eq!(
            fh_verify_bytes(
                e,
                0,
                FH_C_FASTA,
                data.as_ptr(),
                data.len(),
                &mut r,
                &mut err
            ),
            FH_OK
        );
        let (mut p, mut n) = (ptr::null(), 0);
        assert_eq!(
            fh_result_provenance(r, FH_PROV_LIMITS_APPLIED, &mut p, &mut n),
            FH_OK
        );
        let applied: Json = serde_json::from_str(&text_of(p, n)).unwrap();
        fh_result_free(r);
        applied
    }
}

#[test]
fn seqcol_memory_bytes_is_its_own_limit_kind() {
    assert_eq!(FH_LIMIT_SEQCOL_MEMORY_BYTES, 10);
    let seqcol_entry = |e| {
        let applied = c_limits_applied(e);
        let list = applied.as_array().unwrap();
        // Appended: the last entry.
        let last = list.last().unwrap().clone();
        assert_eq!(last["kind"], "seqcol_memory_bytes");
        let memory = list
            .iter()
            .find(|x| x["kind"] == "in_memory_decompressed_bytes")
            .unwrap()
            .clone();
        (last, memory)
    };
    // Default 2 GiB; in_memory_decompressed_bytes stays 1 GiB.
    let e = engine_with_limits(&[]).unwrap();
    let (seqcol, memory) = seqcol_entry(e);
    assert_eq!(seqcol["value"], 1u64 << 31);
    assert_eq!(seqcol["raised"], false);
    assert_eq!(memory["value"], 1u64 << 30);
    unsafe { fh_engine_free(e) };
    // Above the default needs fh_options_raise_limit.
    let err =
        engine_with_limits(&[(FH_LIMIT_SEQCOL_MEMORY_BYTES, (1 << 31) + 1, false)]).unwrap_err();
    assert!(
        err.starts_with(&format!("{FH_E_INVALID_ARGUMENT}: ")),
        "{err}"
    );
    assert!(err.contains("seqcol_memory_bytes"), "{err}");
    let e = engine_with_limits(&[(FH_LIMIT_SEQCOL_MEMORY_BYTES, 3 << 30, true)]).unwrap();
    let (seqcol, _) = seqcol_entry(e);
    assert_eq!(seqcol["value"], 3u64 << 30);
    assert_eq!(seqcol["raised"], true);
    unsafe { fh_engine_free(e) };

    // The boundary: 1,000 one-byte names fit in exactly `fits` bytes.
    let records = b">r\nA\n".repeat(1_000);
    let fits = 1024 + 1_000 * (256 + 2) + 8;
    for data in [records.clone(), gzip(&records)] {
        let e = engine_with_limits(&[(FH_LIMIT_SEQCOL_MEMORY_BYTES, fits, false)]).unwrap();
        assert_eq!(
            c_seqcol_outcome(e, &data),
            (FH_SEQCOL_COMPUTED, 1_000, None)
        );
        unsafe { fh_engine_free(e) };
        let e = engine_with_limits(&[(FH_LIMIT_SEQCOL_MEMORY_BYTES, fits - 1, false)]).unwrap();
        let (status, count, diag) = c_seqcol_outcome(e, &data);
        assert_eq!((status, count), (FH_SEQCOL_REJECTED, 0));
        let (code, message) = diag.unwrap();
        assert_eq!(code, "LIMIT.seqcol-memory-bytes");
        assert!(
            message.contains(&format!("seqcol_memory_bytes limit of {} bytes", fits - 1)),
            "{message}"
        );
        assert!(
            message.contains("raise the seqcol_memory_bytes limit"),
            "{message}"
        );
        unsafe { fh_engine_free(e) };
    }

    // in_memory_decompressed_bytes no longer bounds the collection: 20,000
    // records under 64 KiB are computed, while the FHR header lines the strip
    // stage holds are still its LIMIT.in-memory-decompressed-bytes.
    let e =
        engine_with_limits(&[(FH_LIMIT_IN_MEMORY_DECOMPRESSED_BYTES, 64 << 10, false)]).unwrap();
    let many = b">r\nA\n".repeat(20_000);
    assert_eq!(
        c_seqcol_outcome(e, &gzip(&many)),
        (FH_SEQCOL_COMPUTED, 20_000, None)
    );
    let mut header = Vec::new();
    for i in 0..600 {
        header.extend_from_slice(format!(";~key{i}: {}\n", "v".repeat(40)).as_bytes());
    }
    header.extend_from_slice(b">s\nACGT\n");
    let (status, _, diag) = c_seqcol_outcome(e, &header);
    assert_eq!(status, FH_SEQCOL_REJECTED);
    assert_eq!(diag.unwrap().0, "LIMIT.in-memory-decompressed-bytes");
    unsafe { fh_engine_free(e) };
}
