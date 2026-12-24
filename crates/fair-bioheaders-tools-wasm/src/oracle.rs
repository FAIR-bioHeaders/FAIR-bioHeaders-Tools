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
//! - An *engine room*: a block of 4 KiB or more, align 1, taken and given
//!   back with no allocation between (the engine's own reserve-and-release
//!   rooms, `combine::reserve_room`, the strip headroom). The hooks here
//!   cannot see the engine's reservations, so the oracle recognises them by
//!   that shape: one raises the segment's ceiling (or opens a segment,
//!   `what` "a room the engine reserved", when none is open).
//! - The *ceiling* is `L0 + b` (raised by engine rooms). An excess over it
//!   is recorded when it happens, so a later engine room cannot cover an
//!   earlier peak. A shrinking `realloc` is in place and never counts.
//! - A violation: live bytes above the ceiling inside a segment. The
//!   reservation was released before the allocations it stands for, so
//!   past the ceiling an allocation can meet full memory.
//!
//! Not every violation can trap: the engine's fallible buffers
//! (`try_reserve`, FR-012) fail with `FH_E_RANGE` instead. The allocator
//! cannot tell them apart, so `fh_test_room_probe(k)` does: `PROVEN` is the
//! memory a reservation proved free, an allocation past it is a
//! *crossing*, and the probe refuses the k-th crossing as if memory ended
//! there. The tests replay a call once per crossing: a trap is a real
//! miss (an infallible allocation outside its room), a typed error is a
//! fallible one. `fh_test_room_crossings` counts the crossings.
//!
//! Violations are kept, merged by export and `what` (the largest excess),
//! in a fixed table of statics: the oracle allocates nothing, so the module
//! meets the same heap with the feature on as off. `fh_test_room_violations`
//! and `fh_test_room_report` read them; the known ones are listed in
//! `tests/data/room-oracle-baseline.json`, which may only shrink.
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
    /// dlmalloc's alignment on wasm32 (`MALLOC_ALIGNMENT`, two `size_t`s).
    const ALIGN: usize = 8;
    /// dlmalloc's smallest chunk on wasm32 (`MIN_CHUNK_SIZE`).
    const MIN_CHUNK: usize = 16;
    /// The smallest block taken and given straight back that counts as a
    /// room the engine reserved (its rooms are 16 KiB and more; a smaller
    /// pair is a temporary, which proves memory too but is not a room).
    const ENGINE_ROOM_MIN: usize = 4 << 10;

    /// What dlmalloc takes for a block of `layout` on wasm32: the request
    /// plus its chunk header, rounded up to 8, never less than 16
    /// (`request2size`). A block aligned past 8 (Rust's `System` then calls
    /// `aligned_alloc`) is charged its alignment besides: `memalign` keeps
    /// at most that much more (a leader or trailer too small to split off).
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
        pub engine_rooms: u32,
        /// How many segments of this export and `what` overran.
        pub count: u32,
    }

    impl Violation {
        pub fn excess(&self) -> usize {
            self.peak - self.ceiling
        }
    }

    /// A block just taken, while no other allocator call followed it: if it
    /// is given straight back, it was a room (reserve and release).
    #[derive(Clone, Copy)]
    struct Last {
        ptr: usize,
        size: usize,
        /// The segment's peak, crossing and overrun before the block was
        /// taken.
        peak: usize,
        crossing: usize,
        excess: usize,
        overran: usize,
    }

    const SLOTS: usize = 128;

    thread_local! {
        static LIVE: Cell<usize> = const { Cell::new(0) };
        static EXPORT: Cell<&'static str> = const { Cell::new("") };
        static SEGMENT: Cell<Option<Segment>> = const { Cell::new(None) };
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
    }

    /// Before a block of `layout` is taken (`extra` live bytes more, for a
    /// reallocation its new block): whether the probe refuses it. Counts
    /// the crossings.
    pub(crate) fn refuse(layout: Layout) -> bool {
        refuse_more(layout)
    }

    /// [`refuse`] for a reallocation from a block of `old` bytes: a shrink
    /// (in place in dlmalloc) is never a crossing.
    pub(crate) fn refuse_realloc(old: Layout, new: Layout) -> bool {
        new.size() > old.size() && refuse_more(new)
    }

    fn refuse_more(layout: Layout) -> bool {
        if SEGMENT.get().is_none() {
            return false;
        }
        let after = LIVE.get().saturating_add(chunk(layout));
        if after <= PROVEN.get() {
            return false;
        }
        let n = CROSSINGS.get();
        CROSSINGS.set(n.saturating_add(1));
        if PROBE.get() == Some(n) {
            PROBED.set(true);
            return true;
        }
        PROVEN.set(after);
        false
    }

    /// Set the probe (`k < 0`: off) and clear the crossings.
    pub(crate) fn probe(k: i32) {
        PROBE.set(u32::try_from(k).ok());
        PROBED.set(false);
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
        let seg = SEGMENT.get();
        LAST.set(
            (layout.align() == 1 && layout.size() >= ENGINE_ROOM_MIN).then(|| Last {
                ptr: ptr as usize,
                size: layout.size(),
                peak: seg.map_or(0, |s| s.peak),
                crossing: seg.map_or(0, |s| s.crossing),
                excess: seg.map_or(0, |s| s.excess),
                overran: seg.map_or(0, |s| s.overran),
            }),
        );
        grow(chunk(layout));
    }

    /// A block given back to the system allocator.
    pub(crate) fn given_back(layout: Layout, ptr: *mut u8) {
        LIVE.set(LIVE.get().saturating_sub(chunk(layout)));
        let Some(last) = LAST.take() else {
            return;
        };
        if last.ptr != ptr as usize {
            return;
        }
        // Taken and given straight back: a room the engine reserved. It
        // proves memory for `size` more bytes beside what is live; it is
        // not an overrun of the segment it was reserved in.
        let live = LIVE.get();
        let ceiling = live.saturating_add(chunk(layout));
        match SEGMENT.get() {
            Some(mut s) => {
                s.peak = last.peak.max(live);
                s.crossing = last.crossing;
                s.excess = last.excess;
                s.overran = last.overran;
                s.ceiling = s.ceiling.max(ceiling);
                PROVEN.set(PROVEN.get().max(ceiling));
                s.engine_rooms = s.engine_rooms.saturating_add(1);
                SEGMENT.set(Some(s));
            }
            None => {
                PROVEN.set(ceiling);
                SEGMENT.set(Some(Segment {
                    export: EXPORT.get(),
                    what: "a room the engine reserved",
                    reserved: last.size,
                    live_at_start: live,
                    ceiling,
                    peak: live,
                    crossing: 0,
                    engine_rooms: 1,
                    excess: 0,
                    overran: 0,
                }));
            }
        }
    }

    /// A block reallocated. Grown: the new block taken before the old is
    /// given back (its peak, even when dlmalloc grows it in place). Shrunk:
    /// dlmalloc shrinks a block in place, so only the tail is given back.
    pub(crate) fn reallocated(old: Layout, new: Layout) {
        LAST.set(None);
        if new.size() > old.size() {
            grow(chunk(new));
        }
        LIVE.set(LIVE.get().saturating_sub(chunk(old)));
        if new.size() <= old.size() {
            LIVE.set(LIVE.get().saturating_add(chunk(new)));
        }
    }

    /// The start of an export call that returns a result.
    pub(crate) fn enter(export: &'static str) {
        close();
        EXPORT.set(export);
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
            engine_rooms: 0,
            excess: 0,
            overran: 0,
        }));
    }

    /// Reserve `bytes` of room to `what` in `room` (empty, given back by
    /// the caller as it returns): the previous segment ends first, so the
    /// room itself is never charged to it, and a reservation made starts
    /// a segment.
    pub(crate) fn try_room(
        room: &mut Vec<u8>,
        bytes: usize,
        what: &'static str,
    ) -> Result<(), std::collections::TryReserveError> {
        close();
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

#[cfg(feature = "room-oracle")]
#[cfg_attr(not(target_arch = "wasm32"), allow(unused_imports))]
pub(crate) use on::{
    close, count, crossings, drain, enter, given_back, probe, reallocated, refuse, refuse_realloc,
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
    pub(crate) fn reallocated(_: Layout, _: Layout) {}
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
    pub(crate) fn close() {}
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
    close, enter, given_back, reallocated, refuse, refuse_realloc, taken, try_room,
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
            super::reallocated(layout, new);
        }
        q
    }
}
