# Contract: `migrate` (specs/020 P8, P9)

**Status**: P8 and P9 (the Rust engine) and P10 (C ABI 0.8) are implemented; P11 and P12 are
not. Reconciled with David's decisions on T054a items 1 to 28 (2026-12-23, M16.1). Migration
conformance is **not** claimed: C-V100 has no dedicated migration vectors yet (T054a item 11;
spec-repository work), and the M14.3 sweep is this repository's test, not a conformance
claim. **Feature**: 020-spec-v1-support
(planning PR Tools#357: [spec.md](../spec.md) FR-014 to FR-018, SC-003, SC-004;
[research.md](../research.md) R-09, R-10; [plan.md](../plan.md) P8 to P12; [tasks.md](../tasks.md)
T050 to T063). **Specification**: FAIR-bioHeaders-Specification#331 at `6c89838` (schemas) /
`28d47cd` (`docs/SCHEMA-CHANGES-v1.0.md`, the migration note this operation automates).
**Tracking**: FAIR-bioHeaders-Specification#330 item 11.

`migrate` moves one FHR 2.x, FHP 1.x or FHGFF3 1.x record to FHR 3.0, FHP 2.0 or FHGFF3 2.0
(release v1.0.0). It changes only what it can decide from the record. Values only the producer
knows are supplied as explicit operations. It never invents, trims or silently drops metadata,
and it never writes a new checksum over bytes it could not verify.

Migrate always writes a new file (or standard output). It never replaces its input. To upgrade
a file where it is: write to a new file, check it, then move it over the original.

This document is the contract P8 (record transform) and P9 (files and streams) implement and
test against, and the source for the binding contracts of P10 (C ABI 0.8), P11 (PyO3) and P12
(Wasm 0.12). Section numbers (M1, M2, ...) are referenced from tests and reviews.

## M1 Terms

- **Source record**: the metadata record read from the input, and the contract selection picked
  for it (rules V1 to V8, profile `family-1`).
- **Source contract**: the contract that selection picked: FHR `2.0`/`2.1`, FHP `1.0` to `1.2`,
  FHGFF3 `1.0` to `1.2`. These are the *migratable* contracts.
- **Target contract**: FHR `3.0`, FHP `2.0`, FHGFF3 `2.0` of release v1.0.0, the same header type
  as the source.
- **Already-current record**: a source at the target major (FHR 3.x, FHP 2.x, FHGFF3 2.x) or an
  FHT record (M3.3).
- **Working record**: the source record after the caller's operations and edits (M6) and the
  automatic changes (M5).
- **File input**: a FASTA (FHR, FHP), GFA (FHR) or GFF3 (FHGFF3) file with an FH header.
  **Metadata input**: a YAML or JSON metadata file (no sequence, no file checksum to verify).
- **Pointer**: an RFC 6901 JSON Pointer into the record (`/taxon/uri`, `/metadataAuthor/0/name`).
  An array index is `0` or `[1-9][0-9]*`. An index with a leading zero, or one that does not
  fit in `usize`, does not resolve (`pointer-not-found`).
- **Named paths**: the paths one call reads or writes: the input, the output, the report, each
  ledger and the patch file (M13.1). Standard output is not a path. Standard input is spooled
  by the host to a temporary file, and that file's path is the input.

## M2 Inputs

| Input | Containers | Compression | Notes |
| --- | --- | --- | --- |
| File, whole in memory | `Fasta`, `FhpFasta`, `Gfa`, `Gff3`, `Auto` (sniffed from content, as `verify`) | plain, gzip, BGZF (decompressed on read, as `combine`) | `Engine::migrate_bytes` |
| File, by path | the same | the same | `Engine::migrate_path`: two passes, bounded memory (M12) |
| File, pushed in chunks | the same | the same | `Engine::migrate_stream`: the host feeds the input twice (M12) |
| Metadata | `MetadataYaml`, `MetadataJson` | plain, gzip | `Engine::migrate_bytes` / `migrate_path`; output in the same format |

Not migratable (usage error, exit 2, `unsupported-container`): JSON-LD and microdata. The
engine has no writer for them; the hosts convert to YAML first.

The engine always returns plain bytes, as `combine` does. The output encoding is the host's
step (M13.3): it is chosen by the output name, for every status.

The **options** (one JSON document in the bindings, a struct in Rust). Its keys are
`snake_case`, like the Wasm engine options document (`raise_limits`, `draft_lanes`):

| Field | Type | Default | Meaning |
| --- | --- | --- | --- |
| `operations` | RFC 6902 array (M6.1) | `[]` | the caller's values, applied first, in order |
| `edits` | array of `set`/`remove` edits (M6.3) | `[]` | the CLI's `--set`/`--set-json`/`--remove`, applied after `operations` |
| `ledger` | array of `{"source": NAME, "document": TEXT}` (M8) | `[]` | the ledgers to read. `source` names the file in messages; `document` is the file's text, as a JSON string, so the engine can give line numbers. The engine merges them (M8.1). |
| `check_only` | bool | `false` | dry run: decide the status and report, produce no output |
| `label` | string | none | written as `file` in the returned ledger entry; never opened or resolved |

`check_only` is the only way to ask for a check. Limits are engine options, not migrate options:
they are set when the engine is created (`limits`, `raise_limits`), as for every operation.

## M3 Status, exit codes and precedence

| Status | Exit | Output | Meaning |
| --- | --- | --- | --- |
| `migrated` | 0 | the migrated bytes | the working record is valid under the target contract and was written |
| `unchanged` | 0 | none (M3.2) | nothing to migrate: the record is already current and nothing applies (M3.3) |
| `refused` | 1 | none | the input cannot be migrated as given (M4) |
| `refused` (limit) | 4 | none | a `LIMIT.*` diagnostic decided the refusal (FORMAT R13: a limit outcome has its own exit status; Tools-Python `LIMIT_EXIT`) |
| `usage-error` | 2 | none | the options are wrong (M6.5); the call fails |
| `error` | 1 | none | I/O failure, out of memory, or an internal error; the call fails (M9.2) |
| `needs-input` | 3 | none | the working record still violates the target contract; `needs[]` (M7) lists what to supply |

`usage-error` and `error` are not outcomes of a migration. They appear only in the error
document (M9.2). A `--check` run uses the same exits: 0, 1, 2, 3 or 4.

### M3.1 Precedence

Decided in this order; the first that applies is the answer:

1. Options that are wrong on their own: malformed patch, edit or ledger JSON; an unsupported
   operation; the root pointer or `/schemaVersion`; edits that collide (M6.3); a conflict
   between ledger entries (M8); too many operations (M12); an options, patch or ledger document
   over its read limits (M12; `bad-options`, `bad-ledger` for a ledger);
   `check_only` with an output, or no output without `check_only`; two named paths that are the
   same file, or a ledger or report target that is not a regular file or a new path
   (`check_paths`, M13.1). Usage error (2). The input is not opened.
2. Usage errors that need the container or the header type: `no-target` (the profile has no
   target for this header type) and `reserved-pointer` for `/checksum` on a file input (under
   `Auto` the container is known only after sniffing). Decided from the header, before the
   payload is read. Usage error (2), whatever else applies later, the held-lines limit (M12)
   included and at any size of the held lines.
3. The input does not read, does not select, or is invalid under its own contract (except the
   M4.1 exception); or (file input) its checksum does not verify; or the source contract is not
   migratable; or the source carries FHGM models: `refused` (1; 4 when a `LIMIT.*` diagnostic
   decided it). For a file input the whole input is read before this is decided (the checksum
   covers it). An M4 refusal also comes before the held-lines limit (M12): a tampered file
   whose held lines are over `header_bytes` is refused as tampered (1), not by the limit (4).
   The held-lines limit is decided right after this step, before step 4.
4. The record is already current: M3.3 decides `unchanged` (0), `already-current` (2), or a
   relink that continues at step 5.
5. Operations or edits that do not apply to this record (a pointer that does not resolve, a
   failed `test`): usage error (2). The operations and edits apply in order to the running
   record, and the record limits (`yaml_nodes`, `yaml_depth`, `scalar_bytes`) are checked as
   each applies. **The first limit passed while they apply refuses** (`refused`, exit 4, the
   `LIMIT.*` diagnostic alone; step 7's outcome), even when a later operation or edit would have
   been a usage error here: the composed record cannot be held to find out (M12, the never-trap
   rule). The check is of the running record, so a transient peak counts: `set` edits run
   before removals (M6.3), and `--remove /big --set /x=<big>` can pass a limit the final record
   would fit (T054a item 12, decided 2026-12-23).
6. The working record carries FHGM models: `refused` (1), `MIGRATE.fhgm-carrier`.
7. The working record is over a limit: `refused` (4), with the `LIMIT.*` diagnostic alone.
8. The working record violates the target contract: `needs-input` (3).
   **Steps 7 and 8 together** (T054a item 21, decided 2026-12-23): the written header is not
   final until the needs are resolved, so the limits of the **written header** (`header_bytes`,
   `header_lines`) are checked only when the result would otherwise be `migrated`; a record that
   has needs and whose header would also be over a header limit is `needs-input`. The hard
   resource limits stay in force throughout: the source read (step 3), the held lines (M12,
   decided after step 3) and the working record's limits while operations apply (step 5) and
   after the automatic changes (step 7) refuse whatever else applies after them.
9. The returned ledger entry conflicts with the ledger (M8): usage error `ledger-conflict` (2).
   Decided at the end of pass 1, before anything is written. A `--check` run reports it too.
10. Otherwise `migrated` (0).

A memory failure (`OutOfMemory`, M12) never hides an answer from steps 1 to 8 that is already
decided from bytes read before it; it follows the same ordering rule as `combine` (spec 017 T087).

### M3.2 `unchanged` output

The engine returns no output bytes for `unchanged`. With `-o OUT` the CLI then writes the
input's content to `OUT`, so that a pipeline step always has a file. The encoding follows the
output name (M13.3): a byte copy when the input is already in that encoding, else decompressed
and re-encoded. The decompressed bytes are identical in every case. The CLI writes it through
the engine's `AtomicOutput` (M10.6). With standard output the CLI writes the decompressed input.
`--check` writes nothing in every case.

### M3.3 Already-current records

An already-current file or metadata input is read and verified as in step 3. Then:

- **Relink.** When a `derivedFrom[N].checksum` equals a ledger `old` whose `new` differs (M8),
  A4 replaces it and, for a file input, A5 and A6 rewrite the header and restamp the checksum.
  The status is `migrated` and a ledger entry is returned. This covers FHT records and FHP or
  FHGFF3 children already at the target major whose parent was migrated. No A1 to A3 change
  applies. Operations and edits must still be no-ops (below).
- **No-op operations.** Otherwise operations and edits are allowed only when they change nothing.
  The record after them must equal the source record structurally: the same members in the same
  order, equal strings, and numbers equal in value and kind (`1` and `1.0` differ). `test` is
  always a no-op when it passes. `replace`, `set` and member `add` are no-ops when they write an
  equal value. An `add` with `-` (an append) or at an array index (an insert) is never a no-op.
  A `remove` of an existing value is not a no-op on its own; on an absent pointer it is
  `pointer-not-found` (exit 2). A sequence is **judged by the record it leaves** (T054a item
  16, decided 2026-12-23): `remove` then `add` of an equal value at the same array index leaves
  an equal record and is `unchanged`; re-added as an object member it goes last (before
  `checksum` at the root), so the member order differs and it is `already-current`. The
  integrity and reserved-field rules apply first, whatever the result: a reserved pointer (M6.2)
  is `reserved-pointer` even in a pair that restores it, and a source that fails step 3 (its
  checksum, say) is refused. No change: `unchanged` (0). Any change: usage error
  `already-current` (2). Migrate is not an editor; use `combine`.
- **Target.** The `target` of an already-current record is its own contract (header type,
  release, version), and `target.schema` is the record's own `schema` value (null when it is
  not a string), never a synthesised w3id URL (T054a item 6, decided 2026-12-23). A valid FHT
  1.0 record the profile supports is `unchanged` when no operation, edit or relink applies;
  FHT has no migration target, so `no-target` is never given for it. `no-target` means only
  that the profile lacks the v1.0.0 contract for a header type that has one (FHR, FHP, FHGFF3).
- **Identity ledger entry.** An `unchanged` file input returns `ledger_entry` with `old` and
  `new` both equal to its verified checksum. Children that cite it then match a ledger entry
  and get no `MIGRATE.parent-unmapped` warning (M8).
- **No parent warning.** An already-current record gets no `MIGRATE.parent-unmapped` warning:
  migrate cannot tell an unmapped parent from a current one there. This keeps M10.3 (no warnings
  on a second run).

## M4 Preconditions (refusal)

Migrate reads the input exactly as `verify` does for a file input (`Operation::Verify`, every
layer including the checksum) and as `validate` does for a metadata input, under the engine's
profile. Then:

| Condition | Code (M11) | Exit | Notes |
| --- | --- | --- | --- |
| The engine's profile has no release whose contract for the header type is the target contract (`python`, `test-narrow`) | usage error `no-target` | 2 | M3.1 step 2 |
| Framing, YAML, selection, schema or family layer fails | `MIGRATE.source-invalid` | 1 | the source's own error diagnostics are returned with it; M4.1 is the one exception |
| The checksum layer did not pass (R2, R3, R5), or did not run | `MIGRATE.checksum-mismatch` | 1 | the R3 (or R2/R5) diagnostic is returned with it. Never restamped. R3 is reserved for an actual mismatch of the digest; R5 is a malformed physical checksum line, including one that does not hold a canonical value; R4 (Schema layer) is a non-canonical encoding (T054a item 1, decided 2026-12-23). A file input whose checksum verification did not succeed, including a report from a pipeline whose checksum layer did not run, is refused (T054a item 14). |
| A limit stops a layer (`LIMIT.*`) | the `LIMIT.*` code alone | 4 | `MIGRATE.source-invalid` is not added (as M12) |
| The source contract is FHR 1 (rule V6, or any selection of an FHR 1 contract) | `MIGRATE.unsupported-source` | 1 | FHR 1 → 2 is out of scope (plan decision 12) |
| An FHGFF3 source or working record carries FHGM models (`x-fhgm-models`) | `MIGRATE.fhgm-carrier` | 1 | no published FHGM contract covers an FHGFF3 2.0 carrier until C1 is decided on #330; the migration note says to keep carriers on FHGFF3 1.2. The working record is checked too, so an operation cannot add a carrier (M3.1 step 6). |
| Selection is V7 (a draft contract) | `MIGRATE.unsupported-source` | 1 | draft lanes are not migrated |

**One summary code.** A refusal carries one summary code, chosen in this order: a `LIMIT.*`
code, then `MIGRATE.unsupported-source`, then `MIGRATE.checksum-mismatch`, then
`MIGRATE.fhgm-carrier`, then `MIGRATE.source-invalid`. So a limit outcome always wins: its
`LIMIT.*` code stands alone as the summary, and the exit is 4. The Schema layer failing does not stop the Checksum layer
(on Tools main only a Framing or YAML failure blocks later layers), so both can fail at once.
Then the summary is `checksum-mismatch`: changed bytes can explain the other errors. Every
error diagnostic of the source is returned with the summary in both cases.

Warnings of the source (V5, V8, R11 warning, R14 warning, FHGFF3 directive) do not refuse; they
are returned in `source_warnings`.

A source whose citation is v1.0.0 but which states an earlier version (V3 selects v1.0.0, which
rejects `"2.1"`) is invalid under its own contract and is refused; the report's message says to
cite the earlier release (or raw-main) to migrate, or to fix the record by hand.

A metadata input has no file checksum: its `checksum` value describes the file it belongs to and
is neither verified nor changed (M5, `checksum-kept`).

### M4.1 Non-canonical parent checksums (the one exception)

The engine applies FORMAT R4 to every schema-declared `checksum` (`schema::check_checksums`,
code `R4.non-canonical-checksum`, Schema layer, error). So a source with a non-canonical
`derivedFrom[].checksum` is invalid under its own contract. Many older files are like this. In
C-FROZEN (v0.6.0), for example, `fhp-fasta-lf` cites the parent `BBBB…BBB=`, whose last data
character has non-zero unused bits.

