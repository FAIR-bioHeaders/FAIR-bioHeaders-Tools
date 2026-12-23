// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! RFC 6901 pointers, the RFC 6902 subset (`add`, `replace`, `remove`,
//! `test`) and the CLI's edits (`set`, `remove`) over [`Value`]
//! (specs/020 contracts/migrate.md M1, M6).

use super::limits::Budget;
use super::{Change, ChangeKind, MigrateError, OperationName, UsageCode};
use crate::report::Diagnostic;
use crate::value::Value;
use std::cmp::Ordering;

/// An RFC 6901 JSON Pointer (contracts/migrate.md M1).
///
/// Parsing checks only the syntax (`""`, or `/` followed by tokens with
/// `~0` and `~1` escapes). Whether a token names an array index is decided
/// when the pointer is resolved: an index is `0` or `[1-9][0-9]*` and fits
/// in `usize`, else it does not resolve (`pointer-not-found`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Pointer {
    text: String,
    tokens: Vec<String>,
}

impl Pointer {
    /// Parse `text`. A malformed pointer (not empty and not starting with
    /// `/`, or a `~` not followed by `0` or `1`) is `None`.
    pub fn parse(text: &str) -> Option<Pointer> {
        if text.is_empty() {
            return Some(Pointer {
                text: String::new(),
                tokens: Vec::new(),
            });
        }
        let rest = text.strip_prefix('/')?;
        let mut tokens = Vec::new();
        for raw in rest.split('/') {
            let mut token = String::with_capacity(raw.len());
            let mut chars = raw.chars();
            while let Some(c) = chars.next() {
                if c == '~' {
                    match chars.next() {
                        Some('0') => token.push('~'),
                        Some('1') => token.push('/'),
                        _ => return None,
                    }
                } else {
                    token.push(c);
                }
            }
            tokens.push(token);
        }
        Some(Pointer {
            text: text.to_owned(),
            tokens,
        })
    }

    /// A pointer from unescaped tokens.
    pub(crate) fn from_tokens(tokens: Vec<String>) -> Pointer {
        let mut text = String::new();
        for token in &tokens {
            text.push('/');
            text.push_str(&escape(token));
        }
        Pointer { text, tokens }
    }

    /// The pointer text, as given.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// The unescaped reference tokens.
    pub fn tokens(&self) -> &[String] {
        &self.tokens
    }

    /// Whether this is the root pointer `""`.
    pub fn is_root(&self) -> bool {
        self.tokens.is_empty()
    }

    /// Whether `self` is a proper ancestor of `other`.
    pub(crate) fn is_ancestor_of(&self, other: &Pointer) -> bool {
        self.tokens.len() < other.tokens.len() && other.tokens.starts_with(&self.tokens)
    }

    /// Whether `self` is `other` or an ancestor of it.
    pub(crate) fn covers(&self, other: &Pointer) -> bool {
        self.tokens.len() <= other.tokens.len() && other.tokens.starts_with(&self.tokens)
    }

    /// The parent pointer and the last token (`None` for the root).
    fn split_last(&self) -> Option<(Pointer, &str)> {
        let (last, parent) = self.tokens.split_last()?;
        Some((Pointer::from_tokens(parent.to_vec()), last.as_str()))
    }
}

/// Parsing with the error's detail: a malformed pointer is a usage error
/// `bad-operation` whose message says what RFC 6901 requires.
impl std::str::FromStr for Pointer {
    type Err = MigrateError;

    fn from_str(text: &str) -> Result<Pointer, MigrateError> {
        Pointer::parse(text).ok_or_else(|| bad_pointer(text, false))
    }
}

impl std::fmt::Display for Pointer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

/// `token` escaped for a pointer (`~` as `~0`, `/` as `~1`).
pub(crate) fn escape(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

/// `pointer` + `/token`.
pub(crate) fn child(pointer: &str, token: &str) -> String {
    format!("{pointer}/{}", escape(token))
}

/// An array index token (M1): `0` or `[1-9][0-9]*`, fitting in `usize`.
pub(crate) fn index(token: &str) -> Option<usize> {
    let bytes = token.as_bytes();
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    if bytes.len() > 1 && bytes[0] == b'0' {
        return None;
    }
    token.parse().ok()
}

/// Token order of contracts/migrate.md M6.3 and M7: array indices by
/// number, names by code point, an index before a name (never mixed at one
/// position of one record).
pub(crate) fn cmp_tokens(a: &[String], b: &[String]) -> Ordering {
    for (x, y) in a.iter().zip(b) {
        let order = match (index(x), index(y)) {
            (Some(i), Some(j)) => i.cmp(&j),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => x.cmp(y),
        };
        if order != Ordering::Equal {
            return order;
        }
    }
    a.len().cmp(&b.len())
}

/// One RFC 6902 operation of the supported subset (M6.1).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PatchOperation {
    /// `add`.
    Add {
        /// Where.
        path: Pointer,
        /// What.
        value: Value,
    },
    /// `replace`.
    Replace {
        /// Where.
        path: Pointer,
        /// What.
        value: Value,
    },
    /// `remove`.
    Remove {
        /// Where.
        path: Pointer,
    },
    /// `test`.
    Test {
        /// Where.
        path: Pointer,
        /// The value to compare with.
        value: Value,
    },
}

