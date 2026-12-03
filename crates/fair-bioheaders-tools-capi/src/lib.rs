// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The C ABI of the FAIR-bioHeaders engine (`libfhcore`, header `fhcore.h`;
//! Tools#207 section 3). Consumers: the Julia (`@ccall`) and Perl
//! (FFI::Platypus) wrappers.
//!
//! Rules: opaque handles, fixed-width integers, `double` and pointers only;
//! every byte string has an explicit length (outputs also carry a trailing NUL
//! that is not counted); outputs are borrowed from the handle that produced
//! them until its release function runs; every release function accepts NULL;
//! a verdict is `FH_OK` with a result; no thread-local error state; every
//! entry point contains panics and returns `FH_E_INTERNAL`.
//!
//! Not contained (documented for every wrapper): `panic = "abort"` builds, a
//! panic while panicking, a panic in `Drop` during unwinding, allocation
//! failure, stack overflow, `abort` inside a dependency, and memory
//! corruption by a host that violates the pointer, length or ownership rules.

#![allow(non_camel_case_types)]
#![allow(clippy::missing_safety_doc)]

use fair_bioheaders_tools::header_report::container_for_name;
use fair_bioheaders_tools::{
    ClaimVerdict, CombineError, Combined, Container, Diagnostic, Engine, EngineBuilder,
    EngineError, GenomeInput, GenomeMatch, HeaderReport, HeaderReportError, Layer, LayerStatus,
    LimitKind, NotCheckedReason, Number, NumberKind, Operation, Outcome, ParentDisposition,
    ParentInput, ParentLinkOptions, ParentLinkReport, ParentLinkStatus, Report, Severity,
    StripError, StripSummary, Value, Verifier, VitalStats, VitalStatsError,
};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// Return codes.
pub type fh_rc = i32;
pub const FH_OK: fh_rc = 0;
pub const FH_E_NULL_ARG: fh_rc = 1;
pub const FH_E_INVALID_HANDLE: fh_rc = 2;
pub const FH_E_INVALID_ARGUMENT: fh_rc = 3;
pub const FH_E_RANGE: fh_rc = 4;
pub const FH_E_STATE: fh_rc = 5;
pub const FH_E_IO: fh_rc = 6;
pub const FH_E_CANCELLED: fh_rc = 7;
pub const FH_E_INCOMPATIBLE: fh_rc = 8;
pub const FH_E_INTERNAL: fh_rc = 9;

/// Operations.
pub const FH_OP_VALIDATE: i32 = 0;
pub const FH_OP_VERIFY: i32 = 1;
/// Containers.
pub const FH_C_AUTO: i32 = 0;
pub const FH_C_FASTA: i32 = 1;
pub const FH_C_FHP_FASTA: i32 = 2;
pub const FH_C_GFA: i32 = 3;
pub const FH_C_GFF3: i32 = 4;
pub const FH_C_METADATA_YAML: i32 = 5;
pub const FH_C_METADATA_JSON: i32 = 6;
/// Outcomes.
pub const FH_OUTCOME_VALID: i32 = 0;
pub const FH_OUTCOME_INVALID: i32 = 1;
pub const FH_OUTCOME_UNSUPPORTED: i32 = 2;
pub const FH_OUTCOME_LIMIT: i32 = 3;
/// Layers.
pub const FH_LAYER_FRAMING: i32 = 0;
pub const FH_LAYER_YAML: i32 = 1;
pub const FH_LAYER_SELECTION: i32 = 2;
pub const FH_LAYER_SCHEMA: i32 = 3;
pub const FH_LAYER_FAMILY: i32 = 4;
pub const FH_LAYER_CHECKSUM: i32 = 5;
pub const FH_LAYER_MODEL: i32 = 6;
/// Layer status.
pub const FH_STATUS_PASS: i32 = 0;
pub const FH_STATUS_FAIL: i32 = 1;
pub const FH_STATUS_NOT_RUN: i32 = 2;
pub const FH_STATUS_UNSUPPORTED: i32 = 3;
pub const FH_STATUS_LIMIT: i32 = 4;
/// Limit kinds.
pub const FH_LIMIT_HEADER_BYTES: i32 = 0;
pub const FH_LIMIT_HEADER_LINES: i32 = 1;
pub const FH_LIMIT_YAML_NODES: i32 = 2;
pub const FH_LIMIT_YAML_DEPTH: i32 = 3;
pub const FH_LIMIT_METADATA_BYTES: i32 = 4;
pub const FH_LIMIT_IN_MEMORY_DECOMPRESSED_BYTES: i32 = 5;
pub const FH_LIMIT_SCALAR_BYTES: i32 = 6;
pub const FH_LIMIT_CONSUMER_EXACT_INTEGER_BITS: i32 = 7;
pub const FH_LIMIT_PARENT_LINK_PARENTS: i32 = 8;
pub const FH_LIMIT_PARENT_LINK_LABEL_BYTES: i32 = 9;
/// Selection fields.
pub const FH_SEL_HEADER_TYPE: i32 = 0;
pub const FH_SEL_RELEASE: i32 = 1;
pub const FH_SEL_SCHEMA_FILE: i32 = 2;
pub const FH_SEL_SCHEMA_SHA256: i32 = 3;
pub const FH_SEL_RULE: i32 = 4;
/// Checksum fields.
pub const FH_CK_STATED: i32 = 0;
pub const FH_CK_COMPUTED: i32 = 1;
/// Provenance fields.
pub const FH_PROV_ENGINE_VERSION: i32 = 0;
pub const FH_PROV_ABI_VERSION: i32 = 1;
pub const FH_PROV_BUNDLE_ID: i32 = 2;
pub const FH_PROV_BUNDLE_MANIFEST_SHA256: i32 = 3;
pub const FH_PROV_SPEC_COMMIT: i32 = 4;
pub const FH_PROV_PROFILE_ID: i32 = 5;
pub const FH_PROV_PROFILE_SHA256: i32 = 6;
pub const FH_PROV_LIMITS_APPLIED: i32 = 7;
/// Diagnostic text fields.
pub const FH_DIAG_CODE: i32 = 0;
pub const FH_DIAG_RULE: i32 = 1;
pub const FH_DIAG_MESSAGE: i32 = 2;
pub const FH_DIAG_JSON_POINTER: i32 = 3;
/// Diagnostic integer fields (-1 = absent).
pub const FH_DIAG_SEVERITY: i32 = 0;
pub const FH_DIAG_LAYER: i32 = 1;
pub const FH_DIAG_LINE: i32 = 2;
pub const FH_DIAG_BYTE_OFFSET: i32 = 3;
pub const FH_DIAG_BYTE_LEN: i32 = 4;
/// The parent a parent-link diagnostic is about (ABI 0.2; -1 = absent).
pub const FH_DIAG_PARENT_INDEX: i32 = 5;
/// Value kinds.
pub const FH_VALUE_NULL: i32 = 0;
pub const FH_VALUE_BOOL: i32 = 1;
pub const FH_VALUE_INT: i32 = 2;
pub const FH_VALUE_DECIMAL: i32 = 3;
pub const FH_VALUE_STRING: i32 = 4;
pub const FH_VALUE_ARRAY: i32 = 5;
pub const FH_VALUE_OBJECT: i32 = 6;
/// Capability kinds.
pub const FH_CAP_PROFILES: i32 = 0;
pub const FH_CAP_CONTAINERS: i32 = 1;
pub const FH_CAP_DRAFT_LANES: i32 = 2;
pub const FH_CAP_RULES: i32 = 3;
/// Strip status (ABI 0.2).
pub const FH_STRIP_STRIPPED: i32 = 0;
pub const FH_STRIP_REJECTED: i32 = 1;
/// Strip counters (ABI 0.2).
pub const FH_STRIP_HEADER_LINES: i32 = 0;
pub const FH_STRIP_HEADER_BYTES: i32 = 1;
pub const FH_STRIP_PAYLOAD_BYTES: i32 = 2;
pub const FH_STRIP_WRITTEN_BYTES: i32 = 3;
/// Parent-link aggregate status (ABI 0.2).
pub const FH_PL_PASS: i32 = 0;
pub const FH_PL_FAIL: i32 = 1;
pub const FH_PL_NOT_RUN: i32 = 2;
/// Claim verdicts (ABI 0.2).
pub const FH_CLAIM_CHECKED_PASS: i32 = 0;
pub const FH_CLAIM_CHECKED_FAIL: i32 = 1;
pub const FH_CLAIM_NOT_CHECKED: i32 = 2;
/// Not-checked reasons (ABI 0.2; -1 = not applicable).
pub const FH_NC_NO_SUPPLIED_PARENT_OF_TYPE: i32 = 0;
pub const FH_NC_NO_READABLE_PARENT_OF_TYPE: i32 = 1;
pub const FH_NC_INCOMPLETE_CLAIM: i32 = 2;
/// Parent dispositions (ABI 0.2).
pub const FH_PARENT_RECORDED_MATCH: i32 = 0;
pub const FH_PARENT_NOT_RECORDED: i32 = 1;
pub const FH_PARENT_UNCHECKED: i32 = 2;
pub const FH_PARENT_COMPARED_NO_MATCH: i32 = 3;
/// Claim text fields (ABI 0.2).
pub const FH_CLAIM_HEADER_TYPE: i32 = 0;
pub const FH_CLAIM_CHECKSUM: i32 = 1;
pub const FH_CLAIM_RELATIONSHIP: i32 = 2;
/// Unchecked-parent text fields (ABI 0.2).
pub const FH_PARENT_CODE: i32 = 0;
pub const FH_PARENT_MESSAGE: i32 = 1;
/// Parent-link flags (ABI 0.2).
pub const FH_PL_REQUIRE_ALL: u32 = 1;

