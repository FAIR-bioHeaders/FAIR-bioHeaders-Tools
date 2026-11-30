// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The parent-link export (ABI 0.2; ratification on Tools#214, comment
//! 7263775462): builder arguments, invalid UTF-8, limits, gzip parents,
//! lifetimes after the builder and inputs are released, and field-for-field
//! parity with the Rust API on the C-FHT C3 vectors.

use fair_bioheaders_tools::{
    ClaimVerdict, Engine, NotCheckedReason, ParentDisposition, ParentInput, ParentLinkOptions,
    ParentLinkReport, ParentLinkStatus,
};
use fhcore::*;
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
            assert!(
                message.contains("evil\\x0a\\x1b[2J\\u{202e}.fa"),
                "{message}"
            );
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

fn assert_same(r: *const fh_parentlinks, report: &ParentLinkReport, what: &str) {
    let status = match report.status {
        ParentLinkStatus::Pass => FH_PL_PASS,
        ParentLinkStatus::Fail => FH_PL_FAIL,
        ParentLinkStatus::NotRun => FH_PL_NOT_RUN,
    };
    assert_eq!(unsafe { fh_parentlinks_status(r) }, status, "{what}");
    assert_eq!(
        unsafe { fh_parentlinks_claim_count(r) },
        report.claims.len(),
        "{what}"
    );
    for (i, claim) in report.claims.iter().enumerate() {
        let (mut verdict, mut reason, mut index) = (0, 0, 0);
        unsafe { fh_parentlinks_claim(r, i, &mut verdict, &mut reason, &mut index) };
        let (want_verdict, want_reason, want_parents) = match &claim.verdict {
            ClaimVerdict::CheckedPass { parents } => (FH_CLAIM_CHECKED_PASS, -1, parents.clone()),
            ClaimVerdict::CheckedFail { compared } => (FH_CLAIM_CHECKED_FAIL, -1, compared.clone()),
            ClaimVerdict::NotChecked { reason } => match reason {
                NotCheckedReason::NoSuppliedParentOfType { .. } => (
                    FH_CLAIM_NOT_CHECKED,
                    FH_NC_NO_SUPPLIED_PARENT_OF_TYPE,
                    vec![],
                ),
                NotCheckedReason::NoReadableParentOfType { unreadable, .. } => (
                    FH_CLAIM_NOT_CHECKED,
                    FH_NC_NO_READABLE_PARENT_OF_TYPE,
                    unreadable.clone(),
                ),
                NotCheckedReason::IncompleteClaim => {
                    (FH_CLAIM_NOT_CHECKED, FH_NC_INCOMPLETE_CLAIM, vec![])
                }
            },
        };
        assert_eq!(
            (verdict, reason, index),
            (want_verdict, want_reason, claim.index),
            "{what}"
        );
        let mut n = 0;
        unsafe { fh_parentlinks_claim_parent_count(r, i, &mut n) };
        let got: Vec<usize> = (0..n)
            .map(|j| {
                let mut x = 0;
                unsafe { fh_parentlinks_claim_parent_at(r, i, j, &mut x) };
                x
            })
            .collect();
        assert_eq!(got, want_parents, "{what}");
        let (mut p, mut len) = (ptr::null(), 0);
        unsafe { fh_parentlinks_claim_text(r, i, FH_CLAIM_CHECKSUM, &mut p, &mut len) };
        assert_eq!(bytes_of(p, len), claim.checksum.as_bytes(), "{what}");
    }
    assert_eq!(
        unsafe { fh_parentlinks_parent_count(r) },
        report.parents.len()
    );
    for (j, row) in report.parents.iter().enumerate() {
        let mut d = 0;
        unsafe { fh_parentlinks_parent(r, j, &mut d) };
        let want = match row.disposition {
            ParentDisposition::RecordedMatch => FH_PARENT_RECORDED_MATCH,
            ParentDisposition::NotRecorded => FH_PARENT_NOT_RECORDED,
            ParentDisposition::Unchecked { .. } => FH_PARENT_UNCHECKED,
            ParentDisposition::ComparedNoMatch => FH_PARENT_COMPARED_NO_MATCH,
        };
        assert_eq!(d, want, "{what} parent {j}");
        let (mut p, mut len) = (ptr::null(), 0);
        unsafe { fh_parentlinks_parent_label(r, j, &mut p, &mut len) };
        assert_eq!(bytes_of(p, len), row.label.as_bytes());
    }
    assert_eq!(
        unsafe { fh_parentlinks_diagnostic_count(r) },
        report.diagnostics.len(),
        "{what}"
    );
    for (i, (diag, parent)) in report
        .diagnostics
        .iter()
        .zip(&report.diagnostic_parents)
        .enumerate()
    {
        let (mut p, mut len) = (ptr::null(), 0);
        unsafe { fh_parentlinks_diag_text(r, i, FH_DIAG_CODE, &mut p, &mut len) };
        assert_eq!(bytes_of(p, len), diag.code.as_bytes(), "{what}");
        unsafe { fh_parentlinks_diag_text(r, i, FH_DIAG_MESSAGE, &mut p, &mut len) };
        assert_eq!(bytes_of(p, len), diag.message.as_bytes(), "{what}");
        let mut v = 0i64;
        unsafe { fh_parentlinks_diag_int(r, i, FH_DIAG_PARENT_INDEX, &mut v) };
        assert_eq!(v, parent.map_or(-1, |x| x as i64), "{what}");
    }
}

