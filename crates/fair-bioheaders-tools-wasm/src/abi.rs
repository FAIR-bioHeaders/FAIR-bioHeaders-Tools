// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The module's exports (wasm32 only): linear-memory buffers in, result
//! handles out. See the crate README for the calling convention.
//!
//! - The host allocates input buffers with `fh_alloc`, writes them, passes
//!   `(ptr, len)` pairs and frees them with `fh_free`. A call never keeps a
//!   pointer to an input after it returns.
//! - Engines, streams and results are `u32` handles into a table owned by
//!   the module. Handles are never reused; an unknown, freed or wrong-kind
//!   handle is `FH_E_INVALID_HANDLE`, never undefined behaviour.
//! - Every call that can fail returns a result handle (never 0). Its `rc` is
//!   `FH_OK` or an `FH_E_*` code; its JSON is the result document, or the
//!   failure (`{"error", "code", "message"}`); its data is a binary output
//!   (a stripped payload, or a combine or convert output); its handle is a
//!   created engine or stream. When memory is full and the module has no
//!   reserve left, the call does nothing and returns one fixed `FH_E_RANGE`
//!   result ([`begin`]).
//!   Pointers returned by the result accessors stay valid until the result
//!   is freed.
//! - A panic traps (Wasm aborts on panic) after writing its message to
//!   standard error (`fd_write` on fd 2). The host reports the trap as
//!   `FH_E_INTERNAL` with that message and must discard the instance.

use crate::api::{self, Failure, rc};
use crate::oracle;
use fair_bioheaders_tools::{Engine, Verifier};
use std::alloc::{GlobalAlloc, Layout};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};

// ------------------------------------------------------ emergency room

/// The module's allocator: the system's, with a small emergency block held
/// back (review of #315). When an allocation of at most [`RELEASE_BYTES`]
/// fails, the block is released and the allocation tried again, so the few
/// small allocations that report a failure (its message, its JSON, the
/// result's table entry) never meet full memory, which would abort and
/// trap. A larger allocation never draws on it (review of #318: a stream's
/// fallible 64 KiB output buffer took the whole block, and the failure
/// that followed had nothing left for its message). It is taken back after
/// each call that returns a result ([`rearm`]), when memory allows; until
/// then a call has no emergency room.
struct Allocator;

/// The emergency block's size: far more than reporting a failure needs.
const EMERGENCY_BYTES: usize = 64 << 10;
/// The largest allocation the block is released for: reporting a failure
/// allocates far less, and what it serves leaves most of the block free.
const RELEASE_BYTES: usize = api::EMERGENCY_SERVES;
const EMERGENCY: Layout = match Layout::from_size_align(EMERGENCY_BYTES, 16) {
    Ok(layout) => layout,
    Err(_) => panic!("emergency layout"),
};
/// The block's address, 0 when it is not held (wasm32 is single-threaded;
/// an atomic keeps the static safe).
static EMERGENCY_BLOCK: AtomicUsize = AtomicUsize::new(0);

/// Release the emergency block for an allocation of `size` bytes that
/// failed; whether there was one to release.
fn release(size: usize) -> bool {
    if size > RELEASE_BYTES {
        return false;
    }
    match EMERGENCY_BLOCK.swap(0, Ordering::Relaxed) {
        0 => false,
        block => {
            unsafe { oracle::sys::dealloc(block as *mut u8, EMERGENCY) };
            true
        }
    }
}

/// Take the emergency block back if it was released and memory allows.
fn rearm() {
    unpark();
    if EMERGENCY_BLOCK.load(Ordering::Relaxed) == 0 {
        let block = unsafe { oracle::sys::alloc(EMERGENCY) };
        if !block.is_null() {
            EMERGENCY_BLOCK.store(block as usize, Ordering::Relaxed);
        }
    }
}

/// Whether the emergency block is held, taking it back first if it was
/// released and memory allows: a call that finds it spent and memory too
/// full to take it back stops as out of memory before its result, which
/// would otherwise meet full memory with no block to fall back on
/// (Tools#320).
pub(crate) fn emergency_block_held() -> bool {
    rearm();
    EMERGENCY_BLOCK.load(Ordering::Relaxed) != 0
}

// ------------------------------------------------------ inflater block

/// The layout of the gzip inflater's state (zlib-rs `inflate::init`: one
/// block of state and window). zlib-rs asserts that this allocation
/// succeeds (it has no fallible constructor), so it must not fail
/// (Tools#310). The engine reserves a block of exactly this layout and
/// frees it just before it makes an inflater, with no allocation in
/// between (`gzip::Decoder::try_new`), and the allocator hands that block
/// over: a freed block of this layout is kept ([`HANDOFF`]) until the next
/// allocator call, which gets it if it asks for this layout and otherwise
/// first returns it to the system. So the inflater's request cannot fail
/// once the reservation succeeded, and every other call meets the heap it
/// would have met had the block been freed at once (the system allocator
/// sees the requests it saw before, in the same order, but for a block
/// freed and asked for again at once).
const INFLATER: Layout = match Layout::from_size_align(
    fair_bioheaders_tools::gzip::INFLATER_BYTES,
    fair_bioheaders_tools::gzip::INFLATER_ALIGN,
) {
    Ok(layout) => layout,
    Err(_) => panic!("inflater layout"),
};
/// The kept inflater block's address, 0 when none is kept.
static HANDOFF: AtomicUsize = AtomicUsize::new(0);
/// How many requests a kept block has served (for `fh_test_inflater`).
static HANDED_OVER: AtomicUsize = AtomicUsize::new(0);

/// Return a kept inflater block to the system (before any allocator call
/// that does not take it).
fn unpark() {
    let block = HANDOFF.swap(0, Ordering::Relaxed);
    if block != 0 {
        unsafe { oracle::sys::dealloc(block as *mut u8, INFLATER) };
    }
}

/// A kept inflater block for a request of `layout`, or null (any kept
/// block is then returned to the system).
fn handed_over(layout: Layout) -> *mut u8 {
    if layout == INFLATER {
        let block = HANDOFF.swap(0, Ordering::Relaxed);
        if block != 0 {
            HANDED_OVER.fetch_add(1, Ordering::Relaxed);
            return block as *mut u8;
        }
    }
    unpark();
    std::ptr::null_mut()
}

unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let block = handed_over(layout);
        if !block.is_null() {
            return block;
        }
        let p = unsafe { oracle::sys::alloc(layout) };
        if p.is_null() && release(layout.size()) {
            unsafe { oracle::sys::alloc(layout) }
        } else {
            p
        }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let block = handed_over(layout);
        if !block.is_null() {
            unsafe { std::ptr::write_bytes(block, 0, layout.size()) };
            return block;
        }
        let p = unsafe { oracle::sys::alloc_zeroed(layout) };
        if p.is_null() && release(layout.size()) {
            unsafe { oracle::sys::alloc_zeroed(layout) }
        } else {
            p
        }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unpark();
        if layout == INFLATER {
            HANDOFF.store(p as usize, Ordering::Relaxed);
        } else {
            unsafe { oracle::sys::dealloc(p, layout) }
        }
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        unpark();
        let q = unsafe { oracle::sys::realloc(p, layout, new_size) };
        if q.is_null() && release(new_size) {
            unsafe { oracle::sys::realloc(p, layout, new_size) }
        } else {
            q
        }
    }
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