Exception, for a **migratable** source only (not an already-current one): a source whose
**only** errors are `R4.non-canonical-checksum` on `derivedFrom[N].checksum` values goes on.
Each such value is resolved by the ledger (M8.1) or becomes a need
(`parent-checksum-non-canonical`, M7). Migrate runs the R4 check over every `derivedFrom`
checksum itself, because the engine's check stops at the first.

The exception holds only for a value of the canonical shape apart from its unused bits: 44
characters of the standard base64 alphabet, the last `=`. The decoder **must accept non-zero
unused bits** in the 43rd character (a strict decoder, such as `data_encoding::BASE64` by
default, rejects them). That value decodes to a 32-byte digest, and its canonical encoding (the
unused bits set to zero) is the same digest, so re-encoding loses nothing. Any other value
(the URL-safe alphabet, missing padding, a wrong length) is refused as usual. A source with any
other error is refused, with every R4 diagnostic listed; a file checksum that does not verify is
such an error, so a source whose only schema errors are M4.1 parent checksums but whose checksum
fails is refused `MIGRATE.checksum-mismatch`, with every R4 listed (T054a item 15, decided
2026-12-23).

The exception is restricted to eligible migratable sources (T054a item 5, decided 2026-12-23):
it never applies to an already-current record or to an invalid one. A `derivedFrom[].checksum`
outside the narrow shape that reaches the needs check (a value the caller's operations wrote)
has no canonical value: it is the need `value-form`, never `parent-checksum-non-canonical`.

A non-canonical **root** `checksum` stays refused. For a file input, R4 fails on the Schema layer
and the Checksum layer reports `R5.checksum-line-content` (the checksum line must hold a
canonical value); R3 is not reported, because the digest itself matches (T054a item 1, decided
2026-12-23: R5 for a malformed physical checksum line, R4 for the non-canonical encoding, R3
only for an actual mismatch). The summary is `MIGRATE.checksum-mismatch` (M4, one summary
code), with both diagnostics. Restamping it would put a new checksum over bytes migrate could not verify.
For a metadata input migrate cannot recompute it (A6'), so it is `MIGRATE.source-invalid` and
the message says to write the canonical spelling by hand or to run `combine`. There is no
`root-checksum-non-canonical` need.

## M5 Automatic changes

Applied to the record after the caller's operations and edits (M6), in this order, each listed
in `changes[]` (M9) with its pointer, old and new value. Nothing else is changed.

| # | Kind (`changes[].kind`) | Applies when | Change |
| --- | --- | --- | --- |
| A1 | `schema` | the `schema` value is a FAIR-bioHeaders citation of the source's header type (raw-main of either repository name, a raw tag URL, a w3id URL; with or without the w3id trailing slash) | set to `https://w3id.org/fair-bioheaders/<fhr\|fhp\|fhgff3>/v1.0.0`. Any other FHR value (V5) is not changed: `needs` reason `schema-not-fair-bioheaders` (M7). |
| A2 | `schemaVersion` | always (migratable source) | set to the string `"3.0"` (FHR) or `"2.0"` (FHP, FHGFF3); written quoted (`'3.0'`) |
| A3 | `taxon-uri` | `/taxon/uri` is `https://identifiers.org/taxonomy:<digits>` with leading zeros, and the number is not all zeros | `https://identifiers.org/taxonomy:<digits without leading zeros>`. Reachable from valid sources: every FHR 2.x, FHP 1.x and FHGFF3 1.x contract has `^https://identifiers\.org/taxonomy:[0-9]+$`, which admits leading zeros; 3.0 requires `[1-9][0-9]*`. An all-zero number is not changed (`needs`, `taxon-uri-form`). No other taxon form is rewritten; in particular there is no `http` → `https` rule (no valid source can hold `http`, and a caller-supplied value is the caller's to fix: `taxon-uri-form`). |
| A4 | `parent-checksum` | a `/derivedFrom/N/checksum` equal, as an exact string, to a ledger entry's `old`, where `new` differs (M8); also on an already-current record (M3.3) | set to that entry's `new` |
| A4' | `parent-checksum-recoded` | a non-canonical `/derivedFrom/N/checksum` (M4.1) whose canonical encoding equals a ledger entry's `old` (identity entries included) | set to that entry's `new`, with warning `MIGRATE.parent-checksum-recoded` at the pointer. With an identity entry this writes the canonical spelling of the same digest. |
| A5 | `header-rewritten` | file input | the header is written by `serialize::header` for the container (M5.1) |
| A6 | `checksum` | file input | the root `checksum` is recomputed over the migrated file (the `combine` stamp path) |
| A6' | `checksum-kept` | metadata input | the root `checksum` is kept as is, with warning `MIGRATE.checksum-not-recomputed`: combining the migrated metadata with its sequence (`bioheaders combine`) stamps the new checksum |
| A7 | `document-rewritten` | metadata input | the document is written by `serialize::yaml` or `serialize::json` (M5.1) |

FHR has no `derivedFrom`; A4 and A4' apply to FHP, FHGFF3 and FHT records.

The record's key order is kept. A member the caller adds goes last in its object, except at
the root: there it goes just before `checksum`, because FORMAT R3 says writers put `checksum`
last. Values are never trimmed: a value with leading or trailing space is non-blank under 3.0
and is data. A whitespace-only value is blank and is reported in `needs`, never deleted, because
an absent optional field and an empty one are different records.

### M5.1 How the header is written (A5, A7)

The migrated header is the working record written by the engine's existing writer
(`serialize::header`, PyYAML's `SafeDumper` output, byte for byte), exactly as `combine` writes
one. That writer emits only plain, single-quoted and double-quoted scalars and block
collections, with PyYAML's width-80 folding. For FASTA (FHR, FHP) it double-quotes every string
holding `>` or `@` and then writes each as `\x3E`/`\x40`. So, with no special-casing in migrate:

- **R11 markers in values** are escaped. Listed once per value: `changes[]` kind
  `marker-escaped` with the pointer and the `count` of markers. Markers in a member name are
  escaped too and counted at that member's pointer with its value's (T054a item 26).
- **Block scalar indicators** (`>`, `>-`, `>+`, `|`, `|-`, `|+`) do not survive. The value the
  block scalar denotes (after YAML folding and chomping) is written by the writer's ordinary
  rules. The value is unchanged; only its spelling changes. Listed per value: kind
  `block-scalar-requoted` with the pointer and the indicator. The output never holds a raw `>`
  from YAML syntax. The spelling depends on the value:
  - A value with no line break is a one-line scalar (plain, or quoted where needed).
  - A multi-line value with no marker is a single-quoted scalar over several lines. Each line
    break is written as an empty line. Checked with PyYAML: `{"documentation": "line1\nline2\n"}`
    dumps as `documentation: 'line1\n\n  line2\n\n  '\n`, so the FASTA header lines are:

    ```text
    ;~documentation: 'line1
    ;~
    ;~  line2
    ;~
    ;~  '
    ```

  - A multi-line FASTA value with a marker is double-quoted with `\n` escapes (checked with
    PyYAML: `"a > b\nc\n"` dumps as `"a > b\nc\n"`), then the markers are escaped.
- **YAML comments** in the header (`;~# ...`, or a trailing `# ...` on a `;~` line) are not
  kept: the writer has no comments. Each removed comment is listed: kind `comment-removed`
  with its 1-based **physical file** `line` (as a diagnostic's `header_line`: LF, CRLF and a
  lone CR each end a line; U+0085, U+2028 and U+2029 are content, not line ends; T054a item 26,
  decided 2026-12-23) and the comment `text`, and one warning
  `MIGRATE.comment-removed` per input. Comments are not part of the record (they are not in the
  metadata value and not in any JSON form), so this is not a metadata change; it is reported
  because a reader may care. A comment that held `>` or `@` would be an R11 error under 3.0 if
  kept raw.
- **Other spelling** (indentation, quoting style, flow collections, key spacing) becomes the
  writer's canonical form. This is not listed per item; `header-rewritten` records the old and
  new header line counts and byte lengths.

GFA and GFF3 headers are written by the same writer for their container (no `\x3E` escaping;
R11 does not apply to them).

A metadata input is written by the YAML writer (`serialize::yaml`) or the JSON writer
(`serialize::json`), matching the input format; R11 does not apply. The same kinds are listed:
`comment-removed` (YAML; `line` is the 1-based file line), `block-scalar-requoted` (YAML), and
`bom-removed` when the input began with a byte-order mark. Other spelling, including JSON
whitespace and escapes, is covered by one `document-rewritten` entry with the line and byte
counts.

To list `block-scalar-requoted` and `comment-removed`, the YAML reader reports the style of each
scalar that came from a block scalar and the line of each comment. This is a reader addition in
P8 (an internal side table, not a change to `Value`).

### M5.2 Numbers

The writer writes decimals as the reference holds them (binary64, `repr`). A decimal whose exact
source text does not survive that (`0.1000000000000000055511151231257827`, a 20-digit mantissa)
would change value when written. Migrate compares every number of the working record with the
number its written form reads back as; any difference is not written: `needs` reason
`number-not-representable` at that pointer, with the written value as the suggested `replace`.
The need's `code` is `MIGRATE.needs-input` (no registry code is closer), and the number is never
silently rounded: the status is `needs-input` and nothing is written (T054a item 2, decided
2026-12-23). Integers are written exactly and never hit this.

### M5.3 Bytes outside the header

Every byte outside the FH header lines is kept: `strip(output) == strip(input)` over the
decompressed input. The GFF3 `##gff-version` line stays first and unchanged. Ordinary `;` and
`#` comment lines and blank lines are not header lines and are kept, but not always in the same
place: those before or among the header lines are written after the new header, as `combine`
does. The header lines end in `\n` (as `combine` writes them), so a CRLF or CR payload gives a
file with mixed line endings, as with `combine`.

## M6 Caller operations and edits

### M6.1 Engine form: `operations` (RFC 6902)

An RFC 6902 array. Supported operations: `add`, `replace`, `remove`, `test`. `move` and `copy`
are a usage error (`unsupported-operation`): a value moved by the caller is a value the caller
can write with `add`. Each operation is an object with exactly the RFC's members (`op`, `path`,
and `value` for `add`/`replace`/`test`); an unknown member is a usage error (`bad-operation`).

- Pointers follow RFC 6901 (`~0` = `~`, `~1` = `/`) and M1's index rule; `-` appends to an array
  (`add` only). The root pointer `""` is a usage error (`reserved-pointer`): migrate is not a
  record replacement.
- Values are read with the engine's JSON reader: exact numbers, duplicate keys refused (R8),
  non-finite numbers refused (R13).
- `test` compares by value: objects by members (order ignored), arrays by order, numbers by
  exact value (`1` equals `1.0`), strings by code points. (M3.3's no-op check is stricter: it
  also compares member order and number kind.)
- Operations apply in order to the source record, before any automatic change, and atomically:
  if one fails, none applies and the call is a usage error (`pointer-not-found`, `test-failed`).

### M6.2 Reserved pointers

- `/schemaVersion` (and anything under it): migrate owns it (A2). Usage error
  `reserved-pointer`.
- `/checksum` for a file input: migrate owns it (A6). For a metadata input the caller may set
  it (A6' keeps it otherwise).
- `/schema` is allowed. A1's rule then applies to the patched value: an FHR V5 record whose
  `schema` the caller replaces with a FAIR-bioHeaders URL migrates; otherwise it stays in
  `needs`.
- `/derivedFrom/N/checksum` is allowed. The ledger then applies to the value the caller left
  there, like any other: an exact match of an `old` is replaced (A4), and a non-canonical value
  is matched through its canonical encoding (A4').

### M6.3 Engine form: `edits` (the CLI's options)

An array of `{"op": "set", "path", "value"}` and `{"op": "remove", "path"}`. Edits apply after
`operations`, to the record as `operations` left it (call it R0). They are atomic with
`operations`: if one fails, nothing applies.

**Validation (before the input is opened; each a usage error `bad-options`):**

- Two edits with the same pointer.
- A `set` whose pointer is an ancestor or a descendant of another edit's pointer.
- Two removals where one pointer is an ancestor of the other.

(`/a/-` counts as its own pointer; two appends to one array are allowed.)

**Validation against R0** (T054a item 20, decided 2026-12-23; also `bad-options`, decided once
the record the operations left is known, because only there is `/a` known to be an array):

- An append `/a/-` and a `set` of an index `/a/N` of the same array.
- Two `set`s of `/a/-` where `/a` is an object (both write its member `-`).

An append with a removal of an index of the same array is allowed: the removal resolves in R0
and the append shifts nothing, so the result is the same in any command-line order. An object's
members `-` and `0` are two members.

**Application:**

- **`set`** edits apply first, in the order given, each against the running record. When the
  pointer resolves, `set` is a `replace`. When it does not, and its parent is an object, it is an
  `add` of that member. With a final `-`, it appends. An array index that does not exist is
  `pointer-not-found`. `set` never inserts into an array.
- **`remove`** edits apply after every `set`. Each pointer must resolve in R0 (else
  `pointer-not-found`). They apply high to low: pointers are sorted by their tokens in
  descending order, with array indices compared as numbers. So removing `/genomeSynonym/1` and
  `/genomeSynonym/3` removes exactly R0's items 1 and 3, in any command-line order.

Because `set` never removes or inserts, and no two edits overlap, R0's indices still name the
same items when the removals run.

### M6.4 CLI form (`bioheaders migrate`)

| Option | Becomes |
| --- | --- |
| `--patch FILE` | the `operations` (an RFC 6902 document; `-` for standard input) |
| `--set POINTER=VALUE` | a `set` edit; VALUE is a string |
| `--set-json POINTER=JSON` | a `set` edit with a JSON value (`--set-json /metadataAuthor/-='{"name":"A. Person"}'`) |
| `--remove POINTER` | a `remove` edit |

`--set` and `--set-json` split their argument at the **first** `=`: the pointer is everything
before it, and the value is everything after it, kept exactly. So a value may hold `=`, but a
pointer cannot. To name a key that contains `=`, use `--patch`: there the pointer is a JSON
string and needs no escape. `--set` and `--set-json` keep their command-line order. `--remove`
order does not matter (M6.3).

### M6.5 Usage errors

A usage error is a failed call, not a status: `MigrateError::Usage { code, pointer, message }`
in Rust, `FH_E_INVALID_ARGUMENT` in the C ABI, a `ValueError` in PyO3, `FH_E_INVALID_ARGUMENT`
with the error document in Wasm, exit 2 and the error document (M9.2) in the CLI. The codes
(append-only, M11.2): `bad-options`, `bad-operation`, `unsupported-operation`,
`reserved-pointer`, `pointer-not-found`, `test-failed`, `bad-ledger`, `ledger-conflict`,
`unsupported-container`, `no-target`, `already-current`, `same-file`.

## M7 Needs input

After M6 and M5 the working record is checked under the target contract (the layers are named
in M10.1). Each remaining error becomes one entry of `needs[]` and one `MIGRATE.needs-input`
diagnostic (error) at the same pointer. Migrate never changes these fields. If `needs[]` is not
empty the status is `needs-input`, nothing is written, and no ledger entry is returned.

A need:

```json
{
  "pointer": "/taxon/uri",
  "reason": "taxon-uri-missing",
  "code": "SCHEMA.fhr",
  "message": "'uri' is a required property",
  "suggestions": [
    {"operations": [{"op": "add", "path": "/taxon/uri",
                     "value_hint": "an accepted taxon URL, e.g. https://identifiers.org/taxonomy:<taxid>"}],
     "mechanical": false, "lossy": false, "review": true}
  ],
  "default": 0,
  "cli": ["--set /taxon/uri=<taxon URL>"]
}
```

- `code` is the underlying diagnostic's registry code (`SCHEMA.fhr`, `P1.schema`, `G2.schema`,
  `R4.non-canonical-checksum`, ...); `message` is the engine's message (not part of the
  contract).
- `suggestions` is a list of alternatives. Each alternative is a list of `operations` that
  together resolve the need. An operation has `value` when migrate can compute it, else
  `value_hint` (prose, not a value; never applied). Each alternative carries three flags:
  - `mechanical`: every operation has a `value`. A mechanical alternative is *mechanically
    applicable*: a program can apply it as written. That does not make it right.
  - `lossy`: it drops information a reader could use. Removing or replacing a blank value is not
    lossy. Removing or overwriting a non-blank value is, unless the alternative keeps the value
    elsewhere. Writing a rounded number is.
  - `review`: it states a fact the source did not state, or needs judgement.
  Migrate never applies a suggestion itself.
- `default` is the index of the default alternative (the first listed), or null. At most one
  need per pointer has a default. A need gets none when another need's default already covers
  its pointer, or removes the pointer or an ancestor of it.
- `cli` gives the same alternatives as `bioheaders migrate` options. An alternative whose
  `add` or `replace` pointer holds `=` cannot be written with `--set` (M6.4: it splits at the
  first `=`): its `cli` entry is **explanatory prose**, a note naming the `--patch` document to
  write (`--patch FILE (FILE holding [...]: --set cannot name a pointer that holds "=")`), not
  options to run as written (T054a item 18, decided 2026-12-23). `--remove` takes the whole
  argument, so a removal is given as options.
- **Order.** Entries are ordered by pointer, token by token: names by code point, array indices
  by number, **highest index first**. So the needs of one array come from its last item to its
  first. Needs at the same pointer are ordered by `reason` (code point order).
- **Joint application, over defaults only.** Take the default alternative of every need that has
  one, in the listed order, with each `value_hint` filled by a value. That is one RFC 6902
  document, and it applies without a failure: no removal shifts an index a later default
  names, no two defaults touch one pointer, and no default writes under a removed pointer.
  Suggestions never insert into an array. Non-default alternatives are listed for people; they
  are not part of this guarantee.

### M7.1 Mapping errors to reasons

The mapping is keyed on the **schema path** of the error (its keyword location, with `$ref`
resolved), not on the keyword and instance location. That keeps apart two errors at one
instance location, such as an author `uri` that fails the link pattern (under `properties/uri`)
and one that fails the `nameType` rule (under `allOf/N/then`).

**`anyOf`.** FHR 3.0 types `assemblySoftware` as an `anyOf` (a legacy string, or a list of
objects). The validator reports one `anyOf` error at `/assemblySoftware` for any problem inside
it. Migrate descends: it picks the branch whose `type` matches the instance (string or array)
and maps that branch's leaf errors, with their own pointers. If no branch's type matches, the
need is `schema-error` at `/assemblySoftware`. P3 (Tools#361) is making the engine's `anyOf`
diagnostic descend the same way. The two must pick the same branch and report the same pointer.

**Dedupe.** Errors are grouped by (pointer, reason). Each group gives one need. Its `code` and
`message` come from the first error in this order: `R4.*` before schema codes, then the
validator's order. Examples: `format` and `pattern` on one link give one `link-form`; an empty
string that fails both `minLength` and the non-blank class gives one `blank-value`; a blank
value that also fails a `not` or `format` keyword is one `blank-value` or `blank-item`, not also
`value-form` or `link-form` (T054a item 17, decided 2026-12-23; `link-form` is the link field's
`value-form`); a 3.0
pattern error and `R4.non-canonical-checksum` on one parent checksum give one
`parent-checksum-non-canonical`. Different reasons at one pointer stay separate needs; only
the first has a default.

Reasons (append-only, M11.2). Anything not in the table is `schema-error`. The first listed
alternative is the default. A `remove` alternative is offered only for an optional field or a
list item: removing a required field cannot resolve the need (T054a item 4, decided
2026-12-23).

| Reason | Target-contract error | Suggestions (flags: m = mechanical, l = lossy, r = review) |
| --- | --- | --- |
| `blank-value` | `minLength` or the non-blank class on a string that is blank (all schema space): required (`/genome`, `/proteome`, `/annotation`, `/version`, a software or source `name`) or optional (`/taxon/name`, the legacy FHR `assemblySoftware` string) | `replace` with `value_hint` (r); for an optional field also `remove` (m) |
| `blank-item` | the same on a blank string list item (`/genomeSynonym/N`, `/instrument/N`, `.../commandLineOption/N`, `/identifier/N` blank after its prefix) | `remove` the item (m); or `replace` with `value_hint` (r) |
| `value-form` | a pattern on a string or list item that is not blank and not covered below (`identifier: ["doi:a\rb"]`, a control character); a `derivedFrom[].checksum` outside M4.1's narrow shape (T054a item 5) | `replace` with `value_hint` (l, r); for an optional field or a list item also `remove` (m, l) |
| `empty-author-list` | `minItems` on `/metadataAuthor` or `/assemblyAuthor` | `add` at `<list>/-` of `{"name": ...}` (`value_hint`, r) |
| `author-name-missing` | `required: name` on an author | `add` at `<author>/name` (`value_hint`, r) |
| `taxon-uri-missing` | `required: uri` on `/taxon` | `add /taxon/uri` (`value_hint`, r) |
| `taxon-uri-form` | the `taxon.uri` pattern (an unlisted form, `taxonomy:0`) | `replace /taxon/uri` (`value_hint` listing the accepted forms; l, r) |
| `author-id-name-type` | the `nameType` `if`/`then` (ORCID on `Organizational`, ROR on `Personal`) | `replace <author>/uri` with the right kind of identifier (`value_hint`; l, r); or `remove <author>/uri` (m, l); or `replace <author>/nameType` with the other value (m, l, r: it states whether the author is a person) |
| `link-form` | the R14 link pattern or `format: uri` on a link field (including an author `uri` under `properties/uri`) | `replace` (`value_hint`: ASCII, percent-encoded, punycode host; l, r); for an optional field or a list item also `remove` (m, l) |
| `schema-not-fair-bioheaders` | FHR `schema` pattern (a V5 value that A1 does not rewrite). An **absent** `schema` (removed by an operation) is `schema-error` (a `required` error; T054a item 3, decided 2026-12-23) | (a) keep the old value as a link: `add /relatedLink/-` (or `add /relatedLink` with a one-item array when absent) with `value` = the old value, and `replace /schema` with `value` = the v1.0.0 URL (m). Offered only when the old value passes the target `relatedLink` item pattern and `format`, so it cannot create a new need. (b) drop it: `replace /schema` with the v1.0.0 URL (m, l). Never applied by migrate (plan decision 6). |
| `parent-checksum-non-canonical` | M4.1: a non-canonical `/derivedFrom/N/checksum` with no ledger match | `replace` with `value` = the canonical encoding of the same digest (m, r). The message says the parent may since have been migrated; then its new checksum is the right value, and a ledger match does it (M8). |
| `number-not-representable` | M5.2 | `replace` with `value` = the written value (m, l) |
| `schema-error` | any other target-contract error | none; the message explains |

A migrated output never needs R11, R14-warning or R4 handling of its own: A5 escapes markers,
links that fail the pattern are needs, A4/A4' or a need handles parent checksums, and A6 writes
a canonical checksum.

## M8 Parent checksums and the ledger

Migrating a file changes its checksum, and files derived from it name the old one
(`derivedFrom[].checksum`). Parents are migrated first; the ledger carries their new checksums
to the children.

Document (`--ledger FILE`; the `ledger` option). It is a file document, so it uses `snake_case`
keys and `ledger_version`, whichever host writes it. The engine writes it on every surface
(`Ledger::to_json` in Rust, `fh_migrated_ledger_json` in the C ABI, `Engine.ledger_merge` in
PyO3, the Wasm ledger export), so no host converts keys:

```json
{
  "ledger_version": "1.0",
  "entries": [
    {"file": "genome.fhr.fa", "header_type": "FHR",
     "old": "F7Y4AtI2CcmMrp8sbNwopvBxvXpELbsEls0QupiEY0c=",
     "new": "kz1vNw0x0yQyN0bHLu1ZXrBqf5hVu2cZDCFRj1bW0Hg="}
  ]
}
```

- `old` and `new` are canonical checksums (else `bad-ledger`). `file` and `header_type` are
  informational: migrate never opens `file` and never reads a parent.
- Matching is by exact string (FORMAT R4: compare checksums as exact strings, never by decoding
  them). The one decoding step is M4.1: a non-canonical `derivedFrom` value is re-encoded
  canonically (the same digest), and that string is looked up (A4').
- An entry with `old` equal to `new` is an **identity entry** (M3.3).
- **Versions** (T054a item 7, decided 2026-12-23). `ledger_version` must match `^1\.[0-9]+$`
  (else `bad-ledger`); this engine writes `"1.0"`. A later minor (`"1.7"`) or keys this engine
  does not know (at the top level or in an entry) are read compatibly, and their content is
  kept as read, but such a ledger is never rewritten (`Ledger::rewrite_json`, the C ABI's
  `fh_migrated_ledger_json`: `bad-ledger`), because rewriting would drop what this engine cannot
  write. A document of only white space reads as an empty ledger (a new file). The read limits
  are in M12.

### M8.1 Merging entries and conflicts

Entries are merged by `old`. `file` and `header_type` do not count:

- Two entries with equal `old` and `new` are one entry (the first `file` is kept).
- An identity entry `X → X` and an entry `X → Y` with `Y ≠ X`: the `X → Y` entry wins. A
  file was first seen current, then migrated; that is not a conflict.
- Two non-identity entries with equal `old` and different `new`: usage error `ledger-conflict`.
  This is the only conflict.

The conflict message names the ledger file, the 1-based line where each entry starts, and each
entry's `file`. The recipe (in the CLI docs): decide which run is right, usually the later one;
delete the other entry from the ledger file; rerun. The engine does the merge on every surface,
from the `ledger` option's `{source, document}` items, so the line-numbered message is the
engine's, not a host's. Merging happens on read (M3.1 step 1) and
for the returned entry at the end of pass 1 (step 9). A `--check` run does both, so it predicts a
conflict a real run would hit.

### M8.2 Applying the ledger

For each `derivedFrom[N].checksum` of the working record:

- equal to a ledger `old`: replaced by its `new` (A4; no change for an identity entry);
- non-canonical, and its canonical encoding equals a ledger `old`: replaced by that `new` (A4',
  with the warning);
- equal to a ledger `new`: already updated; nothing;
- otherwise, canonical: kept, with warning `MIGRATE.parent-unmapped` at the pointer ("the parent
  may have been migrated; migrate it first and pass --ledger"), with or without a ledger. Not on
  an already-current record (M3.3).
- otherwise, non-canonical: a need, `parent-checksum-non-canonical` (M4.1).

One hop only: an entry's `new` is not looked up again as an `old`. Chains are handled by order:
each file is migrated after its parents, and its own entry then serves its children.

### M8.3 Returning and writing an entry

- A `migrated` file input returns `ledger_entry` = `{file: label, header_type, old: verified
  source checksum, new: stamped checksum}`. An `unchanged` file input returns its identity entry
  (M3.3). A metadata input returns no entry (its checksum was not recomputed). `needs-input`
  and `refused` return none. A `--check` run returns the entry a real run would return, in the
  document only; nothing is written to any ledger.
- **Which ledger is written.** Only the first `--ledger` is written. It is rewritten atomically
  through `AtomicOutput` (a temporary file beside it, then a rename), with its own entries plus
  the new entry, unless an identical entry is already in that first file. Entries read from the
  later ledgers are not copied into it. Later ledgers are read-only. `--ledger-read-only` makes
  the first one read-only too.
- The write happens **after** the output is renamed into place.
- So a ledger entry always names an output that exists. If the run stops between the rename and
  the ledger write, the entry is missing, not wrong. The input is never replaced (M10.6), so
  rerunning the same command gives the same entry (M10.7) and writes it.
- **No concurrent writers.** One ledger file must not be written by two runs at the same time.
  Migrate does not lock it. For parallel runs, give each job its own ledger, and give the
  children every ledger to read: `--ledger` may be given more than once. All the files are read
  and merged (M8.1); a conflict between them is found on read. Only the first `--ledger` is
  written (above).
- **A failed write after the commit.** If writing the ledger or the report fails after the
  output was committed, the exit is 1 (`error`, kind `io`). The message names the committed
  output and says to rerun: the input is unchanged, so the same command gives the same output
  and entry, and writes them.

### M8.4 Order for a set of files

Parents before children, in dependency order: every FHR file first; then FHP, FHGFF3 and FHT
files whose parents are all done; then their children (FHP derived from FHP, and so on). FHT
files are in the order like any other child: an FHT file is already current, and M3.3 relinks it
when its parent's entry is in the ledger. Run already-current parents through migrate too, so
their identity entries reach the ledger. Ordering a directory is a host convenience (not in this
slice); the engine handles one file per call. `bioheaders verify-links` after migration checks
the result against the migrated parents.

## M9 The result document (`report_version` 1.0)

The same document from every binding and from `bioheaders migrate --report FILE` (standard error
when `--report` is not given and the output goes to standard output; standard output for
`--check`). The CLI writes the engine's document unchanged.

**Key style.** Each surface keeps its own key style (Tools#364). The file documents use
`snake_case` keys and `report_version`, whichever host writes them: the `--report FILE`
document and the ledger. The in-memory result follows the surface:

| Surface | Function | Keys |
| --- | --- | --- |
| C ABI | `fh_migrated_report_json` (built like `Report::to_json`, which `fh_result_json` returns) | `camelCase`, `reportVersion` (`headerLine`, `ledgerEntry`) |
| Wasm | the result document (built like `api::diagnostic` and `api::report`) | `snake_case`, `report_version` (`header_line`) |
| PyO3 | the result dict | `snake_case`, `report_version` |
| Rust | `Migration::to_json` (the file form) | `snake_case`, `report_version` |

The example and the tables below use the `snake_case` form. The `camelCase` form is the same
document with each key converted (`report_version` is `reportVersion`, `ledger_entry` is
`ledgerEntry`). Only keys the document defines are converted. Record content is never
re-cased: member names inside `from`, `to` and `value`, pointers, and vocabulary values such as
the `changes[].kind` value `schemaVersion` are the same on every surface. The C ABI ledger is
still written in `snake_case`, by `fh_migrated_ledger_json` (M8). So results are equal across
surfaces **modulo key style** (M14.4).

Diagnostics have the flattened form of the Wasm `api::diagnostic` and the C ABI's `FH_DIAG_*`
fields (`severity`, `code`, `rule`, `layer`, `message`, `header_line`, `byte_offset`,
`byte_len`, `json_pointer`); `Report::to_json` writes the same fields in `camelCase`. Every
**top-level** key is always present (null when it does not apply). Keys are only ever added
(M11.3).

```json
{
  "report_version": "1.0",
  "operation": "migrate",
  "status": "migrated",
  "container": "fasta",
  "compression": "plain",
  "source": {
    "header_type": "FHR", "release": "v0.8.0", "rule": "V8",
    "schema": "https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json",
    "schema_version": "2.1"
  },
  "target": {
    "header_type": "FHR", "release": "v1.0.0",
    "schema": "https://w3id.org/fair-bioheaders/fhr/v1.0.0", "schema_version": "3.0"
  },
  "checksum": {"before": "F7Y4…Y0c=", "verified": true, "after": "kz1v…0Hg="},
  "changes": [
    {"kind": "schema", "pointer": "/schema", "from": "https://raw.githubusercontent.com/…/main/fhr.json", "to": "https://w3id.org/fair-bioheaders/fhr/v1.0.0"},
    {"kind": "schemaVersion", "pointer": "/schemaVersion", "from": "2.1", "to": "3.0"},
    {"kind": "marker-escaped", "pointer": "/documentation", "count": 2},
    {"kind": "header-rewritten", "lines_before": 15, "lines_after": 15, "bytes_before": 571, "bytes_after": 579},
    {"kind": "checksum", "pointer": "/checksum", "from": "F7Y4…Y0c=", "to": "kz1v…0Hg="}
  ],
  "operations_applied": 0,
  "needs": [],
  "source_warnings": [ {"severity": "warning", "code": "V8.earlier-major", "…": "…"},
                       {"severity": "warning", "code": "R11.record-marker", "…": "…"} ],
  "warnings": [],
  "diagnostics": [],
  "ledger_entry": {"file": "genome.fhr.fa", "header_type": "FHR", "old": "F7Y4…Y0c=", "new": "kz1v…0Hg="},
  "output_bytes": 600,
  "error": null,
  "provenance": {"engine_version": "0.11.0", "profile_id": "family-1", "bundle_id": "…", "spec_commit": "…"}
}
```

(`…` abbreviates in this document only.)

| Key | Meaning |
| --- | --- |
| `report_version` | `"1.0"` (M11.3) |
| `operation` | always `"migrate"` |
| `status` | M3 |
| `container` | the container read (`fasta`, `fhp-fasta`, `gfa`, `gff3`, `metadata-yaml`, `metadata-json`); null before sniffing |
| `compression` | the input's compression (`plain`, `gzip`, `bgzf`); null before reading |
| `source` | the selection of the source; null when it did not select |
| `target` | null unless the source is migratable or already current |
| `checksum` | `before`: the stated checksum; `verified`: the checksum layer passed (always false for metadata); `after`: the stamped checksum (`migrated` file input only) |
| `changes[]` | in application order: caller operations and edits (`kind: "operation"`), then M5 A1 to A7 and the M5.1 items. `from`/`to` are JSON values. |
| `operations_applied` | the number of operations and edits applied (a document key only; see below the table) |
| `needs[]` | M7 |
| `source_warnings[]` | warnings the source carried (not repeated in `warnings`) |
| `warnings[]` | migrate's own (`MIGRATE.parent-unmapped`, `MIGRATE.parent-checksum-recoded`, `MIGRATE.comment-removed`, `MIGRATE.checksum-not-recomputed`) and any warning of checking the output under the target contract |
| `diagnostics[]` | errors: the refusal (one `MIGRATE.*` summary and the source's errors, or a `LIMIT.*` code alone) or one `MIGRATE.needs-input` per need |
| `ledger_entry` | M8.3 |
| `output_bytes` | bytes of output (`migrated`), else 0 |
| `error` | null, except in the error document (M9.2) |
| `provenance` | the engine's provenance, as in every engine result (`engine_version`, `profile_id`, `bundle_id`, `spec_commit`, ...) |

`container`, `compression` and `operations_applied` are document keys only. They are not
fields of the Rust `Migration` (M13.1) or of any binding's typed API: David's T054a item 9
(2026-12-23) keeps them private until a consumer shows a need. Read them from the document.

Keys of a `changes[]` item depend on its `kind`. Every item has `kind`.

| Kind | Other keys |
| --- | --- |
| `operation` | `op` (`add`, `replace`, `remove`, `test`, `set`), `pointer`, `from`, `to` (null where they do not apply) |
| `schema`, `schemaVersion`, `taxon-uri`, `parent-checksum`, `parent-checksum-recoded`, `checksum`, `checksum-kept` | `pointer`, `from`, `to` |
| `marker-escaped` | `pointer`, `count` |
| `block-scalar-requoted` | `pointer`, `indicator` |
| `comment-removed` | `line`, `text` |
| `header-rewritten`, `document-rewritten` | `lines_before`, `lines_after`, `bytes_before`, `bytes_after` |
| `bom-removed` | none |

The output bytes themselves are the result's data (bindings) or the output file (CLI), never in
the document. A `--check` run reports what a real run would, with `output_bytes` the size that
would be written and `checksum.after` the checksum that would be stamped (`check_only` still runs
both hashes).

### M9.1 Exit codes

| Exit | When |
| --- | --- |
| 0 | `migrated`, `unchanged` |
| 1 | `refused` (not a limit); `error`: I/O failure, out of memory, internal error |
| 2 | `usage-error` |
| 3 | `needs-input` |
| 4 | `refused` by any `LIMIT.*` diagnostic (FORMAT R13) |

### M9.2 The error document

A failed call (usage error, I/O, out of memory, internal) still gives a document. Its top-level
keys are the same. `status` is `usage-error` or `error`. `error` is:

```json
{"kind": "usage", "code": "pointer-not-found", "pointer": "/genomeSynonym/7", "message": "…"}
```

`kind` is `usage`, `io`, `out-of-memory` or `internal`. `code` is the usage code (M6.5), or null.
Keys the call did not reach are null or empty. `source` is null when it is unavailable (the call
failed before selection); when selection had run, the known source identity (`source`,
`container`, `compression`) is kept (T054a item 10, decided 2026-12-23).

### M9.3 Where the CLI puts the report

- **Usage error (exit 2), of any kind:** the document goes to standard error only. A
  `--report FILE` is never written or truncated. A report left by an earlier run stays; read
  the exit status first.
- **Every other exit:** `--report FILE` is written through `AtomicOutput`, after the output is
  committed and after the ledger is written, so its `status` describes files that exist. If the
  CLI cannot produce a document at all, `FILE` is replaced atomically with an empty file.
- `--report -` is standard output. With the output also on standard output, that is a usage
  error (`bad-options`).
- `--report FILE` must be a regular file or a new path (M13.1).
- For a `--check` run the document carries the `ledger_entry` a real run would return (M8.3).

## M10 Invariants (tested)

1. **Validity**: `migrated` ⇒ the output verifies under v1.0.0 with the engine's default profile,
   in every layer: framing, YAML, selection, schema (with R4 `check_checksums` and R14), family,
   and checksum; plus R11 for FASTA. Its selection is the target contract. M7's needs come from
   the schema, R4, R14 and family checks of the working record. The full check of the written
   output then runs. A failure there that is not a need is an internal error (a migrate bug),
   never `migrated`. A schema check skipped for want of memory (`combine::room::schema_skipped`)
   is `OutOfMemory`, never `migrated`.
2. **Payload identity**: `migrated` ⇒ `strip(output) == strip(decompress(input))`.
3. **Idempotence**: `migrate(output)` is `unchanged` with no warnings of its own, given the same
   ledger. Running the same call twice on the same input gives the same bytes and the same
   document (no clock, no randomness, no environment). Operations and edits on an
   already-current record follow M3.3.
4. **No laundering**: a file whose checksum does not verify is never `migrated`, whatever the
   options; nor is a file invalid under its own contract, apart from M4.1's parent checksums,
   which become needs.
5. **No invention**: every difference between the source record and the output record is in
   `changes[]` and is either a caller operation or edit, or one of A1 to A4' and A6.
6. **No partial output for `-o`**: the input is never written. An `-o` output is written only
   through a temporary file created beside it, renamed into place only on `migrated` (or for
   the CLI's `unchanged` copy). If no temporary file can be created there (a read-only directory,
   say), the call is an I/O error (`error`, exit 1) and any existing output is untouched.
   Unlike `combine`, migrate never falls back to truncating a file and writing it in place, and
   refuses a non-regular output (a device or FIFO) as `bad-options`. An `-o` that is a symbolic
   link is followed: the link's target is replaced and the link is kept.
   - **Native hosts** (Rust, PyO3, C ABI) get this from the engine: `migrate_path` and
     `AtomicOutput` (M13.1). The CLI uses `AtomicOutput` for compressed outputs and the
     `unchanged` copy, so it never writes its own temporary-file code.
   - **JS and Java hosts** run the engine in Wasm, which has no file system. There M10.6 is a
     per-host invariant, tested by name: `js/test/migrate-atomic.test.mjs` and
     `java/src/test/java/.../MigrateAtomicTest.java` (read-only directory, failure before the
     rename, no stray temporary file).
   - **Standard output** is the one exception: it is written during pass 2, so if the input
     changes between the passes, part of the output is already written before
     `MIGRATE.input-changed` (as `combine_path_writer`). Use `-o` for all-or-nothing output.
     Standard input is spooled to a private file first, so it cannot change between passes.
7. **Ledger determinism**: migrating the same parent twice gives the same ledger entry.

## M11 Codes

### M11.1 Diagnostic codes (registry, append-only)

Added to `diagnostics.rs` (rule `None`; prefix `MIGRATE` admitted by the registry test, beside
`INPUT`, `LIMIT`, ...) and to `diagnostics.snapshot.json`. Layers are existing ones, so `Layer`
gains no variant and `Layer::ALL` and report layer arrays are unchanged.

| Code | Severity | Layer | When |
| --- | --- | --- | --- |
| `MIGRATE.source-invalid` | Error | Schema | M4: the source fails a layer other than the checksum |
| `MIGRATE.checksum-mismatch` | Error | Checksum | M4: the checksum layer fails |
| `MIGRATE.unsupported-source` | Error | Selection | M4: FHR 1, V7 drafts |
| `MIGRATE.fhgm-carrier` | Error | Model | M4: FHGFF3 source or working record carrying `x-fhgm-models` |
| `MIGRATE.needs-input` | Error | Schema | M7: one per need |
| `MIGRATE.input-changed` | Error | Checksum | M12: the input differed between the two passes |
| `MIGRATE.parent-unmapped` | Warning | Model | M8.2 |
| `MIGRATE.parent-checksum-recoded` | Warning | Model | M5 A4': a non-canonical parent checksum matched the ledger through its canonical encoding |
| `MIGRATE.comment-removed` | Warning | Yaml | M5.1 |
| `MIGRATE.checksum-not-recomputed` | Warning | Checksum | M5 A6' |

**Why `MIGRATE.source-invalid` is on the Schema layer.** A code's layer is fixed once it is
registered. This code is a summary: it says the source is not a valid instance of its own
contract, and it is always returned with the source's own diagnostics, which carry the real
layer (Framing, Yaml, Selection, Schema or Family). Being valid under a contract is decided by
the schema step, so Schema is the closest single layer. A per-layer family of codes was
rejected: it would repeat what the accompanying diagnostics already say. A consumer that
filters by layer reads the accompanying diagnostics.

Tasks T054 listed `unsupported-source`, `needs-input`, `parent-unmapped`, `checksum-mismatch`;
this contract adds the other six.

### M11.2 Other closed vocabularies (append-only)

Kept as `&'static str` enums with `as_str()`, snapshotted in `diagnostics.snapshot.json` under
their own keys, and never renamed: `status` values (M3), usage error codes (M6.5),
`needs[].reason` (M7.1), `changes[].kind` (M5, M5.1, `operation`), `error.kind` (M9.2), `compression`
(M9: `plain`, `gzip`, `bgzf`). A
consumer must treat an unknown value as "something else" (the Rust enums are
`#[non_exhaustive]`). The snapshot's `registryVersion` stays `1`: it versions the snapshot's
format, and new keys are additions, which the registry test already allows.

### M11.3 `report_version` (`reportVersion` through the C ABI)

`"1.0"` for this document. Adding a key or a vocabulary value is not a version change. Removing
or retyping a key, or changing a value's meaning, is a new major (`"2.0"`), which needs a toolkit
major after 1.0 (STABILITY.md, Tools#364).

## M12 Memory, streaming and the never-trap rule

| Variant | Held in memory | Bound |
| --- | --- | --- |
| `migrate_bytes` (file) | the input, the output (one buffer, sized as `combine_value` sizes it), the header and record | header ≤ `header_bytes` (1 MiB) and `header_lines`; record ≤ `yaml_nodes`, `yaml_depth`, `scalar_bytes`; gzip input ≤ `in_memory_decompressed_bytes` |
| `migrate_bytes` (metadata) | the input, the record, the output | `metadata_bytes` (64 MiB) and the YAML limits |
| `migrate_path` | the header, the record, the options, the body bytes among the header lines, buffers | the header limits; independent of the payload's size (two streaming passes) |
| `migrate_stream` | the same; plus one call's output | the output budget, as `CombineStream::with_output_budget` |
| options | the patch, edit and ledger documents | the read limits below; operations plus edits ≤ `yaml_nodes` in number (else `bad-options`); operation values count toward the working record's limits as they apply |

**Read limits of the option documents** (T054a items 7 and 13, decided 2026-12-23; the
options and patch limits are provisional). Every JSON value is a node and member names are not;
the top-level value is at depth 0, and a node at the depth limit is refused (as the record
readers count). All arithmetic saturates, so a limit raised to `u64::MAX` cannot overflow.

| Document | Bytes | Nodes | Depth | Strings | Over a limit |
| --- | --- | --- | --- | --- | --- |
| options (`MigrateOptions::from_json`, the bindings' options) and patch (`parse_patch`, `--patch`) | ≤ `metadata_bytes` | ≤ 5 × `yaml_nodes` | < `yaml_depth` + 3 | ≤ `metadata_bytes` (a ledger's text is one string of the options document) | `bad-options` (M3.1 step 1); a malformed patch stays `bad-operation` |
| ledger (`Ledger::from_json_with`, `from_sources_with`; the `ledger` option's documents) | ≤ `metadata_bytes` | ≤ `metadata_bytes` / 22 + 16 (an entry is at least 110 bytes and 5 nodes, so a well-formed ledger always fits) | < 8 (a ledger is 4 levels) | ≤ `metadata_bytes` (a ledger is exempt from `scalar_bytes`) | `bad-ledger`; a top level that is not an object is refused before it is read |

A binding that takes `operations`, `edits` and `ledger` as separate JSON texts (PyO3,
`MigrateOptions::from_part_json`) reads each text on its own as one option document: each
part has every limit of the options row by itself (not the three together), text that is not
exactly one JSON value is refused (so a part cannot set another option), and a message names
the part (`operations`, `edits`, `ledger`) and counts positions from the start of its text
(P11 review; T054a item 35, proposed). The C ABI, Wasm and its JS and Java hosts take one
options document (JS splices the parts it is given into one), so there the options row's
limits apply to the whole document (T054a item 46, proposed).

The string limits never bind before the byte limit (a document holds no longer string). A
value under these limits but over `scalar_bytes`, `yaml_depth` or `yaml_nodes` reads, and is
refused by the record limit when it applies (`LIMIT.*`, exit 4, M3.1 step 5). `Ledger::from_json`
and `from_sources` (no engine) use the default `metadata_bytes`. The boundaries (at and over
each) are tested: `options_and_patch_limits_at_and_over_each`, `options_limits_saturate`,
`ledger_read_limits_at_and_over_each`, `ledger_limits_saturate`. The options and patch node
limit is exactly 5 × `yaml_nodes`, as decided, with no allowance for the document's own
wrapper (the patch array, each operation's object, `op` and `path`; the options object and its
keys). So at a very small `yaml_nodes` there is no headroom: with `yaml_nodes = 1` a patch holds
one `remove`. This is a question for David (tasks.md T054a); the default (`yaml_nodes` 20 000)
is unaffected.

Each operation walks one pointer and touches at most one array, so the work is bounded by the
operation count times `yaml_nodes`.

The working record and the written header are checked against the same limits as a read
record: a working record that the operations push over a limit is refused with the `LIMIT.*`
diagnostic alone (no `MIGRATE.source-invalid`), status `refused`, exit 4. Every limit is an
engine option and can be raised when the engine is created (`raise_limits`; the CLI's
`--raise-limits`, M13.3).

**Two passes for files.** Pass 1 reads the whole input once: it frames the header, reads and
selects the source record, decides the working record and the new header (with the placeholder
checksum), and feeds the covered bytes to two hashers: the old coverage (to verify the stated
checksum) and the new (`lead + new header + body`). At the end of pass 1 the status is decided
(M3.1). Only `migrated` has a pass 2, which writes `lead + new header (with the new checksum) +
body` from a second read of the input, and checks that a keyed digest and the length of the
stripped stream equal pass 1's (else `refused`, `MIGRATE.input-changed`), as `combine_path`
does. Pass 2 also compares a keyed digest and the length of the **whole** input, header
lines included, with pass 1's: a change to the complete logical input, a header-only change
too, is `MIGRATE.input-changed` (T054a item 28, decided 2026-12-23: detection was preferred to
first-pass snapshot semantics). The digest is of the **raw bytes as fed**, before any
decompression, so pass 2 must feed the same bytes: the same records under a different
compression (or a different gzip level or BGZF blocking) are `MIGRATE.input-changed` too. The
cost is one keyed SipHash-1-3 pass over the raw bytes in each pass. Measured on 2026-12-23
(x86-64, `rustc -C opt-level=3`, 256 MiB in 64 KiB and 1 MiB writes), SipHash ran at about
4.7 GiB/s (about 0.21 s per GiB) and SHA-512/256, the checksum digest, at about 0.55 GiB/s
(about 1.8 s per GiB). Pass 1 already runs two checksum hashers over plain input and pass 2
runs at least one (the output check, M10.1) plus the stripped-stream digest, so the added
digest is estimated at about 6% of pass 1 and at most about 10% of pass 2 for plain input. For
gzip or BGZF input the digest sees the compressed bytes and inflating them dominates, so it is
negligible. A whole migrate pass was not timed (that needs a release build of the crate); the
percentages are estimates from these two measurements.
`migrate_bytes` runs both passes over the buffer; `check_only` runs pass 1 only.

**Output commitment** (T054a item 27, decided 2026-12-23; for P12). A file's output streams
during pass 2 and stays provisional until `finish` succeeds: when `finish` returns `refused`
(`MIGRATE.input-changed`) or an error, a consumer must discard what it received. Named
destinations are written through a temporary file and an atomic rename where the platform
supports it (`AtomicOutput`, M10.6). A metadata output is emitted whole by `finish`, after the
second read's digest matches, so the stream's output budget does not apply to it; it is
accounted separately, by `metadata_bytes`. The Wasm stream binding (P12) must document both.

**Body bytes among the header lines.** Ordinary comment and blank lines before or between the
header lines are body bytes (R10 allows the mix). The new hasher needs them after the new
header, and the new header is known only when the header block ends. So pass 1 buffers them.
The lead and the lines before or among the header lines count with the header lines against
`header_bytes` (per file; not a separate budget). Past that, the input is refused with
`LIMIT.header-bytes` (exit 4), unless the limit was raised. This is a hard resource limit,
decided right after the precondition (M3.1 step 3): it refuses whatever comes later (an
unchanged or already-current record, an operation that would be a step-5 usage error, needs),
unlike the written-header limit (M3.1 steps 7-8), and the result carries the checksum, source
and target fields as any other (T054a item 21). What comes earlier wins: a step-2 usage error
(`no-target`, `reserved-pointer`) at any size of the held lines, and an M4 refusal (a tampered
file stays `MIGRATE.checksum-mismatch`, exit 1; a note for David in tasks.md T054a). Lines after the last header line
(payload, GFF3 directives) are streamed, not held, and do not count. While the header block is
open migrate cannot know which lines come after the last header line, so once the held lines
pass the budget it decides from the header lines read so far and stops holding; a header line
after that is refused with `LIMIT.header-bytes`. No spool and no new budget is needed without
evidence (T054a item 22, decided 2026-12-23). There is no third pass, and the stream form keeps
two feeds.

**Wasm and the bindings never trap on input.** As for every engine operation since Wasm
interface 0.10: every allocation that scales with the input or the result is fallible; running
out is `MigrateError::OutOfMemory` (C `FH_E_RANGE`, Python `MemoryError`, Wasm `FH_E_RANGE`),
never an abort, and the instance stays usable; result documents over the host's cap are refused
by the host before allocation (`FhCore.MAX_RESULT_JSON_BYTES`). The only traps left are those the
Wasm contract already documents (the allocator's emergency block spent with under about 1 KiB
free). `needs[]` and `diagnostics[]` are bounded by the record's node count. `changes[]` is
bounded by the node count plus the operation count plus the comments, and comments are bounded
by `header_lines` and `header_bytes` (or `metadata_bytes`). So the document is bounded by the
limits above.

## M13 API

### M13.1 Rust (`fair-bioheaders-tools`, new module `migrate.rs`)

`check_paths` and `AtomicOutput` below follow
[host-file-safety.md](../../021-shared-binding-layer/contracts/host-file-safety.md) (specs/021), which
states the file rules for every host.

```rust
/// Options of one migration.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct MigrateOptions {
    pub operations: Vec<PatchOperation>,
    pub edits: Vec<Edit>,
    pub ledger: Vec<LedgerSource>,
    pub check_only: bool,
    pub label: Option<String>,
}

impl MigrateOptions {
    /// Parse the bindings' options document (M2). Errors are usage errors.
    pub fn from_json(engine: &Engine, json: &[u8]) -> Result<MigrateOptions, MigrateError>;
}

#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum PatchOperation {
    Add { path: Pointer, value: Value },
    Replace { path: Pointer, value: Value },
    Remove { path: Pointer },
    Test { path: Pointer, value: Value },
}

/// The CLI's `--set`/`--set-json`/`--remove` (M6.3).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub enum Edit {
    Set { path: Pointer, value: Value },
    Remove { path: Pointer },
}

/// Parse an RFC 6902 document (subset, M6.1).
pub fn parse_patch(engine: &Engine, json: &[u8]) -> Result<Vec<PatchOperation>, MigrateError>;

#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct Ledger { /* entries keyed by the exact `old` string */ }
impl Ledger {
    /// Read and merge the `ledger` option's items (M2, M8.1); messages name `source` and line.
    pub fn from_sources(sources: &[LedgerSource]) -> Result<Ledger, MigrateError>;
    /// Read one ledger file; `source` names it in conflict messages.
    pub fn from_json(json: &[u8], source: &str) -> Result<Ledger, MigrateError>;
    /// Merge another ledger (M8.1); Err(ledger-conflict) names both entries.
    pub fn merge(&mut self, other: Ledger) -> Result<(), MigrateError>;
    /// Add an entry (M8.1 rules).
    pub fn insert(&mut self, entry: LedgerEntry) -> Result<(), MigrateError>;
    /// The `snake_case` ledger document (M8), on every surface.
    pub fn to_json(&self) -> String;
}

/// One ledger file: its name for messages, and its text.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct LedgerSource { pub source: String, pub document: String }

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct LedgerEntry { pub file: Option<String>, pub header_type: String, pub old: String, pub new: String }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum MigrateStatus { Migrated, Unchanged, NeedsInput, Refused }

/// The result (M9). `output` is `Some` only for `Migrated` from `migrate_bytes` without `check_only`.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Migration {
    pub status: MigrateStatus,
    pub output: Option<Vec<u8>>,
    pub source: Option<Selection>,
    pub target: Option<Target>,
    pub checksum_before: Option<String>,
    pub checksum_verified: bool,
    pub checksum_after: Option<String>,
    pub changes: Vec<Change>,
    pub needs: Vec<Need>,
    pub source_warnings: Vec<Diagnostic>,
    pub warnings: Vec<Diagnostic>,
    pub diagnostics: Vec<Diagnostic>,
    pub ledger_entry: Option<LedgerEntry>,
    pub output_bytes: u64,
}
impl Migration {
    /// The M9 document, `snake_case` (the file form).
    pub fn to_json(&self, engine: &Engine) -> String;
}

/// The named paths of one call (M1).
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct MigratePaths {
    /// Always a path. Standard input is spooled by the host to a temporary file first.
    pub input: PathBuf,
    /// `None` only with `check_only`. Standard output is not a path: the host uses
    /// `migrate_stream` for it (M13.3).
    pub output: Option<PathBuf>,
    /// The next three are for the same-file check only. The engine never opens them; the
    /// host reads and writes them.
    pub report: Option<PathBuf>,
    pub ledgers: Vec<PathBuf>,
    pub patch: Option<PathBuf>,
}

/// Refuse named paths that are the same file (`same-file`), and ledger or report targets that
/// are not regular files or new paths (`bad-options`). Hosts call this before anything else
/// and again before each later commit; `migrate_path` calls it too.
pub fn check_paths(paths: &MigratePaths) -> Result<(), MigrateError>;

/// A file written beside its target and renamed into place (M10.6).
pub struct AtomicOutput { /* temporary path, file, resolved target */ }
impl AtomicOutput {
    pub fn create(target: &Path) -> Result<AtomicOutput, MigrateError>;
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<(), MigrateError>;
    pub fn commit(self) -> Result<(), MigrateError>;
    // Drop without commit deletes the temporary file.
}

/// A `migrate_path` result. For `Migrated` the output is written and synced to a temporary
/// file beside the target, not yet renamed.
#[non_exhaustive]
pub struct PathMigration { pub migration: Migration, /* the pending AtomicOutput */ }
impl PathMigration {
    /// Checks the output target again first: a target that has become the input (a symbolic
    /// link swapped in) is the usage error `same-file`, and nothing is renamed.
    pub fn commit(self) -> Result<Migration, MigrateError>;
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum MigrateError {
    /// M6.5; exit 2. Each variant is `#[non_exhaustive]`; `context` is opaque and holds
    /// what the call had read (the M9.2 document's `source`, `container`, `compression`).
    Usage { code: UsageCode, pointer: Option<String>, message: String, context: ErrorContext },
    /// M12; never an abort; exit 1.
    OutOfMemory { message: String, context: ErrorContext },
    /// I/O, state, internal; exit 1. (An engine invalid argument, such as an
    /// input that is not a regular file, is `bad-options`; exit 2.)
    Engine { error: EngineError, context: ErrorContext },
}
impl MigrateError {
    /// The M9.2 error document.
    pub fn to_json(&self, engine: &Engine) -> String;
}

impl Engine {
    pub fn migrate_bytes(&self, container: Container, input: &[u8], options: &MigrateOptions)
        -> Result<Migration, MigrateError>;
    /// Two passes over `paths.input`; writes `paths.output` unless `check_only`.
    pub fn migrate_path(&self, container: Container, paths: &MigratePaths,
        options: &MigrateOptions) -> Result<PathMigration, MigrateError>;
    /// The push form (M12): `hash` × n, `end_hash`, then (when `Write`) `write` × n, `finish`.
    pub fn migrate_stream(&self, container: Container, options: MigrateOptions)
        -> Result<MigrateStream, MigrateError>;
}

#[non_exhaustive]
pub enum MigratePhase {
    /// Feed the input again to `write`; `output_bytes` is the output's size.
    #[non_exhaustive]
    Write { output_bytes: u64 },
    /// Every other result (boxed: a `Migration` is large).
    Done(Box<Migration>),
}

impl MigrateStream {
    /// At any point; it applies from the next `write`.
    pub fn with_output_budget(self, bytes: usize) -> MigrateStream;
    /// First feed of the whole input. Returns the M3.1 step-2 usage errors (`no-target`,
    /// `reserved-pointer`) as soon as the header block has ended, before the payload is read.
    pub fn hash(&mut self, chunk: &[u8]) -> Result<(), MigrateError>;
    /// `Write` when the status is `Migrated` and not `check_only`; otherwise `Done`.
    pub fn end_hash(&mut self) -> Result<MigratePhase, MigrateError>;
    /// Second feed of the whole input.
    pub fn write(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<usize, MigrateError>;
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<Migration, MigrateError>;
}
```

**`check_paths`.** First, each path's final component is resolved when it is a symbolic link,
even a dangling one: a dangling link names the file that writing would create. Then it compares
every pair of named paths that are given:

- Two paths that exist are the same file when their file identities are equal: device and inode
  on Unix (`stat`, after symbolic links are followed, so hard links and links are caught). On
  Windows it is the volume serial number and file index of `GetFileInformationByHandle`, read
  through the `same-file` crate with the file held open, so hard links and links are caught
  there too; a volume that gives distinct files one index (some network and cloud drives) makes
  them the same file, which is refused. On any other host, and for a Windows file that cannot be
  opened, the identity is the canonical path (`std::fs::canonicalize`).
  On a file system
  that folds case or normalisation itself (the macOS and Windows defaults), an existing file
  named in another case or form is the same file by identity.
- Two paths that do not exist yet are the same when their parent directories resolve to the same
  directory (by the same identity) and their final names are equal after folding, on every OS,
  case-sensitive or not: it is conservative and costs little (T054a item 8, decided 2026-12-23).
  **Folding, exactly**: the name is normalised to NFC, upper-cased (`str::to_uppercase`, full
  Unicode case mapping, so `ß` becomes `SS`), lower-cased (`str::to_lowercase`, which maps a
  final capital sigma to `ς`), and normalised to NFC again. This is not Unicode full case
  folding (`CaseFolding.txt`, which `std` lacks): it equates every pair that full case folding
  equates through upper case (`ß`/`SS`/`ss`, `σ`/`ς`/`Σ`, Kelvin sign and `k`), and may equate a
  few more; being conservative, an extra equality only refuses a pair of distinct new names. A
  name that is not valid Unicode (Unix bytes that are not UTF-8, unpaired surrogates on Windows)
  has each valid run folded as above and its invalid bytes or surrogates kept exactly, never
  replaced: `OUT\xff.fa` and `out\xff.fa` are one name, `out\xff.fa` and `out\xfe.fa` two.
- When a parent directory does not resolve, two paths whose strings are equal are the same.
- A path that exists and one that does not are different.

Any match is usage error `same-file`, naming both roles (`--report` and the input, say).

It also checks kinds. The ledger and report targets must be regular files or new paths. Anything
else (a directory, a FIFO, a device, a descriptor path) is `bad-options` (M3.1 step 1). The one
exception is `--report -`, which is standard output and not a path. A descriptor path
(`/dev/stdout`, `/dev/fd/N`, `/proc/self/fd/N`), also through a link or spelled otherwise
(`/dev//fd/N`, `/proc/PID/fd/N`, a linked or relative directory), is refused whatever is
behind it, a regular file too (specs/021 F15). The input's kind is checked before it is opened,
so a FIFO never blocks the call (specs/021 F11). The
CLI calls `check_paths` for every route: `migrate_path`, the stream form for compressed output,
and the `unchanged` copy. PyO3 exposes it as `fair_bioheaders_tools.migrate_check_paths`, the C
ABI as `fh_migrate_check_paths`.

After opening, the engine checks again with the open handles, for the input and the output's
temporary file only: it `fstat`s the opened input (Windows: `GetFileInformationByHandle`) and
compares it with the identity the check saw, and checks that the temporary file is in the
output's directory. A mismatch is `same-file`. The host runs the pairwise identity check again
right before each later commit: before the ledger is written, then before the report is
written. What stays racy: another process replacing a path between a check and the open or
rename that follows it.

**Platform tests** (T054a item 8): new names differing in case or normalisation are refused on
every OS (`same_files_are_refused`); existing files on a folding file system collide by identity
(`existing_files_on_a_folding_file_system_collide_by_identity`, which probes the host's file
system and asserts whichever rule applies); distinct non-UTF-8 names are different files
(`distinct_names_that_are_not_utf8_are_different_files`, Unix); a read-only target on Windows is
kept (`a_read_only_target_on_windows_is_kept`, `cfg(windows)`).

**`AtomicOutput` and `commit`.**

- `create` resolves symbolic links in `target`, then creates `.NAME.fhmigrate-XXXXXX` (NAME the
  target's file name, cut to at most 64 characters and 128 bytes, `XXXXXX` random) in the target's directory with exclusive create, and the
  target's permission bits when the target exists. If it cannot, it is an I/O error and nothing
  is touched.
- A write that fails may have written a part, so every later write and the `commit` are a state
  error and the target is left as it was (specs/021 F17).
- `commit` flushes and syncs the file, renames it over the target, and then syncs the directory
  on Unix where the platform allows it (not on Windows).
- A failure inside `commit` deletes the temporary file and leaves the target as it was.
- Dropping it (C: freeing, Python: leaving the `with` block, or `close()`, without `commit()`,
  also on a clean exit: commits are explicit) without `commit` deletes the temporary file
  (T054a item 30, proposed).
- `PathMigration::commit` on a result that is not `Migrated` does nothing and returns the
  migration: there is no output, so hosts may call it always. In Rust both `commit`s take
  `self`, so a second commit cannot compile. In PyO3 and the C ABI a second commit is an error
  (`RuntimeError`, `FH_E_STATE`) and changes nothing. In the C ABI, `fh_migrated_commit` on a
  result from `fh_engine_migrate_bytes` is `FH_E_STATE`, and so is `fh_atomic_output_write`
  after `fh_atomic_output_commit`.
- The PyO3 `migrate_path` result is a context manager: leaving the `with` block without
  `commit()` deletes the temporary file.
- Ownership: the new file belongs to the user running migrate, with the target's permission
  bits. The owner, group, ACLs and extended attributes of an existing target are not copied.
- A read-only target on Windows is preserved (T054a item 8): its read-only attribute is not
  cleared, so the rename over it fails as an I/O error and the target is left as it was.

`Change`, `Need`, `Target`, `UsageCode` and `MigratePhase` carry the M5, M7, M6.5 and M12
fields. All public enums and structs are `#[non_exhaustive]` from the start (STABILITY.md);
every call runs under `engine::guard` (panic containment) like `combine`.

**Public items** (T054a item 19, decided 2026-12-23: the module was hidden through P9; its
public surface is documented before it is relied on). This list is exhaustive and is the same as
the module's rustdoc ("Public surface"); anything else is crate-private, or `#[doc(hidden)]` and
not part of the API.

- `Engine::migrate_bytes`, `Engine::migrate_path`, `Engine::migrate_stream`.
- `MigrateOptions` (fields `operations`, `edits`, `ledger`, `check_only`, `label`;
  `from_json`), `PatchOperation`, `Edit`, `Pointer` (`parse`, `as_str`, `tokens`, `is_root`,
  `FromStr`, `Display`), `parse_patch`.
- `Ledger` (`from_sources`, `from_sources_with`, `from_json`, `from_json_with`, `merge`,
  `insert`, `lookup`, `entries`, `to_json`, `rewrite_json`), `LedgerEntry` (fields `file`,
  `header_type`, `old`, `new`; `new`, `is_identity`), `LedgerSource` (fields `source`,
  `document`; `new`).
- `Migration` (the fields listed above; `refused_by_limit`, `to_json`), `Target`, `Change`,
  `Need`, `Suggestion`, `SuggestedOperation` (all fields public), and the vocabularies
  `MigrateStatus`, `UsageCode`, `NeedReason`, `ChangeKind`, `OperationName` (`as_str`,
  `Display`).
- `PathMigration` (field `migration`; `commit`), `MigrateStream` (`with_output_budget`,
  `hash`, `end_hash`, `write`, `finish`), `MigratePhase` (`Write { output_bytes }`, `Done`).
- `MigratePaths` (fields `input`, `output`, `report`, `ledgers`, `patch`; `new`),
  `check_paths`, `AtomicOutput` (`create`, `write_all`, `commit`).
- `MigrateError` (`Usage`, `OutOfMemory`, `Engine`; `usage_code`, `engine_error`,
  `out_of_memory_message`, `to_json`; for bindings `bad_options`, `out_of_memory`,
  `out_of_memory_after`; `Display`, `std::error::Error` and
  `From<EngineError>`) and the opaque `ErrorContext`.

Not API (`#[doc(hidden)]`, public only for sibling crates and tests): `Migration::to_json_value`
and `MigrateError::to_json_value` (the C ABI's `camelCase` document) and `migrate::vocabularies`
(the registry snapshot). Crate-private since 2026-12-23: the `Migration` fields `container`,
`compression` and `operations_applied`, and the `Compression` vocabulary type (T054a item 9; the
document keys and the snapshot's `migrateCompression` are unchanged).

### M13.2 Bindings (P10 to P12; summarised, each binding's contract doc is normative)

Paths are OS bytes as pointer plus length, as in every C ABI path call
(`fh_verify_file(..., const uint8_t *path, size_t n, ...)`); a path list is three arguments
(`const uint8_t *const *paths, const size_t *lens, size_t count`), as
`fh_engine_fhgm_check_models` passes its predicates.

| Binding | Calls |
| --- | --- |
| C ABI 0.8 | `fh_engine_migrate_bytes(e, container, input, n, options_json, options_n, fh_migrated **out, fh_error **err)`. `fh_engine_migrate_file(e, container, in_path, in_n, out_path, out_n, report_path, report_n, ledger_paths, ledger_lens, ledger_count, patch_path, patch_n, options_json, options_n, fh_migrated **out, fh_error **err)`; `out_path` NULL (length 0) does not imply a check: the options must set `check_only`, as `migrate_path` requires (else `bad-options`). `options_json` NULL (length 0) is the defaults. `fh_migrated_status` (`FH_MIGRATE_MIGRATED`, `_UNCHANGED`, `_NEEDS_INPUT`, `_REFUSED`), `fh_migrated_refused_by_limit` (1, 0, -1 for an invalid handle; exit 4), `fh_migrated_output(const uint8_t **, size_t *)`, `fh_migrated_report_json` (`camelCase`), `fh_migrated_diagnostic_count(m, list)`, `fh_migrated_diag_text(m, list, i, field, ...)`, `fh_migrated_diag_int(m, list, i, field, ...)` with `list` one of `FH_MIGRATE_DIAGNOSTICS`, `_WARNINGS`, `_SOURCE_WARNINGS` (M9's three arrays), `fh_migrated_ledger_json(m, ledger_in, ledger_in_n, const uint8_t **, size_t *, fh_error **err)` (the `snake_case` ledger with this entry merged, through `Ledger::rewrite_json`: a ledger this engine cannot write back is `bad-ledger`; `FH_E_STATE` for a `check_only` result and for a migrated file result before a successful commit), `fh_migrated_commit(m, fh_error **err)`, `fh_migrated_free` (deletes an uncommitted temporary file). `fh_migrate_check_paths(e, <the file call's path arguments>, fh_error **err)`. `fh_atomic_output_create(e, target, target_n, fh_atomic_output **out, fh_error **err)`, `_write(a, data, n, fh_error **err)`, `_commit(a, fh_error **err)`, `_free(a)`; the engine argument of `fh_migrate_check_paths` and `fh_atomic_output_create` gives the error document its provenance. A failed call returns its `fh_rc` (`FH_E_INVALID_ARGUMENT` for a usage error, including `bad-options` for an unknown container or an unreadable path; `FH_E_IO`, `FH_E_RANGE` for out of memory, `FH_E_STATE` for host misuse of a handle's state, `FH_E_INTERNAL`) and sets `*err`; `fh_error_message` is the M9.2 document in `camelCase`, except for `FH_E_NULL_ARG`, `FH_E_INVALID_HANDLE`, `FH_E_STATE`, a panic in the C layer itself and an error whose document memory cannot be had for (its code is kept), which are plain text. The capi README's "Migrate (ABI 0.8)" is normative. |
| PyO3 | `Engine.migrate(data, container, operations=None, edits=None, ledger=None, check=False, label=None) -> MigrateResult` (a `dict`: the M9 document, `snake_case`, plus `output: bytes \| None`; its attribute `report_json` is the document's text exactly as the engine wrote it, the text to write for a report file, as dict numbers are `float` unless `exact_decimals`). `Engine.migrate_path(input, output=None, container="auto", report=None, ledgers=(), patch=None, *, operations=None, edits=None, ledger=None, check=False, label=None) -> PathMigration`: `.report` (the dict; `.commit()` returns the same object), `.report_json`, `.commit()`, `.ledger_merge(ledger_json=None, *, source="ledger")` (`RuntimeError` for a check and for a migrated result before a successful commit: the safe route for a file), `.close()`, a context manager that deletes an uncommitted output on any exit. `Engine.ledger_merge(ledger_json, entry, *, source="ledger") -> str` (`entry` is a report's `ledger_entry` or None; it cannot know whether the output is committed). `migrate_check_paths(input, output=None, report=None, ledgers=(), patch=None, *, engine=None)` and `AtomicOutput(target, *, engine=None)` (`.write()`, `.commit()`, `.close()`, a context manager; explicit commits); `engine` gives the error document its provenance, by default that of `Engine()`, a `family-1` engine with the default limits. `operations`, `edits` and `ledger` take Python lists/dicts or JSON text; `ledgers` are paths for the same-file check only, as in the C ABI. Errors: a usage error is `MigrateUsageError` (a `ValueError`, not an `EngineError`; `.code`, `.pointer`, `.document`), including `bad-options` for an unknown container, an empty or NUL path, a `str` path the file system encoding cannot represent, a lone surrogate in another string, or a non-finite number; a wrong Python type is `TypeError`; host misuse is `RuntimeError`; the rest as the C ABI. `check` is a `bool`. The binding README's "Migrate (ABI 0.8)" is normative (T054a items 30 to 36, proposed). |
| Wasm 0.12 | `fh_migrate_bytes(e, c, p, n, opts_p, opts_n)` (result document; data = output); `fh_migrate_stream_new(e, c, opts_p, opts_n)`, `fh_migrate_stream_hash(s, p, n)`, `fh_migrate_stream_hash_end(s)` (`{"progress": "write" \| "done"}`, with the document when done), `fh_migrate_stream_write(s, p, n)`, `fh_migrate_stream_finish(s)`; `fh_migrate_ledger_merge(e, ledger_p, ledger_n, entry_p, entry_n)` (data = the ledger). The host feeds the input twice: once to `hash`, once to `write`. Wasm has no path variant and no file system: path checks and atomic writes are the JS and Java hosts' (M10.6). JS `engine.migrate(...)`, `engine.migrateStream(...)`; Java `FhEngine.migrate(...)`. The hosts' path errors (JS `checkPaths`, `AtomicOutput`, `migrateFile`; Java `FhMigratePaths`, `FhAtomicOutput`, `migrateFile`: `same-file`, `bad-options`, an unreadable path) carry a code, a reason and a message but no M9.2 document, unlike the C ABI's (T054a item 42, proposed). A failure's `"document"` may be absent when memory runs out (also for a usage error built with memory nearly full); its `"reason"` is authoritative (T054a items 38, 45). |

### M13.3 CLI (`bioheaders migrate`, Tools-Python H1; JS and Java hosts mirror it)

```text
bioheaders migrate INPUT [-o OUT] [--check] [--type fasta|fhp-fasta|gfa|gff3|yaml|json]
                   [--set P=V]... [--set-json P=J]... [--remove P]... [--patch FILE]
                   [--ledger FILE]... [--ledger-read-only] [--report FILE]
                   [--raise-limits KIND=N]...
```

The help text says: "migrate never replaces INPUT. Write to a new file, check it, then move it
over the original."

- `INPUT` `-` is standard input; the CLI spools it to a private temporary file for the two
  passes, and passes that file's path as `input`. `--patch -` with `INPUT -` is a usage error (`bad-options`): both would read standard
  input.
- Without `-o` the output goes to standard output, through `migrate_stream` (standard output
  is not a path), and the report to standard error unless `--report FILE` is given. Standard output is not all-or-nothing (M10.6). `--report -` with
  the output on standard output is `bad-options`.
- **Paths.** The CLI builds `MigratePaths` from `INPUT`, `-o`, `--report`, every `--ledger` and
  `--patch`, and calls `check_paths` first (M13.1).
- **Output encoding** is chosen by the output name, for every status: `.gz` or `.bgz` gives BGZF
  (as `bioheaders combine`), anything else plain.
- **Writes.** A plain output goes through `migrate_path` and `commit`. A compressed one goes
  through `migrate_stream`: the CLI feeds the input twice and encodes the output chunks into an
  `AtomicOutput` for the target, then commits it. The `unchanged` copy also goes through
  `AtomicOutput`.
- **Order of effects:** output committed, then `check_paths` again and the ledger written
  (M8.3), then `check_paths` again and the report written (M9.3). A failure after the output
  commit exits 1 and names the committed output (M8.3).
- **Ledger.** `--ledger` may be given more than once. The CLI passes each file's name and text
  in the `ledger` option, and the engine merges them. Only the first is written, unless
  `--ledger-read-only` (M8.3). Ledgers must not be written by concurrent runs.
- **Limits.** `--raise-limits KIND=N` (repeatable) is passed to the engine's `raise_limits`
  option when the engine is created (the Wasm engine options document's `raise_limits`, the C
  ABI's `fh_options_raise_limit`). It lifts, for example, the `header_bytes` limit of M12.
- **Index files.** When `OUT.fai`, `OUT.gzi`, `INPUT.fai` or `INPUT.gzi` exists, the CLI prints
  a warning on standard error: an index next to the output describes another file, and an
  index of the input will be stale if the output is moved over the input. Rebuild them with
  `samtools faidx` or `bgzip -r`. The warning is the CLI's, not in the document.
- **Human summary** on standard error, unless the report document is going to standard error
  (then no summary): the status, each change on one line, each need with its `cli`
  alternatives. Values and comment text from the record are printed with control characters
  escaped (C0, DEL, C1, U+2028, U+2029 and the bidirectional controls, as `\xNN` or
  `\u{NNNN}`), so a record cannot move the cursor or hide text.

## M14 Test matrix

### M14.1 Unit (P8, `migrate.rs`)

| Area | Cases |
| --- | --- |
| JSON Patch | RFC 6902 appendix A cases for `add`/`remove`/`replace`/`test` (A.1–A.8, A.10, A.13–A.16 where they use these ops); `move`/`copy` refused; `-` append; `~0`/`~1`; root pointer refused; atomic failure (second op fails ⇒ record untouched); `test` number equality `1` vs `1.0`; duplicate keys in a value refused; index `01` and an index over `usize` ⇒ `pointer-not-found`; operations over `yaml_nodes` in number ⇒ `bad-options` |
| Reserved pointers | `/schemaVersion`, `/schemaVersion/x`, `/checksum` (file) refused; `/checksum` (metadata) allowed; `/schema` allowed |
| Edits | `set` on a resolving pointer ⇒ `replace`; absent member ⇒ `add`; `set` on a missing array index ⇒ `pointer-not-found`, never an insert; `remove /genomeSynonym/1` and `/genomeSynonym/3` on `[a, " ", b, " ", c]` in either order ⇒ `[a, b, c]`; `remove` on an absent pointer ⇒ `pointer-not-found`; `bad-options` for two edits on one pointer, `set /taxon` with `set /taxon/uri`, `set /a/1` with `remove /a`, `remove /a` with `remove /a/1`; two `set /a/-` allowed; `--set /x=a=b` ⇒ value `a=b` |
| New members | a root member the caller adds is written before `checksum`; a nested one goes last |
| A1 | raw-main FHR and FAIR-bioHeaders repository names, raw tag URL, w3id with and without trailing slash, FHP/FHGFF3 citations; V5 value untouched + `schema-not-fair-bioheaders`; alternative (a) offered for `https://example.org/my-profile.json`, not for `my-profile`; caller `replace /schema` then migrates |
| A2 | always the quoted string; `"2.1"` → `'3.0'` written |
| A3 | `taxonomy:09606` → `9606`; `taxonomy:0`/`000` → need `taxon-uri-form`; caller-supplied `http://identifiers.org/...` not rewritten → need `taxon-uri-form`; other forms untouched |
| A4, A4' / ledger | exact match; value equal to `new` untouched, no warning; identity entry ⇒ no change, no warning; `BBBB…BBB=` with an entry for `BBBB…BBA=` ⇒ `parent-checksum-recoded` and the warning; the same with an identity entry ⇒ written canonically; unmatched canonical ⇒ `MIGRATE.parent-unmapped`; `bad-ledger` on non-canonical `old` |
| Ledger merge | identical entries with different `file` ⇒ one; `X → X` then `X → Y` ⇒ `X → Y`, no conflict, in either order; two non-identity entries with different `new` ⇒ `ledger-conflict` whose message names the file, both lines and both `file` labels; the same across two `--ledger` files, with the line numbers from the engine; `to_json` is `snake_case`; the first ledger is rewritten with its own entries plus the new one, not the entries of later ledgers |
| M4.1 | migratable source whose only errors are non-canonical parent checksums ⇒ `needs-input`, `parent-checksum-non-canonical` with the canonical `value`; applying it ⇒ `migrated`; the same plus another error ⇒ `refused`, every R4 diagnostic listed; an already-current source with a non-canonical parent ⇒ `refused`; URL-safe alphabet, missing padding, 43 characters ⇒ `refused`; non-canonical root, file ⇒ `MIGRATE.checksum-mismatch` with R4 and R3; non-canonical root, metadata ⇒ `MIGRATE.source-invalid` |
| Summary code | Schema and Checksum both failing ⇒ `MIGRATE.checksum-mismatch`, all diagnostics listed |
| Already current | no-op `set`, `replace` and `test` ⇒ `unchanged`; an append, an insert or a `remove` ⇒ `already-current`; `1` replaced by `1.0` ⇒ `already-current`; reordered members ⇒ `already-current`; ledger `old` match ⇒ `migrated` with only `parent-checksum`, `header-rewritten`, `checksum`; identity entry returned for `unchanged`; no `parent-unmapped` |
| Needs mapping | one fixture per M7.1 row; exact pointer, reason, `code`, suggestion ops, flags and `default`; ordering, highest index first within an array; the defaults of all needs apply as one RFC 6902 document in listed order; two needs at one pointer ⇒ one default; a need under a removed pointer ⇒ no default; dedupe (`format` + `pattern`, `minLength` + class on `''`); `identifier: ["doi:a\rb"]` ⇒ `value-form`, not `blank-item`; a bad author `uri` ⇒ `link-form` and a `nameType` mismatch ⇒ `author-id-name-type`, told apart by schema path |
| `anyOf` | FHR `assemblySoftware: [{name: hifiasm}, {name: " "}]` ⇒ one need `blank-value` at `/assemblySoftware/1/name`, and its default keeps `hifiasm`; a blank `commandLineOption` item ⇒ `blank-item` at its own pointer; `uri: javascript:void(0)` ⇒ `link-form` at `/assemblySoftware/0/uri`; legacy string `" "` ⇒ `blank-value` at `/assemblySoftware`; an object (no branch type) ⇒ `schema-error`; pointers equal the engine's descended `anyOf` diagnostic (#361) |
| Numbers | M5.2: a 20-digit decimal ⇒ need with the written value; integers of 5,000 digits pass exactly |
| Values not trimmed | `" a "` kept; `"   "` ⇒ `blank-value`, not removed; U+FEFF-only ⇒ blank (shared `is_schema_space`); U+200B-only ⇒ non-blank (as the schema) |
| FHGM | a non-carrier FHGFF3 with `--set-json /x-fhgm-models=…` ⇒ `refused`, `MIGRATE.fhgm-carrier` |

### M14.2 Files and streams (P9)

| Area | Cases |
| --- | --- |
| R11 | the C-V100 vector `fasta-schema-raw-main-version-2-1-raw-record-markers` migrates with one `marker-escaped` entry (`/documentation`, `count: 2`) and the output has no raw `>`/`@` on any `;~` line; a folded `>-` documentation value (the shape of `fasta-fhr3-folded-scalar-indicator`, but stating `2.1`) ⇒ `block-scalar-requoted`, value identical; a literal `\|` value `"line1\nline2\n"` ⇒ the exact five lines pinned in M5.1; a `;~# QC by @alice` comment and a trailing comment ⇒ `comment-removed` ×2 and the warning; an ordinary `;` line with `>` before the header (shape of `fasta-fhr3-comment-record-markers`) kept byte for byte, after the new header; GFA/GFF3 values with `>` not escaped |
| Metadata | YAML with a comment, a block scalar and a BOM ⇒ `comment-removed`, `block-scalar-requoted`, `bom-removed`, `document-rewritten`; JSON with odd spacing ⇒ `document-rewritten` only |
| Checksum | stated checksum wrong in header ⇒ refused `MIGRATE.checksum-mismatch`; payload byte flipped ⇒ refused; header value changed without restamp ⇒ refused; two checksum lines (R2) ⇒ refused; never `migrated` for any of them under any options |
| Compression | gzip and BGZF input ⇒ plain engine output, same `strip`; truncated gzip ⇒ refused (R1 code) |
| GFF3 | `##gff-version` line kept first; FHGFF3 with `x-fhgm-models` ⇒ refused `MIGRATE.fhgm-carrier` |
| Unchanged | FHR 3.0, FHP 2.0, FHGFF3 2.0, FHT 1.0 inputs ⇒ `unchanged`, no output, identity ledger entry; with a no-op `--set` ⇒ `unchanged`; with a changing op or an append ⇒ `already-current`; an FHT child with a ledger entry for its parent ⇒ `migrated` (M3.3) |
| Refused sources | FHR 1 (V6 and v0.3.x citations) ⇒ `unsupported-source`; FHT draft (V7) ⇒ `unsupported-source`; v1.0.0 URL stating `"2.1"` ⇒ `source-invalid` |
| Path variant | output only after `commit`; dropped without `commit` ⇒ no output and no `.NAME.fhmigrate-*` file; `commit` on `needs-input` ⇒ nothing; second commit (PyO3, C) ⇒ error, nothing changed; a rename failure (test hook) ⇒ temporary file deleted, target unchanged; **read-only directory** (mode 0555) with `-o` over an existing file ⇒ I/O error, exit 1, output bytes unchanged; `-o` a symbolic link ⇒ its target replaced, the link kept; non-regular output ⇒ `bad-options`; input changed between passes ⇒ `MIGRATE.input-changed` (test hook as in `combine_path`) |
| `check_paths` | output equal to input; a hard link to the input; a symbolic link to the input; `--report in.fa`; `--ledger in.fa`; `--patch` equal to `--ledger`; `-o new.fa --report ./new.fa` (neither exists); `-o dirlink/new.fa --report dir/new.fa` with `dirlink` a link to `dir` ⇒ all `same-file`, naming both roles; the stream and `unchanged` routes call it too; Windows: the same set using the volume serial number and file index; `-o New.fa --report new.fa` (neither exists) ⇒ `same-file` on every OS; `--report` a dangling symbolic link to the output ⇒ `same-file`; `--report` or `--ledger` a directory or FIFO ⇒ `bad-options`; `--report -` allowed |
| Report file | exit 2 for `same-file`, `bad-options`, `pointer-not-found` and `ledger-conflict` ⇒ an existing `--report FILE` unchanged and the document on standard error; exit 0, 1, 3, 4 ⇒ written, after the output and the ledger; a report or ledger write failing after the output commit (test hook) ⇒ exit 1 naming the committed output, and a rerun repairs it; no document at all ⇒ `FILE` replaced by an empty file; `--check` report carries the would-be `ledger_entry` |
| Stream | chunk sizes 1, 7, 64 KiB, whole; output budget 1 byte and 64 KiB; same bytes and document as `migrate_bytes` |
| Limits / OOM | header at `header_bytes` after migration growth (escapes add 3 bytes each) ⇒ `LIMIT.header-bytes`, refused, exit 4; comment lines among the header lines over `header_bytes` ⇒ `LIMIT.header-bytes`, exit 4, and `migrated` with `--raise-limits header_bytes=…`; fault injection of the output allocation ⇒ `OutOfMemory` after (not before) a refusal the input already decides; a skipped schema check ⇒ `OutOfMemory`, never `migrated` |
| Ledger (CLI) | entry written after the output rename; a stop between the rename and the ledger write (test hook) ⇒ no entry, and rerunning writes the same entry; a parent rerun with different `--set` ⇒ `ledger-conflict`, exit 2, nothing written; the same with `--check` ⇒ exit 2; two `--ledger` files read and merged, only the first written; parallel jobs with one ledger each, then a child reading all of them ⇒ relinked |
| CLI | exit codes 0 to 4, with and without `--check`; output encoding by name for `migrated` and `unchanged`; `--patch -` with `INPUT -` ⇒ exit 2; `--report -` with standard output ⇒ exit 2; `--raise-limits` passed through; `.fai`/`.gzi` beside the input or the output ⇒ warning; a value with `\x1b[2J` printed escaped in the summary |
| Determinism | same input twice ⇒ identical bytes and document; ledger entry identical |
| Fuzz | new `fuzz/fuzz_targets/migrate.rs`: arbitrary bytes and arbitrary patch JSON never panic, never `migrated` unless the output verifies and `strip` matches |

### M14.3 Conformance-vector sweep (SC-003; `tests/migrate_corpus.rs`)

Over the pinned corpora C-FROZEN (v0.6.0), C-SOURCE (`34bbe21a`) and C-V100 (#331 at
`6c89838`), every vector whose format is `fasta`, `fhp-fasta`, `gfa` or `fhgff3`:

- **valid vector, migratable source contract** (FHR 2.x, FHP 1.x, FHGFF3 1.x, by any rule
  including V8): the status is `migrated` or `needs-input`.
  - `migrated`: M10.1 (verifies under v1.0.0, target selected), M10.2 (payload), M10.3
    (`migrate(output)` is `unchanged`), M10.5 (every record difference listed), and the
    checksum in the document equals the output's verified checksum.
  - `needs-input`: at least one need; every need's pointer resolves in the working record (or
    its parent does, for an `add`); the pointers, reasons and codes equal a committed golden
    file `tests/data/migrate/sweep.json` (vector id → status, sorted `(pointer, reason)` list,
    change kinds), so any change in what migrate decides is a reviewed diff.
  - Then the sweep supplies values. It takes the default of every need that has one, in the
    listed order, and fills each `value_hint` with a fixed test value. The test values are keyed
    on the need's **reason and instance pointer**, the public `Need`'s fields, in
    `tests/data/migrate/sweep-values.json` (T054a item 23, decided 2026-12-23: the public `Need`
    is unchanged; the schema-path-aware classification of M7.1 stays internal). Where fields
    with one reason need different replacements, the entry is keyed by pointer pattern (`*`
    matches an array index), and an author `uri` by the author's `nameType`: for example a
    `link-form` at an author `uri` gets `https://orcid.org/0000-0002-1825-0097` (Personal) or
    `https://ror.org/03yrm5c26` (Organizational), and any other link `https://example.org/`
    (a taxon URI's need is `taxon-uri-form`, never `link-form`, so it has no `link-form` key);
    the `taxon-uri-*` reasons get the taxonomy URL; an author list `{"name": "Test author"}`; a
    non-blank string `"Test value"`; an `identifier` item `"test:1"`. A mechanical default is used as given; for
    `number-not-representable` that is the suggested written value. It applies them as one
    RFC 6902 patch (M7: jointly applicable over defaults) and reruns. A need left without a
    default only because another default covers its pointer is checked again in the next
    round; at most three rounds. The sweep **fails, naming the vector id**, when a need has no
    default and nothing covers it, when a need's reason and pointer have no test value, or when
    a supplied value leaves its need (the same pointer and reason) in the next round. Otherwise the status must end `migrated`, with the invariants
    above. The corpus reaches only `link-form` at `/relatedLink/*` (every source contract fixes
    an author `uri` to an ORCID iD), so the author keys are tested on a synthetic record whose
    first operations write the failing values; the sweep's values then clear every need
    (`the_pointer_keyed_sweep_values_clear_real_needs`).
- **C-FROZEN vectors with a non-canonical parent checksum** (such as `fhp-fasta-lf` and
  `fhp-fasta-crlf`, citing `BBBB…BBB=`): `needs-input`, with `parent-checksum-non-canonical`
  needs only (M4.1). The value step above applies the canonical encodings and they then
  migrate. `tests/conformance.rs` treats these vectors as superseded through the C-HIST
  crosswalk; the sweep marks them by this rule, not by that crosswalk.
- **valid vector, already at the target major or FHT**: `unchanged`.
- **valid vector, FHR 1 or draft**: `refused`, `MIGRATE.unsupported-source`.
- **invalid vector**: `refused` (`MIGRATE.source-invalid` or `MIGRATE.checksum-mismatch`, or
  `unsupported-source`, or a `LIMIT.*` code), never `migrated` or `needs-input` (no laundering).
  The M4.1 exception does not apply to an invalid vector, because each has another error.
- **JSON-LD and microdata vectors**: outside this surface (the Rust `Container` has no variant
  for them; a binding refuses them as `unsupported-container`). They are counted separately as
  **excluded**, never as passes, and listed under `excluded` in the golden (T054a item 25,
  decided 2026-12-23).

Every vector is accounted for in the receipt (decided, excluded or failed), as the corpus
harness requires (a missing corpus fails, never skips). The sweep is this repository's
regression test of migrate over the existing vectors; it is not a migration conformance claim,
which needs dedicated C-V100 migration vectors (T054a item 11, spec-repository work, open).

**Ledger chain.** The corpus's canonical-parent vectors cite the placeholder
`AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=`, which no real parent hashes to. So the test
generates the whole chain: an FHR 2.1 parent, then an FHP and an FHGFF3 child built from the
shapes of `fhp-fasta-schema-canonical-raw-main-canonical-parent` and
`fhgff3-schema-raw-main-canonical-parent`, each stamped against the parent's real checksum. It
migrates the FHR with a ledger, then each child. Each child's `derivedFrom/0/checksum` is the
parent's new checksum, and `verify-links` with the migrated parent reports a match.

There is no FHT child of the FHR parent: FHT 1.0 fixes `derivedFrom[].headerType` to `FHT`, so
such a child is not contract-valid (T054a item 24, decided 2026-12-23; FHT 1.0 is preserved, and
broader genome parentage would need a separately reviewed revision). The FHT relationship is
tested as an FHT 1.0 parent and its FHT 1.0 child (`file_tests.rs`,
`a_ledger_round_trip_fhr_fhp_fhgff3_and_an_fht_pair`): both are already current, the parent is
`unchanged` with its identity entry, the child with that entry in the ledger is `unchanged`
with no parent warning, and `verify-links` matches the child to the parent. M3.3's relink of an
FHT record by a ledger match stays tested on its own (`a_ledger_match_relinks_a_current_child_and_fht`).

### M14.4 Parity (SC-004, P10 to P12)

`tests/shapes.rs` and the Wasm parity cases: for a parity set (one `migrated` FASTA with markers,
one `needs-input`, one `refused` checksum, one `unchanged`, one GFF3 with a ledger, one usage
error) native, PyO3, C ABI and Wasm (Node and Chicory) return byte-identical output and equal
documents **modulo key style** (M9: the C ABI document is compared after converting its keys to
`snake_case`), after removing `provenance` keys that name the binding. The ledger document is
byte-identical on every surface.

## M15 Worked examples

The checksums below are illustrative (abbreviated); the shapes are the contract.

### M15.1 Markers, a folded scalar and a comment (exit 0)

Input `genome.fhr.fa` (FHR 2.1 by raw-main, V8; valid with R11 and V8 warnings):

```text
;~schema: https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json
;~schemaVersion: '2.1'
;~genome: Synthetic genome
;~taxon:
;~  name: Homo sapiens
;~  uri: https://identifiers.org/taxonomy:09606
;~version: '1.0.0'
;~# curated by @alice
;~metadataAuthor:
;~- name: A. Person
;~assemblyAuthor:
;~- name: A. Person
;~dateCreated: '2026-12-20'
;~masking: not-masked
;~documentation: >-
;~  contigs > 1000 bp,
;~  contact someone@example.org
;~checksum: F7Y4…Y0c=
>Contig1
ACGT
```

`bioheaders migrate genome.fhr.fa -o genome.v3.fhr.fa --ledger ledger.json` writes:

```text
;~schema: https://w3id.org/fair-bioheaders/fhr/v1.0.0
;~schemaVersion: '3.0'
;~genome: Synthetic genome
;~taxon:
;~  name: Homo sapiens
;~  uri: https://identifiers.org/taxonomy:9606
;~version: 1.0.0
;~metadataAuthor:
;~- name: A. Person
;~assemblyAuthor:
;~- name: A. Person
;~dateCreated: '2026-12-20'
;~masking: not-masked
;~documentation: "contigs \x3E 1000 bp, contact someone\x40example.org"
;~checksum: kz1v…0Hg=
>Contig1
ACGT
```

Report `changes`: `schema`, `schemaVersion`, `taxon-uri` (`…:09606` → `…:9606`),
`marker-escaped` (`/documentation`, `count: 2`), `block-scalar-requoted` (`/documentation`,
`>-`), `comment-removed` (line 8, `# curated by @alice`), `header-rewritten`, `checksum`.
Warnings: `MIGRATE.comment-removed`. Source warnings: `V8.earlier-major`, `R11.record-marker`.
After the output is in place, the ledger gains `{file: "genome.fhr.fa", header_type: "FHR",
old: "F7Y4…Y0c=", new: "kz1v…0Hg="}`. (Whether `version` is written plain or quoted is the
writer's rule, the same as `combine`'s: `1.0.0` does not read as another type, so it is plain.
The value is the same string. The folded value has no line break, so it is one double-quoted
line.)

### M15.2 A missing `taxon.uri` (exit 3, then 0, then 2)

Input: an FHR 2.1 record whose `taxon` is `{name: Homo sapiens}` and whose `metadataAuthor` is
`[]`. `bioheaders migrate in.fa -o out.fa` writes nothing and exits 3:

```text
FHR: needs input (2): nothing was written
  /metadataAuthor  empty-author-list   --set-json /metadataAuthor/-='{"name":"<author name>"}'
  /taxon/uri       taxon-uri-missing   --set /taxon/uri=<taxon URL>
```

```console
$ bioheaders migrate in.fa -o out.fa \
    --set-json /metadataAuthor/-='{"name":"Genome Centre","nameType":"Organizational"}' \
    --set /taxon/uri=https://identifiers.org/taxonomy:9606
```

exits 0; `changes` begin with the two `operation` entries. Rerunning the same command with
`out.fa` as the input exits 2 with `already-current`: the append would add a second author, so
it is never a no-op (M3.3). Rerunning with only `--set
/taxon/uri=https://identifiers.org/taxonomy:9606` is `unchanged`, exit 0: that value is already
there.

### M15.3 Parent first, then the derived files (ledger)

```console
$ bioheaders migrate genome.fhr.fa -o v3/genome.fhr.fa --ledger ledger.json      # exit 0; ledger.json rewritten atomically with the entry
$ bioheaders migrate proteins.fhp.fa -o v3/proteins.fhp.fa --ledger ledger.json  # exit 0
$ bioheaders verify-links v3/proteins.fhp.fa v3/genome.fhr.fa                      # matched
$ bioheaders migrate base.fht.fa -o v3/base.fht.fa --ledger ledger.json          # exit 0, unchanged (FHT 1.0); identity entry
$ bioheaders migrate tracks.fht.fa -o v3/tracks.fht.fa --ledger ledger.json      # exit 0, unchanged; parent found in the ledger
$ bioheaders verify-links v3/tracks.fht.fa v3/base.fht.fa                          # matched
```

The FHP report lists `{"kind": "parent-checksum", "pointer": "/derivedFrom/0/checksum",
"from": "F7Y4…Y0c=", "to": "kz1v…0Hg="}`. Without `--ledger`, the FHP file still migrates
(exit 0) with `MIGRATE.parent-unmapped` at `/derivedFrom/0/checksum`, and `verify-links`
against the migrated genome reports `not matched`.

The FHT files are an FHT 1.0 parent (`base.fht.fa`) and its FHT 1.0 child (`tracks.fht.fa`),
whose `derivedFrom[0]` cites the parent with `headerType: FHT`. FHT 1.0 fixes
`derivedFrom[].headerType` to `FHT`, so an FHT file cannot cite the FHR genome (T054a item 24,
decided 2026-12-23). Both are already current, so both are `unchanged` (M3.3): the parent's
checksum does not change, its ledger entry is an identity entry, and the child, with that entry
in the ledger, has no parent warning. Without `--ledger` the child is `unchanged` too (an
already-current record gets no `MIGRATE.parent-unmapped`, M3.3). A relink (M3.3) happens only when a ledger maps the cited parent to
a new checksum.

In parallel, each genome job writes its own ledger, and each child reads them all:

```console
$ bioheaders migrate a.fhr.fa -o v3/a.fhr.fa --ledger ledger-a.json &
$ bioheaders migrate b.fhr.fa -o v3/b.fhr.fa --ledger ledger-b.json &
$ wait
$ bioheaders migrate p.fhp.fa -o v3/p.fhp.fa --ledger ledger-p.json --ledger ledger-a.json --ledger ledger-b.json
```

### M15.4 A tampered file (exit 1)

A one-byte change in the sequence of a valid FHR 2.1 file: status `refused`, diagnostics
`MIGRATE.checksum-mismatch` and `R3.checksum-mismatch`, nothing written, no ledger entry, even
with `--set` options and even when the record also needs input (M3.1 step 3 comes first).

### M15.5 A non-FAIR-bioHeaders `schema` (exit 3)

FHR record with `schema: https://example.org/my-profile.json` (V5; FHR 2.1 valid with the V5
warning). Need `schema-not-fair-bioheaders` at `/schema`, two alternatives; the first is the
default:

```text
--set-json /relatedLink/-='"https://example.org/my-profile.json"' --set /schema=https://w3id.org/fair-bioheaders/fhr/v1.0.0
--set /schema=https://w3id.org/fair-bioheaders/fhr/v1.0.0
```

(The first uses `add /relatedLink` with a one-item array when the record has no `relatedLink`.
The second is lossy. With `schema: my-profile`, which is not a valid link, only the second is
offered.)

### M15.6 Metadata YAML (exit 0, checksum kept)

`bioheaders migrate genome.fhr.yaml -o genome.v3.fhr.yaml`: the YAML is rewritten by the YAML
writer with A1 to A3 (`document-rewritten`); `checksum` is kept with
`MIGRATE.checksum-not-recomputed`; no ledger entry. `bioheaders combine genome.v3.fhr.yaml
genome.fa` then stamps the 3.0 checksum.

## M16 Decisions (2026-12-21)

Taken under the maintainer's standing mandate on the first review of this contract (Adam may
still override):

1. Header YAML comments are dropped and each is reported (M5.1).
2. Every block scalar, literal `|` included, is rewritten by the one writer (M5.1).
3. An FHGFF3 record carrying `x-fhgm-models` is refused (`MIGRATE.fhgm-carrier`) until FHGM C1
   is decided on #330; the message says so and says to keep the carrier on FHGFF3 1.2 (M4).
4. A source citing v1.0.0 but stating an earlier version is refused (`MIGRATE.source-invalid`, M4).
5. Operations on an already-current record act as tests: no change ⇒ `unchanged`, any change ⇒
   usage error `already-current`, exit 2 (M3.3).
6. On `unchanged` the CLI copies the input to `-o` (M3.2; encoding by decision 21).
7. Metadata-only migration keeps `checksum` and warns `MIGRATE.checksum-not-recomputed` (M5 A6').
8. A decimal the writer would round is needs-input, `number-not-representable` (M5.2).
9. Revised by decision 24: file documents use `snake_case` and `report_version`; the in-memory
   result follows the surface.
10. Revised by decision 23: migrate uses exit codes 0 to 4.
11. No `http` → `https` taxon normalisation (unreachable from valid sources). The leading-zero
    fix stays: the FHR 2.x, FHP 1.x and FHGFF3 1.x taxon pattern `[0-9]+` admits leading zeros,
    so a valid source can hold one (M5 A3).

Taken on the first design review. Each is a default chosen 2026-12-21; the maintainers may
revisit it.

12. A migratable source whose only errors are non-canonical `derivedFrom[].checksum` values is
    needs-input (`parent-checksum-non-canonical`), not refused. A non-canonical root checksum
    stays refused, and `root-checksum-non-canonical` is deleted (M4.1). Refined by 39 and 40.
    (default chosen 2026-12-21, maintainers may revisit)
13. Migrate never writes non-atomically (M10.6). Its in-place part is superseded by 28.
    (default chosen 2026-12-21, maintainers may revisit)
14. Needs of one array are listed highest index first. CLI pointers resolve against the record
    as given; `set` never inserts; removals apply high to low (M6.3, M7). Joint application is
    narrowed to defaults by 35. (default chosen 2026-12-21, maintainers may revisit)
15. Needs under an `anyOf` come from the branch chosen by instance type, keyed on schema path,
    consistent with #361 (M7.1). (default chosen 2026-12-21, maintainers may revisit)
16. Comment and blank lines among the header lines are buffered up to `header_bytes`, then
    refused with `LIMIT.header-bytes`. No third pass (M12). The limit can be raised (36).
    (default chosen 2026-12-21, maintainers may revisit)
17. A ledger match relinks and restamps an already-current record, FHT included; an
    `unchanged` file returns an identity ledger entry (M3.3). (default chosen 2026-12-21,
    maintainers may revisit)
18. No-op operations on a current record mean structural equality, with key order and number
    kind; appends are never no-ops; `--remove` on an absent pointer is `pointer-not-found`
    (M3.3). (default chosen 2026-12-21, maintainers may revisit)
19. **Superseded by 29 and 30.** (Was: ledger written before the output rename, under a lock.)
20. **Superseded by 28 and 32.** (Was: an `in_place` option and the engine's same-file check.)
21. The output encoding follows the output name for every status (M13.3). Its in-place part is
    superseded by 28. (default chosen 2026-12-21, maintainers may revisit)
22. Suggestions are "mechanically applicable", with flags; the `relatedLink` alternative is
    offered only for a valid link (M7). `lossy` is redefined by 37. (default chosen 2026-12-21,
    maintainers may revisit)
23. A limit refusal exits 4 (FORMAT R13). I/O, out-of-memory and internal errors exit 1 with an
    error document (M9). Its report-file part is superseded by 33. (default chosen 2026-12-21,
    maintainers may revisit)
24. The ledger and the `--report` file document use `snake_case` keys and `report_version`,
    whichever host writes them. The in-memory result follows each surface: `camelCase` with
    `reportVersion` through the C ABI, `snake_case` with `report_version` through Wasm and
    PyO3. This follows Tools#364. The options document keeps the `snake_case` of the Wasm
    engine options (M2, M9). (default chosen 2026-12-21, maintainers may revisit)
25. The FHGM carrier check runs on the working record too; target validation names its layers;
    a schema check skipped for memory is `OutOfMemory` (M4, M10.1). (default chosen 2026-12-21,
    maintainers may revisit)
26. `MIGRATE.source-invalid` is on the Schema layer, as a summary that travels with the source's
    own diagnostics (M11.1). (default chosen 2026-12-21, maintainers may revisit)
27. A new root member goes before `checksum` (M5). (default chosen 2026-12-21, maintainers may
    revisit)

Taken on the second design review, to simplify the scope. Each is a default chosen 2026-12-21;
the maintainers may revisit it.

28. No in-place mode in 1.0: no `--in-place`, no `in_place` option, no in-place compression.
    Migrate always writes to another path or to standard output. The docs say: write to a new
    file, check it, then move it over the original. In-place can come later as an additive
    minor. Supersedes 20 and the in-place parts of 13 and 21. (default chosen 2026-12-21,
    maintainers may revisit)
29. The ledger is written after the output rename. The input always survives, so a stop before
    the ledger write is fixed by rerunning, and no entry names a missing output (M8.3).
    Supersedes 19. (default chosen 2026-12-21, maintainers may revisit)
30. No ledger locking. One ledger file must not be written by concurrent runs. For parallel
    runs, each job has its own ledger, and `--ledger` may be given more than once on read
    (M8.3). Supersedes 19. (default chosen 2026-12-21, maintainers may revisit)
31. An identity entry `X → X` is superseded by `X → Y`. Only two non-identity entries with
    different `new` conflict. The message names the ledger line to delete; `--check` predicts a
    conflict (M8.1). (default chosen 2026-12-21, maintainers may revisit)
32. `check_paths` compares every pair of input, output, report, ledger and patch paths: by
    file identity when they exist (dev/inode; Windows volume serial and file index), by
    resolved parent and name when they do not. Every route uses it, and it is exposed on every
    native surface. The engine checks again with `fstat` after opening (M13.1). Supersedes 20.
    (default chosen 2026-12-21, maintainers may revisit)
33. On any usage error the report document goes to standard error only; a report file is
    written only past option validation, and after the output and the ledger (M9.3).
    Supersedes the report-file part of 23. (default chosen 2026-12-21, maintainers may revisit)
34. The engine provides `AtomicOutput` for native hosts; for the Wasm-based JS and Java hosts
    M10.6 is a per-host invariant with named tests. `-o` symbolic links are followed and the
    target replaced (M10.6). (default chosen 2026-12-21, maintainers may revisit)
35. Edits are validated: duplicate pointers, a `set` overlapping another edit, and nested
    removals are `bad-options`. Each pointer has at most one default suggestion, and joint
    application is promised over defaults only (M6.3, M7). Narrows 14. (default chosen
    2026-12-21, maintainers may revisit)
36. `--raise-limits KIND=N` passes through to the engine's `raise_limits` (M13.3). (default
    chosen 2026-12-21, maintainers may revisit)
37. `lossy` means "drops information a reader could use": removing a blank value is not lossy;
    overwriting a non-blank value is (M7). Refines 22. (default chosen 2026-12-21, maintainers
    may revisit)
38. One summary code per refusal; when Schema and Checksum both fail it is
    `MIGRATE.checksum-mismatch` (M4). (default chosen 2026-12-21, maintainers may revisit)
39. The M4.1 exception applies to migratable sources only, and its decoder accepts non-zero
    unused bits. (default chosen 2026-12-21, maintainers may revisit)
40. A ledger match through the canonical re-encoding is its own change kind,
    `parent-checksum-recoded`, with the warning `MIGRATE.parent-checksum-recoded`; identity
    entries canonicalise too (M5 A4'). (default chosen 2026-12-21, maintainers may revisit)
41. The ledger is `snake_case` on every surface, written by the engine (`Ledger::to_json`,
    `fh_migrated_ledger_json`); results are equal across surfaces modulo key style (M9,
    M14.4). (default chosen 2026-12-21, maintainers may revisit)

Taken on the third design review. Each is a default chosen 2026-12-21; the maintainers may
revisit it.

42. `check_paths` compares new names after Unicode NFC normalisation and case folding, and
    refuses a match on every OS. It resolves a final-component symbolic link first, even a
    dangling one; unresolvable parents with equal strings are the same file. The host re-runs
    the pairwise check before the ledger commit and before the report commit (M13.1). Refines
    32. (default chosen 2026-12-21, maintainers may revisit)
43. Ledger and report targets must be regular files or new paths; anything else is
    `bad-options`, found by `check_paths`; `--report -` is standard output (M13.1). (default
    chosen 2026-12-21, maintainers may revisit)
44. The `ledger` option is an array of `{source, document}`; the engine merges them on every
    surface. Only the first `--ledger` is written, with its own entries plus the new one; later
    ledgers are read-only (M2, M8.3). (default chosen 2026-12-21, maintainers may revisit)
45. `MigratePaths.input` is always a path (standard input is spooled by the host);
    `output` is `None` only with `check_only`; standard output goes through `migrate_stream`;
    the report, ledger and patch paths are for the same-file check only; the `fstat` re-check
    covers the input and the output's temporary file (M13.1). (default chosen 2026-12-21,
    maintainers may revisit)
46. A ledger or report write that fails after the output commit exits 1, names the committed
    output, and is repaired by a rerun (M8.3). (default chosen 2026-12-21, maintainers may
    revisit)
47. A `LIMIT.*` code comes first in the summary order, so a limit outcome wins with exit 4 (M4).
    Refines 38. (default chosen 2026-12-21, maintainers may revisit)
48. The sweep keys test values on the schema path and fails, naming the vector id, when a need
    has no default or a test value does not clear it (M14.3). (default chosen 2026-12-21,
    maintainers may revisit)
49. Needs at one pointer are ordered by reason (M7). (default chosen 2026-12-21, maintainers may
    revisit)
50. The PyO3 `migrate_path` result is a context manager; `fh_migrated_commit` on a bytes result
    and a write after commit are `FH_E_STATE` (M13.1). (default chosen 2026-12-21, maintainers
    may revisit)
51. A `--check` run returns the would-be ledger entry in its document only (M8.3, M9.3).
    (default chosen 2026-12-21, maintainers may revisit)
52. When no report can be produced, `--report FILE` is replaced atomically with an empty file
    (M9.3). (default chosen 2026-12-21, maintainers may revisit)

### M16.1 Maintainer decisions on T054a (David Molik, 2026-12-23)

David accepted the P8 defaults with refinements (items 1 to 20) and decided the P9 items (21 to
28). They are contract decisions; review findings are kept apart from them (tasks.md T054a).
Where each is stated: (1) M4, M4.1; (2) M5.2; (3) M7.1; (4) M7.1; (5) M4.1, M7.1; (6) M3.3;
(7) M8, M12; (8) M13.1 `check_paths`, `AtomicOutput`; (9) M9, M13.1; (10) M9.2; (11) Status,
M14.3 (open: C-V100 migration vectors, spec repository); (12) M3.1 step 5; (13) M12; (14) M4;
(15) M4.1; (16) M3.3; (17) M7.1; (18) M7; (19) M13.1 "Public items"; (20) M6.3; (21) M3.1
steps 7 and 8, M12 (held lines); (22) M12; (23) M14.3; (24) M14.3, M15.3; (25) M14.3; (26)
M5.1; (27) M12; (28) M12. One question is open beside item 11: whether the options and patch
node limit keeps exactly 5 × `yaml_nodes` at a very small `yaml_nodes` (M12; tasks.md T054a).
Decision 48 above is superseded by item 23 (the sweep keys on reason and pointer).

## M17 Out of scope for P8/P9

- In-place migration (decision 28); an additive minor may add it later.
- Ledger locking (decision 30).
- Reading parents (`--parent OLD=NEW` sugar that builds a ledger) and directory migration in
  dependency order: host conveniences, later.
- JSON-LD and microdata writers.
- FHR 1 → 2 migration; FHGM migrations; FHGFF3 2.0 FHGM carriers (C1). (FHT records are only
  relinked, M3.3.)
- Keeping YAML comments or block scalar styles (M5.1; would need a byte-preserving YAML editor).
