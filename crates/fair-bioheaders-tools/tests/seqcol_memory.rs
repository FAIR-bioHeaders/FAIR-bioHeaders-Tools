// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The SeqCol collection's peak memory against `in_memory_decompressed_bytes`
//! (reviews of #299 and #301): a counting allocator measures the heap a
//! SeqCol of a small gzip needs at the largest record count the limit
//! accepts (computed; one more record is rejected), for many short names,
//! for many names of 2^16 and 2^16 + 1 bytes (the buffer that doubled as
//! the name grew) and for names of mixed lengths, read whole and in chunks.
//! The level-1 digests are computed inside the measured window. One test,
//! so nothing else allocates meanwhile. The counts are the requested sizes:
//! a real allocator's fragmentation comes on top (the Wasm hosts' tests
//! measure the module's memory).

use fair_bioheaders_tools::seqcol::{DOCUMENT_BYTES, RECORD_BYTES, SeqColError};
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

/// One gzip member of a record named `name_len` bytes of `a`.
fn member(name_len: usize) -> Vec<u8> {
    let mut record = vec![b'>'];
    record.resize(1 + name_len, b'a');
    record.extend_from_slice(b"\nACGT\n");
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
    gz.write_all(&record).unwrap();
    gz.finish().unwrap()
}

/// The records with these name lengths, one gzip member each.
fn records(lengths: &[usize]) -> Vec<u8> {
    let mut cache = std::collections::HashMap::new();
    let mut out = Vec::new();
    for &l in lengths {
        out.extend_from_slice(cache.entry(l).or_insert_with(|| member(l)));
    }
    out
}

/// Whether the limit accepts records with these name lengths (ASCII), as
/// the digester counts them: the document's fixed part, then per record
/// `RECORD_BYTES` and twice each name byte, and at each step of a name's
/// buffer (0 to 8 bytes, then doubling) the old and the new buffer too.
fn accepted(max: u64, lengths: &[usize]) -> bool {
    let mut held = DOCUMENT_BYTES;
    for &len in lengths {
        held += RECORD_BYTES;
        if held > max {
            return false;
        }
        let len = len as u64;
        let mut capacity = 0u64;
        while capacity < len {
            let at = capacity + 1;
            let target = (2 * capacity).max(8).max(at);
            if held + 2 * at + capacity + target > max {
                return false;
            }
            capacity = target;
        }
        held += 2 * len;
        if held > max {
            return false;
        }
    }
    true
}

/// The largest count of records cycling through `cycle` the limit accepts.
fn largest(max: u64, cycle: &[usize]) -> usize {
    let lengths = |n: usize| -> Vec<usize> { cycle.iter().copied().cycle().take(n).collect() };
    let (mut lo, mut hi) = (0usize, 1usize);
    while accepted(max, &lengths(hi)) {
        lo = hi;
        hi *= 2;
    }
    while hi - lo > 1 {
        let mid = (lo + hi) / 2;
        if accepted(max, &lengths(mid)) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    lo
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
    let cycles: [&[usize]; 5] = [
        &[1],
        &[20],
        &[1 << 16],
        &[(1 << 16) + 1],
        // Mixed lengths, which fragment a real allocator's heap.
        &[1, (1 << 12) + 1, 300, (1 << 16) + 1, 17, 1 << 14],
    ];
    for cycle in cycles {
        let fits = largest(LIMIT, cycle);
        for (count, computed) in [(fits, true), (fits + 1, false)] {
            let lengths: Vec<usize> = cycle.iter().copied().cycle().take(count).collect();
            let input = records(&lengths);
            for chunk in [None, Some(64 << 10)] {
                let base = NOW.load(Ordering::SeqCst);
                PEAK.store(base, Ordering::SeqCst);
                {
                    let result = match chunk {
                        None => engine.seqcol_bytes(&input),
                        Some(size) => {
                            let mut d = engine.seqcol_digester();
                            let mut out = Ok(());
                            let mut gz = flate2::read::MultiGzDecoder::new(&input[..]);
                            let mut buffer = vec![0; size];
                            loop {
                                let n = std::io::Read::read(&mut gz, &mut buffer).unwrap();
                                if n == 0 {
                                    break;
                                }
                                if let Err(e) = d.feed(&buffer[..n]) {
                                    out = Err(e);
                                    break;
                                }
                            }
                            out.and_then(|()| d.finish())
                        }
                    };
                    match (&result, computed) {
                        (Ok(c), true) => {
                            assert_eq!(c.names.len(), count);
                            let _ = c.level1();
                        }
                        (Err(SeqColError::Limit(d)), false) => {
                            assert!(d.message.contains("raise the in_memory_decompressed_bytes"));
                        }
                        other => panic!("{cycle:?} x {count}: {:?}", other.0.as_ref().err()),
                    }
                }
                let peak = PEAK.load(Ordering::SeqCst) - base;
                eprintln!(
                    "names {cycle:?} x {count} ({}, {}): peak {peak} bytes ({:.3} of the limit)",
                    if computed { "computed" } else { "rejected" },
                    if chunk.is_some() { "chunked" } else { "whole" },
                    peak as f64 / LIMIT as f64
                );
                assert!(
                    peak <= LIMIT as usize + SLACK,
                    "names {cycle:?} x {count}: peak {peak} > limit {LIMIT} + {SLACK}"
                );
            }
        }
    }
}