enum Object {
    Engine(Engine),
    Stream(Box<Verifier>),
    /// A chunked strip (`fh_strip_stream_*`).
    StripStream(Box<api::StripStream>),
    /// A chunked SeqCol (`fh_seqcol_stream_*`).
    SeqColStream(Box<api::SeqColStream>),
    /// A chunked vitalStats (`fh_vital_stats_stream_*`, interface 0.8).
    VitalStatsStream(Box<api::VitalStatsStream>),
    /// A chunked combine (`fh_combine_stream_*`, interface 0.9).
    CombineStream(Box<api::CombineStream>),
    /// A chunked convert (`fh_convert_stream_*`, interface 0.10).
    ConvertStream(Box<api::ConvertStream>),
    /// A chunked migrate (`fh_migrate_stream_*`, interface 0.12).
    MigrateStream(Box<api::MigrateStream>),
    /// A stream (either kind) that finish or a failed feed consumed: later
    /// calls are `FH_E_STATE`, as for a finished C stream.
    Finished,
    Result(Output),
}

struct Output {
    rc: i32,
    json: Vec<u8>,
    data: Vec<u8>,
    handle: u32,
}

/// A result as the accessors read it.
struct OutputRef<'a> {
    rc: i32,
    json: &'a [u8],
    data: &'a [u8],
    handle: u32,
}

thread_local! {
    static TABLE: RefCell<BTreeMap<u32, Object>> = const { RefCell::new(BTreeMap::new()) };
    static NEXT: Cell<u32> = const { Cell::new(1) };
}

fn insert(object: Object) -> u32 {
    let id = NEXT.with(|n| {
        let id = n.get();
        // 2^32 - 1 handles per instance; past that, refuse rather than reuse.
        assert!(id != u32::MAX, "handle space exhausted");
        n.set(id + 1);
        id
    });
    TABLE.with(|t| t.borrow_mut().insert(id, object));
    id
}

fn emit(result: Result<(String, Vec<u8>, u32), Failure>) -> u32 {
    let output = match result {
        Ok((json, data, handle)) => Output {
            rc: rc::OK,
            json: json.into_bytes(),
            data,
            handle,
        },
        Err(f) => Output {
            rc: f.code,
            json: f.to_json().into_bytes(),
            data: Vec::new(),
            handle: 0,
        },
    };
    let id = insert(Object::Result(output));
    // The export's last segment of room ends with its result stored.
    oracle::leave();
    rearm();
    id
}

/// The result of a call that finds memory full and the emergency block spent
/// ([`begin`]): a fixed handle to a fixed failure, since a result of its own
/// would need memory. No other handle is ever `u32::MAX` ([`insert`]), and
/// freeing it does nothing.
const NO_ROOM: u32 = u32::MAX;
static NO_ROOM_JSON: &[u8] = br#"{"error":"range","code":4,"message":"memory ran out before the call began; free results, streams or inputs, or use a host with more memory"}"#;
const _: () = assert!(rc::RANGE == 4);

/// [`begin`], and room for the call's first small blocks (specs/021: every
/// call but those PR-11 moves).
fn begin_in_room(export: &'static str) -> bool {
    if !begin(export) {
        return false;
    }
    let room = api::begin_call();
    if !room {
        oracle::leave();
    }
    room
}

/// Begin a call that returns a result: false when it must return
/// [`NO_ROOM`] at once, having touched nothing (its handles stay usable, and
/// the call may be made again once memory is free). An earlier call spent the
/// emergency block and memory is too full to take it back, so any small
/// allocation of this one could meet full memory and trap (specs/021 T088).
fn begin(export: &'static str) -> bool {
    // Before the export's first segment opens: a block taken back is not
    // the call's.
    let held = emergency_block_held();
    if held {
        oracle::enter(export);
    }
    held
}

fn json_only(result: Result<String, Failure>) -> u32 {
    emit(result.map(|j| (j, Vec::new(), 0)))
}

fn engine(e: u32) -> Result<Engine, Failure> {
    TABLE.with(|t| match t.borrow().get(&e) {
        Some(Object::Engine(engine)) => Ok(engine.clone()),
        _ => Err(Failure::new(rc::INVALID_HANDLE, "invalid engine handle")),
    })
}

/// The bytes at `(p, n)`; `n == 0` is empty whatever `p` is.
///
/// # Safety
/// `p..p+n` must be memory the host wrote (allocated by `fh_alloc`).
unsafe fn bytes<'a>(p: *const u8, n: usize) -> Result<&'a [u8], Failure> {
    if n == 0 {
        return Ok(&[]);
    }
    if p.is_null() {
        return Err(Failure::new(
            rc::NULL_ARG,
            "NULL pointer with nonzero length",
        ));
    }
    Ok(unsafe { std::slice::from_raw_parts(p, n) })
}

unsafe fn text<'a>(p: *const u8, n: usize, what: &str) -> Result<&'a str, Failure> {
    let raw = unsafe { bytes(p, n) }?;
    std::str::from_utf8(raw)
        .map_err(|_| Failure::new(rc::INVALID_ARGUMENT, format!("{what} is not UTF-8")))
}

// ------------------------------------------------------------- memory

/// Allocate `n` bytes (align 1) for the host to write an input into.
/// Returns 0 when `n` is 0, and also when the allocation cannot be made
/// (`n` above `isize::MAX`, 2^31 - 1 on wasm32, or linear memory cannot
/// grow): the host reports that as a call failure, and the instance stays
/// usable. Pointers and lengths are unsigned 32-bit values.
#[unsafe(no_mangle)]
pub extern "C" fn fh_alloc(n: usize) -> *mut u8 {
    if n == 0 {
        return std::ptr::null_mut();
    }
    match std::alloc::Layout::from_size_align(n, 1) {
        // A null return (memory.grow failed) is passed through, not
        // `handle_alloc_error`, which would abort and trap. The host's
        // buffers never take the emergency block (they come from the
        // system allocator directly; `fh_free` returns them there), after a
        // kept inflater block is returned to it.
        Ok(layout) => {
            unpark();
            unsafe { oracle::sys::alloc(layout) }
        }
        Err(_) => std::ptr::null_mut(),
    }
}

/// Free a buffer from `fh_alloc` (`n` is the size it was allocated with).
/// `(0, _)` and `(_, 0)` are no-ops.
///
/// # Safety
/// `p` must come from `fh_alloc(n)` and not have been freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_free(p: *mut u8, n: usize) {
    if p.is_null() || n == 0 {
        return;
    }
    let layout = std::alloc::Layout::from_size_align(n, 1).expect("allocation size");
    unpark();
    unsafe { oracle::sys::dealloc(p, layout) };
}

// ------------------------------------------------------------ versions

/// The Wasm interface version's major part.
#[unsafe(no_mangle)]
pub extern "C" fn fh_wasm_interface_major() -> u32 {
    api::WASM_INTERFACE.0
}

/// The Wasm interface version's minor part.
#[unsafe(no_mangle)]
pub extern "C" fn fh_wasm_interface_minor() -> u32 {
    api::WASM_INTERFACE.1
}

// -------------------------------------------------------------- results

