# Windows triage: the engine's tests on `windows-2025`

Research R-13. The engine's test suite had never run on Windows before PR-03. The `test-windows`
job in `.github/workflows/rust.yml` runs it without gating; its summary and its
`rust-windows-tests` artifact list every failure (`--no-fail-fast`). Each failure gets a row here
with its cause and the PR that fixes it. PR-17 (T069) fixes or files what remains and makes the
job gating.

## First run

2026-12-25, Tools#393, commit `28e145a`, Actions run 51721343327: 626 tests passed, none failed,
none were ignored. The job took 16 minutes. No failure needs a fix before the job can gate.

| Test | Cause | Fixed in |
| --- | --- | --- |
| (none) | | |

## What the pass does not cover

These 13 tests are `cfg(unix)` and do not run on Windows:

- `migrate::file_tests`: `a_directory_input_that_cannot_be_opened_is_bad_options`,
  `a_read_only_directory_is_an_io_error_and_the_output_is_untouched`,
  `a_symbolic_link_output_has_its_target_replaced`,
  `an_input_replaced_by_a_rename_between_the_passes_is_input_changed`,
  `an_output_that_becomes_the_input_is_same_file`
- `migrate::paths::tests`: `a_fifo_target_and_a_link_loop_are_refused`,
  `a_link_to_the_directory_is_the_same_directory`,
  `a_read_only_directory_is_an_io_error_and_nothing_is_touched`,
  `atomic_output_copies_only_the_permission_bits`, `atomic_output_follows_a_link_and_keeps_it`,
  `distinct_names_that_are_not_utf8_are_different_files`
- `tests/targeted.rs`: `validate_path_does_not_wait_on_an_open_pipe`
- `tests/validate_whole.rs`: `validate_whole_path_reads_what_verify_path_reads`

Some tests that do run also leave out their Unix part, such as the hard and symbolic links in the
path checks and the FIFO and devices in `genome_reference_parity.rs`. So this run does not test
Windows file identity (hard links, the check of an opened input). PR-17 adds it with its own
`cfg(windows)` tests (D1, T064 to T066).
