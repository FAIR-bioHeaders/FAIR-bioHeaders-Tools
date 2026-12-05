# Contract: Wasm interface 0.1

The module `fhcore_wasm.wasm` (`wasm32-wasip1`). All integers are i32 unless
marked; pointers and lengths are byte offsets into the exported `memory`.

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
  an empty input. Calls never keep an input pointer.
- Every fallible call returns a result handle `r` (never 0):
  `fh_result_rc(r)` (`FH_OK` = 0 or `FH_E_*`), `fh_result_json_ptr/len(r)`,
  `fh_result_data_ptr/len(r)` (binary output), `fh_result_handle(r)` (a created
  engine or stream), `fh_result_free(r)`. On a failure the JSON is
  `{"error": name, "code": n, "message": text}`.
- `FH_E_*`: 1 null-arg, 2 invalid-handle, 3 invalid-argument, 4 range,
  5 state, 6 io, 7 cancelled, 8 incompatible, 9 internal.
- Handles are never reused. A dead or wrong-kind handle is
  `FH_E_INVALID_HANDLE`; the `*_free` functions ignore it.
- A trap is an engine panic: report `FH_E_INTERNAL` with the captured standard
  error and discard the instance.
- Codes: `FH_OP_VALIDATE` 0, `FH_OP_VERIFY` 1; `FH_C_AUTO` 0, `FASTA` 1,
  `FHP_FASTA` 2, `GFA` 3, `GFF3` 4, `METADATA_YAML` 5, `METADATA_JSON` 6,
  `FH_C_UNSUPPORTED` -1, and (header report only) -2 "no genome".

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
| `fh_stream_free(s)` | - | - |
| `fh_gff3_header_report(e, label_p, label_n, data_p, data_n, genome_c, glabel_p, glabel_n, g_p, g_n)` | result | header report |
| `fh_strip_bytes(e, c, p, n)` | result; data = payload | strip result |
| `fh_container_for_name(p, n)` | i32: `FH_C_*`, -1 unsupported, -2 not UTF-8 | - |

Engine options (JSON object, all keys optional; empty input = defaults):
`profile` (string), `limits` and `raise_limits` (objects of `LimitKind` names
to non-negative integers, as `fh_options_set_limit`/`fh_options_raise_limit`),
`draft_lanes` (array of strings). Unknown keys or names are
`FH_E_INVALID_ARGUMENT`; an unavailable profile or lane is
`FH_E_INCOMPATIBLE`.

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

Every field of the engine structs is projected (`src/api.rs` destructures
them without `..`).
