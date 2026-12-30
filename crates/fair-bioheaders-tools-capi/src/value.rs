// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Metadata values.

use super::*;

/// The metadata root (NULL when there is none).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_metadata(
    r: *const fh_result,
    root: *mut *const fh_value,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if root.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe {
            *root = result
                .metadata
                .as_deref()
                .map_or(ptr::null(), |v| v as *const fh_value)
        };
        FH_OK
    })
}

unsafe fn node<'a>(v: *const fh_value) -> Option<&'a fh_value> {
    if v.is_null() {
        None
    } else {
        Some(unsafe { &*v })
    }
}

/// Value kind (0 null, 1 bool, 2 int, 3 decimal, 4 string, 5 array, 6 object; -1 NULL).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_kind(v: *const fh_value) -> i32 {
    plain(|| unsafe { node(v) }.map_or(-1, |n| n.kind))
}

/// A boolean.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_bool(v: *const fh_value, b: *mut i32) -> fh_rc {
    plain(|| {
        let Some(n) = (unsafe { node(v) }) else {
            return FH_E_NULL_ARG;
        };
        if b.is_null() {
            return FH_E_NULL_ARG;
        }
        if n.kind != 1 {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { *b = i32::from(n.boolean) };
        FH_OK
    })
}

/// An integer as `int64_t`; FH_E_RANGE when it does not fit.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_i64(v: *const fh_value, out: *mut i64) -> fh_rc {
    plain(|| {
        let Some(n) = (unsafe { node(v) }) else {
            return FH_E_NULL_ARG;
        };
        if out.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(number) = &n.number else {
            return FH_E_INVALID_ARGUMENT;
        };
        match number.as_i64() {
            Some(x) => {
                unsafe { *out = x };
                FH_OK
            }
            None => FH_E_RANGE,
        }
    })
}

/// The canonical exact decimal text of a number.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_number_text(
    v: *const fh_value,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let Some(node) = (unsafe { node(v) }) else {
            return FH_E_NULL_ARG;
        };
        if node.number.is_none() {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { out_opt(Some(&node.text), p, n) }
    })
}

/// The source text of a number (e.g. `0x1F`, `1.10`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_number_lexeme(
    v: *const fh_value,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let Some(node) = (unsafe { node(v) }) else {
            return FH_E_NULL_ARG;
        };
        if node.number.is_none() {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { out_opt(Some(&node.lexeme), p, n) }
    })
}

/// The nearest double and whether it is exact.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_f64(v: *const fh_value, out: *mut f64, exact: *mut i32) -> fh_rc {
    plain(|| {
        let Some(node) = (unsafe { node(v) }) else {
            return FH_E_NULL_ARG;
        };
        if out.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(number) = &node.number else {
            return FH_E_INVALID_ARGUMENT;
        };
        let (value, is_exact) = number.as_f64();
        unsafe { *out = value };
        if !exact.is_null() {
            unsafe { *exact = i32::from(is_exact) };
        }
        FH_OK
    })
}

/// A string's UTF-8 bytes (may contain U+0000).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_string(
    v: *const fh_value,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let Some(node) = (unsafe { node(v) }) else {
            return FH_E_NULL_ARG;
        };
        if node.kind != 4 {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { out_opt(Some(&node.text), p, n) }
    })
}

/// Number of items (array) or members (object).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_len(v: *const fh_value, n: *mut usize) -> fh_rc {
    plain(|| {
        let Some(node) = (unsafe { node(v) }) else {
            return FH_E_NULL_ARG;
        };
        if n.is_null() {
            return FH_E_NULL_ARG;
        }
        if node.kind != 5 && node.kind != 6 {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { *n = node.children.len() };
        FH_OK
    })
}

/// The i-th item or member value.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_at(
    v: *const fh_value,
    i: usize,
    child: *mut *const fh_value,
) -> fh_rc {
    plain(|| {
        let Some(node) = (unsafe { node(v) }) else {
            return FH_E_NULL_ARG;
        };
        if child.is_null() {
            return FH_E_NULL_ARG;
        }
        match node.children.get(i) {
            Some(c) => {
                unsafe { *child = c as *const fh_value };
                FH_OK
            }
            None => FH_E_RANGE,
        }
    })
}

/// The i-th member key of an object (source order).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_value_key_at(
    v: *const fh_value,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let Some(node) = (unsafe { node(v) }) else {
            return FH_E_NULL_ARG;
        };
        if node.kind != 6 {
            return FH_E_INVALID_ARGUMENT;
        }
        match node.keys.get(i) {
            Some(k) => unsafe { out_opt(Some(k), p, n) },
            None => FH_E_RANGE,
        }
    })
}
