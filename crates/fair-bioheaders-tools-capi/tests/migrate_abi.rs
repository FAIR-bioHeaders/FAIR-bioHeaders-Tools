// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The migrate exports (ABI 0.8; specs/020 task T060,
//! contracts/migrate.md M13.2): `fh_engine_migrate_bytes`,
//! `fh_engine_migrate_file`, the `fh_migrated_*` accessors, commit and
//! ledger, `fh_migrate_check_paths` and `fh_atomic_output_*`. The C result
//! must equal the Rust API's: the same output bytes, and the same M9
//! document modulo key style (`camelCase` here, M9, M14.4).

use fair_bioheaders_tools::migrate::MigrateOptions;
use fair_bioheaders_tools::{Container, Engine};
use fhcore::*;
use serde_json::Value as Json;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::ptr;

const RAW_MAIN: &str =
    "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json";
const TARGET: &str = "https://w3id.org/fair-bioheaders/fhr/v1.0.0";
const ROOT: &str = "caPY59m/5GoHrL9jOutg0Il2fM0uDvhKgWBB6iWE6aE=";
const OTHER: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const URI: &str = "https://identifiers.org/taxonomy:9606";

fn bytes_of(p: *const u8, n: usize) -> Vec<u8> {
    if n == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(p, n) }.to_vec()
    }
}

fn text_of(p: *const u8, n: usize) -> String {
    String::from_utf8(bytes_of(p, n)).expect("UTF-8 output")
}

/// The default engine (`family-1`).
fn engine() -> *mut fh_engine {
    let mut e = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, ptr::null_mut()) },
        FH_OK
    );
    e
}

/// An FHR 2.1 record citing raw-main (read by V8 under `family-1`), as
/// JSON, with or without `taxon.uri`.
fn fhr21(uri: bool) -> String {
    let taxon = if uri {
        format!(r#"{{"name": "Homo sapiens", "uri": "{URI}"}}"#)
    } else {
        r#"{"name": "Homo sapiens"}"#.to_owned()
    };
    format!(
        r#"{{"schema": "{RAW_MAIN}", "schemaVersion": "2.1", "genome": "Synthetic genome",
            "taxon": {taxon}, "version": "1.0.0", "metadataAuthor": [{{"name": "A. Person"}}],
            "assemblyAuthor": [{{"name": "A. Person"}}], "dateCreated": "2026-12-20",
            "masking": "not-masked", "checksum": "{ROOT}"}}"#
    )
}

/// A stamped FHR 2.1 FASTA of `record`.
fn fasta(record: &str) -> Vec<u8> {
    Engine::new()
        .unwrap()
        .combine_bytes(
            record.as_bytes(),
            Container::MetadataJson,
            b">c1\nACGT\n",
            Container::Fasta,
        )
        .unwrap_or_else(|e| panic!("{e:?}"))
        .output
}

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut e = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    e.write_all(bytes).unwrap();
    e.finish().unwrap()
}

/// `camelCase` keys back to `snake_case`, everywhere (the fixtures' record
/// content has no upper-case keys).
fn snake(value: Json) -> Json {
    match value {
        Json::Object(members) => Json::Object(
            members
                .into_iter()
                .map(|(k, v)| {
                    let mut key = String::new();
                    for c in k.chars() {
                        if c.is_ascii_uppercase() {
                            key.push('_');
                            key.push(c.to_ascii_lowercase());
                        } else {
                            key.push(c);
                        }
                    }
                    (key, snake(v))
                })
                .collect(),
        ),
        Json::Array(items) => Json::Array(items.into_iter().map(snake).collect()),
        other => other,
    }
}

struct Call {
    rc: fh_rc,
    result: *mut fh_migrated,
    err: *mut fh_error,
}

impl Call {
    fn error(&self) -> String {
        assert!(!self.err.is_null(), "no error");
        assert_eq!(unsafe { fh_error_code(self.err) }, self.rc);
        let (mut p, mut n) = (ptr::null(), 0);
        assert_eq!(unsafe { fh_error_message(self.err, &mut p, &mut n) }, FH_OK);
        text_of(p, n)
    }

    /// The error's M9.2 document.
    fn document(&self) -> Json {
        let text = self.error();
        serde_json::from_str(&text).unwrap_or_else(|e| panic!("{e}: {text}"))
    }
}

impl Drop for Call {
    fn drop(&mut self) {
        unsafe {
            fh_migrated_free(self.result);
            fh_error_free(self.err);
        }
    }
}

fn migrate_bytes(e: *const fh_engine, c: i32, input: &[u8], options: &str) -> Call {
    let (mut result, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_bytes(
            e,
            c,
            input.as_ptr(),
            input.len(),
            if options.is_empty() {
                ptr::null()
            } else {
                options.as_ptr()
            },
            options.len(),
            &mut result,
            &mut err,
        )
    };
    if rc == FH_OK {
        assert!(err.is_null());
        assert!(!result.is_null());
    } else {
        assert!(result.is_null());
    }
    Call { rc, result, err }
}

fn path_bytes(p: &Path) -> &[u8] {
    use std::os::unix::ffi::OsStrExt;
    p.as_os_str().as_bytes()
}

/// `(pointer, length)` of an optional path.
fn opt(p: Option<&Path>) -> (*const u8, usize) {
    p.map_or((ptr::null(), 0), |p| {
        let b = path_bytes(p);
        (b.as_ptr(), b.len())
    })
}

#[derive(Default)]
struct Paths<'a> {
    output: Option<&'a Path>,
    report: Option<&'a Path>,
    ledgers: Vec<&'a Path>,
    patch: Option<&'a Path>,
}

fn migrate_file(e: *const fh_engine, input: &Path, paths: &Paths, options: &str) -> Call {
    let (out_p, out_n) = opt(paths.output);
    let (report_p, report_n) = opt(paths.report);
    let (patch_p, patch_n) = opt(paths.patch);
    let ledgers: Vec<*const u8> = paths
        .ledgers
        .iter()
        .map(|p| path_bytes(p).as_ptr())
        .collect();
    let lens: Vec<usize> = paths.ledgers.iter().map(|p| path_bytes(p).len()).collect();
    let input = path_bytes(input);
    let (mut result, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_file(
            e,
            FH_C_AUTO,
            input.as_ptr(),
            input.len(),
            out_p,
            out_n,
            report_p,
            report_n,
            ledgers.as_ptr(),
            lens.as_ptr(),
            ledgers.len(),
            patch_p,
            patch_n,
            options.as_ptr(),
            options.len(),
            &mut result,
            &mut err,
        )
    };
    Call { rc, result, err }
}

