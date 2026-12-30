// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Every file the engine writes by path (specs/021
//! contracts/host-file-safety.md), in two profiles: [`Profile::ReplaceOnly`]
//! for `migrate` (the named paths of one call and their checks, and the
//! atomic output file: specs/020 contracts/migrate.md M1, M10.6, M13.1), and
//! [`Profile::ReplaceOrInPlace`] for strip and combine ([`Destination`]).

use crate::engine::EngineError;
use crate::migrate::{MigrateError, UsageCode};
use std::ffi::OsString;
use std::fs::{File, Metadata, OpenOptions};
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

/// A file's identity (FS-0): device and inode on Unix, the volume's serial
/// number and the file's index on Windows, the canonical path elsewhere.
/// A Windows volume that gives distinct files one index (some network and
/// cloud drives) makes them one file here: a refusal, never an overwrite.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Identity {
    #[cfg(unix)]
    Inode(u64, u64),
    /// An open handle: Windows keeps the index only while one is.
    #[cfg(windows)]
    Handle(std::sync::Arc<same_file::Handle>),
    /// On Windows, only a file that cannot be opened to ask. It equals no
    /// `Handle`.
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
        path_identity(path).or_else(|| std::fs::canonicalize(path).ok().map(Identity::Canonical))
    }
}

/// The identity of an opened file, compared with [`path_identity`] of the
/// path it was opened from (M13.1: the engine checks again with the open
/// handles). `None` where a handle has no identity (neither Unix nor
/// Windows).
pub(crate) fn opened_identity(file: &File) -> Option<Identity> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let m = file.metadata().ok()?;
        Some(Identity::Inode(m.dev(), m.ino()))
    }
    #[cfg(windows)]
    {
        let handle = same_file::Handle::from_file(file.try_clone().ok()?).ok()?;
        Some(Identity::Handle(handle.into()))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = file;
        None
    }
}

/// [`identity`] of a path, only where it compares with an opened file's.
pub(crate) fn path_identity(path: &Path) -> Option<Identity> {
    #[cfg(unix)]
    {
        identity(path)
    }
    #[cfg(windows)]
    {
        let handle = same_file::Handle::from_path(path).ok()?;
        Some(Identity::Handle(handle.into()))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        None
    }
}

/// The most symbolic links followed in a row (as Linux's `MAXSYMLINKS`).
const MAX_LINKS: usize = 40;

/// Whether `path` ends in a separator, and so names a directory. Rust's
/// `Path` methods leave that separator out of the file name.
fn names_directory(path: &Path) -> bool {
    let last = path.as_os_str().as_encoded_bytes().last();
    last.is_some_and(|b| std::path::is_separator(char::from(*b)))
}

/// Refuse a written path, its links followed, that [`names_directory`] while
/// no directory is there (FS-1), before anything is written and whatever
/// the system's rename would do with it. The error is the one Unix gives, on
/// Windows its counterpart (`ERROR_DIRECTORY`).
fn refuse_directory_name(resolved: &Path) -> std::io::Result<()> {
    if names_directory(resolved) {
        let not_a_directory = if cfg!(windows) { 267 } else { 20 };
        return Err(std::io::Error::from_raw_os_error(not_a_directory));
    }
    Ok(())
}

/// `path` with its final component's symbolic links resolved, even a
/// dangling one (it names the file that writing would create). More than
/// [`MAX_LINKS`] links in a row (a loop) is an error (FS-1). A path that
/// ends in a separator stays as it is, so that the separator is not lost.
fn follow_links(path: &Path) -> std::io::Result<PathBuf> {
    let mut at = path.to_path_buf();
    for _ in 0..=MAX_LINKS {
        if names_directory(&at) {
            return Ok(at);
        }
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() => match std::fs::read_link(&at) {
                Ok(target) => {
                    // An absolute target replaces the whole path.
                    at = at
                        .parent()
                        .map_or_else(|| target.clone(), |p| p.join(&target));
                }
                Err(_) => return Ok(at),
            },
            _ => return Ok(at),
        }
    }
    Err(std::io::Error::other(format!(
        "more than {MAX_LINKS} symbolic links in a row (a link loop)"
    )))
}

