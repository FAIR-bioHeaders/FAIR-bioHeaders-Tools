# Contract: Wasm interface 0.12

0.12 (specs/020 T062) adds migrate: `fh_migrate_bytes`, the chunked
migrate (`fh_migrate_stream_new/hash/hash_end/write/finish`) and the ledger
merge (`fh_migrate_ledger_merge`), and a failure's optional `"document"`
(the M9.2 error document of a failed migrate call). Nothing else changes.

0.11 adds FHGM evidence flag 4. Earlier modules refuse it.

0.10 (T013h) adds the chunked convert
(`fh_convert_stream_new/feed/finish`): the verify stream's read of a
sequence file (or a metadata document) and the writer, so a sequence file
of any size is converted in bounded memory; and bounds and reserves the
verify stream's memory as the other streams' is, so the verify stream,
`fh_verify_bytes` and `fh_convert_bytes` that run out of memory are
`FH_E_RANGE` where they trapped.
0.9 (T013f) added the chunked combine
(`fh_combine_stream_new/hash/hash_end/write/finish`), the push form of
both passes of the engine's `combine_path`: the host feeds the sequence
once to hash it and again to write it, and receives the output in bounded
pieces, so a sequence of any size (past the 4 GiB address space too) is
combined in a few MiB.
0.8 (T013e) added the chunked vitalStats
(`fh_vital_stats_stream_new/feed/finish`), the push form of the engine's
windowed `vital_stats_reader`, and makes the whole-input
`fh_vital_stats_bytes` one update of the same stream (memory that runs
out is `FH_E_RANGE` there too).
0.7 (T013d) added the FHGM model check on bytes (`fh_fhgm_check_models`).
0.6 (slice 2c, T013c) added parent links on bytes
(`fh_verify_parent_links`). 0.5 (specs/019) moves the SeqCol collection onto its own engine limit,
`seqcol_memory_bytes` (default 2 GiB), which the engine options accept: the
collection's rejection is `LIMIT.seqcol-memory-bytes`, and
`in_memory_decompressed_bytes` no longer bounds it. The exports are 0.4's.
0.4 (slice 2b, T013b) added combine (`fh_combine_bytes`) and convert
(`fh_convert_bytes`).
0.3 (slice 2a, T013) added SeqCol (`fh_seqcol_bytes`,
`fh_seqcol_stream_new/feed/finish`) and vitalStats (`fh_vital_stats_bytes`).
0.2 (slice 1b) added the strip stream (`fh_strip_stream_new/feed/finish`).
Nothing else changed from 0.1.

The module `fhcore_wasm.wasm` (`wasm32-wasip1`). All integers are i32 unless
marked. Pointers, lengths and handles are **unsigned** 32-bit values (byte
offsets into the exported `memory`, sizes, table keys): a host whose i32 is
signed (JavaScript, Java) must read them as unsigned (`x >>> 0`,
`Integer.toUnsignedLong`), both from export results and in the WASI imports'
arguments, or anything above 2 GiB of linear memory is misread. (Chicory's
memory stays below 2 GiB, so its host never sees the high bit set.)

## Imports

Exactly these `wasi_snapshot_preview1` functions (a host need not be a WASI
runtime):

| Import | Host behaviour |
| --- | --- |
| `random_get(buf, len)` | fill with random bytes (hash seeds only) |
| `clock_time_get(id, precision: i64, out)` | write the time in ns (i64) |
| `environ_sizes_get(count, size)`, `environ_get` | no environment |
| `fd_write(fd, iovs, n, written)` | fds 1 and 2: capture text (panic messages); others `EBADF` |
| `fd_read`, `fd_close`, `fd_fdstat_get`, `fd_filestat_get`, `fd_prestat_get`, `fd_prestat_dir_name` | `EBADF` (no preopened directories) |
| `path_open`, `path_filestat_get` | `ENOTCAPABLE` |
| `sched_yield` | success |
| `proc_exit(code)` | trap |

After instantiation the host calls `_initialize()` once.

## Conventions

- `fh_alloc(n) -> ptr` and `fh_free(ptr, n)` manage input buffers. `(0, 0)` is
  an empty input. Calls never keep an input pointer. `fh_alloc` returns 0 for
  `n = 0` and when it cannot allocate (`n` above 2^31 - 1, or linear memory
  cannot grow); the host reports `FH_E_RANGE` and the instance stays usable.
  Running out of memory inside a call traps (below), except where an export
  says it is `FH_E_RANGE` (the SeqCol collection and document, the combined
  output, the whole-input strip's payload, the strip stream (0.9), the
  parent-link call, the FHGM call, vitalStats whole and chunked, the
  combine stream, from 0.10 verify and convert, whole and chunked, and
  from 0.12 migrate, whole and chunked, and the ledger merge),
  the FHGFF3 header report (since specs/021 PR-10),
  and, in every call, making a gzip/BGZF decoder (0.10, T088).
