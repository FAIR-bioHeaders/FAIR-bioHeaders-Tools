// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The shared file-safety cases (`tests/data/file-safety/`, its README says
//! how a case is read): reading, setting up and checking one. Used by
//! `tests/file_safety.rs` and, for the race cases, by the engine's own
//! `src/migrate/file_tests.rs`; it knows nothing of the engine's API.

use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

const CASES: &str = include_str!("../data/file-safety/cases.json");
const EXPECTED_FAIL: &str = include_str!("../data/file-safety/expected-fail.json");

/// What a call did: a result class and, for `same-file`, the roles named.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub result: String,
    pub roles: BTreeSet<String>,
}

impl Outcome {
    pub fn new(result: impl Into<String>) -> Outcome {
        Outcome {
            result: result.into(),
            roles: BTreeSet::new(),
        }
    }
}

/// Every case, also those for other platforms.
pub fn all() -> Vec<Json> {
    let all: Json = serde_json::from_str(CASES).unwrap();
    all["cases"].as_array().unwrap().clone()
}

/// The cases in the half `race` that hold on this platform.
pub fn applicable(race: bool) -> Vec<Json> {
    let chosen: Vec<Json> = all()
        .into_iter()
        .filter(|c| has_tag(c, "race") == race && tags(c).all(tag_holds))
        .collect();
    assert!(!chosen.is_empty() || cfg!(not(unix)));
    chosen
}

pub fn text<'a>(value: &'a Json, key: &str) -> &'a str {
    value[key]
        .as_str()
        .unwrap_or_else(|| panic!("no text {key} in {value}"))
}

fn tags(case: &Json) -> impl Iterator<Item = &str> {
    case["tags"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t.as_str().unwrap())
}

pub fn has_tag(case: &Json, tag: &str) -> bool {
    tags(case).any(|t| t == tag)
}

pub fn tag_holds(tag: &str) -> bool {
    match tag {
        "unix" => cfg!(unix),
        "linux" => cfg!(target_os = "linux"),
        "macos" => cfg!(target_os = "macos"),
        "windows" | "windows-surrogate" => cfg!(windows),
        "non-utf8" => cfg!(target_os = "linux"),
        "needs-symlink-privilege" => can_link(),
        "root-skips" => !writes_into_read_only_directories(),
        // In `expected-fail.json` only.
        "root" => cfg!(unix) && writes_into_read_only_directories(),
        // `race` chooses the half; the engine runs every Unicode case.
        "race" | "unicode-version-sensitive" => true,
        other => panic!("unknown tag {other}"),
    }
}

fn can_link() -> bool {
    let dir = Scratch::new("can-link");
    let made = symlink(Path::new("target"), &dir.0.join("link"));
    // Only a Windows user may lack the privilege; CI's has it, so no case is
    // left out there unnoticed.
    assert!(made.is_ok() || std::env::var_os("CI").is_none(), "{made:?}");
    made.is_ok()
}

/// Whether permission bits do not hold for this user (root).
fn writes_into_read_only_directories() -> bool {
    let dir = Scratch::new("is-root");
    let inside = dir.0.join("ro");
    std::fs::create_dir(&inside).unwrap();
    set_mode(&inside, 0o555);
    std::fs::write(inside.join("file"), b"").is_ok()
}

