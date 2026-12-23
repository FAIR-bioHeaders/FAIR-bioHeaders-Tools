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
use fair_bioheaders_tools::migrate::{
    AtomicOutput, Ledger, LedgerEntry, MigrateError, MigrateOptions, MigratePaths, MigrateStatus,
    Migration, PathMigration, check_paths,
};
use fair_bioheaders_tools::{
    ClaimVerdict, CombineError, Combined, Container, Diagnostic, Engine, EngineBuilder,
    EngineError, FhgmChecksumVerdict, FhgmContract, FhgmError, FhgmOptions, FhgmReport,
    FhgmVerdict, GenomeInput, GenomeMatch, GenomeReferenceResult, GenomeSource, HeaderReport,
    HeaderReportError, InputSource, Layer, LayerStatus, LimitKind, NotCheckedReason, Number,
    NumberKind, Operation, Outcome, ParentDisposition, ParentLinkOptions, ParentLinkReport,
    ParentLinkStatus, ParentSource, ReferenceParent, Report, SeqCol, SeqColError, Severity,
    StripBytesError, StripError, StripSummary, Value, Verifier, VitalStats, VitalStatsError,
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
/// Bytes a SeqCol collection may hold (ABI 0.7; default 2 GiB, 2^31).
pub const FH_LIMIT_SEQCOL_MEMORY_BYTES: i32 = 10;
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
const TAG_SEQCOL: u64 = 0x6668_7365_7163_6f6c;
const TAG_GENOME_REFERENCE: u64 = 0x6668_6765_6e72_6566;
const TAG_FHGM: u64 = 0x6668_6667_6d72_7074;
const TAG_MIGRATED: u64 = 0x6668_6d69_6772_6174;
const TAG_ATOMIC: u64 = 0x6668_6174_6f6d_6963;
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
        // The gzip decoder's memory ran out (Tools#310): the host's condition.
        EngineError::DecoderMemory(_) => FH_E_RANGE,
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

/// Limit kinds this ABI defines: `FH_LIMIT_*` 0-7, since 0.2 the
/// parent-link kinds 8 and 9, and since 0.7 `FH_LIMIT_SEQCOL_MEMORY_BYTES` (10).
/// Engine kinds beyond these are refused like any unknown kind until an ABI
/// defines macros for them.
const ABI_LIMIT_KINDS: usize = 11;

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
                    if matches!(
                        e,
                        EngineError::Internal { .. } | EngineError::DecoderMemory(_)
                    ) {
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
    /// A file slot (ABI 0.6): read from this path, in chunks, by each call
    /// that reads the set; `data` and `len` are then unused.
    path: Option<std::path::PathBuf>,
}

impl ParentSlot {
    /// Where the slot's bytes come from.
    fn source(&self) -> InputSource<'_> {
        match &self.path {
            Some(path) => InputSource::Path(path),
            // Checked non-NULL for nonzero lengths when added.
            None => InputSource::Bytes(unsafe { bytes_in(self.data, self.len) }.unwrap_or(&[])),
        }
    }
}

/// Parents (or genomes) under construction for an
/// `fh_engine_verify_parent_links` call (ABI 0.2) or an
/// `fh_engine_genome_reference_result` call (ABI 0.5). Labels are copied;
/// data stays borrowed from the caller until the last call that reads the
/// set returns. Like `fh_options`, a set is not thread-safe:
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
    reference: PlReference,
}

/// The reference reader's view of one parent, projected.
struct PlReference {
    status: i32,
    /// 0 checksum, 1 header type, 2 reason, 3 Python type, 4 message, 5
    /// limit code, 6 metadata JSON.
    texts: [Option<Bytes>; 7],
    exact: Option<bool>,
}

fn project_reference(view: &ReferenceParent) -> PlReference {
    let mut texts: [Option<Bytes>; 7] = Default::default();
    let (status, exact) = match view {
        ReferenceParent::Read {
            checksum,
            header_type,
            metadata,
        } => {
            texts[0] = Some(Bytes::of(checksum));
            texts[1] = header_type.as_deref().map(Bytes::of);
            texts[6] = Some(Bytes::of(
                &serde_json::to_string(&metadata.to_json()).expect("JSON values serialise"),
            ));
            (FH_PARENT_REFERENCE_READ, None)
        }
        ReferenceParent::Unread {
            reason,
            reason_exact,
        } => {
            texts[2] = Some(Bytes::of(reason));
            (FH_PARENT_REFERENCE_UNREAD, Some(*reason_exact))
        }
        ReferenceParent::Raised {
            python_type,
            message,
            message_exact,
        } => {
            texts[3] = Some(Bytes::of(python_type));
            texts[4] = Some(Bytes::of(message));
            (FH_PARENT_REFERENCE_RAISED, Some(*message_exact))
        }
        ReferenceParent::Limit(d) => {
            texts[4] = Some(Bytes::of(&d.message));
            texts[5] = Some(Bytes::of(d.code));
            (FH_PARENT_REFERENCE_LIMIT, None)
        }
    };
    PlReference {
        status,
        texts,
        exact,
    }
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
/// `data` is BORROWED until the last `fh_engine_verify_parent_links` or
/// `fh_engine_genome_reference_result` call reading the set returns. The
/// label-length and parent-count limits are the engine's and are checked by
/// those calls; invalid UTF-8 is FH_E_INVALID_ARGUMENT here.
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
            path: None,
        });
        FH_OK
    })
}

/// Add a parent read from a file (ABI 0.6). `label` is as for
/// `fh_parent_set_add` (display text: it need not be the path). `path` is
/// copied: OS bytes on Unix, UTF-8 elsewhere; empty, containing NUL or (off
/// Unix) not UTF-8 is FH_E_INVALID_ARGUMENT. The file is not opened here:
/// each `fh_engine_verify_parent_links`, `fh_engine_verify_parent_links_file`
/// or `fh_engine_genome_reference_result` call reading the set opens it and
/// reads it to its end in chunks, never holding it whole, and the result is
/// the one its bytes give through `fh_parent_set_add`. The path must name a
/// regular file: anything else (a directory, FIFO, device or socket) fails
/// that call with FH_E_INVALID_ARGUMENT without being read, so a call never
/// blocks on a pipe or reads a device forever. A file that cannot be opened
/// or read fails it with FH_E_IO. `fh_engine_verify_parent_links` and
/// `fh_engine_verify_parent_links_file` open every file of the call before
/// reading any.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parent_set_add_file(
    s: *mut fh_parent_set,
    label: *const u8,
    label_n: usize,
    c: i32,
    path: *const u8,
    path_n: usize,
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
        let path = match unsafe { path_arg(path, path_n, "path") } {
            Ok(path) => path,
            Err((rc, _)) => return rc,
        };
        if !index_out.is_null() {
            unsafe { *index_out = set.parents.len() };
        }
        set.parents.push(ParentSlot {
            label: label.to_owned(),
            container,
            data: ptr::null(),
            len: 0,
            path: Some(path),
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
            reference: project_reference(&row.reference),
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
/// input buffer may be released as soon as this returns. File slots
/// (`fh_parent_set_add_file`, ABI 0.6) are read during the call; one that
/// is not a regular file is FH_E_INVALID_ARGUMENT, and one that cannot be
/// opened or read FH_E_IO, with no result.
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
            parent_links(
                e,
                target_c,
                RawTarget::Bytes(target, target_n),
                parents,
                flags,
                out,
            )
        })
    }
}

/// `fh_engine_verify_parent_links` with the target read from a file (ABI
/// 0.6): `path` is OS bytes on Unix, UTF-8 elsewhere (empty, containing NUL
/// or not UTF-8 off Unix is FH_E_INVALID_ARGUMENT). The target is read to its
/// end in chunks, never held whole, and the result is the one its bytes give
/// as a buffer. The target, like a file slot, must be a regular file
/// (otherwise FH_E_INVALID_ARGUMENT, unread). A target or file slot that
/// cannot be opened or read is FH_E_IO and no result. Arguments are checked
/// in `fh_engine_verify_parent_links`'s order: `out`, the engine, the
/// container, then the path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_verify_parent_links_file(
    e: *const fh_engine,
    target_c: i32,
    path: *const u8,
    path_n: usize,
    parents: *const fh_parent_set,
    flags: u32,
    out: *mut *mut fh_parentlinks,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            parent_links(
                e,
                target_c,
                RawTarget::Path(path, path_n),
                parents,
                flags,
                out,
            )
        })
    }
}

/// The target argument of `fh_engine_verify_parent_links` (a buffer) or
/// `fh_engine_verify_parent_links_file` (a path), checked in ABI 0.5's
/// order: after `out`, the engine and the container.
enum RawTarget {
    Bytes(*const u8, usize),
    Path(*const u8, usize),
}

