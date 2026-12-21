# Contract: `migrate` (specs/020 P8, P9)

**Status**: design for review; nothing here is implemented. **Feature**: 020-spec-v1-support
(planning PR Tools#357: [spec.md](../spec.md) FR-014 to FR-018, SC-003, SC-004;
[research.md](../research.md) R-09, R-10; [plan.md](../plan.md) P8 to P12; [tasks.md](../tasks.md)
T050 to T063). **Specification**: FAIR-bioHeaders-Specification#331 at `6c89838` (schemas) /
`28d47cd` (`docs/SCHEMA-CHANGES-v1.0.md`, the migration note this operation automates).
**Tracking**: FAIR-bioHeaders-Specification#330 item 11.

`migrate` moves one FHR 2.x, FHP 1.x or FHGFF3 1.x record to FHR 3.0, FHP 2.0 or FHGFF3 2.0
(release v1.0.0). It changes only what it can decide from the record. Values only the producer
knows are supplied as explicit operations. It never invents, trims or silently drops metadata,
and it never writes a new checksum over bytes it could not verify.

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
| `ledger` | ledger document (M8) | none | old → new checksums of files already migrated |
| `check_only` | bool | `false` | dry run: decide the status and report, produce no output |
| `in_place` | bool | `false` | path variant only: the output replaces the input (M13.1) |
| `label` | string | none | written as `file` in the returned ledger entry; never opened or resolved |

`check_only` is the only way to ask for a check. `check_only` and `in_place` together are a
usage error (`bad-options`).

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
document (M9.2), so a report file never keeps a stale status.

### M3.1 Precedence

Decided in this order; the first that applies is the answer:

1. Options that are wrong on their own: malformed patch, edit or ledger JSON, an unsupported
   operation, the root pointer, `/schemaVersion`, a conflict inside the ledger, too many
   operations (M12), an options document over the limit, `check_only` with an output or with
   `in_place`, a missing output without `in_place` or `check_only`, two named paths that are the
   same file (M13.1). Usage error (2). The input is not opened.
2. Usage errors that need the container or the header type: `no-target` (the profile has no
   target for this header type) and `reserved-pointer` for `/checksum` on a file input (under
   `Auto` the container is known only after sniffing). Decided from the header, before the
   payload is read. Usage error (2).
3. The input does not read, does not select, or is invalid under its own contract (except the
   M4.1 exception); or (file input) its checksum does not verify; or the source contract is not
   migratable; or the source carries FHGM models: `refused` (1; 4 when a `LIMIT.*` diagnostic
   decided it). For a file input the whole input is read before this is decided (the checksum
   covers it).
4. The record is already current: M3.3 decides `unchanged` (0), `already-current` (2), or a
   relink that continues at step 5.
5. Operations or edits that do not apply to this record (a pointer that does not resolve, a
   failed `test`): usage error (2).
6. The working record carries FHGM models: `refused` (1), `MIGRATE.fhgm-carrier`.
7. The working record or the written header is over a limit: `refused` (4), with the `LIMIT.*`
   diagnostic alone.
8. The working record violates the target contract: `needs-input` (3).
9. The returned ledger entry conflicts with the ledger: usage error `ledger-conflict` (2).
   Decided at the end of pass 1, before anything is written (M8.2).
10. Otherwise `migrated` (0).

A memory failure (`OutOfMemory`, M12) never hides an answer from steps 1 to 8 that is already
decided from bytes read before it; it follows the same ordering rule as `combine` (spec 017 T087).

### M3.2 `unchanged` output

The engine returns no output bytes for `unchanged`. With `-o OUT` the CLI then writes the
input's content to `OUT`, so that a pipeline step always has a file. The encoding follows the
output name (M13.3): a byte copy when the input is already in that encoding, else decompressed
and re-encoded. The decompressed bytes are identical in every case. The write is atomic (M10.6).
With standard output the CLI writes the decompressed input. `--in-place` touches nothing.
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
  A `remove` of an existing value is never a no-op; on an absent pointer it is
  `pointer-not-found` (exit 2). No change: `unchanged` (0). Any change: usage error
  `already-current` (2). Migrate is not an editor; use `combine`.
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
| The checksum layer fails (R2, R3, R5) | `MIGRATE.checksum-mismatch` | 1 | the R3 (or R2/R5) diagnostic is returned with it. Never restamped. |
| A limit stops a layer (`LIMIT.*`) | the `LIMIT.*` code alone | 4 | `MIGRATE.source-invalid` is not added (as M12) |
| The source contract is FHR 1 (rule V6, or any selection of an FHR 1 contract) | `MIGRATE.unsupported-source` | 1 | FHR 1 → 2 is out of scope (plan decision 12) |
| An FHGFF3 source or working record carries FHGM models (`x-fhgm-models`) | `MIGRATE.fhgm-carrier` | 1 | no published FHGM contract covers an FHGFF3 2.0 carrier until C1 is decided on #330; the migration note says to keep carriers on FHGFF3 1.2. The working record is checked too, so an operation cannot add a carrier (M3.1 step 6). |
| Selection is V7 (a draft contract) | `MIGRATE.unsupported-source` | 1 | draft lanes are not migrated |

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
`derivedFrom[].checksum` is invalid under its own contract. Many older files are like this: 30
of the 87 valid file vectors of C-FROZEN (v0.6.0) carry one.

Exception: a source whose **only** errors are `R4.non-canonical-checksum` on
`derivedFrom[N].checksum` values goes on, and each such value becomes a need
(`parent-checksum-non-canonical`, M7), unless the ledger resolves it (M8). Migrate runs the R4
check over every `derivedFrom` checksum itself, because the engine's check stops at the first.
The exception holds only for a value that decodes to a 32-byte digest. Its canonical encoding
is the same digest, so re-encoding loses nothing. Any other value is refused as usual. A source
with any other error is refused, with every R4 diagnostic listed.