/// A new directory, deleted when dropped.
pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Scratch {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        // The canonical path: macOS's temporary directory is behind a link.
        let base = std::env::temp_dir().canonicalize().unwrap();
        // Windows' canonical path begins with `\\?\`, and joined to such a
        // path a name loses its `..` and its separator at the end.
        #[cfg(windows)]
        let base = match base.to_str().unwrap().strip_prefix(r"\\?\") {
            Some(plain) => match plain.strip_prefix(r"UNC\") {
                Some(share) => PathBuf::from(format!(r"\\{share}")),
                None => PathBuf::from(plain),
            },
            None => base,
        };
        let dir = base.join(format!("fh-safety-{}-{n}-{name}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        Scratch(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        for (path, entry) in tree(&self.0) {
            if entry.kind == "dir" {
                set_mode(&path, 0o755);
            }
            #[cfg(windows)]
            if entry.kind == "file" {
                let mut p = std::fs::metadata(&path).unwrap().permissions();
                #[allow(clippy::permissions_set_readonly_false)] // Windows only
                p.set_readonly(false);
                let _ = std::fs::set_permissions(&path, p);
            }
        }
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A name of the schema as this platform's path, under `dir` unless it is
/// absolute. Joined as written: `..` stays.
pub fn path(dir: &Path, name: &Json) -> PathBuf {
    if let Some(absolute) = name["absolute"].as_str() {
        return PathBuf::from(absolute);
    }
    dir.join(os_name(name))
}

fn os_name(name: &Json) -> OsString {
    if let Some(name) = name.as_str().or(name["absolute"].as_str()) {
        return name.into();
    }
    #[cfg(unix)]
    if let Some(hex) = name["bytes_hex"].as_str() {
        let bytes = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
            .collect();
        return std::os::unix::ffi::OsStringExt::from_vec(bytes);
    }
    #[cfg(windows)]
    if let Some(hex) = name["utf16_hex"].as_str() {
        let units: Vec<u16> = (0..hex.len())
            .step_by(4)
            .map(|i| u16::from_str_radix(&hex[i..i + 4], 16).unwrap())
            .collect();
        return std::os::windows::ffi::OsStringExt::from_wide(&units);
    }
    panic!("a name this platform cannot have: {name}")
}

#[cfg(unix)]
pub fn symlink(to: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(to, at)
}

#[cfg(windows)]
pub fn symlink(to: &Path, at: &Path) -> std::io::Result<()> {
    let target = at.parent().unwrap().join(to);
    if target.is_dir() {
        std::os::windows::fs::symlink_dir(to, at)
    } else {
        std::os::windows::fs::symlink_file(to, at)
    }
}

/// A link's text. The cases write `/`; Windows follows only `\\` in one.
fn link_text(name: &Json) -> OsString {
    match name.as_str() {
        Some(text) if cfg!(windows) => text.replace('/', "\\").into(),
        _ => os_name(name),
    }
}

fn set_mode(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
        let got = std::fs::metadata(path).unwrap().permissions().mode() & 0o7777;
        assert_eq!(got, mode, "the file system did not keep the mode");
    }
    #[cfg(not(unix))]
    let _ = (path, mode);
}

fn mode_of(step: &Json) -> Option<u32> {
    let mode = step["mode"].as_str()?;
    Some(u32::from_str_radix(mode.strip_prefix("0o").unwrap(), 8).unwrap())
}

/// Build the case's files under `dir`.
pub fn set_up(dir: &Path, case: &Json) {
    for step in case["setup"].as_array().unwrap() {
        let at = path(dir, &step["path"]);
        match text(step, "op") {
            "dir" => std::fs::create_dir(&at).unwrap(),
            "file" => std::fs::write(&at, text(step, "bytes")).unwrap(),
            "symlink" => symlink(Path::new(&link_text(&step["to"])), &at).unwrap(),
            "hardlink" => std::fs::hard_link(path(dir, &step["to"]), &at).unwrap(),
            "fifo" => {
                let made = std::process::Command::new("mkfifo").arg(&at).status();
                assert!(made.unwrap().success(), "mkfifo");
            }
            "device" => symlink(Path::new("/dev/null"), &at).unwrap(),
            "chmod" => {}
            "readonly-attr" => {
                let mut p = std::fs::metadata(&at).unwrap().permissions();
                p.set_readonly(true);
                std::fs::set_permissions(&at, p).unwrap();
            }
            other => panic!("unknown step {other}"),
        }
        if let Some(mode) = mode_of(step) {
            set_mode(&at, mode);
        }
    }
}

/// One entry of the scratch directory, its links not followed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub kind: &'static str,
    /// Permission bits, with set-user-ID, set-group-ID and sticky.
    pub mode: u32,
    /// A file's bytes.
    pub bytes: Vec<u8>,
    /// A link's text.
    pub link: Option<PathBuf>,
}

fn entry(path: &Path) -> Option<Entry> {
    let m = std::fs::symlink_metadata(path).ok()?;
    #[cfg(unix)]
    let mode = std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o7777;
    #[cfg(not(unix))]
    let mode = u32::from(m.permissions().readonly());
    let (kind, bytes, link) = if m.is_symlink() {
        ("link", Vec::new(), std::fs::read_link(path).ok())
    } else if m.is_dir() {
        ("dir", Vec::new(), None)
    } else if m.is_file() {
        ("file", std::fs::read(path).unwrap_or_default(), None)
    } else {
        ("other", Vec::new(), None)
    };
    Some(Entry {
        kind,
        mode,
        bytes,
        link,
    })
}

/// Everything under `dir`.
pub fn tree(dir: &Path) -> BTreeMap<PathBuf, Entry> {
    let mut out = BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(at) = todo.pop() {
        for item in std::fs::read_dir(&at).into_iter().flatten() {
            let path = item.unwrap().path();
            if let Some(found) = entry(&path) {
                if found.kind == "dir" {
                    todo.push(path.clone());
                }
                out.insert(path, found);
            }
        }
    }
    out
}

