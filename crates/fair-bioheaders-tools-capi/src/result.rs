// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Results: validate and verify.

use super::*;

fn status_code(s: LayerStatus) -> i32 {
    match s {
        LayerStatus::Pass => 0,
        LayerStatus::Fail => 1,
        LayerStatus::NotRun => 2,
        LayerStatus::Unsupported => 3,
        LayerStatus::Limit => 4,
    }
}

fn outcome_code(o: Outcome) -> i32 {
    match o {
        Outcome::Valid => 0,
        Outcome::Invalid => 1,
        Outcome::Unsupported => 2,
        Outcome::Limit => 3,
    }
}

fn project_value(v: &Value) -> fh_value {
    let mut node = fh_value {
        kind: 0,
        boolean: false,
        text: Bytes::default(),
        lexeme: Bytes::default(),
        number: None,
        children: Vec::new(),
        keys: Vec::new(),
    };
    match v {
        Value::Null => node.kind = 0,
        Value::Bool(b) => {
            node.kind = 1;
            node.boolean = *b;
        }
        Value::Number(n) => {
            node.kind = if n.kind() == NumberKind::Int { 2 } else { 3 };
            node.text = Bytes::of(&n.canonical());
            node.lexeme = Bytes::of(n.lexeme());
            node.number = Some(n.clone());
        }
        Value::String(s) => {
            node.kind = 4;
            node.text = Bytes::of(s);
        }
        Value::Array(items) => {
            node.kind = 5;
            node.children = items.iter().map(project_value).collect();
        }
        Value::Object(items) => {
            node.kind = 6;
            node.keys = items.iter().map(|(k, _)| Bytes::of(k)).collect();
            node.children = items.iter().map(|(_, v)| project_value(v)).collect();
        }
    }
    node
}

pub(crate) fn project_diag(d: &Diagnostic) -> Diag {
    let opt = |v: Option<u64>| v.map_or(-1, |x| x as i64);
    Diag {
        code: Bytes::of(d.code),
        rule: d.rule.map(Bytes::of),
        message: Bytes::of(&d.message),
        pointer: d.location.json_pointer.as_deref().map(Bytes::of),
        severity: if d.severity == Severity::Error { 0 } else { 1 },
        layer: d.layer.index() as i64,
        line: opt(d.location.header_line),
        offset: opt(d.location.byte_offset),
        len: opt(d.location.byte_len),
        parent: -1,
    }
}

impl Diag {
    pub(crate) fn text(&self, field: i32) -> Result<Option<&Bytes>, fh_rc> {
        match field {
            0 => Ok(Some(&self.code)),
            1 => Ok(self.rule.as_ref()),
            2 => Ok(Some(&self.message)),
            3 => Ok(self.pointer.as_ref()),
            _ => Err(FH_E_INVALID_ARGUMENT),
        }
    }

    pub(crate) fn int(&self, field: i32) -> Result<i64, fh_rc> {
        match field {
            0 => Ok(self.severity),
            1 => Ok(self.layer),
            2 => Ok(self.line),
            3 => Ok(self.offset),
            4 => Ok(self.len),
            5 => Ok(self.parent),
            _ => Err(FH_E_INVALID_ARGUMENT),
        }
    }
}

/// A path given as OS bytes (UTF-8 on non-Unix hosts).
pub(crate) fn os_path(bytes: &[u8], what: &str) -> Result<std::path::PathBuf, (fh_rc, String)> {
    if bytes.is_empty() || bytes.contains(&0) {
        return Err((
            FH_E_INVALID_ARGUMENT,
            format!("{what} is empty or contains NUL"),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(bytes)))
    }
    #[cfg(not(unix))]
    {
        Ok(std::path::PathBuf::from(
            std::str::from_utf8(bytes)
                .map_err(|_| (FH_E_INVALID_ARGUMENT, format!("{what} is not UTF-8")))?,
        ))
    }
}

pub(crate) fn project(report: Report) -> Result<fh_result, (fh_rc, String)> {
    let layers = Layer::ALL
        .iter()
        .map(|l| {
            let r = report.layer(*l);
            (
                status_code(r.status),
                r.not_run_reason.as_ref().map(|x| Bytes::of(&x.to_string())),
            )
        })
        .collect();
    let selection = report.selection.as_ref().map(|s| {
        [
            Bytes::of(&s.header_type),
            Bytes::of(&s.release),
            Bytes::of(&s.schema_file),
            Bytes::of(&s.schema_sha256),
            Bytes::of(s.rule),
        ]
    });
    let checksum = match &report.checksum {
        Some(c) => [
            c.stated.as_deref().map(Bytes::of),
            c.computed.as_deref().map(Bytes::of),
        ],
        None => [None, None],
    };
    let p = &report.provenance;
    let provenance = [
        Bytes::of(&p.engine_version),
        Bytes::of(&p.abi_version),
        Bytes::of(&p.bundle_id),
        Bytes::of(&p.bundle_manifest_sha256),
        Bytes::of(&p.spec_commit),
        Bytes::of(&p.profile_id),
        Bytes::of(&p.profile_sha256),
        document_bytes(&LimitsView(p), KeyStyle::Snake)?,
    ];
    let diagnostics = report.diagnostics.iter().map(project_diag).collect();
    let metadata = report.metadata.as_ref().map(|m| Box::new(project_value(m)));
    Ok(fh_result {
        tag: TAG_RESULT,
        report,
        layers,
        selection,
        checksum,
        provenance,
        diagnostics,
        metadata,
        json: OnceLock::new(),
        owned: true,
    })
}

