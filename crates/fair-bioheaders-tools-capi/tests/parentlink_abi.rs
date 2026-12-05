// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The parent-link export (ABI 0.2; ratification on Tools#214, comment
//! 7263775462): builder arguments, invalid UTF-8, limits, gzip parents,
//! lifetimes after the builder and inputs are released, and field-for-field
//! parity with the Rust API on the C-FHT C3 vectors.

use fair_bioheaders_tools::{
    ClaimVerdict, Container, Engine, Layer, NotCheckedReason, ParentDisposition, ParentInput,
    ParentLinkOptions, ParentLinkReport, ReferenceParent, Report,
};
use fhcore::*;
use serde_json::{Value as Json, json};
use std::io::Write;
use std::path::PathBuf;
use std::ptr;

fn bytes_of(p: *const u8, n: usize) -> Vec<u8> {
    if n == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(p, n) }.to_vec()
    }
}

fn engine_with(options: *const fh_options) -> *mut fh_engine {
    let mut e = ptr::null_mut();
    let mut err = ptr::null_mut();
    assert_eq!(unsafe { fh_engine_new(options, &mut e, &mut err) }, FH_OK);
    e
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

fn new_set() -> *mut fh_parent_set {
    let mut s = ptr::null_mut();
    assert_eq!(unsafe { fh_parent_set_new(&mut s) }, FH_OK);
    s
}

fn add(s: *mut fh_parent_set, label: &[u8], c: i32, data: &[u8]) -> (fh_rc, usize) {
    let mut index = usize::MAX;
    let rc = unsafe {
        fh_parent_set_add(
            s,
            label.as_ptr(),
            label.len(),
            c,
            data.as_ptr(),
            data.len(),
            &mut index,
        )
    };
    (rc, index)
}

fn verify(
    e: *const fh_engine,
    target: &[u8],
    s: *const fh_parent_set,
    flags: u32,
) -> (fh_rc, *mut fh_parentlinks, String) {
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_engine_verify_parent_links(
            e,
            FH_C_AUTO,
            target.as_ptr(),
            target.len(),
            s,
            flags,
            &mut r,
            &mut err,
        )
    };
    (rc, r, error_text(err))
}

fn spec() -> Option<PathBuf> {
    match std::env::var_os("FH_SPEC_34BBE21A") {
        Some(p) => Some(PathBuf::from(p)),
        None if std::env::var("CI").is_err()
            && std::env::var("FH_ALLOW_MISSING_CORPUS").as_deref() == Ok("1") =>
        {
            None
        }
        None => panic!("set FH_SPEC_34BBE21A (a missing corpus is a failure)"),
    }
}

struct Fixture {
    mismatched: Vec<u8>,
    mixed: Vec<u8>,
    genome: Vec<u8>,
    bgzf: Vec<u8>,
}

fn fixture() -> Option<Fixture> {
    let root = spec()?;
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    Some(Fixture {
        mismatched: std::fs::read(base.join("invalid/fht-v070-fasta-parent-mismatched.fht.fasta"))
            .unwrap(),
        mixed: std::fs::read(base.join("invalid/fht-v070-fasta-parent-mixed-verdicts.fht.fasta"))
            .unwrap(),
        genome: std::fs::read(dev.join("parents/parent-genome.fhr.fasta")).unwrap(),
        bgzf: std::fs::read(base.join("valid/fht-v070-fasta-bgzf.fht.fasta.gz")).unwrap(),
    })
}

#[test]
fn builder_arguments() {
    let s = new_set();
    let data = b">x\nA\n";
    // Indices are call order.
    assert_eq!(add(s, b"a", FH_C_AUTO, data), (FH_OK, 0));
    assert_eq!(add(s, b"a", FH_C_FASTA, data), (FH_OK, 1));
    // Empty label and zero-length data (NULL pointers allowed at length 0).
    assert_eq!(
        unsafe {
            fh_parent_set_add(
                s,
                ptr::null(),
                0,
                FH_C_AUTO,
                ptr::null(),
                0,
                ptr::null_mut(),
            )
        },
        FH_OK
    );
    // Invalid UTF-8 label, unknown container, NULL with nonzero length.
    assert_eq!(add(s, b"bad\xff", FH_C_AUTO, data).0, FH_E_INVALID_ARGUMENT);
    assert_eq!(add(s, b"a", 99, data).0, FH_E_INVALID_ARGUMENT);
    assert_eq!(
        unsafe {
            fh_parent_set_add(
                s,
                ptr::null(),
                2,
                FH_C_AUTO,
                data.as_ptr(),
                data.len(),
                ptr::null_mut(),
            )
        },
        FH_E_NULL_ARG
    );
    assert_eq!(
        unsafe {
            fh_parent_set_add(
                s,
                b"a".as_ptr(),
                1,
                FH_C_AUTO,
                ptr::null(),
                4,
                ptr::null_mut(),
            )
        },
        FH_E_NULL_ARG
    );
    // Failed adds did not consume an index.
    assert_eq!(add(s, b"c", FH_C_AUTO, data), (FH_OK, 3));
    assert_eq!(unsafe { fh_parent_set_new(ptr::null_mut()) }, FH_E_NULL_ARG);
    assert_eq!(
        unsafe {
            fh_parent_set_add(
                ptr::null_mut(),
                b"a".as_ptr(),
                1,
                0,
                ptr::null(),
                0,
                ptr::null_mut(),
            )
        },
        FH_E_NULL_ARG
    );
    let e = engine_with(ptr::null());
    // A wrong handle type is refused, never dereferenced as a set.
    assert_eq!(
        unsafe {
            fh_parent_set_add(
                e as *mut fh_parent_set,
                b"a".as_ptr(),
                1,
                0,
                ptr::null(),
                0,
                ptr::null_mut(),
            )
        },
        FH_E_INVALID_HANDLE
    );
    unsafe { fh_parent_set_free(s) };
    unsafe { fh_parent_set_free(ptr::null_mut()) };
    unsafe { fh_engine_free(e) };
}

