// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The room oracle (test only, the `room-oracle` feature; specs/021
//! research R-01, FR-014, SC-002): a measure, inside the module's own
//! allocator, of whether each reservation of room covered what the call
//! then allocated.
//!
//! - Live bytes: every block taken from or given back to the system
//!   allocator (wasi-libc's dlmalloc) is counted at what dlmalloc takes for
//!   it on wasm32 ([`chunk`]): the emergency block, a kept inflater block
//!   and the host's buffers included, since they hold memory too.
//! - A *segment* starts at each reservation of room (`reserve_room` and the
//!   reservations beside it in `api.rs` and `abi.rs`): the export, the
//!   reservation's `what`, the reserved bytes `b` and the live bytes `L0`
//!   when it was made. It ends at the next reservation (or a failed one) or
//!   at the end of the export call (its result stored in the table).
//!   Each export call opens one of 0 bytes first (`what` "no room reserved
//!   yet"), so what it allocates before any reservation is measured too;
//!   between calls (the host's `fh_alloc` and `fh_free`) nothing is.
//! - An *engine room*: the engine reserves and releases rooms of its own
//!   (`combine::reserve_room`, the strip headroom and others), which the
//!   hooks here cannot see, so it marks each while it holds the block
//!   (`fair_bioheaders_tools::room_mark`). A marked block given straight
//!   back raises the segment's ceiling, and turns a segment with no room
//!   into one of its own, `what` "a room the engine reserved".
//! - A *fallible growth*: a buffer the engine grew with `try_reserve` and
//!   told the hooks of (`room_mark::TryGrow`). Without the memory the call
//!   fails with its error, so it is no overrun: the ceiling rises to the
//!   live bytes with it, and no further, so whatever the call then allocates
//!   infallibly must have room of its own.
//! - The *ceiling* is `L0 + b` (raised by engine rooms and such growths). An excess over it
//!   is recorded when it happens, so a later engine room cannot cover an
//!   earlier peak. A shrinking `realloc` is in place and never counts.
//! - A violation: live bytes above the ceiling inside a segment. The
//!   reservation was released before the allocations it stands for, so
//!   past the ceiling an allocation can meet full memory.
//!
//! Not every violation can trap: a fallible buffer not marked so (a hash
//! table's `try_reserve`) fails with `FH_E_RANGE` instead. The allocator
//! cannot tell them apart, so `fh_test_room_probe(k)` does: `PROVEN` is the
//! memory a reservation proved free, an allocation past it is a
//! *crossing*, and the probe refuses the k-th crossing, and every later
//! block past that point (the host's buffers and the emergency block taken
//! back included), as if memory ended there. The tests replay a call
//! once per crossing (sampled when there are many): a trap is a real miss
//! (an infallible allocation outside its room), a typed error is a fallible
//! one. `fh_test_room_crossings` counts the crossings.
//!
//! Violations are kept, merged by export and `what` (the largest excess),
//! in a fixed table of statics: the oracle allocates nothing, so the module
//! meets the same heap with the feature on as off. `fh_test_room_violations`
//! and `fh_test_room_report` read them. None is allowed: the list of known
//! ones, `tests/data/room-oracle-baseline.json`, is empty and stays so.
//!
//! Without the feature every hook is an empty inline function and the
//! release module's code is identical to a build without this file (its
//! panic locations' line numbers aside); CI refuses any `fh_test_room_*`
//! export in the release module.

// The hooks are called from `abi.rs`, which only wasm32 builds compile.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

#[cfg(feature = "room-oracle")]
mod on {
    use std::alloc::Layout;
    use std::cell::Cell;

    /// dlmalloc's chunk header on wasm32 (one `size_t`, `FOOTERS` off).
    const HEADER: usize = 4;
    /// dlmalloc's alignment in wasi-libc on wasm32 (`MALLOC_ALIGNMENT` 16:
    /// measured on wasm32-wasip1 with toolchain 1.100.0, a request of 12
    /// bytes takes 16, of 13 to 28 takes 32, of 29 takes 48).
    const ALIGN: usize = 16;
    /// dlmalloc's smallest chunk on wasm32 (`MIN_CHUNK_SIZE`).
    const MIN_CHUNK: usize = 16;

