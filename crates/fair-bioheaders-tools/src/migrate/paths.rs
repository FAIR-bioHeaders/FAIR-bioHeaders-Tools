// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! The named paths of one call and their checks, and the atomic output
//! file (specs/020 contracts/migrate.md M1, M10.6, M13.1).

use super::{MigrateError, UsageCode};
use crate::engine::EngineError;
use std::ffi::OsString;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

/// The named paths of one call (M1).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MigratePaths {
    /// Always a path. Standard input is spooled by the host to a temporary
    /// file first.
    pub input: PathBuf,
    /// `None` only with `check_only`. Standard output is not a path: the
    /// host uses the stream form for it (M13.3).
    pub output: Option<PathBuf>,
    /// For the same-file check only; the engine never opens it.
    pub report: Option<PathBuf>,
    /// For the same-file check only; the engine never opens them.
    pub ledgers: Vec<PathBuf>,
    /// For the same-file check only; the engine never opens it.
    pub patch: Option<PathBuf>,
}

impl MigratePaths {
    /// The paths of a call that reads `input`.
    pub fn new(input: impl Into<PathBuf>) -> MigratePaths {
        MigratePaths {
            input: input.into(),
            output: None,
            report: None,
            ledgers: Vec::new(),
            patch: None,
        }
    }

    fn named(&self) -> Vec<(Role, &Path)> {
        let mut out = vec![(Role::Input, self.input.as_path())];
        if let Some(p) = &self.output {
            out.push((Role::Output, p));
        }
        if let Some(p) = &self.report {
            out.push((Role::Report, p));
        }
        for (i, p) in self.ledgers.iter().enumerate() {
            out.push((Role::Ledger(i + 1), p));
        }
        if let Some(p) = &self.patch {
            out.push((Role::Patch, p));
        }
        out
    }
}

/// The role of a named path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Input,
    Output,
    Report,
    /// 1-based.
    Ledger(usize),
    Patch,
}

impl Role {
    /// The output, the report and each ledger are written: they must be
    /// regular files or new paths.
    fn written(self) -> bool {
        matches!(self, Role::Output | Role::Report | Role::Ledger(_))
    }
}

impl std::fmt::Display for Role {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Role::Input => f.write_str("the input"),
            Role::Output => f.write_str("the output (-o)"),
            Role::Report => f.write_str("--report"),
            Role::Ledger(n) => write!(f, "--ledger #{n}"),
            Role::Patch => f.write_str("--patch"),
        }
    }
}

/// A file's identity: device and inode on Unix; elsewhere the canonical
/// path (see the module's gap note in tasks.md: the Windows volume serial
/// number and file index are not reachable from stable `std`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Identity {
    #[cfg(unix)]
    Inode(u64, u64),
    #[cfg(not(unix))]
    Canonical(PathBuf),
}

fn identity(path: &Path) -> Option<Identity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = std::fs::metadata(path).ok()?;
        Some(Identity::Inode(m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        std::fs::canonicalize(path).ok().map(Identity::Canonical)
    }
}

/// The identity of an opened file, compared with [`identity`] of the path
/// it was opened from (M13.1: the engine checks again with the open
/// handles). `None` where no identity is reachable (non-Unix hosts).
pub(crate) fn opened_identity(file: &File) -> Option<Identity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata().ok()?;
        Some(Identity::Inode(m.dev(), m.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = file;
        None
    }
}

/// [`identity`] of a path where the open-handle check applies (Unix).
pub(crate) fn path_identity(path: &Path) -> Option<Identity> {
    if cfg!(unix) { identity(path) } else { None }
}

/// The most symbolic links followed in a row (as Linux's `MAXSYMLINKS`).
const MAX_LINKS: usize = 40;

/// `path` with its final component's symbolic links resolved, even a
/// dangling one (it names the file that writing would create). More than
/// [`MAX_LINKS`] links in a row (a loop) is an I/O error.
fn resolve_final(path: &Path) -> Result<PathBuf, MigrateError> {
    let mut at = path.to_path_buf();
    for _ in 0..=MAX_LINKS {
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => match std::fs::read_link(&at) {
                Ok(target) if target.is_absolute() => at = target,
                Ok(target) => {
                    at = at
                        .parent()
                        .map_or_else(|| target.clone(), |p| p.join(&target));
                }
                Err(_) => return Ok(at),
            },
            _ => return Ok(at),
        }
    }
    Err(io(
        path,
        &std::io::Error::other(format!(
            "more than {MAX_LINKS} symbolic links in a row (a link loop)"
        )),
    ))
}

