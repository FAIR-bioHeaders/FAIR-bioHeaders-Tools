// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Memory plans: upper bounds of what a call allocates, for a binding that
//! reserves room before it allocates (Wasm; contract BL-5, research R-04).
//! A plan is made from parsed values, or from the length and the delimiters of
//! the very text a reader is about to read, which no escape can shrink
//! (FR-011).
//!
//! The bounds count a growing vector or string at four times its items: it
//! doubles, from a first size of four items (eight bytes), and while it
//! moves both blocks are held.

use super::failure::Failure;
use crate::migrate::{
    CallStep, Change, Edit, Ledger, LedgerEntry, LedgerSource, MigrateOptions, PatchOperation,
};
use crate::value::Value;
use std::fmt::Write as _;
use std::mem::size_of;

/// What a plan's bytes come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    /// A counting pass of the writer that then writes: exact, but for
    /// the text of a number each pass builds.
    Counted,
    /// A text's length, the most values it can hold and its reader's node
    /// limit.
    PerByte {
        /// The text's bytes.
        len: usize,
        /// The most values the text holds, by its `[`, `,` and `:`.
        values: usize,
        /// The most nodes the reader accepts.
        node_limit: u64,
    },
    /// Parsed values.
    Values,
}

/// Room to reserve before a step of a call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RoomPlan {
    /// What the room is for, as an out-of-memory message says it.
    pub what: &'static str,
    /// At least what the step allocates, on this target.
    pub bytes: usize,
    /// Where `bytes` comes from.
    pub basis: Basis,
}

/// Called by the layer before each step that allocates: the Wasm module
/// reserves the room, a native binding returns `Ok`.
pub type Reserve<'a> = &'a mut dyn FnMut(&RoomPlan) -> Result<(), Failure>;

/// For a binding that reserves nothing.
pub fn no_reserve(_: &RoomPlan) -> Result<(), Failure> {
    Ok(())
}

/// One heap block beyond the bytes asked for: the allocator's header and
/// rounding (at most 19 bytes in dlmalloc on wasm32), and a short string's
/// first size of 8 bytes.
const BLOCK: usize = 32;
/// Allocated whatever the input: error texts' fixed parts, small vectors.
const FIXED: usize = 4096;
/// What an engine's build allocates whatever its options: its schemas and
/// profile. In the Wasm module 2.43 MiB when measured, nearly all of it kept
/// by the engine, with room for a larger bundle; the room oracle's test of
/// the engine options fails when that outgrows this.
pub const ENGINE_FIXED: usize = 2816 << 10;
/// The reader, per object member: its slot in a growing vector, its place in
/// the key index (at most four words) and three blocks (the container, the
/// key, the value's text).
const READ_MEMBER: usize = 4 * size_of::<(String, Value)>() + 4 * size_of::<usize>() + 3 * BLOCK;
/// The reader, per value of an array: its slot in a growing vector and two
/// blocks (the container, the value's text).
const READ_ITEM: usize = 4 * size_of::<Value>() + 2 * BLOCK;
/// The reader, per byte of text: decoded strings, which grow as they are
/// read (4), or, when the reader fails, the message. The longest is a
/// repeated key's, at most half the text: its two copies, its `repr` (4
/// bytes a byte) and two messages that hold it, one growing: 10 a byte.
const READ_BYTE: usize = 12;

/// A text in a message: quoted once, in a message that grows (four times),
/// beside the failure's copy and its document's.
const QUOTED: usize = 6;

/// What a migration takes for its options, measured by
/// `tests/binding_room.rs` (at most 4 a byte, 1.2 KiB an operation on 64
/// bits) and by the Wasm module's room oracle. What is written of the edited
/// record is not in it: the engine reserves that by its counted size.
///
/// Per byte: the value in the record, its check and `changes`, one of them
/// growing.
const LATER_BYTE: usize = 4;
/// Per value, and per key: its slots in those copies.
const LATER_NODE: usize = 4 * size_of::<(String, Value)>();
/// Per operation or edit: its entry in `changes`, a growing list, and the
/// blocks of its texts and values.
const LATER_CHANGE: usize = 4 * size_of::<Change>() + LATER_NODE + 6 * BLOCK;
/// Whatever the options, also none: the input's framing, checks and
/// diagnostics. It is twice what the engine reserves for a chunk of its own,
/// so a call needs that much free even with the default options.
const LATER_FIXED: usize = 512 << 10;