fn check_paths(e: *const fh_engine, input: &Path, paths: &Paths) -> Call {
    let (out_p, out_n) = opt(paths.output);
    let (report_p, report_n) = opt(paths.report);
    let (patch_p, patch_n) = opt(paths.patch);
    let ledgers: Vec<*const u8> = paths
        .ledgers
        .iter()
        .map(|p| path_bytes(p).as_ptr())
        .collect();
    let lens: Vec<usize> = paths.ledgers.iter().map(|p| path_bytes(p).len()).collect();
    let input = path_bytes(input);
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_migrate_check_paths(
            e,
            input.as_ptr(),
            input.len(),
            out_p,
            out_n,
            report_p,
            report_n,
            ledgers.as_ptr(),
            lens.as_ptr(),
            ledgers.len(),
            patch_p,
            patch_n,
            &mut err,
        )
    };
    Call {
        rc,
        result: ptr::null_mut(),
        err,
    }
}

fn output(r: *const fh_migrated) -> Option<Vec<u8>> {
    let (mut p, mut n) = (ptr::null(), 0);
    match unsafe { fh_migrated_output(r, &mut p, &mut n) } {
        FH_OK => {
            assert_eq!(unsafe { *p.add(n) }, 0, "trailing NUL");
            Some(bytes_of(p, n))
        }
        FH_E_RANGE => None,
        rc => panic!("fh_migrated_output: {rc}"),
    }
}

fn report(r: *const fh_migrated) -> Json {
    let (mut p, mut n) = (ptr::null(), 0);
    assert_eq!(unsafe { fh_migrated_report_json(r, &mut p, &mut n) }, FH_OK);
    assert_eq!(unsafe { *p.add(n) }, 0, "trailing NUL");
    serde_json::from_str(&text_of(p, n)).unwrap()
}

fn codes(r: *const fh_migrated, list: i32) -> Vec<String> {
    let count = unsafe { fh_migrated_diagnostic_count(r, list) };
    (0..count)
        .map(|i| {
            let (mut p, mut n) = (ptr::null(), 0);
            assert_eq!(
                unsafe { fh_migrated_diag_text(r, list, i, FH_DIAG_CODE, &mut p, &mut n) },
                FH_OK
            );
            text_of(p, n)
        })
        .collect()
}

fn ledger_json(r: *mut fh_migrated, ledger_in: &str) -> (fh_rc, String) {
    // Not NULL and not 0 before the call: a failure must reset both.
    let (mut p, mut n, mut err) = (b"x".as_ptr(), 7, ptr::null_mut());
    let rc = unsafe {
        fh_migrated_ledger_json(
            r,
            ledger_in.as_ptr(),
            ledger_in.len(),
            &mut p,
            &mut n,
            &mut err,
        )
    };
    let text = if rc == FH_OK {
        assert!(err.is_null());
        text_of(p, n)
    } else {
        assert!(p.is_null(), "*p is NULL on failure");
        assert_eq!(n, 0, "*n is 0 on failure");
        let call = Call {
            rc,
            result: ptr::null_mut(),
            err,
        };
        call.error()
    };
    (rc, text)
}

