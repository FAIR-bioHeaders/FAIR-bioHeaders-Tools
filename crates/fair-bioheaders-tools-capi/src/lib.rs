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

// One module per part of the ABI. cbindgen writes fhcore.h in this order, so
// each pair stands alone: rustfmt sorts neighbouring lines.
mod config;
pub use config::*;

mod engine;
pub use engine::*;

mod result;
pub use result::*;

mod value;
pub use value::*;

mod stream;
pub use stream::*;

mod strip;
pub use strip::*;

mod parent_links;
pub use parent_links::*;

mod writers;
pub use writers::*;

mod header_report;
pub use header_report::*;

mod seqcol;
pub use seqcol::*;

mod genome_reference;
pub use genome_reference::*;

mod fhgm;
pub use fhgm::*;

mod migrate;
pub use migrate::*;

mod error;
pub use error::*;

use fair_bioheaders_tools::binding::document::{
    KeyStyle, MigrationDocument, Walk, write_file_for_nul, write_for_nul,
};
use fair_bioheaders_tools::binding::failure::{Failure, code, engine_code};
use fair_bioheaders_tools::binding::options;
use fair_bioheaders_tools::binding::room::no_reserve;
use fair_bioheaders_tools::binding::views::{LimitsView, ParentLinksView, ReportView};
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
// The binding layer's codes are these.
const _: () = {
    assert!(code::INVALID_ARGUMENT == FH_E_INVALID_ARGUMENT);
    assert!(code::RANGE == FH_E_RANGE);
    assert!(code::STATE == FH_E_STATE);
    assert!(code::IO == FH_E_IO);
    assert!(code::CANCELLED == FH_E_CANCELLED);
    assert!(code::INCOMPATIBLE == FH_E_INCOMPATIBLE);
    assert!(code::INTERNAL == FH_E_INTERNAL);
};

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

/// Mark a handle dead as it is freed, so that a second free or a late call is
/// likely to be refused. Volatile: the memory is released next, and a plain
/// write there may be optimised away.
fn mark_dead(tag: &mut u64) {
    // SAFETY: `tag` is a valid, exclusive reference.
    unsafe { std::ptr::write_volatile(tag, TAG_DEAD) };
}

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
    /// `text`, moved; a short text in its place (never a cut document) when
    /// memory for the NUL cannot be had.
    fn from_text(text: String) -> Bytes {
        let mut text = text.into_bytes();
        if text.try_reserve_exact(1).is_err() {
            drop(text);
            return Bytes::of("memory ran out handing the error to the C caller");
        }
        text.push(0);
        Bytes(text)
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

/// A document's text as NUL-terminated `Bytes`: counted, then written into a
/// buffer allocated fallibly.
fn document_bytes(doc: &impl Walk, style: KeyStyle) -> Result<Bytes, (fh_rc, String)> {
    let mut text = write_for_nul(doc, style).map_err(|f| (f.code, f.message))?;
    text.push(0);
    Ok(Bytes(text))
}

/// The message is moved, not copied: an M9.2 document can be large.
unsafe fn set_error(err: *mut *mut fh_error, code: fh_rc, message: String) -> fh_rc {
    if !err.is_null() {
        let boxed = Box::new(fh_error {
            tag: TAG_ERROR,
            code,
            message: Bytes::from_text(message),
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
        Ok(Err((code, message))) => unsafe { set_error(err, code, message) },
        Err(payload) => unsafe { set_error(err, FH_E_INTERNAL, panic_text(&payload)) },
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
