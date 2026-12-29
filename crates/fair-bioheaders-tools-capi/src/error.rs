// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Errors.

use super::*;

/// An error's return code (-1 for NULL).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_error_code(e: *const fh_error) -> i32 {
    plain(|| match unsafe { handle(e, TAG_ERROR, |x| x.tag) } {
        Ok(error) => error.code,
        Err(_) => -1,
    })
}

/// An error's message (UTF-8).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_error_message(
    e: *const fh_error,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let error = match unsafe { handle(e, TAG_ERROR, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(Some(&error.message), p, n) }
    })
}

/// Release an error (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_error_free(e: *mut fh_error) {
    let _ = plain(|| {
        if !e.is_null() && unsafe { (*e).tag } == TAG_ERROR {
            mark_dead(unsafe { &mut (*e).tag });
            drop(unsafe { Box::from_raw(e) });
        }
        FH_OK
    });
}

/// Test-only: panic inside the boundary (never in release artifacts).
#[cfg(feature = "fault-injection")]
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_test_panic(err: *mut *mut fh_error) -> fh_rc {
    unsafe {
        guarded(err, || {
            panic!("fault-injection: deliberate panic inside the C ABI")
        })
    }
}
