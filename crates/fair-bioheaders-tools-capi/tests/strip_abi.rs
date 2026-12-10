// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The strip export (ABI 0.2): arguments, verdict shape, gzip input, the
//! streaming file variant, and parity with the #231 digest manifest
//! (`fair-bioheaders-tools/tests/corpus/strip-parity.json`) through the
//! exported symbols.

use fair_bioheaders_tools::{Container, Engine, StripError};
use fhcore::*;
use sha2::{Digest, Sha256};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::ptr;

fn bytes_of(p: *const u8, n: usize) -> Vec<u8> {
    if n == 0 {
        Vec::new()
    } else {
        unsafe { std::slice::from_raw_parts(p, n) }.to_vec()
    }
}

fn engine() -> *mut fh_engine {
    let mut e = ptr::null_mut();
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe { fh_engine_new(ptr::null(), &mut e, &mut err) },
        FH_OK
    );
    e
}

fn error_text(err: *mut fh_error) -> String {
    if err.is_null() {
        return String::new();
    }
    let (mut p, mut n) = (ptr::null(), 0);
    unsafe { fh_error_message(err, &mut p, &mut n) };
    let text = String::from_utf8_lossy(&bytes_of(p, n)).into_owned();
    unsafe { fh_error_free(err) };
    text
}

fn strip(e: *const fh_engine, c: i32, data: &[u8]) -> *mut fh_strip {
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe { fh_engine_strip_bytes(e, c, data.as_ptr(), data.len(), &mut r, &mut err) };
    assert_eq!(rc, FH_OK, "{}", error_text(err));
    assert!(err.is_null());
    r
}

fn payload(r: *const fh_strip) -> Option<Vec<u8>> {
    let (mut p, mut n) = (ptr::null(), 0usize);
    match unsafe { fh_strip_payload(r, &mut p, &mut n) } {
        FH_OK => {
            // Outputs carry an uncounted trailing NUL.
            assert_eq!(unsafe { *p.add(n) }, 0);
            Some(bytes_of(p, n))
        }
        FH_E_RANGE => None,
        rc => panic!("fh_strip_payload rc {rc}"),
    }
}

fn count(r: *const fh_strip, field: i32) -> Option<u64> {
    let mut v = 0u64;
    match unsafe { fh_strip_count(r, field, &mut v) } {
        FH_OK => Some(v),
        FH_E_RANGE => None,
        rc => panic!("fh_strip_count rc {rc}"),
    }
}

fn diag_code(r: *const fh_strip) -> Option<String> {
    let (mut p, mut n) = (ptr::null(), 0usize);
    match unsafe { fh_strip_diag_text(r, FH_DIAG_CODE, &mut p, &mut n) } {
        FH_OK => Some(String::from_utf8(bytes_of(p, n)).unwrap()),
        FH_E_RANGE => None,
        rc => panic!("fh_strip_diag_text rc {rc}"),
    }
}

const FASTA: &[u8] =
    b";~schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\n;~checksum: x\n>s1\nACGT\n";
const LATE: &[u8] = b">s1\nACGT\n;~schema: late\n";

#[test]
fn version_is_0_3() {
    assert_eq!((fh_abi_major(), fh_abi_minor()), (0, 7));
}

