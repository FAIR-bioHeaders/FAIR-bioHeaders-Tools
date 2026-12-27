// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! A marker for the Wasm room oracle (specs/021 research R-01): each
//! reserve-and-release room the engine makes calls [`reserved`] while its
//! block is still held, so the oracle counts that block as room rather
//! than as a temporary. A buffer that grows fallibly outside any room does it
//! with [`TryGrow`], which tells the oracle once it has the block: failing
//! there is an error the caller handles, never a trap. Test-only: without the
//! `room-oracle` feature the marks are empty inline functions; with it, hooks
//! the Wasm crate sets.

use std::collections::TryReserveError;

/// `bytes` of room were just reserved, in a block still held and given
/// back next with no allocation between.
#[inline(always)]
pub fn reserved(bytes: usize) {
    #[cfg(feature = "room-oracle")]
    on::reserved(bytes);
    #[cfg(not(feature = "room-oracle"))]
    let _ = bytes;
}

/// `try_reserve` and `try_reserve_exact`, the block told to the oracle when
/// one was taken: only a request that could have failed is ever marked.
pub trait TryGrow {
    /// `try_reserve`.
    fn try_grow(&mut self, additional: usize) -> Result<(), TryReserveError>;
    /// `try_reserve_exact`.
    fn try_grow_exact(&mut self, additional: usize) -> Result<(), TryReserveError>;
}

macro_rules! try_grow {
    ($size:expr) => {
        #[inline(always)]
        fn try_grow(&mut self, additional: usize) -> Result<(), TryReserveError> {
            let had = self.capacity();
            self.try_reserve(additional)?;
            grown(self.as_ptr() as usize, had, self.capacity(), $size);
            Ok(())
        }

        #[inline(always)]
        fn try_grow_exact(&mut self, additional: usize) -> Result<(), TryReserveError> {
            let had = self.capacity();
            self.try_reserve_exact(additional)?;
            grown(self.as_ptr() as usize, had, self.capacity(), $size);
            Ok(())
        }
    };
}

impl<T> TryGrow for Vec<T> {
    try_grow!(size_of::<T>());
}

impl TryGrow for String {
    try_grow!(1);
}

/// A buffer at `at` of `had` items has `capacity` after a fallible request.
#[inline(always)]
fn grown(at: usize, had: usize, capacity: usize, size: usize) {
    #[cfg(feature = "room-oracle")]
    if capacity != had {
        on::grown(at, capacity * size);
    }
    #[cfg(not(feature = "room-oracle"))]
    let _ = (at, had, capacity, size);
}

/// Set the hooks [`reserved`] and [`TryGrow`] call (the Wasm oracle's).
#[cfg(feature = "room-oracle")]
pub fn set_hooks(reserved: fn(usize), grown: fn(usize, usize)) {
    on::HOOKS.with(|h| h.set(Some((reserved, grown))));
}

#[cfg(feature = "room-oracle")]
mod on {
    use std::cell::Cell;

    type Hooks = (fn(usize), fn(usize, usize));

    thread_local! {
        pub(super) static HOOKS: Cell<Option<Hooks>> = const { Cell::new(None) };
    }

    pub(super) fn reserved(bytes: usize) {
        if let Some((hook, _)) = HOOKS.with(Cell::get) {
            hook(bytes);
        }
    }

    pub(super) fn grown(at: usize, bytes: usize) {
        if let Some((_, hook)) = HOOKS.with(Cell::get) {
            hook(at, bytes);
        }
    }
}