impl RoomPlan {
    /// Room to read the JSON `text` with the engine's reader, which accepts
    /// at most `node_limit` nodes. Every value but the first follows a `[`,
    /// a `,` or a `:` of the text itself, so their count (one more for a
    /// value that is cut off) bounds the nodes of any text: one inside a
    /// string only raises it, and an escape can hide one only there. It must
    /// be the very text the reader reads: a text inside a string of it, whose
    /// delimiters may be escaped, is counted when it is read in turn.
    pub fn read_json(what: &'static str, text: &[u8], node_limit: u64) -> RoomPlan {
        let len = text.len();
        let (mut members, mut items) = (0usize, 2usize);
        for b in text {
            members += usize::from(*b == b':');
            items += usize::from(matches!(b, b'[' | b','));
        }
        let most = usize::try_from(node_limit.saturating_add(1)).unwrap_or(usize::MAX);
        let nodes = members
            .saturating_mul(READ_MEMBER)
            .saturating_add(items.saturating_mul(READ_ITEM))
            .min(most.saturating_mul(READ_MEMBER));
        RoomPlan {
            what,
            bytes: FIXED
                .saturating_add(len.saturating_mul(READ_BYTE))
                .saturating_add(nodes),
            basis: Basis::PerByte {
                len,
                values: members.saturating_add(items),
                node_limit,
            },
        }
    }

    /// Room to begin a call: its small blocks (a handle, a short message).
    pub fn call(what: &'static str) -> RoomPlan {
        RoomPlan {
            what,
            bytes: FIXED,
            basis: Basis::Values,
        }
    }

    /// Room to read one chunk of an input: the gzip decoder (about 110 KiB,
    /// made at the first push of a gzip input), the framer's few bytes, a
    /// diagnostic and the call's answer. What grows with the input is not in
    /// it.
    pub fn chunk(what: &'static str) -> RoomPlan {
        RoomPlan {
            what,
            bytes: 256 << 10,
            basis: Basis::Values,
        }
    }

    /// Room to list an engine's capabilities ([`crate::Engine::capabilities`]:
    /// fixed names, whatever the options; measured under 16 KiB).
    pub fn capabilities(what: &'static str) -> RoomPlan {
        RoomPlan {
            what,
            bytes: (16 << 10) + FIXED,
            basis: Basis::Values,
        }
    }

    /// Room for a text whose bytes are counted (`None`: too many to say).
    pub fn text(what: &'static str, bytes: Option<usize>) -> RoomPlan {
        RoomPlan {
            what,
            bytes: bytes.unwrap_or(usize::MAX).saturating_add(FIXED),
            basis: Basis::Counted,
        }
    }

    /// Room for a step of a call that reads ledgers or migrates.
    pub(super) fn step(what: &'static str, step: &CallStep<'_>, later: &RoomPlan) -> RoomPlan {
        match step {
            // Messages name the source.
            CallStep::ReadLedger {
                source,
                text,
                nodes,
            } => {
                let plan = RoomPlan::read_json(what, text, *nodes);
                let name = source.len().saturating_mul(QUOTED);
                RoomPlan {
                    bytes: plan.bytes.saturating_add(name),
                    ..plan
                }
            }
            CallStep::BuildLedger {
                source,
                members,
                into,
            } => RoomPlan::build_ledger(what, source, members, into),
            CallStep::Migrate => *later,
        }
    }