#[test]
fn call_arguments_and_flags() {
    let e = engine_with(ptr::null());
    let target = b">x\nA\n";
    let mut r = ptr::null_mut();
    // NULL parents = no parents; a header-less target has no claims.
    let (rc, links, msg) = verify(e, target, ptr::null(), 0);
    assert_eq!(rc, FH_OK, "{msg}");
    assert_eq!(unsafe { fh_parentlinks_status(links) }, FH_PL_NOT_RUN);
    assert_eq!(unsafe { fh_parentlinks_claim_count(links) }, 0);
    assert_eq!(unsafe { fh_parentlinks_parent_count(links) }, 0);
    assert_eq!(unsafe { fh_parentlinks_notice_count(links) }, 1);
    unsafe { fh_parentlinks_free(links) };
    // Unknown flags, unknown container, NULL out, NULL target with length.
    assert_eq!(verify(e, target, ptr::null(), 2).0, FH_E_INVALID_ARGUMENT);
    assert_eq!(
        unsafe {
            fh_engine_verify_parent_links(
                e,
                77,
                target.as_ptr(),
                target.len(),
                ptr::null(),
                0,
                &mut r,
                ptr::null_mut(),
            )
        },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe {
            fh_engine_verify_parent_links(
                e,
                0,
                target.as_ptr(),
                target.len(),
                ptr::null(),
                0,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        },
        FH_E_NULL_ARG
    );
    assert_eq!(
        unsafe {
            fh_engine_verify_parent_links(
                e,
                0,
                ptr::null(),
                5,
                ptr::null(),
                0,
                &mut r,
                ptr::null_mut(),
            )
        },
        FH_E_NULL_ARG
    );
    assert_eq!(
        unsafe {
            fh_engine_verify_parent_links(
                e,
                0,
                ptr::null(),
                0,
                ptr::null(),
                0,
                &mut r,
                ptr::null_mut(),
            )
        },
        FH_OK
    );
    unsafe { fh_parentlinks_free(r) };
    // A wrong handle passed as the parent set.
    let opts = {
        let mut o = ptr::null_mut();
        unsafe { fh_options_new(&mut o) };
        o
    };
    assert_eq!(
        unsafe {
            fh_engine_verify_parent_links(
                e,
                0,
                target.as_ptr(),
                target.len(),
                opts as *const fh_parent_set,
                0,
                &mut r,
                ptr::null_mut(),
            )
        },
        FH_E_INVALID_HANDLE
    );
    unsafe { fh_options_free(opts) };
    // Accessors on bad handles.
    assert_eq!(unsafe { fh_parentlinks_status(ptr::null()) }, -1);
    assert_eq!(
        unsafe { fh_parentlinks_claim_count(e as *const fh_parentlinks) },
        0
    );
    let mut v = 0i32;
    assert_eq!(
        unsafe { fh_parentlinks_parent(ptr::null(), 0, &mut v) },
        FH_E_NULL_ARG
    );
    unsafe { fh_parentlinks_free(ptr::null_mut()) };
    unsafe { fh_engine_free(e) };
}

#[test]
fn limits_are_call_errors_and_raisable() {
    let Some(fx) = fixture() else { return };
    let e = engine_with(ptr::null());
    // Label limit: 4096 accepted, 4097 refused with no result.
    let s = new_set();
    add(s, &[b'a'; 4096], FH_C_AUTO, &fx.genome);
    let (rc, r, _) = verify(e, &fx.mismatched, s, 0);
    assert_eq!(rc, FH_OK);
    unsafe { fh_parentlinks_free(r) };
    add(s, &[b'a'; 4097], FH_C_AUTO, &fx.genome);
    let (rc, r, msg) = verify(e, &fx.mismatched, s, 0);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{msg}");
    assert!(r.is_null());
    assert!(msg.contains("parent_link_label_bytes"), "{msg}");
    // Raised through options: the same set now verifies.
    let mut o = ptr::null_mut();
    unsafe { fh_options_new(&mut o) };
    assert_eq!(
        unsafe { fh_options_set_limit(o, FH_LIMIT_PARENT_LINK_LABEL_BYTES, 8192) },
        FH_OK
    );
    let mut bad = ptr::null_mut();
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(o, &mut bad, &mut err) },
        FH_E_INVALID_ARGUMENT,
        "raising needs fh_options_raise_limit"
    );
    error_text(err);
    unsafe { fh_options_free(o) };
    unsafe { fh_options_new(&mut o) };
    assert_eq!(
        unsafe { fh_options_raise_limit(o, FH_LIMIT_PARENT_LINK_LABEL_BYTES, 8192) },
        FH_OK
    );
    let raised = engine_with(o);
    unsafe { fh_options_free(o) };
    let (rc, r, msg) = verify(raised, &fx.mismatched, s, 0);
    assert_eq!(rc, FH_OK, "{msg}");
    unsafe { fh_parentlinks_free(r) };
    unsafe { fh_parent_set_free(s) };
    unsafe { fh_engine_free(raised) };

    // Parent-count limit, lowered to 2.
    let mut o = ptr::null_mut();
    unsafe { fh_options_new(&mut o) };
    unsafe { fh_options_set_limit(o, FH_LIMIT_PARENT_LINK_PARENTS, 2) };
    let two = engine_with(o);
    unsafe { fh_options_free(o) };
    let s = new_set();
    for _ in 0..3 {
        add(s, b"p", FH_C_AUTO, b"");
    }
    let (rc, r, msg) = verify(two, &fx.mismatched, s, 0);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{msg}");
    assert!(r.is_null());
    unsafe { fh_parent_set_free(s) };
    unsafe { fh_engine_free(two) };
    unsafe { fh_engine_free(e) };
}

