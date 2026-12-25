// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Memory plans: upper bounds of what a call allocates, for a binding that
//! reserves room before it allocates (Wasm; contract BL-5, research R-04).
//! A plan is made from a text's length or from parsed values, never from a
//! scan of raw text, which an escape could shrink (FR-011).
//!
//! The bounds count a growing vector or string at four times its items: it
//! doubles, from a first size of four items (eight bytes), and while it
//! moves both blocks are held.

use super::failure::Failure;
use crate::migrate::{Edit, LedgerSource, MigrateOptions, PatchOperation};
use crate::value::Value;
use std::mem::size_of;

/// What a plan's bytes come from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Basis {
    /// A counting pass of the writer that then writes: exact. Made by the
    /// binding, from `document::count`.
    Counted,
    /// A text's length and its reader's node limit.
    PerByte {
        /// The text's bytes.
        len: usize,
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
/// What a failing engine build allocates whatever its options: at most
/// about 4 KiB when measured, with room for a larger profile.
const ENGINE_FIXED: usize = 64 << 10;
/// The reader, per node: the largest is an object member, its slot in a
/// growing vector, its place in the key index (at most four words) and
/// three blocks (the container, the key, the value's text).
const READ_NODE: usize = 4 * size_of::<(String, Value)>() + 4 * size_of::<usize>() + 3 * BLOCK;
/// The reader, per byte of text: decoded strings, which grow as they are
/// read (4), or, when the reader fails, the message. The longest is a
/// repeated key's, at most half the text: its two copies, its `repr` (4
/// bytes a byte) and two messages that hold it, one growing: 10 a byte.
const READ_BYTE: usize = 12;

/// What later calls of a stream take for its options, per node and per byte
/// written (as the Wasm module has charged since specs/020 P12; PR-08
/// lowers them as far as the room oracle proves safe).
const LATER_NODE: usize = 256;
const LATER_BYTE: usize = 12;
const LATER_FIXED: usize = 512 << 10;

impl RoomPlan {
    /// Room to read `len` bytes of JSON text with the engine's reader, which
    /// accepts at most `node_limit` nodes. The text's length bounds the
    /// nodes too: a value takes at least one byte and what separates it from
    /// the next another, so `len` bytes hold at most `(len + 1) / 2` whole
    /// values, and one that is cut off.
    pub fn read_json(what: &'static str, len: usize, node_limit: u64) -> RoomPlan {
        let nodes = usize::try_from(node_limit.saturating_add(1))
            .unwrap_or(usize::MAX)
            .min(len.div_ceil(2).saturating_add(1));
        RoomPlan {
            what,
            bytes: FIXED
                .saturating_add(len.saturating_mul(READ_BYTE))
                .saturating_add(nodes.saturating_mul(READ_NODE)),
            basis: Basis::PerByte { len, node_limit },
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

    /// [`RoomPlan::build_small`] for the engine's options, with room for an
    /// error of the engine's build: it quotes the profile or a lane, and the
    /// profile's description is already loaded when a lane or limit is
    /// refused. A finished engine is not in it.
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
        let mut nodes = 1usize;
        let mut bytes = 0usize;
        // The longest pointer: resolving one copies its parent's tokens.
        let mut longest = 0usize;
        let mut add = |path: &str, value: Option<&Value>| {
            let (n, b) = value.map_or((0, 0), written);
            nodes = nodes.saturating_add(8).saturating_add(n);
            bytes = bytes
                .saturating_add(64)
                .saturating_add(super::document::escaped_len(path))
                .saturating_add(b);
            longest = longest.max(pointer_bytes(path));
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
            bytes = bytes.saturating_add(super::document::escaped_len(label));
        }
        RoomPlan {
            what,
            bytes: LATER_FIXED
                .saturating_add(bytes.saturating_mul(LATER_BYTE))
                .saturating_add(nodes.saturating_mul(LATER_NODE))
                .saturating_add(longest.saturating_mul(2)),
            basis: Basis::Values,
        }
    }

    /// No room: nothing of the caller's is held.
    pub(super) fn none(what: &'static str) -> RoomPlan {
        RoomPlan {
            what,
            bytes: 0,
            basis: Basis::Values,
        }
    }
}

/// A sum, and the longest text a message may quote.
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
        self.quoted = self.quoted.max(text.len());
    }

    /// An error quotes one text with `{:?}`, at most six bytes a byte, in a
    /// message that grows (four times), beside its copy as the error's
    /// pointer and the failure's own copy of the message.
    fn total(self) -> usize {
        FIXED
            .saturating_add(self.bytes)
            .saturating_add(self.quoted.saturating_mul(6 * 5 + 1))
    }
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
fn clone_bytes(value: &Value) -> usize {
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