fn with_output<T>(r: u32, f: impl FnOnce(OutputRef<'_>) -> T, absent: T) -> T {
    if r == NO_ROOM {
        return f(OutputRef {
            rc: rc::RANGE,
            json: NO_ROOM_JSON,
            data: &[],
            handle: 0,
        });
    }
    TABLE.with(|t| match t.borrow().get(&r) {
        Some(Object::Result(o)) => f(OutputRef {
            rc: o.rc,
            json: &o.json,
            data: &o.data,
            handle: o.handle,
        }),
        _ => absent,
    })
}

/// The result's `FH_OK` or `FH_E_*` code (`FH_E_INVALID_HANDLE` for a
/// handle that is not a live result).
#[unsafe(no_mangle)]
pub extern "C" fn fh_result_rc(r: u32) -> i32 {
    with_output(r, |o| o.rc, rc::INVALID_HANDLE)
}

/// The result's JSON (UTF-8), valid until the result is freed.
#[unsafe(no_mangle)]
pub extern "C" fn fh_result_json_ptr(r: u32) -> *const u8 {
    with_output(r, |o| o.json.as_ptr(), std::ptr::null())
}

/// The JSON's length in bytes (0 for a dead handle).
#[unsafe(no_mangle)]
pub extern "C" fn fh_result_json_len(r: u32) -> usize {
    with_output(r, |o| o.json.len(), 0)
}

/// The result's binary output (a stripped payload, or a combine or convert
/// output), valid until the result is freed.
#[unsafe(no_mangle)]
pub extern "C" fn fh_result_data_ptr(r: u32) -> *const u8 {
    with_output(r, |o| o.data.as_ptr(), std::ptr::null())
}

/// The binary output's length (0 when there is none).
#[unsafe(no_mangle)]
pub extern "C" fn fh_result_data_len(r: u32) -> usize {
    with_output(r, |o| o.data.len(), 0)
}

/// The engine or stream handle a successful `fh_engine_new` or
/// `fh_stream_new` created (0 otherwise).
#[unsafe(no_mangle)]
pub extern "C" fn fh_result_handle(r: u32) -> u32 {
    with_output(r, |o| o.handle, 0)
}

/// Release a result (a dead or non-result handle is a no-op).
#[unsafe(no_mangle)]
pub extern "C" fn fh_result_free(r: u32) {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        if matches!(t.get(&r), Some(Object::Result(_))) {
            t.remove(&r);
        }
    });
}

// --------------------------------------------------------------- engine

/// Build an engine from options JSON (`(0, 0)` for the defaults; see
/// `api::engine_new`). The engine is `fh_result_handle` of the result.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_engine_new(p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_engine_new") {
        return NO_ROOM;
    }
    let result = unsafe { bytes(p, n) }
        .and_then(api::engine_new)
        .map(|engine| {
            let handle = insert(Object::Engine(engine));
            (format!("{{\"engine\":{handle}}}"), Vec::new(), handle)
        });
    emit(result)
}

/// Release an engine (streams made from it stay usable).
#[unsafe(no_mangle)]
pub extern "C" fn fh_engine_free(e: u32) {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        if matches!(t.get(&e), Some(Object::Engine(_))) {
            t.remove(&e);
        }
    });
}

/// Versions, capabilities and provenance.
#[unsafe(no_mangle)]
pub extern "C" fn fh_engine_info(e: u32) -> u32 {
    if !begin("fh_engine_info") {
        return NO_ROOM;
    }
    json_only(engine(e).map(|engine| api::info(&engine)))
}

// --------------------------------------------------------------- verify

/// Validate (`op` 0) or verify (`op` 1) one input held whole; the JSON is
/// the report.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_verify_bytes(e: u32, op: i32, c: i32, p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_verify_bytes") {
        return NO_ROOM;
    }
    json_only(
        engine(e).and_then(|engine| api::verify_bytes(&engine, op, c, unsafe { bytes(p, n) }?)),
    )
}

/// Start a chunked read; the stream is `fh_result_handle` of the result.
/// Its memory is bounded (interface 0.10): a feed or the finish that runs
/// out is `FH_E_RANGE` and finishes the stream.
#[unsafe(no_mangle)]
pub extern "C" fn fh_stream_new(e: u32, op: i32, c: i32) -> u32 {
    if !begin_in_room("fh_stream_new") {
        return NO_ROOM;
    }
    let result = engine(e)
        .and_then(|engine| api::stream_new(&engine, op, c))
        .map(|stream| {
            let handle = insert(Object::Stream(Box::new(stream)));
            (format!("{{\"stream\":{handle}}}"), Vec::new(), handle)
        });
    emit(result)
}

fn take_stream(s: u32) -> Result<Box<Verifier>, Failure> {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        match t.get(&s) {
            Some(Object::Stream(_)) => match t.insert(s, Object::Finished) {
                Some(Object::Stream(v)) => Ok(v),
                _ => unreachable!("checked above"),
            },
            Some(Object::Finished) => Err(Failure::new(rc::STATE, "the stream is finished")),
            _ => Err(Failure::new(rc::INVALID_HANDLE, "invalid stream handle")),
        }
    })
}

/// Feed a chunk: `{"progress": "need-more" | "complete"}`. A failed feed
/// finishes the stream.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_stream_feed(s: u32, p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_stream_feed") {
        return NO_ROOM;
    }
    let result = take_stream(s).and_then(|mut stream| {
        let chunk = unsafe { bytes(p, n) };
        let fed = chunk.and_then(|chunk| api::stream_feed(&mut stream, chunk));
        if fed.is_ok() {
            TABLE.with(|t| t.borrow_mut().insert(s, Object::Stream(stream)));
        }
        fed
    });
    json_only(result)
}

/// Finish the stream; the JSON is the report. The stream is then finished
/// (later calls are `FH_E_STATE`) but must still be freed.
#[unsafe(no_mangle)]
pub extern "C" fn fh_stream_finish(s: u32) -> u32 {
    if !begin_in_room("fh_stream_finish") {
        return NO_ROOM;
    }
    json_only(take_stream(s).and_then(|stream| api::stream_finish(*stream)))
}

/// Release a stream of any kind (verify, strip, SeqCol, vitalStats, combine,
/// convert or migrate), open or finished. A dead handle (already freed) is a no-op.
#[unsafe(no_mangle)]
pub extern "C" fn fh_stream_free(s: u32) {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        if matches!(
            t.get(&s),
            Some(
                Object::Stream(_)
                    | Object::StripStream(_)
                    | Object::SeqColStream(_)
                    | Object::VitalStatsStream(_)
                    | Object::CombineStream(_)
                    | Object::ConvertStream(_)
                    | Object::MigrateStream(_)
                    | Object::Finished
            )
        ) {
            t.remove(&s);
        }
    });
    // A decoder freed with the stream leaves no inflater block kept.
    unpark();
}

// -------------------------------------------------------- header report

/// The FHGFF3 header report of GFF3 bytes (`fh_engine_gff3_header_report`).
/// `genome_c` is -2 for no genome (the genome arguments are then ignored).
/// Otherwise it is the genome's container (`FH_C_FASTA`, `FH_C_FHP_FASTA`,
/// `FH_C_GFA`, `FH_C_GFF3`, or -1 for a name the reference does not read),
/// `(gl_p, gl_n)` its label (UTF-8, the path as given) and `(g_p, g_n)` its
/// bytes. (The C ABI marks "no genome" with a NULL label; a Wasm host cannot
/// tell NULL from an empty buffer, hence the code.)
///
/// # Safety
/// Every `(p, n)` pair must be a host-written buffer.
#[unsafe(no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn fh_gff3_header_report(
    e: u32,
    label_p: *const u8,
    label_n: usize,
    data_p: *const u8,
    data_n: usize,
    genome_c: i32,
    gl_p: *const u8,
    gl_n: usize,
    g_p: *const u8,
    g_n: usize,
) -> u32 {
    if !begin_in_room("fh_gff3_header_report") {
        return NO_ROOM;
    }
    let result = (|| {
        let engine = engine(e)?;
        let label = unsafe { text(label_p, label_n, "label") }?;
        let data = unsafe { bytes(data_p, data_n) }?;
        let genome = if genome_c == api::C_NO_GENOME {
            None
        } else {
            Some(api::Genome {
                label: unsafe { text(gl_p, gl_n, "genome_label") }?,
                container: genome_c,
                bytes: unsafe { bytes(g_p, g_n) }?,
            })
        };
        api::header_report(&engine, label, data, genome)
    })();
    json_only(result)
}

