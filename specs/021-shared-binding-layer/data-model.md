# Data model: Shared binding layer and host file-safety specification

**Feature**: [spec.md](spec.md) | **Research**: [research.md](research.md)

Internal types (Rust module `fair_bioheaders_tools::binding`, `#[doc(hidden)]`, not stable API)
and test data (the room-oracle baseline, the file-safety cases). Names are the plan's working
names; the move PRs may rename them in review.

## Binding layer

### KeyStyle

| Value | Used by | Rule |
| --- | --- | --- |
| `Snake` | Wasm, PyO3 | keys as the engine names them |
| `Camel` | C ABI | each `snake_case` key mapped exactly as `camel_document` maps it today (`crates/fair-bioheaders-tools-capi/src/lib.rs:5662`); values never rewritten |

### Sink (trait) and walkers

- Events: `begin_object`, `key(&str)`, `content_key(&str)` (never re-cased), `end_object`, `begin_array`, `end_array`, `string(&str)`,
  `number_text(&str)` (the engine's exact number text), `bool`, `null`.
- Implementations: one private JSON writer with a style, run by `count` (bytes) and by `write`
  (a buffer allocated fallibly at `count`'s result; a different second pass is a bug,
  `debug_assert`), and `PyBuilder` (PyO3
  crate).
- Validation: a walker emits the same events for every sink (a test walks each document into
  `count` and `write` and checks that they agree for every parity case's document).
- Walkers (one per document): engine report, header report, parent-link document, FHGM document,
  combine/strip/convert written and rejection documents, SeqCol, vital stats, M9 migrate document,
  M9.2 error document, ledger-merge result.

### Failure

| Field | Type | Rule |
| --- | --- | --- |
| `code` | `fh_rc` value (`i32`) | from the one mapping table (research R-05) |
| `reason` | `Option<&'static str>` | the M6.5 usage code, or `"sequence-changed"` and the other existing stream reasons |
| `message` | `String` | the error's `Display`; cut to 1 KiB with `" [cut: memory ran out]"` when even its room does not fit |
| `document` | `Option<walker>` | present unless its room does not fit (Wasm) |

### RoomPlan

| Field | Meaning |
| --- | --- |
| `what` | the reservation's purpose text, as in today's messages ("read the migrate options") |
| `bytes` | the reserved upper bound |
| `basis` | `Counted` (exact, from `document::count`), `PerByte { len, values, node_limit }` (reader bound), `Values` (from parsed values) |

Rule: a `RoomPlan` built from raw text uses only its length and the count of its `[`, `,` and `:`,
and only of the text the reader is about to read (FR-011, research R-04).

## Room oracle (test-only)

### Segment

`{ export, what, reserved: u64, live_at_start: u64, ceiling: u64, peak: u64, crossing: u64, at:
u32, engine_rooms: u32 }`. Live bytes are counted at dlmalloc's wasm32 chunk size
(`max(16, round_up(size + 4, 16))`, plus the alignment when over 16). Each export call opens a
segment of 0 bytes, `what` "no room reserved yet"; each reservation closes the open one and opens
its own. `ceiling` starts at `live_at_start + reserved` and is raised by each engine room (a block
the engine marks through `room_mark::reserved`, taken and freed with no allocator call between);
`what` becomes "a room the engine reserved" when an engine room raises a segment with no
reservation. A violation when live bytes pass the ceiling; its `excess` is recorded when it
happens (`peak - ceiling` at that time), so a later engine room cannot cover it; `at` is the
crossings counted when it first happened. A shrinking `realloc` is in place and never counts.

### Violation (`fh_test_room_report`, one JSON line each)

`{ export, what, reserved, live_at_start, ceiling, peak, excess, crossing, at, engine_rooms,
count }`, merged by export and `what` (largest excess kept, `count` the number merged), then a
`{"dropped": n}` line when the fixed table overflowed (a failure).

### Probe

`PROVEN`: the live bytes a reservation proved free. A *crossing*: an allocation past `PROVEN`.
`fh_test_room_probe(k)` refuses the k-th crossing (`k < 0`: none), and every later block past
where memory then ended (the host's `fh_alloc` and the emergency block taken back between calls
included); `fh_test_room_crossings` counts the crossings since the probe was set
and says whether it fired. Under the probe, a trap means an infallible allocation outside its
room (a real miss); `FH_E_RANGE` means a fallible one.

### Baseline file

`crates/fair-bioheaders-tools-wasm/tests/data/room-oracle-baseline.json`:

```json
{ "version": 1, "entries": [ {
  "export": "fh_migrate_stream_new", "what": "migrate with these options",
  "trap": false, "max_excess": {"node": 65536, "chicory": 65536}, "fix_in": "PR-08",
  "cause": "Real under-count, no trap: empty options reserve 0 bytes, ..." } ] }
```

| Field | Meaning |
| --- | --- |
| `export`, `what` | The key: the export and the room's `what` (or "a room the engine reserved"). |
| `trap` | `true` when a probe of the entry traps (a real miss allowed until `fix_in`); `false` makes any trap under the probe fail. |
| `max_excess` | The largest excess allowed in bytes on each host (`node`, `chicory`): the measured largest and a small margin, so growth fails. |
| `cause` | Why the entry exists: fallible buffer, under-count or oracle artefact, and what was probed. |
| `fix_in` | The PR that removes the entry (PR-08, PR-09, PR-10 or PR-11). |

`spent_block` (`[{ export, fix_in }]`) lists the exports that trap when called with the emergency
block spent and memory full; the Node test requires exactly these. Empty from PR-08 on.

Since PR-11 the file is empty and the harnesses require it to be, so any violation fails.

Rules until then: a violation not listed, or past its entry's `max_excess`, fails the run; a trap under the
probe fails unless its entry says `"trap": true`, and a `"trap": true` entry that never traps
fails the CI check; an entry neither the Node nor the Chicory lane saw fails the CI check ("stale
entry: delete it"; `ci/room-oracle-check.mjs`, which also fails when either lane wrote nothing);
the file may only shrink, and it must be `{"version":1,"entries":[],"spent_block":[]}` by PR-11, with no entries
at all: fallible ones are removed too, either by fixing the allocation or by a room that covers
the buffer.

## File safety

### Profile

| Profile | Writers | In place when the directory is not writable | Descriptor paths | Temporary name |
| --- | --- | --- | --- | --- |
| `replace-only` | `migrate` (engine, JS, Java) | never (I/O error, nothing touched) | refused (`bad-options`) | `.NAME.fhmigrate-XXXXXX` |
| `replace-or-in-place` | strip, combine (engine), Python wrapper `_replace` | yes, when the target exists | written through | `.NAME.fhstrip-XXXXXX` |

### FileIdentity

| Platform | Existing file | New path |
| --- | --- | --- |
| Unix | `(st_dev, st_ino)` of the path, links followed | (parent identity, folded name) |
| Windows | volume serial number and file index (`same-file::Handle`) | (parent identity, folded name) |
| other | canonical path | (canonical parent, folded name) |

Folded name: NFC, upper case, lower case, NFC (M13.1); invalid UTF-8 bytes or unpaired surrogates
kept exactly.

### FileSafetyCase

Defined by [contracts/file-safety-cases.schema.json](contracts/file-safety-cases.schema.json).

| Field | Rule |
| --- | --- |
| `id` | unique, kebab-case |
| `rule` | the contract rule it pins (`FS-n`) |
| `profile` | `replace-only`, `replace-or-in-place` or `both` |
| `tags` | subset of `unix`, `linux`, `macos`, `windows`, `non-utf8`, `windows-surrogate`, `needs-symlink-privilege`, `race`, `root-skips` (a case that cannot hold as root: read-only directories), `unicode-version-sensitive` (F9) |
| `setup` | ordered steps: `dir`, `file {bytes, mode}`, `symlink {to}`, `hardlink {to}`, `fifo`, `device` (a link to `/dev/null`), `chmod`, `readonly-attr`; a name may be `{absolute}` for descriptor and device paths |
| `call` | one of `check-paths {roles}`, `atomic-write {target, bytes, commit}`, `migrate-file {input, output, migrates}`, `write-output {target, bytes}` (profile `replace-or-in-place`) |
| `hook` | optional race step: `replace-input-after-check`, `replace-input-between-passes`, `make-output-the-input-before-commit` |
| `expect.result` | `ok`, `bad-options`, `same-file`, `io` (code 6), `state` (code 5), `input-changed` (a `migrate` status, FS-7) |
| `expect.roles` | for a `replace-only` `same-file`: the two roles named, order-free (none for `replace-or-in-place`) |
| `expect.fs` | assertions after the call: `bytes`, `mode` (all of `0o7777`, so a set-user-ID, set-group-ID or sticky bit left is a failure), `is_link`, `link_to`, `exists`, `no_temporary` (no `.*.fh*-??????` beside the target), `unchanged` (the schema's names) |

State: a case is *applicable* to a runner when its profile is the runner's and every tag holds on
the runner's platform; an applicable case that the runner skips fails the run (SC-007).
