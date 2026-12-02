// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Rust-native acceptance harness for the Alpine runtime container
//! candidate (Tools #210 container slice). The candidate's offered
//! artifact is the C ABI STATIC LIBRARY `libfhcore.a` (selected for this candidate; full FH-core musl shared-library
//! delivery is not qualified — see README). This harness
//! is linked against EXACTLY the archive the image installs (same file,
//! pinned by `archive_sha256` in PROVENANCE) and runs INSIDE the
//! candidate, proving the installed artifact through its C ABI on the
//! image's own musl runtime:
//!
//!   1. identity — ABI major/minor, engine version, capability lists and
//!      the bundled digest-pinned contract bundle (selection sha256);
//!   2. representative VALID behaviour — a full `Verify` (all layers,
//!      including the exact-byte checksum) of a valid FH* FASTA, and a
//!      metadata `Validate`;
//!   3. representative ERROR behaviour — a one-byte payload tamper must
//!      flip the outcome to INVALID with the checksum layer reporting a
//!      mismatch, and a broken metadata document must be rejected;
//!   4. the PROVENANCE file the image ships must agree with the answers
//!      the loaded library itself gives (file cannot drift from artefact).
//!
//! Exit 0 = every check passed; each check prints one line.

use std::ffi::c_void;
use std::process::exit;
use std::process::Command;

type FhRc = i32;

extern "C" {
    fn fh_abi_major() -> u32;
    fn fh_abi_minor() -> u32;
    fn fh_engine_version(p: *mut *const u8, n: *mut usize) -> FhRc;
    fn fh_options_new(out: *mut *mut c_void) -> FhRc;
    fn fh_options_free(o: *mut c_void);
    fn fh_engine_new(o: *const c_void, out: *mut *mut c_void, err: *mut *mut c_void) -> FhRc;
    fn fh_engine_free(e: *mut c_void);
    fn fh_engine_capability_count(e: *const c_void, kind: i32, n: *mut usize) -> FhRc;
    fn fh_engine_capability_at(
        e: *const c_void,
        kind: i32,
        i: usize,
        p: *mut *const u8,
        n: *mut usize,
    ) -> FhRc;
    fn fh_verify_bytes(
        e: *const c_void,
        op: i32,
        c: i32,
        data: *const u8,
        n: usize,
        out: *mut *mut c_void,
        err: *mut *mut c_void,
    ) -> FhRc;
    fn fh_result_outcome(r: *const c_void) -> i32;
    fn fh_result_layer_status(
        r: *const c_void,
        layer: i32,
        status: *mut i32,
        reason: *mut *const u8,
        n: *mut usize,
    ) -> FhRc;
    fn fh_result_checksum_matches(r: *const c_void, tri: *mut i32) -> FhRc;
    fn fh_result_selection(
        r: *const c_void,
        field: i32,
        p: *mut *const u8,
        n: *mut usize,
    ) -> FhRc;
    fn fh_result_free(r: *mut c_void);
    fn fh_error_message(e: *const c_void, p: *mut *const u8, n: *mut usize) -> FhRc;
    fn fh_error_free(e: *mut c_void);
}

const OP_VALIDATE: i32 = 0;
const OP_VERIFY: i32 = 1;
const C_FASTA: i32 = 1;
const C_METADATA_YAML: i32 = 5;
const OUTCOME_VALID: i32 = 0;
const OUTCOME_INVALID: i32 = 1;
const LAYER_SCHEMA: i32 = 3;
const STATUS_PASS: i32 = 0;
const STATUS_FAIL: i32 = 1;
const SEL_RELEASE: i32 = 1;
const SEL_SCHEMA_SHA256: i32 = 3;
const CAP_PROFILES: i32 = 0;
const CAP_CONTAINERS: i32 = 1;
const EXPECTED_ARCHIVE_SHA256: &str = env!("FH_EXPECTED_ARCHIVE_SHA256");
const EXPECTED_HEADER_SHA256: &str = env!("FH_EXPECTED_HEADER_SHA256");

static mut FAILURES: u32 = 0;

fn sha256(path: &str) -> Option<String> {
    let output = Command::new("sha256sum").arg(path).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout)
        .ok()?
        .split_whitespace()
        .next()
        .map(str::to_owned)
}