/// The container the reference reads a genome path as: `FH_C_FASTA`,
/// `FH_C_GFA`, `FH_C_GFF3`, -1 (unsupported), or -3
/// ([`api::C_INVALID_NAME`]) when the name is not UTF-8 (where the C ABI
/// returns `FH_E_INVALID_ARGUMENT`). -3 is distinct from -2, the header
/// report's "no genome".
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_container_for_name(p: *const u8, n: usize) -> i32 {
    match unsafe { text(p, n, "name") } {
        Ok(name) => api::container_for_name(name),
        Err(_) => api::C_INVALID_NAME,
    }
}

// ---------------------------------------------------------------- strip

/// Strip the header block, all-or-nothing; the payload is the result's
/// data (empty on a rejection). Memory that runs out holding the payload
/// is `FH_E_RANGE`.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_strip_bytes(e: u32, c: i32, p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_strip_bytes") {
        return NO_ROOM;
    }
    let result = engine(e)
        .and_then(|engine| api::strip_bytes(&engine, c, unsafe { bytes(p, n) }?))
        .map(|(json, data)| (json, data, 0));
    emit(result)
}

// --------------------------------------------------------- strip stream

/// Start a chunked strip; the stream is `fh_result_handle` of the result.
#[unsafe(no_mangle)]
pub extern "C" fn fh_strip_stream_new(e: u32, c: i32) -> u32 {
    if !begin_in_room("fh_strip_stream_new") {
        return NO_ROOM;
    }
    let result = engine(e)
        .and_then(|engine| api::strip_stream_new(&engine, c))
        .map(|stream| {
            let handle = insert(Object::StripStream(Box::new(stream)));
            (format!("{{\"stream\":{handle}}}"), Vec::new(), handle)
        });
    emit(result)
}

fn take_strip_stream(s: u32) -> Result<Box<api::StripStream>, Failure> {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        match t.get(&s) {
            Some(Object::StripStream(_)) => match t.insert(s, Object::Finished) {
                Some(Object::StripStream(v)) => Ok(v),
                _ => unreachable!("checked above"),
            },
            Some(Object::Finished) => Err(Failure::new(rc::STATE, "the stream is finished")),
            _ => Err(Failure::new(
                rc::INVALID_HANDLE,
                "invalid strip stream handle",
            )),
        }
    })
}

/// Feed a chunk to a chunked strip: `{"progress": "need-more" |
/// "rejected"}`, and the payload bytes it released as the result's data. A
/// rejection is a result (finish returns its document); a call failure
/// finishes the stream.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_strip_stream_feed(s: u32, p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_strip_stream_feed") {
        return NO_ROOM;
    }
    let result = take_strip_stream(s).and_then(|mut stream| {
        let fed =
            unsafe { bytes(p, n) }.and_then(|chunk| api::strip_stream_feed(&mut stream, chunk));
        if fed.is_ok() {
            TABLE.with(|t| t.borrow_mut().insert(s, Object::StripStream(stream)));
        }
        fed
    });
    emit(result.map(|(json, data)| (json, data, 0)))
}

/// Finish a chunked strip: the strip document, and the payload bytes still
/// held as the result's data. The stream is then finished but must still be
/// freed (`fh_stream_free`).
#[unsafe(no_mangle)]
pub extern "C" fn fh_strip_stream_finish(s: u32) -> u32 {
    if !begin_in_room("fh_strip_stream_finish") {
        return NO_ROOM;
    }
    let result = take_strip_stream(s).and_then(|stream| api::strip_stream_finish(*stream));
    emit(result.map(|(json, data)| (json, data, 0)))
}

// ------------------------------------------------------- SeqCol, vitalStats

/// The GA4GH sequence collection of a FASTA held whole (its FHR header
/// skipped, gzip/BGZF decoded); the JSON is the SeqCol document.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_bytes(e: u32, p: *const u8, n: usize) -> u32 {
    if !begin("fh_seqcol_bytes") {
        return NO_ROOM;
    }
    json_only(engine(e).and_then(|engine| {
        let input = unsafe { bytes(p, n) }?;
        start_room()?;
        api::seqcol_bytes(&engine, input)
    }))
}

/// Working room a whole-input SeqCol reserves and releases before it starts
/// (review of #315): its collection is allocated fallibly, but its first
/// small allocations are not, so with almost nothing left beside the input
/// the call is `FH_E_RANGE` rather than a trap.
const START_ROOM: usize = 256 << 10;

fn start_room() -> Result<(), Failure> {
    let mut room = Vec::<u8>::new();
    oracle::try_room(&mut room, START_ROOM, "start").map_err(|_| {
        Failure::new(
            rc::RANGE,
            format!(
                "memory ran out reserving room to start ({START_ROOM} bytes); use a host with \
                 more memory"
            ),
        )
    })
}

/// Start a chunked SeqCol; the stream is `fh_result_handle` of the result.
#[unsafe(no_mangle)]
pub extern "C" fn fh_seqcol_stream_new(e: u32) -> u32 {
    if !begin("fh_seqcol_stream_new") {
        return NO_ROOM;
    }
    let result = engine(e)
        .and_then(|engine| api::seqcol_stream_new(&engine))
        .map(|stream| {
            let handle = insert(Object::SeqColStream(Box::new(stream)));
            (format!("{{\"stream\":{handle}}}"), Vec::new(), handle)
        });
    emit(result)
}

fn take_seqcol_stream(s: u32) -> Result<Box<api::SeqColStream>, Failure> {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        match t.get(&s) {
            Some(Object::SeqColStream(_)) => match t.insert(s, Object::Finished) {
                Some(Object::SeqColStream(v)) => Ok(v),
                _ => unreachable!("checked above"),
            },
            Some(Object::Finished) => Err(Failure::new(rc::STATE, "the stream is finished")),
            _ => Err(Failure::new(
                rc::INVALID_HANDLE,
                "invalid SeqCol stream handle",
            )),
        }
    })
}

/// Feed a chunk to a chunked SeqCol (all of it is consumed):
/// `{"progress": "need-more" | "rejected"}`. A call failure finishes the
/// stream.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_seqcol_stream_feed(s: u32, p: *const u8, n: usize) -> u32 {
    if !begin("fh_seqcol_stream_feed") {
        return NO_ROOM;
    }
    let result = take_seqcol_stream(s).and_then(|mut stream| {
        let fed =
            unsafe { bytes(p, n) }.and_then(|chunk| api::seqcol_stream_feed(&mut stream, chunk));
        if fed.is_ok() {
            TABLE.with(|t| t.borrow_mut().insert(s, Object::SeqColStream(stream)));
        }
        fed
    });
    json_only(result)
}

/// Finish a chunked SeqCol: the SeqCol document. The stream is then
/// finished but must still be freed (`fh_stream_free`).
#[unsafe(no_mangle)]
pub extern "C" fn fh_seqcol_stream_finish(s: u32) -> u32 {
    // Not `begin`: with the block spent this call still gives its result, and
    // checks the block itself before the document (`api::computed_json`'s caller).
    oracle::enter("fh_seqcol_stream_finish");
    json_only(take_seqcol_stream(s).and_then(|stream| api::seqcol_stream_finish(*stream)))
}

/// `vitalStats` of a FASTA held whole (its FHR header skipped, gzip/BGZF
/// decoded); the JSON is the vitalStats document.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_vital_stats_bytes(e: u32, p: *const u8, n: usize) -> u32 {
    if !begin("fh_vital_stats_bytes") {
        return NO_ROOM;
    }
    json_only(engine(e).and_then(|engine| api::vital_stats_bytes(&engine, unsafe { bytes(p, n) }?)))
}