/// The body of `fh_engine_verify_parent_links` and
/// `fh_engine_verify_parent_links_file`.
unsafe fn parent_links(
    e: *const fh_engine,
    target_c: i32,
    target: RawTarget,
    parents: *const fh_parent_set,
    flags: u32,
    out: *mut *mut fh_parentlinks,
) -> Result<(), (fh_rc, String)> {
    unsafe {
        if out.is_null() {
            return Err((FH_E_NULL_ARG, "out is NULL".into()));
        }
        *out = ptr::null_mut();
        let engine = handle(e, TAG_ENGINE, |x| x.tag)
            .map_err(|rc| (rc, "invalid engine handle".to_owned()))?;
        let target_container = container(target_c)
            .ok_or((FH_E_INVALID_ARGUMENT, "unknown target container".to_owned()))?;
        let target_path;
        let target = match target {
            RawTarget::Bytes(p, n) => InputSource::Bytes(bytes_in(p, n).ok_or((
                FH_E_NULL_ARG,
                "target is NULL with nonzero length".to_owned(),
            ))?),
            RawTarget::Path(p, n) => {
                target_path = path_arg(p, n, "path")?;
                InputSource::Path(&target_path)
            }
        };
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
        let inputs: Vec<ParentSource<'_>> = slots
            .iter()
            .map(|slot| ParentSource {
                label: &slot.label,
                container: slot.container,
                source: slot.source(),
            })
            .collect();
        let opts = ParentLinkOptions {
            require_all: flags & FH_PL_REQUIRE_ALL != 0,
            target_container,
        };
        let report = engine
            .engine
            .verify_parent_links_sources(target, &inputs, &opts)
            .map_err(|e| (engine_error_code(&e), e.to_string()))?;
        *out = Box::into_raw(Box::new(project_parentlinks(report)));
        Ok(())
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

/// How the reference reader (Tools-Python `cli._parent`) reads a parent
/// (ABI 0.5): it computes a checksum (`fh_parentlinks_parent_reference_text`
/// fields 0, 1 and 6).
pub const FH_PARENT_REFERENCE_READ: i32 = 0;
/// It computes no checksum, for a reason (field 2;
/// `fh_parentlinks_parent_reference_exact` says whether the reason is its
/// text exactly).
pub const FH_PARENT_REFERENCE_UNREAD: i32 = 1;
/// It raises (fields 3 and 4; `fh_parentlinks_parent_reference_exact`).
pub const FH_PARENT_REFERENCE_RAISED: i32 = 2;
/// An engine limit refused the parent; the reference has none (fields 4
/// and 5).
pub const FH_PARENT_REFERENCE_LIMIT: i32 = 3;

/// The reference reader's view of parent `j` (ABI 0.5): FH_PARENT_REFERENCE_*
/// in `status`. It is read from the same scan as the row's own result, so
/// the parent's bytes are read once. The reference types a file by its
/// name; the view types it by the container the parent was given (for
/// FH_CONTAINER_AUTO, the sniffed one). It can differ from the disposition:
/// the reference refuses some headers this engine reads (a NaN or infinity,
/// a non-string key, an integer over Python's 4,300-digit limit, a line
/// with U+0085, U+2028 or U+2029, invalid UTF-8).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_reference(
    r: *const fh_parentlinks,
    j: usize,
    status: *mut i32,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if status.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        unsafe { *status = row.reference.status };
        FH_OK
    })
}

/// A field of parent `j`'s reference view (ABI 0.5; borrowed): 0 checksum
/// and 1 header type (READ; header type absent when the reference leaves
/// it `None`), 2 reason (UNREAD), 3 Python exception type (RAISED), 4
/// message (RAISED, or the LIMIT diagnostic's), 5 limit diagnostic code
/// (LIMIT), 6 the header metadata as JSON text (READ). FH_E_RANGE for a
/// field the view does not have; FH_E_INVALID_ARGUMENT for another field.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_reference_text(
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
        if !(0..=6).contains(&field) {
            return FH_E_INVALID_ARGUMENT;
        }
        unsafe { out_opt(row.reference.texts[field as usize].as_ref(), p, n) }
    })
}

