// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The parent-checksum ledger (specs/020 contracts/migrate.md M8): read,
//! merged by `old` (M8.1) and written as the `snake_case` document with
//! `ledger_version` on every surface.

use super::document::LedgerDocument;
use super::{CallStep, CallSteps, MigrateError, UsageCode, every_step};
use crate::engine::Engine;
use crate::room_mark::TryGrow;
use crate::value::Value;
use std::collections::HashMap;
use std::sync::Arc;

/// The ledger document version this engine writes and reads (major 1).
pub(super) const LEDGER_VERSION: &str = "1.0";

/// One ledger file: its name for messages, and its text (M2 `ledger`).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct LedgerSource {
    /// The name messages use for the file (never opened by the engine).
    pub source: String,
    /// The file's text.
    pub document: String,
}

impl LedgerSource {
    /// A ledger source.
    pub fn new(source: impl Into<String>, document: impl Into<String>) -> LedgerSource {
        LedgerSource {
            source: source.into(),
            document: document.into(),
        }
    }
}

/// One ledger entry (M8): `old` and `new` are canonical checksums; `file`
/// and `header_type` are informational.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LedgerEntry {
    /// The file's label (`label` option), never opened.
    pub file: Option<String>,
    /// FHR, FHP, FHGFF3 or FHT.
    pub header_type: String,
    /// The checksum before migration.
    pub old: String,
    /// The checksum after migration.
    pub new: String,
}

impl LedgerEntry {
    /// An entry.
    pub fn new(
        file: Option<String>,
        header_type: impl Into<String>,
        old: impl Into<String>,
        new: impl Into<String>,
    ) -> LedgerEntry {
        LedgerEntry {
            file,
            header_type: header_type.into(),
            old: old.into(),
            new: new.into(),
        }
    }

    /// Whether `old` equals `new` (an identity entry, M3.3).
    pub fn is_identity(&self) -> bool {
        self.old == self.new
    }
}

/// Where an entry came from, for conflict messages. The source name is
/// shared by every entry of its ledger (one copy per ledger, not per
/// entry: a long name must not cost entries × its length, review of P12).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Origin {
    source: Option<Arc<str>>,
    line: Option<usize>,
}

/// `NAME line N (file "LABEL", OLD -> NEW)`, for messages: written into the
/// message, never on its own (a name or a label may be long).
struct Described<'a>(&'a LedgerEntry, &'a Origin);

impl std::fmt::Display for Described<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Described(entry, origin) = self;
        match (&origin.source, origin.line) {
            (Some(source), Some(line)) => write!(f, "{source} line {line}")?,
            (Some(source), None) => f.write_str(source)?,
            (None, _) => f.write_str("the new entry")?,
        }
        match &entry.file {
            Some(file) => write!(f, " (file {file:?}")?,
            None => f.write_str(" (no file label")?,
        }
        write!(f, ", {} -> {})", entry.old, entry.new)
    }
}

/// The merged ledger (M8.1): entries keyed by the exact `old` string, in
/// first-seen order.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Ledger {
    entries: Vec<(LedgerEntry, Origin)>,
    /// `old` to its entry's position in `entries`.
    by_old: HashMap<String, usize>,
    /// How many entries have each `new`.
    by_new: HashMap<String, usize>,
    /// Why this ledger may be read but not rewritten: it was read from a
    /// document this engine would not write back whole (a later minor
    /// `ledger_version`, or keys it does not know). `None`: rewritable.
    foreign: Option<String>,
    /// The bytes of the longest name and label a message about one of
    /// these entries may quote.
    quoted: usize,
}

/// The bytes [`Described`] writes of the name and the label.
fn quoted_bytes(entry: &LedgerEntry, origin: &Origin) -> usize {
    let label = entry
        .file
        .as_deref()
        .map_or(0, crate::binding::room::debug_len);
    origin
        .source
        .as_ref()
        .map_or(0, |s| s.len())
        .saturating_add(label)
}

fn merge_oom(n: usize) -> MigrateError {
    MigrateError::out_of_memory(format!(
        "memory ran out reserving room to merge {n} ledger entries; use a host with more memory"
    ))
}

/// `s` copied, or `None` when memory runs out.
fn try_clone(s: &str) -> Option<String> {
    let mut out = String::new();
    out.try_grow_exact(s.len()).ok()?;
    out.push_str(s);
    Some(out)
}

fn bad_ledger(source: &str, message: impl std::fmt::Display) -> MigrateError {
    MigrateError::usage(UsageCode::BadLedger, None, format!("{source}: {message}"))
}

/// The usage error of an entry that is refused, or out of memory. Its message
/// names a ledger and quotes labels of any length, and may be written in a
/// call long after the ledger was read: room (Wasm only) for it and the
/// failure's copy is reserved first, by its counted size.
fn refusal(code: UsageCode, text: std::fmt::Arguments<'_>) -> MigrateError {
    let bytes = crate::binding::room::text_len(text);
    let room = bytes.saturating_mul(2).saturating_add(4096);
    if let Err(e) = crate::combine::reserve_room(room, "say why the ledger entry is refused") {
        return super::file::from_combine(e);
    }
    let mut message = String::new();
    if message.try_grow_exact(bytes).is_err() {
        return MigrateError::out_of_memory(
            "memory ran out saying why the ledger entry is refused",
        );
    }
    let _ = std::fmt::Write::write_fmt(&mut message, text);
    MigrateError::usage(code, None, message)
}

