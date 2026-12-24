// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A marker for the Wasm room oracle (specs/021 research R-01): each
//! reserve-and-release room the engine makes calls [`reserved`] while its
//! block is still held, so the oracle counts that block as room rather
//! than as a temporary. Test-only: without the `room-oracle` feature the
//! call is an empty inline function; with it, a hook the Wasm crate sets.

/// `bytes` of room were just reserved, in a block still held and given
/// back next with no allocation between.
#[inline(always)]
pub fn reserved(bytes: usize) {
    #[cfg(feature = "room-oracle")]
    on::reserved(bytes);
    #[cfg(not(feature = "room-oracle"))]
    let _ = bytes;
}

/// Set the hook [`reserved`] calls (the Wasm oracle's).
#[cfg(feature = "room-oracle")]
pub fn set_hook(hook: fn(usize)) {
    on::HOOK.with(|h| h.set(Some(hook)));
}

#[cfg(feature = "room-oracle")]
mod on {
    use std::cell::Cell;

    thread_local! {
        pub(super) static HOOK: Cell<Option<fn(usize)>> = const { Cell::new(None) };
    }

    pub(super) fn reserved(bytes: usize) {
        if let Some(hook) = HOOK.with(Cell::get) {
            hook(bytes);
        }
    }
}