const TAG_OPTIONS: u64 = 0x6668_6f70_7469_6f6e;
const TAG_ENGINE: u64 = 0x6668_656e_6769_6e65;
const TAG_STREAM: u64 = 0x6668_7374_7265_616d;
const TAG_RESULT: u64 = 0x6668_7265_7375_6c74;
const TAG_ERROR: u64 = 0x6668_6572_726f_7221;
const TAG_STRIP: u64 = 0x6668_7374_7269_7021;
const TAG_PARENT_SET: u64 = 0x6668_7061_7273_6574;
const TAG_PARENT_LINKS: u64 = 0x6668_706c_696e_6b73;
const TAG_WRITTEN: u64 = 0x6668_7772_6974_7465;
const TAG_STATS: u64 = 0x6668_7374_6174_7321;
const TAG_HEADER_REPORT: u64 = 0x6668_6864_7272_7074;
const TAG_DEAD: u64 = 0xdead_dead_dead_dead;

/// Owned bytes with a trailing NUL that is not part of the length.
#[derive(Clone, Debug, Default)]
struct Bytes(Vec<u8>);

impl Bytes {
    fn new(data: &[u8]) -> Bytes {
        let mut v = Vec::with_capacity(data.len() + 1);
        v.extend_from_slice(data);
        v.push(0);
        Bytes(v)
    }
    fn of(text: &str) -> Bytes {
        Bytes::new(text.as_bytes())
    }
    fn len(&self) -> usize {
        self.0.len() - 1
    }
    unsafe fn out(&self, p: *mut *const u8, n: *mut usize) {
        unsafe {
            *p = self.0.as_ptr();
            *n = self.len();
        }
    }
}

/// Engine options under construction.
pub struct fh_options {
    tag: u64,
    profile: String,
    limits: Vec<(LimitKind, u64, bool)>,
    lanes: Vec<String>,
}

/// A built engine.
pub struct fh_engine {
    tag: u64,
    engine: Engine,
    capabilities: Vec<Vec<Bytes>>,
}

/// A push stream. Only shared references are ever formed, so
/// `fh_stream_cancel` may run on another thread while a feed is in progress.
pub struct fh_stream {
    tag: u64,
    verifier: Mutex<Option<Verifier>>,
    cancel: fair_bioheaders_tools::CancelHandle,
    poisoned: AtomicBool,
}

/// A metadata value node, borrowed from its result.
pub struct fh_value {
    kind: i32,
    boolean: bool,
    text: Bytes,
    lexeme: Bytes,
    number: Option<Number>,
    children: Vec<fh_value>,
    keys: Vec<Bytes>,
}

/// One diagnostic, projected.
struct Diag {
    code: Bytes,
    rule: Option<Bytes>,
    message: Bytes,
    pointer: Option<Bytes>,
    severity: i64,
    layer: i64,
    line: i64,
    offset: i64,
    len: i64,
    parent: i64,
}

/// A result.
pub struct fh_result {
    tag: u64,
    report: Report,
    layers: Vec<(i32, Option<Bytes>)>,
    selection: Option<[Bytes; 5]>,
    checksum: [Option<Bytes>; 2],
    provenance: [Bytes; 8],
    diagnostics: Vec<Diag>,
    metadata: Option<Box<fh_value>>,
    json: OnceLock<Bytes>,
    /// False for results owned by an `fh_parentlinks` (released with it;
    /// `fh_result_free` on them is a no-op).
    owned: bool,
}

/// An owned error.
pub struct fh_error {
    tag: u64,
    code: i32,
    message: Bytes,
}

fn engine_error_code(e: &EngineError) -> fh_rc {
    match e {
        EngineError::Io { .. } => FH_E_IO,
        EngineError::Cancelled => FH_E_CANCELLED,
        EngineError::InvalidArgument { .. } => FH_E_INVALID_ARGUMENT,
        EngineError::IncompatibleProfile { .. } => FH_E_INCOMPATIBLE,
        EngineError::State { .. } => FH_E_STATE,
        EngineError::Internal { .. } => FH_E_INTERNAL,
    }
}

unsafe fn set_error(err: *mut *mut fh_error, code: fh_rc, message: &str) -> fh_rc {
    if !err.is_null() {
        let boxed = Box::new(fh_error {
            tag: TAG_ERROR,
            code,
            message: Bytes::of(message),
        });
        unsafe { *err = Box::into_raw(boxed) };
    }
    code
}

fn panic_text(payload: &Box<dyn std::any::Any + Send>) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "panic".to_owned())
}

/// Run `f`, containing panics; `err` receives an internal error.
unsafe fn guarded(
    err: *mut *mut fh_error,
    f: impl FnOnce() -> Result<(), (fh_rc, String)>,
) -> fh_rc {
    if !err.is_null() {
        unsafe { *err = ptr::null_mut() };
    }
    match catch_unwind(AssertUnwindSafe(f)) {
        Ok(Ok(())) => FH_OK,
        Ok(Err((code, message))) => unsafe { set_error(err, code, &message) },
        Err(payload) => unsafe { set_error(err, FH_E_INTERNAL, &panic_text(&payload)) },
    }
}

/// Run `f` for functions without an error out-parameter.
fn plain(f: impl FnOnce() -> fh_rc) -> fh_rc {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or(FH_E_INTERNAL)
}

unsafe fn bytes_in<'a>(p: *const u8, n: usize) -> Option<&'a [u8]> {
    if n == 0 {
        Some(&[])
    } else if p.is_null() {
        None
    } else {
        Some(unsafe { std::slice::from_raw_parts(p, n) })
    }
}

unsafe fn handle<'a, T>(p: *const T, tag: u64, get: impl Fn(&T) -> u64) -> Result<&'a T, fh_rc> {
    if p.is_null() {
        return Err(FH_E_NULL_ARG);
    }
    let r = unsafe { &*p };
    if get(r) != tag {
        return Err(FH_E_INVALID_HANDLE);
    }
    Ok(r)
}

unsafe fn handle_mut<'a, T>(
    p: *mut T,
    tag: u64,
    get: impl Fn(&T) -> u64,
) -> Result<&'a mut T, fh_rc> {
    if p.is_null() {
        return Err(FH_E_NULL_ARG);
    }
    let r = unsafe { &mut *p };
    if get(r) != tag {
        return Err(FH_E_INVALID_HANDLE);
    }
    Ok(r)
}

/// Limit kinds this ABI defines: `FH_LIMIT_*` 0-7 and, since 0.2, the
/// parent-link kinds 8 and 9. Engine kinds beyond these are refused like any
/// unknown kind until an ABI defines macros for them.
const ABI_LIMIT_KINDS: usize = 10;

fn limit_kind(k: i32) -> Option<LimitKind> {
    let k = usize::try_from(k).ok().filter(|k| *k < ABI_LIMIT_KINDS)?;
    LimitKind::ALL.get(k).copied()
}

fn operation(op: i32) -> Option<Operation> {
    match op {
        0 => Some(Operation::Validate),
        1 => Some(Operation::Verify),
        _ => None,
    }
}

fn container(c: i32) -> Option<Container> {
    Some(match c {
        0 => Container::Auto,
        1 => Container::Fasta,
        2 => Container::FhpFasta,
        3 => Container::Gfa,
        4 => Container::Gff3,
        5 => Container::MetadataYaml,
        6 => Container::MetadataJson,
        _ => return None,
    })
}

// ---------------------------------------------------------------- versions

/// The ABI major version.
#[unsafe(no_mangle)]
pub extern "C" fn fh_abi_major() -> u32 {
    fair_bioheaders_tools::ABI_VERSION.0
}