    /// What dlmalloc takes for a block of `layout` on wasm32: the request
    /// plus its chunk header, rounded up to 16, never less than 16
    /// (`request2size`). A block aligned past 16 (Rust's `System` then
    /// calls `aligned_alloc`) is charged its alignment besides: `memalign`
    /// keeps at most that much more (a leader or trailer too small to split
    /// off).
    pub(crate) fn chunk(layout: Layout) -> usize {
        let size = layout
            .size()
            .saturating_add(HEADER)
            .saturating_add(ALIGN - 1)
            & !(ALIGN - 1);
        let size = size.max(MIN_CHUNK);
        if layout.align() > ALIGN {
            size.saturating_add(layout.align())
        } else {
            size
        }
    }

    /// The `what` of the segment every export call opens before its first
    /// reservation: anything allocated there had no room.
    pub(crate) const NO_ROOM_YET: &str = "no room reserved yet";
    /// The `what` of a segment the engine's own room raised (reported only
    /// when the segment had no reservation of its own).
    const ENGINE_ROOM: &str = "a room the engine reserved";

    #[derive(Clone, Copy)]
    struct Segment {
        export: &'static str,
        what: &'static str,
        reserved: usize,
        live_at_start: usize,
        /// The live bytes the call may reach without growing memory:
        /// `live_at_start + reserved`, raised by each room the engine
        /// reserved inside the segment.
        ceiling: usize,
        peak: usize,
        /// The first block that took live bytes past the ceiling (its
        /// dlmalloc size), 0 if none.
        crossing: usize,
        /// The crossings counted when live bytes first passed the ceiling
        /// (the block that passed it is crossing `at - 1`).
        at: u32,
        /// Rooms the engine reserved inside the segment.
        engine_rooms: u32,
        /// The largest overrun so far (live bytes past the ceiling as it
        /// stood then: a room the engine reserves later covers only what
        /// comes after it), and the ceiling it overran.
        excess: usize,
        overran: usize,
    }

    /// One violation, merged by `export` and `what`.
    #[derive(Clone, Copy)]
    pub(crate) struct Violation {
        pub export: &'static str,
        pub what: &'static str,
        /// The segment with the largest excess: its room, live bytes at
        /// its start, ceiling and peak, the block that crossed it.
        pub reserved: usize,
        pub live_at_start: usize,
        pub ceiling: usize,
        pub peak: usize,
        pub crossing: usize,
        pub at: u32,
        pub engine_rooms: u32,
        /// How many segments of this export and `what` overran.
        pub count: u32,
    }

    impl Violation {
        pub fn excess(&self) -> usize {
            self.peak - self.ceiling
        }
    }

    /// The block just taken, while no other allocator call followed it: if
    /// the engine marks it as a room ([`marked`]) and it is given straight
    /// back, it was a room (reserve and release).
    #[derive(Clone, Copy)]
    struct Last {
        ptr: usize,
        size: usize,
        marked: bool,
        /// The segment's peak, crossing and overrun before the block was
        /// taken.
        peak: usize,
        crossing: usize,
        at: u32,
        excess: usize,
        overran: usize,
    }

    const SLOTS: usize = 128;

    thread_local! {
        static LIVE: Cell<usize> = const { Cell::new(0) };
        static EXPORT: Cell<&'static str> = const { Cell::new("") };
        static SEGMENT: Cell<Option<Segment>> = const { Cell::new(None) };
        /// The `what` of the room last asked for in this call.
        static ROOM: Cell<&'static str> = const { Cell::new(NO_ROOM_YET) };
        static LAST: Cell<Option<Last>> = const { Cell::new(None) };
        static TABLE: Cell<[Option<Violation>; SLOTS]> = const { Cell::new([None; SLOTS]) };
        /// Violations dropped because the table was full.
        static DROPPED: Cell<u32> = const { Cell::new(0) };
        /// The live bytes memory is known to hold in the current segment:
        /// its ceiling, raised by every block that took live bytes past it
        /// and was had (as if fallible). A block past it is a *crossing*.
        static PROVEN: Cell<usize> = const { Cell::new(0) };
        /// Crossings since the probe was last set.
        static CROSSINGS: Cell<u32> = const { Cell::new(0) };
        /// The probe: the crossing to refuse (fail as if memory ended at
        /// the proven bytes), counted from when it was set.
        static PROBE: Cell<Option<u32>> = const { Cell::new(None) };
        /// Whether the probe refused its crossing.
        static PROBED: Cell<bool> = const { Cell::new(false) };
        /// Once the probe refused its crossing, where memory ends from then
        /// on (the larger of the proven and the live bytes then): every
        /// later block past it is refused too, so a block retried after the
        /// emergency block is released meets the memory a real end of
        /// memory would leave.
        static END: Cell<Option<usize>> = const { Cell::new(None) };
    }

