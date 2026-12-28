# fair-bioheaders-tools

The FAIR-bioHeaders read/validate/verify engine (Rust) for Python: header
framing, exact SHA-512/256 checksum coverage, portable YAML/JSON metadata with
exact numbers, strict gzip/BGZF input, record-aware schema selection (V1-V8)
over digest-pinned bundles, JSON Schema 2020-12 validation and family
predicates for FASTA, GFA, FHP-FASTA and FHGFF3 files and YAML/JSON metadata.

```python
import fair_bioheaders_tools as fht

engine = fht.Engine()
report = engine.verify("genome.fhr.fasta.gz")
print(report.outcome, report.checksum.computed)
for d in report.diagnostics:
    print(d.severity, d.code, d.rule, d.header_line, d.message)
```

Verdicts are returned, never raised. Integers are exact `int`; decimals are
`float` unless `Engine(exact_decimals=True)` returns `decimal.Decimal`. The
default limits follow FAIR-bioHeaders-Specification docs/FORMAT.md; the 1 GiB
`in_memory_decompressed_bytes` bound for buffered input (metadata files and
the header lines a sequence read retains, counted three times for their
copies; sequence bodies are streamed, not retained) can be lowered with
`Engine(limits={"in_memory_decompressed_bytes": n})` or raised with
`Engine(raise_limits={"in_memory_decompressed_bytes": n})`. A header block
over both `header_bytes` and this limit reports the one crossed first in
byte order, however the input is split or read (bytes, path, stream):
`header_bytes` H at header byte H + 1, the in-memory limit M (three copies
a byte) at header byte M // 3 + 1, `LIMIT.header-bytes` when one byte
crosses both (Tools#319); a metadata input likewise reports the first of
`metadata_bytes` and M crossed. Before 0.9.0, a plain block given whole
as bytes (`strip`, `combine`) could report `LIMIT.header-bytes` where the
in-memory limit is crossed first, and `fhgm_check_models` did not apply the
in-memory limit. The SeqCol
collection has its own limit, `seqcol_memory_bytes` (2 GiB, below; ABI 0.7).

`validate` reading a path or file object stops once the header block has
ended, without reading the body (a live pipe is not waited on: a file
object with `read1()`, such as `sys.stdin.buffer`, is read with it, so a
buffered pipe returns as soon as the header block has arrived); `verify`
reads to the end. Push streams report the same point: `Stream.feed()` returns
True, after which `finish()` needs no more input. `validate` is header-only on
every source: bytes after the header block are never inspected, so a late FHR
line (R10) or gzip damage in the body is reported only by `verify` and
`validate_whole`.

`validate_whole` (operation `"validate-whole"` for `stream()`) runs every
layer except the checksum, like `validate`, but frames and decodes the whole
input like `verify`: a late FHR line (R10) and gzip damage after the header
block are reported, and no digest is computed. Its framing and YAML outcome
and its metadata are those of `verify` on the same bytes. A path or file
object is read as `verify` reads it (a FIFO or `/dev/stdin` to its end),
except that reading stops at the first failure, which later bytes cannot
change. Its report has the shape of a `validate` report (checksum `not-run`,
reason `not-requested`) and does not name the operation that produced it:
the caller knows which one it ran. `OPERATIONS` lists the operation names;
the C ABI has no validate-whole (specs/018).

`strip` removes the leading header block and changes nothing else (framing
only; the header is not validated). gzip/BGZF input is decompressed and the
payload is always plain; compressing the output is the caller's choice:

```python
result = engine.strip("genome.fhr.fasta.gz", output="genome.fasta")
if not result.stripped:          # rejected: a late header line (R10), a BOM (R7), ...
    print(result.diagnostic.code, result.written_bytes)
```

`stripped` says that the call succeeded, also for input without a header;
`header_lines > 0` says that there was one.

Stripping bytes in memory, memory that runs out holding the payload raises
`MemoryError` (a condition of the machine, not a verdict about the input),
not an abort.

An `output` path is all-or-nothing: the payload goes to a temporary file
beside it that replaces it only on success, so a rejection (`written_bytes`
0) or failure leaves no partial or stray file and an existing output
untouched. This needs write access to the output's directory; the output
keeps its permissions (not set-user-ID, set-group-ID or sticky) but not its
owner, and other hard links to it keep the old content. A symbolic-link output (even a dangling one) is followed and its
target written. Written in place, and not all-or-nothing: a non-regular
output (`/dev/null`, or a FIFO, which blocks until a reader opens it), a
descriptor path (`/dev/stdout`, `/dev/fd/N`) and an existing output whose
directory is not writable. An output that is the input
itself (same path, hard or symbolic link) or a directory input raises
`ValueError`. Streaming into a writable
file object instead keeps the bytes written before a late rejection
(`written_bytes` counts them). Without `output` the payload is returned and
buffered whole in memory (about twice the payload while it is handed to
Python). A `bytearray`, `memoryview` or `mmap` source is copied once first;
an `mmap` is read from offset 0 whatever its position. Bytes and paths are
processed without the GIL; streaming from or to Python file objects holds it.

`verify_parent_links` checks a record's `derivedFrom` claims (rule C3)
against candidate parent files, recomputing each parent's checksum from its
bytes. Verdicts name parents by their index in the sequence you pass, so map
them back to your own paths; labels are display text only:

```python
paths = ["genome.fhr.fasta.gz", "other.fhr.fasta"]
links = engine.verify_parent_links(
    "record.fht.fasta", [(p, p) for p in paths], require_all=True
)
for claim in links.claims:
    print(claim.verdict, [paths[i] for i in claim.parents])
```

The target and each parent's data are a buffer or, from ABI 0.6, a path
(`str` or `os.PathLike`). The engine reads a path during the call in 1 MiB
chunks, never holding it whole, and the report is the one the same bytes give
as a buffer. Every path is opened before any is read. A path must name a
regular file: a directory, FIFO, device or socket raises `ValueError` and is
never read, so a call cannot block on a pipe or read a device forever (read
such an input yourself and pass the bytes). A file that cannot be opened or
read raises `OSError` with its `errno` and `filename` (`FileNotFoundError`,
`PermissionError`, ...), and there is no report. `bytes` is always data, never
a path: `os.fsencode(path)` passed as data is verified as content.
`Engine.genome_reference_result` opens each genome path once itself; a
regular file is then read by the engine in chunks, and anything else is read
whole from that open, as before.

`status` is `pass`, `fail` or `not-run`; `not-run` never means verified, and
a match confirms file identity only. Each parent row carries the parent's own
report, which never changes the link status.

The writers (ABI 0.3) produce what the `bioheaders` toolkit writes, byte for
byte. `combine` stamps the checksum into metadata combined with a sequence
(restamping is combining a file with itself); `convert` writes a record as
YAML, JSON or a FASTA/FHP-FASTA/GFA/GFF3 header block; `vital_stats` computes
a FASTA's `vitalStats`. A rejection is a verdict (`status == "rejected"` with
a `diagnostic`); call failures raise:

```python
result = engine.combine("meta.yaml", "genome.fasta.gz", metadata_container="metadata-yaml",
                        container="fasta", output="genome.fhr.fasta")
print(result.status, result.checksum, [w.message for w in result.warnings])
print(engine.convert(b"...", from_container="metadata-json", to="metadata-yaml").output)
print(engine.vital_stats("genome.fasta").values)  # the vitalStats object
```

If memory runs out, `vital_stats` raises `MemoryError` (a call failure, not a
verdict); before 0.8.0 it aborted the process.

A path sequence is read twice and hashed with SHA-512/256 once; a change
between the reads raises `ValueError`. A regular output path is normally
replaced only on success; symbolic links are followed. For buffered sequences,
if temporary-file creation is denied, an existing writable target is written
in place and may be truncated on failure. A non-regular output path or a
writable binary file object may retain bytes after a late failure. An output
path that points to the sequence or metadata input raises `ValueError`.
Writable file objects receive bytes only after header validation. Output is
plain; gzip/BGZF input is decoded.

`Engine.gff3_header_report(source, genome=None, *, label=None)` (ABI 0.4) returns a `HeaderReportResult`. Its `status` is one of:

- `"report"`: `report` is Tools-Python `bioheaders.gff3.header_report`'s dict, field for field.
- `"raised"`: the reference raises for this input.
- `"limit"`: an engine limit was reached.