/// Whether `v` is a `ledger_version` this engine reads: `1.` and a minor
/// of ASCII digits.
fn version_minor(v: &str) -> Option<&str> {
    let minor = v.strip_prefix("1.")?;
    (!minor.is_empty() && minor.bytes().all(|b| b.is_ascii_digit())).then_some(minor)
}

/// The reader limits of a ledger document: at most `metadata_bytes`, its
/// scalars too (a ledger is not a record; `scalar_bytes` does not apply,
/// M12); its nodes at most one per 22 bytes (an entry is at least 110 bytes
/// and at most 5 nodes, so a well-formed ledger always fits, and a document
/// of anything else stops early); depth 8 (a ledger is 4 levels).
fn ledger_limits(metadata_bytes: u64) -> crate::yaml::YamlLimits {
    crate::yaml::YamlLimits {
        nodes: (metadata_bytes / 22).saturating_add(16),
        depth: 8,
        scalar_bytes: metadata_bytes,
    }
}

impl Ledger {
    /// An empty ledger.
    pub(crate) fn new() -> Ledger {
        Ledger::default()
    }

    /// Read and merge the `ledger` option's items (M2, M8.1); messages name
    /// each `source` and the line where each entry starts. The default
    /// limits apply ([`Ledger::from_json`]); [`Ledger::from_sources_with`]
    /// takes an engine's.
    pub fn from_sources(sources: &[LedgerSource]) -> Result<Ledger, MigrateError> {
        Ledger::read_sources(sources, default_metadata_bytes())
    }

    /// [`Ledger::from_sources`] under `engine`'s `metadata_bytes` limit.
    pub fn from_sources_with(
        engine: &Engine,
        sources: &[LedgerSource],
    ) -> Result<Ledger, MigrateError> {
        Ledger::read_sources(sources, engine_metadata_bytes(engine))
    }

    fn read_sources(sources: &[LedgerSource], cap: u64) -> Result<Ledger, MigrateError> {
        crate::engine::guard(|| {
            let mut ledger = Ledger::new();
            for source in sources {
                ledger.merge_text_unguarded(
                    source.document.as_bytes(),
                    &source.source,
                    cap,
                    &mut every_step,
                )?;
            }
            Ok(ledger)
        })
    }

    /// Read one ledger document; `source` names it in messages. A document
    /// of only white space is an empty ledger (a new ledger file). The
    /// default `metadata_bytes` limit applies (64 MiB);
    /// [`Ledger::from_json_with`] takes an engine's.
    ///
    /// A `ledger_version` `1.N` with a later minor than this engine's, or
    /// keys this engine does not know, reads; such a ledger cannot be
    /// rewritten ([`Ledger::rewrite_json`]), so nothing is dropped.
    pub fn from_json(json: &[u8], source: &str) -> Result<Ledger, MigrateError> {
        crate::engine::guard(|| Ledger::read_alone(json, source, default_metadata_bytes()))
    }

    /// [`Ledger::from_json`] under `engine`'s `metadata_bytes` limit.
    pub fn from_json_with(
        engine: &Engine,
        json: &[u8],
        source: &str,
    ) -> Result<Ledger, MigrateError> {
        crate::engine::guard(|| Ledger::read_alone(json, source, engine_metadata_bytes(engine)))
    }

    fn read_alone(json: &[u8], source: &str, cap: u64) -> Result<Ledger, MigrateError> {
        Ledger::new().read(json, source, cap, &mut every_step)
    }

    /// Read a ledger's text and merge it, telling `step` before each: the
    /// steps of [`super::prepare`] and of a ledger merge.
    pub(crate) fn merge_text(
        &mut self,
        json: &[u8],
        source: &str,
        cap: u64,
        step: CallSteps<'_>,
    ) -> Result<(), MigrateError> {
        crate::engine::guard(|| self.merge_text_unguarded(json, source, cap, step))
    }

    fn merge_text_unguarded(
        &mut self,
        json: &[u8],
        source: &str,
        cap: u64,
        step: CallSteps<'_>,
    ) -> Result<(), MigrateError> {
        let read = self.read(json, source, cap, step)?;
        self.merge_unguarded(read)
    }