pub(crate) unsafe fn emit(
    out: *mut *mut fh_result,
    result: Result<Report, EngineError>,
) -> Result<(), (fh_rc, String)> {
    match result {
        Ok(report) => {
            unsafe { *out = Box::into_raw(Box::new(project(report)?)) };
            Ok(())
        }
        Err(e) => Err((engine_code(&e), e.to_string())),
    }
}

/// One-shot read of a buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_verify_bytes(
    e: *const fh_engine,
    op: i32,
    c: i32,
    data: *const u8,
    n: usize,
    out: *mut *mut fh_result,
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
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            emit(out, engine.engine.verify_bytes(op, c, input))
        })
    }
}

/// One-shot read of a file (path as OS bytes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_verify_file(
    e: *const fh_engine,
    op: i32,
    c: i32,
    path: *const u8,
    n: usize,
    out: *mut *mut fh_result,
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
            let bytes = bytes_in(path, n).ok_or((FH_E_NULL_ARG, "path is NULL".to_owned()))?;
            let path = os_path(bytes, "path")?;
            emit(out, engine.engine.verify_path(op, c, &path))
        })
    }
}

/// The outcome (0 valid, 1 invalid, 2 unsupported, 3 limit; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_outcome(r: *const fh_result) -> i32 {
    plain(|| match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
        Ok(result) => outcome_code(result.report.outcome),
        Err(_) => -1,
    })
}

/// A layer's status and not-run reason (reason empty when absent).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_layer_status(
    r: *const fh_result,
    layer: i32,
    status: *mut i32,
    reason: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if status.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some((s, why)) = usize::try_from(layer)
            .ok()
            .and_then(|l| result.layers.get(l))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe { *status = *s };
        if !reason.is_null() && !n.is_null() {
            static EMPTY: OnceLock<Bytes> = OnceLock::new();
            let empty = EMPTY.get_or_init(|| Bytes::of(""));
            unsafe { why.as_ref().unwrap_or(empty).out(reason, n) };
        }
        FH_OK
    })
}

pub(crate) unsafe fn out_opt(b: Option<&Bytes>, p: *mut *const u8, n: *mut usize) -> fh_rc {
    if p.is_null() || n.is_null() {
        return FH_E_NULL_ARG;
    }
    match b {
        Some(b) => {
            unsafe { b.out(p, n) };
            FH_OK
        }
        None => FH_E_RANGE,
    }
}

/// Selection fields (0 type, 1 release, 2 file, 3 sha256, 4 rule); FH_E_RANGE if none.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_selection(
    r: *const fh_result,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Ok(field) = usize::try_from(field) else {
            return FH_E_INVALID_ARGUMENT;
        };
        if field > 4 {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { out_opt(result.selection.as_ref().map(|s| &s[field]), p, n) }
    })
}

/// Checksum fields (0 stated, 1 computed); FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_checksum(
    r: *const fh_result,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(slot) = usize::try_from(field)
            .ok()
            .and_then(|f| result.checksum.get(f))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe { out_opt(slot.as_ref(), p, n) }
    })
}

/// Whether the checksum matched (-1 not run, 0 no, 1 yes).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_checksum_matches(r: *const fh_result, tri: *mut i32) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if tri.is_null() {
            return FH_E_NULL_ARG;
        }
        let value = match result.report.checksum.as_ref().and_then(|c| c.matches) {
            None => -1,
            Some(false) => 0,
            Some(true) => 1,
        };
        unsafe { *tri = value };
        FH_OK
    })
}

/// Provenance fields (0..7; 7 is the applied limits as JSON).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_provenance(
    r: *const fh_result,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(b) = usize::try_from(field)
            .ok()
            .and_then(|f| result.provenance.get(f))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe { out_opt(Some(b), p, n) }
    })
}

/// Number of diagnostics (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_diagnostic_count(r: *const fh_result) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(result) => result.diagnostics.len(),
            Err(_) => 0,
        }
    }))
    .unwrap_or(0)
}

/// Diagnostic text fields (0 code, 1 rule, 2 message, 3 JSON pointer); FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_diag_text(
    r: *const fh_result,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(d) = result.diagnostics.get(i) else {
            return FH_E_RANGE;
        };
        match d.text(field) {
            Ok(b) => unsafe { out_opt(b, p, n) },
            Err(rc) => rc,
        }
    })
}

/// Diagnostic integer fields (0 severity, 1 layer, 2 line, 3 byte offset, 4 byte length, 5 parent index; -1 absent).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_diag_int(
    r: *const fh_result,
    i: usize,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(d) = result.diagnostics.get(i) else {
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

/// Derived JSON view (logging and differentials only). It is made by the
/// first call: FH_E_RANGE, with `*p` NULL and `*n` 0, when memory for it
/// cannot be had; the call may be made again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_json(
    r: *const fh_result,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_RESULT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe {
            *p = ptr::null();
            *n = 0;
        }
        let json = match result.json.get() {
            Some(json) => json,
            // Not kept when memory runs out: the call may be made again.
            None => match document_bytes(&ReportView(&result.report), KeyStyle::Camel) {
                Ok(json) => result.json.get_or_init(|| json),
                Err((rc, _)) => return rc,
            },
        };
        unsafe { json.out(p, n) };
        FH_OK
    })
}

/// Release a result (NULL is a no-op; so is a result borrowed from an `fh_parentlinks`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_free(r: *mut fh_result) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_RESULT && unsafe { (*r).owned } {
            mark_dead(unsafe { &mut (*r).tag });
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}
