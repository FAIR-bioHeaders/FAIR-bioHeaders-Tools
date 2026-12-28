# fair-bioheaders-tools-capi (`libfhcore`, `fhcore.h`)

The C ABI of the FAIR-bioHeaders engine for the Julia (`@ccall`) and Perl
(FFI::Platypus) wrappers (Tools#207 section 3, decisions 7, 8 and 14).
ABI version 0.8: while the ABI is `0.x`, wrappers require an exact
major.minor match (`fh_abi_major`, `fh_abi_minor`). 0.8 adds `migrate`
(specs/020, below) and carries the behaviour changes of the Specification
v1.0.0 support (below); every 0.7 symbol is unchanged. 0.7 added the limit kind
`FH_LIMIT_SEQCOL_MEMORY_BYTES` (10; default 2 GiB), which now bounds the SeqCol
collection instead of `FH_LIMIT_IN_MEMORY_DECOMPRESSED_BYTES` (below);
every 0.6 symbol is unchanged. 0.6 added file inputs to
the parent links and the D-08 comparison (below); every 0.5 symbol is
unchanged. 0.5 added SeqCol digests, the `genomeReference` D-08 comparison
and the FHGM model checks; every 0.4 symbol is unchanged. 0.4 added the GFF3 header report; every 0.3
symbol is unchanged. 0.3 added the writers
(combine, convert, vitalStats); every 0.2 symbol is unchanged. 0.2 added the strip
export (`fh_engine_strip_bytes`, `fh_engine_strip_file`, `fh_strip_*`) and the
parent-link export (`fh_parent_set_*`, `fh_engine_verify_parent_links`,
`fh_parentlinks_*`, the `FH_PL_*`, `FH_CLAIM_*`, `FH_NC_*` and `FH_PARENT_*`
constants, `FH_DIAG_PARENT_INDEX` and two limit kinds); every 0.1 symbol is
unchanged.

## Migrate (ABI 0.8)

`migrate` moves an FHR 2.x, FHP 1.x or FHGFF3 1.x record to FHR 3.0, FHP 2.0
or FHGFF3 2.0 (Specification v1.0.0), as
`specs/020-spec-v1-support/contracts/migrate.md` defines it. This section is
the C binding's contract (M13.2); section numbers (M3, M9, ...) are that
document's.

- `fh_engine_migrate_bytes(e, container, input, n, options_json, options_n,
  &out, &err)` migrates an input held in memory. `container` is any `FH_C_*`
  value; `FH_C_AUTO` sniffs a file from its content. A file input may be
  plain, gzip or BGZF; the output is always plain.
- `fh_engine_migrate_file(e, container, in_path, in_n, out_path, out_n,
  report_path, report_n, ledger_paths, ledger_lens, ledger_count, patch_path,
  patch_n, options_json, options_n, &out, &err)` migrates a file in two
  passes, in bounded memory. Paths are OS bytes (UTF-8 off Unix) as pointer
  plus length; an optional path is NULL with length 0; the ledger paths are
  an array of pointers and an array of lengths, as the FHGM predecessors are.
  `out_path` is NULL exactly when the options set `check_only` (otherwise
  the usage error `bad-options`). The report, ledger and patch paths are for
  the same-file check only: the engine never opens them. The input is never
  written. The arguments are checked in a fixed order, and a call with
  several faults reports the first: `out`, the engine handle,
  `options_json`'s pointer, `in_path` (NULL is `FH_E_NULL_ARG`),
  `out_path`, `report_path`, `patch_path`, then `ledger_count` against its
  bound (more than `isize::MAX / 8` is `bad-options` before the arrays are
  looked at, so `SIZE_MAX` with NULL arrays is `bad-options`, not
  `FH_E_NULL_ARG`), then the two ledger arrays (NULL with a nonzero count
  is `FH_E_NULL_ARG`) and each ledger path, then `container`, then the
  options document.
- The options are one JSON document with `snake_case` keys (M2):
  `operations` (RFC 6902, M6.1), `edits` (M6.3), `ledger` (an array of
  `{"source": NAME, "document": TEXT}`, M8), `check_only` and `label`.
  NULL with length 0 is the defaults. Limits are engine options
  (`fh_options_set_limit`, `fh_options_raise_limit`), as for every call.
- A status is `FH_OK` with an `fh_migrated` result:
  `fh_migrated_status` gives `FH_MIGRATE_MIGRATED`, `FH_MIGRATE_UNCHANGED`,
  `FH_MIGRATE_NEEDS_INPUT` or `FH_MIGRATE_REFUSED` (M3; exit codes 0, 0, 3,
  and 1, or 4 when a `LIMIT.*` diagnostic decided the refusal:
  `fh_migrated_refused_by_limit` gives 1 then, else 0, and -1 for an invalid
  handle). `FH_MIGRATE_UNCHANGED` writes nothing, also with an `out_path`:
  the host copies the input to the output itself (M3.2).
  - `fh_migrated_output` is the migrated bytes, for `FH_MIGRATE_MIGRATED`
    from `fh_engine_migrate_bytes` without `check_only` (`FH_E_RANGE`
    otherwise).
  - `fh_migrated_report_json` is the M9 document (`reportVersion` 1.0). Its
    keys are `camelCase`, as `fh_result_json` writes a report
    (`reportVersion`, `ledgerEntry`, `sourceWarnings`, `headerLine`):
    the same document as the Python and Wasm bindings' `snake_case` one,
    modulo key style (M9, M14.4). Only the keys the document defines are
    converted: record content (`source.schema`, `changes[].from` and `to`,
    a suggestion's `value`, a need's `default`) and vocabulary values
    (`schemaVersion`, `needs-input`) are never re-cased. The conversion
    works on the engine's JSON value, never on re-parsed text, so a record
    as deep as the engine's limits allow keeps its `camelCase` document.
  - `fh_migrated_diagnostic_count(r, list)`, `fh_migrated_diag_text` and
    `fh_migrated_diag_int` read the three diagnostic lists, chosen by
    `FH_MIGRATE_DIAGNOSTICS` (errors: the refusal, or one
    `MIGRATE.needs-input` per need), `FH_MIGRATE_WARNINGS` (migrate's own)
    and `FH_MIGRATE_SOURCE_WARNINGS` (what the source carried), with the
    `FH_DIAG_*` fields.
  - `fh_migrated_ledger_json(r, ledger_in, ledger_in_n, &p, &n, &err)` is
    the `snake_case` ledger document (M8) with the result's entry merged
    into `ledger_in` (NULL with length 0, or white space, is an empty
    ledger). The ledger is `snake_case` on every surface. It is borrowed
    until the next `fh_migrated_ledger_json` on `r` or `fh_migrated_free`;
    on failure `*p` is NULL and `*n` 0. A conflicting entry is
    `ledger-conflict`. A ledger this engine reads but cannot write back
    without dropping data (a later minor `ledger_version`, or keys it does
    not know) is `bad-ledger`, never silently downgraded: give a new ledger
    file instead (M8.3). `FH_E_STATE` (plain text): a `check_only` result
    (a check writes no ledger; its would-be entry is in the report only,
    M8.3), and a migrated file result before a successful
    `fh_migrated_commit` (the entry would name an output that is not in
    place).
  - `fh_migrated_commit(r, &err)` renames a file result's output into place
    (M10.6). For `FH_MIGRATE_MIGRATED` the output was written and synced to
    `.NAME.fhmigrate-XXXXXX` beside `out_path`. The target is checked
    again first: a target that has become the input is `same-file` and
    nothing is renamed. A result with no output commits nothing (`FH_OK`),
    so a host may always call it. A second commit (also after a failed
    one), and a commit of a result from `fh_engine_migrate_bytes`, is
    `FH_E_STATE` and changes nothing. `fh_migrated_free` without a commit deletes the temporary
    file.
- `fh_migrate_check_paths(e, in_path, ..., patch_n, &err)` takes
  `fh_engine_migrate_file`'s path arguments. Named paths that are the same
  file are `same-file`; output, ledger or report targets that are not
  regular files or new paths are `bad-options` (M13.1). Hosts call it
  before anything else and again before each later commit: the ledger,
  then the report. `fh_engine_migrate_file` calls it too.
- `fh_atomic_output_create(e, target, n, &a, &err)`,
  `fh_atomic_output_write(a, data, n, &err)`,
  `fh_atomic_output_commit(a, &err)` and `fh_atomic_output_free(a)` write a
  file beside its target and rename it into place (M13.1): for the report,
  the ledger, or an output the host compresses. A failed commit deletes the
  temporary file and leaves the target as it was; freeing without a commit
  deletes it; a write or a commit after a commit, after a failed commit or
  after a failed write is `FH_E_STATE`.

**Errors.** A failed call returns its code and sets `*err`:
`FH_E_INVALID_ARGUMENT` for a usage error (M6.5: `bad-options`,
`pointer-not-found`, `same-file`, `ledger-conflict`, `bad-ledger`, ...;
an argument the engine never sees as a value, such as an unknown container,
a path that is empty, holds NUL or, off Unix, is not UTF-8, or an
impossible `ledger_count`, is `bad-options` with a null `pointer`),
`FH_E_IO`, `FH_E_RANGE` when memory runs out where the engine reports it
(M12) and when memory for the output, the report or the ledger text handed
to the C caller cannot be had (other allocations abort, see "Not contained"
below),
`FH_E_STATE` for host misuse of a handle's state, and
`FH_E_INTERNAL`. `fh_error_message` is then the M9.2 error document in
`camelCase`: every top-level key of the result document, `status`
`usage-error` or `error`, and `error` (`{"kind", "code", "pointer",
"message"}`). Plain text instead, as in every other call:

- `FH_E_NULL_ARG` and `FH_E_INVALID_HANDLE`;
- any error whose document memory cannot be had for: its code is kept and
  the text is the error's message;
- `FH_E_STATE` (a second commit, a commit of an in-memory result, a write
  or commit after an atomic commit, the ledger of a `check_only` result or
  of an uncommitted file result): host misuse, which says nothing about the
  input;
- an `FH_E_INTERNAL` from a panic in the C layer itself. A panic inside the
  engine, and an unknown engine status, give the document (`kind`
  `internal`).

No new return code is added.

**Ownership and threads.** `fh_migrated` and `fh_atomic_output` own
everything they expose, so the input buffers and the options may be released
when the call returns. Each keeps a reference to the engine's shared state,
so the engine may be freed first. Unlike other results, both change:
`fh_migrated_commit` and `fh_migrated_ledger_json` take a mutable handle, and
so do the atomic output's write and commit. Use each from one thread at a
time.

## Behaviour changes since ABI 0.7 (specs/020)

These came with the engine's Specification v1.0.0 support while the ABI
stayed 0.7; they apply to every call.

- **Default profile.** `fh_engine_new` without options and `fh_options_new`
  use `family-1`: raw-main reads as Specification v1.0.0 (FHR 3.0, FHP 2.0,
  FHGFF3 2.0). Select `python` with `fh_options_set_profile` to keep reading
  raw-main as v0.8.0. A host detects the profile through
  `FH_PROV_PROFILE_ID` or `FH_CAP_PROFILES` (`family-1` is listed first).
- **Rule V8.** Under `family-1`, a raw-main citation whose `schemaVersion`
  states an earlier major (FHR `"2.0"`/`"2.1"`, FHP and FHGFF3
  `"1.0"`-`"1.2"`) reads against v0.8.0, with selection rule `V8` and the
  warning `V8.earlier-major`. Such files stay valid.
- **Rule R11.** Under `family-1`, a raw `>` or `@` on a FASTA header line is
  the error `R11.raw-record-marker` for a record that states FHR 3.0 or FHP 2.0 (or
  later); every other record keeps the `R11.record-marker` warning.

## Parents and genomes read from files (ABI 0.6)

`fh_parent_set_add_file(set, label, label_n, c, path, path_n, &index)` adds a
parent that is a file. The path is OS bytes on Unix and UTF-8 elsewhere; an
empty path, one containing NUL or (off Unix) one that is not UTF-8 is
`FH_E_INVALID_ARGUMENT`. The file is not opened when it is added. Each call
that reads the set (`fh_engine_verify_parent_links`,
`fh_engine_verify_parent_links_file`, `fh_engine_genome_reference_result`)
opens it and reads it to its end in 1 MiB chunks, never holding it whole. A
set may mix buffer and file slots.

`fh_engine_verify_parent_links_file(e, target_c, path, path_n, set, flags,
&out, &err)` reads the target from a file in the same way.

The result is the one the same bytes give as buffers, field for field.
A path must name a regular file. A directory, FIFO, device or socket fails
the call with `FH_E_INVALID_ARGUMENT` and is never read, so a call cannot
block on a pipe with no writer or read a device forever; read such an input
yourself and add the bytes. A file that cannot be opened or read (a missing
file, a permission or read error) fails the call with `FH_E_IO`, and the
error message names the path. The parent-link calls open every file before
reading any, so an unreadable last parent fails the call at once; the D-08
call reads its genomes in order, as the reference does. There is no partial
result. Memory for a file slot or target does not grow
with the file.

## W6: SeqCol, genomeReference and FHGM (ABI 0.5)

These follow 0.4's conventions. A verdict, a reference raise or an engine limit is `FH_OK` with a status. Call failures are return codes.

**SeqCol.** `fh_engine_seqcol_bytes` and `fh_engine_seqcol_file` compute a FASTA's GA4GH sequence collection, as refget 0.14.0 and gtars 0.12.0 compute it. The FHR header is skipped, gzip and BGZF are decoded, and the file form streams. The result is an `fh_seqcol`, whose status is one of:

- `FH_SEQCOL_COMPUTED`. The result holds:
  - the level-0 digest;
  - the level-1 digests (`FH_SEQCOL_NAMES`, `_LENGTHS`, `_SEQUENCES`);
  - each record's name, length and `SQ.` sequence identifier;
  - the lone-CR warning.
- `FH_SEQCOL_REJECTED`. The FHR framing was refused, with one diagnostic.
- `FH_SEQCOL_NOT_UTF8`. The result carries the reference's message.

Memory grows with the number of records and the length of their names, never with the sequence, and is bounded by its own limit kind, `FH_LIMIT_SEQCOL_MEMORY_BYTES` (`seqcol_memory_bytes`, ABI 0.7; 256 bytes per record plus twice its name; the default 2 GiB, 2^31 bytes, holds about 8.3 million records with 1-character names, about 7 million with 16-25-byte names; lower it with `fh_options_set_limit` or raise it with `fh_options_raise_limit(o, FH_LIMIT_SEQCOL_MEMORY_BYTES, n)`). Over it the result is `FH_SEQCOL_REJECTED` with `LIMIT.seqcol-memory-bytes`, reported once the whole input was read (a later framing error still wins). Before ABI 0.7 the collection was charged against `in_memory_decompressed_bytes` (1 GiB, `LIMIT.in-memory-decompressed-bytes`); that limit now bounds only the FHR header lines the strip stage holds, as on every other path. If memory runs out below the limit, the call fails with `FH_E_RANGE` (a condition of the host, not a verdict). Only computed level-1 digests are exposed.

**genomeReference (D-08).** `fh_engine_genome_reference_result` compares a `genomeReference` value with supplied FHR genomes' recorded `seqcol_id` and `accessionID.name`, as Tools-Python `cli.genome_reference_result` does in `verify-links`. It computes no digest.

- **The reference value.** This is a JSON or YAML document whose root is the value, read with the engine's reader and limits (`FH_C_METADATA_JSON` or `FH_C_METADATA_YAML`).
- **The genomes.** These go in an `fh_parent_set`. Each entry's container is `FH_C_AUTO` (from the label's name, as the reference reads a path, possibly "unsupported file type") or an explicit sequence container.
- **The result.** An `fh_genome_reference` gives `FH_HR_MATCH_MATCHED`, `_NOT_MATCHED` or `_NOT_CHECKED`, with the reference's detail text and the indices of the matching genomes. Otherwise its status is `FH_GENOME_REFERENCE_RAISED` (a genome the reference cannot read) or `FH_GENOME_REFERENCE_LIMIT`.

**FHGM.** `fh_engine_fhgm_check_models` runs the selected FHGM model checks over a carrier's exact bytes, given the predecessor snapshots as arrays of pointers and lengths. The flag `FH_FHGM_ENABLED` opens the lane (the reference's `BIOHEADERS_EXPERIMENTAL_FHGM`). The contract is `FH_FHGM_NATIVE` (published 0.1) or `FH_FHGM_DRAFT` (the historical V7 replay). The engine reads no environment.

