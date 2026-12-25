// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/021 SC-008 (FR-043, FR-044): reading a JSON object takes time in
//! proportion to its keys. 45,000 keys read in under 0.2 s and twice as many
//! in under 0.5 s (2.5 times that) in a release build, and in a debug build,
//! as CI runs this file, both in under 5 s. A quadratic reader takes about
//! 2 s and 8 s in release. The measured ratio is printed, not asserted: on a
//! busy machine even a plain array of the same values passes 2.5 now and
//! then (`cargo test --release --test long_options -- --nocapture`).

use fair_bioheaders_tools::migrate::{Edit, MigrateOptions};
use fair_bioheaders_tools::yaml::YamlLimits;
use fair_bioheaders_tools::{Engine, Value, json};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const KEYS: usize = 45_000;

/// The time limits for [`KEYS`] keys and twice as many.
const BOUNDS: [Duration; 2] = if cfg!(debug_assertions) {
    [Duration::from_secs(5); 2]
} else {
    [Duration::from_millis(200), Duration::from_millis(500)]
};

/// `n` members `"key<i>":<i>`.
fn members(n: usize) -> String {
    let members: Vec<String> = (0..n).map(|i| format!("\"key{i}\":{i}")).collect();
    members.join(",")
}

/// One measurement at a time: the tests of a file run in parallel.
static ALONE: Mutex<()> = Mutex::new(());

/// Time `read` of the text `text` makes for [`KEYS`] keys and for twice as
/// many, against [`BOUNDS`]: the best of a few runs each, taken in turn.
fn check(what: &str, text: impl Fn(usize) -> String, read: impl Fn(&str, usize)) {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let texts = [(KEYS, text(KEYS)), (2 * KEYS, text(2 * KEYS))];
    let mut best = [Duration::MAX; 2];
    for _ in 0..if cfg!(debug_assertions) { 1 } else { 5 } {
        for (best, (n, text)) in best.iter_mut().zip(&texts) {
            let started = Instant::now();
            read(text, *n);
            *best = started.elapsed().min(*best);
        }
    }
    println!(
        "{what}: {KEYS} keys {:?}, twice as many {:?} ({:.2} times)",
        best[0],
        best[1],
        best[1].as_secs_f64() / best[0].as_secs_f64()
    );
    assert!(
        best[0] < BOUNDS[0] && best[1] < BOUNDS[1],
        "{what}: {best:?} is over {BOUNDS:?}"
    );
}

fn size(value: &Value) -> usize {
    match value {
        Value::Object(items) => items.len(),
        _ => 0,
    }
}

const LIMITS: YamlLimits = YamlLimits {
    nodes: 1_000_000,
    depth: 16,
    scalar_bytes: 1 << 20,
};

#[test]
fn an_object_of_many_keys() {
    check(
        "json::load",
        |n| format!("{{{}}}", members(n)),
        |text, n| {
            let value = json::load(text, LIMITS).unwrap().value.unwrap();
            assert_eq!(size(&value), n);
        },
    );
}

/// The path of a value is not built for each one: its key is as long as
/// the object under it (a path for each value took seconds).
#[test]
fn many_keys_under_a_long_key() {
    check(
        "json::load, a long key",
        |n| format!("{{\"{}\":{{{}}}}}", "k".repeat(10 * n), members(n)),
        |text, n| {
            let Some(Value::Object(top)) = json::load(text, LIMITS).unwrap().value else {
                panic!("not an object");
            };
            assert_eq!(size(&top[0].1), n);
        },
    );
}

/// The keys are in an edit's value: a top-level key that is not an option
/// is refused, after the same read.
#[test]
fn migrate_options_with_many_keys() {
    let engine = Engine::new().unwrap();
    check(
        "MigrateOptions::from_json",
        |n| {
            format!(
                "{{\"edits\":[{{\"op\":\"set\",\"path\":\"/x-long\",\"value\":{{{}}}}}]}}",
                members(n)
            )
        },
        |text, n| {
            let options = MigrateOptions::from_json(&engine, text.as_bytes()).unwrap();
            let Edit::Set { value, .. } = &options.edits[0] else {
                panic!("not a set");
            };
            assert_eq!(size(value), n);
        },
    );
}
