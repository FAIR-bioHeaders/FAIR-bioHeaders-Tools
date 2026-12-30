// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The FHGM model checks (ABI 0.5).

use super::*;

/// FHGM flag (ABI 0.5): open the lane (the reference's
/// `BIOHEADERS_EXPERIMENTAL_FHGM`). Without it the lane refuses
/// (FH_FHGM_LANE).
pub const FH_FHGM_ENABLED: u32 = 1;
/// FHGM contracts (ABI 0.5): the published native contract 0.1, or the
/// historical owning V7 snapshot (the reference's
/// `BIOHEADERS_FHGM_CONTRACT=draft`).
pub const FH_FHGM_NATIVE: i32 = 0;
pub const FH_FHGM_DRAFT: i32 = 1;
/// FHGM status (ABI 0.5): a layered report.
pub const FH_FHGM_REPORT: i32 = 0;
/// The lane cannot report at all (`FHGMLaneError`: closed gate, pinned
/// bytes drifted): `fh_fhgm_message`.
pub const FH_FHGM_LANE: i32 = 1;
/// The reference raises reading the carrier or a predecessor
/// (`ValueError`, `UnicodeDecodeError` or a PyYAML class):
/// `fh_fhgm_raised`.
pub const FH_FHGM_RAISED: i32 = 2;
/// An engine limit was reached (the reference has none): one diagnostic.
pub const FH_FHGM_LIMIT: i32 = 3;
/// Layer and rule verdicts (ABI 0.5): `pass`, `reject`, `not-run`.
pub const FH_FHGM_PASS: i32 = 0;
pub const FH_FHGM_REJECT: i32 = 1;
pub const FH_FHGM_NOT_RUN: i32 = 2;
/// Checksum verdicts (ABI 0.5): `verify`, `stale`, `not-run`.
pub const FH_FHGM_VERIFY: i32 = 0;
pub const FH_FHGM_STALE: i32 = 1;
pub const FH_FHGM_CHECKSUM_NOT_RUN: i32 = 2;
/// Layers for `fh_fhgm_layer` (ABI 0.5): the model verdict, the released
/// FHGFF3 header, the GFF3 feature layer (always not run) and the file
/// checksum (FH_FHGM_VERIFY..).
pub const FH_FHGM_MODEL: i32 = 0;
pub const FH_FHGM_HEADER: i32 = 1;
pub const FH_FHGM_FEATURE: i32 = 2;
pub const FH_FHGM_CHECKSUM: i32 = 3;
/// Text fields for `fh_fhgm_text` (ABI 0.5). LABEL, CONTRACT (the selected
/// contract's identity, compact JSON, keys in the reference's order),
/// FEATURE_REASON and TEXT (the report block, `lines()` joined by LF) are
/// always present; RULE, REASON, BASE, BASE_SHA256 and DISCLOSURE may be
/// absent (FH_E_RANGE).
pub const FH_FHGM_LABEL: i32 = 0;
pub const FH_FHGM_CONTRACT: i32 = 1;
pub const FH_FHGM_FEATURE_REASON: i32 = 2;
pub const FH_FHGM_RULE: i32 = 3;
pub const FH_FHGM_REASON: i32 = 4;
pub const FH_FHGM_BASE: i32 = 5;
pub const FH_FHGM_BASE_SHA256: i32 = 6;
pub const FH_FHGM_DISCLOSURE: i32 = 7;
pub const FH_FHGM_TEXT: i32 = 8;
/// Pointer fields for `fh_fhgm_pointer` (ABI 0.5).
pub const FH_FHGM_POINTER_MODEL_ID: i32 = 0;
pub const FH_FHGM_POINTER_VERDICT: i32 = 1;
pub const FH_FHGM_POINTER_DETAIL: i32 = 2;
/// For `fh_fhgm_rule_*`: the carrier's own rules rather than supplied
/// snapshot 0, 1, ... (ABI 0.5).
pub const FH_FHGM_CARRIER: i64 = -1;

/// One rule's evidence, projected.
struct FhgmRule {
    name: Bytes,
    status: i32,
    reason: Bytes,
}