An `fh_fhgm` result has one of these statuses:

- `FH_FHGM_REPORT`. Every `FhgmReport` field is available:
  - `fh_fhgm_layer`: the model, header, feature and checksum verdicts;
  - `fh_fhgm_text`: the label, the contract identity as JSON, the rule, reason, base, disclosure and the report block;
  - records and history;
  - K1–K6 evidence for the carrier (`FH_FHGM_CARRIER`) and for each supplied snapshot;
  - pointers, warnings, `inexact` and `divergences`.
- `FH_FHGM_LANE`. The reference's `FHGMLaneError` text, for example for a closed gate.
- `FH_FHGM_RAISED`. The reference raises reading the carrier or a predecessor.
- `FH_FHGM_LIMIT`. An engine limit was reached.

A caller that has to behave as the reference trusts a report only when `fh_fhgm_inexact_count` and `fh_fhgm_divergence_count` are both 0. It trusts a raise only when its text is exact and `fh_fhgm_divergence_count` is 0. A raise that follows a divergence carries that mark, because the reference may report instead.

`divergences` names the pinned divergences the run touched:

- `ecma-whitespace`: decision 9's `\s`. A header string or key has U+FEFF, U+001C–U+001F or U+0085.
- `ecma-line-terminator`: decision 9's `.`. A header string or key has U+000D, U+2028 or U+2029, which ECMA-262's `.` excludes and Python's matches.
- `unicode`: a `modelId` that K3's Unicode data (the crate's, Unicode 18.0) may normalise differently from an older `unicodedata`.
- `python-number`: a header number Python reads as another value. This is a decimal whose `float` is a different number (`0.99999999999999999999`, `1.0e-400`, `1.0e+400`, `-0.0`), a `.inf` or `.nan`, or an integer over Python's 4,300-digit limit.
- `unicode-repr`: a message whose Python `repr` judged the printability of a character above U+00FF. That answer follows the interpreter's Unicode version. A caller whose Python has `unicodedata.unidata_version` equal to `fh_py_unicode_version` ("15.1.0") may ignore this mark.