    /// Room to build a ledger's entries from its parsed `members` and to
    /// merge them into `into`, beside both.
    fn build_ledger(
        what: &'static str,
        source: &str,
        members: &[(String, Value)],
        into: &Ledger,
    ) -> RoomPlan {
        let mut bytes = FIXED.saturating_add(source.len());
        let mut add = |more: usize| bytes = bytes.saturating_add(more);
        // The longest text a message quotes, and those of the messages that
        // say why the ledger is not rewritten, held together, joined, and
        // quoted again: at most a later version's, an unknown top level
        // key's, and those of four entries.
        let mut quoted = 0usize;
        let (mut version, mut top) = (0usize, 0usize);
        let (mut in_entries, mut found) = (0usize, 0usize);
        let unknown = |key: &str| debug_len(key).saturating_add(128);
        let mut count = 0usize;
        for (key, value) in members {
            // The line finder decodes the top level's texts.
            quoted = quoted.max(debug_len(key));
            if top == 0 && !matches!(key.as_str(), "ledger_version" | "entries") {
                top = unknown(key);
            }
            match value {
                Value::String(text) if key == "ledger_version" => {
                    version = unknown(text);
                    quoted = quoted.max(debug_len(text));
                }
                Value::String(text) => quoted = quoted.max(debug_len(text)),
                Value::Array(items) if key == "entries" => {
                    count = items.len();
                    for item in items {
                        let Value::Object(fields) = item else {
                            continue;
                        };
                        let known = |k: &str| matches!(k, "file" | "header_type" | "old" | "new");
                        if found < 4 {
                            if let Some((key, _)) = fields.iter().find(|(k, _)| !known(k)) {
                                in_entries = in_entries.saturating_add(unknown(key));
                                found += 1;
                            }
                        }
                        for (key, value) in fields {
                            let Value::String(text) = value else { continue };
                            if !known(key) {
                                continue;
                            }
                            // The entry's text, and `old` and `new` as keys
                            // of both ledgers.
                            let copies = if matches!(key.as_str(), "old" | "new") {
                                3
                            } else {
                                1
                            };
                            add(copies * (text.len() + BLOCK));
                            quoted = quoted.max(debug_len(text));
                        }
                    }
                }
                _ => {}
            }
        }
        // The new ledger's list and maps, the lines of its entries, and the
        // keys and larger tables of the merge.
        add(count.saturating_mul(4 * size_of::<usize>() + 2 * size_of::<(String, String)>()));
        add(ledger_tables(count));
        add(ledger_tables(count.saturating_add(into.len())));
        // A conflict quotes the name and the label of two entries.
        let conflict = into
            .quoted()
            .saturating_add(source.len())
            .saturating_add(quoted);
        add(source.len().max(conflict).saturating_mul(QUOTED));
        add(version
            .saturating_add(top)
            .saturating_add(in_entries)
            .saturating_mul(2 * QUOTED));
        RoomPlan {
            what,
            bytes,
            basis: Basis::Values,
        }
    }

    /// Room to add `entry` to `ledger`, or to say why it cannot be.
    pub(super) fn insert_entry(
        what: &'static str,
        ledger: &Ledger,
        entry: Option<&LedgerEntry>,
    ) -> RoomPlan {
        let (texts, label) = entry.map_or((0, 0), |e| {
            let label = e.file.as_deref().map_or(0, debug_len);
            (e.old.len().saturating_add(e.new.len()), label)
        });
        RoomPlan {
            what,
            bytes: FIXED
                .saturating_add(ledger_tables(ledger.len().saturating_add(1)))
                .saturating_add(texts.saturating_mul(QUOTED))
                .saturating_add(label.saturating_add(ledger.quoted()).saturating_mul(QUOTED)),
            basis: Basis::Values,
        }
    }

    /// Room to build `MigrateOptions` from the parsed `members` of an
    /// options document, beside the document itself.
    pub(super) fn build_options(what: &'static str, members: &[(String, Value)]) -> RoomPlan {
        let mut cost = Cost::default();
        for (key, value) in members {
            cost.quoted(key);
            // The label is moved into the options, not copied.
            let Value::Array(items) = value else { continue };
            for item in items {
                // A slot of the list it goes to (any of the three).
                cost.add(4 * size_of::<PatchOperation>());
                cost.add(4 * size_of::<Edit>().max(size_of::<LedgerSource>()));
                let Value::Object(fields) = item else {
                    continue;
                };
                for (name, field) in fields {
                    cost.quoted(name);
                    match (key.as_str(), name.as_str(), field) {
                        ("operations" | "edits", "path", Value::String(path)) => {
                            cost.quoted(path);
                            cost.add(pointer_bytes(path));
                        }
                        ("operations" | "edits", "op", Value::String(op)) => cost.quoted(op),
                        _ => cost.add(clone_bytes(field)),
                    }
                }
            }
        }
        RoomPlan {
            what,
            bytes: cost.total(),
            basis: Basis::Values,
        }
    }