/// One supplied snapshot, projected.
struct FhgmSnapshot {
    subject: Bytes,
    rules: Vec<FhgmRule>,
}

/// An FHGM run (ABI 0.5; `Engine::fhgm_check_models`).
pub struct fh_fhgm {
    tag: u64,
    status: i32,
    layers: [i32; 4],
    texts: [Option<Bytes>; 9],
    records: Option<u64>,
    history: u64,
    rules: Vec<FhgmRule>,
    snapshots: Vec<FhgmSnapshot>,
    pointers: Vec<[Bytes; 3]>,
    warnings: Vec<Bytes>,
    inexact: Vec<Bytes>,
    divergences: Vec<Bytes>,
    message: Option<Bytes>,
    raised: Option<[Bytes; 2]>,
    raised_exact: bool,
    diagnostic: Option<Diag>,
}

fn fhgm_verdict(v: FhgmVerdict) -> i32 {
    match v {
        FhgmVerdict::Pass => FH_FHGM_PASS,
        FhgmVerdict::Reject => FH_FHGM_REJECT,
        FhgmVerdict::NotRun => FH_FHGM_NOT_RUN,
    }
}

fn fhgm_rules(
    rules: &std::collections::BTreeMap<String, fair_bioheaders_tools::fhgm::RuleEvidence>,
) -> Vec<FhgmRule> {
    rules
        .iter()
        .map(|(name, evidence)| FhgmRule {
            name: Bytes::of(name),
            status: fhgm_verdict(evidence.status),
            reason: Bytes::of(&evidence.reason),
        })
        .collect()
}

fn fhgm_out(result: Result<FhgmReport, FhgmError>) -> Result<fh_fhgm, (fh_rc, String)> {
    let mut out = fh_fhgm {
        tag: TAG_FHGM,
        status: FH_FHGM_REPORT,
        layers: [
            FH_FHGM_NOT_RUN,
            FH_FHGM_NOT_RUN,
            FH_FHGM_NOT_RUN,
            FH_FHGM_CHECKSUM_NOT_RUN,
        ],
        texts: Default::default(),
        records: None,
        history: 0,
        rules: Vec::new(),
        snapshots: Vec::new(),
        pointers: Vec::new(),
        warnings: Vec::new(),
        inexact: Vec::new(),
        divergences: Vec::new(),
        message: None,
        raised: None,
        raised_exact: false,
        diagnostic: None,
    };
    match result {
        Ok(r) => {
            out.layers = [
                fhgm_verdict(r.model),
                fhgm_verdict(r.header),
                fhgm_verdict(r.feature),
                match r.checksum {
                    FhgmChecksumVerdict::Verify => FH_FHGM_VERIFY,
                    FhgmChecksumVerdict::Stale => FH_FHGM_STALE,
                    FhgmChecksumVerdict::NotRun => FH_FHGM_CHECKSUM_NOT_RUN,
                },
            ];
            let opt = |s: &Option<String>| s.as_deref().map(Bytes::of);
            out.texts = [
                Some(Bytes::of(&r.label)),
                Some(Bytes::of(&r.contract.to_string())),
                Some(Bytes::of(&r.feature_reason)),
                opt(&r.rule),
                opt(&r.reason),
                opt(&r.base),
                opt(&r.base_sha256),
                opt(&r.disclosure),
                Some(Bytes::of(&r.text())),
            ];
            out.records = r.records.map(|n| n as u64);
            out.history = r.history as u64;
            out.rules = fhgm_rules(&r.rules);
            out.snapshots = r
                .snapshots
                .iter()
                .map(|s| FhgmSnapshot {
                    subject: Bytes::of(&s.subject),
                    rules: fhgm_rules(&s.rules),
                })
                .collect();
            out.pointers = r
                .pointers
                .iter()
                .map(|p| {
                    [
                        Bytes::of(&p.model_id),
                        Bytes::of(&p.verdict),
                        Bytes::of(&p.detail),
                    ]
                })
                .collect();
            out.warnings = r.warnings.iter().map(|w| Bytes::of(w)).collect();
            out.inexact = r.inexact.iter().map(|w| Bytes::of(w)).collect();
            out.divergences = r.divergences.iter().map(|w| Bytes::of(w)).collect();
        }
        Err(FhgmError::Lane(message)) => {
            out.status = FH_FHGM_LANE;
            out.message = Some(Bytes::of(&message));
        }
        Err(FhgmError::Raised {
            python_type,
            message,
            message_exact,
            divergences,
        }) => {
            out.status = FH_FHGM_RAISED;
            out.raised = Some([Bytes::of(&python_type), Bytes::of(&message)]);
            out.raised_exact = message_exact;
            out.divergences = divergences.iter().map(|d| Bytes::of(d)).collect();
        }
        Err(FhgmError::Limit(d)) => {
            out.status = FH_FHGM_LIMIT;
            out.diagnostic = Some(project_diag(&d));
        }
        Err(FhgmError::Engine(e)) => return Err(engine_failure(e)),
    }
    Ok(out)
}