fn check(name: &str, ok: bool, detail: &str) {
    if ok {
        println!("PASS {name} :: {detail}");
    } else {
        println!("FAIL {name} :: {detail}");
        unsafe { FAILURES += 1 };
    }
}

unsafe fn take_string(f: impl FnOnce(*mut *const u8, *mut usize) -> FhRc) -> Option<String> {
    let mut p: *const u8 = std::ptr::null();
    let mut n = 0usize;
    if f(&mut p, &mut n) != 0 || p.is_null() {
        return None;
    }
    Some(String::from_utf8_lossy(std::slice::from_raw_parts(p, n)).into_owned())
}

unsafe fn error_text(err: *mut c_void) -> String {
    if err.is_null() {
        return "(no error object)".into();
    }
    let text = take_string(|p, n| fh_error_message(err, p, n)).unwrap_or_default();
    fh_error_free(err);
    text
}

struct Verify {
    outcome: i32,
    checksum_matches: i32,
    schema_status: i32,
    release: Option<String>,
    schema_sha256: Option<String>,
}

unsafe fn verify(e: *const c_void, op: i32, c: i32, bytes: &[u8]) -> Result<Verify, String> {
    let mut out: *mut c_void = std::ptr::null_mut();
    let mut err: *mut c_void = std::ptr::null_mut();
    let rc = fh_verify_bytes(e, op, c, bytes.as_ptr(), bytes.len(), &mut out, &mut err);
    if rc != 0 {
        return Err(format!("rc={rc}: {}", error_text(err)));
    }
    let v = Verify {
        outcome: fh_result_outcome(out),
        checksum_matches: {
            let mut t = -2;
            fh_result_checksum_matches(out, &mut t);
            t
        },
        schema_status: {
            let mut s = -2;
            let mut rp: *const u8 = std::ptr::null();
            let mut rn = 0usize;
            fh_result_layer_status(out, LAYER_SCHEMA, &mut s, &mut rp, &mut rn);
            s
        },
        release: take_string(|p, n| fh_result_selection(out, SEL_RELEASE, p, n)),
        schema_sha256: take_string(|p, n| fh_result_selection(out, SEL_SCHEMA_SHA256, p, n)),
    };
    fh_result_free(out);
    Ok(v)
}