impl PatchOperation {
    /// The operation's pointer.
    pub(crate) fn path(&self) -> &Pointer {
        match self {
            PatchOperation::Add { path, .. }
            | PatchOperation::Replace { path, .. }
            | PatchOperation::Remove { path }
            | PatchOperation::Test { path, .. } => path,
        }
    }
}

/// One CLI edit (`--set`, `--set-json`, `--remove`; M6.3).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Edit {
    /// `set`: replace when the pointer resolves, else add the member, or
    /// append with a final `-`; never an insert.
    Set {
        /// Where.
        path: Pointer,
        /// What.
        value: Value,
    },
    /// `remove`: the pointer must resolve in the record the operations
    /// left (R0).
    Remove {
        /// Where.
        path: Pointer,
    },
}

impl Edit {
    /// The edit's pointer.
    pub(crate) fn path(&self) -> &Pointer {
        match self {
            Edit::Set { path, .. } | Edit::Remove { path } => path,
        }
    }

    /// `--set POINTER=VALUE` (M6.4): split at the first `=`; the value is a
    /// string, kept exactly. For the bindings' CLI forms (P10 to P12).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn parse_set(argument: &str) -> Result<Edit, MigrateError> {
        let (pointer, value) = split_assignment(argument)?;
        Ok(Edit::Set {
            path: pointer,
            value: Value::String(value.to_owned()),
        })
    }

    /// `--remove POINTER` (M6.4).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn parse_remove(argument: &str) -> Result<Edit, MigrateError> {
        let path = Pointer::parse(argument).ok_or_else(|| bad_pointer(argument, true))?;
        Ok(Edit::Remove { path })
    }
}

/// `POINTER=VALUE` split at the first `=` (M6.4).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn split_assignment(argument: &str) -> Result<(Pointer, &str), MigrateError> {
    let Some((pointer, value)) = argument.split_once('=') else {
        return Err(MigrateError::usage(
            UsageCode::BadOptions,
            None,
            format!("{argument:?} is not POINTER=VALUE"),
        ));
    };
    let path = Pointer::parse(pointer).ok_or_else(|| bad_pointer(pointer, true))?;
    Ok((path, value))
}

pub(crate) fn bad_pointer(text: &str, edit: bool) -> MigrateError {
    MigrateError::usage(
        if edit {
            UsageCode::BadOptions
        } else {
            UsageCode::BadOperation
        },
        Some(text.to_owned()),
        format!(
            "{text:?} is not a JSON Pointer (RFC 6901): it must be empty or start with '/', and '~' must be followed by 0 or 1"
        ),
    )
}

fn not_found(pointer: &Pointer, why: &str) -> MigrateError {
    MigrateError::usage(
        UsageCode::PointerNotFound,
        Some(pointer.as_str().to_owned()),
        format!("{}: {why}", display(pointer)),
    )
}

fn display(pointer: &Pointer) -> String {
    if pointer.is_root() {
        "the root pointer \"\"".to_owned()
    } else {
        format!("pointer {}", pointer.as_str())
    }
}

/// The value at `pointer`, if it resolves.
pub(crate) fn get<'a>(record: &'a Value, pointer: &Pointer) -> Option<&'a Value> {
    let mut at = record;
    for token in pointer.tokens() {
        at = step(at, token)?;
    }
    Some(at)
}

fn step<'a>(value: &'a Value, token: &str) -> Option<&'a Value> {
    match value {
        Value::Object(items) => items.iter().find(|(k, _)| k == token).map(|(_, v)| v),
        Value::Array(items) => items.get(index(token)?),
        _ => None,
    }
}

fn get_mut<'a>(record: &'a mut Value, tokens: &[String]) -> Option<&'a mut Value> {
    let mut at = record;
    for token in tokens {
        at = match at {
            Value::Object(items) => items.iter_mut().find(|(k, _)| k == token).map(|(_, v)| v)?,
            Value::Array(items) => items.get_mut(index(token)?)?,
            _ => return None,
        };
    }
    Some(at)
}

/// Insert member `key` into the object `items`: last, except at the root,
/// where it goes just before `checksum` (contracts/migrate.md M5: FORMAT R3
/// puts `checksum` last).
pub(crate) fn insert_member(items: &mut Vec<(String, Value)>, key: &str, value: Value, root: bool) {
    let at = if root {
        items
            .iter()
            .position(|(k, _)| k == "checksum")
            .unwrap_or(items.len())
    } else {
        items.len()
    };
    items.insert(at, (key.to_owned(), value));
}

/// Why an operation or edit did not apply: a usage error (M6.5), or the
/// working record over a limit (M12: `refused` with the `LIMIT.*`
/// diagnostic alone, M3.1 step 7).
#[derive(Debug)]
pub(crate) enum ApplyError {
    Usage(MigrateError),
    Limit(Box<Diagnostic>),
}

impl From<MigrateError> for ApplyError {
    fn from(e: MigrateError) -> ApplyError {
        ApplyError::Usage(e)
    }
}

impl From<Box<Diagnostic>> for ApplyError {
    fn from(d: Box<Diagnostic>) -> ApplyError {
        ApplyError::Limit(d)
    }
}

