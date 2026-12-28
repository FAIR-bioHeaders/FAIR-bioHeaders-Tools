# Windows triage: the engine's tests on `windows-2025`

Research R-13. The engine's test suite had never run on Windows before PR-03. The `test-windows`
job in `.github/workflows/rust.yml` runs it; its summary and its `rust-windows-tests` artifact
list every failure (`--no-fail-fast`). Each failure has a row here with its cause and the PR that
fixes it. The job gates since PR-17 (T069): `rust-ok` needs it, and accepts a skip only when
nothing under its path filter changed.

## First run

2026-12-25, Tools#393, commit `28e145a`, Actions run 51721343327: 626 tests passed, none failed,
none were ignored. The job took 16 minutes. No failure needs a fix before the job can gate.

| Test | Cause | Fixed in |
| --- | --- | --- |
| (none) | | |

## The file-safety table

2026-12-27, Tools#407, commit `299069c`, Actions run 52197530702: 656 tests passed and one failed,
`every_case_that_holds_here_passes` (`tests/file_safety.rs`), in four cases of the table.

| Case | Cause | Fixed in |
| --- | --- | --- |
| `hard-link` (`check_paths`) | the identity was the canonical path (F4) | PR-17 (T065) |
| `migrate-over-the-input-by-hard-link` (`migrate_path`) | the same, and the opened input was not checked again | PR-17 (T065) |
| `write-through-a-link-keeps-it` (`combine_path`, `strip_path`) | the test: it wrote the link's text with `/`, which Windows does not follow | PR-17 (the runner writes `\`) |

## What the first run did not cover

These 13 tests were `cfg(unix)` and did not run on Windows:

- `migrate::file_tests`: `a_directory_input_that_cannot_be_opened_is_bad_options`,
  `a_read_only_directory_is_an_io_error_and_the_output_is_untouched`,
  `a_symbolic_link_output_has_its_target_replaced`,
  `an_input_replaced_by_a_rename_between_the_passes_is_input_changed`,
  `an_output_that_becomes_the_input_is_same_file`
- `migrate::paths::tests` (`fsafe::tests` since PR-16): `a_fifo_target_and_a_link_loop_are_refused`,
  `a_link_to_the_directory_is_the_same_directory`,
  `a_read_only_directory_is_an_io_error_and_nothing_is_touched`,
  `atomic_output_copies_only_the_permission_bits`, `atomic_output_follows_a_link_and_keeps_it`,
  `distinct_names_that_are_not_utf8_are_different_files`
- `tests/targeted.rs`: `validate_path_does_not_wait_on_an_open_pipe`
- `tests/validate_whole.rs`: `validate_whole_path_reads_what_verify_path_reads`

Some tests that did run also left out their Unix part, such as the hard and symbolic links in the
path checks and the FIFO and devices in `genome_reference_parity.rs`. PR-17 runs the hard links,
the symbolic links and the check of an opened input on Windows too (D1, T064 to T066). FIFOs,
devices and permission bits have no Windows counterpart in these tests.