/// Run the selected FHGM model checks over one carrier's exact bytes (ABI
/// 0.5; `Engine::fhgm_check_models`), as Tools-Python
/// `bioheaders.fhgm.check_models(data, predecessors)` does with the lane
/// opened by FH_FHGM_ENABLED in `flags` and `contract` FH_FHGM_NATIVE or
/// FH_FHGM_DRAFT. `data` is the carrier as the reference's library receives
/// it (already decompressed). `pred` and `pred_n` are `pred_count` prior
/// snapshots (both may be NULL when `pred_count` is 0), the only history a
/// K6 pointer may resolve against. Every input is borrowed for the call and
/// held in memory by the caller; the engine also indexes the carrier's and
/// each predecessor's feature rows (K4).
///
/// A report (with model-rule rejections inside it), a lane refusal
/// (FH_FHGM_LANE), a reference raise (FH_FHGM_RAISED) and an engine limit
/// (FH_FHGM_LIMIT) are FH_OK. A caller that must behave as the reference
/// trusts a report only when `fh_fhgm_inexact_count` and
/// `fh_fhgm_divergence_count` are both 0, and a raise only when its text is
/// exact and `fh_fhgm_divergence_count` is 0. The one exception is
/// `unicode-repr`, which a caller may ignore when its Python's
/// `unicodedata.unidata_version` equals `fh_py_unicode_version`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_fhgm_check_models(
    e: *const fh_engine,
    data: *const u8,
    n: usize,
    pred: *const *const u8,
    pred_n: *const usize,
    pred_count: usize,
    contract: i32,
    flags: u32,
    out: *mut *mut fh_fhgm,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = engine_of(e)?;
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            if flags & !FH_FHGM_ENABLED != 0 {
                return Err((FH_E_INVALID_ARGUMENT, format!("unknown flags {flags:#x}")));
            }
            let contract = match contract {
                FH_FHGM_NATIVE => FhgmContract::Native,
                FH_FHGM_DRAFT => FhgmContract::Draft,
                _ => {
                    return Err((
                        FH_E_INVALID_ARGUMENT,
                        "contract must be FH_FHGM_NATIVE or FH_FHGM_DRAFT".to_owned(),
                    ));
                }
            };
            let mut prior: Vec<&[u8]> = Vec::with_capacity(pred_count.min(1 << 16));
            if pred_count > 0 {
                if pred.is_null() || pred_n.is_null() {
                    return Err((
                        FH_E_NULL_ARG,
                        "pred or pred_n is NULL with a nonzero pred_count".to_owned(),
                    ));
                }
                let pointers = std::slice::from_raw_parts(pred, pred_count);
                let lengths = std::slice::from_raw_parts(pred_n, pred_count);
                for (i, (&p, &len)) in pointers.iter().zip(lengths).enumerate() {
                    prior.push(bytes_in(p, len).ok_or((
                        FH_E_NULL_ARG,
                        format!("predecessor {i} is NULL with nonzero length"),
                    ))?);
                }
            }
            let options = FhgmOptions {
                enabled: flags & FH_FHGM_ENABLED != 0,
                contract,
            };
            let result = fhgm_out(engine.engine.fhgm_check_models(input, &prior, options))?;
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