`inexact` lists the checks the engine cannot give as the reference does: a message that is the engine's text, such as a PyYAML syntax error's, or a `schema` verdict judged on a header number Python reads as another value (`python-number`), where `ok` itself can differ. A caller that must behave as the reference falls back for any inexact check. `reference_raises` marks an input the reference raises on (`TypeError` for a truthy non-iterable `derivedFrom`) while the engine reports. `exact` is true only when the whole result is the reference's. Labels and paths may be `str` (surrogate escapes included), `bytes` or `PathLike`. A path source is read whole into memory. A genome path costs a second scan of the target, because the first decides whether to read the genome. A genome path is read only when the genome link passes, as in the reference, and its container comes from its name (`container_for_name`).

`Engine.seqcol(source)` (ABI 0.5) returns a `SeqColResult`: the GA4GH SeqCol level-0 digest, the level-1 digests (`level1`), and the `names`, `lengths` and `sequences` arrays, as refget 0.14.0 and gtars 0.12.0 compute them. The FASTA's FHR header is skipped, and gzip and BGZF are decoded. `status` is one of:

- `"computed"`;
- `"rejected"`, with a `diagnostic`: the FHR framing was refused, or the
  collection would hold more than the `seqcol_memory_bytes` limit
  (`LIMIT.seqcol-memory-bytes`: each record counts 256 bytes plus twice its name's
  bytes as JSON, so the default 2 GiB, 2^31 bytes, holds about 8.3 million
  records with 1-character names and about 7 million with typical
  16-25-byte names; lower it with `Engine(limits={"seqcol_memory_bytes": n})` or
  raise it with `Engine(raise_limits={"seqcol_memory_bytes": n})`). Before ABI 0.7
  the collection counted against `in_memory_decompressed_bytes` (1 GiB,
  `LIMIT.in-memory-decompressed-bytes`), which no longer bounds it. The
  limit rejection is reported only once the whole input was read, because a
  framing error later in the input still wins;
- `"not-utf8"`: `message` is the reference's text.

If memory runs out below the limit, `seqcol` raises `MemoryError`: that is a
condition of the machine, not a verdict about the file. This covers the
engine's collection and its conversion to Python objects (which frees the
engine's arrays as it goes; raised there, its message can be empty); under a hard address-space limit
(`RLIMIT_AS`), a small allocation elsewhere in the engine can still abort
the process.

`source` is a buffer, a path (`str` or `PathLike`, streamed without the GIL) or a readable binary file object. A path that cannot be opened or read raises the `OSError` subclass Python's `open()` and `read()` would, with `errno` and `filename`. For example, a directory raises `IsADirectoryError`.

`Engine.genome_reference_result(reference, genomes)` (ABI 0.5) returns a `GenomeReferenceResult`. This is the `genomeReference` check of `verify-links` (spec 007 D-08): `match`, the reference's `detail` and the `matched` genome indices, or a `"raised"` or `"limit"` status.

- `reference` is the decoded value. It is passed as strict JSON: `str` keys only, with no non-finite floats. A value that cannot be passed raises `TypeError` or `ValueError`, such as an integer past Python's digit limit. A reader limit in the value (its depth, size or node count) is the `"limit"` status, as a genome's is.
- Each genome is a path, read whole and only if its name is one the reference reads, or a `(label, buffer)` pair.

`Engine.fhgm_check_models(data, predecessors=(), *, enabled=False, contract="native")` (ABI 0.5) returns an `FhgmResult`:

