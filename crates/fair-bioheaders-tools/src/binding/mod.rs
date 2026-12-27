// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! What the three bindings (C ABI, PyO3, Wasm) share: reading options,
//! writing documents, mapping failures and planning memory
//! (specs/021-shared-binding-layer/contracts/binding-layer.md).
//!
//! **Not part of the stable API**: public only for the sibling crates, and
//! it may change in any release. It holds no PyO3, C or Wasm types
//! (FR-005): a binding turns its transport into bytes, calls the layer,
//! reserves the room the layer plans (Wasm only) and hands the result back.
//!
//! - [`options`]: options text to engine values, with the engine's reader.
//! - [`calls`]: `migrate` and the ledger merge, in steps that reserve room.
//! - [`document`]: one walker per document, counted and then written.
//! - [`failure`]: one table of codes, reasons and messages.
//! - [`results`]: the walkers of the report family's documents.
//! - [`views`]: the walkers of the derived JSON views.
//! - [`room`]: upper bounds of what a call allocates.

pub mod calls;
pub mod computed;
pub mod document;
pub mod failure;
pub mod options;
pub mod results;
pub mod room;
pub mod views;

#[cfg(test)]
mod tests;