/// Whether parent `j`'s reference view text (an UNREAD reason or a RAISED
/// message) is exactly the reference's (1) or the engine's own (0); ABI
/// 0.5. When it is 0 the status itself may differ too (the reference can
/// read, or report another reason, where the view raises), so a caller
/// that must behave as the reference falls back for any inexact view.
/// FH_E_RANGE for a READ or LIMIT view.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_parentlinks_parent_reference_exact(
    r: *const fh_parentlinks,
    j: usize,
    exact: *mut i32,
) -> fh_rc {
    plain(|| {
        let x = match unsafe { links(r) } {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if exact.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(row) = x.parents.get(j) else {
            return FH_E_RANGE;
        };
        match row.reference.exact {
            Some(e) => {
                unsafe { *exact = i32::from(e) };
                FH_OK
            }
            None => FH_E_RANGE,
        }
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
        // Running out of memory is the host's condition, not a verdict.
        Err(CombineError::OutOfMemory(m)) => Err((FH_E_RANGE, m)),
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
/// Memory that runs out holding the output is FH_E_RANGE (a call failure,
/// not a verdict).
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
                Err(CombineError::OutOfMemory(m)) => return Err((FH_E_RANGE, m)),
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
                Err(CombineError::OutOfMemory(m)) => return Err((FH_E_RANGE, m)),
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
        // Memory that ran out is the host's condition, not the file's
        // (natively only an allocation that failed, which before aborted).
        Err(VitalStatsError::OutOfMemory(message)) => return Err((FH_E_RANGE, message)),
    }
    Ok(stats)
}

/// vitalStats of a FASTA in memory (ABI 0.3; `Engine::vital_stats_bytes`):
/// its FHR header skipped, gzip/BGZF decoded. A framing rejection
/// (FH_STATS_REJECTED, one diagnostic) and data without statistics
/// (FH_STATS_NO_STATS, the reference's message without its `--stats-from: `
/// prefix) are FH_OK. Memory that runs out is FH_E_RANGE (a call failure,
/// not a verdict), not an abort.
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
/// a file that cannot be opened is FH_E_IO. Memory that runs out is
/// FH_E_RANGE (a call failure, not a verdict), not an abort.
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
/// its message (borrowed) and whether the engine cannot give the check as
/// the reference does (`inexact`, 1 or 0): a message that is the engine's
/// text, or an FH_HR_SCHEMA verdict judged on a header number Python reads
/// as another value (`python-number`), where `ok` itself can differ. A
/// caller that must behave as the reference falls back for any inexact
/// check. FH_E_RANGE unless FH_HEADER_REPORT_OK.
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

// ---------------------------------------------------------------- W6 (ABI 0.5)

/// Write `v` through `out` (checked non-NULL by the caller).
fn diag_text_of(d: Option<&Diag>, field: i32, p: *mut *const u8, n: *mut usize) -> fh_rc {
    if p.is_null() || n.is_null() {
        return FH_E_NULL_ARG;
    }
    let Some(d) = d else {
        return FH_E_RANGE;
    };
    match d.text(field) {
        Ok(b) => unsafe { out_opt(b, p, n) },
        Err(rc) => rc,
    }
}

fn diag_int_of(d: Option<&Diag>, field: i32, v: *mut i64) -> fh_rc {
    if v.is_null() {
        return FH_E_NULL_ARG;
    }
    let Some(d) = d else {
        return FH_E_RANGE;
    };
    match d.int(field) {
        Ok(value) => {
            unsafe { *v = value };
            FH_OK
        }
        Err(rc) => rc,
    }
}

/// The engine handle of a call, or its error.
unsafe fn engine_of<'a>(e: *const fh_engine) -> Result<&'a fh_engine, (fh_rc, String)> {
    unsafe { handle(e, TAG_ENGINE, |x| x.tag) }
        .map_err(|rc| (rc, "invalid engine handle".to_owned()))
}

/// `*out = NULL`, or FH_E_NULL_ARG when `out` is NULL.
unsafe fn clear_out<T>(out: *mut *mut T) -> Result<(), (fh_rc, String)> {
    if out.is_null() {
        return Err((FH_E_NULL_ARG, "out is NULL".into()));
    }
    unsafe { *out = ptr::null_mut() };
    Ok(())
}

// ------------------------------------------------ SeqCol

/// SeqCol status (ABI 0.5): the collection was computed.
pub const FH_SEQCOL_COMPUTED: i32 = 0;
/// The strip stage refused the FASTA's framing or gzip stream: one
/// diagnostic (the reference, which knows no FHR framing, reads such input
/// as data).
pub const FH_SEQCOL_REJECTED: i32 = 1;
/// The FASTA is not UTF-8: `fh_seqcol_message` is the reference's text.
pub const FH_SEQCOL_NOT_UTF8: i32 = 2;
/// SeqCol attributes (ABI 0.5), for `fh_seqcol_level1`.
pub const FH_SEQCOL_NAMES: i32 = 0;
pub const FH_SEQCOL_LENGTHS: i32 = 1;
pub const FH_SEQCOL_SEQUENCES: i32 = 2;

/// A SeqCol result (ABI 0.5; `Engine::seqcol_reader`).
pub struct fh_seqcol {
    tag: u64,
    status: i32,
    digest: Option<Bytes>,
    level1: Option<[Bytes; 3]>,
    names: Vec<Bytes>,
    lengths: Vec<u64>,
    sequences: Vec<Bytes>,
    warnings: Vec<Bytes>,
    message: Option<Bytes>,
    diagnostic: Option<Diag>,
}

/// Test-only fault injection: make the next SeqCol result's conversion fail
/// as when memory runs out (process-wide; see `tests/fault_injection.rs`).
#[cfg(feature = "fault-injection")]
#[doc(hidden)]
pub fn test_fail_seqcol_conversion(fail: bool) {
    FAIL_SEQCOL_CONVERSION.store(fail, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(feature = "fault-injection")]
static FAIL_SEQCOL_CONVERSION: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `items` as NUL-terminated `Bytes`, moved and grown fallibly: `None`
/// when memory runs out (what was converted is dropped).
fn owned_bytes_list(items: Vec<String>) -> Option<Vec<Bytes>> {
    #[cfg(feature = "fault-injection")]
    if FAIL_SEQCOL_CONVERSION.load(std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    let mut out = Vec::new();
    out.try_reserve_exact(items.len()).ok()?;
    for item in items {
        let mut bytes = item.into_bytes();
        bytes.try_reserve_exact(1).ok()?;
        bytes.push(0);
        out.push(Bytes(bytes));
    }
    Some(out)
}

fn seqcol_result(result: Result<SeqCol, SeqColError>) -> Result<fh_seqcol, (fh_rc, String)> {
    let mut out = fh_seqcol {
        tag: TAG_SEQCOL,
        status: FH_SEQCOL_COMPUTED,
        digest: None,
        level1: None,
        names: Vec::new(),
        lengths: Vec::new(),
        sequences: Vec::new(),
        warnings: Vec::new(),
        message: None,
        diagnostic: None,
    };
    match result {
        Ok(collection) => {
            let level1 = collection.level1();
            out.digest = Some(Bytes::of(&level1.digest()));
            out.level1 = Some([
                Bytes::of(&level1.names),
                Bytes::of(&level1.lengths),
                Bytes::of(&level1.sequences),
            ]);
            let records = collection.names.len();
            // The names and identifiers are moved, not copied, each grown
            // by its NUL fallibly, so the collection is never held twice
            // and memory that runs out here is FH_E_RANGE, as in the engine.
            let SeqCol {
                names,
                lengths,
                sequences,
                warnings,
            } = collection;
            out.lengths = lengths;
            match (|| {
                Some((
                    owned_bytes_list(names)?,
                    owned_bytes_list(sequences)?,
                    owned_bytes_list(warnings)?,
                ))
            })() {
                Some((names, sequences, warnings)) => {
                    out.names = names;
                    out.sequences = sequences;
                    out.warnings = warnings;
                }
                None => {
                    drop(out);
                    return Err((
                        FH_E_RANGE,
                        format!(
                            "memory ran out holding the sequence collection's {records} \
                             records in the result; use a host with more memory"
                        ),
                    ));
                }
            }
        }
        Err(SeqColError::Framing(d) | SeqColError::Limit(d)) => {
            out.status = FH_SEQCOL_REJECTED;
            out.diagnostic = Some(project_diag(&d));
        }
        Err(SeqColError::Data(message)) => {
            out.status = FH_SEQCOL_NOT_UTF8;
            out.message = Some(Bytes::of(&message));
        }
        // Running out of memory is the host's condition, not the file's.
        Err(SeqColError::OutOfMemory(message)) => return Err((FH_E_RANGE, message)),
        Err(SeqColError::Engine(e)) => return Err(engine_failure(e)),
    }
    Ok(out)
}

/// The GA4GH SeqCol digests of a FASTA in memory (ABI 0.5;
/// `Engine::seqcol_bytes`): its FHR header skipped, gzip/BGZF decoded, the
/// records read as the reference (refget 0.14.0 / gtars 0.12.0) reads them.
/// A framing rejection (FH_SEQCOL_REJECTED) and input that is not UTF-8
/// (FH_SEQCOL_NOT_UTF8) are FH_OK. The result holds every record's name,
/// length and sequence digest: memory grows with the number of records and
/// the length of their names, never with the sequence, and is bounded by the
/// engine's seqcol_memory_bytes limit (FH_LIMIT_SEQCOL_MEMORY_BYTES, ABI 0.7; default
/// 2 GiB; 256 bytes per record plus twice its name; raise it with
/// fh_options_raise_limit), not by in_memory_decompressed_bytes; a
/// collection over it is FH_SEQCOL_REJECTED with the diagnostic
/// LIMIT.seqcol-memory-bytes, once the whole input was read. If
/// memory runs out below the limit, the call fails with FH_E_RANGE (a
/// condition of the host, not a verdict about the file), also when it runs
/// out moving the collection into the result.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_seqcol_bytes(
    e: *const fh_engine,
    data: *const u8,
    n: usize,
    out: *mut *mut fh_seqcol,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = engine_of(e)?;
            let input = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let result = seqcol_result(engine.engine.seqcol_bytes(input))?;
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

/// The SeqCol digests of a FASTA file, streamed (ABI 0.5; path as OS bytes;
/// `Engine::seqcol_reader`). Verdicts as `fh_engine_seqcol_bytes`; a file
/// that cannot be opened is FH_E_IO. Any readable file works, a FIFO
/// included (it is read once).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_seqcol_file(
    e: *const fh_engine,
    path: *const u8,
    n: usize,
    out: *mut *mut fh_seqcol,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = engine_of(e)?;
            let path = path_arg(path, n, "path")?;
            let file = std::fs::File::open(&path)
                .map_err(|e| (FH_E_IO, format!("{}: {e}", path.display())))?;
            let result = seqcol_result(engine.engine.seqcol_reader(file))?;
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

fn seqcol_of<'a>(r: *const fh_seqcol) -> Result<&'a fh_seqcol, fh_rc> {
    unsafe { handle(r, TAG_SEQCOL, |x| x.tag) }
}

/// The SeqCol status (FH_SEQCOL_COMPUTED, _REJECTED, _NOT_UTF8; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_status(r: *const fh_seqcol) -> i32 {
    plain(|| seqcol_of(r).map_or(-1, |x| x.status))
}

/// The level-0 (top-level) digest (borrowed); FH_E_RANGE unless computed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_digest(
    r: *const fh_seqcol,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.digest.as_ref(), p, n) },
        Err(rc) => rc,
    })
}

/// A level-1 digest (FH_SEQCOL_NAMES, _LENGTHS, _SEQUENCES; borrowed);
/// FH_E_RANGE unless computed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_level1(
    r: *const fh_seqcol,
    attribute: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        let x = match seqcol_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        let Some(level1) = x.level1.as_ref() else {
            return FH_E_RANGE;
        };
        match usize::try_from(attribute).ok().and_then(|i| level1.get(i)) {
            Some(b) => unsafe { out_opt(Some(b), p, n) },
            None => FH_E_INVALID_ARGUMENT,
        }
    })
}

/// Number of records (0 unless computed, or for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_count(r: *const fh_seqcol) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        seqcol_of(r).map_or(0, |x| x.names.len())
    }))
    .unwrap_or(0)
}

/// Record `i`'s name (borrowed; UTF-8, possibly empty or repeated).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_name_at(
    r: *const fh_seqcol,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.names.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// Record `i`'s length in bytes of sequence; FH_E_RANGE past the end.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_length_at(r: *const fh_seqcol, i: usize, v: *mut u64) -> fh_rc {
    plain(|| {
        let x = match seqcol_of(r) {
            Ok(x) => x,
            Err(rc) => return rc,
        };
        if v.is_null() {
            return FH_E_NULL_ARG;
        }
        match x.lengths.get(i) {
            Some(length) => {
                unsafe { *v = *length };
                FH_OK
            }
            None => FH_E_RANGE,
        }
    })
}

/// Record `i`'s refget sequence identifier (`SQ.` + sha512t24u; borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_sequence_at(
    r: *const fh_seqcol,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.sequences.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// Number of warnings about the reading (the lone-CR notice; 0 otherwise).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_warning_count(r: *const fh_seqcol) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        seqcol_of(r).map_or(0, |x| x.warnings.len())
    }))
    .unwrap_or(0)
}

/// One warning (borrowed).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_warning_at(
    r: *const fh_seqcol,
    i: usize,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.warnings.get(i), p, n) },
        Err(rc) => rc,
    })
}

/// The reference's message (borrowed); FH_E_RANGE unless FH_SEQCOL_NOT_UTF8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_message(
    r: *const fh_seqcol,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => unsafe { out_opt(x.message.as_ref(), p, n) },
        Err(rc) => rc,
    })
}

/// The framing diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER);
/// FH_E_RANGE unless FH_SEQCOL_REJECTED or absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_diag_text(
    r: *const fh_seqcol,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => diag_text_of(x.diagnostic.as_ref(), field, p, n),
        Err(rc) => rc,
    })
}

/// The framing diagnostic's integer fields (FH_DIAG_SEVERITY..; -1 absent);
/// FH_E_RANGE unless FH_SEQCOL_REJECTED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_diag_int(r: *const fh_seqcol, field: i32, v: *mut i64) -> fh_rc {
    plain(|| match seqcol_of(r) {
        Ok(x) => diag_int_of(x.diagnostic.as_ref(), field, v),
        Err(rc) => rc,
    })
}

