// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The writer exports (ABI 0.3): combine, convert and vitalStats.
//!
//! Every entry of the W2 manifests (`fair-bioheaders-tools/tests/corpus/
//! {combine,convert,vitalstats}-parity.json`) runs through the Rust API and
//! the exported symbols. Each result is projected field by field (status,
//! output digest and length, header type, checksum, bytes written, every
//! diagnostic field, every statistic, warnings, messages) into one canonical
//! text; the C projection must equal the Rust API's, the path/file variants
//! must equal the in-memory ones, and the Rust projection's SHA-256 must
//! equal the committed `w2-abi-projection.json`, which the PyO3 tests check
//! the binding against too (so C, Rust and Python agree through one file).
//! `FH_REGENERATE_PROJECTION=1` rewrites that file from the Rust API (run
//! with `--test-threads=1`: each test rewrites its own section).

use fair_bioheaders_tools::{
    CombineError, Combined, Container, Diagnostic, Engine, Layer, Severity, VitalStats,
    VitalStatsError,
};
use fhcore::*;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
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

/// The default engine (`family-1`, specs/020).
fn engine() -> *mut fh_engine {
    let mut e = ptr::null_mut();
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, &mut err) },
        FH_OK
    );
    e
}

/// An engine with the `python` profile, for the W2 projection golden: it
/// is shared with the Python binding's suite, which reads the toolkit 0.13
/// reference (Specification v0.8.0); the default `family-1` reads raw-main
/// as v1.0.0.
fn golden_engine() -> *mut fh_engine {
    let mut o = ptr::null_mut();
    assert_eq!(unsafe { fh_options_new(&mut o) }, FH_OK);
    let id = b"python";
    assert_eq!(
        unsafe { fh_options_set_profile(o, id.as_ptr(), id.len()) },
        FH_OK
    );
    let mut e = ptr::null_mut();
    let mut err = ptr::null_mut();
    assert_eq!(unsafe { fh_engine_new(o, &mut e, &mut err) }, FH_OK);
    unsafe { fh_options_free(o) };
    e
}

/// The Rust API engine with the same `python` profile as [`golden_engine`].
fn python_engine() -> Engine {
    fair_bioheaders_tools::EngineBuilder::new()
        .profile("python")
        .build()
        .unwrap()
}

fn error_text(err: *mut fh_error) -> String {
    if err.is_null() {
        return String::new();
    }
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(&bytes_of(p, n)).into_owned();
    unsafe { fh_error_free(err) };
    text
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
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

/// The path of a manifest input, or None when its corpus is absent (allowed
/// only outside CI with FH_ALLOW_MISSING_CORPUS=1).
fn input(rel: &str) -> Option<PathBuf> {
    let found = resolve(rel);
    if found.is_none()
        && (std::env::var("CI").is_ok()
            || std::env::var("FH_ALLOW_MISSING_CORPUS").as_deref() != Ok("1"))
    {
        panic!("unresolvable {rel}: set FH_SPEC_34BBE21A/FH_SPEC_V060");
    }
    found
}

fn manifest(name: &str) -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            repo().join(format!("crates/fair-bioheaders-tools/tests/corpus/{name}")),
        )
        .unwrap(),
    )
    .unwrap()
}

/// (C constant, Rust container) for a manifest format name.
fn format(name: &str) -> (i32, Container) {
    match name {
        "yaml" => (FH_C_METADATA_YAML, Container::MetadataYaml),
        "json" => (FH_C_METADATA_JSON, Container::MetadataJson),
        "fasta" => (FH_C_FASTA, Container::Fasta),
        "fhp-fasta" => (FH_C_FHP_FASTA, Container::FhpFasta),
        "gfa" => (FH_C_GFA, Container::Gfa),
        "gff3" => (FH_C_GFF3, Container::Gff3),
        other => panic!("unknown format {other}"),
    }
}

// ------------------------------------------------------------ projections

/// One diagnostic, canonically: the PyO3 tests build the same line.
#[allow(clippy::too_many_arguments)]
fn diag_line(
    severity: &str,
    code: &str,
    rule: Option<&str>,
    layer: &str,
    line: i64,
    offset: i64,
    len: i64,
    pointer: Option<&str>,
    message: &str,
) -> String {
    let int = |v: i64| {
        if v < 0 { "-".to_owned() } else { v.to_string() }
    };
    format!(
        "diag={severity}|{code}|{}|{layer}|{}|{}|{}|{}|{message}\n",
        rule.unwrap_or("-"),
        int(line),
        int(offset),
        int(len),
        pointer.unwrap_or("-")
    )
}

fn rust_diag(d: &Diagnostic) -> String {
    let opt = |v: Option<u64>| v.map_or(-1, |x| x as i64);
    diag_line(
        if d.severity == Severity::Error {
            "error"
        } else {
            "warning"
        },
        d.code,
        d.rule,
        d.layer.as_str(),
        opt(d.location.header_line),
        opt(d.location.byte_offset),
        opt(d.location.byte_len),
        d.location.json_pointer.as_deref(),
        &d.message,
    )
}

/// A written result: `output` is the produced bytes (in memory or the file).
fn written_projection(
    status: &str,
    output: Option<&[u8]>,
    header_type: Option<&str>,
    checksum: Option<&str>,
    output_bytes: u64,
    diags: &[String],
) -> String {
    let mut s = format!("status={status}\n");
    if let Some(o) = output {
        writeln!(s, "output={}:{}", sha256_hex(o), o.len()).unwrap();
    }
    writeln!(s, "header_type={}", header_type.unwrap_or("-")).unwrap();
    writeln!(s, "checksum={}", checksum.unwrap_or("-")).unwrap();
    writeln!(s, "output_bytes={output_bytes}").unwrap();
    for d in diags {
        s.push_str(d);
    }
    s
}

fn rust_combined(result: &Result<Combined, CombineError>) -> String {
    match result {
        Ok(c) => written_projection(
            "written",
            Some(&c.output),
            Some(&c.header_type),
            Some(&c.checksum),
            c.output.len() as u64,
            &c.warnings.iter().map(rust_diag).collect::<Vec<_>>(),
        ),
        Err(CombineError::Rejected(d)) => {
            written_projection("rejected", None, None, None, 0, &[rust_diag(d)])
        }
        Err(CombineError::OutOfMemory(m)) => format!("out-of-memory={m}\n"),
        Err(CombineError::Engine(e)) => format!("engine-error={e}\n"),
    }
}

