# Contract: Host file safety

**Status**: Draft (specs/021; lands with the file-safety PRs) | **Applies to**: the Rust engine
(`migrate`, strip, combine path outputs), the JS host (`crates/fair-bioheaders-tools-wasm/js`),
the Java host (`crates/fair-bioheaders-tools-wasm/java`), the Python wrapper
(`crates/fair-bioheaders-tools-python/python/fair_bioheaders_tools`) | **Cases**:
`crates/fair-bioheaders-tools/tests/data/file-safety/cases.json`
([schema](file-safety-cases.schema.json))

This contract states how every FAIR-bioHeaders writer names, checks, opens and replaces files.
It restates `specs/020-spec-v1-support/contracts/migrate.md` M10.6 and M13.1 for `migrate` and the
engine's released strip and combine rules, and it is the reference the shared cases encode. Where
this contract and a host differ, the host is wrong; where it and the engine differ, the engine is
fixed in this phase or the difference is listed under "Engine changes" below.

Code references are `path:line` on `main` at `9bb3d5b` (after Tools#389); `strip.rs` and
`combine.rs` are under `crates/fair-bioheaders-tools/src/`.

## FS-0 Terms

- **Named paths** of a call: input, output, report, each ledger, patch (`migrate`); input, output
  (strip, combine).
- **Written roles**: output, report, ledgers. **Read roles**: input, patch.
- **Profile**: `replace-only` (`migrate`) or `replace-or-in-place` (strip, combine, the Python
  wrapper's `_replace`).
- **File identity**: Unix `(st_dev, st_ino)`; Windows the volume serial number and file index;
  any other target the canonical path. Taken with symbolic links followed.
- **Folded name**: NFC, upper case, lower case, NFC; invalid UTF-8 bytes (Unix) or unpaired
  surrogates (Windows) kept exactly, each valid run folded (M13.1 "Folding, exactly").
- **Kernel resolution**: a path's `..` and symbolic links resolved by the file system, never by
  string operations (`normalize`, `path.resolve`, `path.join` of link text).

## FS-1 Final-component resolution

A written role's path has its final component resolved while it is a symbolic link, even a
dangling one (it names the file a write creates), up to 40 links in a row; a 41st is an I/O error
("too many levels of symbolic links"). A relative link target is resolved against the link's
directory by the kernel. The link itself is kept: the file it names is replaced.

A written role's path that ends in a separator names a directory. When no directory is there, the call
fails and nothing is written: a host never drops the separator and writes the file before it. (A Java
`Path` has none: `Path.of("in.fa/")` is `in.fa`, and is checked as that.)

## FS-2 Same-file check

Every pair of named paths is compared:

1. Both exist: same when their file identities are equal (hard links, symbolic links and
   `dirlink/..` forms are caught because the kernel resolves them).
2. Neither exists: same when their parents' identities are equal and their folded names are
   equal, on every OS.
3. Neither exists and a parent does not exist: same when the paths, after FS-1 but otherwise
   *as written* (not made absolute, `..` not collapsed), are equal strings, as the engine compares
   them (`crates/fair-bioheaders-tools/src/migrate/paths.rs:264`; migrate.md M13.1, "two paths
   whose strings are equal"). Hosts MUST NOT collapse `..` here (F6).
4. One exists and the other does not: different.

A match is `same-file`, naming both roles (`replace-only`). In `replace-or-in-place` the writers
report an output that is the input as their released invalid-argument error (engine strip:
"output ... is the input file", `strip.rs:1097`, `strip.rs:1114`, `strip.rs:1144`; engine combine:
"Output must differ from the input files", `combine.rs:1773-1774`; Python wrapper: `ValueError`,
`__init__.py:1163-1166`, `__init__.py:1339`, `__init__.py:1370`, `__init__.py:1392`) and name no roles: cases record that error
as result class `same-file` without `roles`. It is checked before anything is opened, and again
right before each later commit (the output's rename; then a ledger; then a report).

## FS-3 Kinds

- `replace-only`: a written role that exists MUST be a regular file (after FS-1); otherwise
  `bad-options`. An input that is not a regular file (directory, FIFO, socket, device) is
  `bad-options`, decided from `stat` *before* the input is opened, so a FIFO with no writer never
  blocks the call. Descriptor paths (`/dev/stdout`, `/dev/fd/N`, `/proc/self/fd/N`) as written roles
  are not regular files: `bad-options`.
- `replace-or-in-place`: an input directory is `bad-options`; an output descriptor path is written
  through in append mode, never replaced; an existing non-regular output (FIFO, device) is written
  through its path (the released strip rule).
- A descriptor path's number is the decimal digits after the prefix, at most `u32::MAX`; anything
  else (empty, non-ASCII digits, larger) is an ordinary path (D5, `strip.rs:1203-1219`).

## FS-4 When the temporary file is created

- `replace-only` (lazy): the temporary file is created only once output is known to be written,
  after pass 1 says the input migrates. A call whose input does not migrate creates nothing and
  needs no writable directory.
- `replace-or-in-place` (the released rule, unchanged): the temporary file is created before the
  output is written (`strip.rs:1160`, `combine.rs:1833`) and deleted on every failure, including a
  rejection found while writing; when a temporary file is used, a failed call leaves none and the
  target unchanged. The in-place fallback (FS-5) and written-through outputs (FS-3) use no
  temporary file and are not all-or-nothing.

## FS-5 The temporary file

- Beside the final target (same directory, so the rename never crosses a file system), named
  `.NAME.fhmigrate-XXXXXX` (`replace-only`) or `.NAME.fhstrip-XXXXXX` (`replace-or-in-place`), with
  `XXXXXX` six characters from `[a-z0-9]` (F7). NAME is the target's final name, cut to at most 64
  characters and 128 bytes so the whole stays within `NAME_MAX`.
- Created with exclusive create (`O_CREAT|O_EXCL`, `wx`, `CREATE_NEW`); on a name collision another
  name is tried, at most 16 times in all, then an I/O error.
- When the target exists, the temporary file gets its permission bits masked with `0o777`: never
  set-user-ID, set-group-ID or sticky (F1). On Windows the read-only attribute is not copied.
  Owner, group, ACLs and extended attributes are not copied.
- When it cannot be created (a read-only directory): `replace-only` is an I/O error and nothing is
  touched; `replace-or-in-place` writes the existing target in place (not all-or-nothing; the
  released rule), or is an I/O error when the target does not exist.

## FS-6 Commit

Flush and sync the temporary file, rename it over the final target, then sync the directory where
the platform allows it (not on Windows; a directory that cannot be synced is not an error). A
failure deletes the temporary file and leaves the target as it was. Dropping or closing an
uncommitted output deletes the temporary file. A write or commit after a commit or close is a
state error (code 5).

## FS-7 Input identity against the opened handle

After opening the input, the identity of the open handle is compared with the identity FS-2 saw.
A difference is `same-file` ("changed identity between the path check and its opening"; the
engine's class, `Engine::migrate_path` in `crates/fair-bioheaders-tools/src/migrate/file.rs`). After pass 1, if
the input path now names another file, the migration's status is the input-changed status, not an error (M12). Before the
commit the output must not now be the opened input (`same-file`). Cases pin the three moments
with the hooks `replace-input-after-check` (`same-file`), `replace-input-between-passes`
(`input-changed`) and `make-output-the-input-before-commit` (`same-file`).

Where a platform gives no identity of an open handle (the JDK's `FileChannel`), the host compares
the path's attributes before and after the open (file key where there is one; else size,
modification and creation times) and states the remaining window in its documentation.

## FS-8 Read-only targets

- Unix: a read-only target in a writable directory is replaced through the rename (as `mv`), and
  the new file keeps its `0o444`-style bits.
- Windows: the rename over a read-only target fails; the result is an I/O error and the target is
  kept. The read-only attribute is never cleared.

## FS-9 Names that are not valid Unicode

Names are kept exactly as the platform gives them. Hosts accept them in their native forms (JS
`Buffer` or `URL` paths, Java `Path`s from the file system); a host that cannot represent a name
exactly refuses it with `bad-options` and never compares a lossy decoding.

## FS-10 Windows

Identity by volume serial number and file index (engine via the `same-file` crate, `cfg(windows)`
only; Java via `Files.isSameFile`; Node via `bigint` `stat` `dev`/`ino`). Where Node's `stat` gives
a wrong or no volume number (libuv 1.49 and 1.50, or 0), the file index alone decides (PR-21): two
files on different volumes with one index are then `same-file`, such as two new files of one name in
the roots of two drives (every NTFS root has the same index). Paths longer than 260 characters, UNC
paths and paths on other volumes follow FS-2 unchanged. The rename is `MoveFileEx` with replace;
another process holding the target open without delete sharing makes it an I/O error and keeps the
target.

An index is valid only while the file is open, so between `migrate_path` and its commit the engine
keeps the input open on Windows; nothing can be renamed over it until then. A file that cannot be
opened is compared by canonical path. A volume that gives distinct files one index (some network
and cloud drives) makes them `same-file`: a refusal, never an overwrite.

## FS-11 What stays racy

Another process replacing a path between a check and the open or rename that follows it. The
rechecks (FS-2 before each commit, FS-7 after the open) narrow the window; they do not close it.
Per platform:

- Unix and macOS (engine, JS): the input is compared by handle (`fstat`), so a
  replaced input is always caught; what stays open is a written role's path replaced between the
  last FS-2 check and the rename (the rename then replaces whatever the path names).
- Windows (engine after D1, JS): as Unix, with identity by volume serial number and file index;
  the rename fails instead while another process holds the target open without delete sharing.
- JDK hosts (Java, every platform): no handle identity, so FS-7 compares the path's attributes
  before and after the open. With a file key (Unix) a replacement is caught unless it reuses the
  same device and inode; without one (Windows) a replacement with the same size, modification
  time and creation time stays undetected. Both windows are stated in the Java host's
  documentation.
- Python wrapper (`replace-or-in-place`): its same-file check is by path (`_same_file`,
  `os.path.samefile`), so what stays open is the window between that check and `os.replace`
  (`_replace`).

## FS-12 Conformance

A writer conforms when it passes every case in `cases.json` that applies to it (its profile, every
tag true on its platform). Cases compare the result class, the roles named (`replace-only` `same-file` only) and the file
system afterwards; message text is not compared. A runner that skips an applicable case fails. The engine's runner is split by the `race` tag
alone: `tests/file_safety.rs` runs every applicable case without it and the in-crate race module
every applicable case with it; each asserts that it ran its whole half.

## Engine changes this contract requires

- FS-3 input kinds for `replace-only`: the engine opens the input before checking its kind
  (`crates/fair-bioheaders-tools/src/migrate/file.rs:1666`, `File::open`, then `is_dir` at line
  1675), so a FIFO with no writer blocks `migrate_path`; it must `stat` first and refuse a non-regular input (F11).
- FS-5 mode bits for `replace-or-in-place`: `strip.rs:1178` and `combine.rs:1853` copy the full
  permissions (F1).
- FS-5 temporary names for `replace-or-in-place`: today `temporary_beside` (`strip.rs:1334`)
  chooses its own name; it moves to the FS-5 form.
- FS-5 name length for `replace-only`: `AtomicOutput`
  (`crates/fair-bioheaders-tools/src/migrate/paths.rs:411-415`) puts the whole target name into the temporary name (name plus 18 bytes), so a valid target name of more
  than 237 bytes makes the temporary name exceed `NAME_MAX` and the call an I/O error (F13). It
  must cut NAME as strip already does (`strip.rs:1341-1354`); migrate.md's `AtomicOutput` text
  (line 1258, "NAME the target's file name") gains the cut.
- FS-5 attempts: `temporary_beside` retries without bound (`strip.rs:1355-1365`); the JS and Java
  hosts retry 100 times; all move to 16.
- FS-10 Windows identity: done in PR-17 (`Identity` and `same_file` in
  `crates/fair-bioheaders-tools/src/fsafe.rs`; F4, F10).

## Host changes this contract requires

- JS (`crates/fair-bioheaders-tools-wasm/js/index.js`), done in PR-18 (the lines are those before
  it): FS-2 rule 3 (lines 2000, 2007); FS-5
  alphabet, attempts and NAME length (lines 2149-2159: mixed case, 100 attempts, and the whole
  target name, so the F13 length limit applies here too); FS-7 class for a replaced input
  (today `bad-options`, lines 1367-1369); FS-9.
- Java, done in PR-19 (the lines are those before it; files under
  `crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/`): FS-2
  rule 3 (`FhMigratePaths.java:123, 130`); FS-5 alphabet, attempts and NAME length
  (`FhAtomicOutput.java:71-82`, the same three gaps as JS); FS-7 class
  (`FhEngine.java:694-702`), the commit check on Windows (`FhEngine.java:655`, F5) and the new-path
  parent identity on Windows (`FhMigratePaths.java:100`, `toRealPath` when there is no file key:
  a canonical path, not FS-10's identity); FS-9
  (`FhMigratePaths.java:103`, where `fold(file.toString())` decodes the name).
- Python wrapper (`crates/fair-bioheaders-tools-python/python/fair_bioheaders_tools/__init__.py`),
  done in PR-20 (the lines are those before it):
  FS-5 mode bits (line 963), FS-3 descriptor numbers (lines 885-898, D5, F8), FS-5 temporary
  name (`tempfile.mkstemp`'s `.NAME.XXXXXXXX.fhstrip.tmp` today, lines 949-951).
