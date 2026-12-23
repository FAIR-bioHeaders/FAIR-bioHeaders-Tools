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

    fn named(&self) -> Vec<(String, &Path)> {
        let mut out = vec![("the input".to_owned(), self.input.as_path())];
        if let Some(p) = &self.output {
            out.push(("the output (-o)".to_owned(), p));
        }
        if let Some(p) = &self.report {
            out.push(("--report".to_owned(), p));
        }
        for (i, p) in self.ledgers.iter().enumerate() {
            out.push((format!("--ledger #{}", i + 1), p));
        }
        if let Some(p) = &self.patch {
            out.push(("--patch".to_owned(), p));
        }
        out
    }
}

/// A file's identity: device and inode on Unix; elsewhere the canonical
/// path (see the module's gap note in tasks.md: the Windows volume serial
/// number and file index are not reachable from stable `std`).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Identity {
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

/// `path` with its final component's symbolic links resolved, even a
/// dangling one (it names the file that writing would create).
fn resolve_final(path: &Path) -> PathBuf {
    let mut at = path.to_path_buf();
    for _ in 0..40 {
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => match std::fs::read_link(&at) {
                Ok(target) if target.is_absolute() => at = target,
                Ok(target) => {
                    at = at
                        .parent()
                        .map_or_else(|| target.clone(), |p| p.join(&target));
                }
                Err(_) => break,
            },
            _ => break,
        }
    }
    at
}

/// How a named path compares with another.
struct Named {
    role: String,
    resolved: PathBuf,
    /// The file's identity when it exists.
    exists: Option<Identity>,
    /// For a new path: its parent directory's identity and its NFC,
    /// case-folded name.
    new: Option<(Option<Identity>, String)>,
}

fn fold(name: &std::ffi::OsStr) -> String {
    use unicode_normalization::UnicodeNormalization;
    name.to_string_lossy()
        .nfc()
        .collect::<String>()
        .to_lowercase()
}

fn named(role: String, path: &Path) -> Named {
    let resolved = resolve_final(path);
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
    Named {
        role,
        resolved,
        exists,
        new,
    }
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
/// each later commit (M13.1).
pub fn check_paths(paths: &MigratePaths) -> Result<(), MigrateError> {
    let all: Vec<Named> = paths
        .named()
        .into_iter()
        .map(|(role, path)| named(role, path))
        .collect();
    // Kinds: the output, the report and each ledger are regular files or
    // new paths (a directory, FIFO, device or descriptor path is refused).
    for n in &all {
        if n.role == "the input" || n.role == "--patch" {
            continue;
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
    Ok(())
}

/// A file written beside its target and renamed into place (M10.6). Dropped
/// without [`AtomicOutput::commit`], its temporary file is deleted.
#[derive(Debug)]
pub struct AtomicOutput {
    temporary: PathBuf,
    target: PathBuf,
    file: Option<File>,
}

fn io(path: &Path, error: &std::io::Error) -> MigrateError {
    MigrateError::Engine(EngineError::io_at(path, error))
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

impl AtomicOutput {
    /// Resolve symbolic links in `target`, then create
    /// `.NAME.fhmigrate-XXXXXX` beside it with exclusive create (and the
    /// target's permission bits when it exists). A target that exists and
    /// is not a regular file is `bad-options`; a temporary file that cannot
    /// be created is an I/O error, and nothing is touched.
    pub fn create(target: &Path) -> Result<AtomicOutput, MigrateError> {
        let resolved = resolve_final(target);
        let existing = std::fs::metadata(&resolved).ok();
        if existing.as_ref().is_some_and(|m| !m.is_file()) {
            return Err(MigrateError::usage(
                UsageCode::BadOptions,
                None,
                format!("the output {} is not a regular file", resolved.display()),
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
            temporary_name.push(name);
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
                        if let Err(e) = file.set_permissions(m.permissions()) {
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
    pub(crate) fn temporary_path(&self) -> &Path {
        &self.temporary
    }

    /// Append `bytes` to the temporary file.
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<(), MigrateError> {
        let file = self.file.as_mut().expect("open until commit or drop");
        file.write_all(bytes).map_err(|e| io(&self.temporary, &e))
    }

    /// Flush and sync the file, rename it over the target, then sync the
    /// directory (Unix). On a failure the temporary file is deleted and the
    /// target is left as it was.
    pub fn commit(mut self) -> Result<(), MigrateError> {
        let file = self.file.take().expect("open until commit or drop");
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
            if let Ok(d) = File::open(directory) {
                let _ = d.sync_all();
            }
        }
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
}
