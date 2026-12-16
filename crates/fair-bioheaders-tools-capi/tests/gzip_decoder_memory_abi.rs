// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The gzip decoder's memory through the C ABI (Tools#310, review of #329):
//! an allocator that refuses the decoder's 64 KiB output buffer makes
//! `fh_engine_verify_parent_links` (a gzip target, a gzip parent) fail with
//! `FH_E_RANGE` and the decoder's message, never `FH_E_INTERNAL`.

use fhcore::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::Write;
use std::path::Path;
use std::ptr;

struct Refusing;

thread_local! {
    /// Refuse the next `alloc` of 64 KiB at alignment 1 (the decoder's
    /// output buffer) when set.
    static REFUSE: Cell<bool> = const { Cell::new(false) };
}

unsafe impl GlobalAlloc for Refusing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let refuse = layout.size() == 64 << 10
            && layout.align() == 1
            && REFUSE.try_with(|r| r.replace(false)).unwrap_or(false);
        if refuse {
            return ptr::null_mut();
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Refusing = Refusing;

const DECODER_MEMORY: &str =
    "internal error: memory ran out making the gzip decoder (its output buffer, 65536 bytes)";

fn gzip(data: &[u8]) -> Vec<u8> {
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    encoder.write_all(data).unwrap();
    encoder.finish().unwrap()
}

fn example() -> Vec<u8> {
    std::fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/example.fhr.fasta"))
        .unwrap()
}

fn error_text(err: *mut fh_error) -> String {
    assert!(!err.is_null());
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(unsafe { std::slice::from_raw_parts(p, n) }).into_owned();
    unsafe { fh_error_free(err) };
    text
}

fn engine() -> *mut fh_engine {
    let mut e = ptr::null_mut();
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, &mut err) },
        FH_OK
    );
    e
}

fn parent_links(e: *const fh_engine, target: &[u8], parent: Option<&[u8]>) -> (fh_rc, String) {
    let mut set = ptr::null_mut();
    assert_eq!(unsafe { fh_parent_set_new(&mut set) }, FH_OK);
    if let Some(parent) = parent {
        let mut index = 0;
        let rc = unsafe {
            fh_parent_set_add(
                set,
                b"p".as_ptr(),
                1,
                FH_C_AUTO,
                parent.as_ptr(),
                parent.len(),
                &mut index,
            )
        };
        assert_eq!(rc, FH_OK);
    }
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    REFUSE.with(|x| x.set(true));
    let rc = unsafe {
        fh_engine_verify_parent_links(
            e,
            FH_C_AUTO,
            target.as_ptr(),
            target.len(),
            set,
            0,
            &mut r,
            &mut err,
        )
    };
    REFUSE.with(|x| x.set(false));
    let text = if rc == FH_OK {
        unsafe { fh_parentlinks_free(r) };
        String::new()
    } else {
        error_text(err)
    };
    unsafe { fh_parent_set_free(set) };
    (rc, text)
}

#[test]
fn parent_links_report_the_decoders_memory_as_range() {
    let e = engine();
    let plain = example();
    let gz = gzip(&plain);
    // A gzip target, then a gzip parent of a plain target.
    for (target, parent) in [(&gz[..], None), (&plain[..], Some(&gz[..]))] {
        let (rc, message) = parent_links(e, target, parent);
        assert_eq!((rc, message.as_str()), (FH_E_RANGE, DECODER_MEMORY));
    }
    unsafe { fh_engine_free(e) };
}