/// Release a SeqCol result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_free(r: *mut fh_seqcol) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_SEQCOL {
            unsafe { (*r).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

// ------------------------------------------------ genomeReference D-08

/// genomeReference status (ABI 0.5): a comparison.
pub const FH_GENOME_REFERENCE_OK: i32 = 0;
/// The reference raises reading a genome: see `fh_genome_reference_raised`.
pub const FH_GENOME_REFERENCE_RAISED: i32 = 1;
/// An engine limit was reached reading a genome (the reference has none):
/// one diagnostic.
pub const FH_GENOME_REFERENCE_LIMIT: i32 = 2;

/// A genomeReference comparison (ABI 0.5; `Engine::genome_reference_result`).
pub struct fh_genome_reference {
    tag: u64,
    status: i32,
    genome_match: i32,
    detail: Bytes,
    matched: Vec<usize>,
    raised: Option<[Bytes; 2]>,
    raised_exact: bool,
    diagnostic: Option<Diag>,
}

fn genome_reference_out(
    result: Result<GenomeReferenceResult, HeaderReportError>,
) -> Result<fh_genome_reference, (fh_rc, String)> {
    let mut out = fh_genome_reference {
        tag: TAG_GENOME_REFERENCE,
        status: FH_GENOME_REFERENCE_OK,
        genome_match: FH_HR_MATCH_NONE,
        detail: Bytes::of(""),
        matched: Vec::new(),
        raised: None,
        raised_exact: false,
        diagnostic: None,
    };
    match result {
        Ok(r) => {
            out.genome_match = match r.status {
                GenomeMatch::Matched => FH_HR_MATCH_MATCHED,
                GenomeMatch::NotMatched => FH_HR_MATCH_NOT_MATCHED,
                GenomeMatch::NotChecked => FH_HR_MATCH_NOT_CHECKED,
            };
            out.detail = Bytes::of(&r.detail);
            out.matched = r.matched;
        }
        Err(HeaderReportError::Raised {
            python_type,
            message,
            message_exact,
        }) => {
            out.status = FH_GENOME_REFERENCE_RAISED;
            out.raised = Some([Bytes::of(&python_type), Bytes::of(&message)]);
            out.raised_exact = message_exact;
        }
        Err(HeaderReportError::Limit(d)) => {
            out.status = FH_GENOME_REFERENCE_LIMIT;
            out.diagnostic = Some(project_diag(&d));
        }
        Err(HeaderReportError::Engine(e)) => return Err(engine_failure(e)),
    }
    Ok(out)
}

/// The `genomeReference` check of `verify-links` (spec 007 D-08; ABI 0.5;
/// `Engine::genome_reference_result`), as Tools-Python
/// `cli.genome_reference_result(reference, parents)` decides it for genome
/// files read as `cli._parent(path)` reads them. No SeqCol digest is
/// computed: each supplied FHR genome's recorded `seqcol_id` (and
/// `accessionID.name`) is compared with the reference.
///
/// `ref_c` is FH_C_METADATA_JSON or FH_C_METADATA_YAML and `ref` a document
/// whose root is the `genomeReference` value (`Engine::read_document_value`:
/// UTF-8, the engine's reader and limits; unreadable is
/// FH_E_INVALID_ARGUMENT, and a reader limit reached is FH_OK with
/// FH_GENOME_REFERENCE_LIMIT, as a genome's is). `genomes` (NULL for none) holds each genome's
/// label (the path as the reference is given it; it appears in the detail)
/// and bytes, in order; its container is FH_C_AUTO for the reference's rule
/// (from the label's name: `fh_container_for_name`, possibly "unsupported
/// file type", which is never read) or FH_C_FASTA, FH_C_FHP_FASTA,
/// FH_C_GFA, FH_C_GFF3; a metadata container is FH_E_INVALID_ARGUMENT. A
/// comparison, a reference raise (FH_GENOME_REFERENCE_RAISED) and an engine
/// limit (FH_GENOME_REFERENCE_LIMIT) are FH_OK. A buffer genome is held in
/// memory by the caller for the call; a file slot (`fh_parent_set_add_file`,
/// ABI 0.6) is read in chunks during the call, in order: one that is not a
/// regular file is FH_E_INVALID_ARGUMENT, and one that cannot be opened or
/// read FH_E_IO, unless a genome before it already makes the reference
/// raise. The result owns copies of what it exposes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_genome_reference_result(
    e: *const fh_engine,
    ref_c: i32,
    reference: *const u8,
    ref_n: usize,
    genomes: *const fh_parent_set,
    out: *mut *mut fh_genome_reference,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = engine_of(e)?;
            let ref_container = match container(ref_c) {
                Some(c @ (Container::MetadataJson | Container::MetadataYaml)) => c,
                _ => {
                    return Err((
                        FH_E_INVALID_ARGUMENT,
                        "ref_c must be FH_C_METADATA_JSON or FH_C_METADATA_YAML".to_owned(),
                    ));
                }
            };
            let document = bytes_in(reference, ref_n).ok_or((
                FH_E_NULL_ARG,
                "reference is NULL with nonzero length".to_owned(),
            ))?;
            let value = match engine.engine.read_document_value(ref_container, document) {
                Ok(value) => value,
                Err(HeaderReportError::Engine(e)) => return Err(engine_failure(e)),
                Err(limit) => {
                    // A reader limit is the comparison's FH_GENOME_REFERENCE_LIMIT.
                    *out = Box::into_raw(Box::new(genome_reference_out(Err(limit))?));
                    return Ok(());
                }
            };
            let slots: &[ParentSlot] = if genomes.is_null() {
                &[]
            } else {
                &handle(genomes, TAG_PARENT_SET, |x| x.tag)
                    .map_err(|rc| (rc, "invalid parent set handle".to_owned()))?
                    .parents
            };
            let inputs = slots
                .iter()
                .map(|slot| {
                    let container = match slot.container {
                        Container::Auto => container_for_name(&slot.label),
                        c @ (Container::Fasta
                        | Container::FhpFasta
                        | Container::Gfa
                        | Container::Gff3) => Some(c),
                        _ => {
                            return Err((
                                FH_E_INVALID_ARGUMENT,
                                "a genome's container must be FH_C_AUTO, FH_C_FASTA, \
                                 FH_C_FHP_FASTA, FH_C_GFA or FH_C_GFF3"
                                    .to_owned(),
                            ));
                        }
                    };
                    Ok(GenomeSource {
                        label: &slot.label,
                        container,
                        source: slot.source(),
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            let result = genome_reference_out(
                engine
                    .engine
                    .genome_reference_result_sources(&value, &inputs),
            )?;
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

fn genome_reference_of<'a>(
    r: *const fh_genome_reference,
) -> Result<&'a fh_genome_reference, fh_rc> {
    unsafe { handle(r, TAG_GENOME_REFERENCE, |x| x.tag) }
}

fn genome_reference_ok<'a>(
    r: *const fh_genome_reference,
) -> Result<&'a fh_genome_reference, fh_rc> {
    let x = genome_reference_of(r)?;
    if x.status != FH_GENOME_REFERENCE_OK {
        return Err(FH_E_RANGE);
    }
    Ok(x)
}

/// The status (FH_GENOME_REFERENCE_OK, _RAISED, _LIMIT; -1 bad handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_status(r: *const fh_genome_reference) -> i32 {
    plain(|| genome_reference_of(r).map_or(-1, |x| x.status))
}

/// The verdict (FH_HR_MATCH_MATCHED, _NOT_MATCHED, _NOT_CHECKED) and the
/// reference's detail text (borrowed). FH_E_RANGE unless
/// FH_GENOME_REFERENCE_OK.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_match(
    r: *const fh_genome_reference,
    status: *mut i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| {
        if status.is_null() || p.is_null() || n.is_null() {
            return FH_E_NULL_ARG;
        }
        match genome_reference_ok(r) {
            Ok(x) => {
                unsafe {
                    *status = x.genome_match;
                    x.detail.out(p, n);
                }
                FH_OK
            }
            Err(rc) => rc,
        }
    })
}

/// Number of matching genomes (0 unless FH_GENOME_REFERENCE_OK).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_matched_count(r: *const fh_genome_reference) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        genome_reference_ok(r).map_or(0, |x| x.matched.len())
    }))
    .unwrap_or(0)
}

/// The `i`th matching genome's 0-based index in `genomes`, in call order
/// (the reference's matched paths, which `verify-links` counts as used).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_matched_at(
    r: *const fh_genome_reference,
    i: usize,
    index: *mut usize,
) -> fh_rc {
    plain(|| {
        if index.is_null() {
            return FH_E_NULL_ARG;
        }
        match genome_reference_ok(r) {
            Ok(x) => match x.matched.get(i) {
                Some(v) => {
                    unsafe { *index = *v };
                    FH_OK
                }
                None => FH_E_RANGE,
            },
            Err(rc) => rc,
        }
    })
}

