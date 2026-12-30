// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Options.

use super::*;

/// New options (the default `family-1` profile, specification limits).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_options_new(out: *mut *mut fh_options) -> fh_rc {
    plain(|| {
        if out.is_null() {
            return FH_E_NULL_ARG;
        }
        let boxed = Box::new(fh_options {
            tag: TAG_OPTIONS,
            profile: fair_bioheaders_tools::DEFAULT_PROFILE.into(),
            limits: Vec::new(),
            lanes: Vec::new(),
        });
        unsafe { *out = Box::into_raw(boxed) };
        FH_OK
    })
}

/// Release options (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_options_free(o: *mut fh_options) {
    let _ = plain(|| {
        if !o.is_null() && unsafe { (*o).tag } == TAG_OPTIONS {
            mark_dead(unsafe { &mut (*o).tag });
            drop(unsafe { Box::from_raw(o) });
        }
        FH_OK
    });
}

/// Select a profile by id (UTF-8 bytes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_options_set_profile(
    o: *mut fh_options,
    id: *const u8,
    n: usize,
) -> fh_rc {
    plain(|| {
        let options = match unsafe { handle_mut(o, TAG_OPTIONS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(bytes) = (unsafe { bytes_in(id, n) }) else {
            return FH_E_NULL_ARG;
        };
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                options.profile = text.to_owned();
                FH_OK
            }
            Err(_) => FH_E_INVALID_ARGUMENT,
        }
    })
}

unsafe fn set_limit(o: *mut fh_options, kind: i32, value: u64, raise: bool) -> fh_rc {
    plain(|| {
        let options = match unsafe { handle_mut(o, TAG_OPTIONS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(kind) = limit_kind(kind) else {
            return FH_E_INVALID_ARGUMENT;
        };
        options.limits.push((kind, value, raise));
        FH_OK
    })
}

/// Lower (or keep) a limit.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_options_set_limit(
    o: *mut fh_options,
    limit_kind: i32,
    value: u64,
) -> fh_rc {
    unsafe { set_limit(o, limit_kind, value, false) }
}

/// Raise a limit above the specification value (recorded in provenance).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_options_raise_limit(
    o: *mut fh_options,
    limit_kind: i32,
    value: u64,
) -> fh_rc {
    unsafe { set_limit(o, limit_kind, value, true) }
}

/// Open a draft lane by name.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_options_enable_draft_lane(
    o: *mut fh_options,
    lane: *const u8,
    n: usize,
) -> fh_rc {
    plain(|| {
        let options = match unsafe { handle_mut(o, TAG_OPTIONS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(bytes) = (unsafe { bytes_in(lane, n) }) else {
            return FH_E_NULL_ARG;
        };
        match std::str::from_utf8(bytes) {
            Ok(text) => {
                options.lanes.push(text.to_owned());
                FH_OK
            }
            Err(_) => FH_E_INVALID_ARGUMENT,
        }
    })
}