fn fhgm_of<'a>(r: *const fh_fhgm) -> Result<&'a fh_fhgm, fh_rc> {
    unsafe { handle(r, TAG_FHGM, |x| x.tag) }
}

fn fhgm_report<'a>(r: *const fh_fhgm) -> Result<&'a fh_fhgm, fh_rc> {
    let x = fhgm_of(r)?;
    if x.status != FH_FHGM_REPORT {
        return Err(FH_E_RANGE);
    }
    Ok(x)
}

/// The status (FH_FHGM_REPORT, _LANE, _RAISED, _LIMIT; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_status(r: *const fh_fhgm) -> i32 {
    plain(|| fhgm_of(r).map_or(-1, |x| x.status))
}

/// A layer verdict (FH_FHGM_MODEL, _HEADER, _FEATURE: FH_FHGM_PASS..;
/// FH_FHGM_CHECKSUM: FH_FHGM_VERIFY..). FH_E_RANGE unless FH_FHGM_REPORT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_layer(r: *const fh_fhgm, layer: i32, v: *mut i32) -> fh_rc {
    plain(|| {
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let x = match fhgm_report(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        match usize::try_from(layer).ok().and_then(|i| x.layers.get(i)) {
            Some(value) => {
                unsafe { *v = *value };
                FH_OK
            }
            None => FH_E_INVALID_ARGUMENT,
        }
    })
}

/// A text field (FH_FHGM_LABEL..FH_FHGM_TEXT; borrowed). FH_E_RANGE when
/// absent or unless FH_FHGM_REPORT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_text(
    r: *const fh_fhgm,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match fhgm_report(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        match usize::try_from(field).ok().and_then(|i| x.texts.get(i)) {
            Some(text) => unsafe { out_opt(text.as_ref(), p, n) },
            None => FH_E_INVALID_ARGUMENT,
        }
    })
}

/// The number of declared records; FH_E_RANGE when the array was not read
/// or unless FH_FHGM_REPORT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_records(r: *const fh_fhgm, v: *mut u64) -> fh_rc {
    plain(|| {
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        match fhgm_report(r) {
            Ok(x) => match x.records {
                Some(records) => {
                    unsafe { *v = records };
                    FH_OK
                }
                None => FH_E_RANGE,
            },
            Err(rc) => rc,
        }
    })
}

/// The number of predecessor snapshots that established history.
/// FH_E_RANGE unless FH_FHGM_REPORT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_history(r: *const fh_fhgm, v: *mut u64) -> fh_rc {
    plain(|| {
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        match fhgm_report(r) {
            Ok(x) => {
                unsafe { *v = x.history };
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// Number of supplied predecessor snapshots with evidence (0 unless
/// FH_FHGM_REPORT).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_snapshot_count(r: *const fh_fhgm) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        fhgm_report(r).map_or(0, |x| x.snapshots.len())
    }))
    .unwrap_or(0)
}

/// Snapshot `s`'s subject (borrowed; `supplied predecessor`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_snapshot_subject(
    r: *const fh_fhgm,
    s: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match fhgm_report(r) {
        Ok(x) => unsafe { out_opt(x.snapshots.get(s).map(|s| &s.subject), p, n) },
        Err(rc) => rc,
    })
}

fn fhgm_rules_of(x: &fh_fhgm, snapshot: i64) -> Option<&[FhgmRule]> {
    if snapshot == FH_FHGM_CARRIER {
        return Some(&x.rules);
    }
    let s = usize::try_from(snapshot).ok()?;
    x.snapshots.get(s).map(|s| s.rules.as_slice())
}

/// Number of rules with evidence (K1..K6, in that order) for the carrier
/// (`snapshot` FH_FHGM_CARRIER) or supplied snapshot `snapshot` (0 when out
/// of range or unless FH_FHGM_REPORT).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_rule_count(r: *const fh_fhgm, snapshot: i64) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        fhgm_report(r)
            .ok()
            .and_then(|x| fhgm_rules_of(x, snapshot))
            .map_or(0, <[FhgmRule]>::len)
    }))
    .unwrap_or(0)
}

