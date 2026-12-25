// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/021 SC-008 through the native projection of the Wasm interface:
//! `fh_migrate_bytes` reads options that hold an object of 45,000 distinct
//! keys (an edit's value) in under 0.2 s, and twice as many in under 0.5 s,
//! in a release build, as CI runs this crate's tests; 5 s in a debug build.
//! The engine's own reads are timed in its `tests/long_options.rs`, which
//! says why the ratio of the two is printed and not asserted.

use fair_bioheaders_tools::Engine;
use fhcore_wasm::api;
use std::time::{Duration, Instant};

#[test]
fn migrate_options_with_many_keys() {
    const KEYS: usize = 45_000;
    let engine = Engine::new().unwrap();
    let input = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/example.fhr.fasta"
    ))
    .unwrap();
    let options = |n: usize| {
        let members: Vec<String> = (0..n).map(|i| format!("\"key{i}\":{i}")).collect();
        format!(
            "{{\"edits\":[{{\"op\":\"set\",\"path\":\"/x-long\",\"value\":{{{}}}}}]}}",
            members.join(",")
        )
    };
    let texts = [options(KEYS), options(2 * KEYS)];
    let mut best = [Duration::MAX; 2];
    for _ in 0..if cfg!(debug_assertions) { 1 } else { 5 } {
        for (best, text) in best.iter_mut().zip(&texts) {
            let started = Instant::now();
            let (json, _) = api::migrate_bytes(&engine, 1, &input, text.as_bytes()).unwrap();
            *best = started.elapsed().min(*best);
            // The options were read; the record they make is over the limit.
            assert!(json.contains("LIMIT.yaml-nodes"), "{json}");
        }
    }
    println!(
        "fh_migrate_bytes: {KEYS} keys {:?}, twice as many {:?} ({:.2} times)",
        best[0],
        best[1],
        best[1].as_secs_f64() / best[0].as_secs_f64()
    );
    let bounds = if cfg!(debug_assertions) {
        [Duration::from_secs(5); 2]
    } else {
        [Duration::from_millis(200), Duration::from_millis(500)]
    };
    assert!(
        best[0] < bounds[0] && best[1] < bounds[1],
        "{best:?} is over {bounds:?}"
    );
}