/// What the reference raises (FH_HR_RAISED_TYPE: the Python exception type,
/// `YAMLError` for any PyYAML class; FH_HR_RAISED_MESSAGE: its text) and
/// whether the text is exactly the reference's (`exact`, 1 or 0; may be
/// NULL). FH_E_RANGE unless FH_GENOME_REFERENCE_RAISED.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_raised(
    r: *const fh_genome_reference,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
    exact: *mut i32,
) -> fh_rc {
    plain(|| {
        let x = match genome_reference_of(r) {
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

/// The limit diagnostic's text fields; FH_E_RANGE unless
/// FH_GENOME_REFERENCE_LIMIT or absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_diag_text(
    r: *const fh_genome_reference,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match genome_reference_of(r) {
        Ok(x) => diag_text_of(x.diagnostic.as_ref(), field, p, n),
        Err(rc) => rc,
    })
}

/// The limit diagnostic's integer fields (-1 absent); FH_E_RANGE unless
/// FH_GENOME_REFERENCE_LIMIT.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_diag_int(
    r: *const fh_genome_reference,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| match genome_reference_of(r) {
        Ok(x) => diag_int_of(x.diagnostic.as_ref(), field, v),
        Err(rc) => rc,
    })
}

/// Release a genomeReference result (NULL is a no-op).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_genome_reference_free(r: *mut fh_genome_reference) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_GENOME_REFERENCE {
            unsafe { (*r).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

// ------------------------------------------------ FHGM model checks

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
            unsafe { (*r).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

// ---------------------------------------------------------------- migrate (ABI 0.8)

/// Migrate status (ABI 0.8; contracts/migrate.md M3): valid under the
/// target contract and written (in memory, or to a temporary file that
/// `fh_migrated_commit` renames into place). Exit 0.
pub const FH_MIGRATE_MIGRATED: i32 = 0;
/// Already current: nothing applies (M3.3). Exit 0.
pub const FH_MIGRATE_UNCHANGED: i32 = 1;
/// The working record still violates the target contract (M7). Exit 3.
pub const FH_MIGRATE_NEEDS_INPUT: i32 = 2;
/// The input cannot be migrated as given (M4). Exit 1, or 4 when a
/// `LIMIT.*` diagnostic decided it.
pub const FH_MIGRATE_REFUSED: i32 = 3;

/// Diagnostic lists of an `fh_migrated` (ABI 0.8; M9): `diagnostics[]`
/// (errors: the refusal, or one `MIGRATE.needs-input` per need).
pub const FH_MIGRATE_DIAGNOSTICS: i32 = 0;
/// `warnings[]`: migrate's own and the target check's.
pub const FH_MIGRATE_WARNINGS: i32 = 1;
/// `source_warnings[]`: the warnings the source carried.
pub const FH_MIGRATE_SOURCE_WARNINGS: i32 = 2;

/// A migrate result (ABI 0.8; `Engine::migrate_bytes` or
/// `Engine::migrate_path`). Not thread-safe: `fh_migrated_commit` and
/// `fh_migrated_ledger_json` change it, so use it from one thread at a time.
pub struct fh_migrated {
    tag: u64,
    engine: Engine,
    status: i32,
    output: Option<Bytes>,
    report: Bytes,
    /// `FH_MIGRATE_DIAGNOSTICS`, `_WARNINGS`, `_SOURCE_WARNINGS`.
    lists: [Vec<Diag>; 3],
    entry: Option<LedgerEntry>,
    check_only: bool,
    /// A file result (`fh_engine_migrate_file`): commit applies.
    file: bool,
    /// A file result not yet committed (the pending output, if any).
    pending: Option<PathMigration>,
    /// `fh_migrated_commit` ran (whatever its outcome).
    committed: bool,
    /// `fh_migrated_commit` succeeded: a migrated file is in place.
    committed_ok: bool,
    /// `Migration::refused_by_limit` (exit 4).
    refused_by_limit: bool,
    /// The latest `fh_migrated_ledger_json` document.
    ledger: Option<Bytes>,
}

/// A file written beside its target and renamed into place (ABI 0.8;
/// `AtomicOutput`, contracts/migrate.md M10.6, M13.1). Not thread-safe.
pub struct fh_atomic_output {
    tag: u64,
    engine: Engine,
    /// `None` once committed (or once a commit failed).
    output: Option<AtomicOutput>,
}

/// Test-only fault injection: make the next migrate result's conversion
/// fail as when memory runs out (process-wide; see
/// `tests/fault_injection.rs`).
#[cfg(feature = "fault-injection")]
#[doc(hidden)]
pub fn test_fail_migrated_conversion(fail: bool) {
    FAIL_MIGRATED_CONVERSION.store(fail, std::sync::atomic::Ordering::SeqCst);
}

#[cfg(feature = "fault-injection")]
static FAIL_MIGRATED_CONVERSION: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// `snake_case` to `camelCase` (`report_version` is `reportVersion`).
fn camel_key(key: &str) -> String {
    let mut out = String::with_capacity(key.len());
    let mut upper = false;
    for c in key.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

/// The keys of `value`, when it is an object, in `camelCase`; its values
/// are kept as they are (record content is never re-cased, M9).
fn camel_keys(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(members) => serde_json::Value::Object(
            members
                .into_iter()
                .map(|(key, value)| (camel_key(&key), value))
                .collect(),
        ),
        other => other,
    }
}

/// Each item of an array through `f`.
fn each_item(
    value: serde_json::Value,
    f: impl Fn(serde_json::Value) -> serde_json::Value,
) -> serde_json::Value {
    match value {
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(f).collect())
        }
        other => other,
    }
}

/// A `needs[]` item in `camelCase`: its keys, its suggestions' keys and
/// their operations' keys (never a `value`'s content).
fn camel_need(need: serde_json::Value) -> serde_json::Value {
    let need = camel_keys(need);
    let serde_json::Value::Object(members) = need else {
        // Not an object: kept as it is, as `camel_keys` keeps it.
        return need;
    };
    serde_json::Value::Object(
        members
            .into_iter()
            .map(|(key, value)| {
                let value = if key == "suggestions" {
                    each_item(value, |suggestion| {
                        let suggestion = camel_keys(suggestion);
                        let serde_json::Value::Object(s) = suggestion else {
                            return suggestion;
                        };
                        serde_json::Value::Object(
                            s.into_iter()
                                .map(|(k, v)| {
                                    let v = if k == "operations" {
                                        each_item(v, camel_keys)
                                    } else {
                                        v
                                    };
                                    (k, v)
                                })
                                .collect(),
                        )
                    })
                } else {
                    value
                };
                (key, value)
            })
            .collect(),
    )
}

/// The M9 (or M9.2) document with the keys the document defines in
/// `camelCase`, as `Report::to_json` writes them (`reportVersion`,
/// `headerLine`, `ledgerEntry`): the C ABI's key style (contracts/migrate.md
/// M9, Tools#364). Record content (`source.schema`, `changes[].from` and
/// `to`, a suggestion's `value`), vocabulary values and any item that is
/// not an object are kept. It works on the engine's JSON value: no text round trip, so a
/// record as deep as the engine's limits allow is never re-parsed, and no
/// `snake_case` document can come back.
fn camel_document(snake: serde_json::Value) -> serde_json::Value {
    let serde_json::Value::Object(top) = snake else {
        return snake;
    };
    let top: serde_json::Map<String, serde_json::Value> = top
        .into_iter()
        .map(|(key, value)| {
            let value = match key.as_str() {
                "source" | "target" | "checksum" | "ledger_entry" | "error" | "provenance" => {
                    camel_keys(value)
                }
                "changes" | "source_warnings" | "warnings" | "diagnostics" => {
                    each_item(value, camel_keys)
                }
                "needs" => each_item(value, camel_need),
                _ => value,
            };
            (camel_key(&key), value)
        })
        .collect();
    serde_json::Value::Object(top)
}

/// A failed migrate call: its return code and the M9.2 error document
/// (`camelCase`).
fn migrate_failure(engine: &Engine, e: &MigrateError) -> (fh_rc, String) {
    let rc = match e {
        MigrateError::Usage { .. } => FH_E_INVALID_ARGUMENT,
        MigrateError::OutOfMemory { .. } => FH_E_RANGE,
        MigrateError::Engine { error, .. } => engine_error_code(error),
        _ => FH_E_INTERNAL,
    };
    (rc, camel_document(e.to_json_value(engine)).to_string())
}

/// An argument the engine never saw as a value (an unknown container, a
/// path that is empty, holds NUL or, off Unix, is not UTF-8; too many
/// ledger paths): the usage error `bad-options` (M6.5), with its M9.2
/// document.
fn migrate_bad_options(engine: &Engine, message: String) -> (fh_rc, String) {
    migrate_failure(engine, &MigrateError::bad_options(message))
}

/// Host misuse of a handle's state (a second commit, a commit of an
/// in-memory result, a write after a commit, the ledger of a result whose
/// output is not in place): `FH_E_STATE` with plain text, not a document.
/// It says nothing about the input, so it is no M9.2 `error`.
fn migrate_state(message: &str) -> (fh_rc, String) {
    (FH_E_STATE, message.to_owned())
}

/// Memory ran out copying the output, report or ledger for the C caller
/// (M12): the M9.2 document of an out-of-memory error, keeping what the
/// call had read. Only that final copy is fallible; building the documents
/// before it is not, and exhaustion there aborts.
fn migrate_conversion_failure(engine: &Engine, m: &Migration, message: &str) -> (fh_rc, String) {
    migrate_failure(engine, &MigrateError::out_of_memory_after(message, m))
}