/// Rule `i` of the carrier or a snapshot: its name (`K1`..), its status
/// (FH_FHGM_PASS..) and its reason (both texts borrowed; `name`/`name_n`
/// may be NULL to skip the name). FH_E_RANGE when out of range or unless
/// FH_FHGM_REPORT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_rule_at(
    r: *const fh_fhgm,
    snapshot: i64,
    i: usize,
    name: *mut *const u8,
    name_n: *mut usize,
    status: *mut i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        if status.is_null() || p.is_null() || n.is_null() || name.is_null() != name_n.is_null() {
            return FH_E_NULL_ARG;
        }
        let x = match fhgm_report(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(rule) = fhgm_rules_of(x, snapshot).and_then(|rules| rules.get(i)) else {
            return FH_E_RANGE;
        };
        unsafe {
            if !name.is_null() {
                rule.name.out(name, name_n);
            }
            *status = rule.status;
            rule.reason.out(p, n);
        }
        FH_OK
    })
}

/// Number of revision pointer verdicts (K6; 0 unless FH_FHGM_REPORT).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_pointer_count(r: *const fh_fhgm) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        fhgm_report(r).map_or(0, |x| x.pointers.len())
    }))
    .unwrap_or(0)
}

/// A pointer field (FH_FHGM_POINTER_MODEL_ID, _VERDICT `resolvable` or
/// `unresolvable`, _DETAIL; borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_pointer(
    r: *const fh_fhgm,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match fhgm_report(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(pointer) = x.pointers.get(i) else {
            return FH_E_RANGE;
        };
        match usize::try_from(field).ok().and_then(|f| pointer.get(f)) {
            Some(text) => unsafe { out_opt(Some(text), p, n) },
            None => FH_E_INVALID_ARGUMENT,
        }
    })
}

// Written out, not generated by a macro: cbindgen does not expand macros,
// and every export must have its prototype in fhcore.h.

/// Number of warnings the reference emits (`FHGMDraftWarning`: the historical replay's provenance) (0 unless FH_FHGM_REPORT).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_warning_count(r: *const fh_fhgm) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        fhgm_report(r).map_or(0, |x| x.warnings.len())
    }))
    .unwrap_or(0)
}

/// One of the warnings the reference emits (`FHGMDraftWarning`: the historical replay's provenance) (borrowed); FH_E_RANGE past the count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_warning_at(
    r: *const fh_fhgm,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match fhgm_report(r) {
        Ok(x) => unsafe { out_opt(x.warnings.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// Number of fields whose text is the engine's own, not the reference's (`reason`) (0 unless FH_FHGM_REPORT).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_inexact_count(r: *const fh_fhgm) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        fhgm_report(r).map_or(0, |x| x.inexact.len())
    }))
    .unwrap_or(0)
}

/// One of the fields whose text is the engine's own, not the reference's (`reason`) (borrowed); FH_E_RANGE past the count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_inexact_at(
    r: *const fh_fhgm,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match fhgm_report(r) {
        Ok(x) => unsafe { out_opt(x.inexact.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// Number of pinned divergences the run touched (`ecma-whitespace`,
/// `ecma-line-terminator`, `unicode`, `unicode-repr`), where the reference's
/// result may differ: for FH_FHGM_REPORT, and for FH_FHGM_RAISED (touched
/// before the raise; the reference may then report instead). 0 otherwise.
/// A caller that must behave as the reference trusts a result only when
/// this is 0, except that `unicode-repr` may be ignored by a caller whose
/// Python's `unicodedata.unidata_version` is `fh_py_unicode_version`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_divergence_count(r: *const fh_fhgm) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        fhgm_of(r).map_or(0, |x| x.divergences.len())
    }))
    .unwrap_or(0)
}