    /// Room to build a value from the few `members` of an engine's options or
    /// a ledger entry, and an error that quotes one of their keys or texts.
    pub(super) fn build_small(what: &'static str, members: &[(String, Value)]) -> RoomPlan {
        let mut cost = Cost::default();
        for (key, value) in members {
            cost.quoted(key);
            cost.add(clone_bytes(value));
            match value {
                Value::String(text) => cost.quoted(text),
                Value::Object(items) => items.iter().for_each(|(name, _)| cost.quoted(name)),
                Value::Array(items) => {
                    for item in items {
                        // A slot of the list it goes to.
                        cost.add(4 * size_of::<String>());
                        if let Value::String(text) = item {
                            cost.quoted(text);
                        }
                    }
                }
                _ => {}
            }
        }
        RoomPlan {
            what,
            bytes: cost.total(),
            basis: Basis::Values,
        }
    }

    /// [`RoomPlan::build_small`] for the engine's options, with room for the
    /// engine built from them, or an error of that: it quotes the profile or
    /// a lane.
    pub(super) fn build_engine(what: &'static str, members: &[(String, Value)]) -> RoomPlan {
        let plan = RoomPlan::build_small(what, members);
        RoomPlan {
            bytes: plan.bytes.saturating_add(ENGINE_FIXED),
            ..plan
        }
    }

    /// Room for `options` in each later call of a migrate stream: the
    /// operations', the edits' and the label's. The ledgers are read once,
    /// when the stream is made, and take none. From the values, so an
    /// escaped text cannot shrink it.
    pub fn later_calls(what: &'static str, options: &MigrateOptions) -> RoomPlan {
        let mut changes = 0usize;
        let mut nodes = 0usize;
        let mut bytes = 0usize;
        // The longest pointer: resolving one copies its parent's tokens, and
        // an error or a diagnostic quotes one.
        let mut longest = 0usize;
        let mut add = |path: &str, value: Option<&Value>| {
            let (n, b) = value.map_or((0, 0), written);
            changes = changes.saturating_add(1);
            nodes = nodes.saturating_add(n);
            bytes = bytes.saturating_add(path.len()).saturating_add(b);
            let quoted = debug_len(path).saturating_mul(QUOTED);
            longest = longest.max(pointer_bytes(path).saturating_mul(2).saturating_add(quoted));
        };
        for op in &options.operations {
            match op {
                PatchOperation::Add { path, value }
                | PatchOperation::Replace { path, value }
                | PatchOperation::Test { path, value } => add(path.as_str(), Some(value)),
                PatchOperation::Remove { path } => add(path.as_str(), None),
            }
        }
        for edit in &options.edits {
            match edit {
                Edit::Set { path, value } => add(path.as_str(), Some(value)),
                Edit::Remove { path } => add(path.as_str(), None),
            }
        }
        if let Some(label) = &options.label {
            bytes = bytes.saturating_add(label.len());
        }
        RoomPlan {
            what,
            bytes: LATER_FIXED
                .saturating_add(bytes.saturating_mul(LATER_BYTE))
                .saturating_add(nodes.saturating_mul(LATER_NODE))
                .saturating_add(changes.saturating_mul(LATER_CHANGE))
                .saturating_add(longest),
            basis: Basis::Values,
        }
    }

    /// Room to build and drop the text of a number of at most `bound` bytes
    /// (`Number::text_bytes_bound`): its digits and its canonical text, each
    /// growing, and that text with `.0`.
    pub(super) fn number_text(what: &'static str, bound: usize) -> RoomPlan {
        RoomPlan {
            what,
            bytes: FIXED.saturating_add(bound.saturating_mul(9)),
            basis: Basis::Values,
        }
    }

    /// Room for a document of `bytes` bytes, counted, beside `numbers`.
    pub(super) fn counted(what: &'static str, bytes: u64, numbers: &RoomPlan) -> RoomPlan {
        RoomPlan {
            what,
            bytes: usize::try_from(bytes)
                .unwrap_or(usize::MAX)
                .saturating_add(BLOCK)
                .saturating_add(numbers.bytes),
            basis: Basis::Counted,
        }
    }
}

