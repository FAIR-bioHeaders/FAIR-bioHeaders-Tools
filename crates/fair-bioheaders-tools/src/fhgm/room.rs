// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

use crate::value::Value;
use std::cell::Cell;

/// Fixed allowance beside each step (small buffers, the hasher).
pub(super) const FIXED: usize = crate::combine::room::FIXED;
/// The first open run's lazy statics: every FHGM contract compiled.
/// Without this allowance a first run grew linear memory by 768 KiB,
/// its 512 KiB fixed room included, and fit in 0.71 MiB free (Node, in
/// 4 KiB steps, never a trap).
pub(super) const INIT: usize = 1 << 20;
/// The bundled registry parsed (13 KB of JSON; a closed lane reads it
/// too): 64 KiB and sixteen bytes a byte of its text.
pub(super) fn registry_init() -> usize {
    (64 << 10) + 16 * fair_bioheaders_tools_bundles::FHGM_REGISTRY.len()
}
/// Per supplied predecessor, for the run's tables: its evidence (six
/// rules), its history row and its view (a Vec grown by doubling holds
/// three times its size at once).
pub(super) const PER_PREDECESSOR: usize = 1024
    + 3 * (std::mem::size_of::<super::SnapshotEvidence>()
        + std::mem::size_of::<(String, super::Snapshot)>()
        + std::mem::size_of::<&[u8]>());
/// Per node of a value checked against a schema (its JSON copy, the
/// ordering table of `first_error_by_path_text`), as combine charges a
/// record's checks.
pub(super) const PER_CHECK_NODE: usize = crate::combine::room::PER_CHECK_NODE;
/// Per byte of its text: the JSON copy, and the instance pointers of
/// the ordering table, which repeat a key once per schema keyword
/// that looks at it.
pub(super) const PER_CHECK_TEXT_BYTE: usize = 4;
/// Per feature row that declares an `ID` (K4): its hash-table slot
/// (three times, while the table doubles), its key, its row list and
/// type, and the line's column table.
pub(super) const PER_ROW: usize = 192;
/// Per byte of a row's `ID` and type (the key and the type are copied;
/// the ID is percent-decoded first).
pub(super) const PER_ROW_TEXT_BYTE: usize = 2;
/// Per node of a value cloned (a kept snapshot's models, the carrier's
/// header): its slot in a Vec grown by doubling and its allocation.
pub(super) const PER_VALUE_NODE: usize = 96;
/// Per byte of a cloned value's text.
pub(super) const PER_VALUE_TEXT_BYTE: usize = 2;

thread_local! {
    static ARMED: Cell<bool> = const { Cell::new(false) };
}

/// Room is reserved while this is alive (Wasm only).
pub(super) struct Armed {
    previous: bool,
}

impl Armed {
    pub(super) fn arm(on: bool) -> Armed {
        Armed {
            previous: ARMED.with(|a| a.replace(on && crate::combine::room::RESERVED)),
        }
    }
}

impl Drop for Armed {
    fn drop(&mut self) {
        ARMED.with(|a| a.set(self.previous));
    }
}

/// Whether room is reserved in this run.
pub(super) fn active() -> bool {
    ARMED.with(Cell::get)
}

/// Reserve `bytes()` and release them at once, when room is armed; the
/// out-of-memory message when they do not fit.
pub(super) fn reserve(bytes: impl FnOnce() -> usize, what: &str) -> Result<(), String> {
    if !active() {
        return Ok(());
    }
    let bytes = bytes();
    let mut room = Vec::<u8>::new();
    if room.try_reserve_exact(bytes).is_err() {
        return Err(format!(
            "memory ran out reserving room to {what} ({bytes} bytes) in the FHGM model check; \
             use a host with more memory"
        ));
    }
    crate::room_mark::reserved(bytes);
    Ok(())
}

/// A value's nodes and text (combine's count).
pub(super) fn size(value: &Value) -> (usize, usize) {
    crate::combine::record_size(value)
}

/// At most the size of a Python `repr` (or `str`) of `value`: four
/// bytes per byte of text (`\x01`), and the separators and quotes of
/// every node.
pub(super) fn repr(value: Option<&Value>) -> usize {
    value.map_or(8, |v| {
        let (nodes, text) = size(v);
        text.saturating_mul(4)
            .saturating_add(nodes.saturating_mul(16))
            .saturating_add(64)
    })
}

/// The size of `str(value)` (a string's own bytes; another value's
/// `repr`).
pub(super) fn text(value: Option<&Value>) -> usize {
    match value {
        Some(Value::String(s)) => s.len(),
        other => repr(other),
    }
}

/// The room a clone of `value` takes.
pub(super) fn clone(value: &Value) -> usize {
    let (nodes, text) = size(value);
    nodes
        .saturating_mul(PER_VALUE_NODE)
        .saturating_add(text.saturating_mul(PER_VALUE_TEXT_BYTE))
}

/// The room checking `value` against a schema takes, and when it fails
/// the schema, the room for its errors too.
pub(super) fn check(value: &Value, fails: bool) -> usize {
    let (nodes, text) = size(value);
    let base = FIXED
        .saturating_add(nodes.saturating_mul(PER_CHECK_NODE))
        .saturating_add(text.saturating_mul(PER_CHECK_TEXT_BYTE));
    if fails {
        base.saturating_add(crate::combine::schema_room(nodes, text))
    } else {
        base
    }
}
