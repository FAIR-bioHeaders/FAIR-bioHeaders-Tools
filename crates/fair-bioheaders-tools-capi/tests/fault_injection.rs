// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A panic inside the boundary becomes FH_E_INTERNAL and the process
//! continues (Tools#207 section 3). Built only with `fault-injection`.

#![cfg(feature = "fault-injection")]

use fhcore::*;
use std::ptr;

#[test]
fn panic_becomes_internal_and_process_survives() {
    let mut err = ptr::null_mut();
    assert_eq!(unsafe { fh_test_panic(&mut err) }, FH_E_INTERNAL);
    assert_eq!(unsafe { fh_error_code(err) }, FH_E_INTERNAL);
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    assert!(text.contains("fault-injection"), "{text}");
    unsafe { fh_error_free(err) };
    // Still usable afterwards.
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    unsafe { fh_engine_free(e) };
}

// The SeqCol allocation hook (`seqcol::fault::fail_allocation_at_record`)
// is process-wide: while it is set, every digester in this test binary fails
// at that record. Any SeqCol test added here must run one at a time with this
// one (a shared lock, or `--test-threads=1`).
/// Serializes the SeqCol tests here, whose hooks are process-wide.
static SEQCOL_HOOKS: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn seqcol_out_of_memory_is_range_and_engine_survives() {
    let _hooks = SEQCOL_HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    // The collection's allocation fails at the second record, as when
    // memory runs out below the limit: a call failure (FH_E_RANGE), not a
    // verdict about the file, and the engine works afterwards.
    let data = b">a\nACGT\n>b\nACGT\n>c\nACGT\n";
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    fair_bioheaders_tools::seqcol::fault::fail_allocation_at_record(2);
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe { fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err) };
    fair_bioheaders_tools::seqcol::fault::fail_allocation_at_record(0);
    assert_eq!(rc, FH_E_RANGE);
    assert!(r.is_null());
    assert_eq!(unsafe { fh_error_code(err) }, FH_E_RANGE);
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    assert!(
        text.contains("memory ran out computing the sequence collection at record 2"),
        "{text}"
    );
    assert!(text.contains("use a host with more memory"), "{text}");
    // The limit it ran out below is seqcol_memory_bytes (default 2 GiB, ABI 0.7).
    assert!(
        text.contains("below the seqcol_memory_bytes limit of 2147483648 bytes"),
        "{text}"
    );
    unsafe { fh_error_free(err) };
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    assert_eq!(
        unsafe { fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err) },
        FH_OK
    );
    assert_eq!(unsafe { fh_seqcol_status(r) }, FH_SEQCOL_COMPUTED);
    assert_eq!(unsafe { fh_seqcol_count(r) }, 3);
    unsafe { fh_seqcol_free(r) };
    unsafe { fh_engine_free(e) };
}

// The combine output hook (`combine::fault::fail_output_allocation`) is
// process-wide too: while it is set, every in-memory combine in this test
// binary fails. No other test here combines.
#[test]
fn combine_out_of_memory_is_range_and_engine_survives() {
    // The output buffer cannot be allocated, as when memory runs out: a
    // call failure (FH_E_RANGE), not a verdict about the inputs, and the
    // engine works afterwards.
    let meta = b"schema: https://example.org/x.json\nschemaVersion: 1.0\n";
    let seq = b">s\nACGT\n";
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    let combine = |out: &mut *mut fh_written, err: &mut *mut fh_error| unsafe {
        fh_engine_combine_bytes(
            e,
            FH_C_METADATA_YAML,
            meta.as_ptr(),
            meta.len(),
            FH_C_FASTA,
            seq.as_ptr(),
            seq.len(),
            out,
            err,
        )
    };
    fair_bioheaders_tools::combine::fault::fail_output_allocation(true);
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = combine(&mut r, &mut err);
    fair_bioheaders_tools::combine::fault::fail_output_allocation(false);
    assert_eq!(rc, FH_E_RANGE);
    assert!(r.is_null());
    assert_eq!(unsafe { fh_error_code(err) }, FH_E_RANGE);
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    assert!(
        text.contains("memory ran out holding the combined output in memory"),
        "{text}"
    );
    assert!(text.contains("use a host with more memory"), "{text}");
    unsafe { fh_error_free(err) };
    // Afterwards the same call gets past the allocation: a verdict (this
    // record is rejected by validation) rather than a call failure.
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    assert_eq!(combine(&mut r, &mut err), FH_OK);
    assert!(err.is_null());
    assert!(matches!(
        unsafe { fh_written_status(r) },
        FH_WRITTEN_OK | FH_WRITTEN_REJECTED
    ));
    unsafe { fh_written_free(r) };
    unsafe { fh_engine_free(e) };
}