/// Start a chunked vitalStats (interface 0.8); the stream is
/// `fh_result_handle` of the result.
#[unsafe(no_mangle)]
pub extern "C" fn fh_vital_stats_stream_new(e: u32) -> u32 {
    if !begin("fh_vital_stats_stream_new") {
        return NO_ROOM;
    }
    let result = engine(e)
        .and_then(|engine| api::vital_stats_stream_new(&engine))
        .map(|stream| {
            let handle = insert(Object::VitalStatsStream(Box::new(stream)));
            (format!("{{\"stream\":{handle}}}"), Vec::new(), handle)
        });
    emit(result)
}

fn take_vital_stats_stream(s: u32) -> Result<Box<api::VitalStatsStream>, Failure> {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        match t.get(&s) {
            Some(Object::VitalStatsStream(_)) => match t.insert(s, Object::Finished) {
                Some(Object::VitalStatsStream(v)) => Ok(v),
                _ => unreachable!("checked above"),
            },
            Some(Object::Finished) => Err(Failure::new(rc::STATE, "the stream is finished")),
            _ => Err(Failure::new(
                rc::INVALID_HANDLE,
                "invalid vitalStats stream handle",
            )),
        }
    })
}

/// Feed a chunk to a chunked vitalStats (all of it is consumed):
/// `{"progress": "need-more" | "complete"}`. A call failure (`FH_E_RANGE`
/// when memory runs out, `FH_E_NULL_ARG`) finishes the stream: later calls
/// are `FH_E_STATE`, and it must still be freed.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_vital_stats_stream_feed(s: u32, p: *const u8, n: usize) -> u32 {
    if !begin("fh_vital_stats_stream_feed") {
        return NO_ROOM;
    }
    let result = take_vital_stats_stream(s).and_then(|mut stream| {
        let fed = unsafe { bytes(p, n) }
            .and_then(|chunk| api::vital_stats_stream_feed(&mut stream, chunk));
        if fed.is_ok() {
            TABLE.with(|t| t.borrow_mut().insert(s, Object::VitalStatsStream(stream)));
        }
        fed
    });
    json_only(result)
}

/// Finish a chunked vitalStats: the vitalStats document. The stream is
/// then finished but must still be freed (`fh_stream_free`).
#[unsafe(no_mangle)]
pub extern "C" fn fh_vital_stats_stream_finish(s: u32) -> u32 {
    if !begin("fh_vital_stats_stream_finish") {
        return NO_ROOM;
    }
    json_only(take_vital_stats_stream(s).and_then(|stream| api::vital_stats_stream_finish(*stream)))
}

// ------------------------------------------------------ combine, convert

/// Combine metadata with a sequence held whole (`fh_engine_combine_bytes`):
/// `meta_c` is a metadata container or a sequence container whose header
/// is read, `seq_c` the sequence's (`FH_C_FASTA`, `FH_C_FHP_FASTA`,
/// `FH_C_GFA` or `FH_C_GFF3`; gzip/BGZF allowed). The JSON is the combine
/// document and the output (plain) is the result's data, empty on a
/// rejection. Memory that runs out holding the output is `FH_E_RANGE`.
///
/// # Safety
/// Both `(p, n)` pairs must be host-written buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_combine_bytes(
    e: u32,
    meta_c: i32,
    meta_p: *const u8,
    meta_n: usize,
    seq_c: i32,
    seq_p: *const u8,
    seq_n: usize,
) -> u32 {
    if !begin_in_room("fh_combine_bytes") {
        return NO_ROOM;
    }
    let result = (|| {
        let engine = engine(e)?;
        let meta = unsafe { bytes(meta_p, meta_n) }?;
        let seq = unsafe { bytes(seq_p, seq_n) }?;
        api::combine_bytes(&engine, meta_c, meta, seq_c, seq)
    })();
    emit(result.map(|(json, data)| (json, data, 0)))
}

// -------------------------------------------------------- combine stream

/// Start a chunked combine (interface 0.9): `meta_c`, `(meta_p, meta_n)`
/// and `seq_c` as for `fh_combine_bytes`, without the sequence, which the
/// host feeds twice. The stream is `fh_result_handle` of the result; the
/// JSON is `{"stream": h, "progress": "need-more" | "rejected"}`
/// (`rejected`: the metadata does not read or its family does not fit the
/// container, and `fh_combine_stream_finish` returns its document).
///
/// # Safety
/// `(meta_p, meta_n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_combine_stream_new(
    e: u32,
    meta_c: i32,
    meta_p: *const u8,
    meta_n: usize,
    seq_c: i32,
) -> u32 {
    if !begin_in_room("fh_combine_stream_new") {
        return NO_ROOM;
    }
    let result = (|| {
        let engine = engine(e)?;
        let meta = unsafe { bytes(meta_p, meta_n) }?;
        api::combine_stream_new(&engine, meta_c, meta, seq_c)
    })()
    .map(|(stream, progress)| {
        let handle = insert(Object::CombineStream(Box::new(stream)));
        (
            format!("{{\"stream\":{handle},\"progress\":\"{progress}\"}}"),
            Vec::new(),
            handle,
        )
    });
    emit(result)
}

/// The combine stream `s`, taken out of the table (left `Finished`), after
/// the order check for `call`: a call failure from here on finishes it.
fn take_combine_stream(s: u32, call: api::CombineCall) -> Result<Box<api::CombineStream>, Failure> {
    let stream = TABLE.with(|t| {
        let mut t = t.borrow_mut();
        match t.get(&s) {
            Some(Object::CombineStream(_)) => match t.insert(s, Object::Finished) {
                Some(Object::CombineStream(v)) => Ok(v),
                _ => unreachable!("checked above"),
            },
            Some(Object::Finished) => Err(Failure::new(rc::STATE, "the stream is finished")),
            _ => Err(Failure::new(
                rc::INVALID_HANDLE,
                "invalid combine stream handle",
            )),
        }
    })?;
    stream.expect(call)?;
    Ok(stream)
}

fn put_combine_stream(s: u32, stream: Box<api::CombineStream>) {
    TABLE.with(|t| t.borrow_mut().insert(s, Object::CombineStream(stream)));
}

/// Pass 1: feed a chunk to hash (all of it is consumed): `{"progress":
/// "need-more" | "rejected"}`. A call failure (`FH_E_RANGE` when memory runs
/// out, `FH_E_NULL_ARG`, `FH_E_STATE` after the end of pass 1) finishes the
/// stream.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_combine_stream_hash(s: u32, p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_combine_stream_hash") {
        return NO_ROOM;
    }
    let result = take_combine_stream(s, api::CombineCall::Hash).and_then(|mut stream| {
        let fed =
            unsafe { bytes(p, n) }.and_then(|chunk| api::combine_stream_hash(&mut stream, chunk));
        if fed.is_ok() {
            put_combine_stream(s, stream);
        }
        fed
    });
    json_only(result)
}

/// The end of pass 1: `{"progress": "write" | "rejected"}`. The checksum is
/// computed and the stamped header validated; pass 2 follows.
#[unsafe(no_mangle)]
pub extern "C" fn fh_combine_stream_hash_end(s: u32) -> u32 {
    if !begin_in_room("fh_combine_stream_hash_end") {
        return NO_ROOM;
    }
    let result = take_combine_stream(s, api::CombineCall::HashEnd).and_then(|mut stream| {
        let ended = api::combine_stream_hash_end(&mut stream);
        if ended.is_ok() {
            put_combine_stream(s, stream);
        }
        ended
    });
    json_only(result)
}

