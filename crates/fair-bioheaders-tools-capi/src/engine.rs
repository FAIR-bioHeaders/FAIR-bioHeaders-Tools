// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The engine handle.

use super::*;

/// Build an engine from options (NULL options = defaults).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_new(
    o: *const fh_options,
    out: *mut *mut fh_engine,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if out.is_null() {
                return Err((FH_E_NULL_ARG, "out is NULL".into()));
            }
            *out = ptr::null_mut();
            let mut builder = EngineBuilder::new();
            if !o.is_null() {
                let options = handle(o, TAG_OPTIONS, |x| x.tag)
                    .map_err(|rc| (rc, "invalid options handle".to_owned()))?;
                builder = builder.profile(&options.profile);
                for (kind, value, raise) in &options.limits {
                    builder = if *raise {
                        builder.raise_limit(*kind, *value)
                    } else {
                        builder.limit(*kind, *value)
                    };
                }
                for lane in &options.lanes {
                    builder = builder.draft_lane(lane);
                }
            }
            let engine = builder
                .build()
                .map_err(|e| (engine_code(&e), e.to_string()))?;
            let caps = engine.capabilities();
            let capabilities = [caps.profiles, caps.containers, caps.draft_lanes, caps.rules]
                .into_iter()
                .map(|list| list.iter().map(|s| Bytes::of(s)).collect())
                .collect();
            *out = Box::into_raw(Box::new(fh_engine {
                tag: TAG_ENGINE,
                engine,
                capabilities,
            }));
            Ok(())
        })
    }
}

/// Release an engine (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_free(e: *mut fh_engine) {
    let _ = plain(|| {
        if !e.is_null() && unsafe { (*e).tag } == TAG_ENGINE {
            mark_dead(unsafe { &mut (*e).tag });
            drop(unsafe { Box::from_raw(e) });
        }
        FH_OK
    });
}

/// Number of capability strings of a kind (0 profiles, 1 containers, 2 draft lanes, 3 rules).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_capability_count(
    e: *const fh_engine,
    cap_kind: i32,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let engine = match unsafe { handle(e, TAG_ENGINE, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if n.is_null() {
            return FH_E_NULL_ARG;
        }
        match usize::try_from(cap_kind)
            .ok()
            .and_then(|k| engine.capabilities.get(k))
        {
            Some(list) => {
                unsafe { *n = list.len() };
                FH_OK
            }
            None => FH_E_INVALID_ARGUMENT,
        }
    })
}

/// One capability string (borrowed from the engine).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_capability_at(
    e: *const fh_engine,
    cap_kind: i32,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let engine = match unsafe { handle(e, TAG_ENGINE, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(list) = usize::try_from(cap_kind)
            .ok()
            .and_then(|k| engine.capabilities.get(k))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        match list.get(i) {
            Some(b) => {
                unsafe { b.out(p, n) };
                FH_OK
            }
            None => FH_E_RANGE,
        }
    })
}