The marks are conservative. Every input is held in memory by the caller for the duration of the call.

A reader limit in the `genomeReference` document is `FH_OK` with `FH_GENOME_REFERENCE_LIMIT`, as a genome's is.

`fh_fhgm_bundle(contract, &p, &n)` gives the engine's copy of an FHGM lane as static JSON text: `{"contract", "entry", "sha256"}`. This is the bundled registry entry verbatim, plus the SHA-256 of the bytes this build carries for every file the entry names. A caller with its own copy compares the parsed values before it trusts the engine's FHGM verdicts. Any difference, such as a changed or extra base row or a changed transport overlay, means the engine may judge otherwise.

**The reference reader's view of a parent.** Each parent row of `fh_engine_verify_parent_links` carries the view of Tools-Python's `cli._parent`, read from the same scan. `fh_parentlinks_parent_reference` gives one of:

- `FH_PARENT_REFERENCE_READ`: fields 0 (the checksum), 1 (the header type) and 6 (the metadata as JSON);
- `FH_PARENT_REFERENCE_UNREAD`: field 2, the reason;
- `FH_PARENT_REFERENCE_RAISED`: fields 3 and 4, the Python type and the message;
- `FH_PARENT_REFERENCE_LIMIT`: fields 4 and 5, the message and the code.