#[test]
fn results_outlive_the_builder_and_the_inputs() {
    let Some(fx) = fixture() else { return };
    let e = engine_with(ptr::null());
    let s = new_set();
    let hostile = "evil\n\u{1b}[2J\u{202e}.fa";
    // Copies the caller frees right after the call.
    let genome = fx.genome.clone();
    let garbage = b"no header here\n".to_vec();
    let target = fx.mismatched.clone();
    add(s, hostile.as_bytes(), FH_C_AUTO, &genome);
    add(s, b"garbage.fasta", FH_C_FASTA, &garbage);
    let (rc, r, msg) = verify(e, &target, s, FH_PL_REQUIRE_ALL);
    assert_eq!(rc, FH_OK, "{msg}");
    unsafe { fh_parent_set_free(s) };
    drop(genome);
    drop(garbage);
    drop(target);

    assert_eq!(unsafe { fh_parentlinks_status(r) }, FH_PL_FAIL);
    let (mut verdict, mut reason, mut index) = (0i32, 0i32, 0usize);
    assert_eq!(
        unsafe { fh_parentlinks_claim(r, 0, &mut verdict, &mut reason, &mut index) },
        FH_OK
    );
    assert_eq!((verdict, reason, index), (FH_CLAIM_CHECKED_FAIL, -1, 0));
    let mut n = 0usize;
    assert_eq!(
        unsafe { fh_parentlinks_claim_parent_count(r, 0, &mut n) },
        FH_OK
    );
    assert_eq!(n, 1);
    let mut j = 9usize;
    assert_eq!(
        unsafe { fh_parentlinks_claim_parent_at(r, 0, 0, &mut j) },
        FH_OK
    );
    assert_eq!(j, 0);
    assert_eq!(
        unsafe { fh_parentlinks_claim_parent_at(r, 0, 1, &mut j) },
        FH_E_RANGE
    );
    let (mut p, mut len) = (ptr::null(), 0usize);
    assert_eq!(
        unsafe { fh_parentlinks_claim_text(r, 0, FH_CLAIM_HEADER_TYPE, &mut p, &mut len) },
        FH_OK
    );
    assert_eq!(bytes_of(p, len), b"FHR");
    assert_eq!(
        unsafe { fh_parentlinks_claim_text(r, 0, FH_CLAIM_RELATIONSHIP, &mut p, &mut len) },
        FH_OK
    );
    assert_eq!(bytes_of(p, len), b"transcribedFrom");
    assert_eq!(
        unsafe { fh_parentlinks_claim_text(r, 0, 3, &mut p, &mut len) },
        FH_E_INVALID_ARGUMENT
    );
    // Parent rows: label verbatim, dispositions, unchecked reason.
    let mut d = 0i32;
    unsafe { fh_parentlinks_parent(r, 0, &mut d) };
    assert_eq!(d, FH_PARENT_COMPARED_NO_MATCH);
    unsafe { fh_parentlinks_parent_label(r, 0, &mut p, &mut len) };
    assert_eq!(bytes_of(p, len), hostile.as_bytes());
    assert_eq!(
        unsafe { fh_parentlinks_parent_unchecked(r, 0, FH_PARENT_CODE, &mut p, &mut len) },
        FH_E_RANGE
    );
    unsafe { fh_parentlinks_parent(r, 1, &mut d) };
    assert_eq!(d, FH_PARENT_UNCHECKED);
    assert_eq!(
        unsafe { fh_parentlinks_parent_unchecked(r, 1, FH_PARENT_CODE, &mut p, &mut len) },
        FH_OK
    );
    assert!(len > 0);
    assert_eq!(
        unsafe { fh_parentlinks_parent_unchecked(r, 1, 2, &mut p, &mut len) },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(unsafe { fh_parentlinks_parent(r, 2, &mut d) }, FH_E_RANGE);
    // Borrowed fh_results work with the 0.1 accessors; freeing one is a no-op.
    let mut target_result: *const fh_result = ptr::null();
    assert_eq!(
        unsafe { fh_parentlinks_target(r, &mut target_result) },
        FH_OK
    );
    assert_eq!(
        unsafe { fh_result_outcome(target_result) },
        FH_OUTCOME_VALID
    );
    unsafe { fh_result_free(target_result as *mut fh_result) };
    assert_eq!(
        unsafe { fh_result_outcome(target_result) },
        FH_OUTCOME_VALID
    );
    let mut parent_result: *const fh_result = ptr::null();
    assert_eq!(
        unsafe { fh_parentlinks_parent_result(r, 0, &mut parent_result) },
        FH_OK
    );
    assert_eq!(
        unsafe { fh_result_checksum(parent_result, FH_CK_COMPUTED, &mut p, &mut len) },
        FH_OK
    );
    // Diagnostics: escaped message text, parent index, require-all marker.
    let count = unsafe { fh_parentlinks_diagnostic_count(r) };
    assert!(count >= 3);
    let mut saw_parent = false;
    for i in 0..count {
        unsafe { fh_parentlinks_diag_text(r, i, FH_DIAG_MESSAGE, &mut p, &mut len) };
        let message = String::from_utf8(bytes_of(p, len)).unwrap();
        assert!(
            !message.contains('\n') && !message.contains('\u{1b}') && !message.contains('\u{202e}')
        );
        let mut parent = 0i64;
        assert_eq!(
            unsafe { fh_parentlinks_diag_int(r, i, FH_DIAG_PARENT_INDEX, &mut parent) },
            FH_OK
        );
        if parent == 0 {
            saw_parent = true;
            assert!(message.contains("evil\\x0a\\x1b[2J\\u202e.fa"), "{message}");
        }
    }
    assert!(saw_parent);
    assert_eq!(
        unsafe { fh_parentlinks_diag_text(r, count, FH_DIAG_CODE, &mut p, &mut len) },
        FH_E_RANGE
    );
    // FH_DIAG_PARENT_INDEX on an ordinary result is absent (-1).
    let mut v = 0i64;
    if unsafe { fh_result_diagnostic_count(parent_result) } > 0 {
        assert_eq!(
            unsafe { fh_diag_int(parent_result, 0, FH_DIAG_PARENT_INDEX, &mut v) },
            FH_OK
        );
        assert_eq!(v, -1);
    }
    // Notice and JSON view.
    assert_eq!(
        unsafe { fh_parentlinks_notice_at(r, 0, &mut p, &mut len) },
        FH_OK
    );
    assert!(
        String::from_utf8(bytes_of(p, len))
            .unwrap()
            .contains("file identity only")
    );
    assert_eq!(unsafe { fh_parentlinks_json(r, &mut p, &mut len) }, FH_OK);
    let json: serde_json::Value = serde_json::from_slice(&bytes_of(p, len)).unwrap();
    assert_eq!(json["status"], "fail");
    assert_eq!(json["parents"][0]["disposition"], "compared-no-match");
    unsafe { fh_parentlinks_free(r) };
    unsafe { fh_engine_free(e) };
}

#[test]
fn gzip_parent_is_read() {
    let Some(fx) = fixture() else { return };
    let e = engine_with(ptr::null());
    // A gzip-wrapped copy of the matching FHR parent answers claim 0.
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(&fx.genome).unwrap();
    let compressed = gz.finish().unwrap();
    let s = new_set();
    add(s, b"parent-genome.fhr.fasta.gz", FH_C_AUTO, &compressed);
    add(s, b"bgzf.fht.fasta.gz", FH_C_AUTO, &fx.bgzf);
    let (rc, r, msg) = verify(e, &fx.mixed, s, 0);
    assert_eq!(rc, FH_OK, "{msg}");
    let mut verdict = 0;
    unsafe { fh_parentlinks_claim(r, 0, &mut verdict, ptr::null_mut(), ptr::null_mut()) };
    assert_eq!(verdict, FH_CLAIM_CHECKED_PASS);
    let mut d = 0;
    unsafe { fh_parentlinks_parent(r, 0, &mut d) };
    assert_eq!(d, FH_PARENT_RECORDED_MATCH);
    unsafe { fh_parentlinks_parent(r, 1, &mut d) };
    assert_ne!(
        d, FH_PARENT_UNCHECKED,
        "the BGZF parent must yield a digest"
    );
    unsafe { fh_parentlinks_free(r) };
    unsafe { fh_parent_set_free(s) };
    unsafe { fh_engine_free(e) };
}

// ------------------------------------------------------------ parity

/// Every field a parent-link result exposes, in one canonical JSON shape
/// shared by the Rust API, the C ABI and (through the committed golden file)
/// PyO3. Empty claim text is `null` everywhere (the C ABI's FH_E_RANGE).
fn report_summary(report: &Report) -> Json {
    json!({
        "outcome": report.outcome.as_str(),
        "header_type": report.selection.as_ref().map(|s| s.header_type.clone()),
        "computed": report.checksum.as_ref().and_then(|c| c.computed.clone()),
        "diagnostics": report.diagnostics.iter().map(|d| json!({
            "severity": d.severity.as_str(),
            "code": d.code,
            "rule": d.rule,
            "layer": d.layer.as_str(),
            "message": d.message,
            "line": d.location.header_line,
            "offset": d.location.byte_offset,
            "len": d.location.byte_len,
            "pointer": d.location.json_pointer,
        })).collect::<Vec<_>>(),
    })
}

fn rust_summary(report: &ParentLinkReport) -> Json {
    let text = |t: &str| (!t.is_empty()).then(|| t.to_owned());
    json!({
        "status": report.status.as_str(),
        "claims": report.claims.iter().map(|c| {
            let (verdict, reason, parents): (&str, Option<&str>, Vec<usize>) = match &c.verdict {
                ClaimVerdict::CheckedPass { parents } => ("checked-pass", None, parents.clone()),
                ClaimVerdict::CheckedFail { compared } => ("checked-fail", None, compared.clone()),
                ClaimVerdict::NotChecked { reason } => match reason {
                    NotCheckedReason::NoSuppliedParentOfType { .. } =>
                        ("not-checked", Some("no-supplied-parent-of-type"), vec![]),
                    NotCheckedReason::NoReadableParentOfType { unreadable, .. } =>
                        ("not-checked", Some("no-readable-parent-of-type"), unreadable.clone()),
                    NotCheckedReason::IncompleteClaim =>
                        ("not-checked", Some("incomplete-claim"), vec![]),
                },
            };
            json!({
                "index": c.index,
                "header_type": text(&c.header_type),
                "checksum": text(&c.checksum),
                "relationship": c.relationship,
                "verdict": verdict,
                "reason": reason,
                "parents": parents,
            })
        }).collect::<Vec<_>>(),
        "parents": report.parents.iter().map(|p| {
            let (code, message) = match &p.disposition {
                ParentDisposition::Unchecked { code, message } => (Some(code.clone()), Some(message.clone())),
                _ => (None, None),
            };
            json!({
                "label": p.label,
                "disposition": p.disposition.as_str(),
                "code": code,
                "message": message,
                "report": report_summary(&p.report),
            })
        }).collect::<Vec<_>>(),
        "target": report_summary(&report.target_report),
        "diagnostics": report.diagnostics.iter().zip(&report.diagnostic_parents).map(|(d, parent)| json!({
            "severity": d.severity.as_str(),
            "code": d.code,
            "rule": d.rule,
            "message": d.message,
            "pointer": d.location.json_pointer,
            "parent": parent,
        })).collect::<Vec<_>>(),
        "notices": report.notices,
    })
}

fn text_out(f: impl Fn(*mut *const u8, *mut usize) -> fh_rc) -> Option<String> {
    let (mut p, mut n) = (ptr::null(), 0usize);
    match f(&mut p, &mut n) {
        FH_OK => Some(String::from_utf8(bytes_of(p, n)).unwrap()),
        FH_E_RANGE => None,
        rc => panic!("accessor rc {rc}"),
    }
}

fn opt_int(v: i64) -> Json {
    if v < 0 { Json::Null } else { json!(v) }
}

fn c_report_summary(r: *const fh_result) -> Json {
    let outcome = ["valid", "invalid", "unsupported", "limit"]
        [usize::try_from(unsafe { fh_result_outcome(r) }).unwrap()];
    let diagnostics: Vec<Json> = (0..unsafe { fh_result_diagnostic_count(r) })
        .map(|i| {
            let int = |field| {
                let mut v = 0i64;
                assert_eq!(unsafe { fh_diag_int(r, i, field, &mut v) }, FH_OK);
                v
            };
            assert_eq!(int(FH_DIAG_PARENT_INDEX), -1, "ordinary results name no parent");
            json!({
                "severity": if int(FH_DIAG_SEVERITY) == 0 { "error" } else { "warning" },
                "code": text_out(|p, n| unsafe { fh_diag_text(r, i, FH_DIAG_CODE, p, n) }),
                "rule": text_out(|p, n| unsafe { fh_diag_text(r, i, FH_DIAG_RULE, p, n) }),
                "layer": Layer::ALL[int(FH_DIAG_LAYER) as usize].as_str(),
                "message": text_out(|p, n| unsafe { fh_diag_text(r, i, FH_DIAG_MESSAGE, p, n) }),
                "line": opt_int(int(FH_DIAG_LINE)),
                "offset": opt_int(int(FH_DIAG_BYTE_OFFSET)),
                "len": opt_int(int(FH_DIAG_BYTE_LEN)),
                "pointer": text_out(|p, n| unsafe { fh_diag_text(r, i, FH_DIAG_JSON_POINTER, p, n) }),
            })
        })
        .collect();
    json!({
        "outcome": outcome,
        "header_type": text_out(|p, n| unsafe { fh_result_selection(r, FH_SEL_HEADER_TYPE, p, n) }),
        "computed": text_out(|p, n| unsafe { fh_result_checksum(r, FH_CK_COMPUTED, p, n) }),
        "diagnostics": diagnostics,
    })
}

fn c_summary(r: *const fh_parentlinks) -> Json {
    let status =
        ["pass", "fail", "not-run"][usize::try_from(unsafe { fh_parentlinks_status(r) }).unwrap()];
    let claims: Vec<Json> = (0..unsafe { fh_parentlinks_claim_count(r) })
        .map(|i| {
            let (mut verdict, mut reason, mut index) = (0, 0, 0);
            assert_eq!(unsafe { fh_parentlinks_claim(r, i, &mut verdict, &mut reason, &mut index) }, FH_OK);
            let mut n = 0;
            unsafe { fh_parentlinks_claim_parent_count(r, i, &mut n) };
            let parents: Vec<usize> = (0..n)
                .map(|j| {
                    let mut x = 0;
                    unsafe { fh_parentlinks_claim_parent_at(r, i, j, &mut x) };
                    x
                })
                .collect();
            json!({
                "index": index,
                "header_type": text_out(|p, n| unsafe { fh_parentlinks_claim_text(r, i, FH_CLAIM_HEADER_TYPE, p, n) }),
                "checksum": text_out(|p, n| unsafe { fh_parentlinks_claim_text(r, i, FH_CLAIM_CHECKSUM, p, n) }),
                "relationship": text_out(|p, n| unsafe { fh_parentlinks_claim_text(r, i, FH_CLAIM_RELATIONSHIP, p, n) }),
                "verdict": (["checked-pass", "checked-fail", "not-checked"][verdict as usize]),
                "reason": match reason {
                    -1 => Json::Null,
                    0 => json!("no-supplied-parent-of-type"),
                    1 => json!("no-readable-parent-of-type"),
                    2 => json!("incomplete-claim"),
                    other => panic!("reason {other}"),
                },
                "parents": parents,
            })
        })
        .collect();
    let parents: Vec<Json> = (0..unsafe { fh_parentlinks_parent_count(r) })
        .map(|j| {
            let mut d = 0;
            unsafe { fh_parentlinks_parent(r, j, &mut d) };
            let mut res: *const fh_result = ptr::null();
            assert_eq!(unsafe { fh_parentlinks_parent_result(r, j, &mut res) }, FH_OK);
            json!({
                "label": text_out(|p, n| unsafe { fh_parentlinks_parent_label(r, j, p, n) }),
                "disposition": (["recorded-match", "not-recorded", "unchecked", "compared-no-match"][d as usize]),
                "code": text_out(|p, n| unsafe { fh_parentlinks_parent_unchecked(r, j, FH_PARENT_CODE, p, n) }),
                "message": text_out(|p, n| unsafe { fh_parentlinks_parent_unchecked(r, j, FH_PARENT_MESSAGE, p, n) }),
                "report": c_report_summary(res),
            })
        })
        .collect();
    let mut target: *const fh_result = ptr::null();
    assert_eq!(unsafe { fh_parentlinks_target(r, &mut target) }, FH_OK);
    let diagnostics: Vec<Json> = (0..unsafe { fh_parentlinks_diagnostic_count(r) })
        .map(|i| {
            let int = |field| {
                let mut v = 0i64;
                assert_eq!(unsafe { fh_parentlinks_diag_int(r, i, field, &mut v) }, FH_OK);
                v
            };
            json!({
                "severity": if int(FH_DIAG_SEVERITY) == 0 { "error" } else { "warning" },
                "code": text_out(|p, n| unsafe { fh_parentlinks_diag_text(r, i, FH_DIAG_CODE, p, n) }),
                "rule": text_out(|p, n| unsafe { fh_parentlinks_diag_text(r, i, FH_DIAG_RULE, p, n) }),
                "message": text_out(|p, n| unsafe { fh_parentlinks_diag_text(r, i, FH_DIAG_MESSAGE, p, n) }),
                "pointer": text_out(|p, n| unsafe { fh_parentlinks_diag_text(r, i, FH_DIAG_JSON_POINTER, p, n) }),
                "parent": opt_int(int(FH_DIAG_PARENT_INDEX)),
            })
        })
        .collect();
    let notices: Vec<Json> = (0..unsafe { fh_parentlinks_notice_count(r) })
        .map(|i| {
            json!(text_out(|p, n| unsafe {
                fh_parentlinks_notice_at(r, i, p, n)
            }))
        })
        .collect();
    json!({
        "status": status,
        "claims": claims,
        "parents": parents,
        "target": c_report_summary(target),
        "diagnostics": diagnostics,
        "notices": notices,
    })
}

/// The derived JSON view agrees with the typed accessors on every field it
/// carries.
fn assert_json_view(r: *const fh_parentlinks, summary: &Json, what: &str) {
    let view: Json =
        serde_json::from_str(&text_out(|p, n| unsafe { fh_parentlinks_json(r, p, n) }).unwrap())
            .unwrap();
    assert_eq!(view["status"], summary["status"], "{what}");
    assert_eq!(view["notices"], summary["notices"], "{what}");
    assert_eq!(
        view["target_outcome"], summary["target"]["outcome"],
        "{what}"
    );
    for (got, want) in view["claims"]
        .as_array()
        .unwrap()
        .iter()
        .zip(summary["claims"].as_array().unwrap())
    {
        for key in ["index", "relationship", "verdict", "reason", "parents"] {
            assert_eq!(got[key], want[key], "{what} claim {key}");
        }
    }
    for (got, want) in view["parents"]
        .as_array()
        .unwrap()
        .iter()
        .zip(summary["parents"].as_array().unwrap())
    {
        for key in ["label", "disposition", "code", "message"] {
            assert_eq!(got[key], want[key], "{what} parent {key}");
        }
        assert_eq!(got["outcome"], want["report"]["outcome"], "{what}");
    }
    for (got, want) in view["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .zip(summary["diagnostics"].as_array().unwrap())
    {
        for key in ["severity", "code", "rule", "message", "parent"] {
            assert_eq!(got[key], want[key], "{what} diagnostic {key}");
        }
    }
    assert_eq!(
        view["claims"].as_array().unwrap().len(),
        summary["claims"].as_array().unwrap().len()
    );
    assert_eq!(
        view["parents"].as_array().unwrap().len(),
        summary["parents"].as_array().unwrap().len()
    );
    assert_eq!(
        view["diagnostics"].as_array().unwrap().len(),
        summary["diagnostics"].as_array().unwrap().len()
    );
}

const GOLDEN: &str = "../fair-bioheaders-tools/tests/corpus/c3-parentlink-golden.json";

/// Every C-FHT C3 vector, plus the incomplete-claim vector, with all its
/// pinned parents and with each parent withheld, in both strictness modes
/// and with AUTO and explicit FASTA containers, through the C ABI and the
/// Rust API, compared on every exposed field. The Rust summaries are pinned
/// in a committed golden file, which the PyO3 suite replays
/// (`test_parentlinks.py::test_golden_parity`); `FH_UPDATE_GOLDEN=1`
/// rewrites it.
#[test]
fn parity_with_the_rust_api_on_c3_vectors() {
    let Some(root) = spec() else { return };
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    let manifest: Json =
        serde_json::from_slice(&std::fs::read(base.join("manifest.json")).unwrap()).unwrap();
    let vectors = manifest["vectors"].as_array().unwrap();
    let source_map: std::collections::BTreeMap<&str, &str> = vectors
        .iter()
        .filter_map(|v| Some((v["sourceFile"].as_str()?, v["file"].as_str()?)))
        .collect();
    let resolve = |rel: &str| -> String {
        if let Some(f) = source_map.get(rel).filter(|f| base.join(f).exists()) {
            format!("published/{f}")
        } else if base.join(rel).exists() {
            format!("published/{rel}")
        } else {
            format!("dev/{rel}")
        }
    };
    let read = |file: &str| -> Vec<u8> {
        match file.split_once('/').unwrap() {
            ("published", rest) => std::fs::read(base.join(rest)).unwrap(),
            (_, rest) => std::fs::read(dev.join(rest)).unwrap(),
        }
    };
    // (id, target file, [(label, parent file)])
    type Case = (String, String, Vec<(String, String)>);
    let mut cases: Vec<Case> = Vec::new();
    for vector in vectors.iter().filter(|v| v["rule"] == "C3") {
        let parents: Vec<(String, String)> = vector["parentLink"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| {
                let rel = p["file"].as_str().unwrap();
                (rel.to_owned(), resolve(rel))
            })
            .collect();
        cases.push((
            vector["id"].as_str().unwrap().to_owned(),
            format!("published/{}", vector["file"].as_str().unwrap()),
            parents,
        ));
    }
    // An incomplete claim (no checksum): empty claim text is absent.
    cases.push((
        "incomplete-claim".into(),
        "published/invalid/fht-v070-fasta-derived-from-no-checksum.fht.fasta".into(),
        vec![(
            "parents/parent-genome.fhr.fasta".into(),
            "dev/parents/parent-genome.fhr.fasta".into(),
        )],
    ));
    let safe = Engine::new().unwrap();
    let e = engine_with(ptr::null());
    let mut golden: Vec<Json> = Vec::new();
    let mut expected = 0usize;
    for (id, target_file, all) in &cases {
        let target = read(target_file);
        expected += (1 + all.len()) * 2 * 2;
        let mut sets: Vec<Vec<&(String, String)>> = vec![all.iter().collect()];
        for skip in 0..all.len() {
            sets.push(
                all.iter()
                    .enumerate()
                    .filter(|(k, _)| *k != skip)
                    .map(|(_, p)| p)
                    .collect(),
            );
        }
        for parents in &sets {
            let bytes: Vec<Vec<u8>> = parents.iter().map(|(_, f)| read(f)).collect();
            for flags in [0u32, FH_PL_REQUIRE_ALL] {
                for (c, container) in [(FH_C_AUTO, Container::Auto), (FH_C_FASTA, Container::Fasta)]
                {
                    let inputs: Vec<ParentInput<'_>> = parents
                        .iter()
                        .zip(&bytes)
                        .map(|((label, _), b)| ParentInput {
                            label,
                            container,
                            bytes: b,
                        })
                        .collect();
                    let report = safe
                        .verify_parent_links(
                            &target,
                            &inputs,
                            &ParentLinkOptions {
                                require_all: flags != 0,
                                target_container: container,
                            },
                        )
                        .unwrap();
                    let s = new_set();
                    for ((label, _), b) in parents.iter().zip(&bytes) {
                        add(s, label.as_bytes(), c, b);
                    }
                    let mut r = ptr::null_mut();
                    let mut err = ptr::null_mut();
                    let rc = unsafe {
                        fh_engine_verify_parent_links(
                            e,
                            c,
                            target.as_ptr(),
                            target.len(),
                            s,
                            flags,
                            &mut r,
                            &mut err,
                        )
                    };
                    assert_eq!(rc, FH_OK, "{}", error_text(err));
                    let want = rust_summary(&report);
                    let what =
                        format!("{id} parents={} flags={flags} container={c}", parents.len());
                    assert_eq!(c_summary(r), want, "{what}");
                    assert_json_view(r, &want, &what);
                    golden.push(json!({
                        "id": id,
                        "target": target_file,
                        "parents": parents.iter().map(|(l, f)| json!({"label": l, "file": f})).collect::<Vec<_>>(),
                        "require_all": flags != 0,
                        "container": container.as_str(),
                        "expected": want,
                    }));
                    unsafe { fh_parentlinks_free(r) };
                    unsafe { fh_parent_set_free(s) };
                }
            }
        }
    }
    unsafe { fh_engine_free(e) };
    assert_eq!(golden.len(), expected, "every configuration ran");
    assert_eq!(
        expected, 44,
        "4 C3 vectors and the incomplete claim, 2x2 modes each"
    );
    let document = json!({
        "comment": "Rust API parent-link summaries for the C-FHT C3 vectors (spec 34bbe21a); regenerate with FH_UPDATE_GOLDEN=1 cargo test -p fair-bioheaders-tools-capi --test parentlink_abi",
        "count": expected,
        "cases": golden,
    });
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(GOLDEN);
    let text = serde_json::to_string_pretty(&document).unwrap() + "\n";
    if std::env::var("FH_UPDATE_GOLDEN").as_deref() == Ok("1") {
        std::fs::write(&path, &text).unwrap();
    }
    // A Windows checkout may turn LF into CRLF.
    let committed = std::fs::read_to_string(&path)
        .unwrap_or_default()
        .replace("\r\n", "\n");
    assert!(
        committed == text,
        "{} is stale: regenerate with FH_UPDATE_GOLDEN=1",
        path.display()
    );
    eprintln!("parent-link ABI parity: {expected} configurations");
}

/// FH_DIAG_PARENT_INDEX on an ordinary (non-parent-link) result is -1.
#[test]
fn parent_index_is_absent_on_ordinary_results() {
    let e = engine_with(ptr::null());
    let mut r = ptr::null_mut();
    let data = b"a: [";
    assert_eq!(
        unsafe {
            fh_verify_bytes(
                e,
                FH_OP_VALIDATE,
                FH_C_METADATA_YAML,
                data.as_ptr(),
                data.len(),
                &mut r,
                ptr::null_mut(),
            )
        },
        FH_OK
    );
    assert!(unsafe { fh_result_diagnostic_count(r) } > 0);
    let mut v = 0i64;
    assert_eq!(
        unsafe { fh_diag_int(r, 0, FH_DIAG_PARENT_INDEX, &mut v) },
        FH_OK
    );
    assert_eq!(v, -1);
    unsafe { fh_result_free(r) };
    unsafe { fh_engine_free(e) };
}

// ------------------------------------------------------------ reference views

/// The reference reader's view of each parent (ABI 0.5) through the C ABI
/// equals the Rust API's, field for field: a genome it reads, headers it
/// refuses (a NaN, an integer over Python's limit, a nested non-string key,
/// U+2028, invalid UTF-8), one it raises on (YAML, gzip), an order-dependent
/// reason, and a container it does not read as a sequence.
#[test]
fn reference_views_equal_the_rust_api() {
    let genome = b";~schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\n;~schemaVersion: '2.1'\n\
                   ;~genome: g\n;~seqcol_id: SSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSS\n\
                   ;~checksum: AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=\n>chr1\nACGT\n"
        .to_vec();
    let with = |line: &[u8]| [b";~".as_slice(), line, b"\n", &genome].concat();
    let big = format!("x-junk: {}", "9".repeat(4301));
    let twice = format!("x-junk: [{}, {}]", "9".repeat(4301), "9".repeat(4302));
    let parents: Vec<(&str, Container, i32, Vec<u8>)> = vec![
        ("read.fa", Container::Fasta, FH_C_FASTA, genome.clone()),
        (
            "inf.fa",
            Container::Fasta,
            FH_C_FASTA,
            with(b"x-junk: .inf"),
        ),
        ("big.fa", Container::Fasta, FH_C_FASTA, with(big.as_bytes())),
        (
            "twice.fa",
            Container::Fasta,
            FH_C_FASTA,
            with(twice.as_bytes()),
        ),
        (
            "key.fa",
            Container::Fasta,
            FH_C_FASTA,
            with(b"x-junk: {1: x}"),
        ),
        (
            "ls.fa",
            Container::Fasta,
            FH_C_FASTA,
            with("x-junk: a\u{2028}b".as_bytes()),
        ),
        (
            "utf8.fa",
            Container::Fasta,
            FH_C_FASTA,
            with(b"x-junk: \xff"),
        ),
        ("yaml.fa", Container::Fasta, FH_C_FASTA, with(b"a: b: c")),
        (
            "gzip.fa.gz",
            Container::Fasta,
            FH_C_FASTA,
            b"\x1f\x8b\x08\x00garbage".to_vec(),
        ),
        (
            "meta.yaml",
            Container::MetadataYaml,
            FH_C_METADATA_YAML,
            genome.clone(),
        ),
    ];
    let engine = Engine::new().unwrap();
    let inputs: Vec<ParentInput<'_>> = parents
        .iter()
        .map(|(label, container, _, bytes)| ParentInput {
            label,
            container: *container,
            bytes,
        })
        .collect();
    let rust = engine
        .verify_parent_links(&genome, &inputs, &ParentLinkOptions::default())
        .unwrap();
    let e = engine_with(ptr::null());
    let s = new_set();
    for (label, _, c, bytes) in &parents {
        assert_eq!(add(s, label.as_bytes(), *c, bytes).0, FH_OK);
    }
    let (rc, r, msg) = verify(e, &genome, s, 0);
    assert_eq!(rc, FH_OK, "{msg}");
    let mut statuses = Vec::new();
    for (j, row) in rust.parents.iter().enumerate() {
        let mut status = -1;
        assert_eq!(
            unsafe { fh_parentlinks_parent_reference(r, j, &mut status) },
            FH_OK
        );
        let text = |field: i32| {
            text_out(|p, n| unsafe { fh_parentlinks_parent_reference_text(r, j, field, p, n) })
        };
        let exact = {
            let mut x = -1;
            match unsafe { fh_parentlinks_parent_reference_exact(r, j, &mut x) } {
                FH_OK => Some(x == 1),
                FH_E_RANGE => None,
                rc => panic!("exact rc {rc}"),
            }
        };
        let c_view = json!({
            "status": status,
            "texts": (0..7).map(text).collect::<Vec<_>>(),
            "exact": exact,
        });
        let rust_view = match &row.reference {
            ReferenceParent::Read {
                checksum,
                header_type,
                metadata,
            } => json!({
                "status": FH_PARENT_REFERENCE_READ,
                "texts": [checksum, header_type, null, null, null, null,
                          serde_json::to_string(&metadata.to_json()).unwrap()],
                "exact": null,
            }),
            ReferenceParent::Unread {
                reason,
                reason_exact,
            } => json!({
                "status": FH_PARENT_REFERENCE_UNREAD,
                "texts": [null, null, reason, null, null, null, null],
                "exact": reason_exact,
            }),
            ReferenceParent::Raised {
                python_type,
                message,
                message_exact,
            } => json!({
                "status": FH_PARENT_REFERENCE_RAISED,
                "texts": [null, null, null, python_type, message, null, null],
                "exact": message_exact,
            }),
            ReferenceParent::Limit(d) => json!({
                "status": FH_PARENT_REFERENCE_LIMIT,
                "texts": [null, null, null, null, d.message, d.code, null],
                "exact": null,
            }),
        };
        assert_eq!(c_view, rust_view, "{}", row.label);
        statuses.push(status);
    }
    assert_eq!(
        statuses,
        [0, 1, 1, 1, 1, 1, 1, 2, 2, 1],
        "read, refused (5), raised (2), unsupported"
    );
    let unread = |j: usize| match &rust.parents[j].reference {
        ReferenceParent::Unread {
            reason,
            reason_exact,
        } => (reason.clone(), *reason_exact),
        other => panic!("{other:?}"),
    };
    assert_eq!(
        unread(1).0,
        "FHR: x-junk is not a finite number (FORMAT.md R13)"
    );
    assert!(unread(2).0.contains("value has 4301 digits") && unread(2).1);
    assert!(
        !unread(3).1,
        "two over-limit integers: construction order decides"
    );
    assert_eq!(unread(9).0, "unsupported file type");
    // Arguments.
    let mut status = 0;
    assert_eq!(
        unsafe { fh_parentlinks_parent_reference(r, 99, &mut status) },
        FH_E_RANGE
    );
    assert_eq!(
        unsafe { fh_parentlinks_parent_reference(r, 0, ptr::null_mut()) },
        FH_E_NULL_ARG
    );
    let (mut p, mut n) = (ptr::null(), 0usize);
    assert_eq!(
        unsafe { fh_parentlinks_parent_reference_text(r, 0, 7, &mut p, &mut n) },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { fh_parentlinks_parent_reference_exact(r, 0, ptr::null_mut()) },
        FH_E_NULL_ARG
    );
    assert_eq!(
        unsafe { fh_parentlinks_parent_reference(ptr::null(), 0, &mut status) },
        FH_E_NULL_ARG
    );
    unsafe { fh_parentlinks_free(r) };
    unsafe { fh_parent_set_free(s) };
    unsafe { fh_engine_free(e) };
}

// --- File slots and file targets (ABI 0.6, spec 016) ---------------------

fn add_file(s: *mut fh_parent_set, label: &[u8], c: i32, path: &[u8]) -> (fh_rc, usize) {
    let mut index = usize::MAX;
    let rc = unsafe {
        fh_parent_set_add_file(
            s,
            label.as_ptr(),
            label.len(),
            c,
            path.as_ptr(),
            path.len(),
            &mut index,
        )
    };
    (rc, index)
}

/// A path as the C API takes it: OS bytes on Unix, UTF-8 elsewhere.
fn path_bytes(path: &std::path::Path) -> Vec<u8> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    }
    #[cfg(not(unix))]
    {
        path.to_str().unwrap().as_bytes().to_vec()
    }
}

