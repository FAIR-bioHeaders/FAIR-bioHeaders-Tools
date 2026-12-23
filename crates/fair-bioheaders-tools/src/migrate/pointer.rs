// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! RFC 6901 pointers, the RFC 6902 subset (`add`, `replace`, `remove`,
//! `test`) and the CLI's edits (`set`, `remove`) over [`Value`]
//! (specs/020 contracts/migrate.md M1, M6).

use super::{Change, ChangeKind, MigrateError, OperationName, UsageCode};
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
    /// string, kept exactly.
    pub(crate) fn parse_set(argument: &str) -> Result<Edit, MigrateError> {
        let (pointer, value) = split_assignment(argument)?;
        Ok(Edit::Set {
            path: pointer,
            value: Value::String(value.to_owned()),
        })
    }

    /// `--remove POINTER` (M6.4).
    pub(crate) fn parse_remove(argument: &str) -> Result<Edit, MigrateError> {
        let path = Pointer::parse(argument).ok_or_else(|| bad_pointer(argument, true))?;
        Ok(Edit::Remove { path })
    }
}

/// `POINTER=VALUE` split at the first `=` (M6.4).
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

/// How `add` (and a `set` that does not resolve) may place a value.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Placement {
    /// RFC 6902 `add`: an array index may insert.
    Add,
    /// An edit `set`: never inserts into an array (M6.3).
    Set,
}

/// RFC 6902 `add` (or `set`'s add half). Returns the value it replaced,
/// when an existing member was overwritten.
fn add(
    record: &mut Value,
    pointer: &Pointer,
    value: Value,
    placement: Placement,
) -> Result<Option<Value>, MigrateError> {
    let Some((parent, last)) = pointer.split_last() else {
        return Err(reserved_root());
    };
    let root = parent.is_root();
    let Some(target) = get_mut(record, parent.tokens()) else {
        return Err(not_found(pointer, "its parent does not resolve"));
    };
    match target {
        Value::Object(items) => {
            if let Some((_, slot)) = items.iter_mut().find(|(k, _)| k == last) {
                return Ok(Some(std::mem::replace(slot, value)));
            }
            insert_member(items, last, value, root);
            Ok(None)
        }
        Value::Array(items) => {
            if last == "-" {
                items.push(value);
                return Ok(None);
            }
            let Some(i) = index(last) else {
                return Err(not_found(pointer, "not an array index"));
            };
            match placement {
                Placement::Add if i <= items.len() => {
                    items.insert(i, value);
                    Ok(None)
                }
                Placement::Set if i < items.len() => {
                    Ok(Some(std::mem::replace(&mut items[i], value)))
                }
                _ => Err(not_found(pointer, "the array index does not exist")),
            }
        }
        _ => Err(not_found(
            pointer,
            "its parent is not an object or an array",
        )),
    }
}

fn remove(record: &mut Value, pointer: &Pointer) -> Result<Value, MigrateError> {
    let Some((parent, last)) = pointer.split_last() else {
        return Err(reserved_root());
    };
    let target = get_mut(record, parent.tokens());
    match target {
        Some(Value::Object(items)) => match items.iter().position(|(k, _)| k == last) {
            Some(i) => Ok(items.remove(i).1),
            None => Err(not_found(pointer, "no such member")),
        },
        Some(Value::Array(items)) => match index(last) {
            Some(i) if i < items.len() => Ok(items.remove(i)),
            _ => Err(not_found(pointer, "the array index does not exist")),
        },
        _ => Err(not_found(pointer, "it does not resolve")),
    }
}