Read the fields with `fh_parentlinks_parent_reference_text`. `fh_parentlinks_parent_reference_exact` says whether a reason or message is the reference's own text. When it is 0, the status itself can differ, not just the text: the reference may read the parent, or report another reason, where the view raises. A caller that must behave as the reference falls back for any inexact view.

The view can refuse a parent that the engine digests. This happens for a NaN or infinity, a non-string key, an integer over Python's limit, a header line with U+0085, U+2028 or U+2029, or invalid UTF-8. The reference types a file by its name and the view by the container it was given, so pass the container the name gives.

## GFF3 header report (ABI 0.4)

`fh_engine_gff3_header_report` returns what Tools-Python
`bioheaders.gff3.header_report(path, genome)` returns for gff3-validator's
HDR-004..010, as an `fh_header_report`. Its status is one of these:

- `FH_HEADER_REPORT_OK`. The report holds `present`, `header_type`, five
  checks (`FH_HR_PLACEMENT`, `FH_HR_YAML`, `FH_HR_CHECKSUM`, `FH_HR_SCHEMA`,
  `FH_HR_GENOME_LINK`), the HDR-009 genome match with its detail, and the
  directive warnings. Each check has `ok` (`FH_HR_OK_TRUE`, `FH_HR_OK_FALSE`
  or `FH_HR_OK_NONE` for "not checked"), the reference's message, and an
  `inexact` flag for a check the engine cannot give as the reference does:
  a message that is the engine's text, as a PyYAML syntax error's is, or a
  `FH_HR_SCHEMA` verdict judged on a header number Python reads as another
  value (`python-number`), where `ok` itself can differ. A caller that must
  behave as the reference falls back for any inexact check.