/// Whether `path` itself, before any link in its final component is followed,
/// is an entry for an open descriptor. The directory is compared after its
/// links are resolved, so every spelling counts: a relative path, a linked
/// directory, `/dev//fd/N`, `/proc/PID/fd/N`.
fn descriptor_entry(path: &Path) -> bool {
    if crate::strip::descriptor_number(path).is_some() {
        return true;
    }
    if !cfg!(unix) {
        return false;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    // As `descriptor_number`: ASCII digits, at most `u32::MAX`.
    let number = name.bytes().all(|b| b.is_ascii_digit()) && name.parse::<u32>().is_ok();
    if !number && !matches!(name, "stdin" | "stdout" | "stderr") {
        return false;
    }
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    let Ok(parent) = std::fs::canonicalize(parent) else {
        return false;
    };
    if number {
        parent == Path::new("/dev/fd") || (parent.starts_with("/proc") && parent.ends_with("fd"))
    } else {
        parent == Path::new("/dev")
    }
}

/// Whether `path`, whose links end at `resolved`, names an open descriptor
/// (`/dev/stdout`, `/dev/fd/N`, `/proc/self/fd/N`), itself or through a link.
/// A written role never does, whatever is behind the descriptor (FS-3 of
/// specs/021 contracts/host-file-safety.md): a file would be replaced under
/// the process that has it open, and a pipe has a link text (`pipe:[N]`)
/// that names no file and so looks like a new path.
fn names_descriptor(path: &Path, resolved: &Path) -> bool {
    let mut at = path.to_path_buf();
    for _ in 0..=MAX_LINKS {
        if descriptor_entry(&at) {
            return true;
        }
        let Ok(target) = std::fs::read_link(&at) else {
            break;
        };
        at = at
            .parent()
            .map_or_else(|| target.clone(), |p| p.join(&target));
    }
    // Any other link the kernel follows although its text names nothing
    // (`/proc/PID/fd/N` of a pipe).
    std::fs::metadata(path).is_ok() && std::fs::symlink_metadata(resolved).is_err()
}

/// How a named path compares with another.
struct Named {
    role: Role,
    resolved: PathBuf,
    /// The file's identity when it exists.
    exists: Option<Identity>,
    /// For a new path: its parent directory's identity and its NFC,
    /// case-folded name (the name as given when it is not Unicode).
    new: Option<(Option<Identity>, OsString)>,
}

/// A new path's name for comparison (M13.1): NFC, then case folded. Rust's
/// `std` has no full Unicode case folding; upper-casing first, then
/// lower-casing, folds the cases that differ from simple lower-casing
/// (`ß` and `SS`, a final sigma), and NFC again keeps a composed form. A
/// name that is not Unicode (Unix bytes that are not UTF-8, unpaired
/// surrogates on Windows) has each Unicode run folded so, and its invalid
/// parts kept exactly: `OUT\xff.fa` and `out\xff.fa` are one name, while
/// replacing the invalid parts would make distinct names equal
/// (`out\xff.fa`, `out\xfe.fa`). A name that is not Unicode stays so after
/// folding, so it never equals one that is.
fn fold(name: &std::ffi::OsStr) -> OsString {
    if let Some(text) = name.to_str() {
        return OsString::from(fold_text(text));
    }
    fold_invalid(name)
}

fn fold_text(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    let nfc: String = text.nfc().collect();
    nfc.to_uppercase().to_lowercase().nfc().collect()
}

#[cfg(unix)]
fn fold_invalid(name: &std::ffi::OsStr) -> OsString {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};
    let mut out = Vec::with_capacity(name.len());
    for chunk in name.as_bytes().utf8_chunks() {
        out.extend_from_slice(fold_text(chunk.valid()).as_bytes());
        out.extend_from_slice(chunk.invalid());
    }
    OsString::from_vec(out)
}

#[cfg(windows)]
fn fold_invalid(name: &std::ffi::OsStr) -> OsString {
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    let mut out: Vec<u16> = Vec::new();
    let mut run = String::new();
    for unit in char::decode_utf16(name.encode_wide()) {
        match unit {
            Ok(c) => run.push(c),
            Err(e) => {
                out.extend(fold_text(&run).encode_utf16());
                run.clear();
                out.push(e.unpaired_surrogate());
            }
        }
    }
    out.extend(fold_text(&run).encode_utf16());
    OsString::from_wide(&out)
}

#[cfg(not(any(unix, windows)))]
fn fold_invalid(name: &std::ffi::OsStr) -> OsString {
    name.to_os_string()
}