    /// Read a ledger that is then merged into `self`.
    fn read(
        &self,
        json: &[u8],
        source: &str,
        cap: u64,
        step: CallSteps<'_>,
    ) -> Result<Ledger, MigrateError> {
        // The caller has its own failure.
        let refused = || MigrateError::out_of_memory(String::new());
        if json.len() as u64 > cap {
            return Err(bad_ledger(
                source,
                format!("over the metadata_bytes limit ({cap} bytes)"),
            ));
        }
        let text = std::str::from_utf8(json).map_err(|_| bad_ledger(source, "not UTF-8"))?;
        if text
            .bytes()
            .all(|b| matches!(b, b' ' | b'\t' | b'\n' | b'\r'))
        {
            return Ok(Ledger::new());
        }
        // The top level is an object: anything else is refused before the
        // reader builds it (a hostile `[0,0,...]` costs nothing).
        if text
            .trim_start_matches([' ', '\t', '\n', '\r'])
            .as_bytes()
            .first()
            != Some(&b'{')
        {
            return Err(bad_ledger(source, "a ledger is a JSON object"));
        }
        let limits = ledger_limits(cap);
        if !step(&CallStep::ReadLedger {
            source,
            text: json,
            nodes: limits.nodes,
        }) {
            return Err(refused());
        }
        let loaded = crate::json::load(text, limits).map_err(|e| bad_ledger(source, e.message))?;
        if loaded.non_finite.is_some() {
            return Err(bad_ledger(source, "a number is not finite (R13)"));
        }
        let Some(Value::Object(top)) = loaded.value else {
            return Err(bad_ledger(source, "a ledger is a JSON object"));
        };
        if !step(&CallStep::BuildLedger {
            source,
            members: &top,
            into: self,
        }) {
            return Err(refused());
        }
        let member = |key: &str| top.iter().find(|(k, _)| k == key).map(|(_, v)| v);
        let mut foreign: Vec<String> = Vec::new();
        match member("ledger_version") {
            Some(Value::String(v)) => match version_minor(v) {
                Some(minor) if minor.trim_start_matches('0').is_empty() => {}
                Some(_) => foreign.push(format!(
                    "its ledger_version {v:?} is later than this engine's {LEDGER_VERSION:?}"
                )),
                None => {
                    return Err(bad_ledger(
                        source,
                        format!(
                            "ledger_version {v:?} is not supported (this engine reads 1.N, N digits)"
                        ),
                    ));
                }
            },
            _ => return Err(bad_ledger(source, "ledger_version \"1.0\" is missing")),
        }
        if let Some((key, _)) = top
            .iter()
            .find(|(k, _)| k != "ledger_version" && k != "entries")
        {
            foreign.push(format!(
                "it has the key {key:?}, which this engine does not know"
            ));
        }
        let Some(Value::Array(items)) = member("entries") else {
            return Err(bad_ledger(source, "entries must be an array"));
        };
        let lines = entry_lines(text);
        let mut ledger = Ledger::new();
        let name: Arc<str> = Arc::from(source);
        for (i, item) in items.iter().enumerate() {
            let line = lines.get(i).copied();
            let at = |what: &str| {
                bad_ledger(
                    source,
                    match line {
                        Some(line) => format!("entry at line {line}: {what}"),
                        None => format!("entry {i}: {what}"),
                    },
                )
            };
            let Value::Object(fields) = item else {
                return Err(at("an entry is an object"));
            };
            let field = |key: &str| fields.iter().find(|(k, _)| k == key).map(|(_, v)| v);
            let text_field = |key: &str| match field(key) {
                Some(Value::String(s)) => Ok(s.clone()),
                _ => Err(at(&format!("{key} must be a string"))),
            };
            if foreign.len() < 4 {
                if let Some((key, _)) = fields
                    .iter()
                    .find(|(k, _)| !matches!(k.as_str(), "file" | "header_type" | "old" | "new"))
                {
                    foreign.push(format!(
                        "an entry{} has the key {key:?}, which this engine does not know",
                        line.map_or_else(String::new, |l| format!(" at line {l}"))
                    ));
                }
            }
            let file = match field("file") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(s.clone()),
                Some(_) => return Err(at("file must be a string or null")),
            };
            let header_type = text_field("header_type")?;
            let old = text_field("old")?;
            let new = text_field("new")?;
            for (key, value) in [("old", &old), ("new", &new)] {
                if !crate::checksum::is_canonical_base64_digest(value.as_bytes()) {
                    return Err(at(&format!(
                        "{key} {value:?} is not a canonical checksum (FORMAT R4)"
                    )));
                }
            }
            ledger.insert_from(
                LedgerEntry {
                    file,
                    header_type,
                    old,
                    new,
                },
                Origin {
                    source: Some(Arc::clone(&name)),
                    line,
                },
            )?;
        }
        if !foreign.is_empty() {
            ledger.foreign = Some(format!("{source}: {}", foreign.join("; ")));
        }
        Ok(ledger)
    }

    /// Merge another ledger (M8.1); `Err(ledger-conflict)` names both
    /// entries. A ledger that cannot be rewritten stays so.
    pub fn merge(&mut self, other: Ledger) -> Result<(), MigrateError> {
        crate::engine::guard(|| self.merge_unguarded(other))
    }

    /// Atomic: every entry of `other` is checked against `self` first, and
    /// room for all of them is reserved, so a conflict or running out of
    /// memory leaves `self` as it was (review thread #380, ledger.rs:341).
    /// `other`'s own entries have distinct `old` values (it is a merged
    /// ledger), so checking each against `self` before any is inserted is
    /// the same as checking them in turn.
    fn merge_unguarded(&mut self, other: Ledger) -> Result<(), MigrateError> {
        for (entry, origin) in &other.entries {
            Ledger::check_canonical(entry, origin)?;
            if let Some(&at) = self.by_old.get(&entry.old) {
                let slot = &self.entries[at];
                if !(slot.0.new == entry.new || entry.is_identity() || slot.0.is_identity()) {
                    return Err(Ledger::conflict(slot, entry, origin));
                }
            }
        }
        // Room for every entry before anything changes, so running out of
        // memory leaves `self` as it was too (M12: never an abort).
        let n = other.entries.len();
        self.entries
            .try_grow(n)
            .and_then(|()| self.by_old.try_reserve(n))
            .and_then(|()| self.by_new.try_reserve(n))
            .map_err(|_| merge_oom(n))?;
        // The map keys too, so no allocation is left inside the loop.
        let mut keys = Vec::new();
        keys.try_grow_exact(n).map_err(|_| merge_oom(n))?;
        for (entry, _) in &other.entries {
            keys.push((
                try_clone(&entry.old).ok_or_else(|| merge_oom(n))?,
                try_clone(&entry.new).ok_or_else(|| merge_oom(n))?,
            ));
        }
        if self.foreign.is_none() {
            self.foreign = other.foreign;
        }
        for ((entry, origin), keys) in other.entries.into_iter().zip(keys) {
            self.insert_keyed(entry, origin, keys)?;
        }
        Ok(())
    }

    /// Add an entry (M8.1): equal `old` and `new` are one entry (the first
    /// `file` is kept); `X → Y` supersedes an identity `X → X`; two
    /// non-identity entries with one `old` and different `new` are a
    /// `ledger-conflict`.
    pub fn insert(&mut self, entry: LedgerEntry) -> Result<(), MigrateError> {
        crate::engine::guard(|| self.insert_from(entry, Origin::default()))
    }

    /// Whether [`Ledger::insert`] of `entry` would succeed, without
    /// changing the ledger or copying it (M3.1 step 9: a returned entry is
    /// checked against the ledger before anything is written).
    pub(crate) fn check_insert(&self, entry: &LedgerEntry) -> Result<(), MigrateError> {
        let origin = Origin::default();
        Ledger::check_canonical(entry, &origin)?;
        let Some(&at) = self.by_old.get(&entry.old) else {
            return Ok(());
        };
        let slot = &self.entries[at];
        if slot.0.new == entry.new || entry.is_identity() || slot.0.is_identity() {
            return Ok(());
        }
        Err(Ledger::conflict(slot, entry, &origin))
    }

    fn check_canonical(entry: &LedgerEntry, origin: &Origin) -> Result<(), MigrateError> {
        if !crate::checksum::is_canonical_base64_digest(entry.old.as_bytes())
            || !crate::checksum::is_canonical_base64_digest(entry.new.as_bytes())
        {
            return Err(refusal(
                UsageCode::BadLedger,
                format_args!(
                    "{}: old and new must be canonical checksums (FORMAT R4)",
                    Described(entry, origin)
                ),
            ));
        }
        Ok(())
    }

    fn conflict(
        slot: &(LedgerEntry, Origin),
        entry: &LedgerEntry,
        origin: &Origin,
    ) -> MigrateError {
        refusal(
            UsageCode::LedgerConflict,
            format_args!(
                "ledger conflict for {}: {} and {} give different new checksums. \
                 Decide which run is right (usually the later one), delete the other entry from its \
                 ledger file, and rerun",
                entry.old,
                Described(&slot.0, &slot.1),
                Described(entry, origin)
            ),
        )
    }

    fn insert_from(&mut self, entry: LedgerEntry, origin: Origin) -> Result<(), MigrateError> {
        let keys = (entry.old.clone(), entry.new.clone());
        self.insert_keyed(entry, origin, keys)
    }

    /// [`Ledger::insert_from`] with the map keys (`old`, `new`) already
    /// made, so that a merge allocates nothing while it changes `self`.
    fn insert_keyed(
        &mut self,
        entry: LedgerEntry,
        origin: Origin,
        (old_key, new_key): (String, String),
    ) -> Result<(), MigrateError> {
        Ledger::check_canonical(&entry, &origin)?;
        self.quoted = self.quoted.max(quoted_bytes(&entry, &origin));
        let Some(&at) = self.by_old.get(&entry.old) else {
            self.by_old.insert(old_key, self.entries.len());
            *self.by_new.entry(new_key).or_default() += 1;
            self.entries.push((entry, origin));
            return Ok(());
        };
        let slot = &mut self.entries[at];
        if slot.0.new == entry.new || entry.is_identity() {
            return Ok(());
        }
        if slot.0.is_identity() {
            if let Some(n) = self.by_new.get_mut(&slot.0.new) {
                *n -= 1;
                if *n == 0 {
                    self.by_new.remove(&slot.0.new);
                }
            }
            *self.by_new.entry(new_key).or_default() += 1;
            *slot = (entry, origin);
            return Ok(());
        }
        Err(Ledger::conflict(slot, &entry, &origin))
    }

    /// The entry whose `old` is exactly `old` (M8: exact strings).
    pub fn lookup(&self, old: &str) -> Option<&LedgerEntry> {
        self.by_old.get(old).map(|&i| &self.entries[i].0)
    }

    /// How many entries there are.
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    /// The bytes an entry takes in the list, without its texts.
    pub(crate) const ENTRY: usize = size_of::<(LedgerEntry, Origin)>();

    /// The most bytes of names and labels, or of [`Ledger::rewrite_json`]'s
    /// refusal, that a message about this ledger quotes for one entry.
    pub(crate) fn quoted(&self) -> usize {
        self.quoted
            .max(self.foreign.as_ref().map_or(0, String::len))
    }

    /// Whether some entry's `new` is exactly `value`.
    pub(crate) fn is_new(&self, value: &str) -> bool {
        self.by_new.contains_key(value)
    }

    /// The entries, in first-seen order.
    pub fn entries(&self) -> impl Iterator<Item = &LedgerEntry> {
        self.entries.iter().map(|(e, _)| e)
    }

    /// The `snake_case` ledger document (M8), on every surface: two-space
    /// indentation, entries in first-seen order, a final line feed. To write a
    /// ledger back over the file it was read from, use
    /// [`Ledger::rewrite_json`].
    pub fn to_json(&self) -> String {
        crate::binding::document::file_text(&LedgerDocument::new(self))
    }

    /// The document to write back over the ledger file this ledger was
    /// read from (M8.3). A ledger read from a later minor `ledger_version`,
    /// or with keys this engine does not know, is a usage error
    /// `bad-ledger`: rewriting it would drop what this engine cannot write.
    pub fn rewrite_json(&self) -> Result<String, MigrateError> {
        Ok(crate::binding::document::file_text(&self.rewrite()?))
    }

    /// [`Ledger::rewrite_json`]'s document, for a binding that counts it
    /// before it writes it. Not part of the stable API.
    #[doc(hidden)]
    pub fn rewrite(&self) -> Result<LedgerDocument<'_>, MigrateError> {
        match &self.foreign {
            Some(why) => Err(MigrateError::usage(
                UsageCode::BadLedger,
                None,
                format!(
                    "{why}: this engine reads that ledger but does not rewrite it, which would drop \
                     data; upgrade the engine, or give a new ledger file first (--ledger NEW --ledger OLD)"
                ),
            )),
            None => Ok(LedgerDocument::new(self)),
        }
    }
}