    /// Before a block of `layout` is taken: whether the probe refuses it.
    /// Counts the crossings.
    pub(crate) fn refuse(layout: Layout) -> bool {
        refuse_more(layout, 0)
    }

    /// [`refuse`] for a reallocation from a block of `old` bytes: a shrink
    /// (in place in dlmalloc) is never a crossing.
    pub(crate) fn refuse_realloc(old: Layout, new: Layout) -> bool {
        new.size() > old.size() && refuse_more(new, chunk(old))
    }

    /// `freed`: what the call gives back once it has the block (a growing
    /// reallocation's old block). It crosses at old plus new, the peak when
    /// the block moves, but proves only new: dlmalloc may have grown it in
    /// place, and what follows must not pass as proven.
    fn refuse_more(layout: Layout, freed: usize) -> bool {
        let after = LIVE.get().saturating_add(chunk(layout));
        // Memory ended for everyone: also with no segment open (a later
        // reservation of room, and what follows a failed one), and between
        // calls (the host's `fh_alloc`, the emergency block taken back).
        // Granting those would spend room a real end of memory never gave,
        // and the next call would trap where it could not have been made.
        if END.get().is_some_and(|end| after > end) {
            refused();
            return true;
        }
        if EXPORT.get().is_empty() || SEGMENT.get().is_none() || after <= PROVEN.get() {
            return false;
        }
        let n = CROSSINGS.get();
        CROSSINGS.set(n.saturating_add(1));
        if PROBE.get() == Some(n) {
            PROBED.set(true);
            END.set(Some(PROVEN.get().max(LIVE.get())));
            refused();
            return true;
        }
        PROVEN.set(PROVEN.get().max(after.saturating_sub(freed)));
        false
    }

    /// A block was refused: say in which segment, on stderr (written
    /// without allocating). A trap that follows is an infallible block the
    /// refusal reached, so the host reads its last such line to know which
    /// export and `what` the real miss belongs to (the trap's message
    /// carries what the module wrote). While a room is reserved, and after
    /// one failed, that is the room asked for.
    fn refused() {
        use std::io::Write;
        if EXPORT.get().is_empty() {
            return; // Between calls: the host reads a null, nothing traps.
        }
        let (export, what) = match SEGMENT.get() {
            Some(s) => (s.export, s.what),
            None => (EXPORT.get(), ROOM.get()),
        };
        let mut err = std::io::stderr().lock();
        let _ = err.write_all(b"room oracle refused: ");
        let _ = err.write_all(export.as_bytes());
        let _ = err.write_all(b" / ");
        let _ = err.write_all(what.as_bytes());
        let _ = err.write_all(b"\n");
    }

    /// Set the probe (`k < 0`: off) and clear the crossings and the end of
    /// memory a previous probe set.
    pub(crate) fn probe(k: i32) {
        PROBE.set(u32::try_from(k).ok());
        PROBED.set(false);
        END.set(None);
        CROSSINGS.set(0);
    }

    /// Crossings since the probe was set, and whether it refused one.
    pub(crate) fn crossings() -> (u32, bool) {
        (CROSSINGS.get(), PROBED.get())
    }

    fn grow(by: usize) {
        let live = LIVE.get().saturating_add(by);
        LIVE.set(live);
        if let Some(mut s) = SEGMENT.get() {
            if live > s.peak {
                s.peak = live;
            }
            if live > s.ceiling {
                if s.crossing == 0 {
                    s.crossing = by;
                    s.at = CROSSINGS.get();
                }
                if live - s.ceiling > s.excess {
                    s.excess = live - s.ceiling;
                    s.overran = s.ceiling;
                }
            }
            SEGMENT.set(Some(s));
        }
    }

    /// A block taken from the system allocator at `ptr`.
    pub(crate) fn taken(layout: Layout, ptr: *mut u8) {
        last_is(layout, ptr);
        grow(chunk(layout));
    }

    /// Remember the block about to be counted, and the segment before it.
    fn last_is(layout: Layout, ptr: *mut u8) {
        let seg = SEGMENT.get();
        LAST.set(seg.map(|s| Last {
            ptr: ptr as usize,
            size: layout.size(),
            marked: false,
            peak: s.peak,
            crossing: s.crossing,
            at: s.at,
            excess: s.excess,
            overran: s.overran,
        }));
    }

