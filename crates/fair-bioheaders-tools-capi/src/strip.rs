// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Strip (ABI 0.2).

use super::*;

/// A strip result (ABI 0.2). A framing rejection is a verdict: status
/// `FH_STRIP_REJECTED` with one diagnostic.
pub struct fh_strip {
    tag: u64,
    status: i32,
    payload: Option<Bytes>,
    counts: [Option<u64>; 4],
    diagnostic: Option<Diag>,
}

/// `streamed` is false when nothing reaches the caller until success (the
/// in-memory variant): its rejection then reports 0 written bytes.
fn strip_result(
    result: Result<(Option<Vec<u8>>, StripSummary), StripError>,
    streamed: bool,
) -> Result<fh_strip, (fh_rc, String)> {
    match result {
        Ok((payload, summary)) => Ok(fh_strip {
            tag: TAG_STRIP,
            status: FH_STRIP_STRIPPED,
            payload: payload.map(|p| Bytes::new(&p)),
            counts: [
                Some(summary.header_lines),
                Some(summary.header_bytes),
                Some(summary.payload_bytes),
                Some(summary.payload_bytes),
            ],
            diagnostic: None,
        }),
        Err(StripError::Framing {
            diagnostic,
            written_bytes,
        }) => Ok(fh_strip {
            tag: TAG_STRIP,
            status: FH_STRIP_REJECTED,
            payload: None,
            counts: [
                None,
                None,
                None,
                Some(if streamed { written_bytes } else { 0 }),
            ],
            diagnostic: Some(project_diag(&diagnostic)),
        }),
        Err(StripError::Engine(e)) => Err((engine_code(&e), e.to_string())),
    }
}

/// Strip the header block from a buffer, all-or-nothing (ABI 0.2). The input
/// may be gzip/BGZF; the payload is plain. A framing rejection is FH_OK with
/// status FH_STRIP_REJECTED and no payload; a metadata container is
/// FH_E_INVALID_ARGUMENT. Memory that runs out holding the payload is
/// FH_E_RANGE (a call failure, not a verdict), not an abort.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_strip_bytes(
    e: *const fh_engine,
    c: i32,
    data: *const u8,
    n: usize,
    out: *mut *mut fh_strip,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if out.is_null() {
                return Err((FH_E_NULL_ARG, "out is NULL".into()));
            }
            *out = ptr::null_mut();
            let engine = handle(e, TAG_ENGINE, |x| x.tag)
                .map_err(|rc| (rc, "invalid engine handle".to_owned()))?;
            let c = container(c).ok_or((FH_E_INVALID_ARGUMENT, "unknown container".to_owned()))?;
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let result = match engine.engine.try_strip_bytes(c, input) {
                Ok((payload, summary)) => Ok((Some(payload), summary)),
                Err(StripBytesError::Strip(e)) => Err(e),
                Err(StripBytesError::OutOfMemory(m)) => return Err((FH_E_RANGE, m)),
            };
            *out = Box::into_raw(Box::new(strip_result(result, false)?));
            Ok(())
        })
    }
}

/// Strip a file into another file, streaming and all-or-nothing (ABI 0.2;
/// paths as OS bytes; the payload is plain). A symbolic-link output (even
/// dangling) is followed and its target written; the link is kept. The
/// payload goes to a temporary file in the target's directory (which must be
/// writable) that replaces it only on success, keeping its permissions but
/// not its owner; other hard links keep the old content. On a framing
/// rejection (status FH_STRIP_REJECTED, FH_STRIP_WRITTEN_BYTES 0) or a call
/// error, no partial or stray file is left and an existing output is
/// untouched. Written in place, NOT all-or-nothing (a rejection counts the
/// bytes written): a non-regular output (device, FIFO; a FIFO with no reader
/// blocks), an existing output whose directory is not writable, and (Unix) a
/// descriptor path for standard output or error (/dev/stdout, /dev/stderr,
/// /dev/fd/1|2, /proc/self/fd/1|2), written through a duplicate of the
/// descriptor even when it is a redirected regular file (at its position, so
/// `>` and `>>` keep earlier output). A descriptor path for any other number
/// that is a regular file is FH_E_INVALID_ARGUMENT (a reopened descriptor
/// would not advance the caller's position); one that is a pipe or device
/// is a non-regular output.
/// FH_E_INVALID_ARGUMENT, before anything is created: an output that is the
/// input itself (same path, hard or symbolic link), a directory input, a
/// metadata container.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_strip_file(
    e: *const fh_engine,
    c: i32,
    in_path: *const u8,
    in_n: usize,
    out_path: *const u8,
    out_n: usize,
    out: *mut *mut fh_strip,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if out.is_null() {
                return Err((FH_E_NULL_ARG, "out is NULL".into()));
            }
            *out = ptr::null_mut();
            let engine = handle(e, TAG_ENGINE, |x| x.tag)
                .map_err(|rc| (rc, "invalid engine handle".to_owned()))?;
            let c = container(c).ok_or((FH_E_INVALID_ARGUMENT, "unknown container".to_owned()))?;
            let source = os_path(
                bytes_in(in_path, in_n).ok_or((FH_E_NULL_ARG, "in_path is NULL".to_owned()))?,
                "in_path",
            )?;
            let target = os_path(
                bytes_in(out_path, out_n).ok_or((FH_E_NULL_ARG, "out_path is NULL".to_owned()))?,
                "out_path",
            )?;
            let result = engine
                .engine
                .strip_path(c, &source, &target)
                .map(|summary| (None, summary));
            *out = Box::into_raw(Box::new(strip_result(result, true)?));
            Ok(())
        })
    }
}

/// The strip status (0 stripped, 1 rejected; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_strip_status(r: *const fh_strip) -> i32 {
    plain(|| match unsafe { handle(r, TAG_STRIP, |x| x.tag) } {
        Ok(result) => result.status,
        Err(_) => -1,
    })
}

/// The stripped payload (borrowed); FH_E_RANGE when rejected or written to a file.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_strip_payload(
    r: *const fh_strip,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STRIP, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(result.payload.as_ref(), p, n) }
    })
}

/// A strip counter (0 header lines, 1 header bytes, 2 payload bytes, 3 written bytes); FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_strip_count(r: *const fh_strip, field: i32, v: *mut u64) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STRIP, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(slot) = usize::try_from(field)
            .ok()
            .and_then(|f| result.counts.get(f))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        match slot {
            Some(value) => {
                unsafe { *v = *value };
                FH_OK
            }
            None => FH_E_RANGE,
        }
    })
}

/// The rejection diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER); FH_E_RANGE if stripped or absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_strip_diag_text(
    r: *const fh_strip,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STRIP, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(d) = result.diagnostic.as_ref() else {
            if p.is_null() || n.is_null() {
                return FH_E_NULL_ARG;
            }
            return FH_E_RANGE;
        };
        match d.text(field) {
            Ok(b) => unsafe { out_opt(b, p, n) },
            Err(rc) => rc,
        }
    })
}

/// The rejection diagnostic's integer fields (FH_DIAG_SEVERITY..FH_DIAG_BYTE_LEN; -1 absent); FH_E_RANGE if stripped.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_strip_diag_int(r: *const fh_strip, field: i32, v: *mut i64) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STRIP, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(d) = result.diagnostic.as_ref() else {
            return FH_E_RANGE;
        };
        match d.int(field) {
            Ok(value) => {
                unsafe { *v = value };
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// Release a strip result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_strip_free(r: *mut fh_strip) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_STRIP {
            mark_dead(unsafe { &mut (*r).tag });
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}
