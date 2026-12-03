// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The GFF3 header report export (ABI 0.4).
//!
//! Every entry of `fair-bioheaders-tools/tests/corpus/
//! gff3-header-report-parity.json` runs through `Engine::gff3_header_report`
//! and `fh_engine_gff3_header_report`. Each result is projected field by
//! field (status, every check's ok, message and inexact flag, header type,
//! present, genome match and detail, warnings, the raised type, text and
//! exactness, the limit diagnostic) into one canonical text, and the C
//! projection must equal the Rust API's. The Rust API's agreement with the
//! reference is `tests/header_report_parity.rs`'s. Arguments, handles and
//! `fh_container_for_name` are checked too.

use data_encoding::BASE64;
use fair_bioheaders_tools::header_report::container_for_name;
use fair_bioheaders_tools::{Container, Engine, GenomeInput, HeaderReport, HeaderReportError};
use fhcore::*;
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

fn engine() -> *mut fh_engine {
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

fn manifest() -> serde_json::Value {
    serde_json::from_str(
        &std::fs::read_to_string(
            repo().join("crates/fair-bioheaders-tools/tests/corpus/gff3-header-report-parity.json"),
        )
        .unwrap(),
    )
    .unwrap()
}

/// The target bytes, or None when its corpus is absent (allowed only
/// outside CI with FH_ALLOW_MISSING_CORPUS=1).
fn target(m: &serde_json::Value, entry: &serde_json::Value) -> Option<Vec<u8>> {
    if entry["embedded"].as_bool() == Some(true) {
        let digest = entry["target_sha256"].as_str().unwrap();
        return Some(
            BASE64
                .decode(m["files"][digest].as_str().unwrap().as_bytes())
                .unwrap(),
        );
    }
    let rel = entry["target"].as_str().unwrap();
    match resolve(rel) {
        Some(path) => Some(std::fs::read(path).unwrap()),
        None if std::env::var("CI").is_err()
            && std::env::var("FH_ALLOW_MISSING_CORPUS").as_deref() == Ok("1") =>
        {
            None
        }
        None => panic!("unresolvable {rel}: set FH_SPEC_34BBE21A/FH_SPEC_V060"),
    }
}

const CHECKS: [&str; 5] = ["placement", "yaml", "checksum", "schema", "genome_link"];

fn rust_projection(result: &Result<HeaderReport, HeaderReportError>) -> String {
    let mut out = String::new();
    match result {
        Ok(r) => {
            out.push_str("status=0\n");
            writeln!(out, "present={}", i32::from(r.present)).unwrap();
            writeln!(
                out,
                "header_type={}",
                r.header_type.as_deref().unwrap_or("-")
            )
            .unwrap();
            let checks = [
                &r.placement,
                &r.yaml,
                &r.checksum,
                &r.schema,
                &r.genome_link,
            ];
            for (i, c) in checks.iter().enumerate() {
                let ok = match c.ok {
                    Some(true) => 1,
                    Some(false) => 0,
                    None => -1,
                };
                let inexact = i32::from(r.inexact.contains(&CHECKS[i]));
                writeln!(out, "check{i}={ok}|{inexact}|{}", c.message).unwrap();
            }
            let m = match r.genome_match.map(|g| g.as_str()) {
                None => -1,
                Some("matched") => 0,
                Some("not matched") => 1,
                Some(_) => 2,
            };
            writeln!(out, "genome={m}|{}", r.genome_detail).unwrap();
            for w in &r.warnings {
                writeln!(out, "warning={w}").unwrap();
            }
            if let Some((kind, message)) = &r.reference_raises {
                writeln!(out, "reference_raises={kind}|{message}").unwrap();
            }
        }
        Err(HeaderReportError::Raised {
            python_type,
            message,
            message_exact,
        }) => {
            writeln!(
                out,
                "status=1\nraised={python_type}|{}|{message}",
                i32::from(*message_exact)
            )
            .unwrap();
        }
        Err(HeaderReportError::Limit(d)) => {
            let opt = |v: Option<u64>| v.map_or(-1, |x| x as i64);
            writeln!(
                out,
                "status=2\ndiag={}|{}|{}|{}|{}|{}|{}|{}|{}",
                d.code,
                d.rule.unwrap_or("-"),
                d.message,
                d.location.json_pointer.as_deref().unwrap_or("-"),
                if d.severity == fair_bioheaders_tools::Severity::Error {
                    0
                } else {
                    1
                },
                d.layer.index(),
                opt(d.location.header_line),
                opt(d.location.byte_offset),
                opt(d.location.byte_len)
            )
            .unwrap();
        }
        Err(HeaderReportError::Engine(e)) => writeln!(out, "engine-error={e:?}").unwrap(),
    }
    out
}

unsafe fn c_projection(r: *const fh_header_report) -> String {
    let mut out = String::new();
    let (mut p, mut n) = (ptr::null(), 0usize);
    let status = unsafe { fh_header_report_status(r) };
    writeln!(out, "status={status}").unwrap();
    unsafe {
        match status {
            FH_HEADER_REPORT_OK => {
                let mut present = -1;
                assert_eq!(fh_header_report_present(r, &mut present), FH_OK);
                writeln!(out, "present={present}").unwrap();
                let ht = match fh_header_report_header_type(r, &mut p, &mut n) {
                    FH_OK => text_of(p, n),
                    FH_E_RANGE => "-".into(),
                    rc => panic!("header_type rc {rc}"),
                };
                writeln!(out, "header_type={ht}").unwrap();
                for i in 0..5 {
                    let (mut ok, mut inexact) = (9, 9);
                    assert_eq!(
                        fh_header_report_check(r, i, &mut ok, &mut p, &mut n, &mut inexact),
                        FH_OK
                    );
                    writeln!(out, "check{i}={ok}|{inexact}|{}", text_of(p, n)).unwrap();
                }
                let mut m = 9;
                assert_eq!(fh_header_report_genome(r, &mut m, &mut p, &mut n), FH_OK);
                writeln!(out, "genome={m}|{}", text_of(p, n)).unwrap();
                for i in 0..fh_header_report_warning_count(r) {
                    assert_eq!(fh_header_report_warning_at(r, i, &mut p, &mut n), FH_OK);
                    writeln!(out, "warning={}", text_of(p, n)).unwrap();
                }
                assert_eq!(
                    fh_header_report_warning_at(
                        r,
                        fh_header_report_warning_count(r),
                        &mut p,
                        &mut n
                    ),
                    FH_E_RANGE
                );
                match fh_header_report_reference_raises(r, FH_HR_RAISED_TYPE, &mut p, &mut n) {
                    FH_OK => {
                        let kind = text_of(p, n);
                        assert_eq!(
                            fh_header_report_reference_raises(
                                r,
                                FH_HR_RAISED_MESSAGE,
                                &mut p,
                                &mut n
                            ),
                            FH_OK
                        );
                        writeln!(out, "reference_raises={kind}|{}", text_of(p, n)).unwrap();
                    }
                    FH_E_RANGE => {}
                    rc => panic!("reference_raises rc {rc}"),
                }
                assert_eq!(
                    fh_header_report_raised(r, 0, &mut p, &mut n, ptr::null_mut()),
                    FH_E_RANGE
                );
                assert_eq!(fh_header_report_diag_text(r, 0, &mut p, &mut n), FH_E_RANGE);
            }
            FH_HEADER_REPORT_RAISED => {
                let mut exact = 9;
                assert_eq!(
                    fh_header_report_raised(r, FH_HR_RAISED_TYPE, &mut p, &mut n, &mut exact),
                    FH_OK
                );
                let kind = text_of(p, n);
                assert_eq!(
                    fh_header_report_raised(
                        r,
                        FH_HR_RAISED_MESSAGE,
                        &mut p,
                        &mut n,
                        ptr::null_mut()
                    ),
                    FH_OK
                );
                writeln!(out, "raised={kind}|{exact}|{}", text_of(p, n)).unwrap();
                let mut v = 0;
                assert_eq!(fh_header_report_present(r, &mut v), FH_E_RANGE);
            }
            FH_HEADER_REPORT_LIMIT => {
                let mut texts = Vec::new();
                for field in [
                    FH_DIAG_CODE,
                    FH_DIAG_RULE,
                    FH_DIAG_MESSAGE,
                    FH_DIAG_JSON_POINTER,
                ] {
                    texts.push(match fh_header_report_diag_text(r, field, &mut p, &mut n) {
                        FH_OK if !p.is_null() => text_of(p, n),
                        FH_OK | FH_E_RANGE => "-".to_owned(),
                        rc => panic!("diag_text rc {rc}"),
                    });
                }
                let mut ints = Vec::new();
                for field in [
                    FH_DIAG_SEVERITY,
                    FH_DIAG_LAYER,
                    FH_DIAG_LINE,
                    FH_DIAG_BYTE_OFFSET,
                    FH_DIAG_BYTE_LEN,
                ] {
                    let mut v = 0i64;
                    assert_eq!(fh_header_report_diag_int(r, field, &mut v), FH_OK);
                    ints.push(v.to_string());
                }
                writeln!(out, "diag={}|{}", texts.join("|"), ints.join("|")).unwrap();
            }
            other => panic!("status {other}"),
        }
    }
    out
}

fn c_container(c: Option<Container>) -> i32 {
    match c {
        None => FH_C_UNSUPPORTED,
        Some(Container::Fasta) => FH_C_FASTA,
        Some(Container::Gfa) => FH_C_GFA,
        Some(Container::Gff3) => FH_C_GFF3,
        Some(other) => panic!("{other:?}"),
    }
}

#[test]
fn every_manifest_entry_agrees_through_c() {
    let m = manifest();
    let label = m["reference"]["target_label"].as_str().unwrap();
    let rust = Engine::new().unwrap();
    let e = engine();
    let mut compared = 0;
    for entry in m["entries"].as_array().unwrap() {
        let Some(data) = target(&m, entry) else {
            continue;
        };
        let genome_name = entry["genome"].as_str();
        let genome_bytes = genome_name.map(|g| {
            BASE64
                .decode(m["genomes"][g].as_str().unwrap().as_bytes())
                .unwrap()
        });
        let genome = genome_name.map(|g| GenomeInput {
            label: g,
            container: container_for_name(g),
            bytes: genome_bytes.as_deref().unwrap(),
        });
        let expected = rust_projection(&rust.gff3_header_report(label, &data, genome));
        let mut r = ptr::null_mut();
        let mut err = ptr::null_mut();
        let (gl, gn, gc, gp, gpn) = match (genome_name, &genome_bytes) {
            (Some(g), Some(b)) => (
                g.as_ptr(),
                g.len(),
                c_container(container_for_name(g)),
                b.as_ptr(),
                b.len(),
            ),
            _ => (ptr::null(), 0, 0, ptr::null(), 0),
        };
        let rc = unsafe {
            fh_engine_gff3_header_report(
                e,
                label.as_ptr(),
                label.len(),
                data.as_ptr(),
                data.len(),
                gl,
                gn,
                gc,
                gp,
                gpn,
                &mut r,
                &mut err,
            )
        };
        assert_eq!(rc, FH_OK, "{}", entry["target"]);
        let got = unsafe { c_projection(r) };
        unsafe { fh_header_report_free(r) };
        assert_eq!(got, expected, "{} + {:?}", entry["target"], genome_name);
        compared += 1;
    }
    unsafe { fh_engine_free(e) };
    if std::env::var("CI").is_ok() {
        assert_eq!(compared, m["entries"].as_array().unwrap().len());
    }
    assert!(compared >= 300, "too few entries compared: {compared}");
}

#[test]
fn arguments_handles_and_names() {
    let e = engine();
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let label = "a.gff3";
    unsafe {
        // NULL out, NULL label, bad UTF-8 label, a non-sequence genome container.
        assert_eq!(
            fh_engine_gff3_header_report(
                e,
                label.as_ptr(),
                6,
                ptr::null(),
                0,
                ptr::null(),
                0,
                0,
                ptr::null(),
                0,
                ptr::null_mut(),
                ptr::null_mut()
            ),
            FH_E_NULL_ARG
        );
        assert_eq!(
            fh_engine_gff3_header_report(
                e,
                ptr::null(),
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                0,
                ptr::null(),
                0,
                &mut r,
                &mut err
            ),
            FH_E_NULL_ARG
        );
        fh_error_free(err);
        err = ptr::null_mut();
        let bad = [0xffu8];
        assert_eq!(
            fh_engine_gff3_header_report(
                e,
                bad.as_ptr(),
                1,
                ptr::null(),
                0,
                ptr::null(),
                0,
                0,
                ptr::null(),
                0,
                &mut r,
                &mut err
            ),
            FH_E_INVALID_ARGUMENT
        );
        fh_error_free(err);
        err = ptr::null_mut();
        assert_eq!(
            fh_engine_gff3_header_report(
                e,
                label.as_ptr(),
                6,
                ptr::null(),
                0,
                b"g.fa".as_ptr(),
                4,
                FH_C_METADATA_YAML,
                ptr::null(),
                0,
                &mut r,
                &mut err
            ),
            FH_E_INVALID_ARGUMENT
        );
        fh_error_free(err);
        err = ptr::null_mut();
        // An empty target: a report without a header.
        assert_eq!(
            fh_engine_gff3_header_report(
                e,
                label.as_ptr(),
                6,
                ptr::null(),
                0,
                ptr::null(),
                0,
                0,
                ptr::null(),
                0,
                &mut r,
                &mut err
            ),
            FH_OK
        );
        let mut present = 9;
        assert_eq!(fh_header_report_present(r, &mut present), FH_OK);
        assert_eq!(present, 0);
        let (mut p, mut n) = (ptr::null(), 0usize);
        assert_eq!(fh_header_report_header_type(r, &mut p, &mut n), FH_E_RANGE);
        let (mut ok, mut inexact) = (9, 9);
        assert_eq!(
            fh_header_report_check(r, 5, &mut ok, &mut p, &mut n, &mut inexact),
            FH_E_INVALID_ARGUMENT
        );
        assert_eq!(
            fh_header_report_check(r, -1, &mut ok, &mut p, &mut n, &mut inexact),
            FH_E_INVALID_ARGUMENT
        );
        assert_eq!(
            fh_header_report_check(r, 0, ptr::null_mut(), &mut p, &mut n, &mut inexact),
            FH_E_NULL_ARG
        );
        fh_header_report_free(r);
        // Released and foreign handles.
        assert_eq!(fh_header_report_status(ptr::null()), -1);
        assert_eq!(fh_header_report_warning_count(ptr::null()), 0);
        fh_header_report_free(ptr::null_mut());
        // Names.
        let mut c = 99;
        for (name, expected) in [
            ("genome.fa", FH_C_FASTA),
            ("g/genome.FASTA.gz", FH_C_FASTA),
            ("x.gff", FH_C_GFF3),
            ("x.gfa.bgz", FH_C_GFA),
            ("genome.txt", FH_C_UNSUPPORTED),
            (".fa", FH_C_UNSUPPORTED),
        ] {
            assert_eq!(
                fh_container_for_name(name.as_ptr(), name.len(), &mut c),
                FH_OK
            );
            assert_eq!(c, expected, "{name}");
        }
        assert_eq!(
            fh_container_for_name(bad.as_ptr(), 1, &mut c),
            FH_E_INVALID_ARGUMENT
        );
        assert_eq!(fh_container_for_name(ptr::null(), 0, &mut c), FH_E_NULL_ARG);
        fh_engine_free(e);
    }
}