fn verify_file(
    e: *const fh_engine,
    c: i32,
    path: &[u8],
    s: *const fh_parent_set,
    flags: u32,
) -> (fh_rc, *mut fh_parentlinks, String) {
    // A stale handle: every return, success or failure, overwrites it.
    let mut r: *mut fh_parentlinks = ptr::dangling_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_engine_verify_parent_links_file(
            e,
            c,
            path.as_ptr(),
            path.len(),
            s,
            flags,
            &mut r,
            &mut err,
        )
    };
    if rc != FH_OK {
        assert!(r.is_null(), "no result on failure");
        assert_eq!(unsafe { fh_error_code(err) }, rc);
    }
    (rc, r, error_text(err))
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("capi-files-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The D-08 pool of the engine's corpus: every FHR-family file the
/// genomeReference lane reads, by name.
fn pool() -> Vec<(String, Vec<u8>)> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../fair-bioheaders-tools/tests/corpus/genome-reference-parity.json");
    let m: Json = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    m["genomes"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(label, b64)| {
            let bytes = data_encoding::BASE64
                .decode(b64.as_str().unwrap().as_bytes())
                .unwrap();
            (label.clone(), bytes)
        })
        .collect()
}

/// Every pooled file as a parent, by path (alone, and mixed with buffers),
/// against a target read by path: the C result equals the Rust API's on the
/// same bytes as buffers, in both modes and both target containers.
#[test]
fn file_slots_and_targets_equal_buffers() {
    let pool = pool();
    assert!(pool.len() >= 50, "{} pooled files", pool.len());
    let dir = scratch("pool");
    let paths: Vec<PathBuf> = pool
        .iter()
        .enumerate()
        .map(|(i, (_, bytes))| {
            let p = dir.join(i.to_string());
            std::fs::write(&p, bytes).unwrap();
            p
        })
        .collect();
    let target = &pool.iter().find(|(l, _)| l == "match.fhr.fa").unwrap().1;
    let target_path = dir.join("target");
    std::fs::write(&target_path, target).unwrap();
    let safe = Engine::new().unwrap();
    let e = engine_with(ptr::null());
    let mut compared = 0;
    for flags in [0u32, FH_PL_REQUIRE_ALL] {
        for (c, container) in [(FH_C_AUTO, Container::Auto), (FH_C_FASTA, Container::Fasta)] {
            let opts = ParentLinkOptions {
                require_all: flags != 0,
                target_container: container,
            };
            // Each file alone, then all of them with every other one a buffer.
            let mut sets: Vec<Vec<usize>> = (0..pool.len()).map(|i| vec![i]).collect();
            sets.push((0..pool.len()).collect());
            for set in &sets {
                let inputs: Vec<ParentInput<'_>> = set
                    .iter()
                    .map(|&i| ParentInput {
                        label: &pool[i].0,
                        container,
                        bytes: &pool[i].1,
                    })
                    .collect();
                let want = rust_summary(&safe.verify_parent_links(target, &inputs, &opts).unwrap());
                let s = new_set();
                for (k, &i) in set.iter().enumerate() {
                    let (rc, index) = if set.len() > 1 && k % 2 == 1 {
                        add(s, pool[i].0.as_bytes(), c, &pool[i].1)
                    } else {
                        add_file(s, pool[i].0.as_bytes(), c, &path_bytes(&paths[i]))
                    };
                    assert_eq!((rc, index), (FH_OK, k));
                }
                let what = format!("{set:?} flags={flags} container={c}");
                let (rc, r, text) = verify_file(e, c, &path_bytes(&target_path), s, flags);
                assert_eq!(rc, FH_OK, "{what}: {text}");
                assert_eq!(c_summary(r), want, "file target, {what}");
                assert_json_view(r, &want, &what);
                unsafe { fh_parentlinks_free(r) };
                // The same set with the target as a buffer.
                let (rc, r, text) = verify(e, target, s, flags);
                assert_eq!(rc, FH_OK, "{what}: {text}");
                if c == FH_C_AUTO {
                    assert_eq!(c_summary(r), want, "buffer target, {what}");
                }
                unsafe { fh_parentlinks_free(r) };
                // The set outlives a call and is read again by the next one.
                let (rc, r, _) = verify_file(e, c, &path_bytes(&target_path), s, flags);
                assert_eq!(rc, FH_OK);
                assert_eq!(c_summary(r), want, "second call, {what}");
                unsafe { fh_parentlinks_free(r) };
                unsafe { fh_parent_set_free(s) };
                compared += 1;
            }
        }
    }
    assert_eq!(compared, 4 * (pool.len() + 1));
    unsafe { fh_engine_free(e) };
    let _ = std::fs::remove_dir_all(&dir);
}