fn named(role: Role, path: &Path) -> Result<Named, MigrateError> {
    let resolved = resolve_final(path)?;
    let exists = identity(&resolved);
    let new = if exists.is_none() {
        let parent = match resolved.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let name = resolved.file_name().map(fold).unwrap_or_default();
        Some((identity(&parent), name))
    } else {
        None
    };
    Ok(Named {
        role,
        resolved,
        exists,
        new,
    })
}

fn same(a: &Named, b: &Named) -> bool {
    match (&a.exists, &b.exists, &a.new, &b.new) {
        (Some(x), Some(y), _, _) => x == y,
        (None, None, Some((Some(pa), na)), Some((Some(pb), nb))) => pa == pb && na == nb,
        (None, None, _, _) => a.resolved.as_os_str() == b.resolved.as_os_str(),
        _ => false,
    }
}

/// Refuse named paths that are the same file (`same-file`), and output,
/// ledger or report targets that are not regular files or new paths
/// (`bad-options`). Hosts call this before anything else and again before
/// each later commit (M13.1). A link loop is an I/O error. Runs under the
/// engine's panic guard (M13.1).
pub fn check_paths(paths: &MigratePaths) -> Result<(), MigrateError> {
    crate::engine::guard(|| check_paths_unguarded(paths).map(|_| ()))
}

/// [`check_paths`], returning the input's identity as it saw it (Unix
/// only: elsewhere an opened file has no comparable identity), for the
/// file layer to compare with the file it opens.
pub(crate) fn check_paths_identity(paths: &MigratePaths) -> Result<Option<Identity>, MigrateError> {
    crate::engine::guard(|| check_paths_unguarded(paths))
}

fn check_paths_unguarded(paths: &MigratePaths) -> Result<Option<Identity>, MigrateError> {
    let all: Vec<Named> = paths
        .named()
        .into_iter()
        .map(|(role, path)| named(role, path))
        .collect::<Result<_, _>>()?;
    // Kinds: the output, the report and each ledger are regular files or
    // new paths (a directory, FIFO, device or descriptor path is refused).
    for (n, (_, path)) in all.iter().zip(paths.named()) {
        if !n.role.written() {
            continue;
        }
        if names_descriptor(path, &n.resolved) {
            return Err(MigrateError::usage(
                UsageCode::BadOptions,
                None,
                format!(
                    "{} ({}) is an open descriptor: it must be a regular file or a new path",
                    n.role,
                    path.display()
                ),
            ));
        }
        if n.exists.is_some() {
            let regular = std::fs::metadata(&n.resolved).is_ok_and(|m| m.is_file());
            if !regular {
                return Err(MigrateError::usage(
                    UsageCode::BadOptions,
                    None,
                    format!(
                        "{} ({}) is not a regular file: it must be a regular file or a new path",
                        n.role,
                        n.resolved.display()
                    ),
                ));
            }
        }
    }
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            if same(a, b) {
                return Err(MigrateError::usage(
                    UsageCode::SameFile,
                    None,
                    format!(
                        "{} and {} are the same file ({}): give each a different path; migrate never \
                         replaces its input",
                        a.role,
                        b.role,
                        b.resolved.display()
                    ),
                ));
            }
        }
    }
    let input = all
        .iter()
        .find(|n| n.role == Role::Input)
        .and_then(|n| n.exists.clone());
    Ok(if cfg!(unix) { input } else { None })
}

/// A file written beside its target and renamed into place (M10.6). Dropped
/// without [`AtomicOutput::commit`], its temporary file is deleted.
///
/// A process killed outright (`SIGKILL`, an abort, a power loss) runs no
/// destructor: its `.NAME.fhmigrate-XXXXXX` file stays beside the target,
/// and the target is untouched. The name makes such files easy to find and
/// delete; nothing reads them. A host that handles `SIGINT` should let the
/// value drop (unwind) before it exits.
///
/// On Windows the rename over the target fails while another process has
/// the target open without delete sharing, and when the target is
/// read-only (its read-only attribute is not cleared: replacing a file its
/// owner marked read-only is refused, not forced); either is an I/O error,
/// and the target is left as it was.
#[derive(Debug)]
pub struct AtomicOutput {
    temporary: PathBuf,
    target: PathBuf,
    /// `None` once a write has failed.
    file: Option<File>,
}

fn write_failed() -> MigrateError {
    MigrateError::engine(EngineError::State {
        message: "an earlier write to the output failed: it is incomplete and replaces nothing"
            .into(),
    })
}

fn io(path: &Path, error: &std::io::Error) -> MigrateError {
    MigrateError::engine(EngineError::io_at(path, error))
}