#[test]
fn strip_bytes_success_rejection_and_counters() {
    let e = engine();
    let r = strip(e, FH_C_AUTO, FASTA);
    assert_eq!(unsafe { fh_strip_status(r) }, FH_STRIP_STRIPPED);
    assert_eq!(payload(r).unwrap(), b">s1\nACGT\n");
    assert_eq!(count(r, FH_STRIP_HEADER_LINES), Some(2));
    assert_eq!(
        count(r, FH_STRIP_HEADER_BYTES),
        Some((FASTA.len() - 9) as u64)
    );
    assert_eq!(count(r, FH_STRIP_PAYLOAD_BYTES), Some(9));
    assert_eq!(count(r, FH_STRIP_WRITTEN_BYTES), Some(9));
    assert_eq!(diag_code(r), None);
    let mut v = 0i64;
    assert_eq!(
        unsafe { fh_strip_diag_int(r, FH_DIAG_SEVERITY, &mut v) },
        FH_E_RANGE
    );
    unsafe { fh_strip_free(r) };

    // A late header line is a verdict (FH_OK, rejected), never a payload.
    let r = strip(e, FH_C_FASTA, LATE);
    assert_eq!(unsafe { fh_strip_status(r) }, FH_STRIP_REJECTED);
    assert_eq!(payload(r), None);
    assert_eq!(diag_code(r).as_deref(), Some("R10.late-header"));
    let (mut p, mut n) = (ptr::null(), 0usize);
    assert_eq!(
        unsafe { fh_strip_diag_text(r, FH_DIAG_RULE, &mut p, &mut n) },
        FH_OK
    );
    assert_eq!(bytes_of(p, n), b"R10");
    assert_eq!(
        unsafe { fh_strip_diag_text(r, FH_DIAG_MESSAGE, &mut p, &mut n) },
        FH_OK
    );
    assert!(n > 0);
    assert_eq!(
        unsafe { fh_strip_diag_int(r, FH_DIAG_SEVERITY, &mut v) },
        FH_OK
    );
    assert_eq!(v, 0, "error severity");
    assert_eq!(
        unsafe { fh_strip_diag_int(r, 99, &mut v) },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(count(r, FH_STRIP_HEADER_LINES), None);
    // Nothing reached the caller on the all-or-nothing path.
    assert_eq!(count(r, FH_STRIP_WRITTEN_BYTES), Some(0));
    unsafe { fh_strip_free(r) };

    // Empty input is the identity case; a header-only input is empty.
    let r = strip(e, FH_C_FASTA, b"");
    assert_eq!(payload(r).unwrap(), b"");
    unsafe { fh_strip_free(r) };
    let r = strip(e, FH_C_FASTA, b";~a: 1\n");
    assert_eq!(payload(r).unwrap(), b"");
    assert_eq!(count(r, FH_STRIP_HEADER_LINES), Some(1));
    unsafe { fh_strip_free(r) };
    unsafe { fh_engine_free(e) };
}

#[test]
fn strip_arguments_and_handles() {
    let e = engine();
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    // NULL data with nonzero length; zero length with NULL data is fine.
    assert_eq!(
        unsafe { fh_engine_strip_bytes(e, FH_C_AUTO, ptr::null(), 3, &mut r, &mut err) },
        FH_E_NULL_ARG
    );
    assert!(!err.is_null());
    error_text(err);
    assert_eq!(
        unsafe { fh_engine_strip_bytes(e, FH_C_AUTO, ptr::null(), 0, &mut r, ptr::null_mut()) },
        FH_OK
    );
    unsafe { fh_strip_free(r) };
    assert_eq!(
        unsafe {
            fh_engine_strip_bytes(
                e,
                FH_C_AUTO,
                FASTA.as_ptr(),
                FASTA.len(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        },
        FH_E_NULL_ARG
    );
    assert_eq!(
        unsafe {
            fh_engine_strip_bytes(
                ptr::null(),
                FH_C_AUTO,
                FASTA.as_ptr(),
                FASTA.len(),
                &mut r,
                ptr::null_mut(),
            )
        },
        FH_E_NULL_ARG
    );
    // Metadata containers have no header block: a call error.
    let mut err = ptr::null_mut();
    assert_eq!(
        unsafe {
            fh_engine_strip_bytes(
                e,
                FH_C_METADATA_YAML,
                FASTA.as_ptr(),
                FASTA.len(),
                &mut r,
                &mut err,
            )
        },
        FH_E_INVALID_ARGUMENT
    );
    assert!(r.is_null());
    assert!(error_text(err).contains("metadata-yaml"));
    assert_eq!(
        unsafe {
            fh_engine_strip_bytes(e, 42, FASTA.as_ptr(), FASTA.len(), &mut r, ptr::null_mut())
        },
        FH_E_INVALID_ARGUMENT
    );
    // Wrong handle types and NULLs on the accessors.
    let wrong = e as *const fh_strip;
    assert_eq!(unsafe { fh_strip_status(wrong) }, -1);
    assert_eq!(unsafe { fh_strip_status(ptr::null()) }, -1);
    let (mut p, mut n, mut v) = (ptr::null(), 0usize, 0u64);
    assert_eq!(
        unsafe { fh_strip_payload(wrong, &mut p, &mut n) },
        FH_E_INVALID_HANDLE
    );
    assert_eq!(
        unsafe { fh_strip_count(ptr::null(), 0, &mut v) },
        FH_E_NULL_ARG
    );
    let ok = strip(e, FH_C_AUTO, FASTA);
    assert_eq!(
        unsafe { fh_strip_count(ok, 7, &mut v) },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe { fh_strip_count(ok, 0, ptr::null_mut()) },
        FH_E_NULL_ARG
    );
    assert_eq!(
        unsafe { fh_strip_payload(ok, ptr::null_mut(), &mut n) },
        FH_E_NULL_ARG
    );
    unsafe { fh_strip_free(ok) };
    unsafe { fh_strip_free(ptr::null_mut()) };
    unsafe { fh_engine_free(e) };
}

#[test]
fn gzip_input_gives_plain_payload() {
    let e = engine();
    let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    gz.write_all(FASTA).unwrap();
    let compressed = gz.finish().unwrap();
    let r = strip(e, FH_C_AUTO, &compressed);
    assert_eq!(unsafe { fh_strip_status(r) }, FH_STRIP_STRIPPED);
    assert_eq!(payload(r).unwrap(), b">s1\nACGT\n");
    unsafe { fh_strip_free(r) };
    unsafe { fh_engine_free(e) };
}

fn assert_no_temporaries(dir: &Path) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let name = entry.unwrap().file_name().to_string_lossy().into_owned();
        assert!(!name.ends_with(".fhstrip.tmp"), "stray temporary {name}");
    }
}

fn path_bytes(p: &Path) -> Vec<u8> {
    p.to_str().unwrap().as_bytes().to_vec()
}

fn strip_file(
    e: *const fh_engine,
    c: i32,
    src: &Path,
    dst: &Path,
) -> (fh_rc, *mut fh_strip, String) {
    let (s, d) = (path_bytes(src), path_bytes(dst));
    let mut r = ptr::null_mut();
    let mut err = ptr::null_mut();
    let rc = unsafe {
        fh_engine_strip_file(
            e,
            c,
            s.as_ptr(),
            s.len(),
            d.as_ptr(),
            d.len(),
            &mut r,
            &mut err,
        )
    };
    (rc, r, error_text(err))
}

#[test]
fn strip_file_streams_and_reports_written_bytes() {
    let e = engine();
    let dir = std::env::temp_dir().join(format!("fh-strip-abi-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("in.fa");
    let dst = dir.join("out.fa");
    std::fs::write(&src, FASTA).unwrap();
    let (rc, r, msg) = strip_file(e, FH_C_AUTO, &src, &dst);
    assert_eq!(rc, FH_OK, "{msg}");
    assert_eq!(unsafe { fh_strip_status(r) }, FH_STRIP_STRIPPED);
    assert_eq!(
        payload(r),
        None,
        "the file variant has no in-memory payload"
    );
    assert_eq!(count(r, FH_STRIP_WRITTEN_BYTES), Some(9));
    assert_eq!(std::fs::read(&dst).unwrap(), b">s1\nACGT\n");
    unsafe { fh_strip_free(r) };

    // A late header after payload: rejected, written_bytes 0, and no output
    // file is created (all-or-nothing through a temporary file).
    let mut late = b">s1\n".to_vec();
    late.extend(std::iter::repeat_n(b'A', 200_000));
    late.extend_from_slice(b"\n;~schema: late\n");
    let late_src = dir.join("late.fa");
    std::fs::write(&late_src, &late).unwrap();
    let fresh = dir.join("fresh.fa");
    let (rc, r, _) = strip_file(e, FH_C_FASTA, &late_src, &fresh);
    assert_eq!(rc, FH_OK);
    assert_eq!(unsafe { fh_strip_status(r) }, FH_STRIP_REJECTED);
    assert_eq!(diag_code(r).as_deref(), Some("R10.late-header"));
    assert_eq!(count(r, FH_STRIP_WRITTEN_BYTES), Some(0));
    assert!(!fresh.exists(), "a rejection leaves no output file");
    unsafe { fh_strip_free(r) };
    // ... and an existing output is left untouched.
    std::fs::write(&dst, b"keep").unwrap();
    let (rc, r, _) = strip_file(e, FH_C_FASTA, &late_src, &dst);
    assert_eq!(rc, FH_OK);
    assert_eq!(unsafe { fh_strip_status(r) }, FH_STRIP_REJECTED);
    assert_eq!(std::fs::read(&dst).unwrap(), b"keep");
    unsafe { fh_strip_free(r) };
    assert_no_temporaries(&dir);

    // Missing input: FH_E_IO, and the output is not touched.
    let (rc, r, msg) = strip_file(e, FH_C_AUTO, &dir.join("missing.fa"), &dst);
    assert_eq!(rc, FH_E_IO, "{msg}");
    assert!(r.is_null());
    assert_eq!(std::fs::read(&dst).unwrap(), b"keep");
    // A metadata container is refused before the output is truncated.
    let (rc, _, _) = strip_file(e, FH_C_METADATA_JSON, &src, &dst);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(std::fs::read(&dst).unwrap(), b"keep");
    // A directory input is refused and creates nothing.
    let (rc, _, msg) = strip_file(e, FH_C_AUTO, &dir, &fresh);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{msg}");
    assert!(!fresh.exists());
    // The output may not be the input: same path, and (Unix) a hard link and
    // a symbolic link to it. The input survives intact.
    let (rc, _, msg) = strip_file(e, FH_C_AUTO, &src, &src);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT, "{msg}");
    assert!(msg.contains("is the input file"), "{msg}");
    assert_eq!(std::fs::read(&src).unwrap(), FASTA);
    let hard = dir.join("hard.fa");
    std::fs::hard_link(&src, &hard).unwrap();
    let (rc, _, _) = strip_file(e, FH_C_AUTO, &src, &hard);
    assert_eq!(rc, FH_E_INVALID_ARGUMENT);
    assert_eq!(std::fs::read(&src).unwrap(), FASTA);
    #[cfg(unix)]
    {
        let soft = dir.join("soft.fa");
        std::os::unix::fs::symlink(&src, &soft).unwrap();
        let (rc, _, _) = strip_file(e, FH_C_AUTO, &soft, &src);
        assert_eq!(rc, FH_E_INVALID_ARGUMENT);
        let (rc, _, _) = strip_file(e, FH_C_AUTO, &src, &soft);
        assert_eq!(rc, FH_E_INVALID_ARGUMENT);
        assert_eq!(std::fs::read(&src).unwrap(), FASTA);
    }
    // A call error mid-stream on a non-regular output (written directly, as
    // the reference does): /dev/full fails with FH_E_IO.
    #[cfg(target_os = "linux")]
    {
        let (rc, r, _) = strip_file(e, FH_C_AUTO, &late_src, Path::new("/dev/full"));
        assert_eq!(rc, FH_E_IO);
        assert!(r.is_null());
    }
    assert_no_temporaries(&dir);
    // Empty and NUL-containing paths.
    let mut r = ptr::null_mut();
    assert_eq!(
        unsafe {
            fh_engine_strip_file(
                e,
                FH_C_AUTO,
                b"a\0b".as_ptr(),
                3,
                b"o".as_ptr(),
                1,
                &mut r,
                ptr::null_mut(),
            )
        },
        FH_E_INVALID_ARGUMENT
    );
    assert_eq!(
        unsafe {
            fh_engine_strip_file(
                e,
                FH_C_AUTO,
                b"a".as_ptr(),
                1,
                ptr::null(),
                0,
                &mut r,
                ptr::null_mut(),
            )
        },
        FH_E_INVALID_ARGUMENT
    );
    std::fs::remove_dir_all(&dir).unwrap();
    unsafe { fh_engine_free(e) };
}

/// Symbolic-link outputs are followed (the link is kept and its target
/// written, also when the link dangles); a long output name still gets a
/// temporary name within NAME_MAX; an unwritable directory falls back to an
/// in-place write of an existing output.
#[cfg(unix)]
#[test]
fn strip_file_links_long_names_and_readonly_directories() {
    use std::os::unix::fs::PermissionsExt;
    let e = engine();
    let dir = std::env::temp_dir().join(format!("fh-strip-links-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("in.fa");
    std::fs::write(&src, FASTA).unwrap();

    let target = dir.join("target.fa");
    std::fs::write(&target, b"old").unwrap();
    let link = dir.join("link.fa");
    std::os::unix::fs::symlink(&target, &link).unwrap();
    let (rc, r, msg) = strip_file(e, FH_C_AUTO, &src, &link);
    assert_eq!(rc, FH_OK, "{msg}");
    unsafe { fh_strip_free(r) };
    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(&target).unwrap(), b">s1\nACGT\n");

    // A dangling link: the target is created, the link kept.
    let missing = dir.join("created.fa");
    let dangling = dir.join("dangling.fa");
    std::os::unix::fs::symlink("created.fa", &dangling).unwrap();
    let (rc, r, msg) = strip_file(e, FH_C_AUTO, &src, &dangling);
    assert_eq!(rc, FH_OK, "{msg}");
    unsafe { fh_strip_free(r) };
    assert!(
        std::fs::symlink_metadata(&dangling)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(&missing).unwrap(), b">s1\nACGT\n");

    // A 250-character output name.
    let long = dir.join("n".repeat(247) + ".fa");
    let (rc, r, msg) = strip_file(e, FH_C_AUTO, &src, &long);
    assert_eq!(rc, FH_OK, "{msg}");
    unsafe { fh_strip_free(r) };
    assert_eq!(std::fs::read(&long).unwrap(), b">s1\nACGT\n");

    // An unwritable directory with a writable existing output: written in
    // place. (Skipped as root, which can write the directory anyway.)
    let locked = dir.join("locked");
    std::fs::create_dir(&locked).unwrap();
    let inside = locked.join("out.fa");
    std::fs::write(&inside, b"old").unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555)).unwrap();
    let probe = locked.join("probe");
    let root = std::fs::write(&probe, b"").is_ok();
    let _ = std::fs::remove_file(&probe);
    if !root {
        let (rc, r, msg) = strip_file(e, FH_C_AUTO, &src, &inside);
        assert_eq!(rc, FH_OK, "{msg}");
        unsafe { fh_strip_free(r) };
        assert_eq!(std::fs::read(&inside).unwrap(), b">s1\nACGT\n");
        // A new output there cannot be created at all.
        let (rc, _, _) = strip_file(e, FH_C_AUTO, &src, &locked.join("new.fa"));
        assert_eq!(rc, FH_E_IO);
    }
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_no_temporaries(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    unsafe { fh_engine_free(e) };
}

/// "Magic" links such as /proc/self/fd/N and /dev/fd/N for a pipe point at
/// no real path (`pipe:[NNN]`); they are written through as given, never
/// resolved (review of #242, round 3).
#[cfg(target_os = "linux")]
#[test]
fn strip_file_writes_through_pipe_fd_links() {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::process::{Command, Stdio};
    let e = engine();
    let dir = std::env::temp_dir().join(format!("fh-strip-pipe-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let src = dir.join("in.fa");
    std::fs::write(&src, FASTA).unwrap();
    for prefix in ["/proc/self/fd", "/dev/fd"] {
        let mut child = Command::new("cat")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let stdin = child.stdin.take().unwrap();
        let link = PathBuf::from(format!("{prefix}/{}", stdin.as_raw_fd()));
        let (rc, r, msg) = strip_file(e, FH_C_AUTO, &src, &link);
        assert_eq!(rc, FH_OK, "{prefix}: {msg}");
        assert_eq!(unsafe { fh_strip_status(r) }, FH_STRIP_STRIPPED);
        unsafe { fh_strip_free(r) };
        drop(stdin);
        let mut out = Vec::new();
        child.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        child.wait().unwrap();
        assert_eq!(out, b">s1\nACGT\n", "{prefix}");
    }
    assert_no_temporaries(&dir);
    std::fs::remove_dir_all(&dir).unwrap();
    unsafe { fh_engine_free(e) };
}

// ------------------------------------------------------------ manifest parity

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn resolve(rel: &str) -> Option<PathBuf> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())?
        .to_path_buf();
    let p = match rel.strip_prefix("{REPO}/") {
        Some(r) => repo.join(r),
        None => {
            let (dir, rest) = rel.strip_prefix("{CORP}/")?.split_once('/')?;
            let env = match dir {
                "spec-34bbe21a" => "FH_SPEC_34BBE21A",
                "spec-v060" => "FH_SPEC_V060",
                _ => return None,
            };
            PathBuf::from(std::env::var_os(env)?).join(rest)
        }
    };
    p.exists().then_some(p)
}

fn container_for(kind: &str) -> (i32, Container) {
    match kind {
        "gfa" => (FH_C_GFA, Container::Gfa),
        "gff3" => (FH_C_GFF3, Container::Gff3),
        _ => (FH_C_FASTA, Container::Fasta),
    }
}

/// Every #231 manifest entry through the exported symbols, in memory and
/// path to path: success entries must reproduce the manifest's output digest
/// (and the Rust API's counters); error entries must be FH_STRIP_REJECTED
/// with the Rust API's code and, path to path, leave no output.
#[test]
fn manifest_parity_through_the_abi() {
    let manifest: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../fair-bioheaders-tools/tests/corpus/strip-parity.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let entries = manifest["entries"].as_array().unwrap();
    let e = engine();
    let safe = Engine::new().unwrap();
    let scratch = std::env::temp_dir().join(format!("fh-strip-parity-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let (mut ran, mut skipped, mut failures) = (0usize, 0usize, Vec::new());
    for entry in entries {
        let rel = entry["file"].as_str().unwrap();
        let Some(path) = resolve(rel) else {
            if std::env::var("CI").is_ok()
                || std::env::var("FH_ALLOW_MISSING_CORPUS").as_deref() != Ok("1")
            {
                panic!("unresolvable {rel}: set FH_SPEC_34BBE21A/FH_SPEC_V060");
            }
            skipped += 1;
            continue;
        };
        ran += 1;
        let bytes = std::fs::read(&path).unwrap();
        let (c, container) = container_for(entry["kind"].as_str().unwrap());
        let r = strip(e, c, &bytes);
        let status = unsafe { fh_strip_status(r) };
        match (
            entry.get("output_sha256").and_then(|v| v.as_str()),
            safe.strip_bytes(container, &bytes),
        ) {
            (Some(want), Ok((_, summary))) => {
                let out = payload(r).unwrap_or_default();
                if status != FH_STRIP_STRIPPED || sha256_hex(&out) != want {
                    failures.push(format!("{rel}: output digest differs through the ABI"));
                } else if count(r, FH_STRIP_HEADER_LINES) != Some(summary.header_lines)
                    || count(r, FH_STRIP_HEADER_BYTES) != Some(summary.header_bytes)
                    || count(r, FH_STRIP_PAYLOAD_BYTES) != Some(summary.payload_bytes)
                {
                    failures.push(format!("{rel}: counters differ from the Rust API"));
                }
            }
            (None, Err(StripError::Framing { diagnostic, .. })) => {
                if status != FH_STRIP_REJECTED || diag_code(r).as_deref() != Some(diagnostic.code) {
                    failures.push(format!("{rel}: rejection differs through the ABI"));
                }
            }
            (want, got) => failures.push(format!("{rel}: manifest {want:?} vs Rust API {got:?}")),
        }
        unsafe { fh_strip_free(r) };
        // The same entry path to path: the output file's digest must be the
        // manifest's; a rejection must leave no output.
        let out = scratch.join(format!("out-{ran}"));
        let (rc, r, msg) = strip_file(e, c, &path, &out);
        if rc != FH_OK {
            failures.push(format!("{rel}: strip_file rc {rc}: {msg}"));
            continue;
        }
        match entry.get("output_sha256").and_then(|v| v.as_str()) {
            Some(want) => {
                let written = std::fs::read(&out).unwrap_or_default();
                if unsafe { fh_strip_status(r) } != FH_STRIP_STRIPPED
                    || sha256_hex(&written) != want
                    || count(r, FH_STRIP_PAYLOAD_BYTES) != Some(written.len() as u64)
                {
                    failures.push(format!(
                        "{rel}: strip_file output differs from the manifest"
                    ));
                }
            }
            None => {
                if unsafe { fh_strip_status(r) } != FH_STRIP_REJECTED
                    || count(r, FH_STRIP_WRITTEN_BYTES) != Some(0)
                    || out.exists()
                {
                    failures.push(format!("{rel}: strip_file rejection differs"));
                }
            }
        }
        let _ = std::fs::remove_file(&out);
        unsafe { fh_strip_free(r) };
    }
    unsafe { fh_engine_free(e) };
    assert_no_temporaries(&scratch);
    std::fs::remove_dir_all(&scratch).unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    let expected = manifest["count"].as_u64().unwrap() as usize;
    assert_eq!(entries.len(), expected);
    assert_eq!(expected, 577, "the #231 manifest pins 577 entries");
    if skipped == 0 {
        assert_eq!(ran, expected, "ran {ran} of {expected}");
    } else {
        assert_eq!(ran + skipped, expected);
    }
    eprintln!("strip ABI parity: {ran} entries, {skipped} skipped");
}