    /// The engine's mark (`fair_bioheaders_tools::room_mark`): the block
    /// just taken is a room of `bytes`, given back next.
    fn marked(bytes: usize) {
        if let Some(mut last) = LAST.get() {
            if bytes > 0 && last.size == bytes {
                last.marked = true;
                LAST.set(Some(last));
            }
        }
    }

    /// The engine's other mark (`room_mark::TryGrow`): the block just taken,
    /// at `at`, was asked for fallibly and had. It is no overrun: without it
    /// the call fails with its error. It proves memory for what is live now
    /// and no more, so once it has used up the room, whatever the call then
    /// allocates infallibly is one.
    pub(super) fn grown(at: usize, bytes: usize) {
        let Some(last) = LAST.take() else {
            return;
        };
        let Some(mut s) = SEGMENT.get() else {
            return;
        };
        if last.ptr != at || last.size != bytes {
            return;
        }
        let live = LIVE.get();
        s.peak = last.peak.max(live);
        s.crossing = last.crossing;
        s.at = last.at;
        s.excess = last.excess;
        s.overran = last.overran;
        s.ceiling = s.ceiling.max(live);
        SEGMENT.set(Some(s));
    }

    /// A block given back to the system allocator.
    pub(crate) fn given_back(layout: Layout, ptr: *mut u8) {
        LIVE.set(LIVE.get().saturating_sub(chunk(layout)));
        let Some(last) = LAST.take() else {
            return;
        };
        let Some(mut s) = SEGMENT.get() else {
            return;
        };
        if !last.marked || last.ptr != ptr as usize {
            return;
        }
        // A room the engine reserved and gave straight back: it proves
        // memory for its block beside what is live, and is not itself an
        // overrun of the segment it was reserved in.
        let live = LIVE.get();
        let ceiling = live.saturating_add(chunk(layout));
        s.peak = last.peak.max(live);
        s.crossing = last.crossing;
        s.at = last.at;
        s.excess = last.excess;
        s.overran = last.overran;
        s.ceiling = s.ceiling.max(ceiling);
        if s.what == NO_ROOM_YET {
            // The segment is the engine room's from here on: what overran
            // before it is recorded on its own, so each keeps its cause.
            SEGMENT.set(Some(s));
            close();
            s.what = ENGINE_ROOM;
            s.peak = live;
            s.crossing = 0;
            s.at = 0;
            s.excess = 0;
            s.overran = 0;
        }
        PROVEN.set(PROVEN.get().max(ceiling));
        s.engine_rooms = s.engine_rooms.saturating_add(1);
        SEGMENT.set(Some(s));
    }

    /// A block reallocated. Grown: the new block taken before the old is
    /// given back (its peak, even when dlmalloc grows it in place). Shrunk:
    /// dlmalloc shrinks a block in place, so only the tail is given back.
    pub(crate) fn reallocated(old: Layout, new: Layout, ptr: *mut u8) {
        LAST.set(None);
        if new.size() > old.size() {
            last_is(new, ptr);
            grow(chunk(new));
        }
        LIVE.set(LIVE.get().saturating_sub(chunk(old)));
        if new.size() <= old.size() {
            LIVE.set(LIVE.get().saturating_add(chunk(new)));
        }
    }

    /// The start of an export call that returns a result: a segment with
    /// no room opens, so what the call allocates before its first
    /// reservation is measured too.
    pub(crate) fn enter(export: &'static str) {
        close();
        fair_bioheaders_tools::room_mark::set_hooks(marked, grown);
        EXPORT.set(export);
        ROOM.set(NO_ROOM_YET);
        reserved(0, NO_ROOM_YET);
    }

    /// The end of an export call (its result stored): the last segment
    /// closes, and nothing until the next export call is measured (the
    /// host's `fh_alloc` and `fh_free` included).
    pub(crate) fn leave() {
        close();
        EXPORT.set("");
    }

    /// The end of the current segment, if any: recorded if it overran.
    pub(crate) fn close() {
        LAST.set(None);
        let Some(s) = SEGMENT.take() else {
            return;
        };
        if s.excess == 0 {
            return;
        }
        let v = Violation {
            export: s.export,
            what: s.what,
            reserved: s.reserved,
            live_at_start: s.live_at_start,
            ceiling: s.overran,
            peak: s.overran + s.excess,
            crossing: s.crossing,
            at: s.at,
            engine_rooms: s.engine_rooms,
            count: 1,
        };
        let mut table = TABLE.get();
        let slot = table.iter().position(|e| match e {
            Some(e) => e.export == v.export && e.what == v.what,
            None => true,
        });
        match slot {
            Some(i) => {
                table[i] = Some(match table[i] {
                    Some(old) if old.excess() >= v.excess() => Violation {
                        count: old.count.saturating_add(1),
                        ..old
                    },
                    Some(old) => Violation {
                        count: old.count.saturating_add(1),
                        ..v
                    },
                    None => v,
                });
            }
            None => DROPPED.set(DROPPED.get().saturating_add(1)),
        }
        TABLE.set(table);
    }

