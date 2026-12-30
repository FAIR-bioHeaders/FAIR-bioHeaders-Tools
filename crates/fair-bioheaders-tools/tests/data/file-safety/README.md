# File-safety cases

`cases.json` states the rules of
[host-file-safety.md](../../../../../specs/021-shared-binding-layer/contracts/host-file-safety.md)
as data; its schema is `file-safety-cases.schema.json` beside that contract. Every host that writes
files runs the same cases. This page says how a runner reads one.

## Running a case

1. Make an empty directory and do the `setup` steps in order. A name is relative to that directory
   and joined as written (`..` is not collapsed). An `{"absolute": ...}` name is used as it is.
2. Note every file's bytes, mode and link text: `unchanged` compares with this.
3. Make the call, with the `hook` at its moment (FS-7) when there is one. A replaced input is a new
   file with the same bytes, renamed over the input (on Windows after the old one is moved away:
   nothing is renamed over an open file there).
4. Compare the result, the roles (in any order) and the `fs` assertions. Whatever the case says, no
   temporary file may be left anywhere in the directory.

## Calls

| `op` | What the runner does |
| --- | --- |
| `check-paths` | the path check alone |
| `atomic-write` | write `bytes` to `target` and commit, or drop the output when `commit` is false. In a `both` case each profile uses its own writer |
| `migrate-file` | migrate `input` to `output` and commit. When `input` is a regular file the runner first writes a FASTA into it, in place: one that migrates, or one that is already current when `migrates` is false |
| `write-output` | write `bytes` to `target` from `input`, or from a file of the runner's own when the case names none. Every `bytes` is a FASTA without a header, so stripping gives it back |

- `bytes` on the target is what the call wrote. A combined file has its header before them.
- `bytes` on a FIFO is what a reader at its other end received.
- `mode` is compared with the set-user-ID, set-group-ID and sticky bits.
- `/dev/stdout` depends on the process: run such a case in a child whose standard output is a pipe.
- A call that waits for a FIFO's other end has failed. Let it go after a while and say so.

A case applies when its profile is the writer's and every tag holds. A runner runs every case that
applies; skipping one is a failure. `unicode-version-sensitive` cases expect the newest Unicode
tables; a host with older ones records what it gives.

## `expected-fail.json`

What the Rust engine does not do yet: the `case`, the `writer`, the finding (`F-n`, spec 021) and,
when only one platform shows it, `on` (`linux`, `macos`, or `root`: a Unix user whom permission
bits do not hold, whose writes also keep a set-user-ID bit the kernel clears for others). An entry that passes fails the run, so the file only
shrinks. `temporary-name` is a check of the Rust runner's own.

## `descriptor-numbers.json`

The number a descriptor path names on Unix, or null for an ordinary path (FS-3). Read by the engine's
own test and the Python wrapper's. `digit` is appended `times` times to `path`.