fn resolve_final(path: &Path) -> Result<PathBuf, MigrateError> {
    follow_links(path).map_err(|e| io(path, &e))
}

/// The descriptor number `path` names on Unix: `/dev/stdout` (1),
/// `/dev/stderr` (2), `/dev/fd/N` and `/proc/self/fd/N`; None otherwise.
fn descriptor_number(path: &Path) -> Option<u32> {
    if !cfg!(unix) {
        return None;
    }
    let text = path.to_str()?;
    match text {
        "/dev/stdout" => return Some(1),
        "/dev/stderr" => return Some(2),
        _ => {}
    }
    let rest = text
        .strip_prefix("/dev/fd/")
        .or_else(|| text.strip_prefix("/proc/self/fd/"))?;
    if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    rest.parse().ok()
}

/// Whether `path` names an already-open descriptor or standard stream
/// (`/dev/stdout`, `/dev/stderr`, `/dev/fd/N`, `/proc/self/fd/N`) on Unix.
/// Such an output is never resolved and replaced, even when it is a
/// redirected regular file (`cmd > file` or `cmd >> file`).
///
/// For a number other than standard output (1) or error (2) this holds only
/// when the descriptor is a regular file, which is where a file position
/// matters (and the write is refused, see [`open_descriptor`]); a pipe,
/// terminal or device behind it is an ordinary non-regular output, written
/// in place through the path.
pub(crate) fn descriptor_path(path: &Path) -> bool {
    match descriptor_number(path) {
        Some(1 | 2) => true,
        Some(_) => std::fs::metadata(path).is_ok_and(|m| m.is_file()),
        None => false,
    }
}

/// Open a [`descriptor_path`] for writing. Standard output (1) and
/// standard error (2) are written through a duplicate of the process's own
/// descriptor, so the bytes land at its current position with its flags
/// (`>` and `>>` alike) and later writes to it continue after them. Any
/// other descriptor naming a regular file is refused: duplicating an arbitrary descriptor number
/// needs `unsafe` (forbidden in this crate), and reopening the path would
/// give a new file position that the caller's descriptor does not see, so
/// its next write would overwrite the output. Hosts pass a file object or
/// the file's own path instead (the Python binding duplicates the
/// descriptor itself).
fn open_descriptor(path: &Path) -> Result<File, EngineError> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd;
        let dup = |r: std::io::Result<std::os::fd::OwnedFd>| {
            r.map(File::from).map_err(|e| EngineError::io_at(path, &e))
        };
        match descriptor_number(path) {
            Some(1) => return dup(std::io::stdout().as_fd().try_clone_to_owned()),
            Some(2) => return dup(std::io::stderr().as_fd().try_clone_to_owned()),
            _ => {}
        }
    }
    Err(EngineError::InvalidArgument {
        message: format!(
            "output {} names a descriptor other than standard output or error \
             that is a regular file; the engine cannot write through it without \
             losing its file position (give the file's own path, or a file object)",
            path.display()
        ),
    })
}

/// Whether `path` itself, before any link in its final component is followed,
/// is an entry for an open descriptor. The directory is compared after its
/// links are resolved, so every spelling counts: a relative path, a linked
/// directory, `/dev//fd/N`, `/proc/PID/fd/N`.
fn descriptor_entry(path: &Path) -> bool {
    if descriptor_number(path).is_some() {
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

/// [`check_paths`], returning the input's identity as it saw it (`None`
/// where an opened file has no comparable identity), for the file layer to
/// compare with the file it opens.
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
        refuse_directory_name(&n.resolved).map_err(|e| io(path, &e))?;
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
        .into_iter()
        .find(|n| n.role == Role::Input)
        .and_then(|n| n.exists);
    // A canonical path never equals an opened file's identity.
    #[cfg(not(unix))]
    let input = input.filter(|i| !matches!(i, Identity::Canonical(_)));
    Ok(input)
}

/// How a writer treats its output (FS-0).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Profile {
    /// `migrate`: a regular file or a new path, always through a temporary
    /// file.
    ReplaceOnly,
    /// Strip and combine: a descriptor, a device or a FIFO is written
    /// through, and a file whose directory takes no new file is written in
    /// place.
    ReplaceOrInPlace,
}