- `FH_HEADER_REPORT_RAISED`. The reference raises for an unreadable genome;
  the result gives the Python exception type and text.

  An OK report can still carry `fh_header_report_reference_raises`. That
  marks an input the reference raises on (`TypeError` for a truthy
  non-iterable `derivedFrom`) while the engine reports, deliberately. A
  caller that has to behave as the reference checks it.
- `FH_HEADER_REPORT_LIMIT`. An engine limit was reached; the result carries
  one diagnostic.

The target is bytes plus a UTF-8 label, which stands in for the path in
messages. The genome is optional: a label, a container and bytes. The
container is `FH_C_UNSUPPORTED` for a name the reference does not read;
`fh_container_for_name` gives the reference's suffix rule. The engine reads
no files here.

## Writers (ABI 0.3)

`fh_engine_combine_bytes` and `fh_engine_combine_file` combine metadata with a
sequence and stamp the checksum, byte for byte as `bioheaders combine` writes
it; restamping is combining a file with itself. `fh_engine_convert_bytes`
writes a record in another of the six engine forms (YAML, JSON, and the
FASTA, FHP-FASTA, GFA and GFF3 header forms) after validating it. Both return
an `fh_written`: `FH_WRITTEN_OK` with the output (in memory only), header
type, stamped checksum (combine only), bytes produced and warning
diagnostics, or `FH_WRITTEN_REJECTED` with one diagnostic. Containers are
explicit (`FH_C_AUTO` is `FH_E_INVALID_ARGUMENT`); combine's sequence
container is `FH_C_FASTA`, `FH_C_FHP_FASTA`, `FH_C_GFA` or `FH_C_GFF3`.