    /// A reservation of `reserved` bytes to `what` was made: a new
    /// segment. The room (a `Vec<u8>` of exactly `reserved` bytes) is still
    /// held, given back as the reserving function returns, so the live
    /// bytes at the segment's start are those without it.
    fn reserved(reserved: usize, what: &'static str) {
        close();
        let room = match Layout::from_size_align(reserved, 1) {
            Ok(layout) if reserved > 0 => chunk(layout),
            _ => 0,
        };
        let live = LIVE.get().saturating_sub(room);
        PROVEN.set(live.saturating_add(reserved));
        SEGMENT.set(Some(Segment {
            export: EXPORT.get(),
            what,
            reserved,
            live_at_start: live,
            ceiling: live.saturating_add(reserved),
            peak: live,
            crossing: 0,
            at: 0,
            engine_rooms: 0,
            excess: 0,
            overran: 0,
        }));
    }

    /// Reserve `bytes` of room to `what` in `room` (empty, given back by
    /// the caller as it returns): the previous segment ends first, so the
    /// room itself is never charged to it, and a reservation made starts
    /// a segment. A failed one leaves no segment open: the call is ending
    /// with its out-of-memory failure, which the emergency block serves.
    pub(crate) fn try_room(
        room: &mut Vec<u8>,
        bytes: usize,
        what: &'static str,
    ) -> Result<(), std::collections::TryReserveError> {
        close();
        ROOM.set(what);
        let made = room.try_reserve_exact(bytes);
        if made.is_ok() {
            reserved(bytes, what);
        }
        made
    }

    /// The violations kept, then cleared; and how many were dropped.
    pub(crate) fn drain() -> (Vec<Violation>, u32) {
        close();
        let table = TABLE.replace([None; SLOTS]);
        let dropped = DROPPED.replace(0);
        (table.iter().flatten().copied().collect(), dropped)
    }

    /// How many distinct violations are kept (and dropped).
    pub(crate) fn count() -> u32 {
        close();
        let kept = TABLE.get().iter().flatten().count() as u32;
        kept.saturating_add(DROPPED.get())
    }
}

#[cfg(all(test, feature = "room-oracle"))]
mod tests {
    use super::*;
    use std::alloc::Layout;

    /// Take a block of `size` bytes at `at`, as the allocator's hooks do.
    fn take(at: usize, size: usize) -> bool {
        let layout = Layout::from_size_align(size, 1).unwrap();
        let refused = refuse(layout);
        if !refused {
            taken(layout, std::ptr::without_provenance_mut(at));
        }
        refused
    }

    /// The overruns of an export call that runs `body` (given the hook the
    /// engine's `TryGrow` calls) after a room of 1,000 bytes, by how much.
    /// On its own thread: the oracle's counts are thread locals.
    fn overruns(body: impl FnOnce(fn(usize, usize)) + Send + 'static) -> Vec<usize> {
        let call = move || {
            // The room's block, which only the module's allocator counts.
            let layout = Layout::from_size_align(1_000, 1).unwrap();
            let block = std::ptr::without_provenance_mut(1 << 20);
            taken(layout, block);
            enter("e");
            let mut room = Vec::new();
            try_room(&mut room, 1_000, "a room").unwrap();
            given_back(layout, block);
            body(on::grown);
            leave();
            drain().0.iter().map(on::Violation::excess).collect()
        };
        std::thread::spawn(call).join().unwrap()
    }

    /// What a call takes before it reserves anything had no room.
    #[test]
    fn a_block_before_the_first_reservation_is_an_overrun() {
        let found = std::thread::spawn(|| {
            enter("e");
            assert!(!take(16, 100));
            leave();
            let (found, _) = drain();
            found
                .iter()
                .map(|v| (v.what, v.excess()))
                .collect::<Vec<_>>()
        });
        assert_eq!(found.join().unwrap(), [(on::NO_ROOM_YET, 112)]);
    }