fn rust_converted(result: &Result<fair_bioheaders_tools::Converted, CombineError>) -> String {
    match result {
        Ok(c) => written_projection(
            "written",
            Some(&c.output),
            Some(&c.header_type),
            None,
            c.output.len() as u64,
            &c.warnings.iter().map(rust_diag).collect::<Vec<_>>(),
        ),
        Err(CombineError::Rejected(d)) => {
            written_projection("rejected", None, None, None, 0, &[rust_diag(d)])
        }
        Err(CombineError::OutOfMemory(m)) => format!("out-of-memory={m}\n"),
        Err(CombineError::Engine(e)) => format!("engine-error={e}\n"),
    }
}

const STAT_NAMES: [&str; 12] = [
    "totalBasePairs",
    "numberContigs",
    "numberScaffolds",
    "N50",
    "L50",
    "N90",
    "L90",
    "scaffoldN50",
    "scaffoldL50",
    "scaffoldN90",
    "scaffoldL90",
    "gcHundredths",
];

fn stats_projection(
    status: &str,
    values: [Option<u64>; 12],
    warnings: &[String],
    message: Option<&str>,
    diag: Option<String>,
) -> String {
    let mut s = format!("status={status}\n");
    for (name, v) in STAT_NAMES.iter().zip(values) {
        writeln!(s, "{name}={}", v.map_or("-".to_owned(), |v| v.to_string())).unwrap();
    }
    for w in warnings {
        writeln!(s, "warning={w}").unwrap();
    }
    writeln!(s, "message={}", message.unwrap_or("-")).unwrap();
    s.push_str(&diag.unwrap_or_default());
    s
}

fn rust_values(v: &VitalStats) -> [Option<u64>; 12] {
    let c = v.contig_nx.map(|x| x.map(Some)).unwrap_or([None; 4]);
    let [a, b, d, e] = v.scaffold_nx;
    [
        Some(v.total_base_pairs),
        Some(v.number_contigs),
        Some(v.number_scaffolds),
        c[0],
        c[1],
        c[2],
        c[3],
        Some(a),
        Some(b),
        Some(d),
        Some(e),
        v.gc_hundredths,
    ]
}

fn rust_stats(result: &Result<(VitalStats, Vec<String>), VitalStatsError>) -> String {
    match result {
        Ok((v, w)) => stats_projection("computed", rust_values(v), w, None, None),
        Err(VitalStatsError::Framing(d)) => {
            stats_projection("rejected", [None; 12], &[], None, Some(rust_diag(d)))
        }
        Err(VitalStatsError::Data(m)) => {
            stats_projection("no-stats", [None; 12], &[], Some(m), None)
        }
        Err(VitalStatsError::Engine(e)) => format!("engine-error={e}\n"),
        Err(VitalStatsError::OutOfMemory(m)) => format!("out-of-memory={m}\n"),
    }
}

// ------------------------------------------------------------ C side

fn c_diag(
    text: impl Fn(i32, *mut *const u8, *mut usize) -> fh_rc,
    int: impl Fn(i32, *mut i64) -> fh_rc,
) -> String {
    let field = |f: i32| {
        let (mut p, mut n) = (ptr::null(), 0usize);
        match text(f, &mut p, &mut n) {
            FH_OK => {
                assert_eq!(unsafe { *p.add(n) }, 0, "trailing NUL");
                Some(text_of(p, n))
            }
            FH_E_RANGE => None,
            rc => panic!("diag text rc {rc}"),
        }
    };
    let number = |f: i32| {
        let mut v = 0i64;
        assert_eq!(int(f, &mut v), FH_OK);
        v
    };
    let severity = number(FH_DIAG_SEVERITY);
    assert_eq!(number(FH_DIAG_PARENT_INDEX), -1);
    diag_line(
        if severity == 0 { "error" } else { "warning" },
        &field(FH_DIAG_CODE).unwrap(),
        field(FH_DIAG_RULE).as_deref(),
        Layer::ALL[number(FH_DIAG_LAYER) as usize].as_str(),
        number(FH_DIAG_LINE),
        number(FH_DIAG_BYTE_OFFSET),
        number(FH_DIAG_BYTE_LEN),
        field(FH_DIAG_JSON_POINTER).as_deref(),
        &field(FH_DIAG_MESSAGE).unwrap(),
    )
}

/// The projection of a `fh_written`; `file` is the output file's bytes for
/// the path form (which has no in-memory output).
fn c_written(r: *const fh_written, file: Option<&[u8]>) -> String {
    let status = unsafe { fh_written_status(r) };
    let (mut p, mut n) = (ptr::null(), 0usize);
    let output = match unsafe { fh_written_output(r, &mut p, &mut n) } {
        FH_OK => {
            assert_eq!(unsafe { *p.add(n) }, 0);
            assert!(file.is_none(), "a file combine has no in-memory output");
            Some(bytes_of(p, n))
        }
        FH_E_RANGE => file.map(<[u8]>::to_vec),
        rc => panic!("fh_written_output rc {rc}"),
    };
    let text = |f: i32| {
        let (mut p, mut n) = (ptr::null(), 0usize);
        match unsafe { fh_written_text(r, f, &mut p, &mut n) } {
            FH_OK => Some(text_of(p, n)),
            FH_E_RANGE => None,
            rc => panic!("fh_written_text rc {rc}"),
        }
    };
    let mut bytes = 0u64;
    assert_eq!(unsafe { fh_written_output_bytes(r, &mut bytes) }, FH_OK);
    let count = unsafe { fh_written_diagnostic_count(r) };
    let diags: Vec<String> = (0..count)
        .map(|i| {
            c_diag(
                |f, p, n| unsafe { fh_written_diag_text(r, i, f, p, n) },
                |f, v| unsafe { fh_written_diag_int(r, i, f, v) },
            )
        })
        .collect();
    let (mut p, mut n) = (ptr::null(), 0usize);
    assert_eq!(
        unsafe { fh_written_diag_text(r, count, FH_DIAG_CODE, &mut p, &mut n) },
        FH_E_RANGE
    );
    match status {
        FH_WRITTEN_OK => written_projection(
            "written",
            output.as_deref(),
            text(FH_WRITTEN_HEADER_TYPE).as_deref(),
            text(FH_WRITTEN_CHECKSUM).as_deref(),
            bytes,
            &diags,
        ),
        FH_WRITTEN_REJECTED => {
            assert!(output.is_none() || file.is_some());
            assert_eq!(text(FH_WRITTEN_HEADER_TYPE), None);
            assert_eq!(count, 1);
            written_projection("rejected", None, None, None, bytes, &diags)
        }
        other => panic!("status {other}"),
    }
}

