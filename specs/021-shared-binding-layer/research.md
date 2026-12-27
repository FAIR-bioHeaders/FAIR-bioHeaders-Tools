# Research: Shared binding layer and host file-safety specification

**Feature**: [spec.md](spec.md) | **Plan**: [plan.md](plan.md) | **Date**: 2026-12-23

Every decision below is grounded in the code on `main` at `9bb3d5b` (P12, `v1-p12-wasm`, merged as
Tools#389). References are `path:line` on that commit; short engine names (`strip.rs`,
`combine.rs`, `json.rs`, `yaml.rs`, `value.rs`) are under `crates/fair-bioheaders-tools/src/`.
Nothing was built or run to reach these decisions; the plan's first PR exists to measure what this
file can only reason about.

## R-01 The measuring-allocator oracle

**Decision**: A test-only "room oracle" inside the Wasm module's own allocator
(`crates/fair-bioheaders-tools-wasm/src/abi.rs:44`, `struct Allocator`, through
`crates/fair-bioheaders-tools-wasm/src/oracle.rs`), behind a new `room-oracle` Cargo feature that
release builds never enable (checked as `fault-injection` is today: "Release library has no
fault-injection export", extended to `fh_test_room_*`). It records:

- the live heap bytes, counting each allocation at the size dlmalloc really takes on wasm32
  (`max(16, round_up(size + 4, 16))`: wasi-libc's dlmalloc aligns to 16 on wasm32, measured on
  wasm32-wasip1 with toolchain 1.100.0; plus the alignment when it is over 16); a growing `realloc`
  is counted as old plus new until the old block is freed, since that is its peak; a shrinking
  `realloc` works in place and only frees the tail, so it never counts as a crossing;
- a *segment* for each reservation the Wasm crate makes (`reserve_room`, `reserve_migrate_room`,
  `reserve_document_room`, `reserve_fhgm_room`, `start_room` and the strip-call room of
  `reserve_strip_call`, all through `oracle::try_room`): the export, the reservation's `what`, the
  reserved bytes `b` and the live bytes `L0` at the reservation, until the next reservation or
  the export's stored result. Each export call opens a 0-byte segment first, `what` "no room
  reserved yet", so what a call allocates before its first reservation is measured too; nothing
  is measured between calls (the host's `fh_alloc` and `fh_free`, the emergency block taken back);
- an *engine room*: the engine reserves rooms of its own (`combine::reserve_room`,
  `combine::room::schema_fits`, the strip headroom, `strip::reserve_and_release`, the parent-link
  and FHGM rooms) that the Wasm crate's hooks cannot see, so each marks its block while it is
  held (`fair_bioheaders_tools::room_mark::reserved`, a hidden hook that is an empty inline
  function without the engine's test-only `room-oracle` feature). A marked block taken and given
  straight back raises the open segment's ceiling (the segment's `what` becomes "a room the
  engine reserved" when it had no reservation of its own); any other block, a temporary of any
  size, is measured like the rest;
- a violation when, inside a segment, live bytes exceed the ceiling (`L0 + b`, raised by engine
  rooms): the export, `what`, `b`, the ceiling and the excess. The excess is recorded when it
  happens, so a later engine room cannot cover an earlier peak.

The allocator cannot tell a fallible allocation (`try_reserve`, as FR-012's document buffers
are) from an infallible one, and only an infallible one can trap. A *probe* tells them apart:
`PROVEN` is the live bytes a reservation proved free, an allocation past it is a *crossing*, and
`fh_test_room_probe(k)` refuses the k-th crossing as if memory ended there, and from then on
every block that would take live bytes past where memory then ended (the larger of `PROVEN` and
the live bytes), so a block retried after the emergency block is released meets the memory a
real end of memory would leave. That end holds between calls too: a host buffer past it is
refused (`fh_alloc` returns 0) and the emergency block is not taken back, since granting either
would spend memory a real end never gave and make a later call trap falsely. The tests count a call's crossings on a fresh replay without the
probe, then replay it once per chosen crossing: every crossing when there are at most 48 (the
limit, `FH_WASM_ORACLE_PROBES` / `-Dfhcore.oracleProbes`); else 48 evenly
spaced, the first and the last among them, and for each violation the crossing that first passed its ceiling and the two before it
(the report's `at`), logged as sampled. A trap is an infallible block outside its room (a real
miss); a replay that does not trap must report that its probe fired, or the replay took another
path and the test fails; Probing replays a call
many times, so each process probes the calls of each export and `what` up to a budget (8
calls, `FH_WASM_ORACLE_PROBE_CASES` / `-Dfhcore.oracleProbeCases`) and every call that passes
the largest excess probed so far for it; the T010 review cases are always probed.

Four test-only exports read it: `fh_test_room_violations` (count), `fh_test_room_report` (JSON
lines of the violations, then cleared), `fh_test_room_probe` and `fh_test_room_crossings`. The
Node parity replay (`js/test/parity.test.js`), the eleven sweep parts
(`js/test/api-memory-*.test.js`) and the Chicory parity and sweep tests load the oracle build and
require no unlisted violation after every case and every step. A *known-violations baseline*
(`crates/fair-bioheaders-tools-wasm/tests/data/room-oracle-baseline.json`, keyed by export and
`what`, each entry with `trap`, `max_excess` (a number per host, Node and Chicory, whose tests load larger inputs: the measured
largest excess, on a used and on a fresh instance, and a small margin), `cause` and `fix_in`) holds what the oracle finds on `main` at the phase's start; it may
only shrink, and each move PR deletes the entries it fixes. Both lanes write what they saw,
with the oracle module's digest, and a CI job merges them (files from different modules, left by an
earlier run, are refused): it fails when either lane wrote nothing (the oracle did not run), on an entry
neither saw (stale), and on a `"trap": true` entry that never trapped.

The probes start each call with the emergency block held. A call that spends it while memory
stays full does not get it back (`rearm`), and the next call has nothing to fall back on
(Tools#320). A test therefore called (until PR-11) every result-returning export in that state (38, the list
checked against the module's exports); those that trap must be exactly the baseline's
`spent_block` list. On `main` 37 of the 38 trap, all but `fh_seqcol_stream_finish`,
which allocates nothing infallibly before its document's own check of the block (Tools#320), by when
it can take the block back, and returns its result: it is one gap, in no export in particular, and one guard on entry fixes it (T088).

The phase ends with the baseline empty (SC-002): no
entries at all, fallible ones included, so each entry is removed either by fixing the
allocation or by a room that covers the buffer.

*Amended in PR-11.* 29 entries were left, nearly all of them buffers that grow with the input
and ask for their memory fallibly (`try_reserve`): the call fails cleanly when the growth does, and
a room for it beforehand would double what a call needs, or guess. So the oracle is told of them:

- `room_mark::TryGrow` grows a `Vec` or `String` fallibly and marks the block it got. Only a
  request that could have failed can be marked. The oracle then raises the segment's ceiling to
  the live bytes, *not past them*: the growth pays for itself and nothing else, and any later
  infallible block beyond the room is still a violation (`oracle.rs`'s tests).
- That showed what the entries had hidden: a growth can take the memory the call reserved for its
  small blocks. So where infallible blocks can follow a growth, 8 KiB are reserved and released
  after it (`strip::small_room`, 256 KiB in vital stats), and without them the buffer is given back first
  (`small_room_beside`), so that the error message has its memory. Wasm only.
- Every export begins with a room of a little over 4 KiB (`api::begin_call`): more than the
  emergency block serves, or at full memory the block itself would be taken for it. A call that
  cannot have it is refused having touched nothing (T088's fixed result).
- One real trap was found: the chunked SeqCol was the only stream whose strip stage did not grow
  its header buffer fallibly (on `main` too).

With every call refused before it can spend the emergency block, the `spent_block` test now calls
every export with memory full and the block held: each is refused, and works once memory is free.
Both harnesses assert that the baseline is empty.

Probing no longer starts from an overrun, as there is none: for some cases of every call (Node 8 a
process, and any with half again as many crossings; Java 1) each crossing is refused in turn, and
none may trap. The oracle build also exports `fh_test_room_overrun`, a call that breaks the rule on
purpose: both harnesses require the oracle to report it and the probe to trap there, or an oracle
that had stopped looking would pass everything.

Release identity: without the feature every hook is an `#[inline(always)]` no-op, and the release
module built with `RUSTC_BOOTSTRAP=1 RUSTFLAGS=-Zlocation-detail=none` is byte-identical to the
same build of the base; the code section is identical, and only panic `Location` line numbers
in the data section may differ (the hooks add source lines). PR-02 checks this once, by hand,
against its base built from the same path (Cargo's `-C metadata` depends on the package path);
CI does not repeat it, because every later PR changes the release module on purpose. CI guards
the feature boundary by refusing any `fh_test_room_*` export in the release module.

A native twin is not the primary oracle: on a 64-bit host every pointer and length is twice the
wasm32 size, so a native count over-states trees and would hide real under-counts of byte
buffers' headers. It is kept only as a fast `cargo test` pre-check of the sizing arithmetic
(`binding::room` unit tests), never as the gate.

**Rationale**: the oracle must see the allocator the module really uses, including the emergency
block (`EMERGENCY_BYTES` 64 KiB, released only for requests of at most 4 KiB) and the inflater
hand-off, or it measures something else. A baseline lets the oracle land first and gate at once
without first fixing every estimate. Engine-room detection and the probe were added in PR-02:
without them the strict oracle reported 937 false violations over the parity cases (engine
rooms it could not see, and fallible buffers charged as infallible).

**Alternatives considered**: (a) native counting `#[global_allocator]` in a test binary: cheap but
the wrong sizes (above); (b) gating on the sweeps alone: the sweeps find traps only at the memory
steps they visit, which is how five P12 review rounds each missed a case; (c) making reservations hold an arena
instead of reserve-and-release: changes the allocator's behaviour for every call and the inflater
hand-off's guarantee; out of scope.

## R-02 Where the shared layer lives

**Decision**: A module of the engine crate, `crates/fair-bioheaders-tools/src/binding/`, public
but `#[doc(hidden)]` and named "not part of the stable API" in its module comment and in
`docs/STABILITY.md` once P14 writes it. Submodules: `options` (reading), `document` (the document
walkers and sinks), `failure` (error mapping), `room` (sizing). The Wasm-only act of reserving
(`try_reserve_exact`, `cfg!(target_arch = "wasm32")`) stays in the Wasm crate; the amounts come
from `binding::room`.

**Rationale**: the document builders need fields the engine keeps crate-private on purpose (T054a
item 9 made `container`, `compression` and `operations_applied` private again), and a sixth crate
would add an entry to both lockfiles (`tests/lockfile.rs` checks they agree) and to every notices
check for no gain: all crates are `publish = false`. `#![forbid(unsafe_code)]` holds: the layer
needs none.

**Alternatives considered**: a new `fair-bioheaders-tools-binding` crate (needs the private fields
made public, or duplicated); a Cargo feature on the engine (every binding would enable it anyway).

## R-03 Documents built once: walker and sinks

**Decision**: Each document has one *walker* in `binding::document` that emits it as events
(`begin_object`, `key`, `string`, `number_text`, `bool`, `null`, `end_*`) into a `Sink`. Sinks:

- `Count` (bytes the text will take, exactly, in a given key style);
- `Text` (writes into a buffer allocated fallibly at the counted size, in `snake_case` or
  `camelCase`; the style maps keys exactly as `camel_document` does today,
  `crates/fair-bioheaders-tools-capi/src/lib.rs:5662`, which moves into the layer);
- `PyBuilder`, implemented in the PyO3 crate, building Python objects directly (replacing
  `json_to_py` over a `serde_json::Value`, `crates/fair-bioheaders-tools-python/src/migrate.rs:46`).

Wasm and the C ABI write text; PyO3 builds objects; all three walk the same walker. No
whole-document `serde_json::Value` is built on the text path, so the document's room is the
counted size plus the walker's own bounded working memory (a key-style buffer for the longest key,
a number's text), which `binding::room` states as a constant derived from `size_of` on the target.

**Rationale**: `parentlinks_document` (`crates/fair-bioheaders-tools-wasm/src/api.rs:2602`) already writes by counting then writing
exactly, and it is the one document path no review found short. Trees are what the estimates
(`TREE_NODE = 128`, `value_tree`, `migration_tree`, `report_tree`, `diagnostic_tree`,
`largest_piece`, `lines_room`) tried to bound.

**Alternatives considered**: keep `to_json_value` trees and size them by a second walker over the
same inputs (two codes that must agree: the defect class we are removing).

## R-04 Readers bounded per byte

**Decision**: Before untrusted JSON text is read, `binding::room::read_json(len, node_limit)`
reserves `FIXED + len * PER_BYTE + min((len + 1) / 2 + 1, node_limit + 1) * PER_NODE`, where `PER_NODE` is
the measured worst case per node of the engine's reader on wasm32 (the `Value` enum, an object
member's `(String, Value)` slot, the path string `json.rs` builds per value, and vector doubling
at 3x while it reallocates) and `PER_BYTE` covers decoded strings (never longer than their text)
and their copies. The node count is bounded by the text's length, because every JSON value takes
at least one byte of text: no escape (`\u002c`) or quoting can make the bound smaller than the
truth. A value and what separates it from the next take two bytes, hence the half. The current
delimiter count (`crates/fair-bioheaders-tools-wasm/src/api.rs:2001`, `delimiters`) goes.

Later calls of a stream are sized from the parsed values (as `later_options_room`,
`crates/fair-bioheaders-tools-wasm/src/api.rs:1925`, already does after review round 3), moved into `binding::room::options`.

Three charges P12 kept as safe but generous (Tools#389 PR body) are this decision's targets:
each operation or edit of a stream's later calls charged 8 nodes at 256 bytes plus 64 bytes of
text at 12 bytes a byte (about 2.8 KiB; `crates/fair-bioheaders-tools-wasm/src/api.rs:1931-1940`); each zero an exponent expands to
charged at 12 bytes on every later call (`crates/fair-bioheaders-tools-wasm/src/api.rs:1971-1978`); and junk ledgers given to
`fh_migrate_ledger_merge` charged 256 bytes per node (`crates/fair-bioheaders-tools-wasm/src/api.rs:2460`), so 1 MiB of `[0,...]` reaches
`bad-ledger` only from about 141 MiB free. PR-08 replaces them with plans from parsed values and
lowers each only as far as the oracle proves safe (plan "Over-reservations P12 kept").

**Rationale**: it is a proof, not a tuning; the oracle (R-01) checks the constants.

**Outcome (PR-06)**: `crates/fair-bioheaders-tools/tests/binding_room.rs` measures each reader's
steps under a counting allocator against their plans, on this target's sizes, with inputs built to
outgrow them. What it and the design found:

- *A miss in the Wasm module's room* (unreleased: 0.10.0 has no `migrate`): a pointer of many short
  tokens (`/` 200,000 times, or `/a` 500,000 times) takes two to three times the room reserved for
  it, because the parsed pointer's token vector grows by 24 bytes a token and `options_room` charges
  12 a byte. The module traps if memory ends there. `RoomPlan`'s second step charges the tokens;
  PR-08 fixes the module by moving to it and adds the case to the room tests.
- An error that quotes a long key of control characters takes up to six bytes a byte, in several
  copies, so building needs a plan of its own from the parsed values, not a share of the reader's.
- The bound is generous for long strings: on wasm32 it is about 180 bytes a byte of text until the
  node limit (100,001 nodes, 33.6 MB, from 200 KB of options text), where the module's delimiter
  count reserves about 12.8 MB for 1 MiB that is mostly one ledger string. PR-08 checks that no
  call that fits a capped memory today is refused, and if one is, tightens the bound: counting the
  text's `[`, `{`, `,` and `:` bytes is also a true bound on values (an escape can hide a byte
  inside a string, never one between values), but FR-011 forbids a scan, so it needs a spec change.
- A number's text is built for each event (`Number::json_text`), so a binding that reserves room
  adds the longest one; the first walker's PR (PR-08) plans it.
- `later_calls` is the module's own formula and constants plus the parent of the longest pointer;
  it is measured by the room oracle once PR-08 uses it, not by this test.
- The room for reading the ledgers of the first call stays with the Wasm module until PR-08.

**Amended in PR-08**: the values of a text are bounded by its `[`, `,` and `:`, not by its length.
By length alone a 10 MB ledger, which reads in about 270 MB before the layer, would reserve about
950 MB. The count is a true bound: every value but the first follows one of those bytes in the text
itself, and an escape can hide one only inside a string. It is taken from the very text the reader
reads: a ledger inside an options document is counted when the ledger is read, decoded, never from
the options text (P12's round 3 fault). A value of an array is charged less than a member of an
object. FR-011 stands (no scan an escape can shrink); FR-013, BL-5 and the data model say so.

**Outcome (PR-08)**: the module reads options, ledgers and entries through the layer.

- Each ledger is read in announced steps (`CallStep`), so its room is planned from its own text,
  then from its parsed values. No room is guessed for a ledger inside the options text.
- `later_calls` was the module's formula. Measured (`tests/binding_room.rs`), a call holds at most
  4 bytes a byte of text (12 were charged) in the record, its check and `changes`, and about 1.2 KiB
  an operation on 64 bits (2.8 KiB were charged); it charges those and the slots' sizes. It also
  missed a case: an error quotes a path at up to six times its length, in a message that grows, so
  the longest path is charged that. It charges 512 KiB whatever the options, twice what the engine
  reserves for a chunk.
- What a later call makes from the edited record is not in `later_calls`, since no charge a byte
  bounds it. The review of PR-08 found that 4 bytes a byte did not cover it. The engine
  reserves it where it is made, by its counted size: the written document or header with the
  writer's own memory, the needs of a record that fails its schema (each quotes a value several
  times), and a conflict that only the returned entry has.
- A conflict message was built from texts of its own (each entry's description); it is now
  counted, then written in one piece. An error's copy of the source it had read reserves its room
  too; without it the error document has no `source`.

## R-05 Error mapping in one table

**Decision**: `binding::failure::map(&MigrateError | &EngineError | &VerifyError | ...)` returns
one `Failure { code, reason, message, document: Option<walker> }`. The codes are the C ABI's
`fh_rc` values the Wasm crate already mirrors (`rc::INVALID_ARGUMENT`, `rc::RANGE`,
`rc::INTERNAL`, ...); PyO3 maps codes to its exception classes in one place. Out-of-memory
messages come from `MigrateError::out_of_memory_message()` (D4). The Wasm "document may be absent
near full memory; message cut to its first KiB" rule (`migrate_failure`, `crates/fair-bioheaders-tools-wasm/src/api.rs:1742-1820`) becomes the layer's
rule for every binding that reserves; the cut writer (`Cut`, `crates/fair-bioheaders-tools-wasm/src/api.rs:1822-1842`) moves with it.

## R-06 The 45,000-key slowdown (D6, F2)

**Decision**: The JSON reader's duplicate check (`json.rs:343`, a linear `items.iter().any` per
key) becomes one hash lookup per key: a `HashSet<&str>`-like index over the keys already read,
built only once an object passes 16 members (small objects keep the scan, which is faster and
allocation-free). The duplicate is still the second occurrence, with the same message
(`Duplicate JSON object key: <py_repr>`) and line. The YAML reader already checks with one hash
lookup per key (`yaml.rs:798`, `keys.insert` into a per-mapping `HashSet`), and its test
`duplicate_key_check_is_linear` (`yaml.rs:1964`) is the model for the JSON test. The fix PR measures the remaining cost of 45,000 and 90,000 keys
end to end through `MigrateOptions::from_json` and the Wasm and PyO3 entry points, and names any
other step over 10% of the time (FR-044); object member lookup over `Vec<(String, Value)>` in
options and merge is the next suspect.

**Rationale**: 45,000²/2 ≈ 10⁹ string comparisons is the order of 2 s.

**Outcome (PR-04)**: the index holds member positions by hash and copies no key. Measured on a
development laptop (i7-1165G7, release build), reading an options document with one edit whose
value has 40,000 keys went from 1.8 s to 12 ms. Through PyO3 (`Engine.migrate`, the same shape, other
work running), 45,000 keys went from 3.3 s to 25 ms and 90,000 from 18.8 s to 44 ms; through the Wasm
native projection, 45,000 now take 20 ms and 90,000 45 ms. Other steps on the path (FR-044):

- *Fixed*: the reader built the path of every value (`a.b[2]`, used only to name a non-finite
  number), so many values under a long key were quadratic too: 40,000 values under a 400 KB key
  went from 2.3 s to 10 ms. The path is now built only for the number that is reported.
- *Recorded, not fixed*: applying operations and edits looks each pointer's member up in the
  record's member list. It is over 10% of a migration from about 2,000 operations (about 70% at
  8,000 edits). `yaml_nodes` bounds both the operations and the record: under the default limits
  9,900 edits that each add a member take 0.6 s in all, and the slowest call found (9,900
  additions, then 10,050 replacements or tests of the last member) 1.0 s. It is unbounded only
  for a host that raises `yaml_nodes`.

## R-07 Windows file identity with `same-file` (D1, F4, F10)

**Decision**: `same-file = "1"` under `[target.'cfg(windows)'.dependencies]` in
`crates/fair-bioheaders-tools/Cargo.toml`. `Handle::from_path` gives the identity for
`check_paths` and strip and combine's `same_file` (`strip.rs:1306-1331`, whose size-and-times
heuristic goes); `Handle::from_file` (which takes the `File` by value, so the engine passes a `try_clone` of the
opened input) gives the handle recheck that
`opened_identity` (`crates/fair-bioheaders-tools/src/migrate/paths.rs:121-133`) skips today. Identity becomes one type for
all platforms: Unix `(dev, ino)`, Windows `same_file::Handle` equality (volume serial number and
file index), other targets the canonical path.

Supply chain: `same-file` 1.0.x (MIT or Unlicense) brings `winapi-util` 0.1.x and `windows-sys`
(MIT or Apache-2.0). Both lockfiles gain them (Cargo lockfiles hold every target's packages);
`deny.toml` already allows MIT and Apache-2.0 (`same-file` is `Unlicense OR MIT`), so `cargo deny`
should pass unchanged; the supplemental `cargo-vet` lane is non-gating and has no
`supply-chain/` store (`cargo vet init || true`), so its output is recorded in the PR, not gated; the Windows wheel's notices (`crates/fair-bioheaders-tools-python/THIRD-PARTY-LICENSES.yaml`,
built by `engine-wheels.yml` on `windows-2025`) and the C ABI's notices list them for Windows
artifacts only. The engine's own `#![forbid(unsafe_code)]` is unaffected: the unsafe calls are in
`winapi-util`.

**Alternatives considered**: `windows-sys` directly (needs `unsafe` in the engine: rejected by
D1); waiting for stable `std` file identity on Windows (not on the 0.11.0 timeline).

## R-08 The Windows CI lanes (D3, Q2)

**Decision**:

- *Engine lane* in `.github/workflows/rust.yml`: job `test-windows` on `windows-2025`, needing a
  new `changes-engine` filter (`crates/fair-bioheaders-tools/**`,
  `crates/fair-bioheaders-tools-bundles/**`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`,
  `.github/workflows/rust.yml`, `deny.toml`, and what the tests read outside the crates:
  `examples/**`, `bioheaders/**`, `docs/TERMS.md`, `.gitattributes`), running `cargo test -p fair-bioheaders-tools
  --locked` with the pinned corpora. Checkout runs with `git config --global core.autocrlf false`
  and `core.symlinks true` first: the fixtures are byte-exact and some are symbolic links. The job
  joins `rust-ok` as gating once the triage PR is done (R-13).
- *Host lane* (FR-035) in `.github/workflows/wasm.yml`: job `file-safety-windows` running only the shared
  case set under Node and Java on `windows-2025`, filtered on the hosts' file code
  (`js/index.js`, the Java `core/Fh*Paths*.java`, `FhAtomicOutput.java`, `FhEngine.java`), the
  case data and the runners.

## R-09 The file-safety case set

**Decision**: One JSON file, `crates/fair-bioheaders-tools/tests/data/file-safety/cases.json`,
validated by `contracts/file-safety-cases.schema.json`. Runners:

- Rust: `crates/fair-bioheaders-tools/tests/file_safety.rs` (engine `check_paths`,
  `AtomicOutput`, `migrate_path`, strip and combine path outputs, all public), for every case
  without the `race` tag; the `race` cases run in an in-crate `#[cfg(test)]` module
  (`crates/fair-bioheaders-tools/src/migrate/file_tests.rs`) reading the same file, because the
  engine's race hooks (`tests_hook`, `crates/fair-bioheaders-tools/src/migrate/file.rs:1789`) are
  `#[cfg(test)]` and integration tests cannot reach them. Between them every case runs;
- Node: `crates/fair-bioheaders-tools-wasm/js/test/file-safety.test.mjs`;
- Java: `crates/fair-bioheaders-tools-wasm/java/src/test/java/io/github/fairbioheaders/core/FileSafetyTest.java`;
- Python wrapper: `crates/fair-bioheaders-tools-python/tests/test_file_safety.py` (profile
  "replace-or-in-place" only).

Race cases (input replaced between check and open; input replaced between the passes; output made the
input before commit) use a
test-only hook each host already has a natural place for (JS and Java: a package-private
`beforeOpen` / `betweenPasses` / `beforeCommit` callback; engine: `#[cfg(test)]` hooks in `migrate/file.rs`;
Python: monkeypatching `os.stat`/`os.replace` as the wrapper module sees them).

## R-10 Names that are not valid UTF-8 (Q5)

**Decision**: JS accepts `string | Buffer | URL` paths for `checkPaths`, `AtomicOutput.create` and
`migrateFile`, passes them to `node:fs` unchanged, and folds a new name only when it is valid
UTF-8 (a `Buffer` that is not is compared byte for byte, as the engine keeps invalid runs exactly).
Java uses `Path` as given; a name whose `toString()` does not round-trip to the same `Path`
(`Path.of(p.toString()).equals(p)` fails) is `bad-options` before any comparison, so the lossy
`fold(file.toString())` (`crates/fair-bioheaders-tools-wasm/java/src/main/java/io/github/fairbioheaders/core/FhMigratePaths.java:103`; `fold` itself at line 147) never
compares replaced characters.
Cases tagged `non-utf8` run on Linux only (macOS refuses such names; Windows has unpaired
surrogates instead, tagged `windows-surrogate`, engine only).

## R-11 One engine writer, two profiles (Q3, F1, F7)

**Decision**: `migrate/paths.rs` becomes the engine's only file-safety module (renamed
`src/fsafe.rs`, re-exported where `migrate` exports it today). `AtomicOutput::create_with(target,
Profile)` where `Profile::ReplaceOnly` is today's `migrate` rule and `Profile::ReplaceOrInPlace`
is strip and combine's (in place when the directory is not writable and the target exists;
descriptor paths written through). `temporary_beside` (`strip.rs:1334`) and the two
`set_permissions(meta.permissions())` calls (`strip.rs:1178`, `combine.rs:1853`) go. Mode bits:
`& 0o777` everywhere (F1); on Windows the read-only attribute is not copied to the temporary file.
Temporary names: `.NAME.fhmigrate-XXXXXX` for `ReplaceOnly`, `.NAME.fhstrip-XXXXXX` for
`ReplaceOrInPlace`, `XXXXXX` from `[a-z0-9]` in every host (F7). Released strip and combine
behaviour is otherwise unchanged; the case set pins it before the refactor (the cases land first).

## R-12 Interface and ABI versions

**Decision**: C ABI stays 0.8: no symbol, struct or document byte changes, except that strip and
combine outputs stop inheriting set-user-ID bits (a file-system effect, not an ABI change). Wasm
stays 0.12 unless a move PR finds it must change a document's bytes; then that PR bumps to 0.13
with the JS and Java hosts and `specs/017-wasm-core/contracts/wasm-interface.md`. The JS package's
new `Buffer`/`URL` path acceptance is a package API addition, not an interface change. Every move
PR proves byte identity by diffing the `FH_WASM_CASES` output of its base and head (quickstart
step 4); the parity replay alone cannot, since both sides change together.

## R-13 First Windows run is a triage

**Decision**: The engine's test suite has never run on Windows. The lane lands first as
non-gating (`continue-on-error`) with a triage list
(`specs/021-shared-binding-layer/windows-triage.md`, created by that PR), then D1 and the triage
fixes make it pass, and the D1 PR makes it gating in `rust-ok`.

## R-14 Review protocol (the bug hunt)

**Decision**: Every move PR gets an independent review scoped to "find bugs in this binding's
error and memory paths, compare with the engine", not "check the refactor". Model tiering per the
maintainers' practice: Fable for the oracle, the layer, each binding move and D1 (high-risk engine
or memory paths), including PR-09 (it changes released Wasm 0.10 behaviour: duplicate engine-option keys are refused); Sonnet for the docs, CI-only and host-test PRs. Findings are fixed in the PR,
including low ones, or filed and named in the PR. One PR open at a time; the next is prepared
locally and pushed after the previous merges.

## R-15 Engine options in Wasm (F3)

**Decision**: `engine_new` (`crates/fair-bioheaders-tools-wasm/src/api.rs:236`, `serde_json::from_slice`) reads through
`binding::options::engine` on the engine's JSON reader: duplicate keys refused
(`FH_E_INVALID_ARGUMENT`, as an unknown key is today), the read room reserved first. This changes
released Wasm 0.10 behaviour for a document with a duplicate key (accepted, last wins, before), so
it is listed in `crates/CHANGELOG.md` as a fail-closed fix under constitution III; see the plan's
risk 2.

**Outcome (PR-09)**: the options text was the smaller part. Building the engine took about 2.4 MiB of
infallible blocks with no room reserved, whatever the options say. The layer's last step now plans
both (`RoomPlan::build_engine`: 2.75 MiB and the options' own texts), after the options are checked.
A first engine grows the module's memory by 2.8 MiB (2.5 MiB before); a second one by the same as
before. The room is one block, and the hole a freed engine leaves (2.4 MiB) is smaller: a host that
frees an engine and makes another while a later one lives grows once more, by 2.75 MiB, and then no
further. Accepted: room in pieces that fit the hole would not promise the engine's largest blocks.

## R-16 Combine's expanded-zero count (F14)

**Decision**: Combine's room (`record_size`, `combine.rs:615`; `count_nodes`, `combine.rs:643`)
counts expanded zeros with `Number::canonical_zeros` (`value.rs:840`), the exact rule P12 review
round 5 added for `Number::text_bytes_bound`, and the `pub(crate)` `Number::expanded_digits`
(`value.rs:772-806`) loses its last production callers (the `value.rs` tests that compare it with
the pre-#307 implementation, `value.rs:1516-1522`, go with it, or keep it `#[cfg(test)]`). Its estimate from the
mantissa's bits is at most one digit high, so `9e999` (1 digit + 999 = 1,000, which `canonical`
expands) is judged past the 1,000-digit cutoff and counted as 0 zeros: an under-count, the one
direction a reservation must never err in. Charges may rise by up to 999 zeros ×
`PER_EXPONENT_DIGIT` (3 bytes) per edge number, so combine's reservation sweeps, which assert
exact edges, are re-measured in the same PR (PR-10) and their pinned edges updated with the
measured values in the PR description. The check at `combine.rs:3683-3687` compares the text
estimate with `canonical_zeros` and gains the round-5 edge numbers (`9e999`, `8e999`,
`-9.9e998`, `9e998`, `-8e999`, `9.99e997`, `9e-1000`, `-9e-999`).

**Rationale**: two counts of one rule drift (the defect class R-03 removes); `canonical_zeros`
mirrors `canonical_of` and is already tested against the built text.

**Alternatives considered**: fixing `expanded_digits` by counting decimal digits exactly (a third
copy of the rule).

**Outcome (PR-10)**: `count_nodes` counts `canonical_zeros`; its callers charge the mantissa's digits
with the header's or the metadata's bytes. `record_size` does not follow the decision literally:
nothing else charges a number's digits there, and `canonical_zeros` is 0 for `0.` and 900 digits,
where `expanded_digits` gave 900. It charges `Number::text_bytes_bound` (the source text, the digits
and the zeros), which also ends its under-count of a long integer (32 bytes before). The edge
numbers cannot show F14 through a binding: a number of 1,000 digits before the point is over binary64,
so R13 refuses it before the count, and with the rule put back the round-5 combine cases report no
overrun. The unit test of FR-018 is the guard. No pinned sweep edge moved.

Found on the way (PR-10 reviews): the room for checking a record did not count what a message's
escapes add to a text it quotes (`escaped_room`), and nothing reserved the tokens `saphyr-parser`
queues for a flow collection that may be a key (`yaml_queue`, held against the parser's own
allocations by `tests/binding_room.rs`). Both trapped with memory nearly full, before this PR too.
The room a call begins in must be larger than the allocator's emergency block serves: at full
memory 4 KiB came from that block, and the call's next buffer took the rest of it.
