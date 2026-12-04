# Feature Specification: streaming, path-based parent reads (ABI 0.6)

**Feature Branch**: `p14-streaming-parent-paths` (Tools), `p14-engine-streaming-links` (Tools-Python)
**Created**: 2026-12-04
**Status**: Draft
**Input**: Tools#214, follow-up from the review of Tools-Python #30 (finding 7) and
Tools-Python specs/009's follow-up list. Engine-mode `verify-links` takes the
target and every parent as in-memory buffers, so its memory grows with the
input. With a 174 MiB FASTA parent, peak RSS is 221 MB in engine mode and
36 MB on the Python path. Let the engine read the target and the parents by
path, streaming them, and route the toolkit through that. Claim 7418500470.

## Clarifications

### Session 2026-12-04

- Q: Does a path change any verdict? → A: No. A path is read through the same
  `Verify` stream and kept scan as a buffer, in 1 MiB chunks, so the report,
  every `ParentRow` (its `report` and `reference`) and every D-08 result are
  identical to the buffer call on the file's bytes. Parity tests check this.
- Q: An unreadable path? → A: The call fails: `EngineError::Io` in Rust,
  `FH_E_IO` with the error's message in C, `OSError` in Python. No partial
  report is returned. That matches the buffer API, where the caller reads the
  file and sees the error itself. A toolkit falls back to its own reader
  (`unreadable`), which then reports the reference error text.
- Q: Does adding a file to a parent set read it? → A: No. The path is copied,
  and every call that reads the set opens and reads it once, then closes it
  before the call returns. A set can be reused; each call sees the file as it
  is then.
- Q: A FIFO or another non-regular file? → A: The engine reads whatever the
  path opens, to its end. It does not check the file type. A caller that must
  read the input again (a toolkit falling back) keeps such inputs off this
  route.
- Q: The target as well as the parents? → A: Yes. The target can also be a path
  (`fh_engine_verify_parent_links_file`), because a large target costs
  memory in the same way.
- Q: Path encoding? → A: In C, path bytes are taken as given on Unix (an
  `OsStr`) and must be UTF-8 elsewhere (`FH_E_INVALID_ARGUMENT` otherwise).
  In Python, a `str` or `os.PathLike` is a path, as for `strip` and `combine`;
  `bytes` stays a buffer.
- Q: ABI? → A: New C symbols mean ABI 0.6, so the three-PR procedure applies
  (release/ENGINE-RELEASE.md, "Changing the ABI"). Every 0.5 symbol, constant
  and behaviour is unchanged.

## User Scenarios & Testing

### User Story 1: a wrapper verifies parent links of large files by path (P1)

A C, Rust or Python wrapper names the target and the parent files by path and
gets the same `ParentLinkReport` it would get by passing their bytes, while
holding no more than a chunk of any file at a time.

**Acceptance**: for every input of the parent-link parity tests (including
gzip and BGZF parents, GFA, GFF3 and FHP parents, and refused parents), the
path call and the buffer call give identical projections in Rust, C and
Python. With a 174 MiB parent, peak RSS stays within a small bound over the
baseline.

### User Story 2: D-08 genomes by path (P2)

`genome_reference_result` reads genomes from paths too (Rust and C, through
the same parent set), with identical results.

### User Story 3: the toolkit's engine-mode `verify-links` uses as little memory as its Python path (P1, Tools-Python)

Under `BIOHEADERS_ENGINE=rust`, `verify-links` passes paths, so its memory is
close to the Python path's. The `size-limit` fallback for `verify-links`
goes away. Standard input and non-regular inputs still take the Python
path, and the output is unchanged in both modes.

### Edge cases

- A path that does not exist, is a directory, or cannot be read.
- A file that changes between two calls on the same set.
- A gzip or BGZF parent read by path; a truncated gzip file.
- A label that differs from the path (the label is display text only).
- An empty file.
- Undecodable path bytes (Unix) or non-UTF-8 C path bytes (Windows).
- Mixed sets of buffer and file parents.

## Requirements

- **FR-001**: Additive ABI 0.6. Every 0.5 symbol, constant and behaviour is unchanged. `TOOLKIT_ABI_TRANSITION: '0.6'` is set in the same PR.
- **FR-002**: Rust `InputSource::{Bytes, Path}`, `ParentSource`, `GenomeSource`, `Engine::verify_parent_links_sources` and `Engine::genome_reference_result_sources`. The buffer methods are unchanged and delegate to them.
- **FR-003**: C `fh_parent_set_add_file` and `fh_engine_verify_parent_links_file`. `fh_engine_verify_parent_links` and `fh_engine_genome_reference_result` read file slots. An I/O failure is `FH_E_IO`.
- **FR-004**: Python `Engine.verify_parent_links` takes a `str` or `os.PathLike` target, or parent data, as a path. A directory is `ValueError`, and an I/O failure is `OSError`.
- **FR-005**: The parity tests compare a path call with the buffer call over every parent-link and D-08 parity input, in Rust, C and Python.
- **FR-005a** (review of #283): a path must name a regular file; a directory, FIFO, device or socket is refused unread (`InvalidArgument`, `FH_E_INVALID_ARGUMENT`, `ValueError`), so no call can block on a pipe or read a device forever. Parent links open every file before reading any; D-08 opens genomes in order, as the reference does. The C verify functions keep 0.5's argument order and clear `*out` on every failure. `EngineError::Io` carries the OS error and the path, and Python raises `OSError(errno, strerror, filename)`. Python's `genome_reference_result` opens each genome once and passes only regular files by path.
- **FR-006**: Memory: a path is read in 1 MiB chunks and never held whole. A test bounds peak RSS for a large parent.
- **FR-007** (Tools-Python): `REQUIRED_ABI` 0.6; engine-mode `verify-links` passes paths; the `verify-links` `size-limit` fallback and `LINKS_BUFFER_LIMIT` go; traced fallbacks are otherwise unchanged.

## Success Criteria

- **SC-001**: The path and buffer projections are identical for every parity input.
- **SC-002**: Engine-mode `verify-links` on a 174 MiB parent peaks within 1.5 times the Python path's RSS (36 MB today).
- **SC-003**: CI is green on each of the three PRs.