// The whole-input strip's payload hook (`strip::fault::fail_output_allocation`)
// is process-wide too: while it is set, every `fh_engine_strip_bytes` in
// this test binary fails. No other test here strips.
#[test]
fn strip_bytes_out_of_memory_is_range_and_engine_survives() {
    // Spec 017 T013g: the payload buffer cannot be allocated, as when
    // memory runs out: a call failure (FH_E_RANGE) with no result, not a
    // rejection and not an abort, and the engine works afterwards.
    for data in [&b";~schema: x\n>s\nACGT\n"[..], &[0x1f, 0x8b, 0x08][..]] {
        let mut e = ptr::null_mut();
        assert_eq!(
            unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
            FH_OK
        );
        let strip = |out: &mut *mut fh_strip, err: &mut *mut fh_error| unsafe {
            fh_engine_strip_bytes(e, FH_C_AUTO, data.as_ptr(), data.len(), out, err)
        };
        fair_bioheaders_tools::strip::fault::fail_output_allocation(true);
        let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
        let rc = strip(&mut r, &mut err);
        fair_bioheaders_tools::strip::fault::fail_output_allocation(false);
        assert_eq!(rc, FH_E_RANGE);
        assert!(r.is_null());
        assert_eq!(unsafe { fh_error_code(err) }, FH_E_RANGE);
        let (mut p, mut n) = (ptr::null(), 0);
        unsafe { fh_error_message(err, &mut p, &mut n) };
        let text =
            String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
        assert!(
            text.contains("memory ran out holding the stripped payload in memory"),
            "{text}"
        );
        assert!(text.contains("use a host with more memory"), "{text}");
        unsafe { fh_error_free(err) };
        // Afterwards the same call gets past the allocation: stripped, or
        // (the truncated gzip stream) a rejection, a verdict.
        let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
        assert_eq!(strip(&mut r, &mut err), FH_OK);
        assert!(err.is_null());
        assert!(matches!(
            unsafe { fh_strip_status(r) },
            FH_STRIP_STRIPPED | FH_STRIP_REJECTED
        ));
        unsafe { fh_strip_free(r) };
        unsafe { fh_engine_free(e) };
    }
}

// The SeqCol result conversion hook (`test_fail_seqcol_conversion`) is
// process-wide too: both SeqCol tests hold `SEQCOL_HOOKS`.
#[test]
fn seqcol_result_conversion_out_of_memory_is_range() {
    let _hooks = SEQCOL_HOOKS.lock().unwrap_or_else(|e| e.into_inner());
    // Review of #309 (P3): the C result moves the names and identifiers
    // into NUL-terminated buffers fallibly; memory that runs out there is
    // FH_E_RANGE with no result, not an abort.
    let data = b">a\nACGT\n>b\nACGT\n";
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    fhcore::test_fail_seqcol_conversion(true);
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe { fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err) };
    fhcore::test_fail_seqcol_conversion(false);
    assert_eq!(rc, FH_E_RANGE);
    assert!(r.is_null());
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    assert!(
        text.contains("memory ran out holding the sequence collection's 2 records"),
        "{text}"
    );
    unsafe { fh_error_free(err) };
    let (mut r, mut err) = (ptr::null_mut(), ptr::null_mut());
    assert_eq!(
        unsafe { fh_engine_seqcol_bytes(e, data.as_ptr(), data.len(), &mut r, &mut err) },
        FH_OK
    );
    assert_eq!(unsafe { fh_seqcol_count(r) }, 2);
    let (mut p, mut n) = (ptr::null(), 0);
    assert_eq!(unsafe { fh_seqcol_name_at(r, 1, &mut p, &mut n) }, FH_OK);
    assert_eq!(unsafe { std::slice::from_raw_parts(p, n + 1) }, b"b\0");
    unsafe { fh_seqcol_free(r) };
    unsafe { fh_engine_free(e) };
}