/// Pass 2: feed a chunk to write: `{"progress": "need-more" | "rejected",
/// "consumed": k}`, and the output this call released as the result's data
/// (the header first). A call stops once it has released about 1 MiB, so
/// the host feeds `(p + k, n - k)` again until the chunk is consumed.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_combine_stream_write(s: u32, p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_combine_stream_write") {
        return NO_ROOM;
    }
    let result = take_combine_stream(s, api::CombineCall::Write).and_then(|mut stream| {
        let fed =
            unsafe { bytes(p, n) }.and_then(|chunk| api::combine_stream_write(&mut stream, chunk));
        if fed.is_ok() {
            put_combine_stream(s, stream);
        }
        fed
    });
    emit(result.map(|(json, data)| (json, data, 0)))
}

/// Finish a chunked combine: the combine document, and the last output
/// bytes as the result's data. A second pass that differs from the first is
/// `FH_E_INVALID_ARGUMENT`. The stream is then finished but must still be
/// freed (`fh_stream_free`).
#[unsafe(no_mangle)]
pub extern "C" fn fh_combine_stream_finish(s: u32) -> u32 {
    if !begin_in_room("fh_combine_stream_finish") {
        return NO_ROOM;
    }
    let result = take_combine_stream(s, api::CombineCall::Finish)
        .and_then(|stream| api::combine_stream_finish(*stream));
    emit(result.map(|(json, data)| (json, data, 0)))
}

/// Convert metadata held whole (`fh_engine_convert_bytes`): `from_c` is any
/// container but `FH_C_AUTO` (a sequence container's header is read),
/// `to_c` a metadata or sequence container. The JSON is the convert
/// document and the converted document is the result's data, empty on a
/// rejection. Memory that runs out is `FH_E_RANGE` (interface 0.10).
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_convert_bytes(
    e: u32,
    from_c: i32,
    p: *const u8,
    n: usize,
    to_c: i32,
) -> u32 {
    if !begin_in_room("fh_convert_bytes") {
        return NO_ROOM;
    }
    let result = engine(e)
        .and_then(|engine| api::convert_bytes(&engine, from_c, unsafe { bytes(p, n) }?, to_c))
        .map(|(json, data)| (json, data, 0));
    emit(result)
}

// -------------------------------------------------------- convert stream

/// Start a chunked convert (interface 0.10): `from_c` and `to_c` as for
/// `fh_convert_bytes`, without the input, which the host feeds. The stream
/// is `fh_result_handle` of the result.
#[unsafe(no_mangle)]
pub extern "C" fn fh_convert_stream_new(e: u32, from_c: i32, to_c: i32) -> u32 {
    if !begin_in_room("fh_convert_stream_new") {
        return NO_ROOM;
    }
    let result = engine(e)
        .and_then(|engine| api::convert_stream_new(&engine, from_c, to_c))
        .map(|stream| {
            let handle = insert(Object::ConvertStream(Box::new(stream)));
            (format!("{{\"stream\":{handle}}}"), Vec::new(), handle)
        });
    emit(result)
}

fn take_convert_stream(s: u32) -> Result<Box<api::ConvertStream>, Failure> {
    TABLE.with(|t| {
        let mut t = t.borrow_mut();
        match t.get(&s) {
            Some(Object::ConvertStream(_)) => match t.insert(s, Object::Finished) {
                Some(Object::ConvertStream(v)) => Ok(v),
                _ => unreachable!("checked above"),
            },
            Some(Object::Finished) => Err(Failure::new(rc::STATE, "the stream is finished")),
            _ => Err(Failure::new(
                rc::INVALID_HANDLE,
                "invalid convert stream handle",
            )),
        }
    })
}

/// Feed a chunk to a chunked convert (all of it is consumed):
/// `{"progress": "need-more" | "complete"}` (`complete`: the read failed,
/// and `fh_convert_stream_finish` gives the rejection). A call failure
/// (`FH_E_RANGE` when memory runs out, `FH_E_NULL_ARG`) finishes the stream.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_convert_stream_feed(s: u32, p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_convert_stream_feed") {
        return NO_ROOM;
    }
    let result = take_convert_stream(s).and_then(|mut stream| {
        let fed =
            unsafe { bytes(p, n) }.and_then(|chunk| api::convert_stream_feed(&mut stream, chunk));
        if fed.is_ok() {
            TABLE.with(|t| t.borrow_mut().insert(s, Object::ConvertStream(stream)));
        }
        fed
    });
    json_only(result)
}

/// Finish a chunked convert: `fh_convert_bytes`'s document for the
/// concatenated chunks, and the converted document as the result's data
/// (empty on a rejection). The stream is then finished but must still be
/// freed (`fh_stream_free`).
#[unsafe(no_mangle)]
pub extern "C" fn fh_convert_stream_finish(s: u32) -> u32 {
    if !begin_in_room("fh_convert_stream_finish") {
        return NO_ROOM;
    }
    let result = take_convert_stream(s).and_then(|stream| api::convert_stream_finish(*stream));
    emit(result.map(|(json, data)| (json, data, 0)))
}

// --------------------------------------------------------------- migrate

/// Migrate an input held whole (interface 0.12; `Engine::migrate_bytes`,
/// specs/020 contracts/migrate.md M13.2): `c` any `FH_C_*` value (an unknown
/// one is the usage error `bad-options`), `(opts_p, opts_n)` the options
/// document (`(0, 0)`: the defaults). The JSON is the M9 document
/// (`snake_case`); the output (`migrated` without `check_only`) is the
/// result's data. A failure's JSON carries the M9.2 document as
/// `document`.
///
/// # Safety
/// Both `(p, n)` pairs must be host-written buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrate_bytes(
    e: u32,
    c: i32,
    p: *const u8,
    n: usize,
    opts_p: *const u8,
    opts_n: usize,
) -> u32 {
    if !begin_in_room("fh_migrate_bytes") {
        return NO_ROOM;
    }
    let result = (|| {
        let engine = engine(e)?;
        let input = unsafe { bytes(p, n) }?;
        let options = unsafe { bytes(opts_p, opts_n) }?;
        api::migrate_bytes(&engine, c, input, options)
    })();
    emit(result.map(|(json, data)| (json, data, 0)))
}

/// Start a chunked migrate (interface 0.12): `c` and the options as for
/// `fh_migrate_bytes`, without the input, which the host feeds twice. The
/// stream is `fh_result_handle` of the result; the JSON is `{"stream": h}`.
///
/// # Safety
/// `(opts_p, opts_n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrate_stream_new(
    e: u32,
    c: i32,
    opts_p: *const u8,
    opts_n: usize,
) -> u32 {
    if !begin_in_room("fh_migrate_stream_new") {
        return NO_ROOM;
    }
    let result = (|| {
        let engine = engine(e)?;
        let options = unsafe { bytes(opts_p, opts_n) }?;
        api::migrate_stream_new(&engine, c, options)
    })()
    .map(|stream| {
        let handle = insert(Object::MigrateStream(Box::new(stream)));
        (format!("{{\"stream\":{handle}}}"), Vec::new(), handle)
    });
    emit(result)
}

/// The migrate stream `s`, taken out of the table (left `Finished`), after
/// the order check for `call`: a call failure from here on finishes it.
fn take_migrate_stream(s: u32, call: api::MigrateCall) -> Result<Box<api::MigrateStream>, Failure> {
    let stream = TABLE.with(|t| {
        let mut t = t.borrow_mut();
        match t.get(&s) {
            Some(Object::MigrateStream(_)) => match t.insert(s, Object::Finished) {
                Some(Object::MigrateStream(v)) => Ok(v),
                _ => unreachable!("checked above"),
            },
            Some(Object::Finished) => Err(Failure::new(rc::STATE, "the stream is finished")),
            _ => Err(Failure::new(
                rc::INVALID_HANDLE,
                "invalid migrate stream handle",
            )),
        }
    })?;
    stream.expect(call)?;
    Ok(stream)
}

