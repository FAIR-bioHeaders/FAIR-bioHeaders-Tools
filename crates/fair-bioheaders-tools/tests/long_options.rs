// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/021 SC-008 (FR-043, FR-044): reading a JSON object takes time in
//! proportion to its keys. The time limits are asserted in a release build
//! only (`cargo test --release --test long_options -- --nocapture`).

use fair_bioheaders_tools::migrate::{Edit, MigrateOptions};
use fair_bioheaders_tools::yaml::YamlLimits;
use fair_bioheaders_tools::{Engine, Value, json};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

const KEYS: usize = 45_000;

/// `n` members `"key<i>":<i>`.
fn members(n: usize) -> String {
    let members: Vec<String> = (0..n).map(|i| format!("\"key{i}\":{i}")).collect();
    members.join(",")
}

/// One measurement at a time: the tests of a file run in parallel.
static ALONE: Mutex<()> = Mutex::new(());

/// Time `read` of the text `text` makes for [`KEYS`] keys and for twice as
/// many, at most `ratio` times as long: the best of a few runs each, taken
/// in turn, so that a busy machine does not decide the result.
fn check(what: &str, ratio: f64, text: impl Fn(usize) -> String, read: impl Fn(&str, usize)) {
    let _alone = ALONE.lock().unwrap_or_else(PoisonError::into_inner);
    let texts = [(KEYS, text(KEYS)), (2 * KEYS, text(2 * KEYS))];
    let mut best = [Duration::MAX; 2];
    let within = |best: &[Duration; 2]| {
        best[0] < Duration::from_millis(200)
            && best[1].as_secs_f64() <= ratio * best[0].as_secs_f64()
    };
    let rounds = if cfg!(debug_assertions) { 1 } else { 20 };
    for round in 0..rounds {
        for (best, (n, text)) in best.iter_mut().zip(&texts) {
            let started = Instant::now();
            read(text, *n);
            *best = started.elapsed().min(*best);
        }
        if round >= 4 && within(&best) {
            break;
        }
    }
    println!(
        "{what}: {KEYS} keys {:?}, {} keys {:?}",
        best[0],
        2 * KEYS,
        best[1]
    );
    if !cfg!(debug_assertions) {
        assert!(within(&best), "{what}: over the time limits: {best:?}");
    }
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
        2.5,
        |n| format!("{{{}}}", members(n)),
        |text, n| {
            let value = json::load(text, LIMITS).unwrap().value.unwrap();
            assert_eq!(size(&value), n);
        },
    );
}

/// The path of a value is not built for each one: its key is as long as
/// the object under it. Not a case of SC-008, whose 2.5 it is close to (the
/// larger object no longer fits the processor's cache); a path for each value
/// takes four times as long, and seconds.
#[test]
fn many_keys_under_a_long_key() {
    check(
        "json::load, a long key",
        3.0,
        |n| format!("{{\"{}\":{{{}}}}}", "k".repeat(10 * n), members(n)),
        |text, n| {
            let Some(Value::Object(top)) = json::load(text, LIMITS).unwrap().value else {
                panic!("not an object");
            };
            assert_eq!(size(&top[0].1), n);
        },
    );
}

#[test]
fn migrate_options_with_many_keys() {
    let engine = Engine::new().unwrap();
    check(
        "MigrateOptions::from_json",
        2.5,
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