/// Every C-FHT C3 vector, with its pinned parents and with each parent
/// withheld, through the C ABI and the Rust API, in both strictness modes.
#[test]
fn parity_with_the_rust_api_on_c3_vectors() {
    let Some(root) = spec() else { return };
    let base = root.join("conformance/fht-v0.7.0");
    let dev = root.join("drafts/fht/upstream/conformance");
    let manifest: serde_json::Value =
        serde_json::from_slice(&std::fs::read(base.join("manifest.json")).unwrap()).unwrap();
    let vectors = manifest["vectors"].as_array().unwrap();
    let source_map: std::collections::BTreeMap<&str, &str> = vectors
        .iter()
        .filter_map(|v| Some((v["sourceFile"].as_str()?, v["file"].as_str()?)))
        .collect();
    let safe = Engine::new().unwrap();
    let e = engine_with(ptr::null());
    let mut ran = 0;
    for vector in vectors.iter().filter(|v| v["rule"] == "C3") {
        let target = std::fs::read(base.join(vector["file"].as_str().unwrap())).unwrap();
        let mut owned = Vec::new();
        for spec in vector["parentLink"].as_array().unwrap() {
            let rel = spec["file"].as_str().unwrap();
            let path = source_map
                .get(rel)
                .map(|f| base.join(f))
                .filter(|p| p.exists())
                .unwrap_or_else(|| {
                    let direct = base.join(rel);
                    if direct.exists() {
                        direct
                    } else {
                        dev.join(rel)
                    }
                });
            owned.push((rel.to_owned(), std::fs::read(path).unwrap()));
        }
        let mut sets: Vec<Vec<&(String, Vec<u8>)>> = vec![owned.iter().collect()];
        for skip in 0..owned.len() {
            sets.push(
                owned
                    .iter()
                    .enumerate()
                    .filter(|(k, _)| *k != skip)
                    .map(|(_, p)| p)
                    .collect(),
            );
        }
        for parents in &sets {
            for flags in [0u32, FH_PL_REQUIRE_ALL] {
                let inputs: Vec<ParentInput<'_>> = parents
                    .iter()
                    .map(|(l, b)| ParentInput::new(l, b))
                    .collect();
                let report = safe
                    .verify_parent_links(
                        &target,
                        &inputs,
                        &ParentLinkOptions {
                            require_all: flags != 0,
                            ..ParentLinkOptions::default()
                        },
                    )
                    .unwrap();
                let s = new_set();
                for (label, bytes) in parents {
                    add(s, label.as_bytes(), FH_C_AUTO, bytes);
                }
                let (rc, r, msg) = verify(e, &target, s, flags);
                assert_eq!(rc, FH_OK, "{msg}");
                assert_same(r, &report, vector["id"].as_str().unwrap());
                unsafe { fh_parentlinks_free(r) };
                unsafe { fh_parent_set_free(s) };
                ran += 1;
            }
        }
    }
    unsafe { fh_engine_free(e) };
    assert!(ran >= 8, "only {ran} C3 configurations");
    eprintln!("parent-link ABI parity: {ran} configurations");
}