/// A sum, and the longest a text is that a message may quote.
#[derive(Default)]
struct Cost {
    bytes: usize,
    quoted: usize,
}

impl Cost {
    fn add(&mut self, bytes: usize) {
        self.bytes = self.bytes.saturating_add(bytes);
    }

    fn quoted(&mut self, text: &str) {
        self.quoted = self.quoted.max(debug_len(text));
    }

    /// An error quotes one text with `{:?}` in a message that grows (four
    /// times), beside its copy as the error's pointer and the failure's own
    /// copy of the message.
    fn total(self) -> usize {
        FIXED
            .saturating_add(self.bytes)
            .saturating_add(self.quoted.saturating_mul(QUOTED))
    }
}

/// The tables of a ledger of `n` entries, as they grow to that: the list,
/// and two maps of at most 16/7 slots an entry, one byte more a slot, the
/// smaller table still held.
fn ledger_tables(n: usize) -> usize {
    let map = 4 * (size_of::<(String, usize)>() + 1);
    n.saturating_mul(4 * Ledger::ENTRY + 2 * map)
        .saturating_add(4 * Ledger::ENTRY + 8 * map + 8 * BLOCK)
}

/// The bytes `text` takes quoted by `{:?}`, counted without writing it.
pub(crate) fn debug_len(text: &str) -> usize {
    text_len(format_args!("{text:?}"))
}

/// The bytes `text` takes, counted without writing it.
pub(crate) fn text_len(text: std::fmt::Arguments<'_>) -> usize {
    struct Length(usize);
    impl std::fmt::Write for Length {
        fn write_str(&mut self, piece: &str) -> std::fmt::Result {
            self.0 = self.0.saturating_add(piece.len());
            Ok(())
        }
    }
    let mut length = Length(0);
    let _ = length.write_fmt(text);
    length.0
}

/// A parsed `Pointer` of `text`: its copy, and its tokens in a growing
/// vector, one for each `/` (a text of slashes is all tokens).
fn pointer_bytes(text: &str) -> usize {
    let (tokens, blocks) = text.split('/').fold((0usize, 1usize), |(n, b), token| {
        (n + 1, b + usize::from(!token.is_empty()))
    });
    tokens
        .saturating_mul(4 * size_of::<String>())
        .saturating_add(blocks.saturating_mul(BLOCK))
        .saturating_add(text.len().saturating_mul(2))
}

/// The heap a clone of `value` takes (its vectors at their exact size).
pub(crate) fn clone_bytes(value: &Value) -> usize {
    match value {
        Value::Null | Value::Bool(_) => 0,
        // The source text, and a binary value's digits (shorter than it).
        Value::Number(n) => n.lexeme().len().saturating_mul(2) + 2 * BLOCK,
        Value::String(s) => s.len().saturating_add(BLOCK),
        Value::Array(items) => items.iter().fold(BLOCK, |sum, item| {
            sum.saturating_add(size_of::<Value>())
                .saturating_add(clone_bytes(item))
        }),
        Value::Object(items) => items.iter().fold(BLOCK, |sum, (key, item)| {
            sum.saturating_add(size_of::<(String, Value)>() + BLOCK)
                .saturating_add(key.len())
                .saturating_add(clone_bytes(item))
        }),
    }
}

/// The nodes (two for an object member) and bytes of `value` written as
/// JSON. A number counts its source text, which a copy keeps, and the zeros
/// its exponent expands to (`Number::text_bytes_bound`).
fn written(value: &Value) -> (usize, usize) {
    let sum = |(n, b): (usize, usize), (n2, b2): (usize, usize)| {
        (n.saturating_add(n2), b.saturating_add(b2))
    };
    match value {
        Value::Null | Value::Bool(_) => (1, 5),
        Value::Number(n) => (1, n.text_bytes_bound().saturating_add(1)),
        Value::String(s) => (1, super::document::escaped_len(s).saturating_add(3)),
        Value::Array(items) => items
            .iter()
            .fold((1, 2), |total, item| sum(total, written(item))),
        Value::Object(items) => items.iter().fold((1, 2), |total, (key, item)| {
            let key = super::document::escaped_len(key).saturating_add(4);
            sum(sum(total, (1, key)), written(item))
        }),
    }
}