fn migrate_container(engine: &Engine, c: i32) -> Result<Container, (fh_rc, String)> {
    container(c)
        .ok_or_else(|| migrate_bad_options(engine, format!("container {c} is not an FH_C_* value")))
}

/// The options document (M2); none (NULL, 0) is the defaults.
fn migrate_options(engine: &Engine, json: &[u8]) -> Result<MigrateOptions, (fh_rc, String)> {
    if json.is_empty() {
        return Ok(MigrateOptions::default());
    }
    MigrateOptions::from_json(engine, json).map_err(|e| migrate_failure(engine, &e))
}

/// `data` as NUL-terminated `Bytes`, moved and grown fallibly: `None` when
/// memory runs out.
fn owned_bytes(mut data: Vec<u8>) -> Option<Bytes> {
    #[cfg(feature = "fault-injection")]
    if FAIL_MIGRATED_CONVERSION.load(std::sync::atomic::Ordering::SeqCst) {
        return None;
    }
    data.try_reserve_exact(1).ok()?;
    data.push(0);
    Some(Bytes(data))
}

/// `text` as NUL-terminated `Bytes`, grown fallibly.
fn owned_text(text: String) -> Option<Bytes> {
    owned_bytes(text.into_bytes())
}

/// Project a migration for the C caller. `output` is the migrated bytes
/// (in-memory results only).
fn migrated_result(
    engine: &Engine,
    m: &Migration,
    output: Option<Vec<u8>>,
    check_only: bool,
    file: bool,
) -> Result<fh_migrated, (fh_rc, String)> {
    let status = match m.status {
        MigrateStatus::Migrated => FH_MIGRATE_MIGRATED,
        MigrateStatus::Unchanged => FH_MIGRATE_UNCHANGED,
        MigrateStatus::NeedsInput => FH_MIGRATE_NEEDS_INPUT,
        MigrateStatus::Refused => FH_MIGRATE_REFUSED,
        other => {
            return Err(migrate_failure(
                engine,
                &MigrateError::from(EngineError::Internal {
                    message: format!(
                        "migrate status {other} has no FH_MIGRATE_* value in this ABI"
                    ),
                }),
            ));
        }
    };
    let output = match output {
        Some(data) => Some(owned_bytes(data).ok_or_else(|| {
            migrate_conversion_failure(
                engine,
                m,
                "memory ran out handing the migrated output to the C caller; use a host with \
                 more memory, or migrate file to file",
            )
        })?),
        None => None,
    };
    let report =
        owned_text(camel_document(m.to_json_value(engine)).to_string()).ok_or_else(|| {
            migrate_conversion_failure(
                engine,
                m,
                "memory ran out handing the migrate report to the C caller",
            )
        })?;
    let project = |list: &[Diagnostic]| list.iter().map(project_diag).collect::<Vec<_>>();
    Ok(fh_migrated {
        tag: TAG_MIGRATED,
        engine: engine.clone(),
        status,
        output,
        report,
        lists: [
            project(&m.diagnostics),
            project(&m.warnings),
            project(&m.source_warnings),
        ],
        entry: m.ledger_entry.clone(),
        check_only,
        file,
        pending: None,
        committed: false,
        committed_ok: false,
        refused_by_limit: m.refused_by_limit(),
        ledger: None,
    })
}

/// An optional path argument: NULL (with length 0) is none.
unsafe fn migrate_path_arg(
    engine: &Engine,
    p: *const u8,
    n: usize,
    what: &str,
) -> Result<Option<std::path::PathBuf>, (fh_rc, String)> {
    if p.is_null() {
        if n != 0 {
            return Err((FH_E_NULL_ARG, format!("{what} is NULL with nonzero length")));
        }
        return Ok(None);
    }
    let bytes = unsafe { std::slice::from_raw_parts(p, n) };
    os_path(bytes, what)
        .map(Some)
        .map_err(|(_, message)| migrate_bad_options(engine, message))
}

/// The named paths of one call (M1, M13.1) from the C arguments.
#[allow(clippy::too_many_arguments)]
unsafe fn migrate_paths(
    engine: &Engine,
    in_path: *const u8,
    in_n: usize,
    out_path: *const u8,
    out_n: usize,
    report_path: *const u8,
    report_n: usize,
    ledger_paths: *const *const u8,
    ledger_lens: *const usize,
    ledger_count: usize,
    patch_path: *const u8,
    patch_n: usize,
) -> Result<MigratePaths, (fh_rc, String)> {
    let input = unsafe { migrate_path_arg(engine, in_path, in_n, "in_path")? }
        .ok_or((FH_E_NULL_ARG, "in_path is NULL".to_owned()))?;
    let mut paths = MigratePaths::new(input);
    paths.output = unsafe { migrate_path_arg(engine, out_path, out_n, "out_path")? };
    paths.report = unsafe { migrate_path_arg(engine, report_path, report_n, "report_path")? };
    paths.patch = unsafe { migrate_path_arg(engine, patch_path, patch_n, "patch_path")? };
    if ledger_count > isize::MAX as usize / 8 {
        return Err(migrate_bad_options(
            engine,
            format!("ledger_count {ledger_count} is not a length of two arrays"),
        ));
    }
    if ledger_count > 0 {
        if ledger_paths.is_null() || ledger_lens.is_null() {
            return Err((
                FH_E_NULL_ARG,
                "ledger_paths or ledger_lens is NULL with a nonzero ledger_count".to_owned(),
            ));
        }
        let pointers = unsafe { std::slice::from_raw_parts(ledger_paths, ledger_count) };
        let lengths = unsafe { std::slice::from_raw_parts(ledger_lens, ledger_count) };
        for (i, (&p, &len)) in pointers.iter().zip(lengths).enumerate() {
            let what = format!("ledger path {i}");
            let path = unsafe { migrate_path_arg(engine, p, len, &what)? }
                .ok_or((FH_E_NULL_ARG, format!("{what} is NULL")))?;
            paths.ledgers.push(path);
        }
    }
    Ok(paths)
}

/// Migrate an input held in memory (ABI 0.8; `Engine::migrate_bytes`,
/// contracts/migrate.md M2, M3). `container` is any `FH_C_*` value
/// (`FH_C_AUTO` sniffs a file from its content). A file input may be
/// plain, gzip or BGZF; the output is plain. `options_json` is the M2
/// options document (`snake_case`: `operations`, `edits`, `ledger`,
/// `check_only`, `label`); NULL with length 0 is the defaults. A status
/// (`FH_MIGRATE_*`) is `FH_OK` with a result; for `FH_MIGRATE_MIGRATED`
/// without `check_only`, `fh_migrated_output` holds the migrated bytes.
/// A failed call returns its code and sets `*err`: `FH_E_INVALID_ARGUMENT`
/// for a usage error (M6.5; an unknown container, an unreadable path or an
/// input that is a directory is `bad-options`), `FH_E_IO`, `FH_E_RANGE`
/// when memory runs out where the engine reports it (M12) or copying the
/// output or report for the C caller (building the report itself is not
/// fallible), `FH_E_INTERNAL`. `fh_error_message` is then the M9.2 error
/// document in `camelCase`, except that `FH_E_NULL_ARG`,
/// `FH_E_INVALID_HANDLE` and an `FH_E_INTERNAL` from a panic in the C
/// layer itself (outside the engine) are plain text, as in every other
/// call. This call never returns `FH_E_STATE`. Engine limits are the engine's
/// options (`fh_options_set_limit`, `fh_options_raise_limit`).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_migrate_bytes(
    e: *const fh_engine,
    container: i32,
    input: *const u8,
    n: usize,
    options_json: *const u8,
    options_n: usize,
    out: *mut *mut fh_migrated,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = &engine_of(e)?.engine;
            let input = bytes_in(input, n).ok_or((
                FH_E_NULL_ARG,
                "input is NULL with nonzero length".to_owned(),
            ))?;
            let options_json = bytes_in(options_json, options_n).ok_or((
                FH_E_NULL_ARG,
                "options_json is NULL with nonzero length".to_owned(),
            ))?;
            let container = migrate_container(engine, container)?;
            let options = migrate_options(engine, options_json)?;
            let mut m = engine
                .migrate_bytes(container, input, &options)
                .map_err(|e| migrate_failure(engine, &e))?;
            let output = m.output.take();
            let result = migrated_result(engine, &m, output, options.check_only, false)?;
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

