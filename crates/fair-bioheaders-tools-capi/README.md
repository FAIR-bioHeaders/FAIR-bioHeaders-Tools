# fair-bioheaders-tools-capi (`libfhcore`, `fhcore.h`)

The C ABI of the FAIR-bioHeaders engine for the Julia (`@ccall`) and Perl
(FFI::Platypus) wrappers (Tools#207 section 3, decisions 7, 8 and 14).
ABI version 0.7: while the ABI is `0.x`, wrappers require an exact
major.minor match (`fh_abi_major`, `fh_abi_minor`). 0.7 adds the limit kind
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
- Engines and results are immutable and may be shared across threads. A
  stream may move between threads but must not be fed concurrently;
  `fh_stream_cancel` is safe from any thread.

## Panic containment and its limits

Every entry point runs inside `catch_unwind` and returns `FH_E_INTERNAL` with
the panic message in an owned `fh_error`; a stream that panicked returns
`FH_E_STATE` afterwards. The library must be built with `panic = "unwind"`.

**Not contained**: `panic = "abort"` builds; a panic while already panicking; a
panic in `Drop` during unwinding; allocation failure (Rust aborts), except
the buffers that report it as `FH_E_RANGE` (the SeqCol collection and
result, the in-memory combine's output, `fh_engine_strip_bytes`'s payload,
a gzip decoder's 64 KiB output buffer); a gzip decoder's inflater state
(zlib-rs asserts that it is allocated: a contained panic, `FH_E_INTERNAL`);
stack
overflow; `abort` inside a dependency; and memory corruption caused by a host
that violates the pointer, length or ownership rules. Input-sized allocations
are bounded by the engine limits before they are made, and YAML/JSON nesting is
depth-checked before recursion.

The `fault-injection` feature adds `fh_test_panic` for wrapper tests. It is
never enabled in release artifacts.