fn c_stats(r: *const fh_stats) -> String {
    let status = match unsafe { fh_stats_status(r) } {
        FH_STATS_COMPUTED => "computed",
        FH_STATS_REJECTED => "rejected",
        FH_STATS_NO_STATS => "no-stats",
        other => panic!("status {other}"),
    };
    let mut values = [None; 12];
    for (f, slot) in values.iter_mut().enumerate() {
        let mut v = 0u64;
        *slot = match unsafe { fh_stats_value(r, f as i32, &mut v) } {
            FH_OK => Some(v),
            FH_E_RANGE => None,
            rc => panic!("fh_stats_value rc {rc}"),
        };
    }
    let mut v = 0u64;
    assert_eq!(
        unsafe { fh_stats_value(r, 12, &mut v) },
        FH_E_INVALID_ARGUMENT
    );
    let warnings: Vec<String> = (0..unsafe { fh_stats_warning_count(r) })
        .map(|i| {
            let (mut p, mut n) = (ptr::null(), 0usize);
            assert_eq!(unsafe { fh_stats_warning_at(r, i, &mut p, &mut n) }, FH_OK);
            text_of(p, n)
        })
        .collect();
    let (mut p, mut n) = (ptr::null(), 0usize);
    let message = match unsafe { fh_stats_message(r, &mut p, &mut n) } {
        FH_OK => Some(text_of(p, n)),
        FH_E_RANGE => None,
        rc => panic!("fh_stats_message rc {rc}"),
    };
    let mut probe = 0i64;
    let diag = match unsafe { fh_stats_diag_int(r, FH_DIAG_SEVERITY, &mut probe) } {
        FH_OK => Some(c_diag(
            |f, p, n| unsafe { fh_stats_diag_text(r, f, p, n) },
            |f, v| unsafe { fh_stats_diag_int(r, f, v) },
        )),
        FH_E_RANGE => None,
        rc => panic!("fh_stats_diag_int rc {rc}"),
    };
    stats_projection(status, values, &warnings, message.as_deref(), diag)
}

fn combine_c(e: *const fh_engine, mc: i32, meta: &[u8], sc: i32, seq: &[u8]) -> String {
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_engine_combine_bytes(
            e,
            mc,
            meta.as_ptr(),
            meta.len(),
            sc,
            seq.as_ptr(),
            seq.len(),
            &mut r,
            &mut err,
        )
    };
    if rc != FH_OK {
        return format!("rc={rc}: {}\n", error_text(err));
    }
    let p = c_written(r, None);
    unsafe { fh_written_free(r) };
    p
}

fn path_bytes(p: &Path) -> Vec<u8> {
    p.to_str().unwrap().as_bytes().to_vec()
}

fn combine_file_c(
    e: *const fh_engine,
    mc: i32,
    meta: &Path,
    sc: i32,
    seq: &Path,
    out: &Path,
) -> (fh_rc, String) {
    let (m, s, o) = (path_bytes(meta), path_bytes(seq), path_bytes(out));
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_engine_combine_file(
            e,
            mc,
            m.as_ptr(),
            m.len(),
            sc,
            s.as_ptr(),
            s.len(),
            o.as_ptr(),
            o.len(),
            &mut r,
            &mut err,
        )
    };
    if rc != FH_OK {
        return (rc, error_text(err));
    }
    let file = std::fs::read(out).ok();
    // The output file stands in for the in-memory output; a descriptor
    // output (write-only on macOS) cannot be read back and has none.
    let p = c_written(
        r,
        if unsafe { fh_written_status(r) } == FH_WRITTEN_OK {
            file.as_deref()
        } else {
            None
        },
    );
    unsafe { fh_written_free(r) };
    (rc, p)
}

fn convert_c(e: *const fh_engine, from: i32, data: &[u8], to: i32) -> String {
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_engine_convert_bytes(e, from, data.as_ptr(), data.len(), to, &mut r, &mut err)
    };
    if rc != FH_OK {
        return format!("rc={rc}: {}\n", error_text(err));
    }
    let p = c_written(r, None);
    unsafe { fh_written_free(r) };
    p
}

fn stats_c(e: *const fh_engine, data: &[u8]) -> String {
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe { fh_engine_vital_stats_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err) };
    assert_eq!(rc, FH_OK, "{}", error_text(err));
    let p = c_stats(r);
    unsafe { fh_stats_free(r) };
    p
}

fn stats_file_c(e: *const fh_engine, path: &Path) -> String {
    let b = path_bytes(path);
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe { fh_engine_vital_stats_file(e, b.as_ptr(), b.len(), &mut r, &mut err) };
    assert_eq!(rc, FH_OK, "{}", error_text(err));
    let p = c_stats(r);
    unsafe { fh_stats_free(r) };
    p
}

// ------------------------------------------------------------ the golden file

const GOLDEN: &str = "crates/fair-bioheaders-tools/tests/corpus/w2-abi-projection.json";

/// Compare (or, with FH_REGENERATE_PROJECTION=1, record) the Rust API's
/// projection digests for one manifest.
fn golden(section: &str, digests: Vec<Option<String>>) {
    let path = repo().join(GOLDEN);
    let mut doc: serde_json::Value = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_else(|| serde_json::json!({}));
    if std::env::var("FH_REGENERATE_PROJECTION").as_deref() == Ok("1") {
        assert!(
            digests.iter().all(Option::is_some),
            "regenerating needs every corpus"
        );
        doc["about"] = "SHA-256 of each W2 manifest entry's canonical result projection \
                        (crates/fair-bioheaders-tools-capi/tests/writers_abi.rs and \
                        crates/fair-bioheaders-tools-python/tests/test_writers.py build it); \
                        in manifest order"
            .into();
        doc[section] = digests.into_iter().flatten().collect::<Vec<_>>().into();
        std::fs::write(&path, serde_json::to_string_pretty(&doc).unwrap() + "\n").unwrap();
        return;
    }
    let want = doc[section]
        .as_array()
        .unwrap_or_else(|| panic!("{GOLDEN} has no {section}"));
    assert_eq!(want.len(), digests.len(), "{section}: entry count");
    let mut differ = Vec::new();
    for (i, (w, d)) in want.iter().zip(&digests).enumerate() {
        if let Some(d) = d {
            if w.as_str() != Some(d.as_str()) {
                differ.push(i);
            }
        }
    }
    assert!(
        differ.is_empty(),
        "{section}: the Rust API's projection differs from {GOLDEN} at entries {differ:?}"
    );
}