/// Migrate a file (ABI 0.8; `Engine::migrate_path`, contracts/migrate.md
/// M13.1). Paths are OS bytes (UTF-8 off Unix) as pointer plus length; an
/// optional path is NULL with length 0. `in_path` is read twice in bounded
/// memory and never written. `out_path` is NULL exactly when the options
/// set `check_only` (otherwise a usage error, `bad-options`). The report,
/// ledger and patch paths are for the same-file check only: the engine
/// never opens them. `fh_migrate_check_paths` runs first, then the opened
/// input is checked again. For `FH_MIGRATE_MIGRATED` the output is written
/// and synced to a temporary file beside `out_path`; `fh_migrated_commit`
/// renames it into place, and `fh_migrated_free` without a commit deletes
/// it. Errors as `fh_engine_migrate_bytes`; a file that cannot be read or
/// written is `FH_E_IO`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_migrate_file(
    e: *const fh_engine,
    container: i32,
    in_path: *const u8,
    in_n: usize,
    out_path: *const u8,
    out_n: usize,
    report_path: *const u8,
    report_n: usize,
    ledger_paths: *const *const u8,
    ledger_lens: *const usize,
    ledger_count: usize,
    patch_path: *const u8,
    patch_n: usize,
    options_json: *const u8,
    options_n: usize,
    out: *mut *mut fh_migrated,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = &engine_of(e)?.engine;
            let options_json = bytes_in(options_json, options_n).ok_or((
                FH_E_NULL_ARG,
                "options_json is NULL with nonzero length".to_owned(),
            ))?;
            let paths = migrate_paths(
                engine,
                in_path,
                in_n,
                out_path,
                out_n,
                report_path,
                report_n,
                ledger_paths,
                ledger_lens,
                ledger_count,
                patch_path,
                patch_n,
            )?;
            let container = migrate_container(engine, container)?;
            let options = migrate_options(engine, options_json)?;
            let pm = engine
                .migrate_path(container, &paths, &options)
                .map_err(|e| migrate_failure(engine, &e))?;
            let mut result =
                migrated_result(engine, &pm.migration, None, options.check_only, true)?;
            result.pending = Some(pm);
            *out = Box::into_raw(Box::new(result));
            Ok(())
        })
    }
}

fn migrated_of<'a>(r: *const fh_migrated) -> Result<&'a fh_migrated, fh_rc> {
    unsafe { handle(r, TAG_MIGRATED, |x| x.tag) }
}

/// The migrate status (`FH_MIGRATE_*`; -1 for an invalid handle).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_status(r: *const fh_migrated) -> i32 {
    plain(|| migrated_of(r).map_or(-1, |x| x.status))
}

/// Whether a `LIMIT.*` diagnostic decided an `FH_MIGRATE_REFUSED` (exit 4
/// rather than 1; M3, M9.1; `Migration::refused_by_limit`): 1 or 0, -1
/// for an invalid handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_refused_by_limit(r: *const fh_migrated) -> i32 {
    plain(|| migrated_of(r).map_or(-1, |x| i32::from(x.refused_by_limit)))
}

/// The migrated bytes (borrowed): `FH_MIGRATE_MIGRATED` from
/// `fh_engine_migrate_bytes` without `check_only`; FH_E_RANGE otherwise.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_output(
    r: *const fh_migrated,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match migrated_of(r) {
        Ok(x) => unsafe { out_opt(x.output.as_ref(), p, n) },
        Err(rc) => rc,
    })
}

/// The M9 result document (borrowed; `reportVersion` 1.0), with the keys
/// the document defines in `camelCase` (`reportVersion`, `ledgerEntry`,
/// `headerLine`), as `fh_result_json` writes a report. Record content and
/// vocabulary values are never re-cased. Equal to the PyO3 and Wasm
/// documents modulo key style (contracts/migrate.md M9, M14.4).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_report_json(
    r: *const fh_migrated,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match migrated_of(r) {
        Ok(x) => unsafe { out_opt(Some(&x.report), p, n) },
        Err(rc) => rc,
    })
}

/// Number of diagnostics in `list` (`FH_MIGRATE_DIAGNOSTICS`,
/// `FH_MIGRATE_WARNINGS`, `FH_MIGRATE_SOURCE_WARNINGS`; 0 for an invalid
/// handle or list).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_diagnostic_count(r: *const fh_migrated, list: i32) -> usize {
    catch_unwind(AssertUnwindSafe(|| {
        migrated_of(r)
            .ok()
            .and_then(|x| usize::try_from(list).ok().and_then(|l| x.lists.get(l)))
            .map_or(0, Vec::len)
    }))
    .unwrap_or(0)
}

fn migrated_diag<'a>(
    r: *const fh_migrated,
    list: i32,
    i: usize,
) -> Result<Option<&'a Diag>, fh_rc> {
    let x = migrated_of(r)?;
    let list = usize::try_from(list)
        .ok()
        .and_then(|l| x.lists.get(l))
        .ok_or(FH_E_INVALID_ARGUMENT)?;
    Ok(list.get(i))
}

/// A diagnostic's text fields (FH_DIAG_CODE..FH_DIAG_JSON_POINTER) in
/// `list`; FH_E_RANGE if absent.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_diag_text(
    r: *const fh_migrated,
    list: i32,
    i: usize,
    field: i32,
    p: *mut *const u8,
    n: *mut usize,
) -> fh_rc {
    plain(|| match migrated_diag(r, list, i) {
        Ok(d) => diag_text_of(d, field, p, n),
        Err(rc) => rc,
    })
}

/// A diagnostic's integer fields (FH_DIAG_SEVERITY..FH_DIAG_BYTE_LEN; -1
/// absent) in `list`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_diag_int(
    r: *const fh_migrated,
    list: i32,
    i: usize,
    field: i32,
    v: *mut i64,
) -> fh_rc {
    plain(|| match migrated_diag(r, list, i) {
        Ok(d) => diag_int_of(d, field, v),
        Err(rc) => rc,
    })
}

/// The ledger (M8) with this result's entry merged (borrowed until the
/// next `fh_migrated_ledger_json` on `r` or `fh_migrated_free`): the
/// `snake_case` ledger document, as every surface writes it. `ledger_in` is
/// the current ledger's text (NULL with length 0, or only white space, is
/// an empty ledger); it is read under the engine's `metadata_bytes` limit
/// and named `ledger_in` in messages. A result without a ledger entry
/// gives `ledger_in` normalised. FH_E_INVALID_ARGUMENT with the M9.2
/// document: a ledger that does not parse (`bad-ledger`), an entry that
/// conflicts with it (`ledger-conflict`, M8.1), and a ledger this engine
/// reads but cannot write back without dropping data (a later minor
/// `ledger_version`, or keys it does not know: `bad-ledger`; M8.3; give a
/// new ledger instead). FH_E_STATE, plain text: a `check_only` result (a
/// check writes no ledger; its would-be entry is in the report only,
/// M8.3), and a migrated file result whose `fh_migrated_commit` has not
/// succeeded (the entry names an output that is not in place). On failure
/// `*p` is NULL and `*n` 0.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_ledger_json(
    r: *mut fh_migrated,
    ledger_in: *const u8,
    ledger_in_n: usize,
    p: *mut *const u8,
    n: *mut usize,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            if p.is_null() || n.is_null() {
                return Err((FH_E_NULL_ARG, "p or n is NULL".to_owned()));
            }
            *p = ptr::null();
            *n = 0;
            let x = handle_mut(r, TAG_MIGRATED, |x| x.tag)
                .map_err(|rc| (rc, "invalid migrate result handle".to_owned()))?;
            let input = bytes_in(ledger_in, ledger_in_n).ok_or((
                FH_E_NULL_ARG,
                "ledger_in is NULL with nonzero length".to_owned(),
            ))?;
            if x.check_only {
                return Err(migrate_state(
                    "a check_only result writes no ledger: its would-be entry is in the report \
                     (ledgerEntry)",
                ));
            }
            if x.file && x.status == FH_MIGRATE_MIGRATED && !x.committed_ok {
                return Err(migrate_state(
                    "the migrated output is not in place: fh_migrated_commit must succeed \
                     before the ledger names it",
                ));
            }
            let fail = |e: MigrateError| migrate_failure(&x.engine, &e);
            let mut ledger = Ledger::from_json_with(&x.engine, input, "ledger_in").map_err(fail)?;
            if let Some(entry) = &x.entry {
                ledger.insert(entry.clone()).map_err(fail)?;
            }
            let text = ledger.rewrite_json().map_err(fail)?;
            let text = owned_text(text).ok_or_else(|| {
                fail(MigrateError::out_of_memory(
                    "memory ran out handing the ledger to the C caller",
                ))
            })?;
            text.out(p, n);
            x.ledger = Some(text);
            Ok(())
        })
    }
}

/// Rename a file result's output into place (M10.6). A result that is not
/// `FH_MIGRATE_MIGRATED`, or a `check_only` one, has no output: the commit
/// does nothing and returns FH_OK, so a host may always call it. The
/// output target is checked again first: one that has become the input
/// is the usage error `same-file` (FH_E_INVALID_ARGUMENT) and nothing is
/// renamed. A failure deletes the temporary file and leaves the target as
/// it was. A second commit (also after a failed one), and a commit of a
/// result from `fh_engine_migrate_bytes`, is FH_E_STATE with plain text and
/// changes nothing. FH_E_NULL_ARG and FH_E_INVALID_HANDLE are plain text
/// too; every other error carries the M9.2 document.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_commit(r: *mut fh_migrated, err: *mut *mut fh_error) -> fh_rc {
    unsafe {
        guarded(err, || {
            let x = handle_mut(r, TAG_MIGRATED, |x| x.tag)
                .map_err(|rc| (rc, "invalid migrate result handle".to_owned()))?;
            if !x.file {
                return Err(migrate_state(
                    "a result of fh_engine_migrate_bytes has no file to commit",
                ));
            }
            if x.committed {
                return Err(migrate_state(
                    "the result was already committed, or its commit failed",
                ));
            }
            x.committed = true;
            if let Some(pm) = x.pending.take() {
                pm.commit().map_err(|e| migrate_failure(&x.engine, &e))?;
            }
            x.committed_ok = true;
            Ok(())
        })
    }
}