fn put_migrate_stream(s: u32, stream: Box<api::MigrateStream>) {
    TABLE.with(|t| t.borrow_mut().insert(s, Object::MigrateStream(stream)));
}

/// Pass 1: feed a chunk to hash (all of it is consumed): `{"progress":
/// "need-more"}`. A call failure (`FH_E_RANGE` when memory runs out, a
/// usage error once the header block has ended, `FH_E_NULL_ARG`,
/// `FH_E_STATE` after the end of pass 1) finishes the stream.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrate_stream_hash(s: u32, p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_migrate_stream_hash") {
        return NO_ROOM;
    }
    let result = take_migrate_stream(s, api::MigrateCall::Hash).and_then(|mut stream| {
        let fed =
            unsafe { bytes(p, n) }.and_then(|chunk| api::migrate_stream_hash(&mut stream, chunk));
        if fed.is_ok() {
            put_migrate_stream(s, stream);
        }
        fed
    });
    json_only(result)
}

/// The end of pass 1: `{"progress": "write", "output_bytes": n}` (feed the
/// input again to `fh_migrate_stream_write`), or `{"progress": "done",
/// "document": {...}}` with the M9 document (no pass 2;
/// `fh_migrate_stream_finish` returns the document again).
#[unsafe(no_mangle)]
pub extern "C" fn fh_migrate_stream_hash_end(s: u32) -> u32 {
    if !begin_in_room("fh_migrate_stream_hash_end") {
        return NO_ROOM;
    }
    let result = take_migrate_stream(s, api::MigrateCall::HashEnd).and_then(|mut stream| {
        let ended = api::migrate_stream_hash_end(&mut stream);
        if ended.is_ok() {
            put_migrate_stream(s, stream);
        }
        ended
    });
    json_only(result)
}

/// Pass 2: feed a chunk to write: `{"progress": "need-more", "consumed":
/// k}`, and the output this call released as the result's data (the
/// header first). The host feeds `(p + k, n - k)` again until the chunk is
/// consumed. The output is provisional until `fh_migrate_stream_finish`
/// says `migrated`.
///
/// # Safety
/// `(p, n)` must be a host-written buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrate_stream_write(s: u32, p: *const u8, n: usize) -> u32 {
    if !begin_in_room("fh_migrate_stream_write") {
        return NO_ROOM;
    }
    let result = take_migrate_stream(s, api::MigrateCall::Write).and_then(|mut stream| {
        let fed =
            unsafe { bytes(p, n) }.and_then(|chunk| api::migrate_stream_write(&mut stream, chunk));
        if fed.is_ok() {
            put_migrate_stream(s, stream);
        }
        fed
    });
    emit(result.map(|(json, data)| (json, data, 0)))
}

/// Finish a chunked migrate: the M9 document, and the last output bytes as
/// the result's data (a metadata output whole). A second pass that differs
/// from the first is `refused` (`MIGRATE.input-changed`) with no data:
/// discard what the writes released. The stream is then finished but must
/// still be freed (`fh_stream_free`).
#[unsafe(no_mangle)]
pub extern "C" fn fh_migrate_stream_finish(s: u32) -> u32 {
    if !begin_in_room("fh_migrate_stream_finish") {
        return NO_ROOM;
    }
    let result = take_migrate_stream(s, api::MigrateCall::Finish)
        .and_then(|stream| api::migrate_stream_finish(*stream));
    emit(result.map(|(json, data)| (json, data, 0)))
}

/// The ledger (M8) with an entry merged (interface 0.12): `(ledger_p,
/// ledger_n)` the current ledger's text (empty: an empty ledger),
/// `(entry_p, entry_n)` a report's `ledger_entry` as JSON (empty or
/// `null`: none). The JSON is `{"ledger_bytes": n}` and the ledger
/// (`snake_case`) is the result's data.
///
/// # Safety
/// Both `(p, n)` pairs must be host-written buffers.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_migrate_ledger_merge(
    e: u32,
    ledger_p: *const u8,
    ledger_n: usize,
    entry_p: *const u8,
    entry_n: usize,
) -> u32 {
    if !begin_in_room("fh_migrate_ledger_merge") {
        return NO_ROOM;
    }
    let result = (|| {
        let engine = engine(e)?;
        let ledger = unsafe { bytes(ledger_p, ledger_n) }?;
        let entry = unsafe { bytes(entry_p, entry_n) }?;
        api::ledger_merge(&engine, ledger, entry)
    })();
    emit(result.map(|(json, data)| (json, data, 0)))
}

// --------------------------------------------------------- parent links

/// Bytes per parent in [`fh_verify_parent_links`]'s descriptor table.
const PARENT_DESCRIPTOR: usize = 20;

/// The host's descriptor table: per parent five little-endian u32s, the
/// label's pointer and length, the container code (as an i32), and the
/// data's pointer and length.
struct Descriptors<'a> {
    table: &'a [u8],
}

impl<'a> api::Parents<'a> for Descriptors<'a> {
    fn count(&self) -> usize {
        self.table.len() / PARENT_DESCRIPTOR
    }

    fn get(&self, i: usize) -> Result<api::Parent<'a>, Failure> {
        let word = |k: usize| {
            let at = i * PARENT_DESCRIPTOR + 4 * k;
            u32::from_le_bytes(self.table[at..at + 4].try_into().expect("4 bytes"))
        };
        let label =
            unsafe { bytes(word(0) as usize as *const u8, word(1) as usize) }.map_err(|f| {
                Failure::new(
                    f.code,
                    format!("parent {i}: label is NULL with nonzero length"),
                )
            })?;
        let data =
            unsafe { bytes(word(3) as usize as *const u8, word(4) as usize) }.map_err(|f| {
                Failure::new(
                    f.code,
                    format!("parent {i}: data is NULL with nonzero length"),
                )
            })?;
        Ok(api::Parent {
            label,
            container: word(2) as i32,
            bytes: data,
        })
    }
}

/// Verify the target's `derivedFrom` claims against the parents (rule C3;
/// `fh_engine_verify_parent_links` on bytes). `target_c` is the target's
/// container (`FH_C_AUTO` sniffs), `(t_p, t_n)` its bytes, `(d_p, d_n)` the
/// parents' descriptor table (20 bytes per parent: the label's pointer and
/// length, the container, the data's pointer and length, each a
/// little-endian u32; `d_n` a multiple of 20, `(0, 0)` for no parents) and
/// `flags` 0 or 1 (`FH_PL_REQUIRE_ALL`). Every buffer is the host's and is
/// only read during the call. The JSON is the parent-link document
/// (`api::parentlinks_document`). Memory that runs out is `FH_E_RANGE`.
///
/// # Safety
/// `(t_p, t_n)`, `(d_p, d_n)` and every buffer the table names must be
/// host-written memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_verify_parent_links(
    e: u32,
    target_c: i32,
    t_p: *const u8,
    t_n: usize,
    d_p: *const u8,
    d_n: usize,
    flags: u32,
) -> u32 {
    if !begin("fh_verify_parent_links") {
        return NO_ROOM;
    }
    let result = (|| {
        let engine = engine(e)?;
        let target = unsafe { bytes(t_p, t_n) }?;
        let table = unsafe { bytes(d_p, d_n) }?;
        if d_n % PARENT_DESCRIPTOR != 0 {
            return Err(Failure::new(
                rc::INVALID_ARGUMENT,
                format!("the parent table is {d_n} bytes, not a multiple of {PARENT_DESCRIPTOR}"),
            ));
        }
        api::verify_parent_links(&engine, target_c, target, &Descriptors { table }, flags)
    })();
    json_only(result)
}