`fh_engine_combine_file` reads the metadata file streaming and the sequence
(which must be a regular file) twice: it hashes it with SHA-512/256 once and checks the second read against
a keyed digest of the first, failing with `FH_E_INVALID_ARGUMENT` if the
file changed in between. A temporary-file output is untouched on failure;
an in-place output can retain partial bytes. Its output follows
`fh_engine_strip_file`'s rules (temporary file and rename, followed symbolic
links; non-regular outputs, outputs in a read-only directory and
`/dev/stdout`/`/dev/stderr` written in place, not all-or-nothing; other
descriptor paths such as `/dev/fd/5` naming a regular file refused), and an
output that is the sequence or the metadata file, through any link, is
refused before the sequence is read.

`fh_engine_vital_stats_bytes` and `fh_engine_vital_stats_file` compute a
FASTA's `vitalStats` (`metadata --stats-from`) into an `fh_stats`:
`FH_STATS_COMPUTED` with twelve statistics (`fh_stats_value`; the contig
N50..L90 are absent when every base is N, `FH_STATS_GC_HUNDREDTHS` without
A/C/G/T/U) and warnings, `FH_STATS_REJECTED` with the framing diagnostic, or
`FH_STATS_NO_STATS` with the reference's message.

## Parent links (ABI 0.2)

