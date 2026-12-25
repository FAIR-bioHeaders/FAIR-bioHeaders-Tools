// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Failures as the bindings report them: one table (contract BL-4,
//! research R-05).

use crate::engine::{Engine, EngineError};
use crate::migrate::MigrateError;
use std::fmt::Write as _;

/// The `FH_E_*` codes of `fhcore.h`, which the Wasm module returns too and
/// PyO3 maps to exception classes.
pub mod code {
    /// An argument was invalid.
    pub const INVALID_ARGUMENT: i32 = 3;
    /// Memory ran out, or a value is out of range.
    pub const RANGE: i32 = 4;
    /// The object is in the wrong state (a finished stream).
    pub const STATE: i32 = 5;
    /// I/O failed.
    pub const IO: i32 = 6;
    /// The call was cancelled.
    pub const CANCELLED: i32 = 7;
    /// The requested profile or lane is not available.
    pub const INCOMPATIBLE: i32 = 8;
    /// A contained internal failure.
    pub const INTERNAL: i32 = 9;
}

/// The bytes a message is cut to when memory for all of it cannot be had.
const CUT_BYTES: usize = 1024;
/// What follows a cut message.
const CUT_NOTE: &str = " [cut: memory ran out]";

/// A failed call.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Failure {
    /// The [`code`].
    pub code: i32,
    /// A machine-readable reason: a migrate usage error's code (M6.5).
    pub reason: Option<&'static str>,
    /// The error's text; its first KiB and a note when memory for all of it
    /// cannot be had.
    pub message: String,
    /// The failed migrate call, for its M9.2 error document.
    pub error: Option<Box<MigrateError>>,
}

impl Failure {
    /// A failure with no reason and no document.
    pub fn new(code: i32, message: impl Into<String>) -> Failure {
        Failure {
            code,
            reason: None,
            message: message.into(),
            error: None,
        }
    }

    /// A failed migrate call. Its message is counted, then written into a
    /// buffer allocated fallibly.
    pub fn migrate(error: MigrateError) -> Failure {
        Failure {
            code: match &error {
                MigrateError::Usage { .. } => code::INVALID_ARGUMENT,
                MigrateError::OutOfMemory { .. } => code::RANGE,
                MigrateError::Engine { error, .. } => engine_code(error),
            },
            reason: error.usage_code().map(|c| c.as_str()),
            message: text_of(&error),
            error: Some(Box::new(error)),
        }
    }

    /// An argument the engine never saw as a value (an unknown container, a
    /// path that is empty): the migrate usage error `bad-options`.
    pub fn bad_argument(message: impl Into<String>) -> Failure {
        Failure::migrate(MigrateError::bad_options(message))
    }

    /// Host misuse of a handle's state: plain text and no document, since
    /// it says nothing about the input.
    pub fn state(message: impl Into<String>) -> Failure {
        Failure::new(code::STATE, message)
    }

    /// The M9.2 error document, for a failed migrate call. A tree for now:
    /// its walker comes with the first binding that moves (specs/021 PR-08).
    pub fn document(&self, engine: &Engine) -> Option<serde_json::Value> {
        self.error.as_ref().map(|e| e.to_json_value(engine))
    }
}

/// An engine error outside `migrate`. Where the gzip decoder ran out of
/// memory, the message is the out-of-memory one, as the Wasm module gives.
impl From<&EngineError> for Failure {
    fn from(error: &EngineError) -> Failure {
        let message = match error {
            EngineError::DecoderMemory(m) => m.out_of_memory_message(),
            _ => text_of(error),
        };
        Failure::new(engine_code(error), message)
    }
}

/// The code of an engine error.
pub fn engine_code(error: &EngineError) -> i32 {
    match error {
        EngineError::Io { .. } => code::IO,
        EngineError::Cancelled => code::CANCELLED,
        EngineError::InvalidArgument { .. } => code::INVALID_ARGUMENT,
        EngineError::IncompatibleProfile { .. } => code::INCOMPATIBLE,
        EngineError::State { .. } => code::STATE,
        EngineError::Internal { .. } => code::INTERNAL,
        // The host's condition, not the file's (Tools#310).
        EngineError::DecoderMemory(_) => code::RANGE,
    }
}

/// `error`'s text, in a buffer of its exact size allocated fallibly, or cut.
fn text_of(error: &dyn std::fmt::Display) -> String {
    let mut length = Length(0);
    // A `Display` that fails is a bug; what it wrote is still its text.
    let _ = write!(length, "{error}");
    let mut out = String::new();
    if out.try_reserve_exact(length.0).is_ok() {
        let _ = write!(out, "{error}");
        return out;
    }
    cut_text(error)
}

/// The first [`CUT_BYTES`] of `error`'s text (whole characters), and a note
/// when that is not all of it. About 1 KiB, allocated infallibly: in the Wasm
/// module it comes from the 64 KiB emergency block.
pub(super) fn cut_text(error: &dyn std::fmt::Display) -> String {
    let mut cut = Cut {
        text: String::with_capacity(CUT_BYTES + CUT_NOTE.len()),
        full: false,
    };
    let _ = write!(cut, "{error}");
    if cut.full {
        cut.text.push_str(CUT_NOTE);
    }
    cut.text
}

struct Length(usize);

impl std::fmt::Write for Length {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        self.0 = self.0.saturating_add(s.len());
        Ok(())
    }
}

/// Keeps the first [`CUT_BYTES`].
struct Cut {
    text: String,
    /// Something was dropped: nothing after it is kept.
    full: bool,
}

impl std::fmt::Write for Cut {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        if self.full {
            return Ok(());
        }
        let mut end = s.len().min(CUT_BYTES - self.text.len());
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        self.text.push_str(&s[..end]);
        self.full = end < s.len();
        Ok(())
    }
}