/// The ABI minor version.
#[unsafe(no_mangle)]
pub extern "C" fn fh_abi_minor() -> u32 {
    fair_bioheaders_tools::ABI_VERSION.1
}

static VERSION: OnceLock<Bytes> = OnceLock::new();

/// The engine version (a static string).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_version(p: *mut *const u8, n: *mut usize) -> fh_rc {
    plain(|| {
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe {
            VERSION
                .get_or_init(|| Bytes::of(Engine::version()))
                .out(p, n)
        };
        FH_OK
    })
}

// ---------------------------------------------------------------- options

/// New options (python profile, specification limits).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_options_new(out: *mut *mut fh_options) -> fh_rc {
    plain(|| {
        if out.is_null() {
            return FH_E_NULL_ARG;
        }
        let boxed = Box::new(fh_options {
            tag: TAG_OPTIONS,
            profile: "python".into(),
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
            unsafe { (*o).tag = TAG_DEAD };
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

// ---------------------------------------------------------------- engine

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
                .map_err(|e| (engine_error_code(&e), e.to_string()))?;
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
            unsafe { (*e).tag = TAG_DEAD };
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

// ---------------------------------------------------------------- results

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

fn project_diag(d: &Diagnostic) -> Diag {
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
    fn text(&self, field: i32) -> Result<Option<&Bytes>, fh_rc> {
        match field {
            0 => Ok(Some(&self.code)),
            1 => Ok(self.rule.as_ref()),
            2 => Ok(Some(&self.message)),
            3 => Ok(self.pointer.as_ref()),
            _ => Err(FH_E_INVALID_ARGUMENT),
        }
    }

    fn int(&self, field: i32) -> Result<i64, fh_rc> {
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
fn os_path(bytes: &[u8], what: &str) -> Result<std::path::PathBuf, (fh_rc, String)> {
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

fn project(report: Report) -> fh_result {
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
    let limits = serde_json::Value::Array(
        p.limits_applied
            .iter()
            .map(|(k, v, r)| serde_json::json!({"kind": k, "value": v, "raised": r}))
            .collect(),
    )
    .to_string();
    let provenance = [
        Bytes::of(&p.engine_version),
        Bytes::of(&p.abi_version),
        Bytes::of(&p.bundle_id),
        Bytes::of(&p.bundle_manifest_sha256),
        Bytes::of(&p.spec_commit),
        Bytes::of(&p.profile_id),
        Bytes::of(&p.profile_sha256),
        Bytes::of(&limits),
    ];
    let diagnostics = report.diagnostics.iter().map(project_diag).collect();
    let metadata = report.metadata.as_ref().map(|m| Box::new(project_value(m)));
    fh_result {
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
    }
}

unsafe fn emit(
    out: *mut *mut fh_result,
    result: Result<Report, EngineError>,
) -> Result<(), (fh_rc, String)> {
    match result {
        Ok(report) => {
            unsafe { *out = Box::into_raw(Box::new(project(report))) };
            Ok(())
        }
        Err(e) => Err((engine_error_code(&e), e.to_string())),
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

unsafe fn out_opt(b: Option<&Bytes>, p: *mut *const u8, n: *mut usize) -> fh_rc {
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

/// Derived JSON view (logging and differentials only).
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
            result
                .json
                .get_or_init(|| Bytes::of(&result.report.to_json()))
                .out(p, n)
        };
        FH_OK
    })
}

/// Release a result (NULL is a no-op; so is a result borrowed from an `fh_parentlinks`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_result_free(r: *mut fh_result) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_RESULT && unsafe { (*r).owned } {
            unsafe { (*r).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

// ---------------------------------------------------------------- values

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

// ---------------------------------------------------------------- streams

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
                    if matches!(e, EngineError::Internal { .. }) {
                        stream.poisoned.store(true, Ordering::SeqCst);
                    }
                    Err((engine_error_code(&e), e.to_string()))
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
            owned.tag = TAG_DEAD;
            drop(owned);
        }
        FH_OK
    });
}

// ---------------------------------------------------------------- strip (ABI 0.2)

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
        Err(StripError::Engine(e)) => Err((engine_error_code(&e), e.to_string())),
    }
}

/// Strip the header block from a buffer, all-or-nothing (ABI 0.2). The input
/// may be gzip/BGZF; the payload is plain. A framing rejection is FH_OK with
/// status FH_STRIP_REJECTED and no payload; a metadata container is
/// FH_E_INVALID_ARGUMENT.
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
            let result = engine
                .engine
                .strip_bytes(c, input)
                .map(|(payload, summary)| (Some(payload), summary));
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
            unsafe { (*r).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

// ---------------------------------------------------------------- parent links (ABI 0.2)

/// One parent added to a set: the label is copied, the data borrowed.
struct ParentSlot {
    label: String,
    container: Container,
    data: *const u8,
    len: usize,
}

/// Parents under construction for one `fh_engine_verify_parent_links`
/// call (ABI 0.2). Labels are copied; data stays borrowed from the caller
/// until that call returns. Like `fh_options`, a set is not thread-safe:
/// do not add to it from two threads, or while a call reads it.
pub struct fh_parent_set {
    tag: u64,
    parents: Vec<ParentSlot>,
}

/// One claim, projected.
struct PlClaim {
    verdict: i32,
    reason: i32,
    index: usize,
    texts: [Option<Bytes>; 3],
    parents: Vec<usize>,
}

/// One parent row, projected.
struct PlParent {
    disposition: i32,
    label: Bytes,
    unchecked: Option<[Bytes; 2]>,
    result: Box<fh_result>,
}

/// A parent-link result (ABI 0.2). It owns copies of everything it exposes,
/// including the target's and each parent's `fh_result`.
pub struct fh_parentlinks {
    tag: u64,
    status: i32,
    target: Box<fh_result>,
    claims: Vec<PlClaim>,
    parents: Vec<PlParent>,
    diagnostics: Vec<Diag>,
    notices: Vec<Bytes>,
    json: Bytes,
}

/// New, empty parent set.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parent_set_new(out: *mut *mut fh_parent_set) -> fh_rc {
    plain(|| {
        if out.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe {
            *out = Box::into_raw(Box::new(fh_parent_set {
                tag: TAG_PARENT_SET,
                parents: Vec::new(),
            }))
        };
        FH_OK
    })
}

/// Add a parent. `label` (UTF-8, copied) is display text; the parent's
/// identity is its 0-based index (written to `index_out` when not NULL).
/// `data` is BORROWED until `fh_engine_verify_parent_links` returns. The
/// label-length and parent-count limits are the engine's and are checked by
/// that call; invalid UTF-8 is FH_E_INVALID_ARGUMENT here.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parent_set_add(
    s: *mut fh_parent_set,
    label: *const u8,
    label_n: usize,
    c: i32,
    data: *const u8,
    n: usize,
    index_out: *mut usize,
) -> fh_rc {
    plain(|| {
        let set = match unsafe { handle_mut(s, TAG_PARENT_SET, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(label) = (unsafe { bytes_in(label, label_n) }) else {
            return FH_E_NULL_ARG;
        };
        let Ok(label) = std::str::from_utf8(label) else {
            return FH_E_INVALID_ARGUMENT;
        };
        let Some(container) = container(c) else {
            return FH_E_INVALID_ARGUMENT;
        };
        if n > 0 && data.is_null() {
            return FH_E_NULL_ARG;
        }
        if !index_out.is_null() {
            unsafe { *index_out = set.parents.len() };
        }
        set.parents.push(ParentSlot {
            label: label.to_owned(),
            container,
            data,
            len: n,
        });
        FH_OK
    })
}

/// Release a parent set (NULL is a no-op). Results never borrow from it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parent_set_free(s: *mut fh_parent_set) {
    let _ = plain(|| {
        if !s.is_null() && unsafe { (*s).tag } == TAG_PARENT_SET {
            unsafe { (*s).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(s) });
        }
        FH_OK
    });
}

fn borrowed(mut result: fh_result) -> Box<fh_result> {
    result.owned = false;
    Box::new(result)
}

fn verdict_codes(verdict: &ClaimVerdict) -> (i32, i32, Vec<usize>) {
    match verdict {
        ClaimVerdict::CheckedPass { parents } => (FH_CLAIM_CHECKED_PASS, -1, parents.clone()),
        ClaimVerdict::CheckedFail { compared } => (FH_CLAIM_CHECKED_FAIL, -1, compared.clone()),
        ClaimVerdict::NotChecked { reason } => match reason {
            NotCheckedReason::NoSuppliedParentOfType { .. } => (
                FH_CLAIM_NOT_CHECKED,
                FH_NC_NO_SUPPLIED_PARENT_OF_TYPE,
                Vec::new(),
            ),
            NotCheckedReason::NoReadableParentOfType { unreadable, .. } => (
                FH_CLAIM_NOT_CHECKED,
                FH_NC_NO_READABLE_PARENT_OF_TYPE,
                unreadable.clone(),
            ),
            NotCheckedReason::IncompleteClaim => {
                (FH_CLAIM_NOT_CHECKED, FH_NC_INCOMPLETE_CLAIM, Vec::new())
            }
        },
    }
}

