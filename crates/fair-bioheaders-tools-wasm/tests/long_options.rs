// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! specs/021 SC-008 through the native projection of the Wasm interface:
//! `fh_migrate_bytes` reads options with 45,000 distinct keys in under
//! 0.2 s, and twice as many in at most 2.5 times as long. The engine's own
//! reads are timed in its `tests/long_options.rs`. Asserted in a release
//! build only (CI runs this crate's tests in one).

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
    let within = |best: &[Duration; 2]| {
        best[0] < Duration::from_millis(200) && best[1].as_secs_f64() <= 2.5 * best[0].as_secs_f64()
    };
    let rounds = if cfg!(debug_assertions) { 1 } else { 20 };
    for round in 0..rounds {
        for (best, text) in best.iter_mut().zip(&texts) {
            let started = Instant::now();
            let (json, _) = api::migrate_bytes(&engine, 1, &input, text.as_bytes()).unwrap();
            *best = started.elapsed().min(*best);
            // The options were read; the record they make is over the limit.
            assert!(json.contains("LIMIT.yaml-nodes"), "{json}");
        }
        if round >= 4 && within(&best) {
            break;
        }
    }
    println!(
        "fh_migrate_bytes: {KEYS} keys {:?}, {} keys {:?}",
        best[0],
        2 * KEYS,
        best[1]
    );
    if !cfg!(debug_assertions) {
        assert!(within(&best), "over the limits of SC-008: {best:?}");
    }
}
