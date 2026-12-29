// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Working room for the parts of an in-memory combine that do not
//! allocate fallibly (reading the metadata, writing and validating the
//! header, framing and inflating the sequence, hashing, the binding's
//! result). It is reserved and released at once: where memory only grows
//! (Wasm), what was released stays free for that work, so a combine that
//! cannot have it returns [`super::CombineError::OutOfMemory`] instead of running
//! out where it cannot recover (review of #305). Natively a freed large
//! block goes back to the system and a reservation proves nothing (it could
//! only fail a combine that fits), so none is made there.
//!
//! The allowances are measured, not bounds: metadata of a shape the
//! measurements did not cover can need more.

/// Whether the room is reserved at all: only where memory only grows.
pub(crate) const RESERVED: bool = cfg!(target_arch = "wasm32");
/// Fixed allowance (the inflater, the hasher, small buffers, the
/// binding's result).
pub(crate) const FIXED: usize = 512 << 10;
/// Per byte of metadata read (its text, the decoded scalars, the record,
/// the header written from it); measured at up to about 14 times for
/// long scalars, with the input itself counted.
pub(crate) const PER_METADATA_BYTE: usize = 12;
/// Per byte of the header, for its copies, its validation and its parse.
pub(super) const PER_HEADER_BYTE: usize = 16;
/// Per byte of a GFF3 sequence's line 1 (the lead before the header),
/// for the stamp's copies of it: the checksum stream's framer, the
/// header check's buffer and its framer (review of #318: a line 1 of
/// 600 KB trapped there).
pub(super) const PER_LEAD_BYTE: usize = 3;
/// Per YAML node of the record (its tree, the parser's events, the
/// validator's state); measured at up to about 400 bytes for a flow
/// list of small mappings.
pub(super) const PER_NODE: usize = 512;
/// Per digit a number's exponent expands to: the record is checked
/// against the schema with each number in exact positional notation
/// (up to 1,000 digits); measured at about 1.7 bytes per digit for many
/// numbers like `1.5e300` (review of #305).
pub(super) const PER_EXPONENT_DIGIT: usize = 3;
/// Per byte of the header, while it is written (the emitter's output
/// as it grows, FASTA's escaping, the framing); reserved by its size,
/// counted first, before it is written (review of #308: with raised
/// header limits the header can be far larger than the metadata).
pub(super) const PER_WRITTEN_HEADER_BYTE: usize = 6;
/// Per line of the header, for its validation and parse: a table of
/// 24-byte entries per line grows by doubling (up to 72 bytes a line
/// while it is copied). Raised header limits allow hundreds of
/// thousands of short lines (review of #308: 300,000 lines needed a
/// 12 MiB block after the room).
pub(super) const PER_HEADER_LINE: usize = 128;
/// Per node of a record that fails its schema, while it is checked:
/// the validator builds every error before the first is reported (each
/// with its paths, and for `anyOf` the errors of every branch), and
/// each becomes a diagnostic. Measured natively (64-bit, so more than
/// in Wasm) at up to about 4,070 bytes a node, for a list of empty
/// mappings where FHT `derivedFrom` claims are expected (four errors
/// each; review of #315).
pub(crate) const PER_SCHEMA_NODE: usize = 4 << 10;
/// Per byte of the record's text (its strings, keys and numbers'
/// digits) while it fails its schema: the validator's copy of the
/// record and the values its messages quote; measured at about 1.1.
pub(crate) const PER_SCHEMA_TEXT_BYTE: usize = 4;
/// Per node of any record, while it is checked (its selection, its
/// family's checks, the diagnostics they keep): a list of links each
/// warned about (R14) keeps a diagnostic a node, measured natively at
/// about 610 bytes a node (review of #315).
pub(crate) const PER_CHECK_NODE: usize = 1 << 10;
/// Per byte of the record's text while it is checked.
pub(crate) const PER_CHECK_TEXT_BYTE: usize = 2;
/// Per byte that quoting the record's text adds to it (`\x7f` is three
/// more than the byte it stands for), while it is checked: a message
/// that grows by doubling, its copies, and the other messages that quote
/// the same text (a `taxon.uri` fails two rules, a checksum three). A
/// refused `version` of 50,000 DEL trapped (review of PR-10).
pub(crate) const PER_ESCAPED_BYTE: usize = 12;

use std::cell::Cell;

/// Whether a record about to be checked against its schema first
/// reserves room for the check ([`SchemaRoom`]).
#[derive(Clone, Copy)]
enum Schema {
    Off,
    Armed,
    /// The room for a check did not fit (its size): later checks are
    /// skipped, and the call that armed it reports the failure.
    Faulted(usize),
}

thread_local! {
    static SCHEMA: Cell<Schema> = const { Cell::new(Schema::Off) };
}