fn disposition_code(d: &ParentDisposition) -> i32 {
    match d {
        ParentDisposition::RecordedMatch => FH_PARENT_RECORDED_MATCH,
        ParentDisposition::NotRecorded => FH_PARENT_NOT_RECORDED,
        ParentDisposition::Unchecked { .. } => FH_PARENT_UNCHECKED,
        ParentDisposition::ComparedNoMatch => FH_PARENT_COMPARED_NO_MATCH,
    }
}

/// The derived JSON view of a parent-link report (logging and
/// differentials only; the typed accessors are the contract).
fn parentlinks_json(report: &ParentLinkReport) -> String {
    let reason = |v: &ClaimVerdict| match v {
        ClaimVerdict::NotChecked { reason } => serde_json::Value::from(match reason {
            NotCheckedReason::NoSuppliedParentOfType { .. } => "no-supplied-parent-of-type",
            NotCheckedReason::NoReadableParentOfType { .. } => "no-readable-parent-of-type",
            NotCheckedReason::IncompleteClaim => "incomplete-claim",
        }),
        _ => serde_json::Value::Null,
    };
    let claims: Vec<serde_json::Value> = report
        .claims
        .iter()
        .map(|c| {
            let (_, _, parents) = verdict_codes(&c.verdict);
            serde_json::json!({
                "index": c.index,
                "header_type": c.header_type,
                "checksum": c.checksum,
                "relationship": c.relationship,
                "verdict": match c.verdict {
                    ClaimVerdict::CheckedPass { .. } => "checked-pass",
                    ClaimVerdict::CheckedFail { .. } => "checked-fail",
                    ClaimVerdict::NotChecked { .. } => "not-checked",
                },
                "reason": reason(&c.verdict),
                "parents": parents,
            })
        })
        .collect();
    let parents: Vec<serde_json::Value> = report
        .parents
        .iter()
        .map(|p| {
            let (code, message) = match &p.disposition {
                ParentDisposition::Unchecked { code, message } => {
                    (Some(code.as_str()), Some(message.as_str()))
                }
                _ => (None, None),
            };
            serde_json::json!({
                "label": p.label,
                "disposition": p.disposition.as_str(),
                "code": code,
                "message": message,
                "outcome": p.report.outcome.as_str(),
            })
        })
        .collect();
    let diagnostics: Vec<serde_json::Value> = report
        .diagnostics
        .iter()
        .zip(&report.diagnostic_parents)
        .map(|(d, parent)| {
            serde_json::json!({
                "severity": d.severity.as_str(),
                "code": d.code,
                "rule": d.rule,
                "message": d.message,
                "json_pointer": d.location.json_pointer,
                "parent": parent,
            })
        })
        .collect();
    serde_json::json!({
        "status": report.status.as_str(),
        "require_all": report.require_all,
        "target_outcome": report.target.as_str(),
        "claims": claims,
        "parents": parents,
        "diagnostics": diagnostics,
        "notices": report.notices,
    })
    .to_string()
}

fn project_parentlinks(report: ParentLinkReport) -> fh_parentlinks {
    let json = Bytes::of(&parentlinks_json(&report));
    let status = match report.status {
        ParentLinkStatus::Pass => FH_PL_PASS,
        ParentLinkStatus::Fail => FH_PL_FAIL,
        ParentLinkStatus::NotRun => FH_PL_NOT_RUN,
    };
    let claims = report
        .claims
        .iter()
        .map(|c| {
            let (verdict, reason, parents) = verdict_codes(&c.verdict);
            let text = |t: &str| (!t.is_empty()).then(|| Bytes::of(t));
            PlClaim {
                verdict,
                reason,
                index: c.index,
                texts: [
                    text(&c.header_type),
                    text(&c.checksum),
                    c.relationship.as_deref().map(Bytes::of),
                ],
                parents,
            }
        })
        .collect();
    let diagnostics = report
        .diagnostics
        .iter()
        .zip(&report.diagnostic_parents)
        .map(|(d, parent)| {
            let mut diag = project_diag(d);
            diag.parent = parent.map_or(-1, |p| p as i64);
            diag
        })
        .collect();
    let notices = report.notices.iter().map(|n| Bytes::of(n)).collect();
    let parents = report
        .parents
        .into_iter()
        .map(|row| PlParent {
            disposition: disposition_code(&row.disposition),
            label: Bytes::of(&row.label),
            unchecked: match &row.disposition {
                ParentDisposition::Unchecked { code, message } => {
                    Some([Bytes::of(code), Bytes::of(message)])
                }
                _ => None,
            },
            result: borrowed(project(row.report)),
        })
        .collect();
    fh_parentlinks {
        tag: TAG_PARENT_LINKS,
        status,
        target: borrowed(project(report.target_report)),
        claims,
        parents,
        diagnostics,
        notices,
        json,
    }
}

/// Verify the target's `derivedFrom` claims against the parents (rule C3,
/// ABI 0.2). `parents` may be NULL for no parents. `flags` is 0 or
/// FH_PL_REQUIRE_ALL. More parents than FH_LIMIT_PARENT_LINK_PARENTS or a
/// label over FH_LIMIT_PARENT_LINK_LABEL_BYTES is FH_E_INVALID_ARGUMENT and
/// no result. The result owns everything it exposes: the set and every
/// input buffer may be released as soon as this returns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_verify_parent_links(
    e: *const fh_engine,
    target_c: i32,
    target: *const u8,
    target_n: usize,
    parents: *const fh_parent_set,
    flags: u32,
    out: *mut *mut fh_parentlinks,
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
            let target_container = container(target_c)
                .ok_or((FH_E_INVALID_ARGUMENT, "unknown target container".to_owned()))?;
            let target = bytes_in(target, target_n).ok_or((
                FH_E_NULL_ARG,
                "target is NULL with nonzero length".to_owned(),
            ))?;
            if flags & !FH_PL_REQUIRE_ALL != 0 {
                return Err((FH_E_INVALID_ARGUMENT, format!("unknown flags {flags:#x}")));
            }
            let slots: &[ParentSlot] = if parents.is_null() {
                &[]
            } else {
                &handle(parents, TAG_PARENT_SET, |x| x.tag)
                    .map_err(|rc| (rc, "invalid parent set handle".to_owned()))?
                    .parents
            };
            let inputs: Vec<ParentInput<'_>> = slots
                .iter()
                .map(|slot| ParentInput {
                    label: &slot.label,
                    container: slot.container,
                    // Checked non-NULL for nonzero lengths when added.
                    bytes: bytes_in(slot.data, slot.len).unwrap_or(&[]),
                })
                .collect();
            let opts = ParentLinkOptions {
                require_all: flags & FH_PL_REQUIRE_ALL != 0,
                target_container,
            };
            let report = engine
                .engine
                .verify_parent_links(target, &inputs, &opts)
                .map_err(|e| (engine_error_code(&e), e.to_string()))?;
            *out = Box::into_raw(Box::new(project_parentlinks(report)));
            Ok(())
        })
    }
}

unsafe fn links<'a>(r: *const fh_parentlinks) -> Result<&'a fh_parentlinks, fh_rc> {
    unsafe { handle(r, TAG_PARENT_LINKS, |x| x.tag) }
}

/// The aggregate status (0 pass, 1 fail, 2 not run; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_status(r: *const fh_parentlinks) -> i32 {
    plain(|| match unsafe { links(r) } {
        Ok(x) => x.status,
        Err(_) => -1,
    })
}

/// The target's own read result (borrowed: it dies with `r` when
/// `fh_parentlinks_free` runs; do not free it).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_target(
    r: *const fh_parentlinks,
    target: *mut *const fh_result,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if target.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe { *target = &*x.target };
        FH_OK
    })
}

/// Number of claims (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim_count(r: *const fh_parentlinks) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { links(r) }.map_or(0, |x| x.claims.len())
    }))
    .unwrap_or(0)
}