/// How `add` (and a `set` that does not resolve) may place a value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// RFC 6902 `add`: an array index may insert.
    Add,
    /// An edit `set`: never inserts into an array (M6.3).
    Set,
}

/// RFC 6902 `add` (or `set`'s add half). Returns the value it replaced,
/// when an existing member was overwritten. `value` is measured against
/// `budget` before it is copied in.
fn add(
    record: &mut Value,
    pointer: &Pointer,
    value: &Value,
    placement: Placement,
    budget: &mut Budget,
) -> Result<Option<Value>, ApplyError> {
    let Some((parent, last)) = pointer.split_last() else {
        return Err(reserved_root().into());
    };
    let root = parent.is_root();
    let Some(target) = get_mut(record, parent.tokens()) else {
        return Err(not_found(pointer, "its parent does not resolve").into());
    };
    match target {
        Value::Object(items) => {
            if let Some((_, slot)) = items.iter_mut().find(|(k, _)| k == last) {
                budget.admit(pointer, value, None, Some(slot))?;
                return Ok(Some(std::mem::replace(slot, value.clone())));
            }
            budget.admit(pointer, value, Some(last), None)?;
            insert_member(items, last, value.clone(), root);
            Ok(None)
        }
        Value::Array(items) => {
            if last == "-" {
                budget.admit(pointer, value, None, None)?;
                items.push(value.clone());
                return Ok(None);
            }
            let Some(i) = index(last) else {
                return Err(not_found(pointer, "not an array index").into());
            };
            match placement {
                Placement::Add if i <= items.len() => {
                    budget.admit(pointer, value, None, None)?;
                    items.insert(i, value.clone());
                    Ok(None)
                }
                Placement::Set if i < items.len() => {
                    budget.admit(pointer, value, None, Some(&items[i]))?;
                    Ok(Some(std::mem::replace(&mut items[i], value.clone())))
                }
                _ => Err(not_found(pointer, "the array index does not exist").into()),
            }
        }
        _ => Err(not_found(pointer, "its parent is not an object or an array").into()),
    }
}

fn remove(record: &mut Value, pointer: &Pointer, budget: &mut Budget) -> Result<Value, ApplyError> {
    let Some((parent, last)) = pointer.split_last() else {
        return Err(reserved_root().into());
    };
    let target = get_mut(record, parent.tokens());
    let (removed, member) = match target {
        Some(Value::Object(items)) => match items.iter().position(|(k, _)| k == last) {
            Some(i) => (items.remove(i).1, true),
            None => return Err(not_found(pointer, "no such member").into()),
        },
        Some(Value::Array(items)) => match index(last) {
            Some(i) if i < items.len() => (items.remove(i), false),
            _ => return Err(not_found(pointer, "the array index does not exist").into()),
        },
        _ => return Err(not_found(pointer, "it does not resolve").into()),
    };
    budget.release(&removed, member);
    Ok(removed)
}

fn replace(
    record: &mut Value,
    pointer: &Pointer,
    value: &Value,
    budget: &mut Budget,
) -> Result<Value, ApplyError> {
    if pointer.is_root() {
        return Err(reserved_root().into());
    }
    match get_mut(record, pointer.tokens()) {
        Some(slot) => {
            budget.admit(pointer, value, None, Some(slot))?;
            Ok(std::mem::replace(slot, value.clone()))
        }
        None => Err(not_found(pointer, "it does not resolve").into()),
    }
}

fn reserved_root() -> MigrateError {
    MigrateError::usage(
        UsageCode::ReservedPointer,
        Some(String::new()),
        "the root pointer \"\" is reserved: migrate is not a record replacement",
    )
}

/// RFC 6902 `test` equality (M6.1): objects by members (order ignored),
/// arrays by order, numbers by exact value (`1` equals `1.0`), strings by
/// code points. Recursive: the values compared are within `yaml_depth`
/// (the record, and an operation value measured on the way in is not
/// compared; a `test` value is compared only against the record, so the
/// recursion stops at the record's depth).
pub(crate) fn equal_by_value(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) => true,
        (Value::Bool(x), Value::Bool(y)) => x == y,
        (Value::Number(x), Value::Number(y)) => x.canonical() == y.canonical(),
        (Value::String(x), Value::String(y)) => x == y,
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len() && x.iter().zip(y).all(|(p, q)| equal_by_value(p, q))
        }
        (Value::Object(x), Value::Object(y)) => {
            if x.len() != y.len() {
                return false;
            }
            // Keys are unique (the readers refuse duplicates, R8): look
            // each one up by hash rather than by a scan of the other object.
            let other: std::collections::HashMap<&str, &Value> =
                y.iter().map(|(k, v)| (k.as_str(), v)).collect();
            x.iter()
                .all(|(k, v)| other.get(k.as_str()).is_some_and(|w| equal_by_value(v, w)))
        }
        _ => false,
    }
}

fn operation_change(
    op: OperationName,
    pointer: &Pointer,
    from: Option<Value>,
    to: Option<Value>,
) -> Change {
    let mut change = Change::new(ChangeKind::Operation);
    change.op = Some(op);
    change.pointer = Some(pointer.as_str().to_owned());
    change.from = from;
    change.to = to;
    change
}