- `report` holds Tools-Python `FHGMReport`'s attributes, plus `warnings` and `lines`. Otherwise the status is `"lane"`, `"raised"` or `"limit"`.
- `inexact` and `divergences` (`"ecma-whitespace"`, `"ecma-line-terminator"`, `"unicode"`, `"python-number"`, `"unicode-repr"`) mark results that may not be the reference's. `"python-number"` is a number Python's `float` reads as another value (`0.99999999999999999999`, `1.0e-400`, `1.0e+400`, `-0.0`), a `.inf` or `.nan`, or an integer over Python's 4,300-digit limit. A `"raised"` result carries the marks touched before the raise.
- `exact` is true only for a report with no `inexact` field and no `effective_divergences`. `effective_divergences` drops `"unicode-repr"` when this interpreter's `unicodedata.unidata_version` is `PY_UNICODE_VERSION`, the Unicode version of the engine's `repr` table.
- `enabled` must be a `bool`.
- The lane gate and the contract are arguments, because the engine reads no environment.
- All inputs are held in memory.

`fhgm_bundle(contract="native")` (ABI 0.5) returns this engine's copy of an FHGM lane: `{"contract", "entry", "sha256"}`, the bundled registry entry verbatim and the SHA-256 of the bytes this build carries for every file the entry names. A caller with its own copy compares them before it trusts the engine's FHGM verdicts.

Each `ParentRow` of `Engine.verify_parent_links` has a `reference` (ABI 0.5), a `ParentReference`: how the reference reader (Tools-Python `cli._parent`) reads the same bytes, from the same scan. Its `status` is `"read"` (`checksum`, `header_type`, `metadata`), `"unread"` (`reason`), `"raised"` (`type`, `message`) or `"limit"` (`diagnostic`); `exact` says whether an unread reason or a raised message is the reference's text. When `exact` is false the status itself can differ, not just the text (the reference may read, or give another reason, where the view raises), so a caller that must behave as the reference falls back for any inexact view. It can refuse a parent the engine reads: a NaN or infinity, a non-string key, an integer over Python's 4,300-digit limit, a header line with U+0085, U+2028 or U+2029, or invalid UTF-8. Pass each parent with the container its name gives (`container_for_name`), as the reference types files by name.

## Profiles

`Engine()` uses the `family-1` profile, the Rust, C and Wasm default: raw-main
`schema` URLs read as Specification v1.0.0 (FHR 3.0, FHP 2.0, FHGFF3 2.0), and
a record that states an earlier major is read by rule V8 against its own
contract, with a warning. Earlier releases of the binding defaulted to
`python`, the profile of the `fair-bioheaders` toolkit (raw-main read as v0.8.0); pass it
explicitly, `Engine("python")`, to keep that reading (the toolkit does, as
`_engine.PROFILE`).

## Migrate (ABI 0.8)