/// One claim: verdict, not-checked reason (-1 unless FH_CLAIM_NOT_CHECKED)
/// and position in `derivedFrom`. Each output may be NULL.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim(
    r: *const fh_parentlinks,
    i: usize,
    verdict: *mut i32,
    not_checked_reason: *mut i32,
    derived_from_index: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(c) = x.claims.get(i) else {
            return FH_E_RANGE;
        };
        unsafe {
            if !verdict.is_null() {
                *verdict = c.verdict;
            }
            if !not_checked_reason.is_null() {
                *not_checked_reason = c.reason;
            }
            if !derived_from_index.is_null() {
                *derived_from_index = c.index;
            }
        }
        FH_OK
    })
}

/// A claim's text (0 header type, 1 checksum, 2 relationship); FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim_text(
    r: *const fh_parentlinks,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(c) = x.claims.get(i) else {
            return FH_E_RANGE;
        };
        let Some(slot) = usize::try_from(field).ok().and_then(|f| c.texts.get(f)) else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe { out_opt(slot.as_ref(), p, n) }
    })
}

/// Number of parent indices a claim names (matched, compared or unreadable).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim_parent_count(
    r: *const fh_parentlinks,
    i: usize,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(c) = x.claims.get(i) else {
            return FH_E_RANGE;
        };
        unsafe { *n = c.parents.len() };
        FH_OK
    })
}

/// The j-th parent index a claim names (0-based, call order).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_claim_parent_at(
    r: *const fh_parentlinks,
    i: usize,
    j: usize,
    parent_index: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if parent_index.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(idx) = x.claims.get(i).and_then(|c| c.parents.get(j)) else {
            return FH_E_RANGE;
        };
        unsafe { *parent_index = *idx };
        FH_OK
    })
}

/// Number of parents (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_count(r: *const fh_parentlinks) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { links(r) }.map_or(0, |x| x.parents.len())
    }))
    .unwrap_or(0)
}

/// A parent's disposition (0 recorded match, 1 not recorded, 2 unchecked, 3 compared no match).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent(
    r: *const fh_parentlinks,
    j: usize,
    disposition: *mut i32,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if disposition.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        unsafe { *disposition = row.disposition };
        FH_OK
    })
}

/// A parent's label, verbatim (borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_label(
    r: *const fh_parentlinks,
    j: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        unsafe { out_opt(Some(&row.label), p, n) }
    })
}

/// An unchecked parent's first-error code (0) or message (1); FH_E_RANGE for other dispositions.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_unchecked(
    r: *const fh_parentlinks,
    j: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        if !(0..=1).contains(&field) {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { out_opt(row.unchecked.as_ref().map(|t| &t[field as usize]), p, n) }
    })
}

/// A parent's own read result (borrowed: it dies with `r` when
/// `fh_parentlinks_free` runs; do not free it). Parent validity is separate
/// from the C3 status, which never folds it in.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_result(
    r: *const fh_parentlinks,
    j: usize,
    res: *mut *const fh_result,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if res.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        unsafe { *res = &*row.result };
        FH_OK
    })
}

/// Number of parent-link diagnostics (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_diagnostic_count(r: *const fh_parentlinks) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { links(r) }.map_or(0, |x| x.diagnostics.len())
    }))
    .unwrap_or(0)
}

/// A parent-link diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER); FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_diag_text(
    r: *const fh_parentlinks,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(d) = x.diagnostics.get(i) else {
            return FH_E_RANGE;
        };
        match d.text(field) {
            Ok(b) => unsafe { out_opt(b, p, n) },
            Err(rc) => rc,
        }
    })
}

/// A parent-link diagnostic's integer fields (FH_DIAG_SEVERITY..FH_DIAG_PARENT_INDEX; -1 absent).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_diag_int(
    r: *const fh_parentlinks,
    i: usize,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(d) = x.diagnostics.get(i) else {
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

/// Number of identity notices (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_notice_count(r: *const fh_parentlinks) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        unsafe { links(r) }.map_or(0, |x| x.notices.len())
    }))
    .unwrap_or(0)
}

/// One identity notice (borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_notice_at(
    r: *const fh_parentlinks,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(b) = x.notices.get(i) else {
            return FH_E_RANGE;
        };
        unsafe { out_opt(Some(b), p, n) }
    })
}

/// Derived JSON view (logging and differentials only).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_json(
    r: *const fh_parentlinks,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(Some(&x.json), p, n) }
    })
}

/// Release a parent-link result and the results it owns (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_free(r: *mut fh_parentlinks) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_PARENT_LINKS {
            unsafe { (*r).tag = TAG_DEAD };
            let mut owned = unsafe { Box::from_raw(r) };
            owned.target.tag = TAG_DEAD;
            for row in &mut owned.parents {
                row.result.tag = TAG_DEAD;
            }
            drop(owned);
        }
        FH_OK
    });
}

// ---------------------------------------------------------------- writers (ABI 0.3)

/// Combine and convert status (ABI 0.3).
pub const FH_WRITTEN_OK: i32 = 0;
pub const FH_WRITTEN_REJECTED: i32 = 1;
/// Combine and convert text fields (ABI 0.3).
pub const FH_WRITTEN_HEADER_TYPE: i32 = 0;
pub const FH_WRITTEN_CHECKSUM: i32 = 1;
/// vitalStats status (ABI 0.3).
pub const FH_STATS_COMPUTED: i32 = 0;
pub const FH_STATS_REJECTED: i32 = 1;
pub const FH_STATS_NO_STATS: i32 = 2;
/// vitalStats fields (ABI 0.3; contig N50..L90 absent when every base is N,
/// GC absent without A/C/G/T/U).
pub const FH_STATS_TOTAL_BASE_PAIRS: i32 = 0;
pub const FH_STATS_NUMBER_CONTIGS: i32 = 1;
pub const FH_STATS_NUMBER_SCAFFOLDS: i32 = 2;
pub const FH_STATS_N50: i32 = 3;
pub const FH_STATS_L50: i32 = 4;
pub const FH_STATS_N90: i32 = 5;
pub const FH_STATS_L90: i32 = 6;
pub const FH_STATS_SCAFFOLD_N50: i32 = 7;
pub const FH_STATS_SCAFFOLD_L50: i32 = 8;
pub const FH_STATS_SCAFFOLD_N90: i32 = 9;
pub const FH_STATS_SCAFFOLD_L90: i32 = 10;
/// `gcContent` in hundredths of a percent, halves rounded up.
pub const FH_STATS_GC_HUNDREDTHS: i32 = 11;

/// A combine or convert result (ABI 0.3). A rejection is a verdict: status
/// `FH_WRITTEN_REJECTED` with one diagnostic and no output.
pub struct fh_written {
    tag: u64,
    status: i32,
    output: Option<Bytes>,
    texts: [Option<Bytes>; 2],
    output_bytes: u64,
    diagnostics: Vec<Diag>,
}

/// A vitalStats result (ABI 0.3).
pub struct fh_stats {
    tag: u64,
    status: i32,
    values: [Option<u64>; 12],
    warnings: Vec<Bytes>,
    message: Option<Bytes>,
    diagnostic: Option<Diag>,
}

fn engine_failure(e: EngineError) -> (fh_rc, String) {
    (engine_error_code(&e), e.to_string())
}

fn written_rejected(diagnostic: &Diagnostic) -> fh_written {
    fh_written {
        tag: TAG_WRITTEN,
        status: FH_WRITTEN_REJECTED,
        output: None,
        texts: [None, None],
        output_bytes: 0,
        diagnostics: vec![project_diag(diagnostic)],
    }
}

fn written_ok(
    output: Option<&[u8]>,
    header_type: &str,
    checksum: Option<&str>,
    output_bytes: u64,
    warnings: &[Diagnostic],
) -> fh_written {
    fh_written {
        tag: TAG_WRITTEN,
        status: FH_WRITTEN_OK,
        output: output.map(Bytes::new),
        texts: [Some(Bytes::of(header_type)), checksum.map(Bytes::of)],
        output_bytes,
        diagnostics: warnings.iter().map(project_diag).collect(),
    }
}

fn combined_result(result: Result<Combined, CombineError>) -> Result<fh_written, (fh_rc, String)> {
    match result {
        Ok(c) => Ok(written_ok(
            Some(&c.output),
            &c.header_type,
            Some(&c.checksum),
            c.output.len() as u64,
            &c.warnings,
        )),
        Err(CombineError::Rejected(d)) => Ok(written_rejected(&d)),
        Err(CombineError::Engine(e)) => Err(engine_failure(e)),
    }
}

fn sequence_container(c: i32) -> Result<Container, (fh_rc, String)> {
    container(c)
        .filter(|c| {
            matches!(
                c,
                Container::Fasta | Container::FhpFasta | Container::Gfa | Container::Gff3
            )
        })
        .ok_or((
            FH_E_INVALID_ARGUMENT,
            "the sequence container must be FH_C_FASTA, FH_C_FHP_FASTA, FH_C_GFA or FH_C_GFF3"
                .to_owned(),
        ))
}

