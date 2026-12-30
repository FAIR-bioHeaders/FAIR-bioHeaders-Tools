// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Streams.

use super::*;

/// A push stream.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stream_new(
    e: *const fh_engine,
    op: i32,
    c: i32,
    out: *mut *mut fh_stream,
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
            let op =
                operation(op).ok_or((FH_E_INVALID_ARGUMENT, "unknown operation".to_owned()))?;
            let c = container(c).ok_or((FH_E_INVALID_ARGUMENT, "unknown container".to_owned()))?;
            let verifier = engine.engine.stream(op, c);
            let cancel = verifier.cancel_handle();
            *out = Box::into_raw(Box::new(fh_stream {
                tag: TAG_STREAM,
                verifier: Mutex::new(Some(verifier)),
                cancel,
                poisoned: AtomicBool::new(false),
            }));
            Ok(())
        })
    }
}

/// Feed a chunk; `complete` (optional) is set to 1 once Validate may stop.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stream_feed(
    s: *mut fh_stream,
    chunk: *const u8,
    n: usize,
    complete: *mut i32,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            let stream = handle(s, TAG_STREAM, |x| x.tag)
                .map_err(|rc| (rc, "invalid stream handle".to_owned()))?;
            if stream.poisoned.load(Ordering::SeqCst) {
                return Err((
                    FH_E_STATE,
                    "the stream failed internally and cannot be used".into(),
                ));
            }
            let mut guard = stream.verifier.try_lock().map_err(|_| {
                (
                    FH_E_STATE,
                    "the stream is in use by another thread".to_owned(),
                )
            })?;
            let verifier = guard
                .as_mut()
                .ok_or((FH_E_STATE, "the stream is finished".to_owned()))?;
            let data = bytes_in(chunk, n).ok_or((
                FH_E_NULL_ARG,
                "chunk is NULL with nonzero length".to_owned(),
            ))?;
            match verifier.feed(data) {
                Ok(progress) => {
                    if !complete.is_null() {
                        *complete =
                            i32::from(progress == fair_bioheaders_tools::Progress::Complete);
                    }
                    Ok(())
                }
                Err(e) => {
                    if matches!(
                        e,
                        EngineError::Internal { .. } | EngineError::DecoderMemory(_)
                    ) {
                        stream.poisoned.store(true, Ordering::SeqCst);
                    }
                    Err((engine_code(&e), e.to_string()))
                }
            }
        })
    }
}

/// Finish the stream and produce the result (the stream must still be freed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stream_finish(
    s: *mut fh_stream,
    out: *mut *mut fh_result,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if out.is_null() {
                return Err((FH_E_NULL_ARG, "out is NULL".into()));
            }
            *out = ptr::null_mut();
            let stream = handle(s, TAG_STREAM, |x| x.tag)
                .map_err(|rc| (rc, "invalid stream handle".to_owned()))?;
            if stream.poisoned.load(Ordering::SeqCst) {
                return Err((
                    FH_E_STATE,
                    "the stream failed internally and cannot be used".into(),
                ));
            }
            let taken = stream
                .verifier
                .try_lock()
                .map_err(|_| {
                    (
                        FH_E_STATE,
                        "the stream is in use by another thread".to_owned(),
                    )
                })?
                .take();
            let verifier = taken.ok_or((FH_E_STATE, "the stream is finished".to_owned()))?;
            emit(out, verifier.finish())
        })
    }
}

/// Cancel a stream; safe from any thread while another thread feeds it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stream_cancel(s: *mut fh_stream) {
    let _ = plain(|| {
        if !s.is_null() && unsafe { (*s).tag } == TAG_STREAM {
            // Only the shared atomic flag is touched.
            unsafe { (*s).cancel.cancel() };
        }
        FH_OK
    });
}

/// Release a stream (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stream_free(s: *mut fh_stream) {
    let _ = plain(|| {
        if !s.is_null() && unsafe { (*s).tag } == TAG_STREAM {
            let mut owned = unsafe { Box::from_raw(s) };
            mark_dead(&mut owned.tag);
            drop(owned);
        }
        FH_OK
    });
}
