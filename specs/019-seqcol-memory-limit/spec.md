# Feature Specification: SeqCol's own memory limit, `seqcol_memory_bytes` (ABI 0.7, Wasm interface 0.5)

**Feature Branch**: `seqcol/separate-limit` (Tools)
**Created**: 2026-12-09
**Status**: Draft
**Input**: Maintainer decision (Adam and David, 2026-12-09). The SeqCol
collection is charged against the general `in_memory_decompressed_bytes`
limit (1 GiB), which holds about 3.6 million records with typical 16-25-byte
names. Give the collection its own limit kind, default 2 GiB (2^31 bytes,
about 7 million such records), with a clean limit result when it is
exceeded, not a crash.

## Clarifications

### Session 2026-12-09

- Q: The name? → A: `seqcol_memory_bytes` (`LimitKind::SeqColMemoryBytes`, C
  `FH_LIMIT_SEQCOL_MEMORY_BYTES`): a memory budget in bytes, in the style of
  `in_memory_decompressed_bytes`. The first draft (#309, 24fee64) called it
  `seqcol_bytes`, renamed on review before any release because that name is
  already `Engine::seqcol_bytes`, `fh_engine_seqcol_bytes` and the Wasm
  `fh_seqcol_bytes`, where `_bytes` means "from a byte buffer", and because
  the limit bounds memory, not an input's size. Its diagnostic is
  `LIMIT.seqcol-memory-bytes`, in the style of `LIMIT.header-bytes`, appended to
  the registry (codes are append-only) with the layer of the code it
  replaces for SeqCol (`framing`) and severity `error`.
- Q: Numbering? → A: Appended to `LimitKind::ALL` (index 10), so the C
  ABI's kinds 0-9 keep their meaning and `provenance.limits_applied` lists
  one more entry, last.
- Q: What does `in_memory_decompressed_bytes` still bound on the SeqCol
  path? → A: Only what it bounds on every path: the FHR header lines the
  strip stage holds before the collection starts (`LIMIT.in-memory-decompressed-bytes`
  from the framer, unchanged). It no longer bounds the collection, and
  `seqcol_memory_bytes` bounds nothing else: verify, strip, combine, convert and
  every other path give byte-identical results and diagnostics.
- Q: What does the limit count? → A: Unchanged: `seqcol::RECORD_BYTES`
  (256) per record plus twice each name's bytes as JSON, the growing name's
  old and new buffers, and `seqcol::DOCUMENT_BYTES` (1024) for the result
  document's fixed part. Only the limit it is compared with and the
  diagnostic's code and message change.
- Q: The messages? → A: The limit's diagnostic names `seqcol_memory_bytes`: "the
  sequence collection needs more than the seqcol_memory_bytes limit of N bytes at
  record R (each record counts 256 bytes and twice its name's bytes as
  JSON); raise the seqcol_memory_bytes limit to compute it". Running out of memory
  below it says "below the seqcol_memory_bytes limit of N bytes".
- Q: Out of memory? → A: The contract is unchanged: the collection's
  allocations are fallible, and memory that runs out below the limit is a
  call failure (`SeqColError::OutOfMemory`; C `FH_E_RANGE`, Python
  `MemoryError`, Wasm host code 4), never an abort, a trap or a
  `rejected` verdict. A wasm32 module cannot address 4 GiB and Chicory's
  memory is under 2 GiB, so in Wasm memory can run out before the 2 GiB
  default is reached: that is `FH_E_RANGE`. The Wasm document is at most
  about half the collection's charge, so a collection with more than about
  512 MiB of names, which the native bindings compute at the default, is
  always over the hosts' result bound (2^29 - 24 bytes) in Wasm: also
  `FH_E_RANGE`, after the work is done. Lowering `seqcol_memory_bytes` to
  1 GiB (2^30) gives a `rejected` result instead.
- Q: Versions? → A: C ABI 0.7. A new `FH_LIMIT_*` constant that
  `fh_options_set_limit`/`raise_limit` accept is a new symbol (0.2 added
  the parent-link kinds the same way), and the SeqCol rejection's code
  changes; while the ABI is 0.x wrappers match major.minor exactly, so the
  change takes the three-PR sequence of release/ENGINE-RELEASE.md
  ("Changing the ABI") with `TOOLKIT_ABI_TRANSITION: '0.7'`. Wasm interface
  0.5: no export changes, but a result's diagnostic code changes, which a
  minor may not do (contracts/wasm-interface.md, Versioning); the hosts in
  this repository move with the module.
- Q: Tools-Python? → A: It does not compute SeqCol through the engine and
  maps no toolkit constant to `in_memory_decompressed_bytes` or
  `seqcol_memory_bytes`, so it needs only step 2 of the ABI sequence:
  `REQUIRED_ABI = "0.7"` and the engine pin at this PR's merge commit.

## Requirements

- **FR-001**: `LimitKind::SeqColMemoryBytes`, `as_str` `seqcol_memory_bytes`, default
  2^31, appended to `LimitKind::ALL`; lowered with `limit`, raised past
  the default only with `raise_limit` (recorded in provenance).
- **FR-002**: `Engine::seqcol_digester`, `seqcol_reader`, `seqcol_bytes`
  and `SeqColDigester::new` use `seqcol_memory_bytes`; over it,
  `SeqColError::Limit` with `LIMIT.seqcol-memory-bytes`.
- **FR-003**: `in_memory_decompressed_bytes` keeps its default and every
  diagnostic it gives; it no longer bounds a collection.
- **FR-004**: C ABI 0.7: `FH_LIMIT_SEQCOL_MEMORY_BYTES` (10) accepted by
  `fh_options_set_limit` and `fh_options_raise_limit`; 11 is still refused.
- **FR-005**: PyO3: `Engine(limits={"seqcol_memory_bytes": n})` and
  `raise_limits`; `provenance["limits_applied"]["seqcol_memory_bytes"]`.
- **FR-006**: Wasm interface 0.5: the engine options accept `seqcol_memory_bytes`;
  both hosts speak 0.5.
- **FR-007**: Tests at every layer: default, boundary (computed at the
  exact fit, rejected one byte below), lowering, raising, the two limits'
  independence, and out of memory below the limit.