fn explicit_container(c: i32, what: &str) -> Result<Container, (fh_rc, String)> {
    container(c).filter(|c| *c != Container::Auto).ok_or((
        FH_E_INVALID_ARGUMENT,
        format!("{what} must be an explicit container (not FH_C_AUTO)"),
    ))
}

unsafe fn path_arg(
    p: *const u8,
    n: usize,
    what: &str,
) -> Result<std::path::PathBuf, (fh_rc, String)> {
    let bytes = unsafe { bytes_in(p, n) }.ok_or((FH_E_NULL_ARG, format!("{what} is NULL")))?;
    os_path(bytes, what)
}

/// Combine metadata with a sequence in memory (ABI 0.3;
/// `Engine::combine_bytes`). `meta_c` is a metadata container or a sequence
/// container whose header is read; `seq_c` is FH_C_FASTA, FH_C_FHP_FASTA,
/// FH_C_GFA or FH_C_GFF3. The sequence may be gzip/BGZF; the output is
/// plain. A rejection is FH_OK with status FH_WRITTEN_REJECTED and one
/// diagnostic. Restamping a file is this call with the file as both inputs.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_combine_bytes(
    e: *const fh_engine,
    meta_c: i32,
    meta: *const u8,
    meta_n: usize,
    seq_c: i32,
    seq: *const u8,
    seq_n: usize,
    out: *mut *mut fh_written,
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
            let meta_c = explicit_container(meta_c, "the metadata container")?;
            let seq_c = sequence_container(seq_c)?;
            let meta = bytes_in(meta, meta_n)
                .ok_or((FH_E_NULL_ARG, "meta is NULL with nonzero length".to_owned()))?;
            let seq = bytes_in(seq, seq_n)
                .ok_or((FH_E_NULL_ARG, "seq is NULL with nonzero length".to_owned()))?;
            let result = engine.engine.combine_bytes(meta, meta_c, seq, seq_c);
            *out = Box::into_raw(Box::new(combined_result(result)?));
            Ok(())
        })
    }
}

/// Combine path to path (ABI 0.3; paths as OS bytes). The metadata is read
/// streaming (a sequence file used as metadata is read to its end); the
/// sequence is read twice, hashed with SHA-512/256 once, and its second read
/// is checked against a keyed digest of the first. All-or-nothing as
/// `fh_engine_strip_file`: a temporary file in the target's directory
/// replaces the output only on success (a symbolic-link output is followed
/// and kept). Written in place, NOT all-or-nothing, as `fh_engine_strip_file`
/// does: a non-regular output, an existing output whose directory is not
/// writable, and a standard-output or -error descriptor path (other
/// descriptor paths naming a regular file are FH_E_INVALID_ARGUMENT). On a rejection (FH_WRITTEN_REJECTED) or a
/// call error an existing replaced output is untouched and no stray file is
/// left; an in-place output may retain partial bytes after a late failure.
/// FH_E_INVALID_ARGUMENT before the sequence is read: an output that
/// is the sequence or the metadata file (same path, hard or symbolic link),
/// a directory metadata file or sequence, a sequence that is not a regular
/// file (it is read twice), or a bad container. A sequence that changed
/// between the two reads also gives FH_E_INVALID_ARGUMENT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_combine_file(
    e: *const fh_engine,
    meta_c: i32,
    meta_path: *const u8,
    meta_n: usize,
    seq_c: i32,
    seq_path: *const u8,
    seq_n: usize,
    out_path: *const u8,
    out_n: usize,
    out: *mut *mut fh_written,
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
            let meta_c = explicit_container(meta_c, "the metadata container")?;
            let seq_c = sequence_container(seq_c)?;
            let meta = path_arg(meta_path, meta_n, "meta_path")?;
            let seq = path_arg(seq_path, seq_n, "seq_path")?;
            let target = path_arg(out_path, out_n, "out_path")?;
            let result = engine
                .engine
                .read_metadata_path(meta_c, &meta)
                .and_then(|record| {
                    engine
                        .engine
                        .combine_path(&record, &seq, seq_c, &target, &[meta.as_path()])
                });
            let written = match result {
                Ok(s) => written_ok(
                    None,
                    &s.header_type,
                    Some(&s.checksum),
                    s.output_bytes,
                    &s.warnings,
                ),
                Err(CombineError::Rejected(d)) => written_rejected(&d),
                Err(CombineError::Engine(e)) => return Err(engine_failure(e)),
            };
            *out = Box::into_raw(Box::new(written));
            Ok(())
        })
    }
}

/// Convert metadata in memory (ABI 0.3; `Engine::convert_bytes`). `from_c`
/// is any container but FH_C_AUTO (a sequence container reads that file's
/// header); `to_c` is FH_C_METADATA_YAML, FH_C_METADATA_JSON, FH_C_FASTA,
/// FH_C_FHP_FASTA, FH_C_GFA or FH_C_GFF3. The record is validated, not
/// stamped. A rejection is FH_OK with status FH_WRITTEN_REJECTED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_convert_bytes(
    e: *const fh_engine,
    from_c: i32,
    data: *const u8,
    n: usize,
    to_c: i32,
    out: *mut *mut fh_written,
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
            let from_c = explicit_container(from_c, "the input container")?;
            let to_c = explicit_container(to_c, "the output container")?;
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let written = match engine.engine.convert_bytes(input, from_c, to_c) {
                Ok(c) => written_ok(
                    Some(&c.output),
                    &c.header_type,
                    None,
                    c.output.len() as u64,
                    &c.warnings,
                ),
                Err(CombineError::Rejected(d)) => written_rejected(&d),
                Err(CombineError::Engine(e)) => return Err(engine_failure(e)),
            };
            *out = Box::into_raw(Box::new(written));
            Ok(())
        })
    }
}

/// The combine/convert status (0 written, 1 rejected; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_status(r: *const fh_written) -> i32 {
    plain(|| match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
        Ok(result) => result.status,
        Err(_) => -1,
    })
}

/// The output (borrowed); FH_E_RANGE when rejected or written to a file.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_output(
    r: *const fh_written,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(result.output.as_ref(), p, n) }
    })
}

/// Text fields (0 header type, 1 stamped checksum); FH_E_RANGE when rejected, or for a convert's checksum.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_text(
    r: *const fh_written,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(slot) = usize::try_from(field)
            .ok()
            .and_then(|f| result.texts.get(f))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe { out_opt(slot.as_ref(), p, n) }
    })
}

/// Bytes of output produced (in memory or written to the file; 0 when rejected).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_output_bytes(r: *const fh_written, v: *mut u64) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        unsafe { *v = result.output_bytes };
        FH_OK
    })
}

/// Number of diagnostics: the warnings, or the one rejection (0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_diagnostic_count(r: *const fh_written) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
            Ok(x) => x.diagnostics.len(),
            Err(_) => 0,
        }
    }))
    .unwrap_or(0)
}

/// A diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER); FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_diag_text(
    r: *const fh_written,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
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

/// A diagnostic's integer fields (FH_DIAG_SEVERITY..FH_DIAG_PARENT_INDEX; -1 absent).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_diag_int(
    r: *const fh_written,
    i: usize,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_WRITTEN, |x| x.tag) } {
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

/// Release a combine/convert result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_written_free(r: *mut fh_written) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_WRITTEN {
            unsafe { (*r).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

fn stats_result(
    result: Result<(VitalStats, Vec<String>), VitalStatsError>,
) -> Result<fh_stats, (fh_rc, String)> {
    let mut stats = fh_stats {
        tag: TAG_STATS,
        status: FH_STATS_COMPUTED,
        values: [None; 12],
        warnings: Vec::new(),
        message: None,
        diagnostic: None,
    };
    match result {
        Ok((v, warnings)) => {
            let contig = v.contig_nx.map(|x| x.map(Some)).unwrap_or([None; 4]);
            let [sn50, sl50, sn90, sl90] = v.scaffold_nx;
            stats.values = [
                Some(v.total_base_pairs),
                Some(v.number_contigs),
                Some(v.number_scaffolds),
                contig[0],
                contig[1],
                contig[2],
                contig[3],
                Some(sn50),
                Some(sl50),
                Some(sn90),
                Some(sl90),
                v.gc_hundredths,
            ];
            stats.warnings = warnings.iter().map(|w| Bytes::of(w)).collect();
        }
        Err(VitalStatsError::Framing(d)) => {
            stats.status = FH_STATS_REJECTED;
            stats.diagnostic = Some(project_diag(&d));
        }
        Err(VitalStatsError::Data(message)) => {
            stats.status = FH_STATS_NO_STATS;
            stats.message = Some(Bytes::of(&message));
        }
        Err(VitalStatsError::Engine(e)) => return Err(engine_failure(e)),
    }
    Ok(stats)
}

/// vitalStats of a FASTA in memory (ABI 0.3; `Engine::vital_stats_bytes`):
/// its FHR header skipped, gzip/BGZF decoded. A framing rejection
/// (FH_STATS_REJECTED, one diagnostic) and data without statistics
/// (FH_STATS_NO_STATS, the reference's message without its `--stats-from: `
/// prefix) are FH_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_vital_stats_bytes(
    e: *const fh_engine,
    data: *const u8,
    n: usize,
    out: *mut *mut fh_stats,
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
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let stats = stats_result(engine.engine.vital_stats_bytes(input))?;
            *out = Box::into_raw(Box::new(stats));
            Ok(())
        })
    }
}