/// Six characters for a temporary name, from the standard library's
/// randomly seeded hasher (no clock, no extra dependency).
fn random_suffix(attempt: u32) -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(attempt);
    hasher.write_u32(std::process::id());
    let mut n = hasher.finish();
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    (0..6)
        .map(|_| {
            let c = ALPHABET[(n % 36) as usize] as char;
            n /= 36;
            c
        })
        .collect()
}

/// NAME of a temporary file: the target's name, cut to at most 64 characters
/// and 128 bytes, so that the whole stays within `NAME_MAX` (255 bytes).
fn cut(name: &std::ffi::OsStr) -> OsString {
    let text = name.to_string_lossy();
    if name.len() <= 128 && text.chars().count() <= 64 {
        return name.to_os_string();
    }
    let mut end = 0;
    for (at, c) in text.char_indices().take(64) {
        if at + c.len_utf8() > 128 {
            break;
        }
        end = at + c.len_utf8();
    }
    OsString::from(&text[..end])
}

impl AtomicOutput {
    /// Resolve symbolic links in `target`, then create
    /// `.NAME.fhmigrate-XXXXXX` beside it (NAME the target's name, cut to 64
    /// characters and 128 bytes) with exclusive create (and the
    /// target's permission bits when it exists). A target that exists and
    /// is not a regular file is `bad-options`; a temporary file that cannot
    /// be created is an I/O error, and nothing is touched.
    pub fn create(target: &Path) -> Result<AtomicOutput, MigrateError> {
        crate::engine::guard(|| AtomicOutput::create_unguarded(target))
    }

    fn create_unguarded(target: &Path) -> Result<AtomicOutput, MigrateError> {
        let resolved = resolve_final(target)?;
        let existing = std::fs::metadata(&resolved).ok();
        if existing.as_ref().is_some_and(|m| !m.is_file()) || names_descriptor(target, &resolved) {
            return Err(MigrateError::usage(
                UsageCode::BadOptions,
                None,
                format!("the output {} is not a regular file", target.display()),
            ));
        }
        let Some(name) = resolved.file_name() else {
            return Err(MigrateError::usage(
                UsageCode::BadOptions,
                None,
                format!("the output {} names no file", resolved.display()),
            ));
        };
        let directory = match resolved.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let mut last_error = None;
        for attempt in 0..16 {
            let mut temporary_name = OsString::from(".");
            temporary_name.push(cut(name));
            temporary_name.push(".fhmigrate-");
            temporary_name.push(random_suffix(attempt));
            let temporary = directory.join(temporary_name);
            match OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temporary)
            {
                Ok(file) => {
                    if let Some(m) = &existing {
                        if let Err(e) = copy_permissions(&file, m) {
                            let _ = std::fs::remove_file(&temporary);
                            return Err(io(&temporary, &e));
                        }
                    }
                    return Ok(AtomicOutput {
                        temporary,
                        target: resolved,
                        file: Some(file),
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_error = Some((temporary, e))
                }
                Err(e) => return Err(io(&temporary, &e)),
            }
        }
        let (path, e) = last_error.expect("sixteen attempts");
        Err(io(&path, &e))
    }

    /// The temporary file's path (beside the target).
    #[cfg(test)]
    pub(crate) fn temporary_path(&self) -> &Path {
        &self.temporary
    }

    /// Append `bytes` to the temporary file. A write that fails may have
    /// written a part: every later write and the commit are then a state
    /// error, so an incomplete file never replaces the target. Runs under
    /// the engine's panic guard (M13.1).
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<(), MigrateError> {
        crate::engine::guard(|| {
            // Kept only when the write succeeds.
            let mut file = self.file.take().ok_or_else(write_failed)?;
            file.write_all(bytes).map_err(|e| io(&self.temporary, &e))?;
            self.file = Some(file);
            Ok(())
        })
    }

    /// Flush and sync the file, rename it over the target, then sync the
    /// directory (Unix). On a failure the temporary file is deleted and the
    /// target is left as it was. Runs under the engine's panic guard
    /// (M13.1).
    pub fn commit(self) -> Result<(), MigrateError> {
        crate::engine::guard(|| self.commit_unguarded())
    }

    fn commit_unguarded(mut self) -> Result<(), MigrateError> {
        let file = self.file.take().ok_or_else(write_failed)?;
        let result = (|| {
            let mut file = file;
            file.flush().map_err(|e| io(&self.temporary, &e))?;
            file.sync_all().map_err(|e| io(&self.temporary, &e))?;
            drop(file);
            std::fs::rename(&self.temporary, &self.target).map_err(|e| io(&self.target, &e))
        })();
        if let Err(e) = result {
            let _ = std::fs::remove_file(&self.temporary);
            // Already removed: nothing left for `Drop`.
            self.temporary = PathBuf::new();
            return Err(e);
        }
        self.temporary = PathBuf::new();
        #[cfg(unix)]
        if let Some(directory) = self.target.parent() {
            let directory = if directory.as_os_str().is_empty() {
                Path::new(".")
            } else {
                directory
            };
            // The rename is done and the target is the new file: a
            // directory that cannot be opened or synced (some file systems
            // refuse `fsync` on a directory) only weakens durability over a
            // power loss, so it is not an error of the commit (M13.1: "where
            // the platform allows it").
            if let Ok(d) = File::open(directory) {
                let _ = d.sync_all();
            }
        }
        Ok(())
    }
}

/// The target's permission bits on the temporary file (M13.1). On Unix only
/// the bits `0o777`: never set-user-ID, set-group-ID or sticky, which a new
/// file owned by whoever runs migrate must not inherit. On Windows the only
/// bit is read-only; it is not copied, so the temporary file stays writable
/// (a read-only target itself is not replaced: see [`AtomicOutput`]).
fn copy_permissions(file: &File, target: &std::fs::Metadata) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(std::fs::Permissions::from_mode(
            target.permissions().mode() & 0o777,
        ))
    }
    #[cfg(not(unix))]
    {
        let _ = (file, target);
        Ok(())
    }
}