fn replace(record: &mut Value, pointer: &Pointer, value: Value) -> Result<Value, MigrateError> {
    if pointer.is_root() {
        return Err(reserved_root());
    }
    match get_mut(record, pointer.tokens()) {
        Some(slot) => Ok(std::mem::replace(slot, value)),
        None => Err(not_found(pointer, "it does not resolve")),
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
/// code points.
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
            x.len() == y.len()
                && x.iter().all(|(k, v)| {
                    y.iter()
                        .find(|(l, _)| l == k)
                        .is_some_and(|(_, w)| equal_by_value(v, w))
                })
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

/// Apply `operations` in order to `record` (M6.1). Atomic: on an error the
/// record is untouched. Returns one `operation` change per operation.
pub(crate) fn apply_operations(
    record: &mut Value,
    operations: &[PatchOperation],
) -> Result<Vec<Change>, MigrateError> {
    let mut working = record.clone();
    let mut changes = Vec::with_capacity(operations.len());
    for operation in operations {
        let change = match operation {
            PatchOperation::Add { path, value } => {
                let from = add(&mut working, path, value.clone(), Placement::Add)?;
                operation_change(OperationName::Add, path, from, Some(value.clone()))
            }
            PatchOperation::Replace { path, value } => {
                let from = replace(&mut working, path, value.clone())?;
                operation_change(
                    OperationName::Replace,
                    path,
                    Some(from),
                    Some(value.clone()),
                )
            }
            PatchOperation::Remove { path } => {
                let from = remove(&mut working, path)?;
                operation_change(OperationName::Remove, path, Some(from), None)
            }
            PatchOperation::Test { path, value } => {
                let Some(found) = get(&working, path) else {
                    return Err(not_found(path, "it does not resolve"));
                };
                if !equal_by_value(found, value) {
                    return Err(MigrateError::usage(
                        UsageCode::TestFailed,
                        Some(path.as_str().to_owned()),
                        format!("test failed: the value at {} differs", path.as_str()),
                    ));
                }
                operation_change(OperationName::Test, path, None, None)
            }
        };
        changes.push(change);
    }
    *record = working;
    Ok(changes)
}

/// Validate `edits` on their own (M6.3), before any input is read: two
/// edits with one pointer (two appends `/a/-` excepted), a `set` whose
/// pointer is an ancestor or a descendant of another edit's, and two
/// removals where one is an ancestor of the other are `bad-options`.
pub(crate) fn validate_edits(edits: &[Edit]) -> Result<(), MigrateError> {
    let appends = |p: &Pointer| p.tokens().last().is_some_and(|t| t == "-");
    for (i, a) in edits.iter().enumerate() {
        for b in &edits[i + 1..] {
            let (p, q) = (a.path(), b.path());
            let both_sets = matches!(a, Edit::Set { .. }) && matches!(b, Edit::Set { .. });
            // A `set` may not overlap any edit, and a removal may not
            // overlap another removal: either way, an ancestor relation.
            let clash = if p == q {
                !(both_sets && appends(p))
            } else {
                p.is_ancestor_of(q) || q.is_ancestor_of(p)
            };
            if clash {
                return Err(MigrateError::usage(
                    UsageCode::BadOptions,
                    Some(q.as_str().to_owned()),
                    format!(
                        "edits {} and {} overlap: give each value one edit (contracts/migrate.md M6.3)",
                        p.as_str(),
                        q.as_str()
                    ),
                ));
            }
        }
    }
    Ok(())
}

/// Apply `edits` to `record` (the record the operations left, R0; M6.3):
/// every `set` in order, then every `remove`, high to low. Atomic: on an
/// error the record is untouched. The edits must have passed
/// [`validate_edits`].
pub(crate) fn apply_edits(record: &mut Value, edits: &[Edit]) -> Result<Vec<Change>, MigrateError> {
    // Each removal must resolve in R0, before any `set` runs.
    let mut removals: Vec<&Pointer> = Vec::new();
    for edit in edits {
        if let Edit::Remove { path } = edit {
            if path.is_root() {
                return Err(reserved_root());
            }
            if get(record, path).is_none() {
                return Err(not_found(path, "it does not resolve"));
            }
            removals.push(path);
        }
    }
    let mut working = record.clone();
    let mut changes = Vec::with_capacity(edits.len());
    for edit in edits {
        if let Edit::Set { path, value } = edit {
            let from = match get(&working, path) {
                Some(_) if !path.tokens().last().is_some_and(|t| t == "-") => {
                    Some(replace(&mut working, path, value.clone())?)
                }
                _ => add(&mut working, path, value.clone(), Placement::Set)?,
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
        let from = remove(&mut working, path)?;
        changes.push(operation_change(
            OperationName::Remove,
            path,
            Some(from),
            None,
        ));
    }
    *record = working;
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

    /// Apply `patch` to `doc`; the error's usage code on failure.
    fn run(doc: &str, patch: &str) -> Result<Value, UsageCode> {
        let mut record = json(doc);
        let operations = super::super::parse_patch_value(&json(patch)).map_err(code)?;
        apply_operations(&mut record, &operations).map_err(code)?;
        Ok(record)
    }

    fn code(e: MigrateError) -> UsageCode {
        match e {
            MigrateError::Usage { code, .. } => code,
            other => panic!("{other:?}"),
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
    fn a_failing_operation_leaves_the_record_untouched() {
        let mut record = json(r#"{"a":1}"#);
        let operations =
            ops(r#"[{"op":"add","path":"/b","value":2},{"op":"remove","path":"/zzz"}]"#);
        assert_eq!(
            apply_operations(&mut record, &operations).map_err(code),
            Err(UsageCode::PointerNotFound)
        );
        assert_eq!(record, json(r#"{"a":1}"#));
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
        apply_edits(&mut record, edits).map_err(code)?;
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
    fn set_splits_at_the_first_equals_sign() {
        assert_eq!(Edit::parse_set("/x=a=b").unwrap(), set("/x", s("a=b")));
        assert_eq!(Edit::parse_set("/x=").unwrap(), set("/x", s("")));
        assert!(Edit::parse_set("/x").is_err());
        assert!(Edit::parse_set("x=1").is_err());
    }
}