/// Release a migrate result (NULL is a no-op). An uncommitted output's
/// temporary file is deleted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrated_free(r: *mut fh_migrated) {
    let _ = plain(|| {
        if !r.is_null() && unsafe { (*r).tag } == TAG_MIGRATED {
            unsafe { (*r).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(r) });
        }
        FH_OK
    });
}

/// Check the named paths of a call (ABI 0.8; `check_paths`,
/// contracts/migrate.md M13.1), with `fh_engine_migrate_file`'s path
/// arguments: paths that are the same file are the usage error
/// `same-file`, and output, ledger or report targets that are not regular
/// files or new paths are `bad-options` (both FH_E_INVALID_ARGUMENT with
/// the M9.2 document); a link loop is FH_E_IO. Nothing is opened for
/// writing. Hosts call it before anything else and again before each later
/// commit (the ledger, then the report). The engine only gives the error
/// document its provenance.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrate_check_paths(
    e: *const fh_engine,
    in_path: *const u8,
    in_n: usize,
    out_path: *const u8,
    out_n: usize,
    report_path: *const u8,
    report_n: usize,
    ledger_paths: *const *const u8,
    ledger_lens: *const usize,
    ledger_count: usize,
    patch_path: *const u8,
    patch_n: usize,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            let engine = &engine_of(e)?.engine;
            let paths = migrate_paths(
                engine,
                in_path,
                in_n,
                out_path,
                out_n,
                report_path,
                report_n,
                ledger_paths,
                ledger_lens,
                ledger_count,
                patch_path,
                patch_n,
            )?;
            check_paths(&paths).map_err(|e| migrate_failure(engine, &e))
        })
    }
}

/// Create a temporary file beside `target` (ABI 0.8; `AtomicOutput`,
/// contracts/migrate.md M13.1): symbolic links in `target` are resolved,
/// then `.NAME.fhmigrate-XXXXXX` is created with exclusive create and the
/// target's permission bits. A target that exists and is not a regular
/// file is `bad-options` (FH_E_INVALID_ARGUMENT); a temporary file that
/// cannot be created is FH_E_IO, and nothing is touched. Errors carry the
/// M9.2 document. `fh_atomic_output_free` without a commit deletes the
/// temporary file. Hosts write a report, a ledger or a compressed output
/// through it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_atomic_output_create(
    e: *const fh_engine,
    target: *const u8,
    target_n: usize,
    out: *mut *mut fh_atomic_output,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            clear_out(out)?;
            let engine = &engine_of(e)?.engine;
            let target = migrate_path_arg(engine, target, target_n, "target")?
                .ok_or((FH_E_NULL_ARG, "target is NULL".to_owned()))?;
            let output = AtomicOutput::create(&target).map_err(|e| migrate_failure(engine, &e))?;
            *out = Box::into_raw(Box::new(fh_atomic_output {
                tag: TAG_ATOMIC,
                engine: engine.clone(),
                output: Some(output),
            }));
            Ok(())
        })
    }
}

/// Append `n` bytes to the temporary file. FH_E_STATE (plain text) after a
/// commit, or after a failed one.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_atomic_output_write(
    a: *mut fh_atomic_output,
    data: *const u8,
    n: usize,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            let x = handle_mut(a, TAG_ATOMIC, |x| x.tag)
                .map_err(|rc| (rc, "invalid atomic output handle".to_owned()))?;
            let data = bytes_in(data, n)
                .ok_or((FH_E_NULL_ARG, "data is NULL with nonzero length".to_owned()))?;
            let Some(output) = x.output.as_mut() else {
                return Err(migrate_state(
                    "the atomic output was already committed, or its commit failed",
                ));
            };
            output
                .write_all(data)
                .map_err(|e| migrate_failure(&x.engine, &e))
        })
    }
}

/// Flush and sync the file, rename it over the target, then sync the
/// directory (Unix). A failure deletes the temporary file and leaves the
/// target as it was. A second commit (also after a failed one) is
/// FH_E_STATE (plain text) and changes nothing.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_atomic_output_commit(
    a: *mut fh_atomic_output,
    err: *mut *mut fh_error,
) -> fh_rc {
    unsafe {
        guarded(err, || {
            let x = handle_mut(a, TAG_ATOMIC, |x| x.tag)
                .map_err(|rc| (rc, "invalid atomic output handle".to_owned()))?;
            let Some(output) = x.output.take() else {
                return Err(migrate_state(
                    "the atomic output was already committed, or its commit failed",
                ));
            };
            output.commit().map_err(|e| migrate_failure(&x.engine, &e))
        })
    }
}

/// Release an atomic output (NULL is a no-op); without a commit its
/// temporary file is deleted.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_atomic_output_free(a: *mut fh_atomic_output) {
    let _ = plain(|| {
        if !a.is_null() && unsafe { (*a).tag } == TAG_ATOMIC {
            unsafe { (*a).tag = TAG_DEAD };
            drop(unsafe { Box::from_raw(a) });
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camel_keys_only_where_the_document_defines_them() {
        // Record content (`source.schema`, `changes[].from`/`to`, a
        // suggestion's `value`) and vocabulary values are never re-cased.
        let snake = r#"{"report_version":"1.0","operation":"migrate","status":"needs-input",
            "source":{"header_type":"FHR","schema":{"a_b":1},"schema_version":"2.1"},
            "checksum":{"before":null,"verified":false,"after":null},
            "changes":[{"kind":"operation","op":"add","pointer":"/x_y","from":{"c_d":[{"e_f":2}]},"to":"g_h"},
                       {"kind":"header-rewritten","lines_before":1,"lines_after":2,"bytes_before":3,"bytes_after":4}],
            "operations_applied":1,
            "needs":[{"pointer":"/taxon/uri","reason":"taxon-uri-missing","suggestions":[{"operations":[
                {"op":"add","path":"/i_j","value":{"k_l":1},"value_hint":"x_y"}],"mechanical":false}],
                "default":null,"cli":["--set /i_j=x"]}],
            "source_warnings":[{"code":"V8.earlier-major","header_line":1,"byte_offset":0,"json_pointer":"/schema"}],
            "warnings":[],"diagnostics":[],
            "ledger_entry":{"file":"a_b.fa","header_type":"FHR","old":"x","new":"y"},
            "output_bytes":0,"error":{"kind":"out-of-memory","code":null,"pointer":null,"message":"m_n"},
            "provenance":{"engine_version":"0","abi_version":"0.8","bundle_manifest_sha256":"z","profile_sha256":"w"}}"#;
        let camel = camel_document(serde_json::from_str(snake).unwrap());
        let expected: serde_json::Value = serde_json::from_str(
            r#"{"reportVersion":"1.0","operation":"migrate","status":"needs-input",
            "source":{"headerType":"FHR","schema":{"a_b":1},"schemaVersion":"2.1"},
            "checksum":{"before":null,"verified":false,"after":null},
            "changes":[{"kind":"operation","op":"add","pointer":"/x_y","from":{"c_d":[{"e_f":2}]},"to":"g_h"},
                       {"kind":"header-rewritten","linesBefore":1,"linesAfter":2,"bytesBefore":3,"bytesAfter":4}],
            "operationsApplied":1,
            "needs":[{"pointer":"/taxon/uri","reason":"taxon-uri-missing","suggestions":[{"operations":[
                {"op":"add","path":"/i_j","value":{"k_l":1},"valueHint":"x_y"}],"mechanical":false}],
                "default":null,"cli":["--set /i_j=x"]}],
            "sourceWarnings":[{"code":"V8.earlier-major","headerLine":1,"byteOffset":0,"jsonPointer":"/schema"}],
            "warnings":[],"diagnostics":[],
            "ledgerEntry":{"file":"a_b.fa","headerType":"FHR","old":"x","new":"y"},
            "outputBytes":0,"error":{"kind":"out-of-memory","code":null,"pointer":null,"message":"m_n"},
            "provenance":{"engineVersion":"0","abiVersion":"0.8","bundleManifestSha256":"z","profileSha256":"w"}}"#,
        )
        .unwrap();
        assert_eq!(camel, expected);
        // The key order is kept.
        let keys: Vec<&String> = camel.as_object().unwrap().keys().collect();
        assert_eq!(keys[0], "reportVersion");
        assert_eq!(keys[keys.len() - 1], "provenance");
        // A value that is not an object is returned as it is.
        assert_eq!(
            camel_document(serde_json::json!([1])),
            serde_json::json!([1])
        );
    }

    #[test]
    fn camel_key_spellings() {
        for (snake, camel) in [
            ("report_version", "reportVersion"),
            ("bundle_manifest_sha256", "bundleManifestSha256"),
            ("ledger_entry", "ledgerEntry"),
            ("status", "status"),
        ] {
            assert_eq!(camel_key(snake), camel);
        }
    }
}