/// Apply `operations` in order to the working record (M6.1), in place.
/// Returns one `operation` change per operation. On an error the working
/// record is part-applied: the caller discards it (the source record is
/// never touched), which makes the call atomic (M6.1, M6.3).
pub(crate) fn apply_operations(
    working: &mut Value,
    operations: &[PatchOperation],
    budget: &mut Budget,
) -> Result<Vec<Change>, ApplyError> {
    let mut changes = Vec::with_capacity(operations.len());
    for operation in operations {
        let change = match operation {
            PatchOperation::Add { path, value } => {
                let from = add(working, path, value, Placement::Add, budget)?;
                operation_change(OperationName::Add, path, from, Some(value.clone()))
            }
            PatchOperation::Replace { path, value } => {
                let from = replace(working, path, value, budget)?;
                operation_change(
                    OperationName::Replace,
                    path,
                    Some(from),
                    Some(value.clone()),
                )
            }
            PatchOperation::Remove { path } => {
                let from = remove(working, path, budget)?;
                operation_change(OperationName::Remove, path, Some(from), None)
            }
            PatchOperation::Test { path, value } => {
                let Some(found) = get(working, path) else {
                    return Err(not_found(path, "it does not resolve").into());
                };
                if !equal_by_value(found, value) {
                    return Err(MigrateError::usage(
                        UsageCode::TestFailed,
                        Some(path.as_str().to_owned()),
                        format!("test failed: the value at {} differs", path.as_str()),
                    )
                    .into());
                }
                operation_change(OperationName::Test, path, None, None)
            }
        };
        changes.push(change);
    }
    Ok(changes)
}

fn appends(p: &Pointer) -> bool {
    p.tokens().last().is_some_and(|t| t == "-")
}

fn overlap(p: &Pointer, q: &Pointer) -> MigrateError {
    MigrateError::usage(
        UsageCode::BadOptions,
        Some(q.as_str().to_owned()),
        format!(
            "edits {} and {} overlap: give each value one edit (contracts/migrate.md M6.3)",
            p.as_str(),
            q.as_str()
        ),
    )
}

/// Validate `edits` on their own (M6.3), before any input is read: two
/// edits with one pointer (two appends `/a/-` excepted), a `set` whose
/// pointer is an ancestor or a descendant of another edit's, and two
/// removals where one is an ancestor of the other are `bad-options`. (An
/// append and a `set` of an index of the same array are refused when the
/// record is known, in [`apply_edits`]: only then is `/a` known to be an
/// array.) In `O(n log n)`: sorted by tokens, a pointer is followed by
/// its descendants, so comparing neighbours finds every ancestor pair.
pub(crate) fn validate_edits(edits: &[Edit]) -> Result<(), MigrateError> {
    let mut sorted: Vec<&Edit> = edits.iter().collect();
    sorted.sort_by(|a, b| a.path().tokens().cmp(b.path().tokens()));
    for pair in sorted.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let (p, q) = (a.path(), b.path());
        let both_sets = matches!(a, Edit::Set { .. }) && matches!(b, Edit::Set { .. });
        let clash = if p.tokens() == q.tokens() {
            !(both_sets && appends(p))
        } else {
            p.is_ancestor_of(q)
        };
        if clash {
            return Err(overlap(p, q));
        }
    }
    Ok(())
}

