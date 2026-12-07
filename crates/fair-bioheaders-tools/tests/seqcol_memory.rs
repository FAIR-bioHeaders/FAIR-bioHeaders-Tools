// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The SeqCol collection's peak memory against `in_memory_decompressed_bytes`
//! (review of #299): a counting allocator measures the heap a SeqCol of a
//! small gzip needs, near the limit (computed) and past it (rejected), for
//! many short names and for many names of 2^16 and 2^16 + 1 bytes (the
//! buffer that doubled as the name grew). The level-1 digests are computed
//! inside the measured window. One test, so nothing else allocates
//! meanwhile.

use fair_bioheaders_tools::seqcol::{RECORD_BYTES, SeqColError};
use fair_bioheaders_tools::{EngineBuilder, LimitKind};
use std::alloc::{GlobalAlloc, Layout, System};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;

static NOW: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let now = NOW.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
        PEAK.fetch_max(now, Ordering::SeqCst);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        NOW.fetch_sub(layout.size(), Ordering::SeqCst);
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // A move holds both blocks: count the new one before freeing the old.
        let now = NOW.fetch_add(new_size, Ordering::SeqCst) + new_size;
        PEAK.fetch_max(now, Ordering::SeqCst);
        let out = unsafe { System.realloc(ptr, layout, new_size) };
        NOW.fetch_sub(layout.size(), Ordering::SeqCst);
        out
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// `count` gzip members of one record named `name_len` bytes of `a`.
fn records(count: usize, name_len: usize) -> Vec<u8> {
    let mut record = vec![b'>'];
    record.resize(1 + name_len, b'a');
    record.extend_from_slice(b"\nACGT\n");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gz.write_all(&record).unwrap();
    gz.finish().unwrap().repeat(count)
}

#[test]
fn the_peak_stays_near_the_limit() {
    const LIMIT: u64 = 64 << 20;
    // The strip stage's own buffers (gzip window, output budget) come on top.
    const SLACK: usize = 6 << 20;
    let engine = EngineBuilder::new()
        .limit(LimitKind::InMemoryDecompressedBytes, LIMIT)
        .build()
        .unwrap();
    // Records that fit: short names, and names of 2^16 and 2^16 + 1 bytes
    // (each name counts RECORD_BYTES and twice its bytes).
    for name_len in [1usize, 20, 1 << 16, (1 << 16) + 1] {
        let per_record = RECORD_BYTES as usize + 2 * name_len;
        let fits = LIMIT as usize / per_record;
        for (count, computed) in [(fits * 9 / 10, true), (fits + fits / 10, false)] {
            let input = records(count, name_len);
            let base = NOW.load(Ordering::SeqCst);
            PEAK.store(base, Ordering::SeqCst);
            {
                let result = engine.seqcol_bytes(&input);
                match (&result, computed) {
                    (Ok(c), true) => {
                        assert_eq!(c.names.len(), count);
                        let _ = c.level1();
                    }
                    (Err(SeqColError::Limit(d)), false) => {
                        assert!(d.message.contains("raise the in_memory_decompressed_bytes"));
                    }
                    other => panic!("{name_len} x {count}: {:?}", other.0.as_ref().err()),
                }
            }
            let peak = PEAK.load(Ordering::SeqCst) - base;
            eprintln!(
                "names of {name_len} bytes x {count} ({}): peak {peak} bytes, limit {LIMIT}",
                if computed { "computed" } else { "rejected" }
            );
            assert!(
                peak <= LIMIT as usize + SLACK,
                "names of {name_len} bytes x {count}: peak {peak} > limit {LIMIT} + {SLACK}"
            );
        }
    }
}