/// One of the pinned divergences (borrowed); FH_E_RANGE past the count.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_divergence_at(
    r: *const fh_fhgm,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match fhgm_of(r) {
        Ok(x) => unsafe { out_opt(x.divergences.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// The Unicode version of the engine's Python `repr` printability table
/// (CPython 3.13's `unicodedata.unidata_version`, "15.1.0"; static,
/// NUL-terminated). See `fh_fhgm_divergence_count` for `unicode-repr`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_py_unicode_version(p: *mut *const u8, n: *mut usize) -> fh_rc {
    static PY_UNICODE: OnceLock<Bytes> = OnceLock::new();
    plain(|| {
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe {
            PY_UNICODE
                .get_or_init(|| Bytes::of(fair_bioheaders_tools::yaml::PY_UNICODE_VERSION))
                .out(p, n)
        };
        FH_OK
    })
}

/// This engine's copy of an FHGM lane (ABI 0.5; static, NUL-terminated
/// JSON text): `{"contract", "entry", "sha256"}`, the bundled registry entry
/// of `contract` (FH_FHGM_NATIVE or FH_FHGM_DRAFT) verbatim and the SHA-256
/// of the bytes this build carries for every file it names (null for one it
/// does not carry). A caller with its own copy compares the parsed values
/// before trusting the engine's verdicts: any difference (a changed or extra
/// base row, a changed transport overlay) means the engine may judge
/// otherwise. FH_E_INVALID_ARGUMENT for another contract.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_bundle(contract: i32, p: *mut *const u8, n: *mut usize) -> fh_rc {
    static BUNDLE: OnceLock<[Bytes; 2]> = OnceLock::new();
    plain(|| {
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let texts = BUNDLE.get_or_init(|| {
            [FhgmContract::Native, FhgmContract::Draft]
                .map(|c| Bytes::of(fair_bioheaders_tools::fhgm_bundle_json(c)))
        });
        let text = match contract {
            FH_FHGM_NATIVE => &texts[0],
            FH_FHGM_DRAFT => &texts[1],
            _ => return FH_E_INVALID_ARGUMENT,
        };
        unsafe { text.out(p, n) };
        FH_OK
    })
}

/// The lane refusal's text (the reference's `FHGMLaneError`; borrowed);
/// FH_E_RANGE unless FH_FHGM_LANE.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_message(
    r: *const fh_fhgm,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match fhgm_of(r) {
        Ok(x) => unsafe { out_opt(x.message.as_ref(), p, n) },
        Err(rc) => rc,
    })
}

/// What the reference raises (FH_HR_RAISED_TYPE, FH_HR_RAISED_MESSAGE) and
/// whether the text is exactly the reference's (`exact`; may be NULL).
/// FH_E_RANGE unless FH_FHGM_RAISED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_raised(
    r: *const fh_fhgm,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
    exact: *mut i32,
) -> fh_rc {
    plain(|| {
        let x = match fhgm_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(raised) = x.raised.as_ref() else {
            return FH_E_RANGE;
        };
        let Some(text) = usize::try_from(field).ok().and_then(|i| raised.get(i)) else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe {
            if !exact.is_null() {
                *exact = i32::from(x.raised_exact);
            }
            text.out(p, n);
        }
        FH_OK
    })
}

/// The limit diagnostic's text fields; FH_E_RANGE unless FH_FHGM_LIMIT or
/// absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_diag_text(
    r: *const fh_fhgm,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match fhgm_of(r) {
        Ok(x) => diag_text_of(x.diagnostic.as_ref(), field, p, n),
        Err(rc) => rc,
    })
}

/// The limit diagnostic's integer fields (-1 absent); FH_E_RANGE unless
/// FH_FHGM_LIMIT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_diag_int(r: *const fh_fhgm, field: i32, v: *mut i64) -> fh_rc {
    plain(|| match fhgm_of(r) {
        Ok(x) => diag_int_of(x.diagnostic.as_ref(), field, v),
        Err(rc) => rc,
    })
}

/// Release an FHGM result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_free(r: *mut fh_fhgm) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_FHGM {
            mark_dead(unsafe { &mut (*r).tag });
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}