fn default_metadata_bytes() -> u64 {
    crate::LimitKind::MetadataBytes
        .default_value()
        .unwrap_or(u64::MAX)
}

fn engine_metadata_bytes(engine: &Engine) -> u64 {
    engine
        .limit(crate::LimitKind::MetadataBytes)
        .unwrap_or(u64::MAX)
}

/// The 1-based line where each item of the top-level `entries` array
/// starts, by a lexical scan of `text` (already read as valid JSON).
fn entry_lines(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut lines = Vec::new();
    let mut line = 1usize;
    let mut depth = 0usize;
    let mut i = 0usize;
    // The key just read at depth 1, and whether the array at depth 2 is
    // `entries`.
    let mut last_key: Option<String> = None;
    let mut in_entries = false;
    let mut expect_item = false;
    while i < bytes.len() {
        let b = bytes[i];
        match b {
            // LF, CRLF and a lone CR each end a line (as the framer
            // counts lines; review thread #380, ledger.rs:491).
            b'\n' => line += 1,
            b'\r' => {
                if bytes.get(i + 1) != Some(&b'\n') {
                    line += 1;
                }
            }
            b' ' | b'\t' => {}
            b'"' => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    if bytes[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                if in_entries && depth == 2 && expect_item {
                    lines.push(line);
                    expect_item = false;
                }
                if depth == 1 {
                    last_key =
                        serde_json::from_str::<String>(&text[start..=i.min(bytes.len() - 1)]).ok();
                }
            }
            b'{' | b'[' => {
                if in_entries && depth == 2 && expect_item {
                    lines.push(line);
                    expect_item = false;
                }
                depth += 1;
                if b == b'[' && depth == 2 && last_key.as_deref() == Some("entries") {
                    in_entries = true;
                    expect_item = true;
                }
            }
            b'}' | b']' => {
                if depth == 2 && in_entries {
                    in_entries = false;
                    expect_item = false;
                }
                depth = depth.saturating_sub(1);
            }
            b',' => {
                if in_entries && depth == 2 {
                    expect_item = true;
                }
            }
            b':' => {}
            _ => {
                // A literal or a number item.
                if in_entries && depth == 2 && expect_item {
                    lines.push(line);
                    expect_item = false;
                }
            }
        }
        i += 1;
    }
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    const B: &str = "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBA=";
    const C: &str = "CCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCCA=";

    fn doc(entries: &[(&str, &str, &str)]) -> String {
        let items: Vec<String> = entries
            .iter()
            .map(|(file, old, new)| {
                format!(
                    "    {{\"file\": \"{file}\", \"header_type\": \"FHR\", \"old\": \"{old}\", \"new\": \"{new}\"}}"
                )
            })
            .collect();
        format!(
            "{{\n  \"ledger_version\": \"1.0\",\n  \"entries\": [\n{}\n  ]\n}}\n",
            items.join(",\n")
        )
    }

    fn code(e: MigrateError) -> UsageCode {
        match e {
            MigrateError::Usage { code, .. } => code,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn identical_entries_with_different_files_are_one() {
        let ledger =
            Ledger::from_json(doc(&[("a.fa", A, B), ("b.fa", A, B)]).as_bytes(), "l.json").unwrap();
        assert_eq!(ledger.entries().count(), 1);
        assert_eq!(ledger.lookup(A).unwrap().file.as_deref(), Some("a.fa"));
    }

    #[test]
    fn identity_then_migrated_is_not_a_conflict_in_either_order() {
        for entries in [[("a", A, A), ("a", A, B)], [("a", A, B), ("a", A, A)]] {
            let ledger = Ledger::from_json(doc(&entries).as_bytes(), "l.json").unwrap();
            assert_eq!(ledger.entries().count(), 1);
            assert_eq!(ledger.lookup(A).unwrap().new, B);
        }
    }

    #[test]
    fn a_conflict_names_the_file_both_lines_and_both_labels() {
        let text = doc(&[("a.fa", A, B), ("b.fa", A, C)]);
        let err = Ledger::from_json(text.as_bytes(), "ledger.json").unwrap_err();
        let MigrateError::Usage { code, message, .. } = err else {
            panic!()
        };
        assert_eq!(code, UsageCode::LedgerConflict);
        assert!(message.contains("ledger.json line 4"), "{message}");
        assert!(message.contains("ledger.json line 5"), "{message}");
        assert!(
            message.contains("\"a.fa\"") && message.contains("\"b.fa\""),
            "{message}"
        );
    }

    #[test]
    fn a_conflict_across_two_ledgers_names_both_sources() {
        let sources = [
            LedgerSource::new("ledger-a.json", doc(&[("a.fa", A, B)])),
            LedgerSource::new("ledger-b.json", doc(&[("x.fa", C, C), ("a.fa", A, C)])),
        ];
        let err = Ledger::from_sources(&sources).unwrap_err();
        let MigrateError::Usage { code, message, .. } = err else {
            panic!()
        };
        assert_eq!(code, UsageCode::LedgerConflict);
        assert!(message.contains("ledger-a.json line 4"), "{message}");
        assert!(message.contains("ledger-b.json line 5"), "{message}");
    }

    #[test]
    fn non_canonical_and_malformed_ledgers_are_bad_ledger() {
        let non_canonical = doc(&[("a", "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB=", B)]);
        for text in [
            non_canonical.as_str(),
            "[]",
            "{\"entries\": []}",
            "{\"ledger_version\": \"2.0\", \"entries\": []}",
            "{\"ledger_version\": \"1.0\", \"entries\": {}}",
            "{\"ledger_version\": \"1.0\", \"entries\": [1]}",
            "{\"ledger_version\": \"1.0\", \"ledger_version\": \"1.0\", \"entries\": []}",
            "{",
        ] {
            assert_eq!(
                Ledger::from_json(text.as_bytes(), "l").map_err(code).err(),
                Some(UsageCode::BadLedger),
                "{text}"
            );
        }
        assert_eq!(
            Ledger::from_json(b"  \n", "l").unwrap().entries().count(),
            0
        );
    }

    #[test]
    fn to_json_is_snake_case_and_round_trips() {
        let mut ledger = Ledger::new();
        ledger
            .insert(LedgerEntry::new(Some("g.fa".into()), "FHR", A, B))
            .unwrap();
        ledger.insert(LedgerEntry::new(None, "FHP", C, C)).unwrap();
        let text = ledger.to_json();
        assert!(
            text.starts_with("{\n  \"ledger_version\": \"1.0\",\n  \"entries\": ["),
            "{text}"
        );
        assert!(text.contains("\"header_type\": \"FHR\"") && text.contains("\"file\": null"));
        assert!(text.ends_with("}\n"));
        let back = Ledger::from_json(text.as_bytes(), "l").unwrap();
        assert_eq!(
            back.entries().cloned().collect::<Vec<_>>(),
            ledger.entries().cloned().collect::<Vec<_>>()
        );
        assert_eq!(back.to_json(), text);
    }

    #[test]
    fn the_first_ledger_is_rewritten_with_its_own_entries_and_the_new_one() {
        // M8.3: the host reads every ledger (merged, for lookups) but
        // rewrites the first from its own entries plus the new entry.
        let first = doc(&[("a.fa", A, B)]);
        let later = doc(&[("c.fa", C, C)]);
        let merged = Ledger::from_sources(&[
            LedgerSource::new("first.json", first.clone()),
            LedgerSource::new("later.json", later),
        ])
        .unwrap();
        assert_eq!(merged.entries().count(), 2);
        let mut written = Ledger::from_json(first.as_bytes(), "first.json").unwrap();
        let new = LedgerEntry::new(Some("p.fa".into()), "FHP", B, C);
        written.insert(new.clone()).unwrap();
        let text = written.to_json();
        assert!(text.contains("\"p.fa\"") && text.contains("\"a.fa\""));
        assert!(!text.contains("\"c.fa\""));
    }

    fn digest(i: u32) -> String {
        let mut bytes = [0u8; 32];
        bytes[..4].copy_from_slice(&i.to_be_bytes());
        data_encoding::BASE64.encode(&bytes)
    }

    #[test]
    fn ten_thousand_entries_read_and_look_up_by_hash() {
        let entries: Vec<(String, String)> = (0..10_000u32)
            .map(|i| (digest(2 * i), digest(2 * i + 1)))
            .collect();
        let items: Vec<(&str, &str, &str)> = entries
            .iter()
            .map(|(o, n)| ("f.fa", o.as_str(), n.as_str()))
            .collect();
        let text = doc(&items);
        assert!(text.len() > 1 << 20, "over scalar_bytes as one string");
        let ledger = Ledger::from_json(text.as_bytes(), "big.json").unwrap();
        assert_eq!(ledger.entries().count(), 10_000);
        assert_eq!(ledger.lookup(&digest(19_998)).unwrap().new, digest(19_999));
        assert!(ledger.is_new(&digest(1)) && !ledger.is_new(&digest(0)));
        // Through the options document too (its scalar limit is
        // `metadata_bytes`, not `scalar_bytes`).
        let engine = crate::Engine::new().unwrap();
        let options = serde_json::json!({"ledger": [{"source": "big.json", "document": text}]});
        let options =
            super::super::MigrateOptions::from_json(&engine, options.to_string().as_bytes())
                .unwrap();
        let prepared = super::super::prepare(&engine, &options, &mut every_step).unwrap();
        assert_eq!(prepared.ledger.entries().count(), 10_000);
    }

    #[test]
    fn ledger_versions_are_1_dot_digits() {
        let body = "\"entries\": []";
        for v in ["1", "1.", "1.banana", "2.0", "01.0", "1.0.0", " 1.0"] {
            let text = format!("{{\"ledger_version\": \"{v}\", {body}}}");
            assert_eq!(
                Ledger::from_json(text.as_bytes(), "l").map_err(code).err(),
                Some(UsageCode::BadLedger),
                "{v}"
            );
        }
        for v in ["1.0", "1.00"] {
            let text = format!("{{\"ledger_version\": \"{v}\", {body}}}");
            let ledger = Ledger::from_json(text.as_bytes(), "l").unwrap();
            assert!(ledger.rewrite_json().is_ok(), "{v}");
        }
        assert_eq!(
            Ledger::from_json(
                b"{\"ledger_version\": \"1.0\", \"entries\": [], \"x\": \xff}",
                "l"
            )
            .map_err(code)
            .err(),
            Some(UsageCode::BadLedger)
        );
        assert_eq!(
            Ledger::from_json(&[0xff, 0xfe], "l").map_err(code).err(),
            Some(UsageCode::BadLedger)
        );
    }

    #[test]
    fn a_later_minor_or_unknown_keys_read_but_do_not_rewrite() {
        let later = format!(
            "{{\"ledger_version\": \"1.7\", \"entries\": [{{\"header_type\": \"FHR\", \"old\": \"{A}\", \"new\": \"{B}\"}}]}}"
        );
        let top_key = format!(
            "{{\"ledger_version\": \"1.0\", \"signed_by\": \"x\", \"entries\": [{{\"header_type\": \"FHR\", \"old\": \"{A}\", \"new\": \"{B}\"}}]}}"
        );
        let entry_key = format!(
            "{{\"ledger_version\": \"1.0\", \"entries\": [{{\"header_type\": \"FHR\", \"old\": \"{A}\", \"new\": \"{B}\", \"note\": \"n\"}}]}}"
        );
        for (text, says) in [(later, "1.7"), (top_key, "signed_by"), (entry_key, "note")] {
            let ledger = Ledger::from_json(text.as_bytes(), "old.json").unwrap();
            assert_eq!(ledger.lookup(A).unwrap().new, B);
            let err = ledger.rewrite_json().unwrap_err();
            assert_eq!(err.usage_code(), Some(UsageCode::BadLedger));
            assert!(err.to_string().contains(says), "{err}");
            assert!(err.to_string().contains("old.json"), "{err}");
            // Merged into another ledger, it still does not rewrite.
            let mut merged = Ledger::new();
            merged.merge(ledger).unwrap();
            assert!(merged.rewrite_json().is_err());
        }
    }

    #[test]
    fn a_hostile_ledger_is_refused_cheaply() {
        // 32 MiB of `[0,0,...]`: refused by its first byte, nothing built.
        let mut text = String::with_capacity(32 << 20);
        text.push('[');
        while text.len() < 32 << 20 {
            text.push_str("0,");
        }
        text.push_str("0]");
        let started = std::time::Instant::now();
        assert_eq!(
            Ledger::from_json(text.as_bytes(), "l").map_err(code).err(),
            Some(UsageCode::BadLedger)
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        // The same list inside an object stops at the node cap (one node
        // per 22 bytes), long before the end of the text.
        let wrapped = format!("{{\"ledger_version\": \"1.0\", \"entries\": {text}}}");
        let err = Ledger::from_json(wrapped.as_bytes(), "l").unwrap_err();
        assert_eq!(err.usage_code(), Some(UsageCode::BadLedger));
        assert!(err.to_string().contains("nodes"), "{err}");
    }

    #[test]
    fn entry_lines_follow_the_text() {
        let text = "{\"entries\": [\n {\"a\": [1, {\"b\": 2}]},\n\n {\"c\": \"x,]\"}\n], \"ledger_version\": \"1.0\"}";
        assert_eq!(entry_lines(text), vec![2, 4]);
    }

    /// Review thread #380 (ledger.rs:341): a failed merge leaves the
    /// target as it was.
    #[test]
    fn a_failed_merge_changes_nothing() {
        let mut target = Ledger::from_json(doc(&[("a.fa", A, B)]).as_bytes(), "one.json").unwrap();
        // `other` adds C -> C (new) and conflicts on A (B against C).
        let other = Ledger::from_json(
            doc(&[("c.fa", C, C), ("x.fa", A, C)]).as_bytes(),
            "two.json",
        )
        .unwrap();
        let err = target.merge(other).unwrap_err();
        assert_eq!(code(err), UsageCode::LedgerConflict);
        assert_eq!(target.entries().count(), 1);
        assert!(target.lookup(C).is_none());
        assert!(!target.is_new(C));
        assert!(target.rewrite_json().is_ok());
        // A foreign ledger that conflicts does not mark the target foreign.
        let foreign = Ledger::from_json(
            format!(
                "{{\"ledger_version\": \"1.7\", \"entries\": [{{\"header_type\": \"FHR\", \"old\": \"{A}\", \"new\": \"{C}\"}}]}}"
            )
            .as_bytes(),
            "later.json",
        )
        .unwrap();
        assert!(target.merge(foreign).is_err());
        assert!(target.rewrite_json().is_ok());
    }

    /// Review thread #380 (ledger.rs:491): conflict lines count LF, CRLF
    /// and a lone CR as line ends (T054a item 26's rule for file lines).
    #[test]
    fn conflict_lines_follow_every_line_ending() {
        for eol in ["\n", "\r\n", "\r"] {
            let text = doc(&[("a.fa", A, B), ("b.fa", A, C)]).replace('\n', eol);
            let err = Ledger::from_json(text.as_bytes(), "ledger.json").unwrap_err();
            let message = err.to_string();
            assert!(message.contains("ledger.json line 4"), "{eol:?}: {message}");
            assert!(message.contains("ledger.json line 5"), "{eol:?}: {message}");
        }
    }

    /// Review thread #381 (ledger.rs:358): the step-9 check of a returned
    /// entry names the ledger file and line of the entry it conflicts with
    /// (the returned entry itself has neither: it is "the new entry").
    #[test]
    fn a_checked_entry_names_the_conflicting_source_and_line() {
        let ledger =
            Ledger::from_json(doc(&[("z.fa", C, C), ("a.fa", A, B)]).as_bytes(), "l.json").unwrap();
        let entry = LedgerEntry::new(Some("genome.fa".into()), "FHR", A, C);
        let message = ledger.check_insert(&entry).unwrap_err().to_string();
        assert!(message.contains("l.json line 5"), "{message}");
        assert!(message.contains("\"a.fa\""), "{message}");
        assert!(message.contains("the new entry"), "{message}");
        assert!(message.contains("\"genome.fa\""), "{message}");
    }

    /// The text of a ledger with `extra` as an unknown top-level member
    /// (read, not rewritable), padded with spaces to exactly `len` bytes
    /// (`len` 0: not padded).
    fn padded(extra: &str, len: usize) -> String {
        let mut text = format!("{{\"ledger_version\": \"1.0\", \"entries\": [], \"x\": {extra}}}");
        if len > 0 {
            assert!(text.len() <= len, "{} > {len}", text.len());
            while text.len() < len {
                text.push(' ');
            }
        }
        text
    }

    fn limited(metadata_bytes: u64) -> crate::Engine {
        crate::EngineBuilder::new()
            .limit(crate::LimitKind::MetadataBytes, metadata_bytes)
            .build()
            .unwrap()
    }

    /// T054a item 7 (David, 2026-12-23): the ledger read limits, at and
    /// over each (contracts/migrate.md M12): the document at most
    /// `metadata_bytes`; at most `metadata_bytes / 22 + 16` nodes (every
    /// JSON value is a node; member names are not); nesting below depth 8
    /// (the top-level object is depth 0); strings up to `metadata_bytes`
    /// (never binding: the document is no longer).
    #[test]
    fn ledger_read_limits_at_and_over_each() {
        let cap = 2200u64;
        let engine = limited(cap);
        let read = |text: &str| Ledger::from_json_with(&engine, text.as_bytes(), "l.json");
        // Bytes: a string padding the document to exactly the limit reads.
        let base = padded("\"\"", 0).len();
        let fill = "y".repeat(cap as usize - base);
        let at = padded(&format!("\"{fill}\""), cap as usize);
        assert_eq!(at.len() as u64, cap);
        assert!(read(&at).is_ok());
        let over = format!("{at} ");
        assert_eq!(code(read(&over).unwrap_err()), UsageCode::BadLedger);
        // Nodes: root, "1.0", entries, the array x, and k zeros.
        let nodes = cap / 22 + 16;
        let zeros = |k: u64| format!("[{}]", vec!["0"; k as usize].join(","));
        assert!(read(&padded(&zeros(nodes - 4), 0)).is_ok());
        let err = read(&padded(&zeros(nodes - 3), 0)).unwrap_err();
        assert_eq!(err.usage_code(), Some(UsageCode::BadLedger));
        assert!(err.to_string().contains("nodes"), "{err}");
        // Depth: x is at depth 1; n brackets put the innermost 0 at 1 + n.
        let nested = |n: usize| format!("{}0{}", "[".repeat(n), "]".repeat(n));
        assert!(read(&padded(&nested(6), 0)).is_ok());
        assert_eq!(
            code(read(&padded(&nested(7), 0)).unwrap_err()),
            UsageCode::BadLedger
        );
        // A real ledger at its largest under the limit reads whole.
        let entries: Vec<(String, String)> = (0..12u32)
            .map(|i| {
                let mut b = [0u8; 32];
                b[..4].copy_from_slice(&i.to_be_bytes());
                let o = data_encoding::BASE64.encode(&b);
                b[4] = 1;
                (o, data_encoding::BASE64.encode(&b))
            })
            .collect();
        let items: Vec<(&str, &str, &str)> = entries
            .iter()
            .map(|(o, n)| ("f.fa", o.as_str(), n.as_str()))
            .collect();
        let text = doc(&items);
        assert!(text.len() as u64 <= cap, "{}", text.len());
        assert_eq!(read(&text).unwrap().entries().count(), 12);
    }

    /// T054a item 13: the limit arithmetic saturates (raised limits near
    /// `u64::MAX` neither overflow nor panic in a debug build).
    #[test]
    fn ledger_limits_saturate() {
        let limits = ledger_limits(u64::MAX);
        assert_eq!(limits.nodes, u64::MAX / 22 + 16);
        assert_eq!(limits.scalar_bytes, u64::MAX);
        let engine = crate::EngineBuilder::new()
            .raise_limit(crate::LimitKind::MetadataBytes, u64::MAX)
            .build()
            .unwrap();
        let ledger =
            Ledger::from_json_with(&engine, doc(&[("a.fa", A, B)]).as_bytes(), "l.json").unwrap();
        assert_eq!(ledger.entries().count(), 1);
    }
}
