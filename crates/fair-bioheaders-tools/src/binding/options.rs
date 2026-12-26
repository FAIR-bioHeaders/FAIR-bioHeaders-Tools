// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Options text to engine values, with the engine's own JSON reader and
//! limits (contract BL-2): exact numbers, duplicate keys refused.
//!
//! Each reader plans its room and calls `reserve` before each step: once
//! from the text's length, before it is read, and once from the parsed
//! values, before the options are built from them. [`engine`] plans the
//! engine's own tables last, also for an empty text.

use super::failure::{Failure, code};
use super::room::{Reserve, RoomPlan};
use crate::engine::{Engine, EngineBuilder, LimitKind};
use crate::migrate::{LedgerEntry, MigrateOptions, ReadError, document_limits};
use crate::value::Value;
use crate::yaml::YamlLimits;

/// Migrate options as a binding uses them.
#[derive(Clone, Debug)]
pub struct Migrate {
    /// The options.
    pub options: MigrateOptions,
    /// What each later call of a stream with these options takes for them.
    pub later: RoomPlan,
}

const READ: &str = "read the migrate options";
const LATER: &str = "migrate with these options";

/// The options document (M2): `operations`, `edits`, `ledger`,
/// `check_only`, `label`; an empty text is the defaults.
pub fn migrate(engine: &Engine, json: &[u8], reserve: Reserve<'_>) -> Result<Migrate, Failure> {
    if json.is_empty() {
        let options = MigrateOptions::default();
        let later = RoomPlan::later_calls(LATER, &options);
        return Ok(Migrate { options, later });
    }
    read_plan(engine, json, reserve)?;
    read_migrate(reserve, |step| {
        MigrateOptions::from_json_in_steps(engine, json, step)
    })
}

/// One member of the options document (`operations`, `edits` or `ledger`)
/// as its own JSON text (PyO3's arguments).
pub fn migrate_part(
    engine: &Engine,
    key: &str,
    json: &[u8],
    reserve: Reserve<'_>,
) -> Result<Migrate, Failure> {
    if MigrateOptions::is_part(key) {
        read_plan(engine, json, reserve)?;
    }
    read_migrate(reserve, |step| {
        MigrateOptions::from_part_json_in_steps(engine, key, json, step)
    })
}

/// Room to read an options text. None for one over `metadata_bytes`, which
/// is refused unread.
fn read_plan(engine: &Engine, json: &[u8], reserve: Reserve<'_>) -> Result<(), Failure> {
    let limits = document_limits(engine);
    if json.len() as u64 <= metadata_bytes(engine) {
        reserve(&RoomPlan::read_json(READ, json, limits.nodes))?;
    }
    Ok(())
}

/// Run `read`, which calls its argument with the parsed members before it
/// builds the options from them.
fn read_migrate(
    reserve: Reserve<'_>,
    read: impl FnOnce(
        &mut dyn FnMut(&[(String, Value)]) -> bool,
    ) -> Result<MigrateOptions, crate::migrate::MigrateError>,
) -> Result<Migrate, Failure> {
    let mut refused = None;
    let result = read(&mut |members| {
        refused = reserve(&RoomPlan::build_options(READ, members)).err();
        refused.is_none()
    });
    if let Some(failure) = refused {
        return Err(failure);
    }
    let options = result.map_err(Failure::migrate)?;
    let later = RoomPlan::later_calls(LATER, &options);
    Ok(Migrate { options, later })
}

/// The `ledger_entry` of a ledger merge: an object with the report's keys
/// (`file`, a string or null; `header_type`, `old`, `new`, strings), or
/// `None` for an empty text or `null`. Anything else is `bad-options`.
pub fn ledger_entry(
    engine: &Engine,
    json: &[u8],
    reserve: Reserve<'_>,
) -> Result<Option<LedgerEntry>, Failure> {
    let bad = |m: &str| Failure::bad_argument(format!("entry: {m}"));
    let trimmed = json.trim_ascii();
    if trimmed.is_empty() || trimmed == b"null" {
        return Ok(None);
    }
    let cap = metadata_bytes(engine);
    if json.len() as u64 > cap {
        return Err(bad(&format!(
            "over the metadata_bytes limit of {cap} bytes"
        )));
    }
    // Refused before it is read: a hostile `[0,0,...]` costs nothing.
    if trimmed.first() != Some(&b'{') {
        return Err(bad("must be a ledger_entry object or null"));
    }
    let text = std::str::from_utf8(json).map_err(|_| bad("not UTF-8"))?;
    // Four members and their scalars.
    let limits = YamlLimits {
        nodes: 8,
        depth: 2,
        scalar_bytes: cap,
    };
    const READ: &str = "read the ledger entry";
    reserve(&RoomPlan::read_json(READ, json, limits.nodes))?;
    let value =
        load(text, limits).map_err(|e| bad(&format!("not a ledger_entry: {}", e.message)))?;
    let Some(Value::Object(members)) = value else {
        return Err(bad("must be a ledger_entry object or null"));
    };
    reserve(&RoomPlan::build_small(READ, &members))?;
    let mut file = None;
    let (mut header_type, mut old, mut new) = (None, None, None);
    for (key, value) in members {
        let slot = match key.as_str() {
            "file" => {
                file = match value {
                    Value::Null => None,
                    Value::String(s) => Some(s),
                    _ => return Err(bad("file must be a string or null")),
                };
                continue;
            }
            "header_type" => &mut header_type,
            "old" => &mut old,
            "new" => &mut new,
            _ => return Err(bad(&format!("unknown key {key:?}"))),
        };
        match value {
            Value::String(s) => *slot = Some(s),
            _ => return Err(bad(&format!("{key} must be a string"))),
        }
    }
    let need =
        |v: Option<String>, key: &str| v.ok_or_else(|| bad(&format!("{key} must be a string")));
    Ok(Some(LedgerEntry::new(
        file,
        need(header_type, "header_type")?,
        need(old, "old")?,
        need(new, "new")?,
    )))
}