/// Argument checks of `fh_parent_set_add_file` and
/// `fh_engine_verify_parent_links_file`, and FH_E_IO for a missing file or
/// a directory, as the target or as a slot.
#[test]
fn file_arguments_and_io_errors() {
    let dir = scratch("args");
    let good = dir.join("good.fa");
    std::fs::write(&good, b">x\nACGT\n").unwrap();
    let missing = dir.join("missing.fa");
    let good_b = path_bytes(&good);
    let s = new_set();
    // Arguments.
    assert_eq!(add_file(s, b"a", FH_C_AUTO, &good_b), (FH_OK, 0));
    assert_eq!(
        add_file(s, b"bad\xff", FH_C_AUTO, &good_b).0,
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(add_file(s, b"a", 99, &good_b).0, FH_E_INVALID_ARGUMENT);
    assert_eq!(add_file(s, b"a", FH_C_AUTO, b"").0, FH_E_INVALID_ARGUMENT);
    assert_eq!(
        add_file(s, b"a", FH_C_AUTO, b"a\0b").0,
        FH_E_INVALID_ARGUMENT
    );
    let rc = unsafe {
        fh_parent_set_add_file(
            s,
            b"a".as_ptr(),
            1,
            FH_C_AUTO,
            ptr::null(),
            3,
            ptr::null_mut(),
        )
    };
    assert_eq!(rc, FH_E_NULL_ARG);
    let rc = unsafe {
        fh_parent_set_add_file(
            ptr::null_mut(),
            b"a".as_ptr(),
            1,
            FH_C_AUTO,
            good_b.as_ptr(),
            good_b.len(),
            ptr::null_mut(),
        )
    };
    assert_ne!(rc, FH_OK);
    // Failed adds add nothing: the next index is 1.
    assert_eq!(add_file(s, b"b", FH_C_AUTO, &good_b), (FH_OK, 1));
    let e = engine_with(ptr::null());
    assert_eq!(
        verify_file(e, FH_C_AUTO, b"", s, 0).0,
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        verify_file(e, FH_C_AUTO, b"x\0", s, 0).0,
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(verify_file(e, 99, &good_b, s, 0).0, FH_E_INVALID_ARGUMENT);
    assert_eq!(
        verify_file(e, FH_C_AUTO, &good_b, s, 0x80).0,
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        verify_file(ptr::null(), FH_C_AUTO, &good_b, s, 0).0,
        FH_E_NULL_ARG
    );
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_engine_verify_parent_links_file(
            e,
            FH_C_AUTO,
            good_b.as_ptr(),
            good_b.len(),
            s,
            0,
            ptr::null_mut(),
            &mut err,
        )
    };
    assert_eq!(rc, FH_E_NULL_ARG);
    error_text(err);
    let rc = unsafe {
        let mut r = ptr::null_mut();
        fh_engine_verify_parent_links_file(
            e,
            FH_C_AUTO,
            ptr::null(),
            4,
            s,
            0,
            &mut r,
            ptr::null_mut(),
        )
    };
    assert_eq!(rc, FH_E_NULL_ARG);
    // A NULL parent set is no parents.
    let (rc, r, _) = verify_file(e, FH_C_AUTO, &good_b, ptr::null(), 0);
    assert_eq!(rc, FH_OK);
    unsafe { fh_parentlinks_free(r) };
    let (rc, r, _) = verify_file(e, FH_C_AUTO, &good_b, s, 0);
    assert_eq!(rc, FH_OK);
    unsafe { fh_parentlinks_free(r) };
    // I/O: a missing file and a directory, as the target and as a slot.
    // I/O: a missing file is FH_E_IO; a directory, a FIFO (never opened, so
    // no writer is needed) or a device is FH_E_INVALID_ARGUMENT, unread.
    let mut cases: Vec<(PathBuf, fh_rc)> = vec![
        (missing.clone(), FH_E_IO),
        (dir.clone(), FH_E_INVALID_ARGUMENT),
    ];
    #[cfg(unix)]
    {
        let fifo = dir.join("fifo.fa");
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.is_ok_and(|s| s.success()), "mkfifo");
        cases.push((fifo, FH_E_INVALID_ARGUMENT));
        cases.push((PathBuf::from("/dev/null"), FH_E_INVALID_ARGUMENT));
    }
    for (bad, want) in &cases {
        let bad_b = path_bytes(bad);
        let (rc, _, text) = verify_file(e, FH_C_AUTO, &bad_b, s, 0);
        assert_eq!(rc, *want, "target {bad:?}");
        assert!(text.contains(&bad.display().to_string()), "{text}");
        let t = new_set();
        add(t, b"buffer", FH_C_AUTO, b">x\nA\n");
        assert_eq!(add_file(t, b"bad", FH_C_AUTO, &bad_b), (FH_OK, 1));
        let (rc, r, text) = verify(e, b">x\nA\n", t, 0);
        assert_eq!(rc, *want, "slot {bad:?}");
        assert!(r.is_null());
        assert!(text.contains(&bad.display().to_string()), "{text}");
        let (rc, _, _) = verify_file(e, FH_C_AUTO, &good_b, t, 0);
        assert_eq!(rc, *want, "slot {bad:?} with a file target");
        unsafe { fh_parent_set_free(t) };
    }
    // A file slot is read at call time: it may be written after the add.
    let late = dir.join("late.fa");
    let t = new_set();
    assert_eq!(
        add_file(t, b"late", FH_C_AUTO, &path_bytes(&late)),
        (FH_OK, 0)
    );
    assert_eq!(verify(e, b">x\nA\n", t, 0).0, FH_E_IO);
    std::fs::write(&late, b">x\nA\n").unwrap();
    let (rc, r, _) = verify(e, b">x\nA\n", t, 0);
    assert_eq!(rc, FH_OK);
    unsafe { fh_parentlinks_free(r) };
    unsafe { fh_parent_set_free(t) };
    unsafe { fh_parent_set_free(s) };
    unsafe { fh_engine_free(e) };
    let _ = std::fs::remove_dir_all(&dir);
}