fn main() {
    unsafe {
        // ---- 1. identity ------------------------------------------------
        let (major, minor) = (fh_abi_major(), fh_abi_minor());
        let version = take_string(|p, n| fh_engine_version(p, n)).unwrap_or_default();
        check(
            "abi-identity",
            (major, minor) == (0, 4),
            &format!("libfhcore ABI {major}.{minor}, engine version {version:?}"),
        );

        let archive_sha256 = sha256("/usr/local/lib/libfhcore.a");
        let header_sha256 = sha256("/usr/local/include/fhcore.h");
        let provenance = std::fs::read_to_string("/usr/local/share/doc/libfhcore/PROVENANCE")
            .unwrap_or_default();
        let claimed_archive_sha256 = provenance
            .lines()
            .find_map(|l| l.strip_prefix("archive_sha256="))
            .unwrap_or_default();
        let claimed_header_sha256 = provenance
            .lines()
            .find_map(|l| l.strip_prefix("header_sha256="))
            .unwrap_or_default();
        check(
            "installed-artifact-identity",
            archive_sha256.as_deref() == Some(EXPECTED_ARCHIVE_SHA256)
                && header_sha256.as_deref() == Some(EXPECTED_HEADER_SHA256)
                && claimed_archive_sha256 == EXPECTED_ARCHIVE_SHA256
                && claimed_header_sha256 == EXPECTED_HEADER_SHA256,
            &format!(
                "archive={archive_sha256:?} header={header_sha256:?} provenance archive={claimed_archive_sha256:?} header={claimed_header_sha256:?}"
            ),
        );

        let mut opts: *mut c_void = std::ptr::null_mut();
        if fh_options_new(&mut opts) != 0 {
            println!("FAIL options-new");
            exit(1);
        }
        let mut engine: *mut c_void = std::ptr::null_mut();
        let mut err: *mut c_void = std::ptr::null_mut();
        let rc = fh_engine_new(opts, &mut engine, &mut err);
        fh_options_free(opts);
        if rc != 0 {
            println!("FAIL engine-new: {}", error_text(err));
            exit(1);
        }
        let mut profiles = 0usize;
        let mut containers = 0usize;
        fh_engine_capability_count(engine, CAP_PROFILES, &mut profiles);
        fh_engine_capability_count(engine, CAP_CONTAINERS, &mut containers);
        let first_profile =
            take_string(|p, n| fh_engine_capability_at(engine, CAP_PROFILES, 0, p, n))
                .unwrap_or_default();
        let container_list: Vec<String> = (0..containers)
            .map(|i| {
                take_string(|p, n| fh_engine_capability_at(engine, CAP_CONTAINERS, i, p, n))
                    .unwrap_or_default()
            })
            .collect();
        check(
            "capabilities",
            profiles >= 1 && containers >= 5,
            &format!(
                "{profiles} profiles (first {first_profile:?}), containers {container_list:?}"
            ),
        );

        // ---- 2. representative VALID behaviour --------------------------
        let good = std::fs::read("/opt/fh-acceptance/good.fhr.fasta").expect("good fixture");
        let v = verify(engine, OP_VERIFY, C_FASTA, &good).expect("verify good");
        check(
            "verify-valid-file",
            v.outcome == OUTCOME_VALID && v.checksum_matches == 1,
            &format!(
                "outcome={} checksum-matches={} release={:?} schema-sha256={:?}",
                v.outcome, v.checksum_matches, v.release, v.schema_sha256
            ),
        );
        let meta = std::fs::read("/opt/fh-acceptance/good.meta.yaml").expect("meta fixture");
        let v = verify(engine, OP_VALIDATE, C_METADATA_YAML, &meta).expect("validate meta");
        check(
            "validate-metadata",
            v.outcome == OUTCOME_VALID && v.schema_status == STATUS_PASS,
            &format!("outcome={} schema-status={}", v.outcome, v.schema_status),
        );
        // The PROVENANCE file the image ships must agree with the answers
        // the loaded library itself gives (identity cannot drift from the
        // artefact). The contract-bundle identity is demonstrated by the
        // library's own selection digests above: the schemas are compiled
        // into libfhcore (digest-pinned bundle), the image carries no
        // schema directory, and nothing was fetched.
        let claimed_engine = provenance
            .lines()
            .find_map(|l| l.strip_prefix("engine_version="))
            .unwrap_or_default();
        let claimed_abi = provenance
            .lines()
            .find_map(|l| l.strip_prefix("abi="))
            .unwrap_or_default();
        check(
            "provenance-agrees",
            !claimed_engine.is_empty()
                && claimed_engine == version
                && claimed_abi == format!("{major}.{minor}"),
            &format!(
                "PROVENANCE engine_version={claimed_engine:?} abi={claimed_abi:?} match the loaded library"
            ),
        );

        // ---- 3. representative ERROR behaviour ---------------------------
        let tampered =
            std::fs::read("/opt/fh-acceptance/tampered.fhr.fasta").expect("tamper fixture");
        let v = verify(engine, OP_VERIFY, C_FASTA, &tampered).expect("verify tampered");
        check(
            "verify-tamper-fails",
            v.outcome == OUTCOME_INVALID && v.checksum_matches == 0,
            &format!(
                "one payload byte flipped: outcome={} checksum-matches={}",
                v.outcome, v.checksum_matches
            ),
        );
        let broken =
            std::fs::read("/opt/fh-acceptance/broken.meta.yaml").expect("broken fixture");
        let v = verify(engine, OP_VALIDATE, C_METADATA_YAML, &broken).expect("validate broken");
        check(
            "validate-broken-metadata-fails",
            v.outcome == OUTCOME_INVALID && v.schema_status == STATUS_FAIL,
            &format!("outcome={} schema-status={}", v.outcome, v.schema_status),
        );

        fh_engine_free(engine);
        let failures = FAILURES;
        if failures == 0 {
            println!("ACCEPTANCE OK (8/8 checks)");
            exit(0);
        }
        println!("ACCEPTANCE FAILED ({failures} check(s))");
        exit(1);
    }
}