/// Engine options (the Wasm module's; an empty text is the defaults):
///
/// ```json
/// {"profile": "family-1", "limits": {"header_bytes": 1048576},
///  "raise_limits": {"yaml_depth": 128}, "draft_lanes": ["fht"]}
/// ```
///
/// Every key is optional; an unknown key or limit, or a key given twice, is
/// `FH_E_INVALID_ARGUMENT`. Read under the default limits: there is no
/// engine yet. The caller builds the engine: the last step's room is for its
/// tables, or the error of its build. Options refused here never need it.
pub fn engine(json: &[u8], reserve: Reserve<'_>) -> Result<EngineBuilder, Failure> {
    const BUILD: &str = "build the engine";
    if json.is_empty() {
        reserve(&RoomPlan::build_engine(BUILD, &[]))?;
        return Ok(EngineBuilder::new());
    }
    let bad = |m: String| Failure::new(code::INVALID_ARGUMENT, m);
    let default = |kind: LimitKind| kind.default_value().unwrap_or(u64::MAX);
    let cap = default(LimitKind::MetadataBytes);
    if json.len() as u64 > cap {
        return Err(bad(format!(
            "options are over the metadata_bytes limit ({cap} bytes)"
        )));
    }
    let limits = YamlLimits {
        nodes: default(LimitKind::YamlNodes),
        depth: default(LimitKind::YamlDepth),
        scalar_bytes: default(LimitKind::ScalarBytes),
    };
    // Refused before it is read: a hostile `[0,0,...]` costs nothing.
    let text = std::str::from_utf8(json).map_err(|_| bad("options are not UTF-8".into()))?;
    let not_an_object = || bad("options must be a JSON object".into());
    if json.trim_ascii().first() != Some(&b'{') {
        return Err(not_an_object());
    }
    const READ: &str = "read the engine options";
    reserve(&RoomPlan::read_json(READ, json, limits.nodes))?;
    let value = load(text, limits).map_err(|e| {
        let what = if e.over_limit {
            "over a limit"
        } else {
            "not JSON"
        };
        bad(format!("options are {what}: {}", e.message))
    })?;
    let Some(Value::Object(members)) = value else {
        return Err(not_an_object());
    };
    reserve(&RoomPlan::build_small(READ, &members))?;
    let mut builder = EngineBuilder::new();
    for (key, value) in &members {
        match (key.as_str(), value) {
            ("profile", Value::String(id)) => builder = builder.profile(id),
            ("profile", _) => return Err(bad("profile must be a string".into())),
            ("limits" | "raise_limits", Value::Object(limits)) => {
                for (name, n) in limits {
                    let kind = LimitKind::ALL
                        .into_iter()
                        .find(|k| k.as_str() == name)
                        .ok_or_else(|| bad(format!("unknown limit {name:?}")))?;
                    let n = match n {
                        // An integer as written: `1.0` and `1e3` are not.
                        Value::Number(n) => n.lexeme().parse::<u64>().ok(),
                        _ => None,
                    }
                    .ok_or_else(|| bad(format!("limit {name} must be an integer >= 0")))?;
                    builder = if key == "limits" {
                        builder.limit(kind, n)
                    } else {
                        builder.raise_limit(kind, n)
                    };
                }
            }
            ("limits" | "raise_limits", _) => {
                return Err(bad(format!("{key} must be an object")));
            }
            ("draft_lanes", Value::Array(lanes)) => {
                for lane in lanes {
                    let Value::String(lane) = lane else {
                        return Err(bad("a draft lane must be a string".into()));
                    };
                    builder = builder.draft_lane(lane);
                }
            }
            ("draft_lanes", _) => return Err(bad("draft_lanes must be an array".into())),
            (other, _) => return Err(bad(format!("unknown option {other:?}"))),
        }
    }
    reserve(&RoomPlan::build_engine(BUILD, &members))?;
    Ok(builder)
}

/// `text` read by the engine's reader. A number that is not finite, which
/// the reader gives as a null and a note, is refused.
fn load(text: &str, limits: YamlLimits) -> Result<Option<Value>, ReadError> {
    let loaded = crate::json::load(text, limits).map_err(ReadError::from)?;
    match loaded.non_finite {
        Some((path, _)) => Err(ReadError {
            over_limit: false,
            message: format!("a number at {path} is not finite (R13)"),
        }),
        None => Ok(loaded.value),
    }
}

fn metadata_bytes(engine: &Engine) -> u64 {
    engine.limit(LimitKind::MetadataBytes).unwrap_or(u64::MAX)
}