/// vitalStats of a FASTA file, streamed (ABI 0.3; path as OS bytes;
/// `Engine::vital_stats_reader`). Verdicts as `fh_engine_vital_stats_bytes`;
/// a file that cannot be opened is FH_E_IO.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_vital_stats_file(
    e: *const fh_engine,
    path: *const u8,
    n: usize,
    out: *mut *mut fh_stats,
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
            let path = path_arg(path, n, "path")?;
            let file = std::fs::File::open(&path)
                .map_err(|e| (FH_E_IO, format!("{}: {e}", path.display())))?;
            let stats = stats_result(engine.engine.vital_stats_reader(file))?;
            *out = Box::into_raw(Box::new(stats));
            Ok(())
        })
    }
}

/// The vitalStats status (0 computed, 1 framing rejected, 2 no statistics; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_status(r: *const fh_stats) -> i32 {
    plain(|| match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
        Ok(result) => result.status,
        Err(_) => -1,
    })
}

/// A statistic (FH_STATS_TOTAL_BASE_PAIRS..FH_STATS_GC_HUNDREDTHS); FH_E_RANGE when absent or not computed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_value(r: *const fh_stats, field: i32, v: *mut u64) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(slot) = usize::try_from(field)
            .ok()
            .and_then(|f| result.values.get(f))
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

/// Number of warnings (records without bases; 0 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_warning_count(r: *const fh_stats) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x.warnings.len(),
            Err(_) => 0,
        }
    }))
    .unwrap_or(0)
}

/// One warning (borrowed), without the `--stats-from: ` prefix.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_warning_at(
    r: *const fh_stats,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(result.warnings.get(i), p, n) }
    })
}

/// The data message of FH_STATS_NO_STATS (borrowed); FH_E_RANGE otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_message(
    r: *const fh_stats,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        unsafe { out_opt(result.message.as_ref(), p, n) }
    })
}

/// The framing diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER); FH_E_RANGE unless FH_STATS_REJECTED or absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_diag_text(
    r: *const fh_stats,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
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

/// The framing diagnostic's integer fields (FH_DIAG_SEVERITY..FH_DIAG_PARENT_INDEX; -1 absent); FH_E_RANGE unless FH_STATS_REJECTED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_diag_int(r: *const fh_stats, field: i32, v: *mut i64) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_STATS, |x| x.tag) } {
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

/// Release a vitalStats result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stats_free(r: *mut fh_stats) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_STATS {
            unsafe { (*r).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

// ---------------------------------------------------------------- GFF3 header report (ABI 0.4)

/// GFF3 header report status (ABI 0.4).
pub const FH_HEADER_REPORT_OK: i32 = 0;
/// The reference raises: see `fh_header_report_raised`.
pub const FH_HEADER_REPORT_RAISED: i32 = 1;
/// An engine limit was reached (the reference has none): one diagnostic.
pub const FH_HEADER_REPORT_LIMIT: i32 = 2;
/// The checks of a report (ABI 0.4; HDR-004, -006, -005, -007, -008).
pub const FH_HR_PLACEMENT: i32 = 0;
pub const FH_HR_YAML: i32 = 1;
pub const FH_HR_CHECKSUM: i32 = 2;
pub const FH_HR_SCHEMA: i32 = 3;
pub const FH_HR_GENOME_LINK: i32 = 4;
/// A check's `ok` (ABI 0.4): passed, failed, not checked.
pub const FH_HR_OK_TRUE: i32 = 1;
pub const FH_HR_OK_FALSE: i32 = 0;
pub const FH_HR_OK_NONE: i32 = -1;
/// The HDR-009 genome match (ABI 0.4; FH_HR_MATCH_NONE without a comparison).
pub const FH_HR_MATCH_NONE: i32 = -1;
pub const FH_HR_MATCH_MATCHED: i32 = 0;
pub const FH_HR_MATCH_NOT_MATCHED: i32 = 1;
pub const FH_HR_MATCH_NOT_CHECKED: i32 = 2;
/// A genome whose name the reference does not read ("unsupported file
/// type"), for `genome_c` (ABI 0.4).
pub const FH_C_UNSUPPORTED: i32 = -1;
/// `fh_header_report_raised` fields (ABI 0.4).
pub const FH_HR_RAISED_TYPE: i32 = 0;
pub const FH_HR_RAISED_MESSAGE: i32 = 1;

const HR_CHECKS: [&str; 5] = ["placement", "yaml", "checksum", "schema", "genome_link"];

/// A GFF3 header report (ABI 0.4; `Engine::gff3_header_report`).
pub struct fh_header_report {
    tag: u64,
    status: i32,
    present: bool,
    header_type: Option<Bytes>,
    checks: [(i32, Bytes, bool); 5],
    genome_match: i32,
    genome_detail: Bytes,
    warnings: Vec<Bytes>,
    raised: Option<[Bytes; 2]>,
    raised_exact: bool,
    reference_raises: Option<[Bytes; 2]>,
    diagnostic: Option<Diag>,
}

fn header_report_result(
    result: Result<HeaderReport, HeaderReportError>,
) -> Result<fh_header_report, (fh_rc, String)> {
    let none = || (FH_HR_OK_NONE, Bytes::of(""), false);
    let mut out = fh_header_report {
        tag: TAG_HEADER_REPORT,
        status: FH_HEADER_REPORT_OK,
        present: false,
        header_type: None,
        checks: [none(), none(), none(), none(), none()],
        genome_match: FH_HR_MATCH_NONE,
        genome_detail: Bytes::of(""),
        warnings: Vec::new(),
        raised: None,
        raised_exact: false,
        reference_raises: None,
        diagnostic: None,
    };
    match result {
        Ok(r) => {
            out.present = r.present;
            out.header_type = r.header_type.as_deref().map(Bytes::of);
            let checks = [
                &r.placement,
                &r.yaml,
                &r.checksum,
                &r.schema,
                &r.genome_link,
            ];
            for (i, check) in checks.iter().enumerate() {
                let ok = match check.ok {
                    Some(true) => FH_HR_OK_TRUE,
                    Some(false) => FH_HR_OK_FALSE,
                    None => FH_HR_OK_NONE,
                };
                out.checks[i] = (
                    ok,
                    Bytes::of(&check.message),
                    r.inexact.contains(&HR_CHECKS[i]),
                );
            }
            out.genome_match = match r.genome_match {
                None => FH_HR_MATCH_NONE,
                Some(GenomeMatch::Matched) => FH_HR_MATCH_MATCHED,
                Some(GenomeMatch::NotMatched) => FH_HR_MATCH_NOT_MATCHED,
                Some(GenomeMatch::NotChecked) => FH_HR_MATCH_NOT_CHECKED,
            };
            out.genome_detail = Bytes::of(&r.genome_detail);
            out.warnings = r.warnings.iter().map(|w| Bytes::of(w)).collect();
            out.reference_raises = r
                .reference_raises
                .as_ref()
                .map(|(kind, message)| [Bytes::of(kind), Bytes::of(message)]);
        }
        Err(HeaderReportError::Raised {
            python_type,
            message,
            message_exact,
        }) => {
            out.status = FH_HEADER_REPORT_RAISED;
            out.raised = Some([Bytes::of(&python_type), Bytes::of(&message)]);
            out.raised_exact = message_exact;
        }
        Err(HeaderReportError::Limit(d)) => {
            out.status = FH_HEADER_REPORT_LIMIT;
            out.diagnostic = Some(project_diag(&d));
        }
        Err(HeaderReportError::Engine(e)) => return Err(engine_failure(e)),
    }
    Ok(out)
}

unsafe fn text_arg<'a>(p: *const u8, n: usize, what: &str) -> Result<&'a str, (fh_rc, String)> {
    if p.is_null() {
        return Err((FH_E_NULL_ARG, format!("{what} is NULL")));
    }
    let bytes = unsafe { bytes_in(p, n) }.ok_or((FH_E_NULL_ARG, format!("{what} is NULL")))?;
    std::str::from_utf8(bytes).map_err(|_| (FH_E_INVALID_ARGUMENT, format!("{what} is not UTF-8")))
}

/// The FHGFF3 header report of a GFF3 file in memory (ABI 0.4;
/// `Engine::gff3_header_report`), as Tools-Python
/// `bioheaders.gff3.header_report(path, genome)` returns it for the file at
/// `label` (UTF-8; it appears where the reference prints the path). Without
/// a genome, `genome_label` is NULL. Otherwise `genome_label` (UTF-8) is
/// the genome's path as given, `genome_c` its container (FH_C_FASTA,
/// FH_C_FHP_FASTA, FH_C_GFA, FH_C_GFF3, or FH_C_UNSUPPORTED for a name the
/// reference does not read; see `fh_container_for_name`) and `genome` its
/// bytes. A report, a reference raise (FH_HEADER_REPORT_RAISED) and an
/// engine limit (FH_HEADER_REPORT_LIMIT) are FH_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_gff3_header_report(
    e: *const fh_engine,
    label: *const u8,
    label_n: usize,
    data: *const u8,
    n: usize,
    genome_label: *const u8,
    genome_label_n: usize,
    genome_c: i32,
    genome: *const u8,
    genome_n: usize,
    out: *mut *mut fh_header_report,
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
            let label = text_arg(label, label_n, "label")?;
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let genome = if genome_label.is_null() {
                None
            } else {
                let glabel = text_arg(genome_label, genome_label_n, "genome_label")?;
                let container = if genome_c == FH_C_UNSUPPORTED {
                    None
                } else {
                    Some(sequence_container(genome_c)?)
                };
                let bytes = bytes_in(genome, genome_n).ok_or((
                    FH_E_NULL_ARG,
                    "genome is NULL with nonzero length".to_owned(),
                ))?;
                Some(GenomeInput {
                    label: glabel,
                    container,
                    bytes,
                })
            };
            let report =
                header_report_result(engine.engine.gff3_header_report(label, input, genome))?;
            *out = Box::into_raw(Box::new(report));
            Ok(())
        })
    }
}