impl Profile {
    fn mark(self) -> &'static str {
        match self {
            Profile::ReplaceOnly => ".fhmigrate-",
            Profile::ReplaceOrInPlace => ".fhstrip-",
        }
    }
}

/// The new file beside a target that replaces it (FS-5, FS-6). Dropped
/// without [`Temporary::commit`], it is deleted (also when unwinding).
#[derive(Debug)]
pub(crate) struct Temporary {
    /// Empty once renamed.
    path: PathBuf,
    target: PathBuf,
    /// `None` once a write has failed.
    file: Option<File>,
}

impl Temporary {
    /// Create `.NAME.fhmigrate-XXXXXX` or `.NAME.fhstrip-XXXXXX` beside
    /// `target` (its links already followed) with exclusive create, in at
    /// most 16 attempts. The error comes with the path it is about.
    fn create(profile: Profile, target: PathBuf) -> Result<Temporary, (PathBuf, std::io::Error)> {
        Temporary::create_named(profile, target, random_suffix)
    }

    fn create_named(
        profile: Profile,
        target: PathBuf,
        suffix: impl Fn(u32) -> String,
    ) -> Result<Temporary, (PathBuf, std::io::Error)> {
        let directory = match target.parent() {
            Some(p) if !p.as_os_str().is_empty() => p.to_path_buf(),
            _ => PathBuf::from("."),
        };
        let name = cut(target.file_name().unwrap_or("output".as_ref()));
        let mut last_error = None;
        for attempt in 0..16 {
            let mut temporary_name = OsString::from(".");
            temporary_name.push(&name);
            temporary_name.push(profile.mark());
            temporary_name.push(suffix(attempt));
            let path = directory.join(temporary_name);
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(file) => {
                    return Ok(Temporary {
                        path,
                        target,
                        file: Some(file),
                    });
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    last_error = Some((path, e));
                }
                Err(e) => return Err((path, e)),
            }
        }
        Err(last_error.expect("sixteen attempts"))
    }

    /// Give the file the permission bits of the target it replaces.
    fn copy_permissions(&self, existing: Option<&Metadata>) -> std::io::Result<()> {
        match (&self.file, existing) {
            (Some(file), Some(target)) => copy_permissions(file, target),
            _ => Ok(()),
        }
    }

    /// The open file, for a writer that stops at the first failed write.
    pub(crate) fn file(&self) -> &File {
        self.file.as_ref().expect("open until it is committed")
    }

    /// Sync the file, rename it over the target, then sync the directory
    /// (Unix). On a failure the temporary file is deleted and the target is
    /// left as it was.
    pub(crate) fn commit(mut self) -> Result<(), (PathBuf, std::io::Error)> {
        if let Some(mut file) = self.file.take() {
            file.flush().map_err(|e| (self.path.clone(), e))?;
            file.sync_all().map_err(|e| (self.path.clone(), e))?;
        }
        std::fs::rename(&self.path, &self.target).map_err(|e| (self.target.clone(), e))?;
        self.path = PathBuf::new();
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

impl Drop for Temporary {
    fn drop(&mut self) {
        if !self.path.as_os_str().is_empty() {
            drop(self.file.take());
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Where strip and combine write ([`Profile::ReplaceOrInPlace`]), decided
/// before anything is read or created.
pub(crate) enum Destination {
    /// Standard output or error, through a duplicate of the descriptor.
    Descriptor(File),
    /// An existing non-regular file (a device or FIFO), written through.
    Through(PathBuf),
    /// A regular or missing file (symbolic links followed), replaced.
    Replace {
        target: PathBuf,
        existing: Option<Metadata>,
    },
}

/// A [`Destination`] open for writing.
pub(crate) enum Opened {
    /// A descriptor, a device or a FIFO.
    Through(File),
    /// The existing file itself, because its directory takes no new file.
    /// Not all-or-nothing.
    InPlace(File),
    /// Written beside the target, which only a commit replaces.
    Replacing(Temporary),
}

impl Destination {
    /// What `output` names. `refuse` is asked about every existing file that
    /// would be written, and refuses one that is an input.
    pub(crate) fn of<E: From<EngineError> + From<std::io::Error>>(
        output: &Path,
        refuse: impl Fn(&Path, &Metadata) -> Result<(), E>,
    ) -> Result<Destination, E> {
        let stat = |path: &Path| match std::fs::metadata(path) {
            Ok(meta) => {
                if meta.is_file() {
                    refuse_directory_name(path)?;
                }
                refuse(path, &meta)?;
                Ok(Some(meta))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            // Not statable for another reason (permissions, or a Windows
            // device name such as NUL): report it rather than guess.
            Err(e) => Err(E::from(e)),
        };
        // A descriptor path (/dev/stdout, /dev/fd/N, /proc/self/fd/N) is
        // written through even when it is a regular file (a redirected
        // stream): replacing that file would drop what was already written
        // to it and break `>>`.
        if descriptor_path(output) {
            if let Ok(meta) = std::fs::metadata(output) {
                refuse(output, &meta)?;
            }
            return Ok(Destination::Descriptor(open_descriptor(output)?));
        }
        // The path as given first, following links like open() does: "magic"
        // links (/proc/self/fd/N of a pipe) have a text that names no real
        // path, so a non-regular file is written through the original path.
        if stat(output)?.is_some_and(|m| !m.is_file()) {
            return Ok(Destination::Through(output.to_path_buf()));
        }
        // A regular or missing target: a symbolic link, even a dangling one,
        // is kept, and the file it names is what gets replaced.
        let target = follow_links(output).map_err(|_| {
            std::io::Error::other(format!(
                "too many levels of symbolic links: {}",
                output.display()
            ))
        })?;
        let existing = stat(&target)?;
        if existing.as_ref().is_some_and(|m| !m.is_file()) {
            return Ok(Destination::Through(target));
        }
        refuse_directory_name(&target)?;
        Ok(Destination::Replace { target, existing })
    }

    pub(crate) fn open(self) -> Result<Opened, EngineError> {
        let (target, existing) = match self {
            Destination::Descriptor(file) => return Ok(Opened::Through(file)),
            Destination::Through(path) => {
                let file = OpenOptions::new().write(true).open(&path);
                return file
                    .map(Opened::Through)
                    .map_err(|e| EngineError::io_at(&path, &e));
            }
            Destination::Replace { target, existing } => (target, existing),
        };
        match Temporary::create(Profile::ReplaceOrInPlace, target.clone()) {
            Ok(temporary) => {
                temporary
                    .copy_permissions(existing.as_ref())
                    .map_err(|e| EngineError::io(&e))?;
                Ok(Opened::Replacing(temporary))
            }
            // The directory is not writable, but the existing output may be.
            Err((_, e))
                if e.kind() == std::io::ErrorKind::PermissionDenied && existing.is_some() =>
            {
                OpenOptions::new()
                    .write(true)
                    .truncate(true)
                    .open(&target)
                    .map(Opened::InPlace)
                    .map_err(|e| EngineError::io_at(&target, &e))
            }
            // The output is what the caller asked for, not the temporary
            // file. In the message only, as released: a path and an error
            // number of their own would change Python's exception (FR-029).
            Err((_, e)) => {
                let why = match e.kind() {
                    std::io::ErrorKind::AlreadyExists => {
                        "no free name for the temporary file beside it".to_owned()
                    }
                    _ => e.to_string(),
                };
                let named = format!("{}: {why}", target.display());
                Err(EngineError::io(&std::io::Error::new(e.kind(), named)))
            }
        }
    }
}

/// Whether `output` names the same file as `input` (also through a hard or
/// symbolic link), by [`Identity`]. On Unix the metadata already has it.
pub(crate) fn same_file(input: &Path, a: &Metadata, output: &Path, b: &Metadata) -> bool {
    #[cfg(unix)]
    {
        let _ = (input, output);
        use std::os::unix::fs::MetadataExt;
        a.dev() == b.dev() && a.ino() == b.ino()
    }
    #[cfg(not(unix))]
    {
        let _ = (a, b);
        identity(input).is_some_and(|input| identity(output) == Some(input))
    }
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
    temporary: Temporary,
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
        if resolved.file_name().is_none() {
            return Err(MigrateError::usage(
                UsageCode::BadOptions,
                None,
                format!("the output {} names no file", resolved.display()),
            ));
        }
        refuse_directory_name(&resolved).map_err(|e| io(target, &e))?;
        let temporary =
            Temporary::create(Profile::ReplaceOnly, resolved).map_err(|(path, e)| io(&path, &e))?;
        temporary
            .copy_permissions(existing.as_ref())
            .map_err(|e| io(&temporary.path, &e))?;
        Ok(AtomicOutput { temporary })
    }

    /// The temporary file's path (beside the target).
    #[cfg(test)]
    pub(crate) fn temporary_path(&self) -> &Path {
        &self.temporary.path
    }

    /// Append `bytes` to the temporary file. A write that fails may have
    /// written a part: every later write and the commit are then a state
    /// error, so an incomplete file never replaces the target. Runs under
    /// the engine's panic guard (M13.1).
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<(), MigrateError> {
        crate::engine::guard(|| {
            // Kept only when the write succeeds.
            let mut file = self.temporary.file.take().ok_or_else(write_failed)?;
            file.write_all(bytes)
                .map_err(|e| io(&self.temporary.path, &e))?;
            self.temporary.file = Some(file);
            Ok(())
        })
    }

    /// Flush and sync the file, rename it over the target, then sync the
    /// directory (Unix). On a failure the temporary file is deleted and the
    /// target is left as it was. Runs under the engine's panic guard
    /// (M13.1).
    pub fn commit(self) -> Result<(), MigrateError> {
        crate::engine::guard(|| {
            if self.temporary.file.is_none() {
                return Err(write_failed());
            }
            self.temporary.commit().map_err(|(path, e)| io(&path, &e))
        })
    }
}

/// The target's permission bits on the temporary file (M13.1). On Unix only
/// the bits `0o777`: never set-user-ID, set-group-ID or sticky, which a new
/// file owned by whoever runs the engine must not inherit (F1). On Windows the only
/// bit is read-only; it is not copied, so the temporary file stays writable
/// (a read-only target itself is not replaced: see [`AtomicOutput`]).
fn copy_permissions(file: &File, target: &Metadata) -> std::io::Result<()> {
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
    fn a_taken_temporary_name_is_tried_sixteen_times() {
        let dir = scratch("sixteen");
        for profile in [Profile::ReplaceOnly, Profile::ReplaceOrInPlace] {
            let taken = dir.join(format!(".out.fa{}aaaaaa", profile.mark()));
            std::fs::write(&taken, b"kept").unwrap();
            let asked = std::cell::Cell::new(0);
            let name = |free_at: u32| {
                asked.set(0);
                let asked = &asked;
                Temporary::create_named(profile, dir.join("out.fa"), move |attempt| {
                    asked.set(asked.get() + 1);
                    if attempt == free_at {
                        "bbbbbb"
                    } else {
                        "aaaaaa"
                    }
                    .to_owned()
                })
            };
            let (path, e) = name(16).unwrap_err();
            assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
            assert_eq!((path, asked.get()), (taken.clone(), 16));
            let last = name(15).unwrap();
            assert_eq!(asked.get(), 16);
            drop(last);
            // Only its own file is ever deleted.
            assert_eq!(std::fs::read(&taken).unwrap(), b"kept");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The table the Python wrapper reads too (specs/021 SC-009).
    #[cfg(unix)]
    #[test]
    fn descriptor_numbers_are_those_of_the_shared_table() {
        let table: serde_json::Value = serde_json::from_str(include_str!(
            "../tests/data/file-safety/descriptor-numbers.json"
        ))
        .unwrap();
        let rows = table["paths"].as_array().unwrap();
        assert!(rows.len() >= 20);
        for row in rows {
            let mut path = row["path"].as_str().unwrap().to_owned();
            if let Some(digit) = row["digit"].as_str() {
                let times = row["times"].as_u64().unwrap();
                path.push_str(&digit.repeat(usize::try_from(times).unwrap()));
            }
            let number = descriptor_number(Path::new(&path)).map(u64::from);
            assert_eq!(number, row["number"].as_u64(), "{path:?}");
        }
    }

    /// As released: the output in the message, and no path or error number
    /// of their own (Python's exception class depends on them).
    #[test]
    fn a_strip_output_in_a_missing_directory_keeps_its_released_error() {
        let dir = scratch("released");
        let output = dir.join("missing").join("out.fa");
        let to = Destination::of::<crate::strip::StripError>(&output, |_, _| Ok(())).unwrap();
        let Err(EngineError::Io {
            message,
            os_error,
            path,
            ..
        }) = to.open().map(|_| ())
        else {
            panic!("not an I/O error")
        };
        assert!(message.contains(&output.display().to_string()), "{message}");
        assert!(os_error.is_none() && path.is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// FS-7: a path and the file opened from it have one identity, and a
    /// replacement has another, also while the first is still open.
    #[cfg(any(unix, windows))]
    #[test]
    fn an_opened_file_has_its_paths_identity() {
        let dir = scratch("identity");
        let (path, other) = (dir.join("in.fa"), dir.join("other.fa"));
        for p in [&path, &other] {
            std::fs::write(p, b">a\nACGT\n").unwrap();
        }
        let file = File::open(&path).unwrap();
        let opened = opened_identity(&file);
        assert!(opened.is_some());
        assert_eq!(opened, path_identity(&path));
        assert_ne!(opened, path_identity(&other));
        // The same length and times do not make two files one.
        let (a, b) = (path.metadata().unwrap(), other.metadata().unwrap());
        assert!(same_file(&path, &a, &path, &a) && !same_file(&path, &a, &other, &b));
        std::fs::rename(&other, &path).unwrap();
        assert_ne!(opened, path_identity(&path));
        assert_eq!(path_identity(&other), None);
        // The directory too: two spellings of it are one.
        assert_eq!(path_identity(&dir), path_identity(&dir.join(".")));
        drop((file, opened));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn same_files_are_refused() {
        let dir = scratch("same");
        let input = dir.join("in.fa");
        std::fs::write(&input, b">a\nACGT\n").unwrap();
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(input.clone());
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        #[cfg(any(unix, windows))]
        {
            use crate::migrate::tests_symlink as symlink;
            std::fs::hard_link(&input, dir.join("hard.fa")).unwrap();
            let links = symlink(&input, &dir.join("soft.fa"));
            for other in ["hard.fa", "soft.fa"] {
                if other == "soft.fa" && !links {
                    continue;
                }
                let mut paths = MigratePaths::new(&input);
                paths.output = Some(dir.join(other));
                assert_eq!(
                    code(check_paths(&paths)),
                    Some(UsageCode::SameFile),
                    "{other}"
                );
            }
            // A dangling link to the (new) output.
            if symlink(&dir.join("new.fa"), &dir.join("dangling.json")) {
                let mut paths = MigratePaths::new(&input);
                paths.output = Some(dir.join("new.fa"));
                paths.report = Some(dir.join("dangling.json"));
                assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
            }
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

    /// On Windows through a junction, which needs no privilege.
    #[cfg(any(unix, windows))]
    #[test]
    fn a_link_to_the_directory_is_the_same_directory() {
        let dir = scratch("dirlink");
        let input = dir.join("in.fa");
        std::fs::write(&input, b"x").unwrap();
        std::fs::create_dir(dir.join("d")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(dir.join("d"), dir.join("dl")).unwrap();
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd")
                .args(["/c", "mklink", "/J", "dl", "d"])
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        let mut paths = MigratePaths::new(&input);
        paths.output = Some(dir.join("dl").join("new.fa"));
        paths.report = Some(dir.join("d").join("new.fa"));
        assert_eq!(code(check_paths(&paths)), Some(UsageCode::SameFile));
        // The same for a file that exists.
        std::fs::write(dir.join("d").join("new.fa"), b"x").unwrap();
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
        output.temporary.file = Some(File::open(&target).unwrap());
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

    /// Review thread #380 (`fold_invalid`): two distinct names that are not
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
