# Windows triage: the engine's tests on `windows-2025`

Research R-13. The engine's test suite had never run on Windows before PR-03. The `test-windows`
job in `.github/workflows/rust.yml` runs it without gating; its summary and its
`rust-windows-tests` artifact list every failure (`--no-fail-fast`). Each failure gets a row here
with its cause and the PR that fixes it. PR-17 (T069) fixes or files what remains and makes the
job gating.

Known before the first run:

- The engine and all its tests compile for `x86_64-pc-windows-msvc` (`cargo check --tests`).
- Tests under `cfg(unix)` (symbolic links, inodes, permissions) do not run on Windows, so a pass
  here says nothing about them. Windows file identity is D1 (T064 to T066, PR-17).

## Failures

First run: not run yet (PR-03's draft fills this in).

| Test | Cause | Fixed in |
| --- | --- | --- |