/// Room for checking records, while this is alive (Wasm only;
/// natively it does nothing). Checking a record is the step of a read
/// whose memory scales with what the record gets wrong, not with its
/// text: a record that fails its schema item by item has several errors
/// a node, all built at once, and a list of links can keep a warning a
/// node (review of #315). The read's room ([`super::Engine::metadata_room`])
/// is estimated before the record exists; so, armed, each record, once
/// read, first reserves and releases room for its checks by its nodes
/// and text counted exactly ([`super::check_room`]), and one that fails
/// its schema more ([`super::schema_room`]). When the room does not fit, that check and every later one is
/// skipped and [`SchemaRoom::fault`] gives its size: the report is
/// incomplete, and the caller returns its out-of-memory error instead.
pub(crate) struct SchemaRoom {
    previous: Schema,
}

impl SchemaRoom {
    pub(crate) fn arm() -> SchemaRoom {
        let state = if RESERVED || armed_everywhere_now() {
            Schema::Armed
        } else {
            Schema::Off
        };
        SchemaRoom {
            previous: SCHEMA.with(|s| s.replace(state)),
        }
    }

    /// The room that did not fit, if a check was skipped.
    pub(crate) fn fault(&self) -> Option<usize> {
        match SCHEMA.with(Cell::get) {
            Schema::Faulted(bytes) => Some(bytes),
            _ => None,
        }
    }
}

impl Drop for SchemaRoom {
    fn drop(&mut self) {
        SCHEMA.with(|s| s.set(self.previous));
    }
}

/// Whether a schema check was skipped for want of room (see
/// [`SchemaRoom`]); later checks are skipped too.
pub(crate) fn schema_skipped() -> bool {
    matches!(SCHEMA.with(Cell::get), Schema::Faulted(_))
}

/// Whether the tables a read builds that grow with its text, not its
/// nodes, grow fallibly: while room is armed ([`SchemaRoom`], so in
/// Wasm only). The YAML reader's check of an outermost flow collection
/// against PyYAML's reading (`yaml_flow`) scans the whole collection
/// before its first node is read, so its tables grow with every item,
/// past `yaml_nodes` too, which the read's room (charged by nodes up to
/// `yaml_nodes`) does not cover (Tools#336). Natively they grow as any
/// table does.
pub(crate) fn fallible_growth() -> bool {
    !matches!(SCHEMA.with(Cell::get), Schema::Off)
}

/// A fallible growth of about `bytes` failed while room is armed
/// ([`fallible_growth`]): the read stops, its report is incomplete, and
/// [`SchemaRoom::fault`] gives the call its out-of-memory error, as for
/// a check whose room did not fit (an earlier fault is kept).
pub(crate) fn growth_failed(bytes: usize) {
    SCHEMA.with(|s| {
        if matches!(s.get(), Schema::Armed) {
            s.set(Schema::Faulted(bytes));
        }
    });
}

#[cfg(test)]
thread_local! {
    /// Test-only: whether [`SchemaRoom::arm`] arms natively too.
    static ARM_EVERYWHERE: Cell<bool> = const { Cell::new(false) };
}

#[cfg(test)]
fn armed_everywhere_now() -> bool {
    ARM_EVERYWHERE.with(Cell::get)
}

#[cfg(not(test))]
#[inline(always)]
const fn armed_everywhere_now() -> bool {
    false
}

/// Test-only: `f` with every [`SchemaRoom::arm`] on this thread arming
/// room natively too (as in Wasm), so a whole call's fallible paths can
/// be refused in turn ([`arm_for_test`] alone is overwritten by the
/// call's own `arm`). Native builds outside tests are unchanged.
#[cfg(test)]
pub(crate) fn armed_everywhere<T>(f: impl FnOnce() -> T) -> T {
    let before = ARM_EVERYWHERE.with(|a| a.replace(true));
    let out = f();
    ARM_EVERYWHERE.with(|a| a.set(before));
    out
}

/// Room armed whatever the target, for tests of the fallible paths
/// natively (where [`SchemaRoom::arm`] arms nothing).
#[cfg(test)]
pub(crate) fn arm_for_test() -> SchemaRoom {
    SchemaRoom {
        previous: SCHEMA.with(|s| s.replace(Schema::Armed)),
    }
}

/// Before a record is checked against its schema: with room armed,
/// reserve and release `needed()` (`None`: nothing more is needed).
/// False when it does not fit: skip the check.
pub(crate) fn schema_fits(needed: impl FnOnce() -> Option<usize>) -> bool {
    match SCHEMA.with(Cell::get) {
        Schema::Off => true,
        Schema::Faulted(_) => false,
        Schema::Armed => {
            let Some(bytes) = needed() else {
                return true;
            };
            let mut reserved = Vec::<u8>::new();
            if reserved.try_reserve_exact(bytes).is_ok() {
                crate::room_mark::reserved(bytes);
                true
            } else {
                SCHEMA.with(|s| s.set(Schema::Faulted(bytes)));
                false
            }
        }
    }
}