`migrate` moves an FHR 2.x, FHP 1.x or FHGFF3 1.x record to FHR 3.0, FHP 2.0 or
FHGFF3 2.0 (Specification v1.0.0), as
`specs/020-spec-v1-support/contracts/migrate.md` defines it (section numbers
below are that document's). It needs a profile with the v1.0.0 targets: the
default `family-1`; under `python` every call is the usage error `no-target`.

```python
engine = fht.Engine()
report = engine.migrate(data, "auto", operations=[
    {"op": "add", "path": "/taxon/uri", "value": "https://identifiers.org/taxonomy:9606"},
])
report["status"]   # "migrated", "unchanged", "needs-input" or "refused"
report["output"]   # the migrated bytes (always plain), or None
report.report_json # the engine's document text, unchanged: write this for --report

with engine.migrate_path("genome.fa.gz", "genome.v1.fa", label="genome.v1.fa",
                         ledger=[{"source": "ledger.json", "document": text}],
                         ledgers=["ledger.json"]) as result:
    if result.report["status"] == "migrated":
        result.commit()
        new_ledger = result.ledger_merge(text, source="ledger.json")
```

- `Engine.migrate(data, container, operations=None, edits=None, ledger=None,
  check=False, label=None)` migrates a buffer: a file (plain, gzip or BGZF;
  `container` `"auto"`, `"fasta"`, `"fhp-fasta"`, `"gfa"`, `"gff3"`) or a
  metadata file (`"metadata-yaml"`, `"metadata-json"`). It returns the M9
  result document as a `dict` with `snake_case` keys (`report_version` 1.0,
  `status`, `source`, `target`, `checksum`, `changes`, `needs`, `warnings`,
  `diagnostics`, `ledger_entry`, `output_bytes`, ...; every top-level key is
  always present) plus `output`: the migrated bytes for `migrated` without
  `check`, else None. The result is a `MigrateResult`, a `dict` with one
  attribute, `report_json`: the document's JSON text exactly as the engine
  wrote it. Copies (`result.copy()`, `dict(result)`) are plain dicts without
  it. Exit codes, for a CLI: `migrated` and `unchanged` 0,
  `needs-input` 3, `refused` 1, or 4 when a `LIMIT.*` diagnostic decided it.
- `operations` (RFC 6902 `add`, `replace`, `remove`, `test`; M6.1), `edits`
  (`{"op": "set" | "remove", "path", "value"}`, the CLI's `--set`/`--remove`;
  M6.3) and `ledger` (`{"source": NAME, "document": TEXT}` items; M8) are each
  a list or JSON text (`str` or bytes). Values are passed exactly: `int` of any
  size (also past CPython's integer string-conversion limit, whatever
  `sys.set_int_max_str_digits` sets: converted in chunks under it, without
  the `decimal` module; the engine's `scalar_bytes` still applies), finite
  `float` by its `repr`, `decimal.Decimal` by its digits. Each
  part is read as its own member of the engine's options document, so text
  that is not exactly one JSON value is `bad-options` and cannot set another
  option; each part has its own M12 limits (at most `metadata_bytes`, five
  times `yaml_nodes` nodes, `yaml_depth` + 3 deep), and a message names the
  part and counts positions from the start of its text. `check=True` (a
  `bool`) is a dry run: the document is what a real
  run would give, with no output. `label` is the ledger entry's `file`.
- `Engine.migrate_path(input, output=None, container="auto", report=None,
  ledgers=(), patch=None, *, operations=None, edits=None, ledger=None,
  check=False, label=None)` migrates a file in two passes and bounded memory;
  the input is never written. `output` is None exactly with `check=True`.
  `report`, `ledgers` and `patch` name the host's other files for the
  same-file check only: the engine never opens them, so pass the ledgers'
  text in `ledger`. Paths are `str`, `bytes` or `PathLike`. It returns a
  `PathMigration`: `report` (the document; `commit()` returns the same dict
  object), `report_json` (its text, unchanged), `commit()` (renames a `migrated`
  output from its temporary file `.NAME.fhmigrate-XXXXXX` into place, checking
  first that the target has not become the input; a result with no output
  commits nothing, so it may always be called), `ledger_merge(ledger_json=None,
  *, source="ledger")`, and `close()`. Leaving its `with` block without a
  commit deletes the temporary file. `unchanged` writes nothing: copy the
  input yourself (M3.2).
- `Engine.ledger_merge(ledger_json, entry, *, source="ledger")` returns the
  ledger document (`snake_case`, `ledger_version` 1.0, the same on every
  surface) with a report's `ledger_entry` merged into `ledger_json` (None or
  white space is a new ledger). A conflicting entry is `ledger-conflict`; a
  ledger this engine reads but cannot rewrite without dropping data (a later
  minor `ledger_version`, unknown keys) is `bad-ledger`. Write the ledger only
  after the output it names is committed (M8.3). This call cannot know
  whether that output is committed: `PathMigration.ledger_merge`, which
  raises `RuntimeError` before a successful commit and for a check, is the
  safe route for a file. `source` names the ledger in messages.
- `migrate_check_paths(input, output=None, report=None, ledgers=(),
  patch=None, *, engine=None)` refuses named paths that are the same file
  (`same-file`: by device and inode on Unix, by volume serial number and
  file index on Windows, so a hard link to the input is caught on both;
  for new names by NFC and case folding) and report or ledger targets that
  are not regular files or new paths (`bad-options`). Call it before
  anything else and again before each later commit; `migrate_path` calls it
  too. `engine` gives an error
  document its provenance; by default that of `Engine()`, a `family-1`
  engine with the default limits (the same for `AtomicOutput`).
- `AtomicOutput(target, *, engine=None)` writes a file beside `target`
  (`write(data)`, then `commit()` renames it into place); `close()`, or
  leaving its `with` block, without a commit deletes it, also on a clean exit
  (commits are explicit). `write` takes `bytes` or another C-contiguous
  buffer; another type is `TypeError` and the file is kept. A `close()` from
  another thread during a write wins: that write deletes the file and raises
  `RuntimeError`, as does every later call; a `commit()` already running is
  not cancelled. Use it for the
  report, the ledger and an output you compress (`.gz`/`.bgz` gives BGZF in
  the CLI, M13.3).

**Numbers in the document.** The `dict` converts numbers as every result
does: an integer exactly (any size), a decimal as the nearest `float` unless
the engine was built with `exact_decimals=True`, which gives
`decimal.Decimal`. An integer is built from its bytes, so neither the
digit limit nor the `decimal` module bounds it. A `float` loses what the
engine kept: a value reported as `number-not-representable` reads as its
nearest float, and `1e-400` as `0.0`.
`report_json` keeps the engine's text unchanged (`1e-400` written out in
full); write it, not `json.dumps(report)`, for a report file (the CLI's
`--report FILE`), through `AtomicOutput`. A negative zero is `0.0` in both:
the engine's document gives it so, although the migrated output keeps
`-0.0`.