fn digest(projection: &str) -> String {
    sha256_hex(projection.as_bytes())
}

// ------------------------------------------------------------ manifest parity

#[test]
fn combine_manifest_parity() {
    let manifest = manifest("combine-parity.json");
    let entries = manifest["entries"].as_array().unwrap();
    let e = golden_engine();
    let safe = python_engine();
    let scratch = std::env::temp_dir().join(format!("fh-w2abi-combine-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let (mut failures, mut digests, mut ran) = (Vec::new(), Vec::new(), 0usize);
    for (i, entry) in entries.iter().enumerate() {
        let s = |k: &str| entry[k].as_str().unwrap();
        let (Some(meta_path), Some(seq_path)) = (input(s("metadata")), input(s("sequence"))) else {
            digests.push(None);
            continue;
        };
        ran += 1;
        let (mc, mrust) = format(s("metadata_format"));
        let (sc, srust) = format(s("kind"));
        let meta = std::fs::read(&meta_path).unwrap();
        let seq = std::fs::read(&seq_path).unwrap();
        let label = format!("{i}: {} + {}", s("metadata"), s("sequence"));
        let rust = safe.combine_bytes(&meta, mrust, &seq, srust);
        let want = rust_combined(&rust);
        digests.push(Some(digest(&want)));
        // The manifest's reference outcome.
        match (&rust, entry.get("output_sha256").and_then(|v| v.as_str())) {
            (Ok(c), Some(sha)) if sha256_hex(&c.output) == sha && c.checksum == s("checksum") => {}
            (Err(CombineError::Rejected(_)), None) => {}
            _ => failures.push(format!("{label}: Rust API differs from the manifest")),
        }
        let got = combine_c(e, mc, &meta, sc, &seq);
        if got != want {
            failures.push(format!("{label}: C bytes\n{got}\nvs Rust\n{want}"));
        }
        // Path to path: the same projection, the output file in place of
        // the in-memory output; a rejection leaves no file.
        let out = scratch.join(format!("out-{i}"));
        let (rc, got) = combine_file_c(e, mc, &meta_path, sc, &seq_path, &out);
        if rc != FH_OK || got != want {
            failures.push(format!("{label}: C file rc {rc}\n{got}\nvs Rust\n{want}"));
        }
        if rust.is_err() && out.exists() {
            failures.push(format!("{label}: a rejected file combine left an output"));
        }
        let _ = std::fs::remove_file(&out);
    }
    for name in std::fs::read_dir(&scratch).unwrap() {
        failures.push(format!("stray file {:?}", name.unwrap().file_name()));
    }
    std::fs::remove_dir_all(&scratch).unwrap();
    unsafe { fh_engine_free(e) };
    assert!(
        failures.is_empty(),
        "{}",
        failures[..failures.len().min(10)].join("\n")
    );
    assert_eq!(entries.len(), 1057);
    golden("combine", digests);
    eprintln!("combine ABI parity: {ran} of {} entries", entries.len());
}

#[test]
fn convert_manifest_parity() {
    let manifest = manifest("convert-parity.json");
    let entries = manifest["entries"].as_array().unwrap();
    let e = golden_engine();
    let safe = python_engine();
    let (mut failures, mut digests, mut ran) = (Vec::new(), Vec::new(), 0usize);
    for (i, entry) in entries.iter().enumerate() {
        let s = |k: &str| entry[k].as_str().unwrap();
        let Some(path) = input(s("input")) else {
            digests.push(None);
            continue;
        };
        ran += 1;
        let data = std::fs::read(&path).unwrap();
        let (fc, frust) = format(s("input_format"));
        let (tc, trust) = format(s("output_format"));
        let label = format!("{i}: {} -> {}", s("input"), s("output_format"));
        let rust = safe.convert_bytes(&data, frust, trust);
        let want = rust_converted(&rust);
        digests.push(Some(digest(&want)));
        match (&rust, entry.get("output_sha256").and_then(|v| v.as_str())) {
            (Ok(c), Some(sha)) if sha256_hex(&c.output) == sha => {}
            (Err(CombineError::Rejected(_)), None) => {}
            _ => failures.push(format!("{label}: Rust API differs from the manifest")),
        }
        let got = convert_c(e, fc, &data, tc);
        if got != want {
            failures.push(format!("{label}: C\n{got}\nvs Rust\n{want}"));
        }
    }
    unsafe { fh_engine_free(e) };
    assert!(
        failures.is_empty(),
        "{}",
        failures[..failures.len().min(10)].join("\n")
    );
    assert_eq!(entries.len(), 3021);
    golden("convert", digests);
    eprintln!("convert ABI parity: {ran} of {} entries", entries.len());
}

#[test]
fn vitalstats_manifest_parity() {
    let manifest = manifest("vitalstats-parity.json");
    let entries = manifest["entries"].as_array().unwrap();
    let e = engine();
    let safe = Engine::new().unwrap();
    let scratch = std::env::temp_dir().join(format!("fh-w2abi-stats-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let (mut failures, mut digests, mut ran) = (Vec::new(), Vec::new(), 0usize);
    for (i, entry) in entries.iter().enumerate() {
        let (path, data) = match entry.get("file").and_then(|f| f.as_str()) {
            Some(rel) => {
                let Some(path) = input(rel) else {
                    digests.push(None);
                    continue;
                };
                let data = std::fs::read(&path).unwrap();
                (path, data)
            }
            None => {
                let data = data_encoding::BASE64
                    .decode(entry["input_base64"].as_str().unwrap().as_bytes())
                    .unwrap();
                let path = scratch.join(format!("in-{i}"));
                std::fs::write(&path, &data).unwrap();
                (path, data)
            }
        };
        ran += 1;
        let rust = safe.vital_stats_bytes(&data);
        let want = rust_stats(&rust);
        digests.push(Some(digest(&want)));
        if rust.is_ok() != entry.get("stats").is_some() {
            failures.push(format!("{i}: Rust API outcome differs from the manifest"));
        }
        let got = stats_c(e, &data);
        if got != want {
            failures.push(format!("{i}: C bytes\n{got}\nvs Rust\n{want}"));
        }
        let got = stats_file_c(e, &path);
        if got != want {
            failures.push(format!("{i}: C file\n{got}\nvs Rust\n{want}"));
        }
    }
    std::fs::remove_dir_all(&scratch).unwrap();
    unsafe { fh_engine_free(e) };
    assert!(
        failures.is_empty(),
        "{}",
        failures[..failures.len().min(10)].join("\n")
    );
    assert_eq!(entries.len(), 908);
    golden("vitalstats", digests);
    eprintln!("vitalStats ABI parity: {ran} of {} entries", entries.len());
}

// ------------------------------------------------------------ arguments and files

fn example(name: &str) -> PathBuf {
    repo().join("examples").join(name)
}

const SEQ: &[u8] = b">s\nACGT\n";

#[test]
fn version_is_0_3() {
    assert_eq!((fh_abi_major(), fh_abi_minor()), (0, 7));
}

#[test]
fn arguments_and_handles() {
    let e = engine();
    let meta = std::fs::read(example("example.fhr.fasta")).unwrap();
    let mut w: *mut fh_written = ptr::null_mut();
    let mut err = ptr::null_mut();
    let call = |mc: i32,
                m: *const u8,
                mn: usize,
                sc: i32,
                s: *const u8,
                sn: usize,
                out: *mut *mut fh_written| unsafe {
        let mut err = ptr::null_mut();
        let rc = fh_engine_combine_bytes(e, mc, m, mn, sc, s, sn, out, &mut err);
        error_text(err);
        rc
    };
    // NULL data with a length, NULL out, AUTO or metadata sequence containers.
    assert_eq!(
        call(
            FH_C_FASTA,
            ptr::null(),
            3,
            FH_C_FASTA,
            SEQ.as_ptr(),
            SEQ.len(),
            &mut w
        ),
        FH_E_NULL_ARG
    );
    assert_eq!(
        call(
            FH_C_FASTA,
            meta.as_ptr(),
            meta.len(),
            FH_C_FASTA,
            ptr::null(),
            1,
            &mut w
        ),
        FH_E_NULL_ARG
    );
    assert_eq!(
        call(
            FH_C_FASTA,
            meta.as_ptr(),
            meta.len(),
            FH_C_FASTA,
            SEQ.as_ptr(),
            SEQ.len(),
            ptr::null_mut()
        ),
        FH_E_NULL_ARG
    );
    for bad in [FH_C_AUTO, FH_C_METADATA_YAML, FH_C_METADATA_JSON, 99] {
        assert_eq!(
            call(
                FH_C_FASTA,
                meta.as_ptr(),
                meta.len(),
                bad,
                SEQ.as_ptr(),
                SEQ.len(),
                &mut w
            ),
            FH_E_INVALID_ARGUMENT
        );
        assert!(w.is_null());
    }
    assert_eq!(
        call(
            FH_C_AUTO,
            meta.as_ptr(),
            meta.len(),
            FH_C_FASTA,
            SEQ.as_ptr(),
            SEQ.len(),
            &mut w
        ),
        FH_E_INVALID_ARGUMENT
    );
    // Success: output, checksum, header type; restamp of the result is stable.
    assert_eq!(
        call(
            FH_C_FASTA,
            meta.as_ptr(),
            meta.len(),
            FH_C_FASTA,
            SEQ.as_ptr(),
            SEQ.len(),
            &mut w
        ),
        FH_OK
    );
    assert_eq!(unsafe { fh_written_status(w) }, FH_WRITTEN_OK);
    let (mut p, mut n) = (ptr::null(), 0usize);
    assert_eq!(unsafe { fh_written_output(w, &mut p, &mut n) }, FH_OK);
    let combined = bytes_of(p, n);
    assert!(combined.ends_with(SEQ));
    assert_eq!(
        unsafe { fh_written_text(w, FH_WRITTEN_HEADER_TYPE, &mut p, &mut n) },
        FH_OK
    );
    assert_eq!(bytes_of(p, n), b"FHR");
    assert_eq!(
        unsafe { fh_written_text(w, FH_WRITTEN_CHECKSUM, &mut p, &mut n) },
        FH_OK
    );
    assert_eq!(n, 44);
    assert_eq!(
        unsafe { fh_written_text(w, 2, &mut p, &mut n) },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { fh_written_text(w, -1, &mut p, &mut n) },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { fh_written_text(w, 0, ptr::null_mut(), &mut n) },
        FH_E_NULL_ARG
    );
    assert_eq!(
        unsafe { fh_written_output_bytes(w, ptr::null_mut()) },
        FH_E_NULL_ARG
    );
    let mut v = 0i64;
    assert_eq!(
        unsafe { fh_written_diag_int(w, 0, FH_DIAG_SEVERITY, &mut v) },
        FH_E_RANGE
    );
    unsafe { fh_written_free(w) };
    let mut again = ptr::null_mut();
    assert_eq!(
        call(
            FH_C_FASTA,
            combined.as_ptr(),
            combined.len(),
            FH_C_FASTA,
            combined.as_ptr(),
            combined.len(),
            &mut again
        ),
        FH_OK
    );
    assert_eq!(unsafe { fh_written_output(again, &mut p, &mut n) }, FH_OK);
    assert_eq!(
        bytes_of(p, n),
        combined,
        "restamping a stamped file is the identity"
    );
    // Wrong handle types are refused, not misread.
    let wrong = again as *const fh_stats;
    assert_eq!(unsafe { fh_stats_status(wrong) }, -1);
    unsafe { fh_stats_free(again as *mut fh_stats) };
    assert_eq!(unsafe { fh_written_status(again) }, FH_WRITTEN_OK);
    unsafe { fh_written_free(again) };
    assert_eq!(unsafe { fh_written_status(ptr::null()) }, -1);
    assert_eq!(unsafe { fh_written_diagnostic_count(ptr::null()) }, 0);
    // Convert: AUTO either side is an argument error; a rejection is a verdict.
    let mut c = ptr::null_mut();
    for (from, to) in [
        (FH_C_AUTO, FH_C_METADATA_JSON),
        (FH_C_FASTA, FH_C_AUTO),
        (FH_C_FASTA, 42),
    ] {
        assert_eq!(
            unsafe {
                fh_engine_convert_bytes(e, from, meta.as_ptr(), meta.len(), to, &mut c, &mut err)
            },
            FH_E_INVALID_ARGUMENT
        );
        error_text(err);
    }
    assert_eq!(
        unsafe {
            fh_engine_convert_bytes(
                e,
                FH_C_FASTA,
                meta.as_ptr(),
                meta.len(),
                FH_C_METADATA_JSON,
                &mut c,
                &mut err,
            )
        },
        FH_OK
    );
    assert_eq!(
        unsafe { fh_written_text(c, FH_WRITTEN_CHECKSUM, &mut p, &mut n) },
        FH_E_RANGE
    );
    unsafe { fh_written_free(c) };
    assert_eq!(
        unsafe {
            fh_engine_convert_bytes(
                e,
                FH_C_METADATA_YAML,
                b"a: [".as_ptr(),
                4,
                FH_C_FASTA,
                &mut c,
                &mut err,
            )
        },
        FH_OK
    );
    assert_eq!(unsafe { fh_written_status(c) }, FH_WRITTEN_REJECTED);
    assert_eq!(
        unsafe { fh_written_diag_text(c, 0, FH_DIAG_CODE, &mut p, &mut n) },
        FH_OK
    );
    assert_eq!(bytes_of(p, n), b"YAML.syntax");
    let mut bytes = 9u64;
    assert_eq!(unsafe { fh_written_output_bytes(c, &mut bytes) }, FH_OK);
    assert_eq!(bytes, 0);
    unsafe { fh_written_free(c) };
    unsafe { fh_written_free(ptr::null_mut()) };
    // vitalStats: no records is a data verdict; a late header a framing one.
    let mut s = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_vital_stats_bytes(e, ptr::null(), 0, &mut s, &mut err) },
        FH_OK
    );
    assert_eq!(unsafe { fh_stats_status(s) }, FH_STATS_NO_STATS);
    assert_eq!(unsafe { fh_stats_message(s, &mut p, &mut n) }, FH_OK);
    assert_eq!(bytes_of(p, n), b"the FASTA holds no '>' records");
    assert_eq!(
        unsafe { fh_stats_diag_text(s, FH_DIAG_CODE, &mut p, &mut n) },
        FH_E_RANGE
    );
    let mut u = 0u64;
    assert_eq!(
        unsafe { fh_stats_value(s, FH_STATS_TOTAL_BASE_PAIRS, &mut u) },
        FH_E_RANGE
    );
    assert_eq!(
        unsafe { fh_stats_value(s, -1, &mut u) },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { fh_stats_value(s, 0, ptr::null_mut()) },
        FH_E_NULL_ARG
    );
    unsafe { fh_stats_free(s) };
    let late = b">s\nAC\n;~a: 1\n";
    assert_eq!(
        unsafe { fh_engine_vital_stats_bytes(e, late.as_ptr(), late.len(), &mut s, &mut err) },
        FH_OK
    );
    assert_eq!(unsafe { fh_stats_status(s) }, FH_STATS_REJECTED);
    assert_eq!(
        unsafe { fh_stats_diag_text(s, FH_DIAG_CODE, &mut p, &mut n) },
        FH_OK
    );
    assert_eq!(bytes_of(p, n), b"R10.late-header");
    assert_eq!(unsafe { fh_stats_message(s, &mut p, &mut n) }, FH_E_RANGE);
    unsafe { fh_stats_free(s) };
    let allnn = b">a\nNNNN\n>b\n\n";
    assert_eq!(
        unsafe { fh_engine_vital_stats_bytes(e, allnn.as_ptr(), allnn.len(), &mut s, &mut err) },
        FH_OK
    );
    assert_eq!(unsafe { fh_stats_status(s) }, FH_STATS_COMPUTED);
    assert_eq!(
        unsafe { fh_stats_value(s, FH_STATS_N50, &mut u) },
        FH_E_RANGE
    );
    assert_eq!(
        unsafe { fh_stats_value(s, FH_STATS_GC_HUNDREDTHS, &mut u) },
        FH_E_RANGE
    );
    assert_eq!(
        unsafe { fh_stats_value(s, FH_STATS_SCAFFOLD_N50, &mut u) },
        FH_OK
    );
    assert_eq!(u, 4);
    assert_eq!(unsafe { fh_stats_warning_count(s) }, 1);
    assert_eq!(
        unsafe { fh_stats_warning_at(s, 1, &mut p, &mut n) },
        FH_E_RANGE
    );
    unsafe { fh_stats_free(s) };
    // A missing file is an I/O call failure.
    let missing = b"/nonexistent/fh-missing.fa";
    assert_eq!(
        unsafe { fh_engine_vital_stats_file(e, missing.as_ptr(), missing.len(), &mut s, &mut err) },
        FH_E_IO
    );
    assert!(s.is_null());
    error_text(err);
    assert_eq!(
        unsafe { fh_engine_vital_stats_file(e, ptr::null(), 0, &mut s, &mut err) },
        FH_E_INVALID_ARGUMENT
    );
    error_text(err);
    unsafe { fh_engine_free(e) };
}

/// Path-to-path combine: an output that is an input (by path, hard or
/// symbolic link, metadata or sequence) is refused before anything is
/// written; a symbolic-link output is followed and kept; a rejection leaves
/// an existing output untouched and no temporary file; a directory sequence
/// is refused; a non-regular output is written in place.
#[cfg(unix)]
#[test]
fn combine_file_safety() {
    let e = engine();
    let dir = std::env::temp_dir().join(format!("fh-w2abi-safety-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let meta = dir.join("meta.fhr.fasta");
    std::fs::copy(example("example.fhr.fasta"), &meta).unwrap();
    let seq = dir.join("seq.fa");
    std::fs::write(&seq, SEQ).unwrap();
    let expected = Engine::new()
        .unwrap()
        .combine_bytes(
            &std::fs::read(&meta).unwrap(),
            Container::Fasta,
            SEQ,
            Container::Fasta,
        )
        .unwrap()
        .output;
    let refused = |out: &Path| {
        let (rc, msg) = combine_file_c(e, FH_C_FASTA, &meta, FH_C_FASTA, &seq, out);
        assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{}: {msg}", out.display());
        assert!(msg.contains("Output must differ"), "{msg}");
    };
    refused(&seq);
    refused(&meta);
    std::fs::hard_link(&seq, dir.join("hard")).unwrap();
    refused(&dir.join("hard"));
    std::os::unix::fs::symlink(&meta, dir.join("sym")).unwrap();
    refused(&dir.join("sym"));
    assert_eq!(std::fs::read(&seq).unwrap(), SEQ);
    // A symbolic link to a new file: the target is written, the link kept.
    std::os::unix::fs::symlink(dir.join("target.fa"), dir.join("link")).unwrap();
    let (rc, _) = combine_file_c(e, FH_C_FASTA, &meta, FH_C_FASTA, &seq, &dir.join("link"));
    assert_eq!(rc, FH_OK);
    assert!(
        std::fs::symlink_metadata(dir.join("link"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(dir.join("target.fa")).unwrap(), expected);
    // A rejection (GFF3 needs FHGFF3 metadata) leaves the output untouched.
    let (rc, got) = combine_file_c(
        e,
        FH_C_FASTA,
        &meta,
        FH_C_GFF3,
        &seq,
        &dir.join("target.fa"),
    );
    assert_eq!(rc, FH_OK);
    assert!(got.starts_with("status=rejected"), "{got}");
    assert_eq!(std::fs::read(dir.join("target.fa")).unwrap(), expected);
    // A directory sequence is refused; a missing one is an I/O error.
    let (rc, _) = combine_file_c(e, FH_C_FASTA, &meta, FH_C_FASTA, &dir, &dir.join("x"));
    assert_eq!(rc, FH_E_INVALID_ARGUMENT);
    let (rc, _) = combine_file_c(
        e,
        FH_C_FASTA,
        &meta,
        FH_C_FASTA,
        &dir.join("none"),
        &dir.join("x"),
    );
    assert_eq!(rc, FH_E_IO);
    // A non-regular output is written in place.
    let (rc, _) = combine_file_c(
        e,
        FH_C_FASTA,
        &meta,
        FH_C_FASTA,
        &seq,
        Path::new("/dev/null"),
    );
    assert_eq!(rc, FH_OK);
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|d| d.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        [
            "hard",
            "link",
            "meta.fhr.fasta",
            "seq.fa",
            "sym",
            "target.fa"
        ]
    );
    std::fs::remove_dir_all(&dir).unwrap();
    unsafe { fh_engine_free(e) };
}

/// Every pair of the six engine forms, FHP-FASTA included (the manifests
/// name `fasta` only): C equals the Rust API.
#[test]
fn convert_every_pair() {
    let e = engine();
    let safe = Engine::new().unwrap();
    let forms = ["yaml", "json", "fasta", "fhp-fasta", "gfa", "gff3"];
    let inputs = [
        (
            "fasta",
            std::fs::read(example("example.fhr.fasta")).unwrap(),
        ),
        ("fhp-fasta", {
            let fhp = std::fs::read(repo().join("examples/r4-current/fhp/rich-predicted.fhp.yaml"))
                .unwrap();
            safe.convert_bytes(&fhp, Container::MetadataYaml, Container::FhpFasta)
                .unwrap()
                .output
        }),
    ];
    let mut pairs = 0;
    for (name, data) in &inputs {
        for from in forms {
            // Each input written in the `from` form first (when it can be).
            let (fc, frust) = format(from);
            let Ok(source) = safe.convert_bytes(data, format(name).1, frust) else {
                continue;
            };
            for to in forms {
                let (tc, trust) = format(to);
                let want = rust_converted(&safe.convert_bytes(&source.output, frust, trust));
                assert_eq!(
                    convert_c(e, fc, &source.output, tc),
                    want,
                    "{name}: {from} -> {to}"
                );
                pairs += 1;
            }
        }
    }
    assert!(pairs >= 50, "{pairs}");
    unsafe { fh_engine_free(e) };
}

// ------------------------------------------------------------ review of #253

fn is_root() -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        // A file we create is owned by our effective user.
        let probe = std::env::temp_dir().join(format!("fh-w2abi-uid-{}", std::process::id()));
        std::fs::write(&probe, b"").unwrap();
        let uid = std::fs::metadata(&probe).unwrap().uid();
        std::fs::remove_file(&probe).unwrap();
        uid == 0
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Refusals come before the sequence is read (an unreadable sequence would
/// otherwise be an I/O error), directory metadata and sequences are the
/// same argument error, a non-regular sequence is refused (it is read
/// twice), and an existing output in a read-only directory is written in
/// place, as strip does.
#[cfg(unix)]
#[test]
fn combine_file_review_rules() {
    use std::os::unix::fs::PermissionsExt;
    let e = engine();
    let dir = std::env::temp_dir().join(format!("fh-w2abi-review-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let meta = dir.join("meta.fhr.fasta");
    std::fs::copy(example("example.fhr.fasta"), &meta).unwrap();
    let seq = dir.join("seq.fa");
    std::fs::write(&seq, SEQ).unwrap();
    let expected = Engine::new()
        .unwrap()
        .combine_bytes(
            &std::fs::read(&meta).unwrap(),
            Container::Fasta,
            SEQ,
            Container::Fasta,
        )
        .unwrap()
        .output;
    if !is_root() {
        // Output == metadata with an unreadable sequence: refused first.
        std::fs::set_permissions(&seq, std::fs::Permissions::from_mode(0o000)).unwrap();
        let (rc, msg) = combine_file_c(e, FH_C_FASTA, &meta, FH_C_FASTA, &seq, &meta);
        assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{msg}");
        assert!(msg.contains("Output must differ"), "{msg}");
        std::fs::set_permissions(&seq, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    // Directory metadata and directory sequence: the same error kind.
    let (rc, msg) = combine_file_c(e, FH_C_FASTA, &dir, FH_C_FASTA, &seq, &dir.join("x"));
    assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{msg}");
    assert!(msg.contains("is a directory"), "{msg}");
    let (rc, msg) = combine_file_c(e, FH_C_FASTA, &meta, FH_C_FASTA, &dir, &dir.join("x"));
    assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{msg}");
    assert!(msg.contains("is a directory"), "{msg}");
    // A device sequence cannot be read twice.
    let (rc, msg) = combine_file_c(
        e,
        FH_C_FASTA,
        &meta,
        FH_C_FASTA,
        Path::new("/dev/null"),
        &dir.join("x"),
    );
    assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{msg}");
    assert!(msg.contains("cannot be read twice"), "{msg}");
    assert!(!dir.join("x").exists());
    // An existing output in a read-only directory: written in place.
    if !is_root() {
        let ro = dir.join("ro");
        std::fs::create_dir(&ro).unwrap();
        std::fs::write(ro.join("out.fa"), b"old\n").unwrap();
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (rc, msg) = combine_file_c(e, FH_C_FASTA, &meta, FH_C_FASTA, &seq, &ro.join("out.fa"));
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(rc, FH_OK, "{msg}");
        assert_eq!(std::fs::read(ro.join("out.fa")).unwrap(), expected);
        // A missing output there still fails (nothing to write in place).
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap();
        let (rc, msg) = combine_file_c(e, FH_C_FASTA, &meta, FH_C_FASTA, &seq, &ro.join("new.fa"));
        std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(rc, FH_E_IO);
        // The error names the output, not the temporary file.
        assert!(
            msg.contains("new.fa") && !msg.contains("fhstrip.tmp"),
            "{msg}"
        );
    }
    std::fs::remove_dir_all(&dir).unwrap();
    unsafe { fh_engine_free(e) };
}

/// A descriptor path for a number other than standard output or error
/// (`/dev/fd/N`) is refused by path, before anything is read or written:
/// reopening it would give a new file position the caller's descriptor does
/// not see, so its next write would overwrite the output (review of #257).
/// Standard output itself is duplicated; the PyO3 tests run that through
/// real `>` and `>>` redirects, and the Python binding writes other
/// descriptors through its own duplicate.
#[cfg(unix)]
#[test]
fn other_descriptor_paths_are_refused() {
    use std::io::Write;
    use std::os::fd::AsRawFd;
    let e = engine();
    let dir = std::env::temp_dir().join(format!("fh-w2abi-fd-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let meta = dir.join("meta.fhr.fasta");
    std::fs::copy(example("example.fhr.fasta"), &meta).unwrap();
    let seq = dir.join("seq.fa");
    std::fs::write(&seq, std::fs::read(&meta).unwrap()).unwrap();
    let target = dir.join("redirected");
    let mut file = std::fs::File::create(&target).unwrap();
    file.write_all(b"pre\n").unwrap();
    let fd = Path::new("/dev/fd").join(file.as_raw_fd().to_string());
    let (rc, msg) = combine_file_c(e, FH_C_FASTA, &meta, FH_C_FASTA, &seq, &fd);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{msg}");
    assert!(
        msg.contains("descriptor other than standard output"),
        "{msg}"
    );
    let (src, dst) = (path_bytes(&seq), path_bytes(&fd));
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_engine_strip_file(
            e,
            FH_C_FASTA,
            src.as_ptr(),
            src.len(),
            dst.as_ptr(),
            dst.len(),
            &mut r,
            &mut err,
        )
    };
    assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{}", error_text(err));
    assert!(r.is_null());
    file.write_all(b"post\n").unwrap();
    drop(file);
    assert_eq!(std::fs::read(&target).unwrap(), b"pre\npost\n");
    std::fs::remove_dir_all(&dir).unwrap();
    unsafe { fh_engine_free(e) };
}

/// specs/020 P2: under the default `family-1` a raw-main record that states
/// FHR "2.0" is combined and converted by rule V8 (read as v0.8.0) with one
/// `V8.earlier-major` warning, identically through the C ABI and the Rust
/// API; under `python` (the golden engine) it carries no warning.
#[test]
fn family_1_v8_projection() {
    const META: &[u8] = b"schema: https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json\nschemaVersion: '2.0'\ngenome: G\ntaxon:\n  name: Homo sapiens\n  uri: https://identifiers.org/taxonomy:9606\nversion: '1'\nmetadataAuthor:\n- name: A\nassemblyAuthor:\n- name: B\ndateCreated: '2022-03-21'\nmasking: soft-masked\n";
    // Convert reads a complete record, so its input carries a checksum.
    let stamped = [
        META,
        b"checksum: 'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA='\n",
    ]
    .concat();
    const V8: &str = "diag=warning|V8.earlier-major|V8|selection|-|-|-|/schema|schemaVersion \"2.0\" via the raw-main schema URL is read as FHR 2.0 (v0.8.0); cite https://w3id.org/fair-bioheaders/fhr/v0.8.0 or move to schemaVersion \"3.0\"\n";
    let e = engine();
    let safe = Engine::new().unwrap();
    let combined = combine_c(e, FH_C_METADATA_YAML, META, FH_C_FASTA, SEQ);
    assert_eq!(
        combined,
        rust_combined(&safe.combine_bytes(META, Container::MetadataYaml, SEQ, Container::Fasta))
    );
    assert!(combined.starts_with("status=written\n"), "{combined}");
    assert_eq!(
        combined.matches("V8.earlier-major").count(),
        1,
        "{combined}"
    );
    assert!(combined.contains(V8), "{combined}");
    let converted = convert_c(e, FH_C_METADATA_YAML, &stamped, FH_C_METADATA_JSON);
    assert_eq!(
        converted,
        rust_converted(&safe.convert_bytes(
            &stamped,
            Container::MetadataYaml,
            Container::MetadataJson
        ))
    );
    assert!(converted.starts_with("status=written\n"), "{converted}");
    assert!(converted.contains(V8), "{converted}");
    unsafe { fh_engine_free(e) };
    let g = golden_engine();
    for out in [
        combine_c(g, FH_C_METADATA_YAML, META, FH_C_FASTA, SEQ),
        convert_c(g, FH_C_METADATA_YAML, &stamped, FH_C_METADATA_JSON),
    ] {
        assert!(out.starts_with("status=written\n"), "{out}");
        assert!(!out.contains("V8"), "{out}");
    }
    unsafe { fh_engine_free(g) };
}