    /// Spec 021 T042: a buffer had fallibly is its own room, and no more.
    #[test]
    fn a_marked_growth_is_its_own_room_and_no_more() {
        assert_eq!(overruns(|_| assert!(!take(16, 900))), [0usize; 0]);
        // Unmarked, past the room: an overrun (`chunk(5000)` is 5008).
        assert_eq!(overruns(|_| assert!(!take(16, 5_000))), [4_008]);
        // Marked, it is none.
        assert_eq!(
            overruns(|grown| {
                take(16, 5_000);
                grown(16, 5_000);
            }),
            [0usize; 0]
        );
        // It proves its own bytes only: the next infallible block has no room
        // left, though the call reserved 1,000 bytes for it.
        assert_eq!(
            overruns(|grown| {
                take(16, 5_000);
                grown(16, 5_000);
                take(8_192, 100);
            }),
            [112]
        );
        // A growth within the room takes from it and raises nothing.
        assert_eq!(
            overruns(|grown| {
                take(16, 500);
                grown(16, 500);
                take(8_192, 900);
            }),
            [512 + 912 - 1_000]
        );
        // What overran before the growth stays recorded.
        assert_eq!(
            overruns(|grown| {
                take(16, 1_500);
                take(8_192, 5_000);
                grown(8_192, 5_000);
            }),
            [1_504 - 1_000]
        );
        // A mark of another block than the last one taken does nothing.
        assert_eq!(
            overruns(|grown| {
                take(16, 5_000);
                grown(32, 5_000);
                grown(16, 4_999);
            }),
            [4_008]
        );
    }
}

#[cfg(feature = "room-oracle")]
#[cfg_attr(not(target_arch = "wasm32"), allow(unused_imports))]
pub(crate) use on::{
    count, crossings, drain, enter, given_back, leave, probe, reallocated, refuse, refuse_realloc,
    taken, try_room,
};

/// Without the feature: nothing (each hook inlines to nothing).
#[cfg(not(feature = "room-oracle"))]
mod off {
    use std::alloc::Layout;

    #[inline(always)]
    pub(crate) fn taken(_: Layout, _: *mut u8) {}
    #[inline(always)]
    pub(crate) fn given_back(_: Layout, _: *mut u8) {}
    #[inline(always)]
    pub(crate) fn reallocated(_: Layout, _: Layout, _: *mut u8) {}
    #[inline(always)]
    pub(crate) fn refuse(_: Layout) -> bool {
        false
    }
    #[inline(always)]
    pub(crate) fn refuse_realloc(_: Layout, _: Layout) -> bool {
        false
    }
    #[inline(always)]
    pub(crate) fn enter(_: &'static str) {}
    #[inline(always)]
    pub(crate) fn leave() {}
    #[inline(always)]
    pub(crate) fn try_room(
        room: &mut Vec<u8>,
        bytes: usize,
        _: &'static str,
    ) -> Result<(), std::collections::TryReserveError> {
        room.try_reserve_exact(bytes)
    }
}

#[cfg(not(feature = "room-oracle"))]
#[cfg_attr(not(target_arch = "wasm32"), allow(unused_imports))]
pub(crate) use off::{
    enter, given_back, leave, reallocated, refuse, refuse_realloc, taken, try_room,
};

/// The system allocator's calls (the module's allocator, `abi.rs`), each
/// block counted by the oracle; without the feature, the plain calls.
#[cfg(target_arch = "wasm32")]
pub(crate) mod sys {
    use std::alloc::{GlobalAlloc, Layout, System};

    #[inline(always)]
    pub(crate) unsafe fn alloc(layout: Layout) -> *mut u8 {
        if super::refuse(layout) {
            return std::ptr::null_mut();
        }
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            super::taken(layout, p);
        }
        p
    }

    #[inline(always)]
    pub(crate) unsafe fn alloc_zeroed(layout: Layout) -> *mut u8 {
        if super::refuse(layout) {
            return std::ptr::null_mut();
        }
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            super::taken(layout, p);
        }
        p
    }

    #[inline(always)]
    pub(crate) unsafe fn dealloc(p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        super::given_back(layout, p);
    }

    /// A reallocation is counted as the new block taken before the old one
    /// is given back (its peak, even when dlmalloc grows it in place).
    #[inline(always)]
    pub(crate) unsafe fn realloc(p: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let new = unsafe { Layout::from_size_align_unchecked(new_size, layout.align()) };
        if super::refuse_realloc(layout, new) {
            return std::ptr::null_mut();
        }
        let q = unsafe { System.realloc(p, layout, new_size) };
        if !q.is_null() {
            super::reallocated(layout, new, q);
        }
        q
    }
}