Build an `fh_parent_set` with one `fh_parent_set_add` per candidate parent:
the label (UTF-8, copied; display text only) and the container are recorded,
and the data is **borrowed** until `fh_engine_verify_parent_links` returns.
Verdicts identify parents by their 0-based index in call order, so a wrapper
maps them back to its own path or object; labels need not be unique. The
result owns copies of everything it exposes, including the target's and each
parent's `fh_result` (borrowed from it: they die with it when
`fh_parentlinks_free` runs, so copy out anything needed later;
`fh_result_free` on them is a no-op), so the set and the input buffers may be
released as soon as the call returns. Like `fh_options`, an `fh_parent_set`
is not thread-safe: build it on one thread. Empty claim text (an incomplete
claim's missing `headerType` or `checksum`) is absent (`FH_E_RANGE`), as it
is `None` in Python. More parents than
`FH_LIMIT_PARENT_LINK_PARENTS` or a label longer than
`FH_LIMIT_PARENT_LINK_LABEL_BYTES` (4096 each, raisable with
`fh_options_raise_limit`) is `FH_E_INVALID_ARGUMENT`. Labels are escaped in
diagnostic message text; `fh_parentlinks_parent_label` returns them verbatim.
The aggregate status is C3 only; each parent's own validity is in its
`fh_result` and is never folded in.

`fh_engine_strip_file` is all-or-nothing: the payload goes to a temporary file
in the output's directory (which must be writable) and replaces the output
only on success; a symbolic-link output is followed and its target written.
Written in place instead: a non-regular output (a device, or a FIFO, which
blocks until a reader opens it) and an existing output whose directory is not
writable. An output that is the input itself is refused.

`include/fhcore.h` is generated by `cbindgen --config cbindgen.toml --crate
fair-bioheaders-tools-capi --output include/fhcore.h`; CI regenerates it and fails
on any difference. The Linux shared library has SONAME `libfhcore.so.0`.

## Rules

- Only opaque handles, fixed-width integers, `double` and pointers cross the
  boundary. Every byte string has an explicit length; outputs also carry a
  trailing NUL that is not counted, and may contain U+0000.
- Outputs are borrowed from the handle that produced them until its release
  function runs. Each handle type has exactly one release function, and each
  accepts NULL. Never free engine memory with another allocator.
- A handle must not be used after its release function has run. A freed
  handle is marked dead, so a stale pointer passed back is usually refused
  (`FH_E_INVALID_HANDLE`, or -1 from the status functions) before the memory
  is reused, but that is a debugging aid, not a guarantee: use after free is
  undefined behaviour.
- A verdict (invalid, unsupported, limit) is `FH_OK` with a result; return
  codes are call failures. There is no thread-local "last error".
- A header block over both `FH_LIMIT_HEADER_BYTES` and
  `FH_LIMIT_IN_MEMORY_DECOMPRESSED_BYTES` reports the limit crossed first in
  byte order, the same from a buffer, a file or a stream however it is fed:
  the header limit H at header byte H + 1, the in-memory limit M (three
  copies a byte) at header byte M / 3 + 1 (rounded down before adding),
  `LIMIT.header-bytes` when one byte crosses both (Tools#319). A metadata
  input likewise reports the first of `FH_LIMIT_METADATA_BYTES` and M.
- Engines and results are immutable and may be shared across threads, except
  `fh_migrated` and `fh_atomic_output` (ABI 0.8), which change and are used
  from one thread at a time. A stream may move between threads but must not
  be fed concurrently; `fh_stream_cancel` is safe from any thread.

## Tests

`tests/header_smoke.rs` compiles `fhcore.h` with a C compiler and links
`libfhcore.a`. `cargo test` does not build its own crate's staticlib, so on
a fresh target dir run `cargo build -p fair-bioheaders-tools-capi` (with the
same `CARGO_TARGET_DIR`) first, as CI does in `rust.yml`; otherwise the test
fails and says so. The fault-injection tests run as
`cargo test -p fair-bioheaders-tools-capi --features fault-injection --test
fault_injection`.

## Panic containment and its limits

Every entry point runs inside `catch_unwind` and returns `FH_E_INTERNAL` with
the panic message in an owned `fh_error`; a stream that panicked returns
`FH_E_STATE` afterwards. The library must be built with `panic = "unwind"`.

**Not contained**: `panic = "abort"` builds; a panic while already panicking; a
panic in `Drop` during unwinding; allocation failure (Rust aborts), except
the buffers that report it as `FH_E_RANGE` (the SeqCol collection and
result, the in-memory combine's output, `fh_engine_strip_bytes`'s payload,
the in-memory migrate output, and each JSON text: the migrate report,
error document and ledger, `fh_result_json`, `fh_parentlinks_json`, the
applied limits and a parent's metadata,
a gzip decoder's 64 KiB output buffer); a gzip decoder's inflater state
(zlib-rs asserts that it is allocated: a contained panic, `FH_E_INTERNAL`);
stack
overflow; `abort` inside a dependency; and memory corruption caused by a host
that violates the pointer, length or ownership rules. Input-sized allocations
are bounded by the engine limits before they are made, and YAML/JSON nesting is
depth-checked before recursion.

The `fault-injection` feature adds `fh_test_panic` for wrapper tests. It is
never enabled in release artifacts.