/// Apply `edits` to the working record (the record the operations left,
/// R0; M6.3), in place: every `set` in order, then every `remove`, high to
/// low. On an error the caller discards the working record (as
/// [`apply_operations`]). The edits must have passed [`validate_edits`].
pub(crate) fn apply_edits(
    working: &mut Value,
    edits: &[Edit],
    budget: &mut Budget,
) -> Result<Vec<Change>, ApplyError> {
    // Each removal must resolve in R0, before any `set` runs.
    let mut removals: Vec<&Pointer> = Vec::new();
    for edit in edits {
        if let Edit::Remove { path } = edit {
            if path.is_root() {
                return Err(reserved_root().into());
            }
            if get(working, path).is_none() {
                return Err(not_found(path, "it does not resolve").into());
            }
            removals.push(path);
        }
    }
    // Against R0, the `set`s that write one container: two `set`s of
    // `/a/-` where `/a` is an object both write its member "-"; an append
    // `/a/-` and a `set` of an index `/a/N` where `/a` is an array name its
    // items through two schemes. Both overlap. (An append and a removal of
    // an index do not: removals resolve in R0, and an append shifts
    // nothing, M6.3. Members "-" and "0" of an object are two members.)
    let mut object_dashes = std::collections::HashSet::new();
    let mut arrays: std::collections::HashMap<&[String], (Option<&Pointer>, Option<&Pointer>)> =
        std::collections::HashMap::new();
    for edit in edits {
        let Edit::Set { path, .. } = edit else {
            continue;
        };
        let Some((last, parent_tokens)) = path.tokens().split_last() else {
            continue;
        };
        let Some((parent, _)) = path.split_last() else {
            continue;
        };
        match get(working, &parent) {
            Some(Value::Object(_)) if last == "-" => {
                if !object_dashes.insert(path.tokens()) {
                    return Err(overlap(path, path).into());
                }
            }
            Some(Value::Array(_)) => {
                let slot = arrays.entry(parent_tokens).or_default();
                if last == "-" {
                    slot.0 = Some(path);
                } else if index(last).is_some() {
                    slot.1 = Some(path);
                }
                if let (Some(p), Some(q)) = *slot {
                    return Err(overlap(p, q).into());
                }
            }
            _ => {}
        }
    }
    let mut changes = Vec::with_capacity(edits.len());
    for edit in edits {
        if let Edit::Set { path, value } = edit {
            let from = match get(working, path) {
                Some(_) if !appends(path) => Some(replace(working, path, value, budget)?),
                _ => add(working, path, value, Placement::Set, budget)?,
            };
            changes.push(operation_change(
                OperationName::Set,
                path,
                from,
                Some(value.clone()),
            ));
        }
    }
    removals.sort_by(|a, b| cmp_tokens(b.tokens(), a.tokens()));
    for path in removals {
        let from = remove(working, path, budget)?;
        changes.push(operation_change(
            OperationName::Remove,
            path,
            Some(from),
            None,
        ));
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::value::Number;

    fn json(text: &str) -> Value {
        crate::json::load(
            text,
            crate::yaml::YamlLimits {
                nodes: 10_000,
                depth: 100,
                scalar_bytes: 1 << 20,
            },
        )
        .unwrap()
        .value
        .unwrap()
    }

    fn p(text: &str) -> Pointer {
        Pointer::parse(text).unwrap()
    }

    fn ops(text: &str) -> Vec<PatchOperation> {
        super::super::parse_patch_value(&json(text)).unwrap()
    }

    fn budget(record: &Value) -> Budget {
        Budget::new(
            record,
            false,
            crate::yaml::YamlLimits {
                nodes: 10_000,
                depth: 100,
                scalar_bytes: 1 << 20,
            },
        )
        .unwrap()
    }

    /// Apply `patch` to `doc`; the error's usage code on failure.
    fn run(doc: &str, patch: &str) -> Result<Value, UsageCode> {
        let mut record = json(doc);
        let operations = super::super::parse_patch_value(&json(patch)).map_err(code)?;
        let mut budget = budget(&record);
        apply_operations(&mut record, &operations, &mut budget).map_err(applied)?;
        Ok(record)
    }

    fn code(e: MigrateError) -> UsageCode {
        match e {
            MigrateError::Usage { code, .. } => code,
            other => panic!("{other:?}"),
        }
    }

    fn applied(e: ApplyError) -> UsageCode {
        match e {
            ApplyError::Usage(e) => code(e),
            ApplyError::Limit(d) => panic!("{d:?}"),
        }
    }

    #[test]
    fn pointers_follow_rfc_6901() {
        assert_eq!(p("/a~1b/m~0n").tokens(), ["a/b", "m~n"]);
        assert!(p("").is_root());
        assert_eq!(p("/").tokens(), [""]);
        assert!(Pointer::parse("a").is_none());
        assert!(Pointer::parse("/a~2").is_none());
        assert!(Pointer::parse("/a~").is_none());
        assert_eq!(
            Pointer::from_tokens(vec!["a/b".into(), "m~n".into()]).as_str(),
            "/a~1b/m~0n"
        );
        assert_eq!(index("0"), Some(0));
        assert_eq!(index("10"), Some(10));
        assert_eq!(index("01"), None);
        assert_eq!(index("-"), None);
        assert_eq!(index("99999999999999999999999999"), None);
    }

    // RFC 6902 appendix A, the cases that use add, remove, replace and test.

    #[test]
    fn rfc6902_a1_add_object_member() {
        assert_eq!(
            run(
                r#"{"foo":"bar"}"#,
                r#"[{"op":"add","path":"/baz","value":"qux"}]"#
            )
            .unwrap(),
            json(r#"{"foo":"bar","baz":"qux"}"#)
        );
    }

    #[test]
    fn rfc6902_a2_add_array_element() {
        assert_eq!(
            run(
                r#"{"foo":["bar","baz"]}"#,
                r#"[{"op":"add","path":"/foo/1","value":"qux"}]"#
            )
            .unwrap(),
            json(r#"{"foo":["bar","qux","baz"]}"#)
        );
    }

    #[test]
    fn rfc6902_a3_remove_object_member() {
        assert_eq!(
            run(
                r#"{"baz":"qux","foo":"bar"}"#,
                r#"[{"op":"remove","path":"/baz"}]"#
            )
            .unwrap(),
            json(r#"{"foo":"bar"}"#)
        );
    }

    #[test]
    fn rfc6902_a4_remove_array_element() {
        assert_eq!(
            run(
                r#"{"foo":["bar","qux","baz"]}"#,
                r#"[{"op":"remove","path":"/foo/1"}]"#
            )
            .unwrap(),
            json(r#"{"foo":["bar","baz"]}"#)
        );
    }

    #[test]
    fn rfc6902_a5_replace_value() {
        assert_eq!(
            run(
                r#"{"baz":"qux","foo":"bar"}"#,
                r#"[{"op":"replace","path":"/baz","value":"boo"}]"#
            )
            .unwrap(),
            json(r#"{"baz":"boo","foo":"bar"}"#)
        );
    }

    #[test]
    fn rfc6902_a6_a7_move_is_unsupported() {
        assert_eq!(
            run(
                r#"{"foo":{"bar":"baz"}}"#,
                r#"[{"op":"move","from":"/foo/bar","path":"/qux"}]"#
            ),
            Err(UsageCode::UnsupportedOperation)
        );
        assert_eq!(
            run(
                r#"{"foo":[1,2]}"#,
                r#"[{"op":"copy","from":"/foo/1","path":"/foo/-"}]"#
            ),
            Err(UsageCode::UnsupportedOperation)
        );
    }

    #[test]
    fn rfc6902_a8_test_success() {
        let doc = r#"{"baz":"qux","foo":["a",2,"c"]}"#;
        assert_eq!(
            run(
                doc,
                r#"[{"op":"test","path":"/baz","value":"qux"},{"op":"test","path":"/foo/1","value":2}]"#
            )
            .unwrap(),
            json(doc)
        );
    }

    #[test]
    fn rfc6902_a9_test_failure() {
        assert_eq!(
            run(
                r#"{"baz":"qux"}"#,
                r#"[{"op":"test","path":"/baz","value":"bar"}]"#
            ),
            Err(UsageCode::TestFailed)
        );
    }

    #[test]
    fn rfc6902_a10_add_nested_member() {
        assert_eq!(
            run(
                r#"{"foo":"bar"}"#,
                r#"[{"op":"add","path":"/child","value":{"grandchild":{}}}]"#
            )
            .unwrap(),
            json(r#"{"foo":"bar","child":{"grandchild":{}}}"#)
        );
    }

    #[test]
    fn rfc6902_a11_unrecognised_member_is_refused() {
        // RFC 6902 ignores it; migrate refuses it (M6.1: exactly the RFC's members).
        assert_eq!(
            run(
                r#"{"foo":"bar"}"#,
                r#"[{"op":"add","path":"/baz","value":"qux","xyz":123}]"#
            ),
            Err(UsageCode::BadOperation)
        );
    }

    #[test]
    fn rfc6902_a12_add_to_nonexistent_target() {
        assert_eq!(
            run(
                r#"{"foo":"bar"}"#,
                r#"[{"op":"add","path":"/baz/bat","value":"qux"}]"#
            ),
            Err(UsageCode::PointerNotFound)
        );
    }

    #[test]
    fn rfc6902_a13_invalid_json_patch_document() {
        // Duplicate "op" members: refused by the engine's JSON reader (R8).
        let text = r#"[{"op":"add","path":"/baz","value":"qux","op":"remove"}]"#;
        let engine = crate::Engine::new().unwrap();
        assert!(matches!(
            super::super::parse_patch(&engine, text.as_bytes()),
            Err(MigrateError::Usage {
                code: UsageCode::BadOperation,
                ..
            })
        ));
    }

    #[test]
    fn rfc6902_a14_tilde_escapes() {
        let doc = r#"{"/":9,"~1":10}"#;
        assert_eq!(
            run(doc, r#"[{"op":"test","path":"/~01","value":10}]"#).unwrap(),
            json(doc)
        );
        assert_eq!(
            run(doc, r#"[{"op":"test","path":"/~1","value":9}]"#).unwrap(),
            json(doc)
        );
    }

    #[test]
    fn rfc6902_a15_comparing_strings_and_numbers() {
        assert_eq!(
            run(
                r#"{"/":9,"~1":10}"#,
                r#"[{"op":"test","path":"/~01","value":"10"}]"#
            ),
            Err(UsageCode::TestFailed)
        );
    }

    #[test]
    fn rfc6902_a16_add_array_value() {
        assert_eq!(
            run(
                r#"{"foo":["bar"]}"#,
                r#"[{"op":"add","path":"/foo/-","value":["abc","def"]}]"#
            )
            .unwrap(),
            json(r#"{"foo":["bar",["abc","def"]]}"#)
        );
    }

    #[test]
    fn root_pointer_is_reserved() {
        assert_eq!(
            run(r#"{"a":1}"#, r#"[{"op":"replace","path":"","value":{}}]"#),
            Err(UsageCode::ReservedPointer)
        );
    }

    #[test]
    fn a_failing_operation_fails_the_whole_document() {
        // The working record is discarded on an error (`migrate_record`
        // applies to its own copy), so a later failure undoes the earlier
        // operations.
        let mut record = json(r#"{"a":1}"#);
        let operations =
            ops(r#"[{"op":"add","path":"/b","value":2},{"op":"remove","path":"/zzz"}]"#);
        let mut budget = budget(&record);
        assert_eq!(
            apply_operations(&mut record, &operations, &mut budget).map_err(applied),
            Err(UsageCode::PointerNotFound)
        );
    }

    #[test]
    fn the_budget_follows_adds_replaces_and_removes() {
        let limits = crate::yaml::YamlLimits {
            nodes: 6,
            depth: 3,
            scalar_bytes: 8,
        };
        let mut record = json(r#"{"a":[1]}"#);
        // 3 nodes (YAML count: the key too, 4).
        let mut budget = Budget::new(&record, true, limits).unwrap();
        let fits = ops(
            r#"[{"op":"add","path":"/b","value":"x"},{"op":"remove","path":"/b"},
                {"op":"replace","path":"/a","value":[1,2,3]}]"#,
        );
        apply_operations(&mut record, &fits, &mut budget).unwrap();
        for (patch, code) in [
            (
                r#"[{"op":"add","path":"/c","value":1}]"#,
                "LIMIT.yaml-nodes",
            ),
            (
                r#"[{"op":"add","path":"/a/-","value":[[1]]}]"#,
                "LIMIT.yaml-depth",
            ),
            (
                r#"[{"op":"replace","path":"/a/0","value":"123456789"}]"#,
                "LIMIT.scalar-bytes",
            ),
        ] {
            let mut working = record.clone();
            let mut b = Budget::new(&working, true, limits).unwrap();
            match apply_operations(&mut working, &ops(patch), &mut b) {
                Err(ApplyError::Limit(d)) => assert_eq!(d.code, code, "{patch}"),
                other => panic!("{patch}: {other:?}"),
            }
        }
    }

    #[test]
    fn test_compares_numbers_by_exact_value() {
        assert!(run(r#"{"n":1}"#, r#"[{"op":"test","path":"/n","value":1.0}]"#).is_ok());
        assert!(
            run(
                r#"{"n":{"a":1,"b":[2]}}"#,
                r#"[{"op":"test","path":"/n","value":{"b":[2.0],"a":1}}]"#
            )
            .is_ok()
        );
        assert_eq!(
            run(
                r#"{"n":[1,2]}"#,
                r#"[{"op":"test","path":"/n","value":[2,1]}]"#
            ),
            Err(UsageCode::TestFailed)
        );
        // Structural equality (M3.3) keeps kind apart.
        assert_ne!(
            Value::Number(Number::parse_int("1").unwrap()),
            Value::Number(Number::parse_decimal("1.0").unwrap())
        );
    }

    #[test]
    fn leading_zero_and_huge_indices_do_not_resolve() {
        assert_eq!(
            run(r#"{"a":[1,2]}"#, r#"[{"op":"remove","path":"/a/01"}]"#),
            Err(UsageCode::PointerNotFound)
        );
        assert_eq!(
            run(
                r#"{"a":[1,2]}"#,
                r#"[{"op":"replace","path":"/a/184467440737095516160","value":1}]"#
            ),
            Err(UsageCode::PointerNotFound)
        );
        assert_eq!(
            run(r#"{"a":[1,2]}"#, r#"[{"op":"remove","path":"/a/-"}]"#),
            Err(UsageCode::PointerNotFound)
        );
    }

    #[test]
    fn a_root_member_goes_before_checksum_and_a_nested_one_last() {
        let out = run(
            r#"{"a":1,"t":{"x":1},"checksum":"c"}"#,
            r#"[{"op":"add","path":"/b","value":2},{"op":"add","path":"/t/y","value":2}]"#,
        )
        .unwrap();
        assert_eq!(
            out,
            json(r#"{"a":1,"t":{"x":1,"y":2},"b":2,"checksum":"c"}"#)
        );
    }

    fn set(path: &str, value: Value) -> Edit {
        Edit::Set {
            path: p(path),
            value,
        }
    }

    fn rm(path: &str) -> Edit {
        Edit::Remove { path: p(path) }
    }

    fn s(text: &str) -> Value {
        Value::String(text.into())
    }

    fn edit(doc: &str, edits: &[Edit]) -> Result<Value, UsageCode> {
        validate_edits(edits).map_err(code)?;
        let mut record = json(doc);
        let mut budget = budget(&record);
        apply_edits(&mut record, edits, &mut budget).map_err(applied)?;
        Ok(record)
    }

    #[test]
    fn set_replaces_adds_and_appends_but_never_inserts() {
        assert_eq!(
            edit(r#"{"a":"x"}"#, &[set("/a", s("y"))]).unwrap(),
            json(r#"{"a":"y"}"#)
        );
        assert_eq!(
            edit(r#"{"a":"x","checksum":"c"}"#, &[set("/b", s("y"))]).unwrap(),
            json(r#"{"a":"x","b":"y","checksum":"c"}"#)
        );
        assert_eq!(
            edit(
                r#"{"a":["x"]}"#,
                &[set("/a/-", s("y")), set("/a/-", s("z"))]
            )
            .unwrap(),
            json(r#"{"a":["x","y","z"]}"#)
        );
        assert_eq!(
            edit(r#"{"a":["x"]}"#, &[set("/a/1", s("y"))]),
            Err(UsageCode::PointerNotFound)
        );
        assert_eq!(
            edit(r#"{"a":["x"]}"#, &[set("/a/0", s("y"))]).unwrap(),
            json(r#"{"a":["y"]}"#)
        );
        assert_eq!(
            edit(r#"{}"#, &[set("/a/b", s("y"))]),
            Err(UsageCode::PointerNotFound)
        );
    }

    #[test]
    fn removals_apply_high_to_low_in_any_order() {
        let doc = r#"{"genomeSynonym":["a"," ","b"," ","c"]}"#;
        let want = json(r#"{"genomeSynonym":["a","b","c"]}"#);
        assert_eq!(
            edit(doc, &[rm("/genomeSynonym/1"), rm("/genomeSynonym/3")]).unwrap(),
            want
        );
        assert_eq!(
            edit(doc, &[rm("/genomeSynonym/3"), rm("/genomeSynonym/1")]).unwrap(),
            want
        );
        // Indices compare as numbers: 10 after 9.
        let long: Vec<String> = (0..12).map(|i| format!("\"{i}\"")).collect();
        let doc = format!(r#"{{"a":[{}]}}"#, long.join(","));
        let out = edit(&doc, &[rm("/a/10"), rm("/a/9")]).unwrap();
        assert_eq!(
            get(&out, &p("/a")).map(|a| match a {
                Value::Array(v) => v.len(),
                _ => 0,
            }),
            Some(10)
        );
        assert_eq!(get(&out, &p("/a/9")), Some(&s("11")));
    }

    #[test]
    fn a_removal_must_resolve_in_r0() {
        assert_eq!(
            edit(r#"{"a":1}"#, &[rm("/b")]),
            Err(UsageCode::PointerNotFound)
        );
        // An append does not make a later removal index resolve.
        assert_eq!(
            edit(
                r#"{"a":["x"],"b":["y"]}"#,
                &[set("/b/-", s("z")), rm("/b/1")]
            ),
            Err(UsageCode::PointerNotFound)
        );
    }

    #[test]
    fn overlapping_edits_are_bad_options() {
        let cases: Vec<Vec<Edit>> = vec![
            vec![set("/a", s("1")), set("/a", s("2"))],
            vec![set("/a", s("1")), rm("/a")],
            vec![set("/taxon", s("1")), set("/taxon/uri", s("2"))],
            vec![set("/a/1", s("1")), rm("/a")],
            vec![rm("/a"), rm("/a/1")],
            vec![rm("/a"), rm("/a")],
        ];
        for edits in cases {
            assert_eq!(
                validate_edits(&edits).map_err(code),
                Err(UsageCode::BadOptions),
                "{edits:?}"
            );
        }
        assert!(validate_edits(&[set("/a/-", s("1")), set("/a/-", s("2"))]).is_ok());
        assert!(validate_edits(&[rm("/a/1"), rm("/a/3"), set("/b", s("x"))]).is_ok());
    }

    #[test]
    fn an_append_overlaps_an_index_set_of_its_array() {
        let doc = r#"{"a":["x","y"],"b":["z"]}"#;
        for edits in [
            vec![set("/a/-", s("1")), set("/a/0", s("2"))],
            vec![set("/a/1", s("1")), set("/b", s("x")), set("/a/-", s("2"))],
        ] {
            assert_eq!(edit(doc, &edits), Err(UsageCode::BadOptions), "{edits:?}");
        }
        // An append and a removal of an index (M6.3: removals resolve in
        // R0, an append shifts nothing): allowed.
        assert_eq!(
            edit(
                r#"{"genomeSynonym":["a"," ","b"]}"#,
                &[rm("/genomeSynonym/1"), set("/genomeSynonym/-", s("x"))]
            )
            .unwrap(),
            json(r#"{"genomeSynonym":["a","b","x"]}"#)
        );
        // Appends to two arrays, and an index set of another array.
        assert_eq!(
            edit(doc, &[set("/a/-", s("1")), set("/b/0", s("2"))]).unwrap(),
            json(r#"{"a":["x","y","1"],"b":["2"]}"#)
        );
        // An object's members "-" and "0" are two members.
        assert_eq!(
            edit(r#"{"o":{}}"#, &[set("/o/-", s("1")), set("/o/0", s("2"))]).unwrap(),
            json(r#"{"o":{"-":"1","0":"2"}}"#)
        );
        // Two `-` sets on an object both write its member "-".
        assert_eq!(
            edit(r#"{"a":{}}"#, &[set("/a/-", s("1")), set("/a/-", s("2"))]),
            Err(UsageCode::BadOptions)
        );
        assert_eq!(
            edit(r#"{"a":{}}"#, &[set("/a/-", s("1"))]).unwrap(),
            json(r#"{"a":{"-":"1"}}"#)
        );
    }

    #[test]
    fn many_edits_validate_quickly() {
        // Sub-quadratic: 50,000 distinct edits and an overlap at the end.
        let mut edits: Vec<Edit> = (0..50_000).map(|i| rm(&format!("/a/{i}"))).collect();
        assert!(validate_edits(&edits).is_ok());
        edits.push(rm("/a"));
        assert_eq!(
            validate_edits(&edits).map_err(code),
            Err(UsageCode::BadOptions)
        );
        let wide: Vec<(String, Value)> = (0..20_000).map(|i| (format!("k{i}"), s("v"))).collect();
        let mut reversed = wide.clone();
        reversed.reverse();
        assert!(equal_by_value(
            &Value::Object(wide),
            &Value::Object(reversed)
        ));
    }

    #[test]
    fn pointers_parse_with_from_str() {
        let p: Pointer = "/a~1b".parse().unwrap();
        assert_eq!(p.tokens(), ["a/b"]);
        let e = "a".parse::<Pointer>().unwrap_err();
        assert_eq!(e.usage_code(), Some(UsageCode::BadOperation));
        assert!(e.to_string().contains("RFC 6901"), "{e}");
    }

    #[test]
    fn set_splits_at_the_first_equals_sign() {
        assert_eq!(Edit::parse_set("/x=a=b").unwrap(), set("/x", s("a=b")));
        assert_eq!(Edit::parse_set("/x=").unwrap(), set("/x", s("")));
        assert!(Edit::parse_set("/x").is_err());
        assert!(Edit::parse_set("x=1").is_err());
    }
}