/// Any temporary file, also one whose name is not in the form of FS-5.
fn strays(tree: &BTreeMap<PathBuf, Entry>) -> Vec<&PathBuf> {
    tree.keys()
        .filter(|p| {
            let name = p.file_name().unwrap().to_string_lossy();
            name.starts_with('.') && (name.contains(".fhmigrate") || name.contains(".fhstrip"))
        })
        .collect()
}

/// How a run differs from what the case expects. `written` says whether a
/// file's bytes are what a call that writes `wanted` leaves (a combined file
/// has a header before them), `streamed` what a FIFO's reader got.
pub fn differences(
    dir: &Path,
    case: &Json,
    before: &BTreeMap<PathBuf, Entry>,
    outcome: &Outcome,
    streamed: Option<&[u8]>,
    written: &dyn Fn(&[u8], &[u8]) -> bool,
) -> Vec<String> {
    let mut out = Vec::new();
    let expect = &case["expect"];
    if outcome.result != text(expect, "result") {
        out.push(format!(
            "result {}, expected {}",
            outcome.result,
            text(expect, "result")
        ));
    }
    if let Some(roles) = expect["roles"].as_array() {
        let roles: BTreeSet<String> = roles
            .iter()
            .map(|r| r.as_str().unwrap().to_owned())
            .collect();
        if outcome.roles != roles {
            out.push(format!("roles {:?}, expected {roles:?}", outcome.roles));
        }
    }
    let after = tree(dir);
    for stray in strays(&after) {
        out.push(format!("temporary file left: {}", stray.display()));
    }
    let target = case["call"].get("target");
    for check in expect["fs"].as_array().into_iter().flatten() {
        let at = path(dir, &check["path"]);
        let now = entry(&at);
        let mut bad = |what: String| out.push(format!("{}: {what}", at.display()));
        if check["unchanged"] == true && (now.is_none() || now.as_ref() != before.get(&at)) {
            bad(format!("changed: {:?} -> {now:?}", before.get(&at)));
        }
        if let Some(exists) = check["exists"].as_bool() {
            if now.is_some() != exists {
                bad(format!("exists: {}, expected {exists}", now.is_some()));
            }
        }
        let Some(now) = now else {
            if ["bytes", "mode", "is_link", "link_to"]
                .iter()
                .any(|k| check.get(k).is_some())
            {
                bad("does not exist".into());
            }
            continue;
        };
        if let Some(bytes) = check["bytes"].as_str() {
            let got = match now.kind {
                "other" => streamed.unwrap_or_default().to_vec(),
                _ => std::fs::read(&at).unwrap_or_default(),
            };
            let by_call = target.is_some() && text(&case["call"], "bytes") == bytes;
            let same = got == bytes.as_bytes() || (by_call && written(&got, bytes.as_bytes()));
            if !same {
                bad(format!("holds {:?}", String::from_utf8_lossy(&got)));
            }
        }
        if let Some(mode) = mode_of(check) {
            if now.mode != mode {
                bad(format!("mode {:#o}, expected {mode:#o}", now.mode));
            }
        }
        if let Some(link) = check["is_link"].as_bool() {
            if (now.kind == "link") != link {
                bad(format!("is a {}", now.kind));
            }
        }
        if let Some(to) = check.get("link_to") {
            if now.link.as_deref() != Some(Path::new(&link_text(to))) {
                bad(format!("links to {:?}", now.link));
            }
        }
    }
    out
}

/// What failed in one half, held against `expected-fail.json`: a failure it
/// does not list, or an entry that no longer fails, fails the run. `ran` is
/// every (case, writer) that ran.
pub fn judge(ran: &BTreeMap<(String, &'static str), Vec<String>>) {
    let listed: Json = serde_json::from_str(EXPECTED_FAIL).unwrap();
    let mut listed: BTreeSet<(String, String)> = listed["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|e| e["on"].as_str().is_none_or(tag_holds))
        .map(|e| (text(e, "case").to_owned(), text(e, "writer").to_owned()))
        .collect();
    let mut wrong = Vec::new();
    for ((case, writer), differences) in ran {
        let expected = listed.remove(&(case.clone(), (*writer).to_owned()));
        match (differences.is_empty(), expected) {
            (true, true) => wrong.push(format!(
                "{case} ({writer}) passes now: remove it from expected-fail.json"
            )),
            (false, false) => {
                wrong.push(format!(
                    "{case} ({writer}):\n    {}",
                    differences.join("\n    ")
                ));
            }
            _ => {}
        }
    }
    assert!(wrong.is_empty(), "\n{}", wrong.join("\n"));
}
