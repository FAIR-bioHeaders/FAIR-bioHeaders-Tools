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
#[test]
fn seqcol_out_of_memory_is_range_and_engine_survives() {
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
