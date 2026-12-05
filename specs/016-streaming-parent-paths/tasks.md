# Tasks: streaming, path-based parent reads (ABI 0.6)

## Phase 1: PR 1, Tools (ABI 0.6)

- [x] T001 Rust: `InputSource`, `ParentSource`, `GenomeSource`; `for_each_chunk`; the `_source` twins of `verify_bytes_keeping_scan` (which goes) and `scan_sequence`; `Engine::verify_parent_links_sources` and `Engine::genome_reference_result_sources`, with the buffer methods delegating to them.
- [x] T002 Rust tests: path == buffer for every parent-link and D-08 parity input; I/O errors (missing, directory: an open and a read failure); mixed sets; gzip/BGZF; an empty file.
- [x] T003 C ABI 0.6: `fh_parent_set_add_file`, `fh_engine_verify_parent_links_file`, file slots in `fh_engine_verify_parent_links` and `fh_engine_genome_reference_result`, `FH_E_IO`; `fhcore.h` regenerated; README; the ABI version asserts and the C smoke test.
- [x] T004 C tests: path == buffer projections; `FH_E_IO`; NULL and invalid arguments.
- [x] T005 PyO3: `str`/`PathLike` targets and parent data; a directory is `ValueError`; `OSError`; README; tests, including a peak-RSS bound for a large parent.
- [x] T006 `TOOLKIT_ABI_TRANSITION: '0.6'`; CHANGELOG; the PR, green CI and a report.

## Phase 2: PR 2, Tools-Python

- [x] T007 `REQUIRED_ABI` 0.6 and the pin at PR 1's merge.
- [x] T008 `verify-links` passes paths; the `size-limit` fallback and `LINKS_BUFFER_LIMIT` go; docs and CHANGELOG; tests in both modes, with the memory measurement.

## Phase 3: PR 3, Tools follow-up

- [x] T009 `TOOLKIT_COMMIT` at PR 2's merge (Tools-Python #34, `a61e185`), `TOOLKIT_ABI_TRANSITION: ''`.