// ----------------------------------------------------------------- FHGM

/// Bytes per predecessor in [`fh_fhgm_check_models`]'s descriptor table.
const PREDECESSOR_DESCRIPTOR: usize = 8;

/// The host's predecessor table: per predecessor two little-endian u32s,
/// the data's pointer and length. Judged (`check`) only after the flags and
/// the contract, as the C ABI checks `pred` after them.
struct PredecessorTable {
    p: *const u8,
    n: usize,
}

impl PredecessorTable {
    fn table(&self) -> &[u8] {
        // `check` passed: a non-empty table has a pointer.
        if self.n == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.p, self.n) }
        }
    }
}

impl<'a> api::Predecessors<'a> for PredecessorTable {
    fn check(&self) -> Result<(), Failure> {
        if self.n != 0 && self.p.is_null() {
            return Err(Failure::new(
                rc::NULL_ARG,
                "the predecessor table is NULL with nonzero length",
            ));
        }
        if self.n % PREDECESSOR_DESCRIPTOR != 0 {
            return Err(Failure::new(
                rc::INVALID_ARGUMENT,
                format!(
                    "the predecessor table is {} bytes, not a multiple of {PREDECESSOR_DESCRIPTOR}",
                    self.n
                ),
            ));
        }
        Ok(())
    }

    fn count(&self) -> usize {
        self.n / PREDECESSOR_DESCRIPTOR
    }

    fn get(&self, i: usize) -> Result<&'a [u8], Failure> {
        let table = self.table();
        let word = |k: usize| {
            let at = i * PREDECESSOR_DESCRIPTOR + 4 * k;
            u32::from_le_bytes(table[at..at + 4].try_into().expect("4 bytes"))
        };
        unsafe { bytes(word(0) as usize as *const u8, word(1) as usize) }.map_err(|f| {
            Failure::new(
                f.code,
                format!("predecessor {i} is NULL with nonzero length"),
            )
        })
    }
}

/// Run the selected FHGM model checks over one carrier's exact bytes
/// (`fh_engine_fhgm_check_models` on bytes; Tools-Python
/// `bioheaders.fhgm.check_models(data, predecessors)`). `(p, n)` is the
/// carrier as the reference's library receives it (already decompressed),
/// `(d_p, d_n)` the prior snapshots' descriptor table (8 bytes per
/// predecessor: the data's pointer and length, each a little-endian u32;
/// `d_n` a multiple of 8, `(0, 0)` for none), `contract` 0
/// (`FH_FHGM_NATIVE`) or 1 (`FH_FHGM_DRAFT`) and `flags` 0 or 1
/// (`FH_FHGM_ENABLED`), plus optional flag 4 for D4 evidence. Every buffer is the host's and is only read during
/// the call. The JSON is the FHGM document (`api::fhgm_document`). Memory
/// that runs out is `FH_E_RANGE`.
///
/// # Safety
/// `(p, n)`, `(d_p, d_n)` and every buffer the table names must be
/// host-written memory.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn fh_fhgm_check_models(
    e: u32,
    p: *const u8,
    n: usize,
    d_p: *const u8,
    d_n: usize,
    contract: i32,
    flags: u32,
) -> u32 {
    if !begin("fh_fhgm_check_models") {
        return NO_ROOM;
    }
    let result = (|| {
        let engine = engine(e)?;
        let data = unsafe { bytes(p, n) }
            .map_err(|f| Failure::new(f.code, "data is NULL with nonzero length"))?;
        let table = PredecessorTable { p: d_p, n: d_n };
        api::fhgm_check_models(&engine, data, &table, contract, flags)
    })();
    json_only(result)
}

// ------------------------------------------------------------- testing

/// Test only (`fault-injection`): panic inside the engine, so hosts can
/// check that a trap becomes `FH_E_INTERNAL`.
#[cfg(feature = "fault-injection")]
#[unsafe(no_mangle)]
pub extern "C" fn fh_test_panic(e: u32) -> u32 {
    json_only(engine(e).and_then(|engine| {
        engine.test_panic()?;
        Ok("{}".to_owned())
    }))
}

/// Test only (`fault-injection`): make a gzip decoder as the engine does
/// and report whether the inflater's allocation was the block the engine
/// reserved and freed just before (1), as `gzip::Decoder::try_new` and the
/// allocator's kept block intend (Tools#310), or not (0: the layout zlib-rs
/// asks for is no longer `gzip::INFLATER_BYTES`/`INFLATER_ALIGN`).
#[cfg(feature = "fault-injection")]
#[unsafe(no_mangle)]
pub extern "C" fn fh_test_inflater() -> u32 {
    unpark();
    let before = HANDED_OVER.load(Ordering::Relaxed);
    let decoder = fair_bioheaders_tools::gzip::Decoder::try_new();
    let served = HANDED_OVER.load(Ordering::Relaxed) - before;
    let made = decoder.is_ok();
    drop(decoder);
    unpark();
    u32::from(made && served == 1)
}

/// Test only (`room-oracle`, specs/021 R-01): how many reservations of room
/// were overrun since the last [`fh_test_room_report`], merged by export
/// and the reservation's `what` (0: every segment stayed within its room).
#[cfg(feature = "room-oracle")]
#[unsafe(no_mangle)]
pub extern "C" fn fh_test_room_violations() -> u32 {
    oracle::count()
}

/// Test only (`room-oracle`): the overrun reservations as JSON lines, one
/// per export and `what` (`{"export", "what", "reserved", "live_at_start",
/// "ceiling", "peak", "excess", "crossing", "at", "engine_rooms", "count"}`;
/// the segment with the largest excess; `at`: the crossings counted when
/// it first passed its ceiling), and a
/// last `{"dropped": n}` line when the oracle's table overflowed; then
/// cleared.
#[cfg(feature = "room-oracle")]
#[unsafe(no_mangle)]
pub extern "C" fn fh_test_room_report() -> u32 {
    let (violations, dropped) = oracle::drain();
    let mut out = String::new();
    for v in &violations {
        out.push_str(
            &serde_json::json!({
                "export": v.export,
                "what": v.what,
                "reserved": v.reserved,
                "live_at_start": v.live_at_start,
                "ceiling": v.ceiling,
                "peak": v.peak,
                "excess": v.excess(),
                "crossing": v.crossing,
                "at": v.at,
                "engine_rooms": v.engine_rooms,
                "count": v.count,
            })
            .to_string(),
        );
        out.push('\n');
    }
    if dropped > 0 {
        out.push_str(&format!("{{\"dropped\":{dropped}}}\n"));
    }
    json_only(Ok(out))
}

/// Test only (`room-oracle`): set the probe. With `k >= 0` the module
/// refuses the `k`-th *crossing* from now (0 is the first): the first block
/// in a segment of room that would take live bytes past what memory is
/// known to hold there (the room, the engine's rooms inside it, and every
/// earlier crossing that was had), as if memory ended there, and every
/// later block that would take live bytes past where memory then ended.
/// A call that then traps allocated a block infallibly: a real miss.
/// `k < 0` turns the probe off; either way the crossings count from 0
/// again.
#[cfg(feature = "room-oracle")]
#[unsafe(no_mangle)]
pub extern "C" fn fh_test_room_probe(k: i32) {
    oracle::probe(k);
}

/// Test only (`room-oracle`): the crossings since the probe was last set,
/// times 2, plus 1 if the probe refused its crossing.
#[cfg(feature = "room-oracle")]
#[unsafe(no_mangle)]
pub extern "C" fn fh_test_room_crossings() -> u32 {
    let (n, probed) = oracle::crossings();
    n.saturating_mul(2) | u32::from(probed)
}