/// ABI 0.5's argument order is kept by both verify functions: `out` is
/// cleared first, then the engine, the container, the target (buffer or
/// path) and the flags are checked, so a stale `*out` never survives a
/// failure and a bad container wins over a bad target.
#[test]
fn verify_arguments_keep_the_0_5_order_and_clear_out() {
    let e = engine_with(ptr::null());
    let s = new_set();
    let call = |e: *const fh_engine, c: i32, target: *const u8, n: usize, file: bool| {
        let mut r: *mut fh_parentlinks = ptr::dangling_mut();
        let rc = unsafe {
            if file {
                fh_engine_verify_parent_links_file(e, c, target, n, s, 0, &mut r, ptr::null_mut())
            } else {
                fh_engine_verify_parent_links(e, c, target, n, s, 0, &mut r, ptr::null_mut())
            }
        };
        assert!(r.is_null(), "stale out after rc {rc}");
        rc
    };
    for file in [false, true] {
        // A NULL target or path with a nonzero length.
        assert_eq!(call(e, FH_C_AUTO, ptr::null(), 4, file), FH_E_NULL_ARG);
        // The container is checked before the target.
        assert_eq!(call(e, 99, ptr::null(), 4, file), FH_E_INVALID_ARGUMENT);
        // The engine before the container.
        assert_eq!(call(ptr::null(), 99, ptr::null(), 4, file), FH_E_NULL_ARG);
    }
    // An empty path, or one with a NUL.
    assert_eq!(
        call(e, FH_C_AUTO, b"".as_ptr(), 0, true),
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        call(e, FH_C_AUTO, b"a\0b".as_ptr(), 3, true),
        FH_E_INVALID_ARGUMENT
    );
    // An empty buffer target is valid.
    let mut r = ptr::null_mut();
    let rc = unsafe {
        fh_engine_verify_parent_links(e, FH_C_AUTO, ptr::null(), 0, s, 0, &mut r, ptr::null_mut())
    };
    assert_eq!(rc, FH_OK);
    unsafe { fh_parentlinks_free(r) };
    unsafe { fh_parent_set_free(s) };
    unsafe { fh_engine_free(e) };
}