/// The container the reference reads a genome path as (ABI 0.4;
/// `header_report::container_for_name`): FH_C_FASTA, FH_C_GFA, FH_C_GFF3, or
/// FH_C_UNSUPPORTED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_container_for_name(name: *const u8, n: usize, c: *mut i32) -> fh_rc {
    plain(|| {
        if c.is_null() || name.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(bytes) = (unsafe { bytes_in(name, n) }) else {
            return FH_E_NULL_ARG;
        };
        let Ok(text) = std::str::from_utf8(bytes) else {
            return FH_E_INVALID_ARGUMENT;
        };
        let value = match container_for_name(text) {
            Some(Container::Fasta) => FH_C_FASTA,
            Some(Container::Gfa) => FH_C_GFA,
            Some(Container::Gff3) => FH_C_GFF3,
            _ => FH_C_UNSUPPORTED,
        };
        unsafe { *c = value };
        FH_OK
    })
}

/// The report status (FH_HEADER_REPORT_OK, _RAISED, _LIMIT; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_status(r: *const fh_header_report) -> i32 {
    plain(
        || match unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) } {
            Ok(result) => result.status,
            Err(_) => -1,
        },
    )
}

fn report_of<'a>(r: *const fh_header_report) -> Result<&'a fh_header_report, fh_rc> {
    let result = unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) }?;
    if result.status != FH_HEADER_REPORT_OK {
        return Err(FH_E_RANGE);
    }
    Ok(result)
}

/// `present` (1 or 0); FH_E_RANGE unless FH_HEADER_REPORT_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_present(
    r: *const fh_header_report,
    v: *mut i32,
) -> fh_rc {
    plain(|| {
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        match report_of(r) {
            Ok(x) => {
                unsafe { *v = i32::from(x.present) };
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// `header_type` (borrowed); FH_E_RANGE when the header was not read or
/// unless FH_HEADER_REPORT_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_header_type(
    r: *const fh_header_report,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match report_of(r) {
        Ok(x) => unsafe { out_opt(x.header_type.as_ref(), p, n) },
        Err(rc) => rc,
    })
}

/// One check (FH_HR_PLACEMENT..FH_HR_GENOME_LINK): its `ok` (FH_HR_OK_*),
/// its message (borrowed) and whether the message is the engine's text
/// rather than the reference's (`inexact`, 1 or 0). FH_E_RANGE unless
/// FH_HEADER_REPORT_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_check(
    r: *const fh_header_report,
    check: i32,
    ok: *mut i32,
    p: *mut *const u8,
    n: *mut usize,
    inexact: *mut i32,
) -> fh_rc {
    plain(|| {
        if ok.is_null() || p.is_null() || n.is_null() || inexact.is_null() {
            return FH_E_NULL_ARG;
        }
        let result = match report_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some((value, message, rough)) = usize::try_from(check)
            .ok()
            .and_then(|i| result.checks.get(i))
        else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe {
            *ok = *value;
            *inexact = i32::from(*rough);
            message.out(p, n);
        }
        FH_OK
    })
}

/// The HDR-009 match (FH_HR_MATCH_*) and its detail (borrowed; empty
/// without a comparison). FH_E_RANGE unless FH_HEADER_REPORT_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_genome(
    r: *const fh_header_report,
    status: *mut i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        if status.is_null() || p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        match report_of(r) {
            Ok(x) => {
                unsafe {
                    *status = x.genome_match;
                    x.genome_detail.out(p, n);
                }
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// Number of directive warnings (HDR-010; 0 for an invalid handle or
/// another status).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_warning_count(r: *const fh_header_report) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        report_of(r).map(|x| x.warnings.len()).unwrap_or(0)
    }))
    .unwrap_or(0)
}

/// One directive warning (borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_warning_at(
    r: *const fh_header_report,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match report_of(r) {
        Ok(x) => unsafe { out_opt(x.warnings.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// What the reference raises (FH_HR_RAISED_TYPE: the Python exception
/// type, `YAMLError` for any PyYAML class; FH_HR_RAISED_MESSAGE: its text)
/// and whether the text is exactly the reference's (`exact`, 1 or 0; may be
/// NULL). FH_E_RANGE unless FH_HEADER_REPORT_RAISED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_raised(
    r: *const fh_header_report,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
    exact: *mut i32,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(raised) = result.raised.as_ref() else {
            return FH_E_RANGE;
        };
        let Some(text) = usize::try_from(field).ok().and_then(|i| raised.get(i)) else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe {
            if !exact.is_null() {
                *exact = i32::from(result.raised_exact);
            }
            text.out(p, n);
        }
        FH_OK
    })
}

/// Where the reference raises instead of returning this report
/// (FH_HR_RAISED_TYPE: the Python exception type; FH_HR_RAISED_MESSAGE: its
/// text): a deliberate divergence the engine reports rather than repeats
/// (a truthy non-iterable `derivedFrom`, `TypeError`). FH_E_RANGE when the
/// reference returns this report too, or unless FH_HEADER_REPORT_OK. A
/// caller that must behave as the reference checks this.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_reference_raises(
    r: *const fh_header_report,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let result = match report_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        let Some(raised) = result.reference_raises.as_ref() else {
            return FH_E_RANGE;
        };
        let Some(text) = usize::try_from(field).ok().and_then(|i| raised.get(i)) else {
            return FH_E_INVALID_ARGUMENT;
        };
        unsafe { text.out(p, n) };
        FH_OK
    })
}

/// The limit diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER);
/// FH_E_RANGE unless FH_HEADER_REPORT_LIMIT or absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_diag_text(
    r: *const fh_header_report,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(d) = result.diagnostic.as_ref() else {
            return FH_E_RANGE;
        };
        match d.text(field) {
            Ok(b) => unsafe { out_opt(b, p, n) },
            Err(rc) => rc,
        }
    })
}

/// The limit diagnostic's integer fields (FH_DIAG_SEVERITY..; -1 absent);
/// FH_E_RANGE unless FH_HEADER_REPORT_LIMIT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_diag_int(
    r: *const fh_header_report,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| {
        let result = match unsafe { handle(r, TAG_HEADER_REPORT, |x| x.tag) } {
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

/// Release a header report (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_header_report_free(r: *mut fh_header_report) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_HEADER_REPORT {
            unsafe { (*r).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

// ---------------------------------------------------------------- errors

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
            unsafe { (*e).tag = TAG_DEAD };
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