A non-canonical **root** `checksum` stays refused. For a file input it cannot verify: R3
compares exact strings (`engine.rs`, `computed == stated`), so it is `MIGRATE.checksum-mismatch`.
Restamping it would put a new checksum over bytes migrate could not verify. For a metadata input
migrate cannot recompute it (A6'), so it is `MIGRATE.source-invalid` and the message says to
write the canonical spelling by hand or to run `combine`. There is no
`root-checksum-non-canonical` need.

## M5 Automatic changes

Applied to the record after the caller's operations and edits (M6), in this order, each listed
in `changes[]` (M9) with its pointer, old and new value. Nothing else is changed.

| # | Kind (`changes[].kind`) | Applies when | Change |
| --- | --- | --- | --- |
| A1 | `schema` | the `schema` value is a FAIR-bioHeaders citation of the source's header type (raw-main of either repository name, a raw tag URL, a w3id URL; with or without the w3id trailing slash) | set to `https://w3id.org/fair-bioheaders/<fhr\|fhp\|fhgff3>/v1.0.0`. Any other FHR value (V5) is not changed: `needs` reason `schema-not-fair-bioheaders` (M7). |
| A2 | `schemaVersion` | always (migratable source) | set to the string `"3.0"` (FHR) or `"2.0"` (FHP, FHGFF3); written quoted (`'3.0'`) |
| A3 | `taxon-uri` | `/taxon/uri` is `https://identifiers.org/taxonomy:<digits>` with leading zeros, and the number is not all zeros | `https://identifiers.org/taxonomy:<digits without leading zeros>`. Reachable from valid sources: every FHR 2.x, FHP 1.x and FHGFF3 1.x contract has `^https://identifiers\.org/taxonomy:[0-9]+$`, which admits leading zeros; 3.0 requires `[1-9][0-9]*`. An all-zero number is not changed (`needs`, `taxon-uri-form`). No other taxon form is rewritten; in particular there is no `http` → `https` rule (no valid source can hold `http`, and a caller-supplied value is the caller's to fix: `taxon-uri-form`). |
| A4 | `parent-checksum` | a `/derivedFrom/N/checksum` equal, as an exact string, to a ledger entry's `old`, where `new` differs (M8); also on an already-current record (M3.3) | set to that entry's `new`. A non-canonical value (M4.1) is compared through its canonical re-encoding; then the change records `"non_canonical": true`. |
| A5 | `header-rewritten` | file input | the header is written by `serialize::header` for the container (M5.1) |
| A6 | `checksum` | file input | the root `checksum` is recomputed over the migrated file (the `combine` stamp path) |
| A6' | `checksum-kept` | metadata input | the root `checksum` is kept as is, with warning `MIGRATE.checksum-not-recomputed`: combining the migrated metadata with its sequence (`bioheaders combine`) stamps the new checksum |
| A7 | `document-rewritten` | metadata input | the document is written by `serialize::yaml` or `serialize::json` (M5.1) |

FHR has no `derivedFrom`; A4 applies to FHP, FHGFF3 and FHT records.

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
  `marker-escaped` with the pointer and the `count` of markers.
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
  with its 1-based header `line` and the comment `text`, and one warning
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
Integers are written exactly and never hit this.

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
- `/derivedFrom/N/checksum` is allowed; a value the caller sets is not replaced by the ledger
  unless it equals a ledger `old` (exact string, M8).

### M6.3 Engine form: `edits` (the CLI's options)

An array of `{"op": "set", "path", "value"}` and `{"op": "remove", "path"}`. Edits apply after
`operations`, to the record as `operations` left it (call it R0). They are atomic with
`operations`: if one fails, nothing applies.

- **`set`** edits apply first, in the order given, each against the running record. When the
  pointer resolves, `set` is a `replace`. When it does not, and its parent is an object, it is an
  `add` of that member. With a final `-`, it appends. An array index that does not exist is
  `pointer-not-found`. `set` never inserts into an array.
- **`remove`** edits apply after every `set`. Each pointer must resolve in R0 (else
  `pointer-not-found`): a remove names a value of the record as given, never one a `set` added.
  They apply high to low: pointers are sorted by their tokens in descending order, with array
  indices compared as numbers. So removing `/genomeSynonym/1` and `/genomeSynonym/3` removes
  exactly R0's items 1 and 3, in any command-line order.

Because `set` never removes or inserts, R0's indices still name the same items when the removals
run.

### M6.4 CLI form (`bioheaders migrate`)

| Option | Becomes |
| --- | --- |
| `--patch FILE` | the `operations` (an RFC 6902 document; `-` for standard input) |
| `--set POINTER=VALUE` | a `set` edit; VALUE is a string (everything after the first `=`, kept exactly) |
| `--set-json POINTER=JSON` | a `set` edit with a JSON value (`--set-json /metadataAuthor/-='{"name":"A. Person"}'`) |
| `--remove POINTER` | a `remove` edit |

`--set` and `--set-json` keep their command-line order. `--remove` order does not matter
(M6.3).

### M6.5 Usage errors

A usage error is a failed call, not a status: `MigrateError::Usage { code, pointer, message }`
in Rust, `FH_E_INVALID_ARGUMENT` in the C ABI, a `ValueError` in PyO3, `FH_E_INVALID_ARGUMENT`
with the error document in Wasm, exit 2 and the error document (M9.2) in the CLI. The codes (append-only,
M11.2): `bad-options`, `bad-operation`, `unsupported-operation`, `reserved-pointer`,
`pointer-not-found`, `test-failed`, `bad-ledger`, `ledger-conflict`, `unsupported-container`,
`no-target`, `already-current`, `same-file`.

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
  - `lossy`: it removes or overwrites a source value without keeping it elsewhere.
  - `review`: it states a fact the source did not state, or needs judgement.
  Migrate never applies a suggestion itself.
- `cli` gives the same alternatives as `bioheaders migrate` options.
- **Order.** Entries are ordered by pointer, token by token: names by code point, array indices
  by number, **highest index first**. So the needs of one array come from its last item to its
  first. Taking one alternative from each need, in the listed order, gives a patch that applies
  as one RFC 6902 document: a removal never shifts an index a later need names. Suggestions never
  insert into an array.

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
string that fails both `minLength` and the non-blank class gives one `blank-value`; a 3.0
pattern error and `R4.non-canonical-checksum` on one parent checksum give one
`parent-checksum-non-canonical`. Different reasons at one pointer stay separate needs.

Reasons (append-only, M11.2). Anything not in the table is `schema-error`.

| Reason | Target-contract error | Suggestions (flags: m = mechanical, l = lossy, r = review) |
| --- | --- | --- |
| `blank-value` | `minLength` or the non-blank class on a string that is blank (all schema space): required (`/genome`, `/proteome`, `/annotation`, `/version`, a software or source `name`) or optional (`/taxon/name`, the legacy FHR `assemblySoftware` string) | `replace` with `value_hint` (r); for an optional field also `remove` (m) |
| `blank-item` | the same on a blank string list item (`/genomeSynonym/N`, `/instrument/N`, `.../commandLineOption/N`, `/identifier/N` blank after its prefix) | `remove` the item (m); or `replace` with `value_hint` (r) |
| `value-form` | a pattern on a string or list item that is not blank and not covered below (`identifier: ["doi:a\rb"]`, a control character) | `replace` with `value_hint` (r); for an optional field or a list item also `remove` (m, l) |
| `empty-author-list` | `minItems` on `/metadataAuthor` or `/assemblyAuthor` | `add` at `<list>/-` of `{"name": ...}` (`value_hint`, r) |
| `author-name-missing` | `required: name` on an author | `add` at `<author>/name` (`value_hint`, r) |
| `taxon-uri-missing` | `required: uri` on `/taxon` | `add /taxon/uri` (`value_hint`, r) |
| `taxon-uri-form` | the `taxon.uri` pattern (an unlisted form, `taxonomy:0`) | `replace /taxon/uri` (`value_hint` listing the accepted forms, r) |
| `author-id-name-type` | the `nameType` `if`/`then` (ORCID on `Organizational`, ROR on `Personal`) | `remove <author>/uri` (m, l); or `replace <author>/uri` with the right kind of identifier (`value_hint`, r); or `replace <author>/nameType` with the other value (m, r: it states whether the author is a person) |
| `link-form` | the R14 link pattern or `format: uri` on a link field (including an author `uri` under `properties/uri`) | `replace` (`value_hint`: ASCII, percent-encoded, punycode host; r); or `remove` (m, l) |
| `schema-not-fair-bioheaders` | FHR `schema` pattern (a V5 value that A1 does not rewrite) | (a) keep the old value as a link: `add /relatedLink/-` (or `add /relatedLink` with a one-item array when absent) with `value` = the old value, and `replace /schema` with `value` = the v1.0.0 URL (m). Offered only when the old value passes the target `relatedLink` item pattern and `format`, so it cannot create a new need. (b) drop it: `replace /schema` with the v1.0.0 URL (m, l). Never applied by migrate (plan decision 6). |
| `parent-checksum-non-canonical` | M4.1: a non-canonical `/derivedFrom/N/checksum` with no ledger match | `replace` with `value` = the canonical encoding of the same digest (m, r). The message says the parent may since have been migrated; then its new checksum is the right value, and a ledger match does it (M8). |
| `number-not-representable` | M5.2 | `replace` with `value` = the written value (m, l) |
| `schema-error` | any other target-contract error | none; the message explains |

A migrated output never needs R11, R14-warning or R4 handling of its own: A5 escapes markers,
links that fail the pattern are needs, A4 or a need handles parent checksums, and A6 writes a
canonical checksum.

## M8 Parent checksums and the ledger

Migrating a file changes its checksum, and files derived from it name the old one
(`derivedFrom[].checksum`). Parents are migrated first; the ledger carries their new checksums
to the children.

Document (`--ledger FILE`; the `ledger` option). It is a file document, so it uses `snake_case`
keys, `ledger_version` and `report_version`'s rule (M9), whichever host writes it:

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
  canonically (the same digest), and that string is looked up.
- An entry with `old` equal to `new` is an identity entry (M3.3). It never causes a
  `parent-checksum` change.
- Two entries with the same `old` and different `new`: usage error `ledger-conflict`. Identical
  entries are one entry.

### M8.1 Applying the ledger

For each `derivedFrom[N].checksum` of the working record:

- equal to a ledger `old` (directly, or through M4.1's re-encoding): replaced by its `new` (A4;
  no change for an identity entry);
- equal to a ledger `new`: already updated; nothing;
- otherwise, canonical: kept, with warning `MIGRATE.parent-unmapped` at the pointer ("the parent
  may have been migrated; migrate it first and pass --ledger"), with or without a ledger. Not on
  an already-current record (M3.3).
- otherwise, non-canonical: a need, `parent-checksum-non-canonical` (M4.1).

One hop only: an entry's `new` is not looked up again as an `old`. Chains are handled by order:
each file is migrated after its parents, and its own entry then serves its children.

### M8.2 Returning and writing an entry

- A `migrated` file input returns `ledger_entry` = `{file: label, header_type, old: verified
  source checksum, new: stamped checksum}`. An `unchanged` file input returns its identity entry
  (M3.3). A metadata input returns no entry (its checksum was not recomputed). `needs-input`,
  `refused` and `--check` return none.
- The new checksum is known at the end of pass 1. The engine checks the entry against the
  ledger it was given. If `old` is there with another `new`, the call is a usage error
  `ledger-conflict` before anything is written (M3.1 step 9). This catches a parent rerun with
  different values.
- The CLI writes `--ledger FILE` (unless `--ledger-read-only`) **before** it renames the output
  into place. The entry is deterministic (M10.7), so an entry left by a crash before the rename
  is harmless; a rename before the ledger write could lose the mapping for good. The ledger file
  itself is rewritten atomically (a temporary file beside it, then a rename), skipping an
  identical entry.
- **Lock.** The CLI holds an exclusive lock on a sidecar file `FILE.lock` (created if missing,
  never deleted) from reading the ledger to after the output rename. The ledger file cannot be
  the lock: its rename replaces the inode. Platform behaviour: on Linux and macOS this is
  `flock`, an advisory lock, so it only orders `bioheaders migrate` runs (and other tools that use
  the same lock); on Windows it is `LockFileEx`, which is mandatory. On network file systems the
  lock is as good as the server's lock support; use a local ledger there. Parallel runs
  (`xargs -P`) on one ledger are then serialised at the ledger, not corrupted. The Rust and
  Python hosts lock this way; a JS or Java host that cannot lock documents that one ledger must
  not be used concurrently.

### M8.3 Order for a set of files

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
document and the ledger. The in-memory result follows the surface. Through the C ABI
(`fh_result_json`, `Report::to_json`) it is `camelCase` with `reportVersion` (`headerLine`,
`notRunReason`). Through Wasm and PyO3 it is `snake_case` with `report_version`
(`header_line`). The example and the key tables below use the `snake_case` form. The `camelCase`
form is the same document with each key converted (`report_version` is `reportVersion`,
`ledger_entry` is `ledgerEntry`). Values, including `changes[].kind` values such as
`schemaVersion`, are the same in both. Diagnostics have the flattened form of `Report::to_json`
(`severity`, `code`, `rule`, `layer`, `message`, `header_line`, `byte_offset`, `byte_len`,
`json_pointer`). Every **top-level** key is always present (null when it does not apply). Keys
are only ever added (M11.3).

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
| `status` | M3 |
| `source` | the selection of the source; null when it did not select |
| `target` | null unless the source is migratable or already current |
| `checksum` | `before`: the stated checksum; `verified`: the checksum layer passed (always false for metadata); `after`: the stamped checksum (`migrated` file input only) |
| `changes[]` | in application order: caller operations and edits (`kind: "operation"`), then M5 A1 to A7 and the M5.1 items. `from`/`to` are JSON values. |
| `operations_applied` | the number of operations and edits applied |
| `needs[]` | M7 |
| `source_warnings[]` | warnings the source carried (not repeated in `warnings`) |
| `warnings[]` | migrate's own (`MIGRATE.parent-unmapped`, `MIGRATE.comment-removed`, `MIGRATE.checksum-not-recomputed`) and any warning of checking the output under the target contract |
| `diagnostics[]` | errors: the refusal (`MIGRATE.*` and the source's errors, or a `LIMIT.*` code alone) or one `MIGRATE.needs-input` per need |
| `ledger_entry` | M8.2 |
| `output_bytes` | bytes of output (`migrated`), else 0 |
| `error` | null, except in the error document (M9.2) |

Keys of a `changes[]` item depend on its `kind`. Every item has `kind`.

| Kind | Other keys |
| --- | --- |
| `operation` | `op` (`add`, `replace`, `remove`, `test`, `set`), `pointer`, `from`, `to` (null where they do not apply) |
| `schema`, `schemaVersion`, `taxon-uri`, `checksum`, `checksum-kept` | `pointer`, `from`, `to` |
| `parent-checksum` | `pointer`, `from`, `to`, `non_canonical` |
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
| 4 | `refused` by a `LIMIT.*` diagnostic (FORMAT R13) |

### M9.2 The error document

A failed call (usage error, I/O, out of memory, internal) still gives a document. Its top-level
keys are the same. `status` is `usage-error` or `error`. `error` is:

```json
{"kind": "usage", "code": "pointer-not-found", "pointer": "/genomeSynonym/7", "message": "…"}
```

`kind` is `usage`, `io`, `out-of-memory` or `internal`. `code` is the usage code (M6.5), or null.
Keys the call did not reach are null or empty; `source` is filled when selection had run.

`--report FILE` is always written, on every exit, including 2. The CLI writes it atomically (a
temporary file beside it, then a rename). If it cannot produce a document at all, it truncates
`FILE` to zero bytes. So a report from an earlier run never survives to be read as this run's.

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
   `changes[]` and is either a caller operation or edit, or one of A1 to A4 and A6.
6. **No partial output, never a non-atomic write**: the path variant writes only through a
   temporary file created beside the output, renamed into place only on `migrated` (M13.1). If no
   temporary file can be created there (a read-only directory, say), the call is an I/O error
   (`error`, exit 1), and the input and any existing output are untouched. This holds for
   `--in-place` and for `-o` over an existing file. Unlike `combine`, migrate never falls back to
   truncating and rewriting a file in place, and refuses a non-regular output (a device or FIFO)
   as `bad-options`. The CLI's standard output is the one exception: it is written during pass 2,
   so if the input changes between the passes, part of the output is already written before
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
| `MIGRATE.parent-unmapped` | Warning | Model | M8.1 |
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
this contract adds the other five.

### M11.2 Other closed vocabularies (append-only)

Kept as `&'static str` enums with `as_str()`, snapshotted in `diagnostics.snapshot.json` under
their own keys, and never renamed: `status` values (M3), usage error codes (M6.5),
`needs[].reason` (M7.1), `changes[].kind` (M5, M5.1, `operation`), `error.kind` (M9.2). A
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
| options | the patch, edit and ledger documents | each ≤ `metadata_bytes`; operations plus edits ≤ `yaml_nodes` in number (else `bad-options`); operation values count toward the working record's `yaml_nodes` |

Each operation walks one pointer and touches at most one array, so the work is bounded by the
operation count times `yaml_nodes`.

The working record and the written header are checked against the same limits as a read
record: a working record that the operations push over a limit is refused with the `LIMIT.*`
diagnostic alone (no `MIGRATE.source-invalid`), status `refused`, exit 4.

**Two passes for files.** Pass 1 reads the whole input once: it frames the header, reads and
selects the source record, decides the working record and the new header (with the placeholder
checksum), and feeds the covered bytes to two hashers: the old coverage (to verify the stated
checksum) and the new (`lead + new header + body`). At the end of pass 1 the status is decided
(M3.1). Only `migrated` has a pass 2, which writes `lead + new header (with the new checksum) +
body` from a second read of the input, and checks that a keyed digest and the length of the
stripped stream equal pass 1's (else `refused`, `MIGRATE.input-changed`), as `combine_path`
does. `migrate_bytes` runs both passes over the buffer; `check_only` runs pass 1 only.

**Body bytes among the header lines.** Ordinary comment and blank lines before or between the
header lines are body bytes (R10 allows the mix). The new hasher needs them after the new
header, and the new header is known only when the header block ends. So pass 1 buffers them.
They count with the header lines against `header_bytes`. Past that, the input is refused with
`LIMIT.header-bytes` (exit 4). There is no third pass, and the stream form keeps two feeds.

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

```rust
/// Options of one migration.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct MigrateOptions {
    pub operations: Vec<PatchOperation>,
    pub edits: Vec<Edit>,
    pub ledger: Ledger,
    pub check_only: bool,
    /// Path variant only: the output replaces the input.
    pub in_place: bool,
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
pub struct Ledger { /* entries keyed by the exact `old` string */ }
impl Ledger {
    pub fn from_json(json: &[u8]) -> Result<Ledger, MigrateError>;
    pub fn to_json(&self) -> String;
    /// Add an entry; Err(ledger-conflict) if `old` maps to another `new`.
    pub fn insert(&mut self, entry: LedgerEntry) -> Result<(), MigrateError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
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
    /// The M9 document.
    pub fn to_json(&self, engine: &Engine) -> String;
}

/// A `migrate_path` result. For `Migrated` the output is written and synced to a temporary
/// file beside the target, not yet renamed. `commit` renames it into place. Dropping it
/// without `commit` deletes the temporary file.
#[non_exhaustive]
pub struct PathMigration { pub migration: Migration, /* pending temporary file */ }
impl PathMigration {
    pub fn commit(self) -> Result<Migration, MigrateError>;
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum MigrateError {
    /// M6.5; exit 2.
    Usage { code: UsageCode, pointer: Option<String>, message: String },
    /// M12; never an abort; exit 1.
    OutOfMemory(String),
    /// I/O, invalid argument, internal; exit 1.
    Engine(EngineError),
}
impl MigrateError {
    /// The M9.2 error document.
    pub fn to_json(&self, engine: &Engine) -> String;
}

impl Engine {
    pub fn migrate_bytes(&self, container: Container, input: &[u8], options: &MigrateOptions)
        -> Result<Migration, MigrateError>;
    /// Two passes over `input`. `output` is `None` exactly when `check_only` or `in_place` is
    /// set. `others` are the other paths the host reads or writes (ledger, report, patch).
    pub fn migrate_path(&self, container: Container, input: &Path, output: Option<&Path>,
        others: &[&Path], options: &MigrateOptions) -> Result<PathMigration, MigrateError>;
    /// The push form (M12): `hash` × n, `end_hash`, then (when `Write`) `write` × n, `finish`.
    pub fn migrate_stream(&self, container: Container, options: MigrateOptions)
        -> Result<MigrateStream, MigrateError>;
}

impl MigrateStream {
    pub fn with_output_budget(self, bytes: usize) -> MigrateStream;
    /// First feed of the whole input.
    pub fn hash(&mut self, chunk: &[u8]) -> Result<(), MigrateError>;
    /// `Write` when the status is `Migrated` and not `check_only`; otherwise `Done(Migration)`.
    pub fn end_hash(&mut self) -> Result<MigratePhase, MigrateError>;
    /// Second feed of the whole input.
    pub fn write(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<usize, MigrateError>;
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<Migration, MigrateError>;
}
```

**Same-file refusal in `migrate_path`.** Before the input is opened, the engine compares the
input, the output and every path in `others` that exists. Two paths name the same file when
their device and inode are equal after symbolic links are resolved, so hard links and symbolic
links are caught (the existing `same_file` in `strip.rs`). Any such pair is usage error
`same-file`. The one allowed pair is input and output under `in_place`, where `output` is
`None` and the input is the target. So `--report in.fa`, `--ledger in.fa` and `-o` naming a hard
link to the input are all refused. Hosts do not re-implement this.

**Commit.** The engine writes the output to a temporary file created beside the target (the
resolved path, so a symbolic link is replaced at its target), with the target's permissions.
`commit` renames it. The CLI writes the ledger between the two (M8.2).

`Change`, `Need`, `Target`, `UsageCode` and `MigratePhase` carry the M5, M7, M6.5 and M12
fields. All public enums are `#[non_exhaustive]` from the start (STABILITY.md); every call
runs under `engine::guard` (panic containment) like `combine`.

### M13.2 Bindings (P10 to P12; summarised, each binding's contract doc is normative)

| Binding | Calls |
| --- | --- |
| C ABI 0.8 | `fh_engine_migrate_bytes(engine, container, input, len, options_json, options_len, fh_migrated **out, fh_error **err)`; `fh_engine_migrate_file(engine, container, in_path, out_path /* NULL with check_only or in_place */, const char *const *other_paths, size_t n_other, options_json, options_len, fh_migrated **out, fh_error **err)`; `fh_migrated_status`, `fh_migrated_output(const uint8_t **, size_t *)`, `fh_migrated_report_json`, `fh_migrated_commit` (path variant; renames into place), `fh_migrated_free` (deletes an uncommitted temporary file). `in_place` and `check_only` are options document members. A failed call returns its `fh_rc` (`FH_E_INVALID_ARGUMENT` for a usage error, `FH_E_IO`, `FH_E_RANGE` for out of memory, `FH_E_INTERNAL`) and sets `*err`; `fh_error_message` is the M9.2 document. |
| PyO3 | `Engine.migrate(data, container, operations=None, edits=None, ledger=None, check=False, label=None) -> dict` (the M9 document plus `output: bytes \| None`); `Engine.migrate_path(input, output=None, container="auto", in_place=False, others=(), ...)` returns an object with `.report` and `.commit()`. `operations`, `edits` and `ledger` take Python lists/dicts or JSON text. |
| Wasm 0.12 | `fh_migrate_bytes(e, c, p, n, opts_p, opts_n)` (result document; data = output); `fh_migrate_stream_new(e, c, opts_p, opts_n)`, `fh_migrate_stream_hash(s, p, n)`, `fh_migrate_stream_hash_end(s)` (`{"progress": "write" \| "done"}`, with the document when done), `fh_migrate_stream_write(s, p, n)`, `fh_migrate_stream_finish(s)`. The host feeds the input twice: once to `hash`, once to `write`. JS `engine.migrate(...)`, `engine.migrateStream(...)`; Java `FhEngine.migrate(...)`. Wasm has no path variant. |

### M13.3 CLI (`bioheaders migrate`, Tools-Python H1; JS and Java hosts mirror it)

```text
bioheaders migrate INPUT [-o OUT | --in-place] [--check] [--type fasta|fhp-fasta|gfa|gff3|yaml|json]
                   [--set P=V]... [--set-json P=J]... [--remove P]... [--patch FILE]
                   [--ledger FILE [--ledger-read-only]] [--report FILE]
```

- `INPUT` `-` is standard input; the CLI spools it to a private temporary file for the two
  passes. `--patch -` with `INPUT -` is a usage error (`bad-options`): both would read standard
  input.
- Without `-o`/`--in-place` the output goes to standard output and the report to standard error.
  Standard output is not all-or-nothing (M10.6).
- `--in-place` and `-o` together, or `--in-place` with `-`: usage error.
- The CLI passes the `--ledger`, `--report` and `--patch` paths as `others` (M13.1).
- **Output encoding** is chosen by the output name, for every status: `.gz` or `.bgz` gives BGZF
  (as `bioheaders combine`), anything else plain. `--in-place` keeps the input's encoding: plain
  stays plain, BGZF stays BGZF, and plain gzip stays gzip (one member).
- **Atomic writes.** A plain output goes through `migrate_path` and `commit`. A compressed one
  (by name, or in place over a compressed input) goes through `migrate_stream`: the CLI feeds
  the input twice, encodes the output chunks into a temporary file it creates beside the target
  (exclusive create, the target's permissions), syncs it, writes the ledger, and renames it. If
  it cannot create that file, it is an I/O error and nothing is touched (M10.6).
- **Ledger.** M8.2: lock `FILE.lock`, read the ledger, migrate, write the ledger, rename the
  output, unlock.
- **Report.** M9: written in every case, including exit 2 (M9.2).
- **Human summary** on standard error unless `--report -` takes it: the status, each change on
  one line, each need with its `cli` alternatives. Values and comment text from the record are
  printed with control characters escaped (C0, DEL, C1, U+2028, U+2029 and the bidirectional
  controls, as `\xNN` or `\u{NNNN}`), so a record cannot move the cursor or hide text.

## M14 Test matrix

### M14.1 Unit (P8, `migrate.rs`)

| Area | Cases |
| --- | --- |
| JSON Patch | RFC 6902 appendix A cases for `add`/`remove`/`replace`/`test` (A.1–A.8, A.10, A.13–A.16 where they use these ops); `move`/`copy` refused; `-` append; `~0`/`~1`; root pointer refused; atomic failure (second op fails ⇒ record untouched); `test` number equality `1` vs `1.0`; duplicate keys in a value refused; index `01` and an index over `usize` ⇒ `pointer-not-found`; operations over `yaml_nodes` in number ⇒ `bad-options` |
| Reserved pointers | `/schemaVersion`, `/schemaVersion/x`, `/checksum` (file) refused; `/checksum` (metadata) allowed; `/schema` allowed |
| Edits | `set` on a resolving pointer ⇒ `replace`; absent member ⇒ `add`; two `set` on one new member ⇒ add then replace; `set` on a missing array index ⇒ `pointer-not-found`, never an insert; `remove /genomeSynonym/1` and `/genomeSynonym/3` on `[a, " ", b, " ", c]` in either order ⇒ `[a, b, c]`; `remove` of a member a `set` added ⇒ `pointer-not-found`; `remove` on an absent pointer ⇒ `pointer-not-found` |
| New members | a root member the caller adds is written before `checksum`; a nested one goes last |
| A1 | raw-main FHR and FAIR-bioHeaders repository names, raw tag URL, w3id with and without trailing slash, FHP/FHGFF3 citations; V5 value untouched + `schema-not-fair-bioheaders`; alternative (a) offered for `https://example.org/my-profile.json`, not for `my-profile`; caller `replace /schema` then migrates |
| A2 | always the quoted string; `"2.1"` → `'3.0'` written |
| A3 | `taxonomy:09606` → `9606`; `taxonomy:0`/`000` → need `taxon-uri-form`; caller-supplied `http://identifiers.org/...` not rewritten → need `taxon-uri-form`; other forms untouched |
| A4 / ledger | exact match; non-canonical value whose canonical re-encoding is an `old` ⇒ replaced (`non_canonical: true`); value equal to `new` untouched, no warning; identity entry ⇒ no change, no warning; unmatched canonical ⇒ `MIGRATE.parent-unmapped`; conflict in the ledger ⇒ usage error; identical duplicate entries accepted; `bad-ledger` on non-canonical `old` |
| M4.1 | source whose only errors are non-canonical parent checksums ⇒ `needs-input`, `parent-checksum-non-canonical` with the canonical `value`; applying it ⇒ `migrated`; the same plus another error ⇒ `refused`, every R4 diagnostic listed; a parent value that does not decode to 32 bytes ⇒ `refused`; non-canonical root, file ⇒ `MIGRATE.checksum-mismatch`; non-canonical root, metadata ⇒ `MIGRATE.source-invalid` |
| Already current | no-op `set`, `replace` and `test` ⇒ `unchanged`; an append, an insert or a `remove` ⇒ `already-current`; `1` replaced by `1.0` ⇒ `already-current`; reordered members ⇒ `already-current`; ledger `old` match ⇒ `migrated` with only `parent-checksum`, `header-rewritten`, `checksum`; identity entry returned for `unchanged`; no `parent-unmapped` |
| Needs mapping | one fixture per M7.1 row; exact pointer, reason, `code`, suggestion ops and flags; ordering, highest index first within an array; joint application of the first alternatives in listed order; dedupe (`format` + `pattern`, `minLength` + class on `''`); `identifier: ["doi:a\rb"]` ⇒ `value-form`, not `blank-item`; a bad author `uri` ⇒ `link-form` and a `nameType` mismatch ⇒ `author-id-name-type`, told apart by schema path |
| `anyOf` | FHR `assemblySoftware: [{name: hifiasm}, {name: " "}]` ⇒ one need `blank-value` at `/assemblySoftware/1/name`, and removing or replacing it keeps `hifiasm`; a blank `commandLineOption` item ⇒ `blank-item` at its own pointer; `uri: javascript:void(0)` ⇒ `link-form` at `/assemblySoftware/0/uri`; legacy string `" "` ⇒ `blank-value` at `/assemblySoftware`; an object (no branch type) ⇒ `schema-error`; pointers equal the engine's descended `anyOf` diagnostic (#361) |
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
| Path variant | output only after `commit`; dropped without `commit` ⇒ no output and no temporary file; `needs-input` leaves no file; in-place rename; **read-only directory** (mode 0555) with `--in-place` and with `-o` over an existing file ⇒ I/O error, exit 1, input and output bytes unchanged; non-regular output ⇒ `bad-options`; `same-file` for output equal to input without `in_place`, a hard link, a symbolic link, `--report in.fa`, `--ledger in.fa`; input changed between passes ⇒ `MIGRATE.input-changed` (test hook as in `combine_path`) |
| Stream | chunk sizes 1, 7, 64 KiB, whole; output budget 1 byte and 64 KiB; same bytes and document as `migrate_bytes` |
| Limits / OOM | header at `header_bytes` after migration growth (escapes add 3 bytes each) ⇒ `LIMIT.header-bytes`, refused, exit 4; comment lines among the header lines over `header_bytes` ⇒ `LIMIT.header-bytes`, exit 4; fault injection of the output allocation ⇒ `OutOfMemory` after (not before) a refusal the input already decides; a skipped schema check ⇒ `OutOfMemory`, never `migrated` |
| Ledger (CLI) | entry written before the output rename (crash hook between them leaves the entry and no output); a parent rerun with different `--set` ⇒ `ledger-conflict`, exit 2, nothing written; two parallel runs on one ledger ⇒ both entries present |
| CLI | exit codes 0 to 4; `--report FILE` rewritten on exit 2 with `status: "usage-error"`; output encoding by name for `migrated` and `unchanged`; `--in-place` on BGZF keeps BGZF; `--patch -` with `INPUT -` ⇒ exit 2; a value with `\x1b[2J` printed escaped in the summary |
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
  - Then the sweep supplies values. For each need, in the listed order, it takes the first
    alternative that is mechanical and not lossy; otherwise it uses fixed test values per reason
    (taxon `https://identifiers.org/taxonomy:9606`, author `{"name": "Test author"}`, link
    `https://example.org/`, `remove` for blank items). It applies them all as one RFC 6902
    patch in that order (M7: jointly applicable) and reruns. The status must be `migrated`,
    with the invariants above.
- **C-FROZEN vectors with a non-canonical parent checksum** (30 of 87 valid file vectors, such
  as `fhp-fasta-lf` and `fhp-fasta-crlf`): `needs-input`, with `parent-checksum-non-canonical`
  needs only (M4.1). The value step above applies the canonical encodings and they then
  migrate. `tests/conformance.rs` treats these vectors as superseded through the C-HIST
  crosswalk; the sweep marks them by this rule, not by that crosswalk.
- **valid vector, already at the target major or FHT**: `unchanged`.
- **valid vector, FHR 1 or draft**: `refused`, `MIGRATE.unsupported-source`.
- **invalid vector**: `refused` (`MIGRATE.source-invalid` or `MIGRATE.checksum-mismatch`, or
  `unsupported-source`, or a `LIMIT.*` code), never `migrated` or `needs-input` (no laundering).
  The M4.1 exception does not apply to an invalid vector, because each has another error.
- **JSON-LD and microdata vectors**: usage error `unsupported-container` from the API's
  container mapping (counted, not skipped).

Every vector is accounted for in the receipt, as the corpus harness requires (a missing corpus
fails, never skips).

**Ledger chain.** The corpus's canonical-parent vectors cite the placeholder
`AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=`, which no real parent hashes to. So the test
generates the whole chain: an FHR 2.1 parent, then an FHP and an FHGFF3 child built from the
shapes of `fhp-fasta-schema-canonical-raw-main-canonical-parent` and
`fhgff3-schema-raw-main-canonical-parent`, each stamped against the parent's real checksum, and
an FHT 1.0 child of the parent. It migrates the FHR with a ledger, then each child. Each child's
`derivedFrom/0/checksum` is the parent's new checksum, and `verify-links` with the migrated
parent reports a match. The FHT child is `migrated` by M3.3.

### M14.4 Parity (SC-004, P10 to P12)

`tests/shapes.rs` and the Wasm parity cases: for a parity set (one `migrated` FASTA with markers,
one `needs-input`, one `refused` checksum, one `unchanged`, one GFF3 with a ledger, one usage
error) native, PyO3, C ABI and Wasm (Node and Chicory) return byte-identical output and equal
documents (after removing `provenance` keys that name the binding).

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
The ledger gains `{file: "genome.fhr.fa", header_type: "FHR", old: "F7Y4…Y0c=", new:
"kz1v…0Hg="}`. (Whether `version` is written plain or quoted is the writer's rule, the same as
`combine`'s: `1.0.0` does not read as another type, so it is plain. The value is the same
string. The folded value has no line break, so it is one double-quoted line.)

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

exits 0; `changes` begin with the two `operation` entries. Rerunning the same command on
`out.fa` exits 2 with `already-current`: the append would add a second author, so it is never a
no-op (M3.3). Rerunning with only `--set /taxon/uri=https://identifiers.org/taxonomy:9606` is
`unchanged`, exit 0: that value is already there.

### M15.3 Parent first, then the derived files (ledger)

```console
$ bioheaders migrate genome.fhr.fa -o v3/genome.fhr.fa --ledger ledger.json      # exit 0, entry appended
$ bioheaders migrate proteins.fhp.fa -o v3/proteins.fhp.fa --ledger ledger.json  # exit 0
$ bioheaders migrate tracks.fht.fa -o v3/tracks.fht.fa --ledger ledger.json      # exit 0, relinked (M3.3)
$ bioheaders verify-links v3/proteins.fhp.fa v3/genome.fhr.fa                      # matched
```

The FHP report lists `{"kind": "parent-checksum", "pointer": "/derivedFrom/0/checksum",
"from": "F7Y4…Y0c=", "to": "kz1v…0Hg=", "non_canonical": false}`. Without `--ledger`, the FHP
file still migrates (exit 0) with `MIGRATE.parent-unmapped` at `/derivedFrom/0/checksum`, and
`verify-links` against the migrated genome reports `not matched`. The FHT file without
`--ledger` is `unchanged`.

### M15.4 A tampered file (exit 1)

A one-byte change in the sequence of a valid FHR 2.1 file: status `refused`, diagnostics
`MIGRATE.checksum-mismatch` and `R3.checksum-mismatch`, nothing written, no ledger entry, even
with `--set` options and even when the record also needs input (M3.1 step 3 comes first).

### M15.5 A non-FAIR-bioHeaders `schema` (exit 3)

FHR record with `schema: https://example.org/my-profile.json` (V5; FHR 2.1 valid with the V5
warning). Need `schema-not-fair-bioheaders` at `/schema`, two alternatives:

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
9. Revised by decision 24: file documents use `snake_case` and `report_version`; the in-memory result follows the surface.
10. Revised by decision 23: migrate uses exit codes 0 to 4.
11. No `http` → `https` taxon normalisation (unreachable from valid sources). The leading-zero
    fix stays: the FHR 2.x, FHP 1.x and FHGFF3 1.x taxon pattern `[0-9]+` admits leading zeros,
    so a valid source can hold one (M5 A3).

Taken on the design review of this contract. Each is a default chosen 2026-12-21; the
maintainers may revisit it.

12. A source whose only errors are `R4.non-canonical-checksum` on `derivedFrom[].checksum`
    values is needs-input (`parent-checksum-non-canonical`), not refused. The suggestion is the
    canonical encoding of the same digest; a ledger match also works. Ledger matching stays
    exact-string; the canonical re-encoding is the one decoding step. A non-canonical root
    checksum stays refused, and `root-checksum-non-canonical` is deleted: a recomputation would
    replace a value that was never verified (M4.1). (default chosen 2026-12-21, maintainers may
    revisit)
13. Migrate never writes non-atomically. No temporary file beside the output means an I/O error
    with the input untouched, for `--in-place` and for `-o` over an existing file (M10.6).
    (default chosen 2026-12-21, maintainers may revisit)
14. Needs of one array are listed highest index first, and their suggestions apply jointly in
    listed order. CLI `--remove`/`--set` pointers resolve against the record as given; `set`
    decides replace or add against the running record and never inserts; removals apply high to
    low (M6.3, M7). (default chosen 2026-12-21, maintainers may revisit)
15. Needs under an `anyOf` come from the branch chosen by instance type, keyed on schema path,
    consistent with the engine's descended `anyOf` diagnostic of #361 (M7.1). (default chosen
    2026-12-21, maintainers may revisit)
16. Comment and blank lines among the header lines are buffered up to `header_bytes`, then
    refused with `LIMIT.header-bytes`. No third pass (M12). (default chosen 2026-12-21,
    maintainers may revisit)
17. A ledger match relinks and restamps an already-current record, FHT included, with status
    `migrated`; an `unchanged` file returns an identity ledger entry (M3.3). (default chosen
    2026-12-21, maintainers may revisit)
18. No-op operations on a current record are defined by structural equality, with key order and
    number kind; appends are never no-ops; `--remove` on an absent pointer is
    `pointer-not-found` (M3.3). (default chosen 2026-12-21, maintainers may revisit)
19. A conflicting ledger entry is refused at the end of pass 1, before writing; the ledger is
    written before the output rename, under a lock on `LEDGER.lock` (M8.2). (default chosen
    2026-12-21, maintainers may revisit)
20. `in_place` is an option of the engine, the path API and the C ABI; the engine refuses the
    same file otherwise, and the ledger, report and patch paths are checked too (M13.1).
    (default chosen 2026-12-21, maintainers may revisit)
21. The output encoding follows the output name for every status; `--in-place` keeps the
    input's compression (M13.3). (default chosen 2026-12-21, maintainers may revisit)
22. Suggestions are "mechanically applicable", with `lossy` and `review` flags; the
    `relatedLink` alternative is offered only for a valid link (M7). (default chosen 2026-12-21,
    maintainers may revisit)
23. A limit refusal exits 4 (FORMAT R13). I/O, out-of-memory and internal errors exit 1 with an
    error document. `--report FILE` is always written or truncated (M9). (default chosen
    2026-12-21, maintainers may revisit)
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

## M17 Out of scope for P8/P9

- Reading parents (`--parent OLD=NEW` sugar that builds a ledger) and directory migration in
  dependency order: host conveniences, later.
- JSON-LD and microdata writers.
- FHR 1 → 2 migration; FHGM migrations; FHGFF3 2.0 FHGM carriers (C1). (FHT records are only
  relinked, M3.3.)
- Keeping YAML comments or block scalar styles (M5.1; would need a byte-preserving YAML editor).