- The module holds back an emergency block of 64 KiB (review of #315). An
  allocation of at most 4 KiB that fails releases it and is tried again,
  so a call that reports running out of memory builds its failure (the
  message, the JSON, the result's handle) from it rather than meeting full
  memory, which would trap: with almost nothing left beside the inputs
  such a call is `FH_E_RANGE`. A larger allocation never takes the block,
  so a fallible reservation (a 64 KiB output buffer, say) cannot spend it
  and leave the failure nothing to be built from (review of #318, 0.9). The block is taken back after each
  call that returns a result, when memory allows (until then a call has
  none). The host's buffers (`fh_alloc`) never use it.
- Every call that returns a result begins with a room of a little over 4 KiB,
  reserved and released (since specs/021 PR-11), and refuses at once when it
  cannot be had, or when the emergency block is spent and cannot be taken
  back: `FH_E_RANGE`, "memory ran out before the call began", from a fixed
  result that needs no memory. Such a call touched nothing: a stream it was
  given stays as it was, and the same call works once memory is free. This is
  the one `FH_E_RANGE` after which a stream goes on (any stream; also a
  chunked SeqCol, whose feeds otherwise answer `need-more` and leave running
  out to `finish`). The buffers that hold a header, a name, a GFF3 version
  line or a chunk not yet framed grow fallibly, with 8
  KiB still free after them for the framer's few bytes and an error's message
  (`strip::small_room`; vitalStats keeps its 256 KiB); without that the
  buffer is given back and the call is the ordinary `FH_E_RANGE`. A SeqCol, whole or chunked, reserves 256 KiB
  before it starts (chunked: at `fh_seqcol_stream_new`), and room for its
  level-1 digests and its document at the end.
- Making a gzip/BGZF decoder (at the first bytes of a gzip input, in every
  call and stream that reads one) is `FH_E_RANGE` when it does not fit,
  never a trap (T088, Tools#310); this is the decoder's construction, not
  the whole call, whose later allocations are covered only as the call
  says above. zlib-rs, under flate2, asserts that its
  inflater's one allocation (the state and the 32 KiB window, 47,360
  bytes at alignment 64) succeeds, so the engine reserves a block of
  exactly that layout fallibly and frees it just before making the
  inflater, and the module's allocator hands that block over: a freed
  block of that layout is kept until the next allocator call, which gets
  it if it asks for that layout and otherwise first returns it to the
  system (so every other call meets the heap it met before). The
  decoder's 64 KiB output buffer is reserved fallibly. Its two small
  allocations (under 4 KiB each) are the emergency block's, as above.
  Before, the calls that reserve no working room before the decoder
  trapped there: the chunked SeqCol at its first gzip feed with under
  about 110 KiB free, and `fh_gff3_header_report` with a gzip target (or
  a gzip genome); the other calls reserved room first and were
  `FH_E_RANGE`.
- Every fallible call returns a result handle `r` (never 0):
  `fh_result_rc(r)` (`FH_OK` = 0 or `FH_E_*`), `fh_result_json_ptr/len(r)`,
  `fh_result_data_ptr/len(r)` (binary output), `fh_result_handle(r)` (a created
  engine or stream), `fh_result_free(r)`. On a failure the JSON is
  `{"error": name, "code": n, "message": text}`, with `"reason"` (a
  machine-readable discriminator) after the message for the few failures a
  host may need to tell apart from others of their code. 0.10 has one:
  `"sequence-changed"`, a combine stream whose second pass differs from its
  first (`FH_E_INVALID_ARGUMENT`); 0.12 adds a migrate usage error's code
  (specs/020 contracts/migrate.md M6.5: `bad-options`, `pointer-not-found`,
  `bad-ledger`, `ledger-conflict`, ...). Hosts expose it as `FhError.reason` (JS)
  and `FhException.reason()` (Java), null otherwise. A failed migrate call
  (0.12; usage error, `FH_E_RANGE` or an engine failure, not host misuse,
  `FH_E_STATE`) also carries `"document"`, last: the M9.2 error document
  (`snake_case`, as the migrate document), which hosts expose as
  `FhError.document` (JS, parsed) and `FhException.document()` (Java, its
  JSON text), null otherwise. It is built in room sized from the error (its
  message, pointer and source values) reserved first; when that does not
  fit, the failure has no document (`FH_E_RANGE`, or a usage error built
  with memory nearly full, whose message may then be cut): `"reason"` is
  always there and authoritative.
- `FH_E_*`: 1 null-arg, 2 invalid-handle, 3 invalid-argument, 4 range,
  5 state, 6 io, 7 cancelled, 8 incompatible, 9 internal.
- Handles are never reused. A dead or wrong-kind handle is
  `FH_E_INVALID_HANDLE`; the `*_free` functions ignore it. An instance has
  2^32 - 2 handles; once they are spent the module traps rather than reuse
  one.
- A trap (an engine panic, running out of memory or stack inside a call), or
  any host exception that escapes while the module is running, means the
  instance may be mid-call: report `FH_E_INTERNAL` with the captured standard
  error (or the exception) and discard the instance. Host argument checks made
  before the module is entered are ordinary call failures.
- Codes: `FH_OP_VALIDATE` 0, `FH_OP_VERIFY` 1; `FH_C_AUTO` 0, `FASTA` 1,
  `FHP_FASTA` 2, `GFA` 3, `GFF3` 4, `METADATA_YAML` 5, `METADATA_JSON` 6,
  `FH_C_UNSUPPORTED` -1, (header report `genome_c` only) -2 "no genome", and
  (`fh_container_for_name` only) -3 "not UTF-8". The two sentinels are
  distinct, so a host can never pass one where the other is meant: -3 as a
  `genome_c` is `FH_E_INVALID_ARGUMENT`.
- Limit order (0.10; first limit crossed, in byte order, decided
  2026-12-13, revised; #319). A header block over both `header_bytes` and
  `in_memory_decompressed_bytes` reports the limit crossed first, in byte
  order, however the input is split: in every stream (verify and validate,
  strip, SeqCol, vitalStats, the combine stream's passes, convert) and
  every whole-input call, as natively, in the C ABI and in PyO3, whether
  bytes or a file. Both count header bytes (prefixes and line breaks
  included) from the start of the header block: `header_bytes` H is
  crossed at header byte H + 1; the in-memory limit M charges each header
  byte three times (the retained lines, their decoded texts and the joined
  YAML document), so it is crossed at the first header byte n with
  3n > M, n = floor(M / 3) + 1. A byte that crosses both reports
  `LIMIT.header-bytes`. The call fails as soon as the framer has framed
  that byte, at most the next feed or the finish (a CR ending a feed waits
  for the next byte, a line's first bytes for its prefix, up to 6 for
  GFF3's `##FASTA`, the first 2 bytes for the gzip magic or 16 for
  sniffing `auto`); later bytes never change the result. The FHGM call
  frames its carrier under the same limits. A metadata input follows the same rule for
  `metadata_bytes` (byte `metadata_bytes` + 1) and the in-memory limit
  (byte M + 1), `LIMIT.metadata-bytes` on a tie. (Before, the framer
  checked the header size before the copies on each piece, so a piece
  that crossed both reported `LIMIT.header-bytes` even when the in-memory
  limit was crossed first: chunk-dependent, and the whole-input and file
  calls could differ.)

## Exports

| Export | Returns | JSON |
| --- | --- | --- |
| `fh_wasm_interface_major()`, `_minor()` | u32 | - |
| `fh_engine_new(opts_p, opts_n)` | result; handle = engine | `{"engine": h}` |
| `fh_engine_free(e)` | - | - |
| `fh_engine_info(e)` | result | `engine_version`, `abi_version` (C ABI), `wasm_interface`, `capabilities`, `provenance` |
| `fh_verify_bytes(e, op, c, p, n)` | result | report |
| `fh_stream_new(e, op, c)` | result; handle = stream | `{"stream": h}` |
| `fh_stream_feed(s, p, n)` | result | `{"progress": "need-more" \| "complete"}` |
| `fh_stream_finish(s)` | result | report (the stream is then finished: `FH_E_STATE`) |
| `fh_stream_free(s)` | - | - (verify, strip, SeqCol, vitalStats, combine, convert or migrate stream) |
| `fh_gff3_header_report(e, label_p, label_n, data_p, data_n, genome_c, glabel_p, glabel_n, g_p, g_n)` | result | header report |
| `fh_strip_bytes(e, c, p, n)` | result; data = payload | strip result |
| `fh_strip_stream_new(e, c)` | result; handle = strip stream | `{"stream": h}` |
| `fh_strip_stream_feed(s, p, n)` | result; data = payload released by this call | `{"progress": "need-more" \| "rejected", "consumed": k}` |
| `fh_strip_stream_finish(s)` | result; data = the rest of the payload | strip result (the stream is then finished: `FH_E_STATE`) |
| `fh_seqcol_bytes(e, p, n)` | result | SeqCol result |
| `fh_seqcol_stream_new(e)` | result; handle = SeqCol stream | `{"stream": h}` |
| `fh_seqcol_stream_feed(s, p, n)` | result | `{"progress": "need-more" \| "rejected"}` (the whole chunk is consumed) |
| `fh_seqcol_stream_finish(s)` | result | SeqCol result (the stream is then finished: `FH_E_STATE`) |
| `fh_vital_stats_bytes(e, p, n)` | result | vitalStats result |
| `fh_vital_stats_stream_new(e)` | result; handle = vitalStats stream | `{"stream": h}` (0.8) |
| `fh_vital_stats_stream_feed(s, p, n)` | result | `{"progress": "need-more" \| "complete"}` (the whole chunk is consumed; 0.8) |
| `fh_vital_stats_stream_finish(s)` | result | vitalStats result (the stream is then finished: `FH_E_STATE`; 0.8) |
| `fh_combine_bytes(e, meta_c, meta_p, meta_n, seq_c, seq_p, seq_n)` | result; data = the combined output | written result |
| `fh_combine_stream_new(e, meta_c, meta_p, meta_n, seq_c)` | result; handle = combine stream | `{"stream": h, "progress": "need-more" \| "rejected"}` (0.9) |
| `fh_combine_stream_hash(s, p, n)` | result | `{"progress": "need-more" \| "rejected"}` (pass 1; the whole chunk is consumed; 0.9) |
| `fh_combine_stream_hash_end(s)` | result | `{"progress": "write" \| "rejected"}` (the end of pass 1; 0.9) |
| `fh_combine_stream_write(s, p, n)` | result; data = output released by this call | `{"progress": "need-more" \| "rejected", "consumed": k}` (pass 2; 0.9) |
| `fh_combine_stream_finish(s)` | result; data = the rest of the output | written result (`output_bytes`: every byte released; the stream is then finished: `FH_E_STATE`; 0.9) |
| `fh_convert_bytes(e, from_c, p, n, to_c)` | result; data = the converted document | written result |
| `fh_convert_stream_new(e, from_c, to_c)` | result; handle = convert stream | `{"stream": h}` (0.10) |
| `fh_convert_stream_feed(s, p, n)` | result | `{"progress": "need-more" \| "complete"}` (the whole chunk is consumed; 0.10) |
| `fh_convert_stream_finish(s)` | result; data = the converted document | written result (the stream is then finished: `FH_E_STATE`; 0.10) |
| `fh_verify_parent_links(e, target_c, t_p, t_n, d_p, d_n, flags)` | result | parent-link result |
| `fh_fhgm_check_models(e, p, n, d_p, d_n, contract, flags)` | result | FHGM result |
| `fh_migrate_bytes(e, c, p, n, opts_p, opts_n)` | result; data = the migrated output | migrate document (0.12) |
| `fh_migrate_stream_new(e, c, opts_p, opts_n)` | result; handle = migrate stream | `{"stream": h}` (0.12) |
| `fh_migrate_stream_hash(s, p, n)` | result | `{"progress": "need-more"}` (pass 1; the whole chunk is consumed; 0.12) |
| `fh_migrate_stream_hash_end(s)` | result | `{"progress": "write", "output_bytes": n}` or `{"progress": "done", "document": {...}}` (the end of pass 1; 0.12) |
| `fh_migrate_stream_write(s, p, n)` | result; data = output released by this call | `{"progress": "need-more", "consumed": k}` (pass 2; 0.12) |
| `fh_migrate_stream_finish(s)` | result; data = the rest of the output | migrate document (the stream is then finished: `FH_E_STATE`; 0.12) |
| `fh_migrate_ledger_merge(e, ledger_p, ledger_n, entry_p, entry_n)` | result; data = the ledger document | `{"ledger_bytes": n}` (0.12) |
| `fh_container_for_name(p, n)` | i32: `FH_C_*`, -1 unsupported, -3 not UTF-8 | - |

The strip stream is the push form of the engine's streaming strip
(`strip_reader`; `Engine::stripper`).

- **Bounded output per call.** A feed consumes its input in steps (64 KiB
  plain, 1 KiB compressed) and stops once it has released 1 MiB of payload;
  one step adds at most 1,032 KiB + 64 KiB (deflate's maximum ratio plus the
  decoder's buffer), so a feed's data is always below 2.1 MiB, whatever the
  compression ratio. `consumed` is the number of input bytes it took
  (`k <= n`, and `k > 0` when `n > 0` and the progress is `need-more`); the
  host feeds `(p + k, n - k)` again until the chunk is consumed. Memory is
  therefore bounded by the chunk the host copies in, about 2 MiB of
  released payload and the header block, not by the input or its
  compression ratio.
- **Stripped.** When `finish` says `stripped`, the payload (every feed's
  data, then the finish's data, concatenated) and the document equal
  `fh_strip_bytes`'s for the same input and container.
- **Rejected.** Any rejection can follow released payload. A late header
  line is found while feeding: the feed that meets it returns `rejected`
  (its data is whatever it released first, `consumed` 0), later feeds
  consume nothing and return `rejected`. A truncated or corrupt gzip member
  (bad CRC or length) is found only by `finish`, after its whole payload
  was released. Either way `finish` returns the rejected strip document,
  whose `written_bytes` is exactly the payload already returned (all
  feeds' data plus the finish's). How much that is depends on the chunk
  boundaries, as on every streaming path; `fh_strip_bytes` is
  all-or-nothing instead (a rejection has no payload).
A metadata container is `FH_E_INVALID_ARGUMENT` at `fh_strip_stream_new`.

The strip stream's memory (0.9, review of #318): the payload buffer of a
feed is reserved fallibly before the step (the chunk, at most 1 MiB +
68 KiB, for a plain input; 1 MiB + 1,096 KiB for a gzip one), the framer's
header lines grow fallibly, and in Wasm 256 KiB of working room is
reserved and released before each feed and the finish. Memory that runs
out is `FH_E_RANGE` ("memory ran out stripping in chunks (the header block
or the payload of one call); use a host with more memory"), never a
verdict; it finishes only that stream (later calls `FH_E_STATE`). Before
0.9 it trapped (FH_E_INTERNAL, the instance poisoned) once the emergency
block went to a 64 KiB payload.

The whole-input strip's memory (`fh_strip_bytes`, T013g): the call strips
twice. First it does a dry run of the same pipeline into a sink that only
counts. A rejection or a call failure comes out of the dry run exactly as
0.5's `fh_strip_bytes` gave it (same code, diagnostic and document), before
anything input-sized is reserved, so a cheap rejection is never
`FH_E_RANGE`. Otherwise the dry run gives the payload's exact size (for
gzip/BGZF, decompressed). The payload buffer is then reserved once, at that
size, so it never grows by doubling. With it, room for the rest of the
call is reserved and released at once, then the strip runs into the
buffer. The room is 512 KiB for a gzip/BGZF input (its inflater). A plain
input builds no inflater, so it gets 16 KiB (the framer's state, the
result document and its table entry), plus the input up to 64 KiB when the
container is sniffed (the sniffing buffer, used only when the input is too
short or too blank to sniff in place). A gzip/BGZF input also reserves and
releases 512 KiB before the dry run, for its inflater; a plain input
builds none, so it needs no room before its rejection. The framer's buffers (the header line
being framed, a held piece, GFF3's line 1) grow fallibly in both passes.
They grow by doubling, and GFF3's line 1 is kept at most to `header_bytes`
+ 2 bytes, so it peaks at about three times what is kept.

The dry run costs time: measured under Node, a realistic gzip strip takes
about 1.65 times as long (128 MiB of ACGT: 0.84 s before, 1.39 s now) and
a plain one 15-30% longer (1 GiB: 2.70 s before, 3.55 s now). The chunked
strip (`fh_strip_stream_*`) and the native bindings do not run it; for
large inputs, strip in chunks, which is also bounded in memory.

When memory runs out the call fails with `FH_E_RANGE`, the buffers are
dropped first, and the instance stays usable. The message names what did
not fit:

- "memory ran out holding the stripped payload in memory (n bytes or more);
  use a host with more memory, or strip in chunks or file to file where the
  binding can". `n` is the payload's size. When the room beside it is what
  did not fit, the message adds ", with m bytes of working room beside it".
- "memory ran out holding the header block while stripping in memory; ...".
- "memory ran out reserving room to strip the input (524288 bytes); ...".
- A payload over the largest buffer the module can allocate (2^31 - 1
  bytes) says so instead, without suggesting more memory.

A container sniffed from a whole input buffers at most the 64 KiB sniffing
reads and frames the rest in place, however the input is split.

Swept across the point where memory runs out in 64 KiB steps, in both
hosts, every step was `FH_E_RANGE` or the result, with the same payload:

- a 1-2 MiB FASTA with a header: plain and gzip, explicit and sniffed;
- BGZF;
- a late header line (rejected);
- GFF3, gzip: one line; line 1 split across gzip members; line 1 split at
  17 bytes and sniffed; line 1 led by 100,000 blanks; each at the default
  `header_bytes` and at 1 GiB;
- (Node) a gzip FASTA under a 1 GiB `header_bytes`.

A rejection with a 64 MiB (Node) or 32 MiB (Chicory) gzip payload and 8 or
4 MiB free is the rejection, not `FH_E_RANGE`: a BOM, a late header line,
a GFF3 header before its version line, a header over its limit, and
(`FH_E_INVALID_ARGUMENT`) a sniffed metadata document. Whenever memory
suffices, the payload, the document, the diagnostics and the call failures
are 0.5's `fh_strip_bytes`'s (the parity cases are byte-identical to main
`0c4b06e`). Only a trap became `FH_E_RANGE`.
A verify stream handle passed to a strip stream export, or the reverse, is
`FH_E_INVALID_HANDLE`.

SeqCol and vitalStats read a FASTA (`Engine::seqcol_bytes`,
`Engine::vital_stats_bytes`): its FHR header skipped, gzip/BGZF decoded.
The SeqCol stream is the push form of `Engine::seqcol_reader`: the strip
stream's pump (the FASTA container) feeding the same digester. Each feed
consumes its whole chunk, synchronously, handing the released payload to
the digester as it goes: less than 2.1 MiB at a time (the strip stage's
1 MiB budget plus one input step's output, `Stripper::MAX_STEP_OUTPUT`),
whatever the compression ratio, so a feed's memory is bounded but its time
grows with how much its chunk decompresses to; hosts should feed modest
chunks (64 KiB to a few MiB). The digester holds no sequence and no
whitespace (a whitespace run inside a sequence line is hashed as it is
read). What it holds, the names and one sequence identifier and length per
record, is bounded by the engine's `seqcol_memory_bytes` limit (0.5; default
2 GiB, 2^31 bytes; before 0.5 it was `in_memory_decompressed_bytes`, 1 GiB,
which now bounds only the FHR header lines the strip stage holds before the
collection starts): each record counts `seqcol::RECORD_BYTES` (256) bytes plus
twice its name's bytes as JSON writes them (the collection and the result
document), and a growing name's old and new buffers count too; a
collection over the limit stops with a `rejected` result whose diagnostic
is `LIMIT.seqcol-memory-bytes` (the same in the PyO3 and C bindings), not a trap. The level-1 digests stream their canonical JSON
into the hasher, and the result document is counted first and written
into one allocation of its exact size. The module's memory for a SeqCol
grows to about the limit (measured at the largest record count the limit
accepts, with names of 2^16, 2^16 + 1, 2^20 and 2^20 + 1 bytes, mixed
lengths and short names: up to about 1.0 of it on a fresh instance), plus
up to about 20% for the allocator's fragmentation (mixed name lengths, a
small limit read in chunks, or one instance reused for many such calls),
plus the input of a whole-input call. If the module's memory runs out
first, a name's buffer, the arrays, the document and a stream's feed
buffer (reserved once, at `fh_seqcol_stream_new`) are allocated fallibly,
and the collection is dropped before the error is built: the call fails
with `FH_E_RANGE` (from the whole-input call or `finish`; at
`fh_seqcol_stream_new` for the feed buffer), with a message suggesting a
host with more memory, or reading the input in chunks if it was passed
whole, and the instance stays usable. A SeqCol call never ends holding a
collection that grew into the emergency block (Tools#320, review of #327).
Within one strip step the collection may still grow into it, once a small
allocation that met full memory released it; so the digester drops the
collection before it builds any error (the not-UTF-8 error too, and the
lone-CR warning is allocated fallibly), and the SeqCol stream checks after
each step, and a SeqCol call before writing its document, that the block
is held, taking it back if it was released. Taking it back needs 64 KiB
free in one piece, so this check fails whenever the block was released in
the call and memory is then too full or too fragmented to take it back,
even if the collection used only part of it. The reading then stops as
out of memory (the collection dropped,
`SeqColDigester::fail_out_of_memory`; an earlier not-UTF-8 error stays),
and `finish`, or the whole-input call, is `FH_E_RANGE`. Before, the
collection grew into the released block, and the feed's result or the
not-UTF-8 error then trapped (a 64 KiB chunk of one name with almost no
memory free; names of 3,000 and 7 bytes with about 1.2 KB free; 1,040 tiny
records then a byte that is not UTF-8 with about 1.1 KB free). Whenever
memory suffices the results are unchanged; a call in which the block was
released needs up to 64 KiB more free memory than before, or is
`FH_E_RANGE`. Running out of memory
is the host's condition, not a verdict about the file, so it is never a
`rejected` result. Only a small allocation outside these that meets full
memory can still trap. The default holds about 8.3 million
records with 1-character names and about 7 million with 16-25-byte
names. A collection charged at most 1 GiB against `seqcol_memory_bytes`
always has a document within the hosts' result bound
(`seqcol::DOCUMENT_BYTES` is charged for its fixed part, and names and
records at least twice their share of the document). So a collection with
more than about 512 MiB of names, which the native bindings compute at the
default, is always `FH_E_RANGE` in the Wasm hosts, after the module has done
the work; lowering `seqcol_memory_bytes` to 1 GiB (2^30) gives a `rejected`
result instead. Lower the limit with `{"limits": {"seqcol_memory_bytes": n}}` or raise it
with `{"raise_limits": {"seqcol_memory_bytes": n}}`. A wasm32 module's memory is
at most 4 GiB (Node) and under 2 GiB on Chicory, so near the default the
module's memory can run out before the limit is reached: that is the
`FH_E_RANGE` above, never a trap or a `rejected` result. On Chicory read
large FASTAs in chunks, and lower the limit to at most about 1.5 GiB for a
`rejected` result instead. As in the engine, the whole
input is framed even after a data or limit error, so a framing rejection
anywhere wins over input that is not UTF-8 and over the limit: a limit
stop is reported only by `finish` (or the whole-input call), and the feeds
before it keep answering `need-more`. After a framing rejection later
feeds consume nothing and answer `rejected`. `finish`
equals `fh_seqcol_bytes` on the concatenated
chunks.

The vitalStats stream (0.8) is the push form of `Engine::vital_stats_reader`
(`Engine::vital_stats_stream`, a `VitalStatsStream` fed byte slices), which
the C ABI's `fh_engine_vital_stats_file` and PyO3's `vital_stats_path` and
`vital_stats_stream` read through; `Engine::vital_stats_bytes`, and so
`fh_vital_stats_bytes`, is one update of the whole input. `finish` equals
`fh_vital_stats_bytes` on the concatenated chunks however they are split:
1-byte chunks, empty chunks, a CR and its LF in different chunks, a header
line, a gzip member or a BGZF block cut anywhere (checked by the engine's
chunk-boundary differential, `tests/vitalstats_stream.rs`, and the parity
cases). The input is framed in the reference's 1 MiB windows of
decompressed bytes (`read_chunks`): a window's payload reaches the
statistics only once the whole window framed cleanly, so a late header
line wins over a data error earlier in its window and loses to one in an
earlier window. The windows are the consecutive 1 MiB slices of the
decompressed input wherever the chunks fall, so a verdict is known (a feed
answers `complete`) once the window that holds it is framed: a late header
line or a bad base in a partial last window is found only by `finish`. After
`complete` later feeds read nothing and answer `complete` again, and
`finish` returns the verdict's document (`rejected` or `no-stats`). The
rejections and limits are the streamed native path's, with the same
framer: `header_bytes`, `header_lines` and `in_memory_decompressed_bytes`
(the header lines the framer holds), the strict gzip/BGZF rules (a
truncated or corrupt member, trailing data; a truncated member is found
only by `finish`).

Memory: a stream holds, apart from the host's chunk copy, at most one
window of decompressed input (1 MiB) and the payload stripped from it
(about 1 MiB), the gzip decoder (about 110 KiB), the header lines the
framer holds (bounded by the header limits) and a record name of at most
512 bytes, whatever the file's size; the statistics copy no input. What
grows is the contig and scaffold length lists, 8 bytes each per contig (a
run between N gaps) and per record with bases, which grow by doubling (up
to about 24 bytes a length at the moment one grows). So a file of any size
can be read, past the 4 GiB address space too (4.5 GiB, plain and gzip, in
7.81 and 8.31 MiB of linear memory under Node: 8,192,000 and 8,716,288 bytes). Every buffer that grows is
grown fallibly (the window, the payload, the framer's header lines, the
length lists), and in Wasm 256 KiB of working room (`vitalstats::ROOM`) is
reserved and released before each feed, each window, the finish and after
each growth of a length list (for what those steps allocate infallibly: the
gzip decoder, a record name in a message, the framer's few bytes, the
result), so memory that runs out is `FH_E_RANGE`, never a verdict, and
never a trap. A failure finishes only that stream (but for a feed refused before it began, above): later feeds and `finish`
are `FH_E_STATE`, `fh_stream_free` releases it, other streams and the
instance are unaffected. A stream cannot continue after `FH_E_RANGE` (its
state is mid-window). A chunk the host cannot copy in (`fh_alloc` returns
0) never reaches the stream, which stays as it was. Measured minimums under
Node, total free linear memory beside the engine (MiB = 2^20; the host's
64 KiB chunk copy included, the rest of the input not, as the host holds
it; to 16 KiB): about 0.3 MiB for 3,000 short CRLF records in 1-byte
chunks, 2.4 MiB for a 900 KB header line, 2.5 MiB for a late header after
3 MB, 3.2 MiB for one 12 MiB sequence (2.9 MiB as one gzip chunk), 3.1 MiB
with an N gap every 7 bases, 13.3 MiB for 400,000 records (13.4 MiB gzip;
the lists), 32.9 MiB for an 8 MiB header line under a raised
`header_bytes`. The whole-input call holds its input too: 400,000 records
need 13.0 MiB in all, the 2.3 MiB input included (to 256 KiB).

Argument checks, in order: the engine handle (`FH_E_INVALID_HANDLE`) at
`fh_vital_stats_stream_new`; the stream handle (`FH_E_INVALID_HANDLE`, or
`FH_E_STATE` once finished or failed) then the chunk (`FH_E_NULL_ARG` for a
NULL pointer with a nonzero length, which finishes the stream, as for the
other streams) at a feed; the handle at `finish`. There are no other
arguments and no limits of the call's own: the engine's limits are
verdicts (`rejected`), as natively. Natively an allocation that fails is
now `VitalStatsError::OutOfMemory` (`FH_E_RANGE` in C, `MemoryError` in
Python) where it aborted; whenever memory suffices the C ABI and PyO3
results are unchanged.

Combine and convert are `fh_engine_combine_bytes` and
`fh_engine_convert_bytes` of the C ABI, arguments in the same order, and
check the containers first, as it does: `meta_c` is any container but
`FH_C_AUTO` (a sequence container reads that file's header), `seq_c` is
`FH_C_FASTA`, `FH_C_FHP_FASTA`, `FH_C_GFA` or `FH_C_GFF3`; `from_c` and
`to_c` are any container but `FH_C_AUTO`. Anything else is
`FH_E_INVALID_ARGUMENT` before an input is read. The sequence may be
gzip/BGZF; the output is plain. Restamping a file is a combine with the
file as both inputs. A rejection (the metadata does not read, its family
does not fit the container, the sequence's framing fails, the stamped or
converted record is invalid, a limit) is a successful call with status
`rejected`, one diagnostic and no data. Both take whole inputs. Combine
reads the sequence twice (to hash it behind the placeholder header, then
to write it behind the stamped one); 0.9 adds the push form of both
passes, the combine stream below.

Combine's memory: the module holds both inputs and one output buffer,
the stripped sequence with room for the header (the placeholder checksum
fixes the header's length), into which the header is inserted in place;
for a gzip/BGZF sequence the buffer is sized by a dry run of the strip
(T087, Tools#314: the strip's own pipeline into a sink that keeps
nothing), which gives the payload's exact size. The dry run returns what
the single pass returns first, in its order, before anything the
sequence's size is reserved: the strip's rejection or call failure, then
a GFF3 line 1 that is not a version line, then a header that cannot be
written, then, for a GFF3 sequence that is one version line with no line
end, the rejection its stamped header gets (the header follows on that
line; `G1.bad-version-line`, computed as the single pass computes it;
review of #328). It stops at the first rejected byte, so a gzip sequence rejected
at its start (a BOM, a GFF3 header before its version line, a header
over `header_bytes`) is not inflated whole first. A plain sequence's
buffer is sized by the input; when it, or the room beside it, does not
fit, the same dry run runs before the `FH_E_RANGE`, so that a rejection
the strip, the version line or the header writer gives is the answer.
The rejections that come only once the header is stamped stay behind the
output buffer, as before T087: a stamped record that fails validation,
and a generated header past `header_bytes` or `header_lines`. Whenever
memory suffices, results are unchanged. Measured on a fresh instance: a plain FASTA grows
linear memory by the input plus 1.002 to 1.004 times the output, its gzip
by 1.017 to 1.025 times the output before T087 and 1.005 times since
(Node, 256 MiB; Chicory, 160 MiB; the excess is the working room below,
for gzip before T087 mostly the framer's charge). The buffer is
allocated fallibly: when memory runs out the call fails with `FH_E_RANGE`
("memory ran out holding the combined output in memory (n bytes or more);
use a host with more memory, or combine file to file where the binding
can", n being the output's size; when the working room beside it is what
did not fit, the message adds ", with m bytes of working room beside
it"), the buffer is dropped first, and the instance stays usable. The
rest of the call (reading the metadata, writing and validating the header,
framing and inflating the sequence, hashing, the result) does not
allocate fallibly, so in the module the call reserves working room for it
and releases it at once, which leaves it free in a memory that only grows
(natively a freed large block goes back to the system, so no room is
reserved there). Each reservation is `FH_E_RANGE` when it cannot be
had:

- before reading the metadata ("memory ran out reserving room to read the
  metadata"): 512 KiB, plus 12 times the metadata read, plus 512 bytes
  per YAML node, estimated from the delimiters (at most two nodes per line
  break, `,`, `:`, `-`, `?`, `[` or `{`; the `yaml_nodes` limit when the
  text has an anchor and an alias, `&name` and `*name` where tokens start,
  since review of #315 not for any `*`), plus 3 bytes per digit a
  number's exponent expands
  to (the record is checked against the schema with each number in exact
  positional notation, up to 1,000 digits, so `1.5e300` holds about 300).
  A number is charged its written exponent plus its mantissa digits, at
  most 1,000 (normalizing it moves the exponent by up to that many:
  `10000e-1004` is held as `1e-1000` and expanded), and nothing only when
  the written exponent is past 1,000 by more than its mantissa digits
  (then the exact text keeps the exponent). Only a whole token
  that reads as a number where a value can start is charged (at a line's
  start or after `:`, `,`, `[`, `{`, `-` or `?`): text in quotes or a
  comment, and tokens such as `1e999x` or a hex digest, cost nothing; and
  the charge is at most 1,000 digits per estimated node (about 57 MiB at
  the default `yaml_nodes`, for 20,000 numbers like `1e999`). Plus the
  framer's room for a sequence file. What is
  read is a metadata file up to `metadata_bytes`, decompressed: a gzip
  metadata file is measured (its size and its delimiters) by an inflating
  pass that keeps nothing, after 512 KiB is reserved for the inflater. A
  metadata file past `metadata_bytes` is rejected once that much is read,
  so it is charged only the reader's buffer there: 512 KiB plus three
  times the limit and 64 KiB. A sequence file read as metadata is charged
  its header block up to `header_bytes`, found by scanning its lines as
  the framer does (in FASTA up to the first `>` line, a stray first line
  included; a blank line is one of Python's whitespace bytes, a vertical
  tab included): a plain file without allocating, a gzip one by an
  inflating pass that keeps nothing and stops where the header phase
  ends. Comment, pragma and stray lines in the header phase cost nothing.
  Only the inflating pass has a bound: after 64 MiB of lines in the
  header phase that are not header lines (a gzip FASTA of stray lines
  with no `>`) it stops, and since what follows is unknown it charges
  both header limits and the most exponent expansion, about 85 MiB at
  the default limits;
- once a record is read, before it is checked (the metadata as read, and
  the stamped header; review of #315; "memory ran out reserving room to
  check the metadata" or "the header"): 512 KiB plus 1 KiB per node of the
  record and twice its text, and when it fails its schema 4 KiB more per
  node of the fields its schema describes and four times its text,
  counted from the record (see the parent-link call below). A check
  whose room does not fit is skipped and the call is `FH_E_RANGE`;
- while the metadata is read, an outermost YAML flow collection
  (`[...]`, `{...}`) is checked against PyYAML's reading whole before
  its first node is read, so the check's token table (and the text as
  chars, 4 bytes a char) grows with every item, past `yaml_nodes` too,
  which the room above, charged by nodes up to that limit, does not
  cover; it keeps events only for the nodes the limit lets through, and
  scalar values only for as many scalar tokens, building no text for a
  scalar token past them (T090). While a call's record-check room is
  armed (combine, whole and chunked, and every call that reads a record
  and checks it: verify, validate and convert, whole and chunked, and
  the parent-link call; FHGM for its headers, "memory ran out reserving
  room to read a header (n bytes) in the FHGM model check") everything
  the check allocates grows fallibly (its tables, each scalar's text and
  the events' copies of the kept values), and a growth that does not fit
  is that call's `FH_E_RANGE`, with its message for a check whose room
  does not fit ("memory ran out reserving room to check the metadata (n
  bytes)" in combine, "the record" in verify and convert; n about the
  growth asked for), never a trap (T090, Tools#336; before, a one-line
  flow list of 150,001 items, past the node limit, trapped from about 16
  MiB free to about 21 MiB, as did strings of 100,000 characters after
  177,000 empty lists); what the reader builds from the kept events
  afterwards is covered by the room above, as before;
- before writing the header ("memory ran out reserving room to write the
  header"): 512 KiB plus 6 times the header's size, counted by emitting it
  without keeping it (up to the header limits);
- with the output buffer: 512 KiB, plus 16 times the header (at most
  `header_bytes`; past it the record is rejected), plus 128 bytes per
  header line (its validation keeps a table of the lines), plus 512 bytes
  per node of the record, plus 3 bytes per digit its numbers' exponents
  expand to,
  plus the framer's room for the sequence: three times its
  header block (one header line at a time, grown by doubling) and, for
  GFF3, twice its line 1 (held up to `header_bytes` + 2 bytes while it may
  still be a version line; in a gzip sequence it can span decoder pieces and
  grows by doubling to that cap, which never holds more than twice the cap;
  review of #313); a plain sequence is
  scanned for both. A gzip/BGZF sequence is measured by its dry run: three
  times the header block it held and, for GFF3, three times its line 1
  (at most twice `header_bytes` + 2 bytes, as the doubling peaks), and
  its lead (below) by its line 1 (before T087 both were charged
  `header_bytes`, whatever the sequence held, so under a raised
  `header_bytes` a gzip combine needed several times that much memory).
  Before the dry run a gzip/BGZF sequence reserves and releases 512 KiB
  for its inflater ("memory ran out reserving room to inflate the
  sequence"); a header block its dry run cannot hold is `FH_E_RANGE`
  ("memory ran out holding the sequence's header block while combining in
  memory"; the same message when the dry run cannot hold a GFF3 line 1
  that is an unended version line, which it keeps to give its G1). Before
  that G1 check the combine's working room is reserved and released
  ("memory ran out reserving room to stamp the header (n bytes)").

The header is written only as far as the header limits: once what is
written, framed, is past `header_bytes` or holds more than `header_lines`
lines, writing stops, and the call is rejected with the limit's
diagnostic (`LIMIT.header-bytes` or `LIMIT.header-lines`, the same one,
at the same line, that the whole header gives). So the header's memory is
bounded by the limits, however far the record expands when written (a
scalar of line breaks, long numbers, escapes).

Swept across the point where the call's result first fits, in 64 KiB
steps, the shapes tried were `FH_E_RANGE` or their result at every step in
both hosts: plain, gzip, BGZF, restamp, GFF3 one line plain and gzip, GFA,
CR, dense JSON and YAML metadata of 20,000 nodes (plain and gzip), 220 KB
to 62 MB metadata, comment-heavy metadata, and the third review's
metadata shapes, each plain and gzip (deep nesting, many keys, block and
flow collections, scalars of line breaks, many large numbers, escapes,
anchors and aliases, FASTA and GFA headers after a stray first line),
and the fourth review's (text that only looks like exponents in quoted
names, comments and hex digests; many `1e999`, `1e-999`, `1e308`,
`1e5000` and `1.e+300`; FASTA and GFA headers after a line of a vertical
tab), plain and gzip; and, with raised header limits (64 MiB, 10 million
lines), scalars of line breaks, many items, deep items; and, since review
of #315, metadata and a restamp that fail their schema item by item
(4,000 items: about 18 MiB free; Chicory 3,000). That is evidence,
not a guarantee: the allowances are measured, not
bounds, and metadata of a shape they did not cover can need more and then
traps. They raise the least memory a combine needs (measured, Node):
about 0.5 MiB more for small metadata and for a plain restamp (charged for
its header block, not the file), a gzip sequence as a plain one since T087
(measured by its dry run; before, about 3.4 MiB more, the framer's charge,
5 MiB for a gzip GFF3: a 2 MiB gzip FASTA needed 5.5 MiB free beside the
inputs and now 2.5 MiB, a gzip GFF3 10.1 MiB and now 2.1 MiB, and under a
1 GiB `header_bytes` a gzip combine, never possible before, 2.5 MiB); for large metadata, up to 12 times its text,
decompressed (a comment-heavy file is charged for its comments: 8 MB of
comments need about 105 MiB where 24 MiB once sufficed) plus up to 10 MiB
for 20,000 nodes (dense metadata of 52 KB: 16 MiB, against 7.4 MiB); for
numbers with large exponents, 3 bytes per digit they expand to (19,000
copies of `1.5e300`, 152 KB, need about 42 MiB; they read in about 16 MiB;
2 million copies of `1e999`, rejected at `yaml_nodes`, about 220 MiB, of
which 57 MiB is the exponent charge at its cap). With raised header limits
the room grows with the header: a scalar of 300,000 line breaks, whose
header is about 600,000 lines, needs about 126 MiB.
A gzip restamp is charged for its header block, as a plain one is (an
8 MiB gzip restamp gives its result from about 11.6 MiB free).
A GFF3 sequence is charged 3 times its line 1, up to `header_bytes` + 16
bytes, for the copies of a version line (review of #318): a GFF3 of one
1 MiB line needs about 9.5 MiB free where 6.5 MiB once sufficed, a version
line padded to 600 KB about 4.6 MiB, one of 3 MB with `header_bytes`
raised to 8 MiB about 20.5 MiB.
Combine with large metadata needs about 8 to 14 times the metadata before
the record is written or rejected. A restamp's file passed as both inputs
(the same `Uint8Array` view in JS, the same `byte[]` in Java) is copied
into the module once, so it holds the file and its output, not the file
twice.
Running out of memory is the host's condition, not a verdict about the
inputs, so it is never a `rejected` result. Convert's memory is bounded by
the metadata limits (`metadata_bytes`, `header_bytes`, `yaml_nodes`,
`scalar_bytes`), not by its input's size: about 8 times the metadata it
reads, so about 0.5 GiB at the default 64 MiB `metadata_bytes`; a sequence
file's header is read by the verify path, which streams the rest.
Until 0.10 convert reserved no room and running out of memory within those
bounds trapped; from 0.10 it is `FH_E_RANGE` (the verify stream and convert
stream below).

The verify stream's memory (0.10, T013h). The verify stream
(`fh_stream_new`), and so `fh_verify_bytes` (the same stream fed the
input in 64 KiB pieces), holds only the header block and what the
transport needs (a gzip member's state, a few bytes to sniff), never the
body. A chunk is framed in place except while the transport, the
container or a header line is undecided: a first chunk of one byte (the
gzip magic needs two), an `auto` input's first piece of under 16 bytes,
and a chunk that arrives in the middle of a header line are copied, so a
piece can be held up to about three times (the piece boundaries are the
native reader's). An empty feed, or one after the read's
verdict, reads nothing and reserves nothing. Every other feed, and the
finish, first reserves and releases `VERIFY_ROOM` (256 KiB), the most one
read takes beside what it keeps; the header lines it keeps, the metadata
document, the GFF3 native directives it compares (decoded) and the
framer's state are allocated fallibly. The finish then reserves the
evaluation room, counted from the header block (or metadata) it holds, as
combine charges a metadata read: 512 KiB fixed (`room::FIXED`) plus 12
bytes per metadata byte, 512 per YAML node, 3 per exponent digit and 4
per byte of the compared GFF3 directives (their values are quoted in
warnings). It arms the check room (`SchemaRoom`, as combine's: before
each record check, room by the record's nodes and text, more for one that
fails its schema), and builds the report into an exactly sized, fallibly
allocated document. Running out in any of these is `FH_E_RANGE` with a
message that starts "memory ran out" and finishes the stream (later calls
`FH_E_STATE`). The emergency block serves only allocations of at most 4
KiB and is re-armed after each call. The verdicts are the native
verify's, however the input is split. A bounded engine stream is read
only with `Verifier::try_feed` and `try_finish`: its plain `feed` and
`finish` are `EngineError::State`.

The convert stream (0.10, T013h) is that verify stream (op `verify` for a
sequence container, `validate` for a metadata one, as the native
`convert_bytes` reads them) with convert's writer at its finish
(`Engine::convert_stream`, a `ConvertStream`; `Engine::try_convert_bytes`
is the same stream fed the whole input, which `fh_convert_bytes` now
runs). `fh_convert_stream_new` takes both containers explicitly (`auto`
or an unknown one is `FH_E_INVALID_ARGUMENT`). A feed is "complete" once
the read has its verdict (a failed read: a late header, a malformed
compressed stream): later feeds read nothing, and the finish returns the
rejection convert returns. The finish reserves room to write the record
(the room above plus 6 bytes per byte of the written header) and returns
the converted document as an exactly sized result; its JSON and data are
byte-identical to `fh_convert_bytes`' on the whole input.

Least memory (Node, free bytes beside the engine and, for the whole-input
calls, the input): about 530-540 KiB for the plain verify and convert
streams, `fh_verify_bytes` and `fh_convert_bytes` (about 650 KiB
gzipped), the same for a 581-byte, a 2 MiB and a 16 MiB FASTA in 64 KiB
chunks; more for large header blocks or metadata (about 14 MiB to verify
a 900 KB header line, 9.7 MiB for 220 KB of metadata, about 23.5 MiB for
a header of 5,000 short lines, about 4.7 MiB for four 64 KiB GFF3
directive lines of invalid UTF-8): the 512 KiB fixed evaluation room plus
the record's (12 bytes a byte, 512 a node) and its check room. These
floors are dominated by the fixed 512 KiB: 0.9's verify of a small file
fitted in almost nothing (the emergency block), but a gzipped one, or any
file with a 1 MiB body, trapped. (Decided 2026-12-13, Adam: keep this
floor in exchange for never trapping.)

Where the floor is not exact. The module's hash tables are seeded from
`random_get` (a CSPRNG; decided 2026-12-13, Adam: kept, for hash-flooding
protection), and an engine compiles a schema's validator lazily, during
its first check of a record, among allocations whose order follows those
seeds. Near its least memory, a call on a fresh engine can therefore fit
or not at random within a narrow band: measured, about 80 KB for
`fh_convert_bytes` of a record that fails its schema item by item (from
about 18.74 MB free; 1 to 2 fresh instances in 30 ran out within 50 KB
above it), and none once the engine has checked a record before. Inside
the band a call is `FH_E_RANGE` or its result, never a trap or a different
result; the tests do not assert an exact edge. A check made before does
not always remove the band, since the heap it leaves follows the seeds
too: a combine stream on an engine that has made one before gives the
plain 2 MiB case its result from 573,440 or from 655,360 bytes free,
by whether the buffers of pass 1's first chunk find a hole in the heap
(Tools#371; its sweep has the band as well). (Review of #322: before
it, framing in place in the unbounded verifier also moved combine's
metadata read into such a band, about 360 KB wide; the unbounded verifier
now allocates as in 0.9.)

The combine stream (0.9) is the push form of both passes of
`Engine::combine_path` (`Engine::combine_stream_bytes`, a `CombineStream`;
the native `combine_path`, and so the C ABI's `fh_engine_combine_file` and
PyO3's `combine_path`, now run the same two passes over 64 KiB reads of the
file). `fh_combine_stream_new` takes the metadata whole, as
`fh_combine_bytes` does (its containers checked first, the same rooms
reserved before it is read), and keeps only the record. The host then feeds
the sequence twice:

- **Pass 1.** `fh_combine_stream_hash` consumes its whole chunk: it strips
  and hashes it behind the placeholder header and releases nothing.
  `fh_combine_stream_hash_end` computes the checksum, then writes and
  validates the stamped header; it answers `write`, or `rejected`.
- **Pass 2.** `fh_combine_stream_write` strips the chunk again and releases
  the output: the stamped header (after a GFF3 version line) once the
  sequence's lead is known, then the body. Its output is bounded as the
  strip stream's is: a call stops once it has released 1 MiB (the header
  aside), one step adds at most 1,032 KiB + 64 KiB, so a call's data is
  below 2.1 MiB of body plus the header the first time, whatever the
  compression ratio. `consumed` is the input it took (`k > 0` when `n > 0`
  and the progress is `need-more`); the host feeds `(p + k, n - k)` again.
  `fh_combine_stream_finish` releases the rest and returns the written
  document, whose `output_bytes` counts every byte released.
- **Equal to combine.** The output, every write's data then the finish's,
  concatenated, and the document equal native `combine_path` on a file of
  the sequence, however either pass is split, and the passes may be split differently: 1-byte chunks, empty
  chunks, a CR and its LF apart, a GFF3 version line cut anywhere, a gzip
  member or BGZF block cut anywhere, a 3 MiB chunk. Checked by the engine's
  differential (`tests/combine_stream.rs`: the stream against
  `combine_path`, written to files, over the parity manifest's sequences
  and 186 synthetic ones, at default and narrow limits and output budgets
  of 1 MiB, 4 KiB and 1 byte) and the parity cases (every combine case
  replayed as a stream, and stream-only cases). They equal
  `fh_combine_bytes` on the whole sequence too, except for an input with two
  faults, where the one reported depends on the order they are met and the
  whole-input call (one piece) and `combine_path` (64 KiB reads) already
  differ on main: a truncated gzip GFF3 with no version line is
  `R1.gzip-truncated` whole and `G1.bad-version-line` from a file. The
  stream follows `combine_path` there. (A header block over both
  `header_bytes` and `in_memory_decompressed_bytes` is no longer such a
  case: the limit crossed first is reported however it is split; see
  Limit order under Conventions.)
- **Output is provisional until `finish`.** Pieces go out as pass 2 makes
  them, before the comparison of the passes and before a late rejection;
  only a `written` document from `finish` makes them a combined file. A
  host writing to a file writes a temporary one and renames it only then.
- **The first piece carries the GFF3 lead.** For GFF3 the first write's
  data is the version line (up to `header_bytes` + 16 bytes, held until
  its end is known), then the stamped header, then body; for FASTA the
  header, then body.
- **Rejections are results.** A rejection of the metadata (it does not
  read, its family does not fit the container) makes a stream that is
  already `rejected` (`"progress": "rejected"` from `new`). A framing
  rejection found while hashing answers `rejected`; later hash calls
  consume nothing and answer `rejected` again. A rejection of the stamped
  header (its record invalid, a header limit) is `rejected` from
  `hash_end`. A rejected stream's `write` consumes nothing and answers
  `rejected` with `consumed` 0, and `finish` returns the rejected document
  (`output_bytes` 0), the same document `fh_combine_bytes` gives. Nothing
  is released before pass 1 has ended and the header is valid, so a
  rejection there writes nothing.
- **The two passes must agree.** As `combine_path` does natively, pass 1
  keeps a keyed digest (SipHash, keyed from WASI `random_get`, which the
  host must back with a CSPRNG: a predictable key lets an adversarial
  second pass collide with the first) and the length of the stripped
  stream; pass 2 recomputes them and `finish` compares: when they differ
  `finish` fails with `FH_E_INVALID_ARGUMENT` ("the sequence changed while
  combining (the second pass differs from the first)"; natively the message
  names the file) and `"reason": "sequence-changed"`. A pass 2 that frames
  differently (a late header line it did not have) is `rejected` from the
  write that finds it. In both cases output was already released and is
  wrong: a host that writes to a file writes a temporary one and keeps it
  only when `finish` says `written`.

Memory: a combine stream holds, apart from the host's chunk copy, the
record and its stamped header (bounded by the header limits), the gzip
decoder (about 110 KiB), the header lines the framer holds, a GFF3 lead of
at most `header_bytes` + 16 bytes (a longer line 1 is not a version line,
which the framer rejects; in Wasm its copies, the verifier's and the
check's, are reserved as room, 3 bytes per lead byte, so a long line 1
is `FH_E_RANGE` rather than a trap, review of #318) and one call's output, never the sequence or the
whole output. The output buffer of a write is sized before the call,
fallibly: the header the first time, plus the chunk or 1 MiB + 64 KiB for a
plain sequence, 1 MiB + 1,096 KiB for a gzip one (a lower output budget
lowers both) (decided from the chunk
while the transport is still being sniffed); past it the buffer grows
fallibly. In Wasm working room is reserved and released before each call
(for what the call allocates infallibly: the decoder, the framer's few
bytes, a diagnostic, the result): until the lead is known, the room the
header needs (as `fh_combine_bytes` reserves with its output buffer,
without the output); after it 256 KiB (`combine::STREAM_ROOM`), after the
output buffer is sized; at `hash_end` the header's room and the room to
check it (as `fh_combine_bytes`). Memory that runs out is `FH_E_RANGE`
("memory ran out reserving room to combine in chunks (n bytes)", or
"memory ran out combining in chunks (the header block, the GFF3 version
line or the output of one call)", or the check's message), never a
verdict, and never a trap unless the allocator's 64 KiB emergency block is
already spent and almost nothing is left. A failure finishes only that
stream (later calls `FH_E_STATE`, `fh_stream_free` releases it); other
streams and the instance are unaffected; a chunk the host cannot copy in
never reaches the stream. Measured minimums under Node, total free linear
memory beside the engine and a stream made before (MiB = 2^20; the
metadata and the host's chunk copies included, the rest of the sequence
not, as the host holds it; to 16 KiB): 0.55 MiB in 64 KiB chunks, for a
2 MiB and a 16 MiB sequence alike, 300,000 CRLF records, and a late header
after 3 MB (rejected); 1.5 MiB for a 900 KB header line in the sequence
(hashed in 4 KiB chunks); 2.2 MiB when pass 2 grows from 4 KiB to 1 MiB
chunks; 2.4 MiB for a gzip of 400,000 records (290:1) as one chunk; 4.2 MiB
for BGZF-shaped members in 1 MiB chunks; 6.3 MiB for a GFF3 line 1 of
1 MiB (rejected; 2.8 MiB before its lead was charged as room, review of
#318), 6.2 MiB for a version line padded to 600 KB and 26.4 MiB for one
of 3 MB with `header_bytes` raised to 8 MiB; 9.1 MiB for 220 KB of
metadata (to 64 KiB); 18.3 MiB for metadata of 4,000 items each failing
its schema (rejected at `hash_end`; to 256 KiB; review of #315's 19,988
items at the `yaml_nodes` limit needed 90 MiB). A 4.5 GiB FASTA, generated and
fed in 1 MiB chunks, combines in 6.7 MiB of linear memory under Node
(7,012,352 bytes; 44 s for both passes, the output checked by a verify
stream in a second instance).

Argument checks, in order: at `fh_combine_stream_new` the engine handle
(`FH_E_INVALID_HANDLE`), the metadata (`FH_E_NULL_ARG` for a NULL pointer
with a nonzero length), then the containers (`FH_E_INVALID_ARGUMENT`, as
`fh_combine_bytes`). At every later call: the stream handle
(`FH_E_INVALID_HANDLE` for a handle that is not a combine stream, of
another stream type too), then `FH_E_STATE` once finished or failed, then
the pass order (`FH_E_STATE`: `hash` and `hash_end` belong to pass 1,
`write` and `finish` to pass 2, so a write before `hash_end`, a hash or a
second `hash_end` after it, and `finish` before it are refused), then the
chunk (`FH_E_NULL_ARG` for a NULL pointer with a nonzero length). Every
failure from the pass order on, and every failure of the call itself,
finishes the stream; a rejection does not (it is a result). `fh_stream_free`
releases a stream in any state (a handle already freed is ignored). The
engine may be freed while its streams live.

The migrate calls (0.12, specs/020 T062) are the engine's migrate
(specs/020 contracts/migrate.md) on bytes: `Engine::migrate_bytes`, its
push form `Engine::migrate_stream` (`MigrateStream`), and the ledger merge
(`Ledger::from_json_with`, `Ledger::insert`, `Ledger::rewrite_json`). The
C ABI's `fh_engine_migrate_bytes`/`fh_engine_migrate_stream_*` and PyO3's
`migrate_bytes`/`MigrateStream` are the same calls; this interface has no
path variant and no file system (below).

- **Arguments.** `c` is any `FH_C_*` value (`FH_C_AUTO` sniffs); another
  value is a usage error (`bad-options`, "container N is not an FH_C_*
  value"). `(opts_p, opts_n)` is the options document (M2: `operations`,
  `edits`, `ledger` as `[{"source", "document"}]`, `check_only`, `label`),
  or empty for the defaults; it is read with the engine's limits as the C
  ABI reads it.
- **The document.** The result JSON is the M9 migrate document in
  `snake_case` (`report_version`, `status` `migrated`, `unchanged`,
  `needs-input` or `refused`, `changes`, `needs`, `ledger_entry`,
  `output_bytes`, `provenance`, ...), `Migration::to_json`'s bytes: the C
  ABI's document is the same after its keys are converted to camelCase.
  It is built after the working room for it (256 KiB plus 128 bytes per
  node of its trees) is reserved; when that does not fit the call is
  `FH_E_RANGE` with the error document of the migration so far.
- **The output.** The result's data is the output (plain bytes, whatever
  the input's compression, M2) for `migrated` without `check_only`, and
  empty for every other status and for a check.
- **Errors.** A usage error (M6.5) is `FH_E_INVALID_ARGUMENT` with
  `"reason"` its code and `"document"` the M9.2 error document; a memory
  failure (`MigrateError::OutOfMemory`) is `FH_E_RANGE`, and an engine
  failure its code (a gzip decoder that does not fit `FH_E_RANGE`), both
  with the document. These are the C ABI's codes.

The migrate stream is the push form of `Engine::migrate_path`'s two
passes, as the combine stream is of `combine_path`'s. The host feeds the
input twice:

- **Pass 1.** `fh_migrate_stream_hash` consumes its whole chunk and
  releases nothing. A usage error found once the header block has ended
  (`no-target`, `reserved-pointer`, ...) is its failure.
  `fh_migrate_stream_hash_end` decides the status: `{"progress": "write",
  "output_bytes": n}` when the input migrates (`n` is the output's size),
  else `{"progress": "done", "document": {...}}` with the document, for
  every other status and for `check_only`; there is then no pass 2, and
  `fh_migrate_stream_finish` returns the same document.
- **Pass 2.** `fh_migrate_stream_write` reads the chunk again and releases
  the output (the new header first, then the body). Its output is bounded
  as the combine stream's is (a call stops once it has released 1 MiB;
  one step adds at most 1,032 KiB + 64 KiB); `consumed` is the input it
  took (`k > 0` when `n > 0`), and the host feeds `(p + k, n - k)` again.
  `fh_migrate_stream_finish` releases the rest (a metadata output whole,
  after the second read's digest matches: it is accounted by
  `metadata_bytes`, not the stream's output budget) and returns the
  document.
- **Output commitment** (T054a item 27). The output is provisional until
  `fh_migrate_stream_finish` returns `migrated`. Pass 2 must feed the
  bytes pass 1 did, compared as the raw bytes fed (the same records
  recompressed differ): when it does not, the finish returns `refused`
  with `MIGRATE.input-changed` (a status, not a call failure) and no data,
  and the output already released is wrong. A consumer discards what it
  received unless the finish says `migrated`, and writes a named
  destination through a temporary file and a rename (M10.6, below).
- **Memory.** Every `hash` and `write` call reserves the engine's stream
  working room (`combine::STREAM_ROOM`, 256 KiB) before it starts, beside
  the chunk the host copies in; pass 1 of a gzip input holds two decoders
  (the source's and the hasher's) and the restamp at once. Running out is
  `FH_E_RANGE`, never a trap, and finishes the stream; the instance stays
  usable. The module holds one chunk, one output piece, the header block
  and the pass-1 state, never the input. As for every stream that reads a
  record, there is no exact edge: the JS and Java sweeps (`api.test.js`
  memory-10, `FhCoreTest`) assert `FH_E_RANGE` or the result byte for byte
  at every step, and always the result past the first result plus 256 KiB.
  A 2 MiB FASTA migrates in chunks of 64 KiB from about 1.2 MiB free
  beside the engine under Node, its gzip from about 2.7 MiB.
- **Options, ledgers and entries.** `fh_migrate_bytes`,
  `fh_migrate_stream_new` (and every later call of its stream) and
  `fh_migrate_ledger_merge` reserve room in proportion to the options
  document, the ledger and the entry (their bytes and their JSON nodes,
  within the M12 read limits) before the engine reads them, so a large
  label, operation, ledger option, ledger or entry runs out as
  `FH_E_RANGE`, never a trap (`api.test.js` memory-11, `FhCoreTest`).
  A stream's later calls reserve room for what they copy from the
  options, sized from the parsed operations, edits and label (their
  values' nodes and text), not from the options text; the ledgers, read
  and merged once by `fh_migrate_stream_new`, take none.

Argument checks, in order, as the combine stream's: at
`fh_migrate_stream_new` the engine handle, the options (`FH_E_NULL_ARG`
for a NULL pointer with a nonzero length), then the container and the
options document (usage errors, with the document). At every later call:
the stream handle (`FH_E_INVALID_HANDLE` for a handle that is not a
migrate stream), then `FH_E_STATE` once finished or failed, then the pass
order (`FH_E_STATE`, plain text, no document: `hash` and `hash_end` belong
to pass 1, `write` to pass 2, `finish` to pass 2 or after `done`), then the
chunk. Every failure from the pass order on finishes the stream.
`fh_stream_free` releases a stream in any state.

`fh_migrate_ledger_merge` returns the ledger document (M8: `snake_case`,
`ledger_version` "1.0") as the result's data, with
`entry` merged into `ledger`. An empty, all-white-space or `null` entry
only normalises the ledger; an empty ledger is an empty one. The ledger is
read with `Ledger::from_json_with` (source name `ledger`), so a ledger
this engine reads but cannot write back without dropping data is
`bad-ledger`, and a conflicting entry `ledger-conflict`; an entry that is
not an object of exactly `file`, `header_type`, `old` and `new` (strings,
`file` may be null; read by the engine's bounded JSON reader, so a
duplicate key is refused too), or over `metadata_bytes`, is `bad-options`. Each is
`FH_E_INVALID_ARGUMENT` with its code and the error document. The JSON is
`{"ledger_bytes": n}`. The call cannot know whether the output the entry
names is in place: a host writes the ledger only after that output is
committed (M8.3).

**Files are the hosts'.** The rules every host follows, and the cases each runs, are
[host-file-safety.md](../../021-shared-binding-layer/contracts/host-file-safety.md)
(specs/021). The module has no file system, so the named-path
check and the atomic write (M10.6, M13.1) are each host's own, tested by
name: JS `migrateFile`, `checkPaths` and `AtomicOutput`
(`js/test/migrate-atomic.test.mjs`), Java `FhEngine.migrateFile`,
`FhMigratePaths` and `FhAtomicOutput` (`MigrateAtomicTest.java`): two paths
that are the same file (by identity, or a new path's parent and folded
name) are `FH_E_INVALID_ARGUMENT` with reason `same-file`, an output that
exists and is not a regular file reason `bad-options` (no document: the
module never sees them; a code, a reason and a message, unlike the C
ABI's). An existing path is identified as given (the system follows its
links and reads its `..`); a new one by its parent resolved by the system
and its name, never with `..` collapsed as text, so `link/..` is the link
target's parent. The input is opened once and read twice through that
handle; a directory is `bad-options`, a missing input `FH_E_IO`. The
output is written to `.NAME.fhmigrate-XXXXXX` beside the target, created
only once pass 1 says there is output (so an input that does not migrate
needs no writable directory; a temporary file that cannot be created, in
a read-only directory say, is `FH_E_IO` and nothing is touched), and
renamed into place only when the status is `migrated`; any other status,
a failure, or a failed rename deletes it and leaves the target as it was.
A check takes a null output: a check with an output, and a null output
for an input that migrates without a check, are `bad-options`, before
anything is written.

Parent links (0.6) are `fh_engine_verify_parent_links` of the C ABI on
bytes: the target's `derivedFrom` claims checked against candidate parents
(rule C3). `target_c` is the target's container (`FH_C_AUTO` sniffs its
content), `(t_p, t_n)` its bytes, `flags` 0 or 1 (`FH_PL_REQUIRE_ALL`:
unchecked claims are failures). `(d_p, d_n)` is the parents' descriptor
table, 20 bytes per parent, five little-endian u32s: the label's pointer
and length (UTF-8, display text only), the container (an `FH_C_*` code as
an i32; `FH_C_AUTO` sniffs content, never the label), and the data's
pointer and length (gzip/BGZF allowed); `(0, 0)` is no parents. A parent's
identity in the result is its index in the table; labels need not be
unique, are echoed verbatim and escaped in messages. Every buffer is the
host's and is only read during the call (one buffer may back several
parents and the target). There are no paths: the module reads no files.

The checks come first, in this order, each a call failure with no result:
the engine handle; the target and the table, each a NULL pointer with a
nonzero length (`FH_E_NULL_ARG`); a table whose size is not a multiple of
20; the target container ("unknown target container"); the flags ("unknown
flags 0x.."); then each parent in turn: its label or data a NULL pointer
with a nonzero length (`FH_E_NULL_ARG`, "parent i: label is NULL with
nonzero length", "parent i: data is NULL with nonzero length"), its label
("parent i: label is not UTF-8") and its container ("parent i: unknown
container"); then the engine's limits, as `fh_engine_verify_parent_links`
gives them: more than `parent_link_parents` parents, or a label over
`parent_link_label_bytes` bytes (4096 each by default, raisable with
`raise_limits`). All but the NULL pointers are `FH_E_INVALID_ARGUMENT`.
All of these come before anything sized by the parents is allocated, so
they never depend on the memory free. (The C ABI checks a parent's label
and container when it is added to the set, before the call, so there too
they come before the call's own checks.)

Its memory: the module holds the inputs (copied in by the host), every
parent's report and reference view, the target's report and the document.
Nothing about the result can be a verdict on memory: running out is
`FH_E_RANGE`, never a `fail` or `not-run` status and never a trap. The
engine's work does not allocate fallibly, so in the module it reserves
working room and releases it at once before each step that grows with the
inputs, as combine does ("memory ran out reserving room to ... in the
parent-link check; use a host with more memory"):

- the call's tables, after the limits: 512 KiB plus three times the
  per-parent records (the computed parent, its row, its reference view, its
  diagnostics) for each parent;
- before reading each input: 512 KiB, plus, for the target once and for a
  parent twice (its reference view reads its header again and keeps a
  second record), the room combine reserves before reading metadata of that
  container (512 KiB, 12 times the header block or metadata read, 512 bytes
  per estimated YAML node, 3 bytes per exponent digit, the framer's room;
  see above). An `auto` input is charged for the container it sniffs (a
  gzip one by inflating at most 64 KiB, after 512 KiB is reserved for the
  inflater). The node estimate counts delimiters; an alias can repeat a
  subtree, so text with both an anchor and an alias (a `&name` and a
  `*name` where tokens start) is charged the node limit, and a `*` or `&`
  in prose is not;
- once each input's record is read, before it is checked (as in combine,
  below): 512 KiB plus 1 KiB per node and twice its text, counted from the
  record; and, when the record fails its schema, 4 KiB more per node of
  the fields its schema describes and four times their text (an unknown
  or extension field counts as its key: the validator reports and quotes
  nothing below it; FHGFF3's schemas, whose root `anyOf` and `not` quote
  the whole record, count it all). The schema validator builds every
  error before the first is reported, several per node of a list that
  fails item by item, and a list of links can keep a warning per node:
  measured natively at up to about 4,070 and 610 bytes a node. A record
  that fails its schema is charged so whatever the number of errors (they
  are not known until they are built). A record without a `checksum`
  (combine's metadata, as a rule) is judged by its schema with
  `checksum` not required: its absence alone is one error, not charged;
- before the verdicts: the claims, the parent indices each keeps and the
  largest transient pair, counted exactly from the digests without
  allocating, the claims' text, each diagnostic's message counted from the
  labels and claim text it shows (escaped, cut, at most 8 labels) plus
  256 bytes, and the labels.

The document is then written in pieces (a claim, a parent row, a report, a
diagnostic): first into a counter, then into one buffer of exactly that
size, allocated fallibly ("the parent-link document of n bytes does not
fit in the module's memory"), with room for the largest piece's JSON tree
(256 KiB plus 128 bytes per node and twice its text) reserved and released
before each pass. Natively nothing is reserved; whenever memory suffices
the document is the native one, byte for byte.

Swept across the point where the call's result first fits (Node in 64
KiB steps, 256 KiB for its five slowest shapes, Chicory in 64 KiB to 1
MiB steps), every step was `FH_E_RANGE`
or the result, byte for byte, and the instance stayed usable: under Node
the golden vector, a 2 MiB parent, three gzip parents, a sniffed gzip
parent, three parents with 220 KB headers, one such header gzip, a dense
header (6,500 flow mappings), 220 KB of metadata as a parent, 1,000
parents, 2,000 claims against 100 parents, a large target, a record that
fails its schema item by item (4,000 items) as the target, a parent and a
metadata target, an FHT target of 4,000 empty claims, 13,000 links that
each warn, a `*` in a parent's prose and a failing list at the node limit
(19,900 items); under Chicory the golden vector, gzip parents, a large
header, 1,000 claims against 50 parents and a failing record (3,000
items) as the target and as a parent. Parent links, combine, strip and
SeqCol were also called with almost nothing left beside their inputs
(from 64 bytes short of them to 1.6 KB past; parent links and combine
under Chicory too): `FH_E_RANGE` or the result, never a trap. That is
evidence, not a guarantee: the allowances are measured, not bounds. The
room raises the least memory a call needs (Node): about 1.6 MiB free for
the golden vector (with or without a `*` in prose), 3.8 MiB for a 2 MiB
parent, 7.6 to 8 MiB for a small gzip parent or 1,000 parents, 26 to 28
MiB for headers of about 220 KB, 42 MiB for 2,000 claims against 100
parents, 23 MiB for a record failing its schema 4,000 times, 48 MiB for
4,000 empty FHT claims, 55 MiB for 13,000 warning links and 119 MiB for a
failing list at the node limit.

The FHGM model check (0.7) is `fh_engine_fhgm_check_models` of the C ABI
(ABI 0.5's section of `fhcore.h`), PyO3's `fhgm_check_models` and
Tools-Python's `bioheaders.fhgm.check_models(data, predecessors)` on bytes:
the selected model contract's rules (B1, K1 to K6) over one carrier's exact
bytes. `(p, n)` is the carrier as the reference's library receives it
(already decompressed: a gzip carrier is read as the bytes it is, as the
reference does). `(d_p, d_n)` is the prior snapshots' descriptor table, 8
bytes per predecessor, two little-endian u32s: the data's pointer and
length; `(0, 0)` is none. The predecessors are the only history a revision
pointer resolves against (K6). `contract` is 0 (`FH_FHGM_NATIVE`, the
published native contract 0.1) or 1 (`FH_FHGM_DRAFT`, the historical V7
replay); `flags` combines bit 0 (FH_FHGM_ENABLED) and bit 2 (FH_FHGM_EVIDENCE).
With bit 2, [D4 report semantics](../../014-w6-fhgm-k-rules/report-evidence.md)
apply to the selected and predecessor rules. Without it the original report
remains byte-compatible. The engine reads no
environment: `FH_FHGM_ENABLED` is the reference's
`BIOHEADERS_EXPERIMENTAL_FHGM` and `contract` its
`BIOHEADERS_FHGM_CONTRACT`. Without the flag the result is the `lane`
status with the reference's text. Every buffer is the host's and is only
read during the call (one buffer may back several predecessors and the
carrier). There are no paths.

The checks come first, in this order (the C ABI's), each a call failure
with no result: the engine handle; the carrier, a NULL pointer with a
nonzero length (`FH_E_NULL_ARG`, "data is NULL with nonzero length"); the
flags ("unknown flags 0x.."); the contract ("contract must be
FH_FHGM_NATIVE or FH_FHGM_DRAFT"); the table, a NULL pointer with a nonzero
length (`FH_E_NULL_ARG`) or a size that is not a multiple of 8; then each
predecessor in turn, a NULL pointer with a nonzero length (`FH_E_NULL_ARG`,
"predecessor i is NULL with nonzero length"). The others are
`FH_E_INVALID_ARGUMENT`. All of these come before anything sized by the
inputs is allocated, so they never depend on the memory free. The engine
has no limit on the number of predecessors (nor has the C ABI); its read
limits (`header_bytes`, `header_lines`, `yaml_nodes`, ...) apply to the
carrier and to each predecessor, and are a `limit` result, as natively.

Its memory: the module holds the inputs (copied in by the host), the
selected contract's compiled schemas (once per instance), the parsed
carrier and each kept snapshot, and the document. Running out is
`FH_E_RANGE`, never a `reject`, `raised` or `limit` result and never a
trap. As for parent links, the engine's work does not allocate fallibly,
so in the module it reserves working room and releases it at once before
each step that grows with the inputs ("memory ran out reserving room to
... in the FHGM model check; use a host with more memory"):

- before the registry is first read (once per instance; a closed lane
  reads it too): 64 KiB and 16 bytes per byte of its 13 KB of JSON; a
  closed lane needs nothing more. Past the lane: 512 KiB, or 1 MiB on the
  first open run (the contracts are compiled once per instance), plus
  about 1.5 KiB per predecessor (each one's evidence, its kept snapshot
  and its view);
- before reading the carrier and each predecessor: the room combine
  reserves before reading a plain GFF3 file's header (512 KiB, 12 times
  the header block read, 512 bytes per estimated YAML node, 3 bytes per
  exponent digit, the framer's room; see above), up to the read limits;
- before each schema check (the FHGFF3 base, the transport, each model
  record), as `SchemaRoom` (above): 1 KiB per node and four times the
  text checked, and when the check fails, 4 KiB per node and four times the
  text more (FHGFF3's root `anyOf` and `not` quote the whole record, so a
  carrier that fails its base schema is charged for all of it);
- before the checksum (the scan's header and the header text it
  restamps), the K3 identities (the records' text), the K4/K5 inventory
  (192 bytes per GFF3 row that declares an `ID=` and twice the IDs' text,
  the column table of the widest row, and ten bytes per byte of the
  longest ID: a refusal shows an ID backslash-replaced, up to four bytes a
  byte, and `repr`'d, up to five, each built in a buffer of its exact
  size, since row data is not bounded by the header limits), each
  kept snapshot (its records), each refusal (twice its message) and the
  K6 pointers (each pointer's text against the history's records).

The document is then written without a JSON tree: first into a counter,
then into one buffer of exactly that size, allocated fallibly ("the FHGM
document of n bytes does not fit in the module's memory"), after room for
the report's lines is reserved. Natively nothing is reserved; whenever
memory suffices the document is the native one, byte for byte (the parity
replay; and a differential against PyO3's dicts over 7,088 inputs: every
parity case and mutations of them).

Swept across the point where the call's result first fits (Node in 64
KiB steps, 256 KiB for its two slowest shapes; Chicory in 64 KiB to 1 MiB
steps), every step was `FH_E_RANGE` or the result, byte for byte, and the
instance stayed usable: under Node a revision with its predecessor
(native and draft), the lane closed, a gzip carrier, a stale checksum,
20,000 rows, 400 models and rows, a revision of 500 records with and
without its predecessor, 300 predecessors, a revision of 20,000 rows with
its 1.1 MB predecessor (2.2 MB in all), header,
transport and record items failing their schema (4,000), a record failing
at the node limit (19,900 items), records and headers failing with
control text (150,000 and 250,000 `\x01`), a header failing with 15,000
control strings, a 500 KB schema URL, an extension at the node limit, a
feature ID shown escaped (60,000 `\u2028`), 50 models with 20,000-byte
versions, a row of 2,000,000 columns, a 500 KB row ID, row IDs that are
not UTF-8 with a bad escape (110,000 and 420,000 bytes of 0xff, 1,100,000
of `\x01`, and 110,000 in a predecessor), a raise and a header over its
limit; under Chicory a revision, 20,000 rows, 100 predecessors, a 500 KB
schema URL, a record failing 3,000 times, and row IDs of 420,000 bytes
of 0xff (in the carrier) and 110,000 (in a predecessor). A
revision was also called with almost nothing left beside its inputs, in
both hosts: `FH_E_RANGE` or the result, never a trap. That is evidence,
not a guarantee: the allowances are measured, not bounds. The least
free memory a call needs, in all (Node, MiB of 2^20 bytes, the inputs the
host copies in included): 0.25 for a closed lane on a fresh instance (the
registry); 1.0 for a small revision, the draft lane, gzip or a stale
checksum (the first open run's contracts); 1.4 for 300 predecessors; 5.0
for a row ID of 110,000 bytes of 0xff with a bad escape (in the carrier
or a predecessor); 5.8 for 20,000 rows; 6.3 for the escaped feature ID;
6.9 for the 500 KB row ID; 8.0 for 400 models and rows; 8.2 for the
revision of 20,000 rows with its predecessor; 8.7 for transport items
failing; 9.8 for the 500 KB schema URL; 9.9 for record control text;
10.0 for the raise; 15.0 for a revision of 500 records (14.9
unresolved); 16.0 for header control text; 16.7 for a header over its
limit; 18.6 for a row ID of 420,000 bytes of 0xff (its refusal, shown
three times in a document of 8.8 MB); 21.1 to 21.2 for header or record
items failing 4,000 times; 25.3 for an extension at the node limit; 26.0
for the long versions; 28.5 for the row of 2,000,000 columns; 34.8 for a
row ID of 1,100,000 `\x01`; 82.0 for a header failing with 15,000
control strings (FHGFF3's root schema quotes the whole record, so the
whole record is charged as failing); and 112.8 for a record failing at
the node limit.

Two companions of the native FHGM API are not exported: the C ABI's
`fh_fhgm_bundle` (this engine's copy of a lane's registry entry and the
digests of its pinned bytes) and PyO3's `PY_UNICODE_VERSION` (the Unicode
version of the engine's `repr`). They let a caller that carries its own
registry copy, or Python's `unicodedata`, compare before it trusts the
engine; a JS or Java host has neither to compare with. Such a host trusts a
report only when `divergences` (and `inexact`) are empty, which already
marks every run whose result depends on them (`unicode-repr` among them).

Engine options (JSON object, all keys optional; empty input = defaults):
`profile` (string), `limits` and `raise_limits` (objects of `LimitKind` names
to non-negative integers, as `fh_options_set_limit`/`fh_options_raise_limit`),
`draft_lanes` (array of strings). Unknown keys or names are
`FH_E_INVALID_ARGUMENT`; an unavailable profile or lane is
`FH_E_INCOMPATIBLE`. The text is read as every other options document, under
the default `metadata_bytes`, `yaml_nodes`, `yaml_depth` and `scalar_bytes`: a
text over one of them, or a key given twice (which 0.11 accepted, keeping the
last), is `FH_E_INVALID_ARGUMENT`. `fh_engine_new` is `FH_E_RANGE` when the
memory for the text or the engine cannot be had.

## Result documents

- **Report** (`fh_result`): `outcome`, `container`, `layers[]` (`layer`,
  `status`, `not_run_reason`), `diagnostics[]` (`severity`, `code`, `rule`,
  `layer`, `message`, `header_line`, `byte_offset`, `byte_len`,
  `json_pointer`), `selection` (`header_type`, `release`, `schema_file`,
  `schema_sha256`, `rule`, `draft`) or null, `checksum` (`stated`, `computed`,
  `matches`, `covered_bytes`) or null, `metadata` (exact numbers, source key
  order) or null, `provenance` (`engine_version`, `abi_version`, `bundle_id`,
  `bundle_manifest_sha256`, `spec_commit`, `profile_id`, `profile_sha256`,
  `limits_applied` {name: {`value`, `raised`}}).
- **Header report** (PyO3 `gff3_header_report`): `status` (`report`,
  `raised`, `limit`), `report` (`present`, `header_type`, `placement`, `yaml`,
  `checksum`, `schema`, `genome_link` as {`ok`, `message`}, `genome_match`,
  `genome_detail`, `warnings`) or null, `inexact[]`, `reference_raises`
  ({`type`, `message`}: the reference raises where the engine reports) or null,
  `raised` ({`type`, `message`, `exact`}) or null, `diagnostic` or null.
- **Strip** (PyO3 `strip_bytes` without the payload): `status` (`stripped`,
  `rejected`), `header_lines`, `header_bytes`, `payload_bytes`,
  `written_bytes`, `diagnostic`.
- **SeqCol** (PyO3 `seqcol_bytes`): `status` (`computed`, `rejected`,
  `not-utf8`), `digest` (level 0) or null, `level1` ({`names`, `lengths`,
  `sequences`}) or null, `names[]`, `lengths[]`, `sequences[]` (`SQ.`
  refget identifiers), `warnings[]`, `message` (the reference's, for
  `not-utf8`) or null, `diagnostic` (for `rejected`: the framing
  diagnostic, or `LIMIT.seqcol-memory-bytes` for a collection over the
  `seqcol_memory_bytes` limit) or null. A JS host refuses a document over V8's longest string
  (`MAX_RESULT_JSON_BYTES`, 536,870,888 bytes) with `FH_E_RANGE`, and the
  instance stays usable; the JVM host refuses the same size
  (`FhCore.MAX_RESULT_JSON_BYTES`) rather than run out of heap.
- **Written** (PyO3 `combine_bytes` / `convert_bytes` without `output`,
  which is the result's data): `status` (`written`, `rejected`),
  `header_type` (`FHR`, `FHP`, `FHGFF3`, `FHT`) or null, `checksum` (the
  stamped checksum; null for convert and when rejected), `output_bytes`
  (the data's length; 0 when rejected), `warnings[]` (diagnostics: the
  selection and R14 warnings, which the reference CLI prints as `TYPE:
  warning: message`) and `diagnostic` (the rejection) or null.
- **vitalStats** (PyO3 `vital_stats_bytes`; the stream's `finish` too): `status` (`computed`,
  `rejected`, `no-stats`), `total_base_pairs`, `number_contigs`,
  `number_scaffolds`, `contig_nx` (`[N50, L50, N90, L90]`, null when every
  base is N), `scaffold_nx`, `gc_hundredths` (null without A/C/G/T/U), each
  null unless computed, `warnings[]`, `message` (for `no-stats`) or null,
  `diagnostic` (for `rejected`) or null.

- **Parent links** (PyO3 `verify_parent_links`): `status` (`pass`, `fail`,
  `not-run`; never `pass` unless every claim matched), `require_all`,
  `claims[]` in header order (`index`, `header_type` and `checksum`, each
  null for an incomplete claim's missing text, `relationship`, `verdict`
  `checked-pass`/`checked-fail`/`not-checked`, `reason` null or
  `no-supplied-parent-of-type`/`no-readable-parent-of-type`/
  `incomplete-claim`, `parents[]`: the indices it names), `parents[]` in
  call order (`label` verbatim, `disposition` `recorded-match`/
  `not-recorded`/`unchecked`/`compared-no-match`, `code` and `message` of
  an unchecked parent's first error or null, `report`: the parent's own
  verify report, never folded into `status`, and `reference`: the
  reference reader's view, Tools-Python `cli._parent`, with `status`
  `read`/`unread`/`raised`/`limit`, `checksum`, `header_type` and
  `metadata` (read), `reason` (unread), `type` and `message` (raised),
  `exact` (unread and raised: whether the reason or message is the
  reference's own text; when false the status itself can differ) and
  `diagnostic` (limit), each null where it does not apply), `target` (the
  target's report), `diagnostics[]` (diagnostics with `parent`, an index or
  null) and `notices[]`.
- **FHGM** (PyO3 `fhgm_check_models`, Tools-Python `FhgmResult`):
  `status` (`report`, `lane`: the lane is closed or its pinned bytes
  drifted, `raised`: the reference raises reading the carrier or a
  predecessor, `limit`: an engine limit), `report` or null (`label`,
  `contract`, `model`, `header`, `feature` (`pass`, `reject`, `not-run`),
  `checksum` (`verify`, `stale`, `not-run`), `feature_reason`, `rule`,
  `reason`, `base`, `base_sha256`, `records`, `pointers[]` (`modelId`,
  `verdict`, `detail`), `history`, `disclosure`, `rules` (`K1` to `K6`,
  each `{status, reason}`), `snapshots[]` (`subject`, `rules`),
  `warnings[]`, `lines[]`: the report block), `inexact[]` (fields whose
  text is the engine's own), `divergences[]` (pinned divergences the run
  touched), `message` (lane), `raised` (`{type, message, exact}`),
  `diagnostic` (limit), each null unless its status. A caller that must
  behave as the reference trusts a report only when `inexact` and
  `divergences` are empty, and a raise only when `raised.exact` is true
  and `divergences` is empty.

Every field of the engine structs is projected (`src/api.rs` destructures
them without `..`), and `tests/shapes.rs` pins each object's keys to the PyO3
dicts and the C accessor fields. Where the shapes differ, it is by design:

| Field | Wasm | PyO3 | C ABI |
| --- | --- | --- | --- |
| `layers[]` | objects `{layer, status, not_run_reason}` | tuples `(layer, status, not_run_reason)` | `fh_result_layer_status` |
| `provenance.limits_applied` | `{name: {value, raised}}` | `{name: (value, raised)}` | `FH_PROV_LIMITS_APPLIED`: JSON array of `{kind, value, raised}` |
| strip payload | the result's binary data | `payload` key | the caller's writer |
| combine/convert output | the result's binary data | `output` key | `fh_written_output` |
| parent-link reports | this interface's reports | `report_to_py` dicts | borrowed `fh_result`s |
| parent-link reference view | `{status, ...}`, every key present | the same dict | `fh_parentlinks_parent_reference*` (fields 0-6) |
| FHGM `report.contract` | the contract's identity as an object | its compact JSON text | `FH_FHGM_CONTRACT`: the same text |
| FHGM `report.lines` | an array of lines | `lines` | `FH_FHGM_TEXT`: the lines joined by LF |

JSON objects are named-key objects throughout (no tuples), so every host's
JSON reader sees the same shape.

Both hosts bound what they copy out of a result: the document
(`MAX_RESULT_JSON_BYTES`, above) and the binary data
(`MAX_RESULT_DATA_BYTES`: JS 2^32 bytes, more than any buffer of the
module, at most 2^31 - 1 bytes;
Java `Integer.MAX_VALUE - 8`, the longest array). Either bound can be
lowered (`maxResultJsonBytes`, `maxResultDataBytes`). Data over it, or (JS)
data whose copy the JavaScript heap cannot allocate, is `FH_E_RANGE`; the
result is freed in the module and the instance stays usable. On the JVM a
heap too small for the copy throws `OutOfMemoryError`, which escapes the
call without poisoning the instance.

## Versioning

`wasm_interface` is `major.minor`, separate from the C ABI version.

- While the major is 0, the **minor is the compatibility unit**: a host built
  for 0.x works with any 0.x module of the same minor and must refuse another
  minor. Within a minor, a module may add exports and add keys to result
  documents (hosts ignore keys they do not know); it never removes or renames
  an export, changes a signature, a sentinel or a code, or removes or retypes
  a key.
- From 1.0 the usual rule applies: a host for 1.x works with any module 1.y
  with y >= x, and only the major breaks compatibility.
- The hosts in this repository check the major and, while it is 0, the
  minor at instantiation, and ship with the module they were tested
  against (one module per package version).
- 0.2 added exports only. The 0.1 hosts checked only the major, so they
  would load a 0.2 module (they never call the new exports); the 0.2 hosts
  also check the minor and refuse 0.1 and 0.3.
- 0.3 added exports only; the 0.3 hosts refuse 0.2 (whose module lacks
  them) and 0.4. A 0.2 host refuses a 0.3 module by the same rule.
- 0.4 added exports only; the 0.4 hosts refuse 0.3 (whose module lacks
  them) and 0.5. A 0.3 host refuses a 0.4 module by the same rule.
- 0.5 adds no export but changes behaviour a 0.4 host could rely on: the
  SeqCol collection's limit and its rejection's diagnostic code
  (`LIMIT.in-memory-decompressed-bytes` becomes `LIMIT.seqcol-memory-bytes`), and
  the engine options accept `seqcol_memory_bytes`. A changed code is outside what
  a minor may change, so it is a new minor: the 0.5 hosts refuse 0.4 and
  0.6, and a 0.4 host refuses a 0.5 module.
- T013g (still 0.5): `fh_strip_bytes` that runs out of memory is
  `FH_E_RANGE` where it trapped. Whenever memory suffices it is 0.5's call:
  the same exports and signatures, sentinels, documents and keys, payloads,
  diagnostics and codes. Rejections and call failures come first, as
  before, and the parity cases are byte-identical to the 0.5 module's.
  `FH_E_RANGE` is a code every 0.5 host already handles on every call (an
  input it cannot allocate). A trap is not behaviour a host can rely on: it
  discards the instance. So the minor is unchanged, and a 0.5 host works
  with the module before and after. (The C ABI stays 0.7 for the same
  reason: `fh_engine_strip_bytes` returns `FH_E_RANGE` where the process
  aborted.)
- 0.6 adds an export (`fh_verify_parent_links`) and its document; nothing
  else changes. The 0.6 hosts refuse 0.5 (whose module lacks it) and 0.7; a
  0.5 host refuses a 0.6 module by the same rule. The C ABI stays 0.7: the
  engine gains only an additive Rust API.
- 0.7 adds an export (`fh_fhgm_check_models`) and its document; nothing
  else changes (every other export's parity case is byte-identical to
  0.6's, but for the five `fh_engine_new` cases, whose `info` shows
  `wasm_interface` "0.7"). The 0.7 hosts refuse 0.6 (whose module lacks it) and 0.8; a 0.6
  host refuses a 0.7 module by the same rule. The C ABI stays 0.7: the
  engine gains only an additive Rust API (`Engine::try_fhgm_check_models`,
  `FhgmTryError`).
- 0.8 adds three exports (`fh_vital_stats_stream_new/feed/finish`) and
  `fh_stream_free` accepts their stream; `fh_vital_stats_bytes` that runs
  out of memory is `FH_E_RANGE` where it trapped. Every 0.7 parity case is
  byte-identical, but for the five `fh_engine_new` cases (`wasm_interface`
  "0.8"). The 0.8 hosts refuse 0.7 (whose module lacks the exports) and
  0.9; a 0.7 host refuses a 0.8 module by the same rule. The C ABI stays
  0.7: the engine gains an additive Rust API (`Engine::vital_stats_stream`,
  `VitalStatsStream`, `vitalstats::ROOM`, `REFERENCE_CHUNK`) and
  `VitalStatsError::OutOfMemory`, which the C ABI maps to the existing
  `FH_E_RANGE` and PyO3 to `MemoryError` (natively reached only when an
  allocation fails, which aborted before).
- 0.9 adds five exports (`fh_combine_stream_new/hash/hash_end/write/finish`)
  and `fh_stream_free` accepts their stream. Every 0.8 parity case is
  byte-identical, but for the five `fh_engine_new` cases (`wasm_interface`
  "0.9"). The 0.9 hosts refuse 0.8 (whose module lacks the exports) and
  0.10; an 0.8 host refuses a 0.9 module by the same rule. The C ABI stays
  0.7: the engine gains an additive Rust API (`Engine::combine_stream`,
  `Engine::combine_stream_bytes`, `CombineStream`, `CombinePhase`,
  `combine::STREAM_ROOM`), and the native `combine_path` runs on the same
  push passes, its outputs and messages byte-identical (checked against
  main's C ABI and PyO3 over 496 adversarial cases).
- 0.10 adds three exports (`fh_convert_stream_new/feed/finish`) and
  `fh_stream_free` accepts their stream; the verify stream,
  `fh_verify_bytes` and `fh_convert_bytes` that run out of memory are
  `FH_E_RANGE` where they trapped. Every 0.9 parity case is
  byte-identical, but for the five `fh_engine_new` cases
  (`wasm_interface` "0.10"). The 0.10 hosts refuse 0.9 (whose module lacks
  the exports) and 0.11; a 0.9 host refuses a 0.10 module by the same
  rule. The C ABI stays 0.7: the engine gains an additive Rust API
  (`Engine::convert_stream`, `Engine::try_convert_bytes`, `ConvertStream`,
  `Verifier::bounded`, `Verifier::try_feed`, `Verifier::try_finish`,
  `Engine::try_verify_bytes`, `VerifyError`, `VERIFY_ROOM`). An unbounded
  verifier (the native verify and convert, and in Wasm the metadata read
  of combine, parent links and FHGM) is unchanged, its allocations
  included: only a bounded one frames a chunk in place and holds a header
  line, metadata and framer state fallibly. (Framing in place in every
  verifier moved where the heap's hash-seeded allocations leave room in
  Wasm, and so made the restamp of a record failing its schema item by
  item give `FH_E_RANGE` or its rejection at random across about 360 KB
  of free memory; review of #322.)
- Still 0.10 (Tools#319, before 0.10 is released): the limit order above.
  It changes the diagnostic of some inputs over both header limits (from
  `LIMIT.header-bytes` to `LIMIT.in-memory-decompressed-bytes`, or for
  metadata from `LIMIT.metadata-bytes` to it, and makes `fh_fhgm_check_models`
  apply `in_memory_decompressed_bytes` to its carrier) relative to 0.9, which
  0.10 already refuses; no export, signature, document key or code is
  added or removed, so the minor is not bumped again. The C ABI stays 0.7
  (its symbols are unchanged; the same codes, reported by the rule).
- Still 0.10 (T088, Tools#310): a gzip decoder that does not fit is
  `FH_E_RANGE` where the chunked SeqCol and the FHGFF3 header report of a
  gzip target or genome trapped; whenever memory suffices every call is
  unchanged (the parity cases are byte-identical, and each call's least
  memory is unchanged within build-to-build variation, about 10 KiB). The
  fault-injection build (never a release artifact) adds the test export
  `fh_test_inflater`. The C ABI stays 0.7 (natively the decoder's output
  buffer is now fallible: `FH_E_RANGE`, `MemoryError`).
- Still 0.10 (T087, Tools#314): `fh_combine_bytes` measures a gzip/BGZF
  sequence by a dry run of its strip, and a plain one whose output does not
  fit, before the `FH_E_RANGE`, so a sequence rejected at its first bytes
  is that rejection where it was `FH_E_RANGE`, and a gzip combine's working
  room is measured rather than charged at the header limit. Whenever
  memory suffices it is 0.10's call: the same exports, documents,
  outputs, diagnostics and codes, in the same order, and the parity cases
  are byte-identical. Only some `FH_E_RANGE` became the result: that code
  is a condition of the host, not a verdict (the same inputs give their
  result with more memory), and every host already handles it on every
  call. The C ABI stays 0.7 for the same reason (there `FH_E_RANGE`, in
  Python `MemoryError`, became the rejection).
- 0.12 adds seven exports (`fh_migrate_bytes`,
  `fh_migrate_stream_new/hash/hash_end/write/finish`,
  `fh_migrate_ledger_merge`), `fh_stream_free` accepts their stream, and a
  failure document may carry `"document"` after its other keys (only a
  failed migrate call's; a host that ignores unknown keys is unaffected).
  Every 0.11 parity case is byte-identical, but for the `fh_engine_new`
  cases (`wasm_interface` "0.12", and what "Engine options" above says of a
  key given twice, with the messages of some refused texts); 915 migrate cases are added (`migrate`,
  `migrate_stream`, `ledger_merge`). The 0.12 hosts refuse 0.11 (whose
  module lacks the exports) and 0.13; a 0.11 host refuses a 0.12 module by
  the same rule. The C ABI is unchanged by this minor (its migrate calls
  came with 0.8, P10).
