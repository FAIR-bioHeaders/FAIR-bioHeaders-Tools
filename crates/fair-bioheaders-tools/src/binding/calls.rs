// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! `migrate` and the ledger merge as the bindings call them: the engine's own
//! entry points, reserving room before each step that takes memory in
//! proportion to the options.

use super::document::write_file_in_room;
use super::failure::Failure;
use super::options::Migrate;
use super::room::{Reserve, RoomPlan};
use crate::engine::{Container, Engine, LimitKind};
use crate::migrate::{CallStep, Ledger, LedgerEntry, MigrateError, MigrateStream, Migration};

const READ_LEDGER: &str = "read the ledger";
const MERGE: &str = "merge the ledger";

/// [`Engine::migrate_bytes`].
pub fn migrate_bytes(
    engine: &Engine,
    container: Container,
    input: &[u8],
    options: &Migrate,
    reserve: Reserve<'_>,
) -> Result<Migration, Failure> {
    // Before the first step: a refusal that quotes an operation.
    reserve(&options.later)?;
    in_steps(READ_LEDGER, &options.later, reserve, |step| {
        engine.migrate_bytes_in_steps(container, input, &options.options, step)
    })
}

/// [`Engine::migrate_stream`], and the room each later call reserves.
pub fn migrate_stream(
    engine: &Engine,
    container: Container,
    options: Migrate,
    reserve: Reserve<'_>,
) -> Result<(MigrateStream, RoomPlan), Failure> {
    let Migrate { options, later } = options;
    reserve(&later)?;
    let stream = in_steps(READ_LEDGER, &later, reserve, |step| {
        engine.migrate_stream_in_steps(container, options, step)
    })?;
    Ok((stream, later))
}

/// The ledger file `ledger` (its text; empty is an empty ledger) with
/// `entry` merged (M8), as the new file's text.
pub fn ledger_merge(
    engine: &Engine,
    ledger: &[u8],
    entry: Option<LedgerEntry>,
    reserve: Reserve<'_>,
) -> Result<Vec<u8>, Failure> {
    let cap = engine.limit(LimitKind::MetadataBytes).unwrap_or(u64::MAX);
    let begin = RoomPlan::call(MERGE);
    reserve(&begin)?;
    let mut merged = Ledger::default();
    in_steps(MERGE, &begin, reserve, |step| {
        merged.merge_text(ledger, "ledger", cap, step)
    })?;
    reserve(&RoomPlan::insert_entry(MERGE, &merged, entry.as_ref()))?;
    if let Some(entry) = entry {
        merged.insert(entry).map_err(Failure::migrate)?;
    }
    let document = merged.rewrite().map_err(Failure::migrate)?;
    write_file_in_room(&document, "write the ledger", reserve)
}

/// Run `call`, reserving the room of each step it announces.
fn in_steps<T>(
    what: &'static str,
    later: &RoomPlan,
    reserve: Reserve<'_>,
    call: impl FnOnce(&mut dyn FnMut(&CallStep<'_>) -> bool) -> Result<T, MigrateError>,
) -> Result<T, Failure> {
    let mut refused = None;
    let result = call(&mut |step| {
        refused = reserve(&RoomPlan::step(what, step, later)).err();
        refused.is_none()
    });
    match refused {
        Some(failure) => Err(failure),
        None => result.map_err(Failure::migrate),
    }
}