fn commit(r: *mut fh_migrated) -> Call {
    let mut err = ptr::null_mut();
    let rc = unsafe { fh_migrated_commit(r, &mut err) };
    Call {
        rc,
        result: ptr::null_mut(),
        err,
    }
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("fhcore-migrate-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn temporaries(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.contains(".fhmigrate-"))
        .collect()
}

// ------------------------------------------------------------ version and constants

#[test]
fn abi_is_0_8_and_constants() {
    assert_eq!((fh_abi_major(), fh_abi_minor()), (0, 8));
    assert_eq!(
        [
            FH_MIGRATE_MIGRATED,
            FH_MIGRATE_UNCHANGED,
            FH_MIGRATE_NEEDS_INPUT,
            FH_MIGRATE_REFUSED
        ],
        [0, 1, 2, 3]
    );
    assert_eq!(
        [
            FH_MIGRATE_DIAGNOSTICS,
            FH_MIGRATE_WARNINGS,
            FH_MIGRATE_SOURCE_WARNINGS
        ],
        [0, 1, 2]
    );
    // Return codes are unchanged (append-only).
    assert_eq!(
        [
            FH_E_INVALID_ARGUMENT,
            FH_E_RANGE,
            FH_E_STATE,
            FH_E_IO,
            FH_E_INTERNAL
        ],
        [3, 4, 5, 6, 9]
    );
}

// ------------------------------------------------------------ in memory

#[test]
fn bytes_equal_the_rust_api_modulo_key_style() {
    let e = engine();
    let native = Engine::new().unwrap();
    let plain = fasta(&fhr21(true));
    for (input, compression) in [(plain.clone(), "plain"), (gzip(&plain), "gzip")] {
        let call = migrate_bytes(e, FH_C_AUTO, &input, "");
        assert_eq!(call.rc, FH_OK);
        let r = call.result;
        assert_eq!(unsafe { fh_migrated_status(r) }, FH_MIGRATE_MIGRATED);
        let m = native
            .migrate_bytes(Container::Auto, &input, &MigrateOptions::default())
            .unwrap();
        let out = output(r).expect("output");
        assert_eq!(Some(&out), m.output.as_ref(), "byte-identical output");
        let document = report(r);
        assert_eq!(document["reportVersion"], "1.0");
        assert_eq!(document["compression"], compression);
        assert_eq!(document["target"]["schemaVersion"], "3.0");
        assert_eq!(document["target"]["schema"], TARGET);
        assert!(document.get("report_version").is_none());
        let rust: Json = serde_json::from_str(&m.to_json(&native)).unwrap();
        assert_eq!(
            snake(document.clone()),
            rust,
            "M14.4: equal modulo key style"
        );
        // Vocabulary values are not re-cased.
        let kinds: Vec<&str> = document["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["kind"].as_str().unwrap())
            .collect();
        assert!(kinds.contains(&"schemaVersion"), "{kinds:?}");
        assert!(kinds.contains(&"header-rewritten"), "{kinds:?}");
        let rewritten = document["changes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["kind"] == "header-rewritten")
            .unwrap();
        assert!(rewritten.get("linesBefore").is_some(), "{rewritten}");
        assert!(rewritten.get("lines_before").is_none(), "{rewritten}");
        // The source warnings: V8 read the raw-main record (family-1).
        assert!(
            codes(r, FH_MIGRATE_SOURCE_WARNINGS).contains(&"V8.earlier-major".to_owned()),
            "{:?}",
            codes(r, FH_MIGRATE_SOURCE_WARNINGS)
        );
        assert!(codes(r, FH_MIGRATE_DIAGNOSTICS).is_empty());
        // Projected diagnostics equal the document's.
        let warnings = document["sourceWarnings"].as_array().unwrap();
        assert_eq!(
            unsafe { fh_migrated_diagnostic_count(r, FH_MIGRATE_SOURCE_WARNINGS) },
            warnings.len()
        );
        let mut line = 0;
        assert_eq!(
            unsafe {
                fh_migrated_diag_int(
                    r,
                    FH_MIGRATE_SOURCE_WARNINGS,
                    0,
                    FH_DIAG_SEVERITY,
                    &mut line,
                )
            },
            FH_OK
        );
        assert_eq!(line, 1, "warning");
        // The output migrates again as unchanged, with no output.
        let again = migrate_bytes(e, FH_C_FASTA, &out, "");
        assert_eq!(again.rc, FH_OK);
        assert_eq!(
            unsafe { fh_migrated_status(again.result) },
            FH_MIGRATE_UNCHANGED
        );
        assert_eq!(output(again.result), None);
        assert_eq!(report(again.result)["status"], "unchanged");
    }
    unsafe { fh_engine_free(e) };
}

#[test]
fn needs_input_then_resolved_by_edits() {
    let e = engine();
    let input = fasta(&fhr21(false));
    let call = migrate_bytes(e, FH_C_FASTA, &input, "{}");
    assert_eq!(call.rc, FH_OK);
    assert_eq!(
        unsafe { fh_migrated_status(call.result) },
        FH_MIGRATE_NEEDS_INPUT
    );
    assert_eq!(output(call.result), None);
    let document = report(call.result);
    assert_eq!(document["needs"][0]["pointer"], "/taxon/uri");
    assert_eq!(document["needs"][0]["reason"], "taxon-uri-missing");
    // Needs carry camelCase keys down to their operations.
    let suggestion = &document["needs"][0]["suggestions"][0];
    assert!(suggestion.get("mechanical").is_some(), "{suggestion}");
    let operation = &suggestion["operations"][0];
    assert!(
        operation.get("valueHint").is_some() || operation.get("value").is_some(),
        "{operation}"
    );
    assert!(codes(call.result, FH_MIGRATE_DIAGNOSTICS).contains(&"MIGRATE.needs-input".to_owned()));
    let edits =
        format!(r#"{{"edits": [{{"op": "set", "path": "/taxon/uri", "value": "{URI}"}}]}}"#);
    let fixed = migrate_bytes(e, FH_C_FASTA, &input, &edits);
    assert_eq!(
        fixed.rc,
        FH_OK,
        "{}",
        if fixed.rc == FH_OK {
            String::new()
        } else {
            fixed.error()
        }
    );
    assert_eq!(
        unsafe { fh_migrated_status(fixed.result) },
        FH_MIGRATE_MIGRATED
    );
    let document = report(fixed.result);
    assert_eq!(document["operationsApplied"], 1);
    assert_eq!(document["changes"][0]["kind"], "operation");
    assert_eq!(document["changes"][0]["to"], URI);
    unsafe { fh_engine_free(e) };
}

#[test]
fn refused_tampered_and_check_only() {
    let e = engine();
    let mut input = fasta(&fhr21(true));
    let last = input.len() - 2;
    assert_eq!(input[last], b'T');
    input[last] = b'A';
    let call = migrate_bytes(e, FH_C_FASTA, &input, "");
    assert_eq!(call.rc, FH_OK);
    assert_eq!(
        unsafe { fh_migrated_status(call.result) },
        FH_MIGRATE_REFUSED
    );
    let diagnostics = codes(call.result, FH_MIGRATE_DIAGNOSTICS);
    assert!(
        diagnostics.contains(&"MIGRATE.checksum-mismatch".to_owned()),
        "{diagnostics:?}"
    );
    // check_only: the status, size and would-be ledger entry, no output.
    let input = fasta(&fhr21(true));
    let check = migrate_bytes(
        e,
        FH_C_FASTA,
        &input,
        r#"{"check_only": true, "label": "g.fa"}"#,
    );
    assert_eq!(check.rc, FH_OK);
    assert_eq!(
        unsafe { fh_migrated_status(check.result) },
        FH_MIGRATE_MIGRATED
    );
    assert_eq!(output(check.result), None);
    let document = report(check.result);
    assert!(document["outputBytes"].as_u64().unwrap() > 0);
    assert_eq!(document["ledgerEntry"]["file"], "g.fa");
    assert_eq!(document["ledgerEntry"]["headerType"], "FHR");
    // A check writes no ledger (M8.3): its entry is in the report only.
    let (rc, text) = ledger_json(check.result, "");
    assert_eq!(rc, FH_E_STATE);
    // Host misuse is plain text, not a document.
    assert!(!text.starts_with('{'), "{text}");
    assert!(text.contains("check_only"), "{text}");
    unsafe { fh_engine_free(e) };
}

#[test]
fn ledger_merge_and_conflict() {
    let e = engine();
    let input = fasta(&fhr21(true));
    let call = migrate_bytes(e, FH_C_FASTA, &input, r#"{"label": "genome.fhr.fa"}"#);
    assert_eq!(call.rc, FH_OK);
    let entry = report(call.result)["ledgerEntry"].clone();
    let (rc, text) = ledger_json(call.result, "");
    assert_eq!(rc, FH_OK, "{text}");
    let ledger: Json = serde_json::from_str(&text).unwrap();
    // The ledger is snake_case on every surface (M8).
    assert_eq!(ledger["ledger_version"], "1.0");
    assert_eq!(ledger["entries"][0]["file"], "genome.fhr.fa");
    assert_eq!(ledger["entries"][0]["header_type"], "FHR");
    assert_eq!(ledger["entries"][0]["old"], entry["old"]);
    assert_eq!(ledger["entries"][0]["new"], entry["new"]);
    // Merging into its own result again is idempotent; the native ledger agrees.
    let (rc, again) = ledger_json(call.result, &text);
    assert_eq!(rc, FH_OK, "{again}");
    assert_eq!(again, text);
    // A conflicting entry (same old, another new) is ledger-conflict.
    let conflicting = format!(
        r#"{{"ledger_version": "1.0", "entries": [{{"file": null, "header_type": "FHR", "old": {}, "new": "{OTHER}"}}]}}"#,
        entry["old"]
    );
    let (rc, text) = ledger_json(call.result, &conflicting);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT);
    let error: Json = serde_json::from_str(&text).unwrap();
    assert_eq!(error["status"], "usage-error");
    assert_eq!(error["error"]["kind"], "usage");
    assert_eq!(error["error"]["code"], "ledger-conflict");
    assert!(
        error["error"]["message"]
            .as_str()
            .unwrap()
            .contains("ledger_in")
    );
    // Text that is not a ledger is bad-ledger.
    let (rc, text) = ledger_json(call.result, "[");
    assert_eq!(rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(
        serde_json::from_str::<Json>(&text).unwrap()["error"]["code"],
        "bad-ledger"
    );
    unsafe { fh_engine_free(e) };
}

#[test]
fn usage_errors_are_m9_2_documents() {
    let e = engine();
    let input = fasta(&fhr21(true));
    for (options, code) in [
        ("[", "bad-options"),
        (r#"{"unknown": 1}"#, "bad-options"),
        (
            r#"{"operations": [{"op": "move", "from": "/a", "path": "/b"}]}"#,
            "unsupported-operation",
        ),
        (
            r#"{"operations": [{"op": "replace", "path": "/schemaVersion", "value": "3.0"}]}"#,
            "reserved-pointer",
        ),
    ] {
        let call = migrate_bytes(e, FH_C_FASTA, &input, options);
        assert_eq!(call.rc, FH_E_INVALID_ARGUMENT, "{options}");
        let document = call.document();
        assert_eq!(document["reportVersion"], "1.0", "{document}");
        assert_eq!(document["status"], "usage-error");
        assert_eq!(document["error"]["kind"], "usage");
        assert_eq!(document["error"]["code"], code, "{document}");
        assert!(document.get("provenance").is_some());
        assert!(document["provenance"].get("engineVersion").is_some());
    }
    // An unknown container: the engine never ran; still a usage document.
    let call = migrate_bytes(e, 99, &input, "");
    assert_eq!(call.rc, FH_E_INVALID_ARGUMENT);
    let document = call.document();
    assert_eq!(document["status"], "usage-error");
    assert_eq!(document["error"]["kind"], "usage");
    assert_eq!(document["error"]["code"], "bad-options");
    assert_eq!(document["error"]["pointer"], Json::Null);
    assert!(
        document["error"]["message"]
            .as_str()
            .unwrap()
            .contains("container 99")
    );
    unsafe { fh_engine_free(e) };
}

#[test]
fn arguments_and_handles() {
    let e = engine();
    let input = fasta(&fhr21(true));
    let mut err = ptr::null_mut();
    // NULL out and an invalid engine: plain-text errors.
    assert_eq!(
        unsafe {
            fh_engine_migrate_bytes(
                e,
                FH_C_FASTA,
                input.as_ptr(),
                input.len(),
                ptr::null(),
                0,
                ptr::null_mut(),
                &mut err,
            )
        },
        FH_E_NULL_ARG
    );
    unsafe { fh_error_free(err) };
    let call = migrate_bytes(ptr::null(), FH_C_FASTA, &input, "");
    assert_eq!(call.rc, FH_E_NULL_ARG);
    assert!(!call.error().starts_with('{'));
    let mut out = ptr::null_mut();
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe {
            fh_engine_migrate_bytes(
                e,
                FH_C_FASTA,
                ptr::null(),
                5,
                ptr::null(),
                0,
                &mut out,
                &mut err,
            )
        },
        FH_E_NULL_ARG
    );
    unsafe { fh_error_free(err) };
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe {
            fh_engine_migrate_bytes(
                e,
                FH_C_FASTA,
                input.as_ptr(),
                input.len(),
                ptr::null(),
                3,
                &mut out,
                &mut err,
            )
        },
        FH_E_NULL_ARG
    );
    unsafe { fh_error_free(err) };
    // Accessors on NULL and on a dead handle.
    assert_eq!(unsafe { fh_migrated_status(ptr::null()) }, -1);
    assert_eq!(unsafe { fh_migrated_diagnostic_count(ptr::null(), 0) }, 0);
    let (mut p, mut n) = (ptr::null(), 0);
    assert_eq!(
        unsafe { fh_migrated_report_json(ptr::null(), &mut p, &mut n) },
        FH_E_NULL_ARG
    );
    assert_eq!(
        unsafe { fh_migrated_output(ptr::null(), &mut p, &mut n) },
        FH_E_NULL_ARG
    );
    let call = migrate_bytes(e, FH_C_FASTA, &input, "");
    let r = call.result;
    assert_eq!(
        unsafe { fh_migrated_report_json(r, ptr::null_mut(), &mut n) },
        FH_E_NULL_ARG
    );
    assert_eq!(unsafe { fh_migrated_diagnostic_count(r, 3) }, 0);
    assert_eq!(unsafe { fh_migrated_diagnostic_count(r, -1) }, 0);
    assert_eq!(
        unsafe { fh_migrated_diag_text(r, 3, 0, FH_DIAG_CODE, &mut p, &mut n) },
        FH_E_INVALID_ARGUMENT
    );
    let count = unsafe { fh_migrated_diagnostic_count(r, FH_MIGRATE_SOURCE_WARNINGS) };
    assert_eq!(
        unsafe {
            fh_migrated_diag_text(
                r,
                FH_MIGRATE_SOURCE_WARNINGS,
                count,
                FH_DIAG_CODE,
                &mut p,
                &mut n,
            )
        },
        FH_E_RANGE
    );
    let mut v = 0;
    assert_eq!(
        unsafe { fh_migrated_diag_int(r, FH_MIGRATE_SOURCE_WARNINGS, 0, 99, &mut v) },
        FH_E_INVALID_ARGUMENT
    );
    // Commit of an in-memory result is FH_E_STATE, plain text.
    let committed = commit(r);
    assert_eq!(committed.rc, FH_E_STATE);
    assert!(committed.error().contains("no file to commit"));
    assert_eq!(commit(ptr::null_mut()).rc, FH_E_NULL_ARG);
    drop(call);
    unsafe {
        fh_migrated_free(ptr::null_mut());
        fh_atomic_output_free(ptr::null_mut());
        fh_engine_free(e);
    }
}

// ------------------------------------------------------------ files

#[test]
fn file_commit_and_free() {
    let e = engine();
    let dir = scratch("file");
    let input_bytes = fasta(&fhr21(true));
    let input = dir.join("in.fa");
    std::fs::write(&input, &input_bytes).unwrap();
    let out = dir.join("out.fa");
    let in_memory = migrate_bytes(e, FH_C_FASTA, &input_bytes, "");
    let expected = output(in_memory.result).unwrap();

    // Written to a temporary file, renamed by commit.
    let call = migrate_file(
        e,
        &input,
        &Paths {
            output: Some(&out),
            ..Paths::default()
        },
        "",
    );
    assert_eq!(
        call.rc,
        FH_OK,
        "{}",
        if call.rc == FH_OK {
            String::new()
        } else {
            call.error()
        }
    );
    assert_eq!(
        unsafe { fh_migrated_status(call.result) },
        FH_MIGRATE_MIGRATED
    );
    assert_eq!(output(call.result), None, "a file result holds no output");
    assert!(!out.exists());
    assert_eq!(temporaries(&dir).len(), 1);
    let mut file_report = report(call.result);
    let mut memory_report = report(in_memory.result);
    for d in [&mut file_report, &mut memory_report] {
        d.as_object_mut().unwrap().remove("provenance");
    }
    assert_eq!(
        file_report, memory_report,
        "the file result equals the bytes result"
    );
    assert_eq!(commit(call.result).rc, FH_OK);
    assert_eq!(std::fs::read(&out).unwrap(), expected);
    assert!(temporaries(&dir).is_empty());
    assert_eq!(
        std::fs::read(&input).unwrap(),
        input_bytes,
        "the input is never written"
    );
    let second = commit(call.result);
    assert_eq!(second.rc, FH_E_STATE);
    assert!(second.error().contains("already committed"));
    drop(call);

    // Freed without a commit: the temporary file is deleted.
    let out2 = dir.join("out2.fa");
    let call = migrate_file(
        e,
        &input,
        &Paths {
            output: Some(&out2),
            ..Paths::default()
        },
        "",
    );
    assert_eq!(call.rc, FH_OK);
    assert_eq!(temporaries(&dir).len(), 1);
    drop(call);
    assert!(temporaries(&dir).is_empty());
    assert!(!out2.exists());

    // A result that is not migrated commits nothing, once.
    let unchanged = migrate_file(
        e,
        &out,
        &Paths {
            output: Some(&out2),
            ..Paths::default()
        },
        "",
    );
    assert_eq!(unchanged.rc, FH_OK);
    assert_eq!(
        unsafe { fh_migrated_status(unchanged.result) },
        FH_MIGRATE_UNCHANGED
    );
    assert_eq!(commit(unchanged.result).rc, FH_OK);
    assert!(!out2.exists());
    assert_eq!(commit(unchanged.result).rc, FH_E_STATE);
    drop(unchanged);

    // check_only takes no output path.
    let check = migrate_file(e, &input, &Paths::default(), r#"{"check_only": true}"#);
    assert_eq!(check.rc, FH_OK);
    assert_eq!(
        unsafe { fh_migrated_status(check.result) },
        FH_MIGRATE_MIGRATED
    );
    assert_eq!(commit(check.result).rc, FH_OK);
    drop(check);
    let missing = migrate_file(e, &input, &Paths::default(), "");
    assert_eq!(missing.rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(missing.document()["error"]["code"], "bad-options");
    let both = migrate_file(
        e,
        &input,
        &Paths {
            output: Some(&out2),
            ..Paths::default()
        },
        r#"{"check_only": true}"#,
    );
    assert_eq!(both.rc, FH_E_INVALID_ARGUMENT);
    // An input that is a directory is the usage error bad-options (exit 2),
    // and the return code agrees with the document.
    let dir_input = migrate_file(
        e,
        input.parent().unwrap(),
        &Paths {
            output: Some(&out2),
            ..Paths::default()
        },
        "",
    );
    assert_eq!(dir_input.rc, FH_E_INVALID_ARGUMENT);
    let document = dir_input.document();
    assert_eq!(document["status"], "usage-error");
    assert_eq!(document["error"]["kind"], "usage");
    assert_eq!(document["error"]["code"], "bad-options");
    assert!(!out2.exists());

    // The output is the input: same-file, and nothing is written.
    let same = migrate_file(
        e,
        &input,
        &Paths {
            output: Some(&input),
            ..Paths::default()
        },
        "",
    );
    assert_eq!(same.rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(same.document()["error"]["code"], "same-file");
    assert_eq!(std::fs::read(&input).unwrap(), input_bytes);
    // The report named as the input: same-file too.
    let report_same = migrate_file(
        e,
        &input,
        &Paths {
            output: Some(&out2),
            report: Some(&input),
            ..Paths::default()
        },
        "",
    );
    assert_eq!(report_same.rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(report_same.document()["error"]["code"], "same-file");

    // A missing input is FH_E_IO with a document.
    let nowhere = dir.join("nowhere.fa");
    let io = migrate_file(
        e,
        &nowhere,
        &Paths {
            output: Some(&out2),
            ..Paths::default()
        },
        "",
    );
    assert_eq!(io.rc, FH_E_IO);
    let document = io.document();
    assert_eq!(document["status"], "error");
    assert_eq!(document["error"]["kind"], "io");
    // An empty path is refused before the engine runs (a document).
    let (mut result, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_file(
            e,
            FH_C_AUTO,
            b"x".as_ptr(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            &mut result,
            &mut err,
        )
    };
    let empty = Call { rc, result, err };
    assert_eq!(empty.rc, FH_E_INVALID_ARGUMENT);
    assert!(
        empty.document()["error"]["message"]
            .as_str()
            .unwrap()
            .contains("in_path")
    );
    assert_eq!(empty.document()["error"]["code"], "bad-options");
    // A NULL input path is FH_E_NULL_ARG; ledger paths with a NULL array too.
    let (mut result, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_file(
            e,
            FH_C_AUTO,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            &mut result,
            &mut err,
        )
    };
    assert_eq!(Call { rc, result, err }.rc, FH_E_NULL_ARG);
    let path = path_bytes(&input);
    let (mut result, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_file(
            e,
            FH_C_AUTO,
            path.as_ptr(),
            path.len(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
            2,
            ptr::null(),
            0,
            ptr::null(),
            0,
            &mut result,
            &mut err,
        )
    };
    assert_eq!(Call { rc, result, err }.rc, FH_E_NULL_ARG);
    drop(in_memory);
    unsafe { fh_engine_free(e) };
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn check_paths_roles_and_kinds() {
    let e = engine();
    let dir = scratch("paths");
    let input = dir.join("in.fa");
    std::fs::write(&input, b">s\nACGT\n").unwrap();
    let out = dir.join("out.fa");
    let ledger = dir.join("ledger.json");
    let report_file = dir.join("report.json");
    let fine = check_paths(
        e,
        &input,
        &Paths {
            output: Some(&out),
            report: Some(&report_file),
            ledgers: vec![&ledger],
            patch: None,
        },
    );
    assert_eq!(fine.rc, FH_OK);
    assert!(fine.err.is_null());
    let same = check_paths(
        e,
        &input,
        &Paths {
            ledgers: vec![&ledger, &input],
            ..Paths::default()
        },
    );
    assert_eq!(same.rc, FH_E_INVALID_ARGUMENT);
    let document = same.document();
    assert_eq!(document["error"]["code"], "same-file");
    assert_eq!(document["status"], "usage-error");
    let both_new = check_paths(
        e,
        &input,
        &Paths {
            output: Some(&out),
            report: Some(&out),
            ..Paths::default()
        },
    );
    assert_eq!(both_new.rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(both_new.document()["error"]["code"], "same-file");
    let directory = check_paths(
        e,
        &input,
        &Paths {
            ledgers: vec![&dir],
            ..Paths::default()
        },
    );
    assert_eq!(directory.rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(directory.document()["error"]["code"], "bad-options");
    // No engine: FH_E_NULL_ARG.
    assert_eq!(
        check_paths(ptr::null(), &input, &Paths::default()).rc,
        FH_E_NULL_ARG
    );
    unsafe { fh_engine_free(e) };
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------ atomic output

fn atomic(e: *const fh_engine, target: &Path) -> (fh_rc, *mut fh_atomic_output, Call) {
    let (mut a, mut err) = (ptr::null_mut(), ptr::null_mut());
    let t = path_bytes(target);
    let rc = unsafe { fh_atomic_output_create(e, t.as_ptr(), t.len(), &mut a, &mut err) };
    (
        rc,
        a,
        Call {
            rc,
            result: ptr::null_mut(),
            err,
        },
    )
}

#[test]
fn atomic_output_write_commit_free() {
    let e = engine();
    let dir = scratch("atomic");
    let target = dir.join("report.json");
    std::fs::write(&target, b"old").unwrap();
    let (rc, a, _) = atomic(e, &target);
    assert_eq!(rc, FH_OK);
    let mut err = ptr::null_mut();
    for piece in [&b"{\"a\":"[..], b"", b"1}"] {
        assert_eq!(
            unsafe { fh_atomic_output_write(a, piece.as_ptr(), piece.len(), &mut err) },
            FH_OK
        );
    }
    assert_eq!(std::fs::read(&target).unwrap(), b"old");
    assert_eq!(temporaries(&dir).len(), 1);
    assert_eq!(unsafe { fh_atomic_output_commit(a, &mut err) }, FH_OK);
    assert_eq!(std::fs::read(&target).unwrap(), b"{\"a\":1}");
    assert!(temporaries(&dir).is_empty());
    // Write and commit after a commit: FH_E_STATE, nothing changes.
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_atomic_output_write(a, b"x".as_ptr(), 1, &mut err) },
        FH_E_STATE
    );
    let state = Call {
        rc: FH_E_STATE,
        result: ptr::null_mut(),
        err,
    };
    assert!(
        state
            .error()
            .contains("already committed, or its commit failed")
    );
    let mut err = ptr::null_mut();
    assert_eq!(unsafe { fh_atomic_output_commit(a, &mut err) }, FH_E_STATE);
    unsafe { fh_error_free(err) };
    assert_eq!(std::fs::read(&target).unwrap(), b"{\"a\":1}");
    unsafe { fh_atomic_output_free(a) };

    // Freed without a commit: the temporary file is deleted, the target kept.
    let (rc, a, _) = atomic(e, &target);
    assert_eq!(rc, FH_OK);
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_atomic_output_write(a, b"new".as_ptr(), 3, &mut err) },
        FH_OK
    );
    unsafe { fh_atomic_output_free(a) };
    assert!(temporaries(&dir).is_empty());
    assert_eq!(std::fs::read(&target).unwrap(), b"{\"a\":1}");

    // A directory target is bad-options; a missing directory is FH_E_IO.
    let (rc, a, call) = atomic(e, &dir);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT);
    assert!(a.is_null());
    assert_eq!(call.document()["error"]["code"], "bad-options");
    let (rc, a, call) = atomic(e, &dir.join("no/such/dir/x"));
    assert_eq!(rc, FH_E_IO);
    assert!(a.is_null());
    assert_eq!(call.document()["error"]["kind"], "io");
    // Handles.
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_atomic_output_write(ptr::null_mut(), ptr::null(), 0, &mut err) },
        FH_E_NULL_ARG
    );
    unsafe { fh_error_free(err) };
    let (rc, _, _) = atomic(ptr::null(), &target);
    assert_eq!(rc, FH_E_NULL_ARG);
    unsafe { fh_engine_free(e) };
    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------ review of P10

/// An engine whose limit `kind` is `value` (`raise` lifts it above the
/// default).
fn engine_with(kind: i32, value: u64, raise: bool) -> *mut fh_engine {
    let mut o = ptr::null_mut();
    assert_eq!(unsafe { fh_options_new(&mut o) }, FH_OK);
    let rc = if raise {
        unsafe { fh_options_raise_limit(o, kind, value) }
    } else {
        unsafe { fh_options_set_limit(o, kind, value) }
    };
    assert_eq!(rc, FH_OK);
    let mut e = ptr::null_mut();
    assert_eq!(unsafe { fh_engine_new(o, &mut e, ptr::null_mut()) }, FH_OK);
    unsafe { fh_options_free(o) };
    e
}

/// H1: a ledger this engine reads but cannot write back (a later minor
/// `ledger_version`, or a key it does not know) is `bad-ledger`, never
/// silently downgraded.
#[test]
fn ledger_this_engine_cannot_rewrite_is_bad_ledger() {
    let e = engine();
    let input = fasta(&fhr21(true));
    let call = migrate_bytes(e, FH_C_FASTA, &input, r#"{"label": "g.fa"}"#);
    assert_eq!(call.rc, FH_OK);
    for ledger_in in [
        r#"{"ledger_version": "1.1", "entries": []}"#,
        r#"{"ledger_version": "1.0", "entries": [], "signature": "x"}"#,
    ] {
        let (rc, text) = ledger_json(call.result, ledger_in);
        assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{ledger_in}: {text}");
        let document: Json = serde_json::from_str(&text).unwrap();
        assert_eq!(document["status"], "usage-error");
        assert_eq!(document["error"]["code"], "bad-ledger");
        assert!(
            document["error"]["message"]
                .as_str()
                .unwrap()
                .contains("does not rewrite"),
            "{text}"
        );
    }
    // The 1.0 form still merges.
    let (rc, _) = ledger_json(call.result, r#"{"ledger_version": "1.0", "entries": []}"#);
    assert_eq!(rc, FH_OK);
    drop(call);
    unsafe { fh_engine_free(e) };
}

/// M2: a record value deeper than serde_json's parser allows (128) is
/// converted without a text round trip, and the document stays `camelCase`.
#[test]
fn a_deep_value_keeps_the_camel_case_document() {
    let e = engine_with(FH_LIMIT_YAML_DEPTH, 1000, true);
    let input = fasta(&fhr21(true));
    let depth = 200;
    let deep = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
    let options = format!(
        r#"{{"operations": [{{"op": "add", "path": "/genomeSynonym", "value": {deep}}}]}}"#
    );
    let call = migrate_bytes(e, FH_C_FASTA, &input, &options);
    assert_eq!(
        call.rc,
        FH_OK,
        "{}",
        if call.rc == FH_OK {
            String::new()
        } else {
            call.error()
        }
    );
    let (mut p, mut n) = (ptr::null(), 0);
    assert_eq!(
        unsafe { fh_migrated_report_json(call.result, &mut p, &mut n) },
        FH_OK
    );
    let text = text_of(p, n);
    assert!(
        text.starts_with(r#"{"reportVersion":"1.0""#),
        "{}",
        &text[..80]
    );
    assert!(!text.contains("report_version"));
    assert!(!text.contains("operations_applied"));
    assert!(text.contains(r#""operationsApplied":1"#));
    assert!(
        text.contains(&format!(r#""to":{deep}"#)),
        "the deep value is kept"
    );
    drop(call);
    unsafe { fh_engine_free(e) };
}

/// Every key the M9 document defines is `camelCase`; record values
/// (`changes[].from` and `to`, an operation's `value`, `source.schema`)
/// are skipped and kept as they are. A need's `default` is an index, not
/// record content, so it is walked like any other key.
fn assert_camel(value: &Json, at: &str) {
    match value {
        Json::Object(members) => {
            for (key, v) in members {
                assert!(!key.contains('_'), "{at}/{key} is not camelCase");
                let record = matches!(key.as_str(), "from" | "to" | "value")
                    || (at == "/source" && key == "schema");
                if !record {
                    assert_camel(v, &format!("{at}/{key}"));
                }
            }
        }
        Json::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                assert_camel(v, &format!("{at}/{i}"));
            }
        }
        _ => {}
    }
}

/// M3: real engine documents (migrated, needs-input with suggestions,
/// refused, the error document) have no `snake_case` key outside record
/// values, and record keys with an underscore or upper case are kept.
#[test]
fn every_document_position_is_camel_case_and_record_keys_are_kept() {
    let e = engine();
    let input = fasta(&fhr21(true));
    let mut seen = Vec::new();
    // Migrated.
    let migrated = migrate_bytes(e, FH_C_FASTA, &input, "");
    assert_eq!(
        unsafe { fh_migrated_status(migrated.result) },
        FH_MIGRATE_MIGRATED
    );
    let document = report(migrated.result);
    assert_camel(&document, "");
    assert!(!document["sourceWarnings"].as_array().unwrap().is_empty());
    seen.push(document["status"].clone());
    // Needs input, with suggestions.
    let needs = migrate_bytes(e, FH_C_FASTA, &fasta(&fhr21(false)), "");
    let document = report(needs.result);
    assert_eq!(document["status"], "needs-input");
    assert!(
        !document["needs"][0]["suggestions"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_camel(&document, "");
    // Refused (tampered).
    let mut tampered = input.clone();
    let last = tampered.len() - 2;
    tampered[last] = b'A';
    let refused = migrate_bytes(e, FH_C_FASTA, &tampered, "");
    let document = report(refused.result);
    assert_eq!(document["status"], "refused");
    assert_camel(&document, "");
    // Record keys with an underscore and upper case, through an operation:
    // kept verbatim in changes[].to, whatever the status.
    let odd = r#"{"operations": [{"op": "add", "path": "/taxon/extra_key", "value": {"a_b": 1, "UPPER": {"c_d": 2}}}]}"#;
    let call = migrate_bytes(e, FH_C_FASTA, &input, odd);
    assert_eq!(
        call.rc,
        FH_OK,
        "{}",
        if call.rc == FH_OK {
            String::new()
        } else {
            call.error()
        }
    );
    let document = report(call.result);
    assert_camel(&document, "");
    let change = document["changes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["kind"] == "operation")
        .expect("the operation change");
    assert_eq!(change["pointer"], "/taxon/extra_key");
    assert_eq!(
        change["to"],
        serde_json::json!({"a_b": 1, "UPPER": {"c_d": 2}})
    );
    // The error document.
    let usage = migrate_bytes(e, FH_C_FASTA, &input, r#"{"unknown": 1}"#);
    let document = usage.document();
    assert_eq!(document["status"], "usage-error");
    assert_camel(&document, "");
    // An error document with a filled `source`: a ledger in the options
    // that conflicts with this input's entry fails after the record is read.
    let old = report(migrated.result)["ledgerEntry"]["old"].clone();
    let conflicting = format!(
        r#"{{"ledger_version": "1.0", "entries": [{{"file": null, "header_type": "FHR", "old": {old}, "new": "{OTHER}"}}]}}"#
    );
    let options =
        serde_json::json!({"ledger": [{"source": "prior", "document": conflicting}]}).to_string();
    let conflict = migrate_bytes(e, FH_C_FASTA, &input, &options);
    assert_eq!(conflict.rc, FH_E_INVALID_ARGUMENT);
    let document = conflict.document();
    assert_eq!(document["status"], "usage-error");
    assert_eq!(document["error"]["code"], "ledger-conflict");
    assert_eq!(document["source"]["headerType"], "FHR");
    assert!(document["source"]["schema"].is_string());
    assert_camel(&document, "");
    unsafe { fh_engine_free(e) };
}

/// M4: a migrated file's ledger needs a successful commit first.
#[test]
fn ledger_of_a_file_result_waits_for_a_successful_commit() {
    let e = engine();
    let dir = scratch("ledger-commit");
    let input = dir.join("in.fa");
    std::fs::write(&input, fasta(&fhr21(true))).unwrap();
    let sub = dir.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let out = sub.join("out.fa");
    // Before the commit: FH_E_STATE.
    let call = migrate_file(
        e,
        &input,
        &Paths {
            output: Some(&out),
            ..Paths::default()
        },
        "",
    );
    assert_eq!(call.rc, FH_OK);
    let (rc, text) = ledger_json(call.result, "");
    assert_eq!(rc, FH_E_STATE, "{text}");
    assert!(text.contains("fh_migrated_commit"), "{text}");
    // A commit that fails (its directory is gone) leaves it refused.
    std::fs::remove_dir_all(&sub).unwrap();
    let failed = commit(call.result);
    assert_eq!(failed.rc, FH_E_IO);
    assert_eq!(failed.document()["error"]["kind"], "io");
    let (rc, _) = ledger_json(call.result, "");
    assert_eq!(rc, FH_E_STATE);
    let again = commit(call.result);
    assert_eq!(again.rc, FH_E_STATE);
    assert!(again.error().contains("commit failed"));
    drop(call);
    // After a successful commit: the ledger.
    std::fs::create_dir(&sub).unwrap();
    let call = migrate_file(
        e,
        &input,
        &Paths {
            output: Some(&out),
            ..Paths::default()
        },
        "",
    );
    assert_eq!(commit(call.result).rc, FH_OK);
    let (rc, text) = ledger_json(call.result, "");
    assert_eq!(rc, FH_OK, "{text}");
    assert!(text.contains("\"ledger_version\""));
    drop(call);
    unsafe { fh_engine_free(e) };
    let _ = std::fs::remove_dir_all(&dir);
}

/// L1: `fh_migrated_refused_by_limit`.
#[test]
fn refused_by_limit() {
    let input = fasta(&fhr21(true));
    let e = engine();
    let call = migrate_bytes(e, FH_C_FASTA, &input, "");
    assert_eq!(unsafe { fh_migrated_refused_by_limit(call.result) }, 0);
    let mut tampered = input.clone();
    let last = tampered.len() - 2;
    tampered[last] = b'A';
    let refused = migrate_bytes(e, FH_C_FASTA, &tampered, "");
    assert_eq!(
        unsafe { fh_migrated_status(refused.result) },
        FH_MIGRATE_REFUSED
    );
    assert_eq!(unsafe { fh_migrated_refused_by_limit(refused.result) }, 0);
    let small = engine_with(FH_LIMIT_HEADER_BYTES, 64, false);
    let limited = migrate_bytes(small, FH_C_FASTA, &input, "");
    assert_eq!(limited.rc, FH_OK);
    assert_eq!(
        unsafe { fh_migrated_status(limited.result) },
        FH_MIGRATE_REFUSED
    );
    assert_eq!(unsafe { fh_migrated_refused_by_limit(limited.result) }, 1);
    assert!(codes(limited.result, FH_MIGRATE_DIAGNOSTICS)[0].starts_with("LIMIT."));
    assert_eq!(unsafe { fh_migrated_refused_by_limit(ptr::null()) }, -1);
    drop((call, refused, limited));
    unsafe {
        fh_engine_free(small);
        fh_engine_free(e);
    }
}

/// Every `fh_migrated_*` and `fh_atomic_output_*` call refuses `r`.
fn refuses_migrated(r: *mut fh_migrated) {
    let (mut p, mut n, mut v) = (ptr::null(), 0, 0i64);
    unsafe {
        assert_eq!(fh_migrated_status(r), -1);
        assert_eq!(fh_migrated_refused_by_limit(r), -1);
        assert_eq!(fh_migrated_output(r, &mut p, &mut n), FH_E_INVALID_HANDLE);
        assert_eq!(
            fh_migrated_report_json(r, &mut p, &mut n),
            FH_E_INVALID_HANDLE
        );
        assert_eq!(fh_migrated_diagnostic_count(r, 0), 0);
        assert_eq!(
            fh_migrated_diag_text(r, 0, 0, FH_DIAG_CODE, &mut p, &mut n),
            FH_E_INVALID_HANDLE
        );
        assert_eq!(
            fh_migrated_diag_int(r, 0, 0, FH_DIAG_SEVERITY, &mut v),
            FH_E_INVALID_HANDLE
        );
    }
    let (rc, _) = ledger_json(r, "");
    assert_eq!(rc, FH_E_INVALID_HANDLE);
    assert_eq!(commit(r).rc, FH_E_INVALID_HANDLE);
}

fn refuses_atomic(a: *mut fh_atomic_output) {
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_atomic_output_write(a, b"x".as_ptr(), 1, &mut err) },
        FH_E_INVALID_HANDLE
    );
    unsafe { fh_error_free(err) };
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_atomic_output_commit(a, &mut err) },
        FH_E_INVALID_HANDLE
    );
    unsafe { fh_error_free(err) };
}

/// L5: wrong-type handles, a failed atomic commit, a non-NULL
/// path of length 0 and a NULL entry in the ledger array.
#[test]
fn wrong_type_handles_and_path_arguments() {
    let e = engine();
    // Wrong type: an engine passed as each handle; freeing it is a no-op.
    refuses_migrated(e as *mut fh_migrated);
    refuses_atomic(e as *mut fh_atomic_output);
    unsafe {
        fh_migrated_free(e as *mut fh_migrated);
        fh_atomic_output_free(e as *mut fh_atomic_output);
    }
    // A migrate result passed as an atomic output, and back.
    let input = fasta(&fhr21(true));
    let call = migrate_bytes(e, FH_C_FASTA, &input, "");
    refuses_atomic(call.result as *mut fh_atomic_output);
    // (A freed handle is not tested: reading freed memory is undefined.)
    drop(call);
    let dir = scratch("handles");
    let target = dir.join("t.json");
    let (rc, a, _) = atomic(e, &target);
    assert_eq!(rc, FH_OK);
    refuses_migrated(a as *mut fh_migrated);
    unsafe { fh_atomic_output_free(a) };
    // A failed atomic commit: its directory is gone; then FH_E_STATE.
    let sub = dir.join("sub");
    std::fs::create_dir(&sub).unwrap();
    let (rc, a, _) = atomic(e, &sub.join("t.json"));
    assert_eq!(rc, FH_OK);
    std::fs::remove_dir_all(&sub).unwrap();
    let mut err = ptr::null_mut();
    assert_eq!(unsafe { fh_atomic_output_commit(a, &mut err) }, FH_E_IO);
    let failed = Call {
        rc: FH_E_IO,
        result: ptr::null_mut(),
        err,
    };
    assert_eq!(failed.document()["error"]["kind"], "io");
    let mut err = ptr::null_mut();
    assert_eq!(unsafe { fh_atomic_output_commit(a, &mut err) }, FH_E_STATE);
    let state = Call {
        rc: FH_E_STATE,
        result: ptr::null_mut(),
        err,
    };
    assert!(state.error().contains("commit failed"));
    unsafe { fh_atomic_output_free(a) };
    // A non-NULL out_path of length 0 is bad-options, not "no output".
    let in_path = dir.join("in.fa");
    std::fs::write(&in_path, &input).unwrap();
    let path = path_bytes(&in_path);
    let (mut result, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_file(
            e,
            FH_C_AUTO,
            path.as_ptr(),
            path.len(),
            b"x".as_ptr(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            ptr::null(),
            0,
            &mut result,
            &mut err,
        )
    };
    let empty = Call { rc, result, err };
    assert_eq!(empty.rc, FH_E_INVALID_ARGUMENT);
    let document = empty.document();
    assert_eq!(document["error"]["code"], "bad-options");
    assert!(
        document["error"]["message"]
            .as_str()
            .unwrap()
            .contains("out_path")
    );
    // A NULL entry in the ledger array.
    let ledgers: [*const u8; 1] = [ptr::null()];
    let lens: [usize; 1] = [0];
    let (mut result, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_file(
            e,
            FH_C_AUTO,
            path.as_ptr(),
            path.len(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            ledgers.as_ptr(),
            lens.as_ptr(),
            1,
            ptr::null(),
            0,
            ptr::null(),
            0,
            &mut result,
            &mut err,
        )
    };
    let null_entry = Call { rc, result, err };
    assert_eq!(null_entry.rc, FH_E_NULL_ARG);
    assert!(null_entry.error().contains("ledger path 0"));
    // An absurd ledger_count is refused before the arrays are read.
    let (mut result, mut err) = (ptr::null_mut(), ptr::null_mut());
    let rc = unsafe {
        fh_engine_migrate_file(
            e,
            FH_C_AUTO,
            path.as_ptr(),
            path.len(),
            ptr::null(),
            0,
            ptr::null(),
            0,
            ledgers.as_ptr(),
            lens.as_ptr(),
            usize::MAX,
            ptr::null(),
            0,
            ptr::null(),
            0,
            &mut result,
            &mut err,
        )
    };
    let huge = Call { rc, result, err };
    assert_eq!(huge.rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(huge.document()["error"]["code"], "bad-options");
    unsafe { fh_engine_free(e) };
    let _ = std::fs::remove_dir_all(&dir);
}