impl Drop for AtomicOutput {
    fn drop(&mut self) {
        if !self.temporary.as_os_str().is_empty() {
            drop(self.file.take());
            let _ = std::fs::remove_file(&self.temporary);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("fh-migrate-paths-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn code(r: Result<(), MigrateError>) -> Option<UsageCode> {
        r.err().and_then(|e| e.usage_code())
    }

    #[test]
    fn same_files_are_refused() {
        let dir = scratch("same");
        let input = dir.join("in.fa");
        std::fs::write(&input, b">a\nACGT\n").unwrap();
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(input.clone());
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        #[cfg(unix)]
        {
            std::fs::hard_link(&input, dir.join("hard.fa")).unwrap();
            std::os::unix::fs::symlink(&input, dir.join("soft.fa")).unwrap();
            for other in ["hard.fa", "soft.fa"] {
                let mut paths = MigratePaths::new(&input);
                paths.output = Some(dir.join(other));
                assert_eq!(
                    code(check_paths(&paths)),
                    Some(UsageCode::SameFile),
                    "{other}"
                );
            }
            // A dangling link to the (new) output.
            std::os::unix::fs::symlink(dir.join("new.fa"), dir.join("dangling.json")).unwrap();
            let mut paths = MigratePaths::new(&input);
            paths.output = Some(dir.join("new.fa"));
            paths.report = Some(dir.join("dangling.json"));
            assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        }
        let mut paths = MigratePaths::new(&input);
        paths.report = Some(input.clone());
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        let mut paths = MigratePaths::new(&input);
        paths.ledgers = vec![dir.join("l.json")];
        paths.patch = Some(dir.join("l.json"));
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        // Two new paths: same directory, same name after NFC and case folding.
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(dir.join("New.fa"));
        paths.report = Some(dir.join(".").join("new.fa"));
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(dir.join("caf\u{e9}.fa"));
        paths.report = Some(dir.join("cafe\u{301}.fa"));
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        // Different files are fine.
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(dir.join("out.fa"));
        paths.report = Some(dir.join("report.json"));
        paths.ledgers = vec![dir.join("ledger.json")];
        assert!(check_paths(&paths).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_the_directory_is_the_same_directory() {
        let dir = scratch("dirlink");
        let input = dir.join("in.fa");
        std::fs::write(&input, b"x").unwrap();
        std::fs::create_dir(dir.join("d")).unwrap();
        std::os::unix::fs::symlink(dir.join("d"), dir.join("dl")).unwrap();
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(dir.join("dl").join("new.fa"));
        paths.report = Some(dir.join("d").join("new.fa"));
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn report_and_ledger_must_be_regular_files_or_new_paths() {
        let dir = scratch("kinds");
        let input = dir.join("in.fa");
        std::fs::write(&input, b"x").unwrap();
        let mut paths = MigratePaths::new(&input);
        paths.report = Some(dir.clone());
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::BadOptions));
        let mut paths = MigratePaths::new(&input);
        paths.ledgers = vec![dir.clone()];
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::BadOptions));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_output_commits_or_leaves_nothing() {
        let dir = scratch("atomic");
        let target = dir.join("out.fa");
        std::fs::write(&target, b"old").unwrap();
        // Dropped without commit: no temporary file, target untouched.
        {
            let mut out = AtomicOutput::create(&target).unwrap();
            assert!(
                out.temporary_path()
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with(".out.fa.fhmigrate-")
            );
            out.write_all(b"new").unwrap();
        }
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let mut out = AtomicOutput::create(&target).unwrap();
        out.write_all(b"new").unwrap();
        out.commit().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        // A directory target is not a regular file.
        assert!(matches!(
            AtomicOutput::create(&dir)
                .map(|_| ())
                .err()
                .and_then(|e| e.usage_code()),
            Some(UsageCode::BadOptions)
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_output_follows_a_link_and_keeps_it() {
        let dir = scratch("link");
        let real = dir.join("real.fa");
        std::fs::write(&real, b"old").unwrap();
        std::os::unix::fs::symlink(&real, dir.join("link.fa")).unwrap();
        let mut out = AtomicOutput::create(&dir.join("link.fa")).unwrap();
        out.write_all(b"new").unwrap();
        out.commit().unwrap();
        assert_eq!(std::fs::read(&real).unwrap(), b"new");
        assert!(
            std::fs::symlink_metadata(dir.join("link.fa"))
                .unwrap()
                .file_type()
                .is_symlink()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn names_fold_beyond_lower_case() {
        use std::ffi::OsStr;
        assert_eq!(
            fold(OsStr::new("Stra\u{df}e.fa")),
            fold(OsStr::new("STRASSE.fa"))
        );
        // A final sigma, a medial one and the capital fold alike.
        assert_eq!(
            fold(OsStr::new("\u{39f}\u{394}\u{39f}\u{3a3}.fa")),
            fold(OsStr::new("\u{3bf}\u{3b4}\u{3bf}\u{3c2}.fa"))
        );
        assert_eq!(
            fold(OsStr::new("\u{3bf}\u{3b4}\u{3bf}\u{3c3}.fa")),
            fold(OsStr::new("\u{3bf}\u{3b4}\u{3bf}\u{3c2}.fa"))
        );
        assert_ne!(fold(OsStr::new("a.fa")), fold(OsStr::new("b.fa")));
    }

    #[test]
    fn new_paths_without_a_parent_or_relative_compare_as_named() {
        let dir = scratch("parents");
        let input = dir.join("in.fa");
        std::fs::write(&input, b"x").unwrap();
        // A parent that does not resolve: equal strings are the same file.
        let missing = dir.join("no-such-dir");
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(missing.join("out.fa"));
        paths.report = Some(missing.join("out.fa"));
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        paths.report = Some(missing.join("report.json"));
        assert!(check_paths(&paths).is_ok());
        // Bare relative names: their parent is the current directory.
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(PathBuf::from("fh-migrate-bare-test.fa"));
        paths.report = Some(PathBuf::from("./FH-migrate-bare-test.fa"));
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_fifo_target_and_a_link_loop_are_refused() {
        let dir = scratch("fifo");
        let input = dir.join("in.fa");
        std::fs::write(&input, b"x").unwrap();
        let fifo = dir.join("report.fifo");
        let made = std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .is_ok_and(|s| s.success());
        if made {
            let mut paths = MigratePaths::new(&input);
            paths.report = Some(fifo.clone());
            assert_eq!(code(check_paths(&paths)), Some(UsageCode::BadOptions));
            // A FIFO input is the host's to refuse; check_paths only
            // compares it.
            let paths = MigratePaths::new(&fifo);
            assert!(check_paths(&paths).is_ok());
        }
        std::os::unix::fs::symlink(dir.join("b"), dir.join("a")).unwrap();
        std::os::unix::fs::symlink(dir.join("a"), dir.join("b")).unwrap();
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(dir.join("a"));
        let err = check_paths(&paths).unwrap_err();
        assert!(
            matches!(err.engine_error(), Some(EngineError::Io { .. })),
            "{err:?}"
        );
        assert!(err.to_string().contains("link loop"), "{err}");
        assert!(AtomicOutput::create(&dir.join("a")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_write_can_not_be_committed() {
        let dir = scratch("failed-write");
        let target = dir.join("out.fa");
        std::fs::write(&target, b"old").unwrap();
        let mut output = AtomicOutput::create(&target).unwrap();
        output.write_all(b"new").unwrap();
        // A handle that cannot be written, as on a full disk.
        output.file = Some(File::open(&target).unwrap());
        let e = output.write_all(b"more").unwrap_err();
        assert!(matches!(e.engine_error(), Some(EngineError::Io { .. })));
        let state = |r: Result<(), MigrateError>| {
            let e = r.unwrap_err();
            assert!(
                matches!(e.engine_error(), Some(EngineError::State { .. })),
                "{e}"
            );
        };
        state(output.write_all(b"more"));
        let temporary = output.temporary_path().to_path_buf();
        assert!(temporary.exists());
        state(output.commit());
        assert!(!temporary.exists());
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
    }

    #[test]
    fn a_temporary_name_is_cut_at_a_character() {
        let long = |name: &str| cut(name.as_ref()).into_string().unwrap();
        assert_eq!(long("out.fa"), "out.fa");
        assert_eq!(long(&"n".repeat(64)), "n".repeat(64));
        assert_eq!(long(&"n".repeat(250)), "n".repeat(64));
        assert_eq!(long(&"\u{e9}".repeat(65)), "\u{e9}".repeat(64));
        // 128 is not a multiple of 3.
        assert_eq!(long(&"\u{20ac}".repeat(80)), "\u{20ac}".repeat(42));
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let name = std::ffi::OsStr::from_bytes(b"out\xff.fa");
            assert_eq!(cut(name), name, "a short name is kept exactly");
        }
    }

    /// A descriptor of a regular file (`> file`) is refused like a pipe's.
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    #[test]
    fn a_descriptor_is_never_written() {
        use std::os::fd::AsRawFd;
        let dir = scratch("descriptor");
        std::fs::write(dir.join("in.fa"), b"x").unwrap();
        let open = File::create(dir.join("redirected")).unwrap();
        let descriptor = PathBuf::from(format!("/dev/fd/{}", open.as_raw_fd()));
        let link = dir.join("link");
        std::os::unix::fs::symlink(&descriptor, &link).unwrap();
        // The same descriptor spelled otherwise: through a relative link, a
        // linked directory, a doubled separator and the process's number.
        let number = open.as_raw_fd().to_string();
        let up = "../".repeat(dir.canonicalize().unwrap().components().count() - 1);
        let relative = dir.join("relative");
        std::os::unix::fs::symlink(format!("{up}dev/fd/{number}"), &relative).unwrap();
        let stdout = dir.join("stdout-link");
        std::os::unix::fs::symlink(format!("{up}dev/stdout"), &stdout).unwrap();
        let directory = dir.join("directory");
        std::os::unix::fs::symlink("/dev/fd", &directory).unwrap();
        let mut all = vec![
            descriptor,
            link,
            relative,
            stdout,
            directory.join(&number),
            PathBuf::from(format!("/dev//fd/{number}")),
            PathBuf::from(format!("/dev/../dev/fd/{number}")),
        ];
        if cfg!(target_os = "linux") {
            let process = std::process::id();
            all.push(PathBuf::from(format!("/proc/{process}/fd/{number}")));
            all.push(PathBuf::from(format!("/proc/thread-self/fd/{number}")));
        }
        for path in &all {
            let mut paths = MigratePaths::new(dir.join("in.fa"));
            paths.report = Some(path.clone());
            assert_eq!(
                code(check_paths(&paths)),
                Some(UsageCode::BadOptions),
                "{}",
                path.display()
            );
            let e = AtomicOutput::create(path).unwrap_err();
            assert_eq!(e.usage_code(), Some(UsageCode::BadOptions), "{e}");
        }
        // Names that only look like descriptors stay ordinary paths.
        for path in [
            dir.join("3"),
            dir.join("stdout"),
            dir.join("fd"),
            PathBuf::from("/dev/fd/99999999999"),
        ] {
            let mut paths = MigratePaths::new(dir.join("in.fa"));
            paths.report = Some(path);
            check_paths(&paths).unwrap();
        }
    }

    #[test]
    fn atomic_output_creates_a_new_target() {
        let dir = scratch("newtarget");
        let target = dir.join("new.fa");
        let mut out = AtomicOutput::create(&target).unwrap();
        out.write_all(b"one ").unwrap();
        out.write_all(b"two").unwrap();
        out.commit().unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"one two");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn atomic_output_copies_only_the_permission_bits() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("mode");
        let target = dir.join("out.fa");
        for (mode, want) in [(0o640, 0o640), (0o4755, 0o755), (0o1700, 0o700)] {
            std::fs::write(&target, b"old").unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(mode)).unwrap();
            let mut out = AtomicOutput::create(&target).unwrap();
            out.write_all(b"new").unwrap();
            out.commit().unwrap();
            let got = std::fs::metadata(&target).unwrap().permissions().mode() & 0o7777;
            assert_eq!(got, want, "{mode:o}");
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_directory_is_an_io_error_and_nothing_is_touched() {
        use std::os::unix::fs::PermissionsExt;
        let dir = scratch("readonly");
        let target = dir.join("out.fa");
        std::fs::write(&target, b"old").unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
        // As root the directory stays writable: nothing to test then.
        let writable = std::fs::write(dir.join("probe"), b"").is_ok();
        if !writable {
            let err = AtomicOutput::create(&target).unwrap_err();
            assert!(
                matches!(err.engine_error(), Some(EngineError::Io { .. })),
                "{err:?}"
            );
            assert_eq!(std::fs::read(&target).unwrap(), b"old");
        }
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_failed_rename_deletes_the_temporary_file_and_keeps_the_target() {
        let dir = scratch("renamefail");
        let target = dir.join("out.fa");
        std::fs::write(&target, b"old").unwrap();
        let mut out = AtomicOutput::create(&target).unwrap();
        out.write_all(b"new").unwrap();
        let temporary = out.temporary_path().to_path_buf();
        // The target becomes a non-empty directory: no rename replaces it.
        std::fs::remove_file(&target).unwrap();
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("keep"), b"kept").unwrap();
        assert!(matches!(
            out.commit(),
            Err(MigrateError::Engine {
                error: EngineError::Io { .. },
                ..
            })
        ));
        assert!(!temporary.exists());
        assert_eq!(std::fs::read(target.join("keep")).unwrap(), b"kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Review thread #380 (paths.rs:165): two distinct names that are not
    /// UTF-8 were folded through U+FFFD and reported as the same file.
    #[cfg(unix)]
    #[test]
    fn distinct_names_that_are_not_utf8_are_different_files() {
        use std::os::unix::ffi::OsStrExt;
        let dir = scratch("nonutf8");
        let input = dir.join("in.fa");
        std::fs::write(&input, b"x").unwrap();
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(dir.join(std::ffi::OsStr::from_bytes(b"out\xff.fa")));
        paths.report = Some(dir.join(std::ffi::OsStr::from_bytes(b"out\xfe.fa")));
        assert!(check_paths(&paths).is_ok());
        // The same bytes are still the same new file.
        paths.report = paths.output.clone();
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        // The Unicode parts fold as in any name; the invalid bytes stay exact.
        paths.report = Some(dir.join(std::ffi::OsStr::from_bytes(b"OUT\xff.FA")));
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        paths.output = Some(dir.join(std::ffi::OsStr::from_bytes(b"Stra\xc3\x9fe\xff")));
        paths.report = Some(dir.join(std::ffi::OsStr::from_bytes(b"STRASSE\xff")));
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        paths.report = Some(dir.join(std::ffi::OsStr::from_bytes(b"STRASSE\xfe")));
        assert!(check_paths(&paths).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T054a item 8 (David, 2026-12-23): platform collisions. Two new
    /// names that differ only in case or normalisation are refused on
    /// every OS (above, `same_files_are_refused`). On a file system that
    /// folds case or normalisation itself (the macOS and Windows defaults),
    /// an existing file named in another case or form is the same file by
    /// identity; the probe decides whether this host's scratch directory
    /// is such a file system, so the test runs wherever it applies.
    #[test]
    fn existing_files_on_a_folding_file_system_collide_by_identity() {
        let dir = scratch("folding");
        let input = dir.join("Case.fa");
        std::fs::write(&input, b"x").unwrap();
        let folds_case = dir.join("case.fa").exists();
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(dir.join("case.fa"));
        if folds_case {
            assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        } else {
            // Case-sensitive: `case.fa` is a new path beside an existing
            // file, which is a different file (M13.1).
            assert!(check_paths(&paths).is_ok());
        }
        let composed = dir.join("caf\u{e9}.fa");
        std::fs::write(&composed, b"x").unwrap();
        let decomposed = dir.join("cafe\u{301}.fa");
        let folds_form = decomposed.exists();
        let mut paths = MigratePaths::new(&composed);
        paths.output = Some(decomposed);
        if folds_form {
            assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        } else {
            assert!(check_paths(&paths).is_ok());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// T054a item 8: a read-only target on Windows is kept, not forced: the
    /// rename over it fails as an I/O error and the target is unchanged.
    #[cfg(windows)]
    #[test]
    fn a_read_only_target_on_windows_is_kept() {
        let dir = scratch("readonly-target");
        let target = dir.join("out.fa");
        std::fs::write(&target, b"old").unwrap();
        let mut permissions = std::fs::metadata(&target).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&target, permissions.clone()).unwrap();
        let mut out = AtomicOutput::create(&target).unwrap();
        out.write_all(b"new").unwrap();
        let err = out.commit().unwrap_err();
        assert!(
            matches!(err.engine_error(), Some(EngineError::Io { .. })),
            "{err:?}"
        );
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(false);
        std::fs::set_permissions(&target, permissions).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
