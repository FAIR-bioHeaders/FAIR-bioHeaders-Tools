// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The cross-binding table (specs/021 PR-07, FR-003, FR-006) through the
//! C ABI: `crates/fair-bioheaders-tools/tests/data/binding/cases.json`
//! gives each options document's return code and the code, pointer and
//! message of its error document. An engine case with a `text` is for a
//! binding that reads engine options from JSON: here they are typed calls.
//! `known-differences.json` must match what differs today exactly, and may
//! only shrink.

#[path = "../../fair-bioheaders-tools/tests/binding_table/mod.rs"]
mod binding_table;
use binding_table::{data, options_text};
use fhcore::*;
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;
use std::ptr;

/// The limits the table names, and the numbers a C caller gives for them.
const LIMITS: [(&str, i32); 4] = [
    ("header_bytes", FH_LIMIT_HEADER_BYTES),
    ("yaml_nodes", FH_LIMIT_YAML_NODES),
    ("yaml_depth", FH_LIMIT_YAML_DEPTH),
    ("metadata_bytes", FH_LIMIT_METADATA_BYTES),
];

/// The code and message of `err`, which is freed.
fn taken(rc: fh_rc, err: *mut fh_error) -> String {
    assert!(!err.is_null(), "rc {rc} without an error");
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe {
        assert_eq!(fh_error_code(err), rc);
        assert_eq!(fh_error_message(err, &mut p, &mut n), FH_OK);
        let text = std::slice::from_raw_parts(p, n).to_vec();
        fh_error_free(err);
        String::from_utf8(text).unwrap()
    }
}

/// An engine of these options, `None` for a limit this ABI has no number
/// for (a C caller cannot name one it does not know).
fn engine_of(options: &Json) -> Option<Result<*mut fh_engine, Json>> {
    for key in options
        .as_object()
        .into_iter()
        .flatten()
        .map(|(key, _)| key)
    {
        let known = ["profile", "limits", "raise_limits", "draft_lanes"];
        assert!(known.contains(&&**key), "engine option {key}");
    }
    let mut o = ptr::null_mut();
    assert_eq!(unsafe { fh_options_new(&mut o) }, FH_OK);
    if !options["profile"].is_null() {
        let id = options["profile"].as_str().unwrap();
        assert_eq!(
            unsafe { fh_options_set_profile(o, id.as_ptr(), id.len()) },
            FH_OK
        );
    }
    let mut unnamed = false;
    for key in ["limits", "raise_limits"] {
        for (name, value) in options[key].as_object().into_iter().flatten() {
            let Some((_, kind)) = LIMITS.into_iter().find(|(known, _)| known == name) else {
                unnamed = true;
                continue;
            };
            let value = value.as_u64().unwrap();
            let rc = if key == "limits" {
                unsafe { fh_options_set_limit(o, kind, value) }
            } else {
                unsafe { fh_options_raise_limit(o, kind, value) }
            };
            assert_eq!(rc, FH_OK);
        }
    }
    for lane in options["draft_lanes"].as_array().into_iter().flatten() {
        let lane = lane.as_str().unwrap();
        assert_eq!(
            unsafe { fh_options_enable_draft_lane(o, lane.as_ptr(), lane.len()) },
            FH_OK
        );
    }
    let (mut e, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe { fh_engine_new(o, &mut e, &mut err) };
    unsafe { fh_options_free(o) };
    if unnamed {
        unsafe {
            fh_engine_free(e);
            fh_error_free(err);
        }
        return None;
    }
    Some(if rc == FH_OK {
        Ok(e)
    } else {
        Err(json!({"rc": rc, "message": taken(rc, err)}))
    })
}

fn migrate(table: &Json, case: &Json) -> Json {
    let e = engine_of(&case["engine"]).unwrap().unwrap();
    let input = &table["inputs"][case["input"].as_str().unwrap()];
    assert_eq!(input["container"], "fasta");
    let text = input["text"].as_str().unwrap();
    let options = options_text(case);
    let (mut result, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_bytes(
            e,
            FH_C_FASTA,
            text.as_ptr(),
            text.len(),
            options.as_ptr(),
            options.len(),
            &mut result,
            &mut err,
        )
    };
    let got = if rc == FH_OK {
        let status = match unsafe { fh_migrated_status(result) } {
            FH_MIGRATE_MIGRATED => "migrated",
            FH_MIGRATE_UNCHANGED => "unchanged",
            FH_MIGRATE_NEEDS_INPUT => "needs-input",
            FH_MIGRATE_REFUSED => "refused",
            other => panic!("status {other}"),
        };
        let (mut p, mut n) = (ptr::null(), 0);
        assert_eq!(
            unsafe { fh_migrated_report_json(result, &mut p, &mut n) },
            FH_OK
        );
        let report: Json =
            serde_json::from_slice(unsafe { std::slice::from_raw_parts(p, n) }).unwrap();
        assert_eq!(report["status"], status);
        let output = unsafe { fh_migrated_output(result, &mut p, &mut n) } == FH_OK;
        json!({
            "rc": 0,
            "status": status,
            "applied": report["operationsApplied"],
            "file": report["ledgerEntry"]["file"],
            "output": output,
        })
    } else {
        let document: Json = serde_json::from_str(&taken(rc, err)).unwrap();
        let error = &document["error"];
        assert_eq!(document["status"], "usage-error");
        assert_eq!(error["kind"], "usage");
        json!({
            "rc": rc,
            "code": error["code"],
            "pointer": error["pointer"],
            "message": error["message"],
        })
    };
    unsafe {
        fh_migrated_free(result);
        fh_engine_free(e);
    }
    got
}

#[test]
fn the_table_through_the_c_abi() {
    let table = data("cases.json");
    let mut found = BTreeMap::new();
    let mut ran = 0;
    // Without a form in C: an engine options text, and a limit with no number.
    let mut skipped = 0;
    for case in table["migrate"].as_array().unwrap() {
        let name = format!("migrate/{}", case["name"].as_str().unwrap());
        let got = migrate(&table, case);
        ran += 1;
        if got != case["expect"] {
            found.insert(name, got);
        }
    }
    for case in table["engine"].as_array().unwrap() {
        let name = format!("engine/{}", case["name"].as_str().unwrap());
        if case["text"].is_string() {
            skipped += 1;
            continue;
        }
        let got = match engine_of(&case["options"]) {
            None => {
                let unknown = ["engine/unknown-limit", "engine/unknown-raised-limit"];
                assert!(
                    unknown.contains(&&*name),
                    "{name}: name its limit in LIMITS"
                );
                skipped += 1;
                continue;
            }
            Some(Ok(e)) => {
                unsafe { fh_engine_free(e) };
                json!({"rc": 0})
            }
            Some(Err(got)) => got,
        };
        ran += 1;
        if got != case["expect"] {
            found.insert(name, got);
        }
    }
    assert_eq!(ran + skipped, table["count"], "cases");
    let known = &data("known-differences.json")["capi"];
    let found = serde_json::to_value(&found).unwrap();
    assert!(
        found == *known,
        "the differences from the table are not the known ones; found:\n{found:#}"
    );
}