**Errors** (the C ABI's choices, T054a item 29):

| Failure | Python exception | `document` |
| --- | --- | --- |
| Usage error (M6.5): `bad-options`, `bad-operation`, `unsupported-operation`, `reserved-pointer`, `pointer-not-found`, `test-failed`, `bad-ledger`, `ledger-conflict`, `no-target`, `already-current`, `same-file`, ... | `MigrateUsageError`, a `ValueError`, with `code` and `pointer` | yes |
| An argument the engine never sees as a value (unknown container, empty path, a path holding NUL, an input that is not a regular file) | `MigrateUsageError` `bad-options`, `pointer` None | yes |
| Out of memory (M12), also handing the output or report to Python | `MemoryError` | yes (`error.kind` `out-of-memory`); none when memory runs out building the exception itself |
| I/O | `OSError` (the errno's subclass, with `filename`) | yes (`io`) |
| Engine state (a commit after a failed write of an `AtomicOutput`), cancellation, internal failure | `StateError`, `CancelledError`, `InternalError` | yes (`internal`) |
| Host misuse of a result's state: a second commit (also after a failed one), a commit or write after `close`, a write after a commit, the ledger of a check or of an uncommitted migrated file | `RuntimeError` | no: plain text |
| A Python argument of the wrong type (not a list or JSON text, an object with no JSON form, `check` not a `bool`) | `TypeError` | no |
| A string holding a lone surrogate (in `operations`, `edits`, `ledger`, `label`, a ledger text or entry, `source`), a `str` path the file system encoding cannot represent (any path of `migrate_path`, `migrate_check_paths` or `AtomicOutput`; on POSIX a lone surrogate other than a surrogate escape; on Windows every `str` is representable, WTF-16), or a non-finite `float` or `Decimal` value | `MigrateUsageError` `bad-options`, `pointer` None | yes |
| A representable name the file system refuses to create (a surrogate escape, that is bytes that are not UTF-8, on APFS: `EILSEQ` on macOS) | `OSError` (I/O) | yes (`io`) |

`document` is the M9.2 error document: every top-level key of the result
document, `status` `usage-error` or `error`, and `error` (`{"kind", "code",
"pointer", "message"}`); `source`, `container` and `compression` are kept when
selection had run. Engine work (reading, migrating, writing, committing)
runs with the interpreter detached; converting arguments and building the
result, output and error objects hold the GIL. A Python allocation that fails
while those objects are built raises `MemoryError`. One that fails while PyO3
reads the call's arguments can still raise `pyo3_runtime.PanicException` or,
with no memory left for that exception either, abort the process.

## Installation

```bash
pip install fair-bioheaders-tools
```

Prebuilt wheels need no compiler. One `cp39-abi3` wheel serves every CPython
3.9 or later on its platform (free-threaded CPython is not supported):

| Platform | Wheel tag | Tested on |
| --- | --- | --- |
| Linux x86_64, glibc 2.28+ | `manylinux_2_28_x86_64` | Ubuntu 24.04, AlmaLinux 8 |
| Linux aarch64, glibc 2.28+ | `manylinux_2_28_aarch64` | Ubuntu 24.04, AlmaLinux 8 |
| Linux x86_64, musl | `musllinux_1_2_x86_64` | Alpine |
| Linux aarch64, musl | `musllinux_1_2_aarch64` | Alpine |
| macOS 11+ arm64 | `macosx_11_0_arm64` | macOS 15 |
| macOS 10.12+ x86_64 | `macosx_10_12_x86_64` | macOS 15 (Intel), while GitHub offers Intel runners |
| Windows x86_64 | `win_amd64` | Windows Server 2025 |

pip 20.3 or later is needed to recognise the `manylinux_2_28` tag, and a more
recent pip for `musllinux_1_2`; if pip offers to build from source on one of
these platforms, upgrade pip first (`python -m pip install --upgrade pip`).

**Elsewhere** pip builds from the source distribution, which needs Rust 1.85
or later (`cargo` on `PATH`, for example from <https://rustup.rs>) and a C
linker. If no Rust is installed, the build backend (maturin) downloads a Rust
toolchain for the build by default; set `MATURIN_NO_INSTALL_RUST=1` to forbid
that, in which case the build stops with "Cargo, the Rust package manager, is
not installed or is not on PATH". To refuse source builds entirely, install
with `pip install --only-binary :all: fair-bioheaders-tools`.

## Identity and rollback

`fair_bioheaders_tools.__version__` is the package version,
`ENGINE_VERSION` the Rust engine version and `ABI_VERSION` the engine ABI
(`0.1` in 0.1.x; `0.2` adds the strip and parent-link exports; `0.3` adds combine, convert and vitalStats; `0.4` the GFF3 header report; `0.5` SeqCol, D-08 and FHGM; `0.6` parents and genomes read by path; `0.7` SeqCol's own limit, `seqcol_memory_bytes`; `0.8` migrate); each report's `provenance` names the contract bundle and its
digest. Release files are listed with their SHA-256 in `SHA256SUMS` on the
[GitHub Release](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases)
of the matching `core-vX.Y.Z` tag and carry build-provenance attestations
(`gh attestation verify FILE -R FAIR-bioHeaders/FAIR-bioHeaders-Tools`). Each
wheel ships `LICENSE`, the third-party notices (`THIRD-PARTY-LICENSES.yaml`,
with the sources of the licence texts that crates do not ship in
`THIRD-PARTY-LICENSES-SUPPLEMENT.json`), the PSF License of the CPython data
the engine includes (`CPYTHON-3.13.16-LICENSE.txt`) and a CycloneDX SBOM in
its `.dist-info`.

To roll back, pin the previous version (`fair-bioheaders-tools==X.Y.Z`). A bad
release is yanked on PyPI and replaced by a new version; files are never
replaced. Releases: [crates/CHANGELOG.md](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/blob/main/crates/CHANGELOG.md).
