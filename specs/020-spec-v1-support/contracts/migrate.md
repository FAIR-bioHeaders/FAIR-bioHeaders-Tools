# Contract: `migrate` (specs/020 P8, P9)

**Status**: design for review; nothing here is implemented. **Feature**: 020-spec-v1-support
(planning PR Tools#357: [spec.md](../spec.md) FR-014 to FR-018, SC-003, SC-004;
[research.md](../research.md) R-09, R-10; [plan.md](../plan.md) P8 to P12; [tasks.md](../tasks.md)
T050 to T063). **Specification**: FAIR-bioHeaders-Specification#331 at `6c89838` (schemas) /
`28d47cd` (`docs/SCHEMA-CHANGES-v1.0.md`, the migration note this operation automates).
**Tracking**: FAIR-bioHeaders-Specification#330 item 11.

`migrate` moves one FHR 2.x, FHP 1.x or FHGFF3 1.x record to FHR 3.0, FHP 2.0 or FHGFF3 2.0
(release v1.0.0). It changes only what it can decide from the record. Values only the producer
knows are supplied as explicit JSON Patch operations. It never invents, trims or silently drops
metadata, and it never writes a new checksum over bytes it could not verify.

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
- **Working record**: the source record after the caller's operations (M6) and the automatic
  changes (M5).
- **File input**: a FASTA (FHR, FHP), GFA (FHR) or GFF3 (FHGFF3) file with an FH header.
  **Metadata input**: a YAML or JSON metadata file (no sequence, no file checksum to verify).
- **Pointer**: an RFC 6901 JSON Pointer into the record (`/taxon/uri`, `/metadataAuthor/0/name`).

## M2 Inputs

| Input | Containers | Compression | Notes |
| --- | --- | --- | --- |
| File, whole in memory | `Fasta`, `FhpFasta`, `Gfa`, `Gff3`, `Auto` (sniffed from content, as `verify`) | plain, gzip, BGZF (decompressed on read, as `combine`) | `Engine::migrate_bytes` |
| File, by path | the same | the same | `Engine::migrate_path`: two passes, bounded memory (M12) |
| File, pushed in chunks | the same | the same | `Engine::migrate_stream`: the host feeds the input twice (M12) |
| Metadata | `MetadataYaml`, `MetadataJson` | plain, gzip | `Engine::migrate_bytes` / `migrate_path`; output in the same format |

Not migratable (usage error, exit 2, `unsupported-container`): JSON-LD and microdata. The
engine has no writer for them; the hosts convert to YAML first.

Output is always plain bytes, as for `combine`. Re-encoding as BGZF when the output name ends in
`.gz` or `.bgz` is the host CLI's step (as `bioheaders combine`), not the engine's.

The **options** (one JSON document in the bindings, a struct in Rust):

| Field | Type | Default | Meaning |
| --- | --- | --- | --- |
| `operations` | RFC 6902 array (M6) | `[]` | the caller's values, applied before the automatic changes |
| `ledger` | ledger document (M8) | none | old → new checksums of files already migrated |
| `check_only` | bool | `false` | dry run: decide the status and report, produce no output |
| `label` | string | none | written as `file` in the returned ledger entry; never opened or resolved |

## M3 Status, exit codes and precedence

| Status | Exit | Output | Meaning |
| --- | --- | --- | --- |
| `migrated` | 0 | the migrated bytes | the working record is valid under the target contract and was written |
| `unchanged` | 0 | none (M3.2) | nothing to migrate: the source is already at the target major, or is FHT |
| `refused` | 1 | none | the input cannot be migrated as given (M4) |
| (usage error) | 2 | none | the options are wrong (M6.4); not a status: the call fails |
| `needs-input` | 3 | none | the working record still violates the target contract; `needs[]` (M7) lists what to supply |

Exit 4 (the Tools-Python CLI's R13 limit outcome, `LIMIT_EXIT`) is not used by `migrate`: an
R13 limit (`LIMIT.consumer-integer`, only when the caller sets that limit) refuses the source
like any other limit (M4), exit 1.

### M3.1 Precedence

Decided in this order; the first that applies is the answer:

1. Options that are wrong on their own (malformed patch or ledger JSON, an unsupported operation,
   a reserved pointer, a ledger conflict, an options document over the limit): usage error (2).
   Nothing is read.
2. The input does not read, does not select, is invalid under its own contract, or (file input)
   its checksum does not verify, or the source contract is not migratable: `refused` (1). For a
   file input the whole input is read before this is decided (the checksum covers it).
3. The source is at the target major or is FHT: `unchanged` (0), subject to M10.3 when operations
   were given.
4. Operations that do not apply to this record (a pointer that does not resolve, a failed
   `test`): usage error (2).
5. The working record violates the target contract: `needs-input` (3).
6. Otherwise `migrated` (0).

A memory failure (`OutOfMemory`, M12) never hides an answer from steps 1 to 5 that is already
decided from bytes read before it; it follows the same ordering rule as `combine` (spec 017 T087).

### M3.2 `unchanged` output

The engine returns no output bytes for `unchanged`. The CLI then writes the input unchanged to
`-o OUT` or standard output (a byte copy, compression kept), so that a pipeline step always has a
file; `--in-place` touches nothing. `--check` writes nothing in every case.

## M4 Preconditions (refusal)

Migrate reads the input exactly as `verify` does for a file input (`Operation::Verify`, every
layer including the checksum) and as `validate` does for a metadata input, under the engine's
profile. Then:

| Condition | Code (M11) | Notes |
| --- | --- | --- |
| The engine's profile has no release whose contract for the header type is the target contract (`python`, `test-narrow`) | usage error `no-target` | checked before reading |
| Framing, YAML, selection, schema or family layer fails | `MIGRATE.source-invalid` | the source's own error diagnostics are returned with it |
| The checksum layer fails (R2, R3, R5) | `MIGRATE.checksum-mismatch` | the R3 (or R2/R5) diagnostic is returned with it. Never restamped. |
| A limit stops a layer (`LIMIT.*`) | `MIGRATE.source-invalid` | with the `LIMIT.*` diagnostic |
| The source contract is FHR 1 (rule V6, or any selection of an FHR 1 contract) | `MIGRATE.unsupported-source` | FHR 1 → 2 is out of scope (plan decision 12) |
| An FHGFF3 record carries FHGM models (`x-fhgm-models`) | `MIGRATE.fhgm-carrier` | no published FHGM contract covers an FHGFF3 2.0 carrier until C1 is decided on #330; the migration note says to keep carriers on FHGFF3 1.2 |
| Selection is V7 (a draft contract) | `MIGRATE.unsupported-source` | draft lanes are not migrated |

Warnings of the source (V5, V8, R11 warning, R14 warning, FHGFF3 directive) do not refuse; they
are returned in `source_warnings`.

A source whose citation is v1.0.0 but which states an earlier version (V3 selects v1.0.0, which
rejects `"2.1"`) is invalid under its own contract and is refused; the report's message says to
cite the earlier release (or raw-main) to migrate, or to fix the record by hand.

A metadata input has no file checksum: its `checksum` value describes the file it belongs to and
is neither verified nor changed (M5, `checksum-kept`).

## M5 Automatic changes

Applied to the record after the caller's operations (M6), in this order, each listed in
`changes[]` (M9) with its pointer, old and new value. Nothing else is changed.

| # | Kind (`changes[].kind`) | Applies when | Change |
| --- | --- | --- | --- |
| A1 | `schema` | the `schema` value is a FAIR-bioHeaders citation of the source's header type (raw-main of either repository name, a raw tag URL, a w3id URL; with or without the w3id trailing slash) | set to `https://w3id.org/fair-bioheaders/<fhr\|fhp\|fhgff3>/v1.0.0`. Any other FHR value (V5) is not changed: `needs` reason `schema-not-fair-bioheaders` (M7). |
| A2 | `schemaVersion` | always (migratable source) | set to the string `"3.0"` (FHR) or `"2.0"` (FHP, FHGFF3); written quoted (`'3.0'`) |
| A3 | `taxon-uri` | `/taxon/uri` is `https://identifiers.org/taxonomy:<digits>` with leading zeros, and the number is not all zeros | `https://identifiers.org/taxonomy:<digits without leading zeros>`. Reachable from valid sources: every FHR 2.x, FHP 1.x and FHGFF3 1.x contract has `^https://identifiers\.org/taxonomy:[0-9]+$`, which admits leading zeros; 3.0 requires `[1-9][0-9]*`. An all-zero number is not changed (`needs`, `taxon-uri-form`). No other taxon form is rewritten; in particular there is no `http` → `https` rule (no valid source can hold `http`, and a caller-supplied value is the caller's to fix: `taxon-uri-form`). |
| A4 | `parent-checksum` | a `/derivedFrom/N/checksum` whose decoded 32-byte digest equals a ledger entry's `old` digest (M8) | set to that entry's `new`. Matching is on the decoded digest, so a non-canonical spelling of the old checksum is matched too (the change records `"non_canonical": true`). |
| A5 | `header-rewritten` | file input | the header is written by `serialize::header` for the container (M5.1) |
| A6 | `checksum` | file input | the root `checksum` is recomputed over the migrated file (the `combine` stamp path) |
| A6' | `checksum-kept` | metadata input | the root `checksum` is kept as is, with warning `MIGRATE.checksum-not-recomputed`: combining the migrated metadata with its sequence (`bioheaders combine`) stamps the new checksum |

The record's key order is kept; a member the caller adds goes last in its object. Values are
never trimmed: a value with leading or trailing space is non-blank under 3.0 and is data. A
whitespace-only value is blank and is reported in `needs`, never deleted, because an absent
optional field and an empty one are different records.

### M5.1 How the header is written (A5)

The migrated header is the working record written by the engine's existing writer
(`serialize::header`, PyYAML's `SafeDumper` output, byte for byte), exactly as `combine` writes
one. That writer emits only plain, single-quoted and double-quoted scalars and block
collections. For FASTA (FHR, FHP) it double-quotes every string holding `>` or `@` and writes
each as `\x3E`/`\x40`. So, with no special-casing in migrate:

- **R11 markers in values** are escaped. Listed per value: `changes[]` kind `marker-escaped`
  with the pointer.
- **Block scalar indicators** (`>`, `>-`, `>+`, `|`, `|-`, `|+`) do not survive: the value the
  block scalar denotes (after YAML folding and chomping) is written as a quoted scalar with
  `\n` escapes where it has line breaks. The value is unchanged; only its spelling changes.
  Listed per value: kind `block-scalar-requoted` with the pointer and the indicator. This is
  the migration note's "write a folded block as a literal block or a quoted scalar", always
  choosing the quoted form, so the output never holds a raw `>` from YAML syntax.
- **YAML comments** in the header (`;~# ...`, or a trailing `# ...` on a `;~` line) are not
  kept: the writer has no comments. Each removed comment is listed: kind `comment-removed`
  with its 1-based header line and the comment text, and one warning `MIGRATE.comment-removed`
  per input. Comments are not part of the record (they are not in the metadata value and not
  in any JSON form), so this is not a metadata change; it is reported because a reader may
  care. A comment that held `>` or `@` would be an R11 error under 3.0 if kept raw.
- **Other spelling** (indentation, quoting style, flow collections, key spacing) becomes the
  writer's canonical form. This is not listed per item; `header-rewritten` records the old and
  new header line counts and byte lengths.

GFA and GFF3 headers are written by the same writer for their container (no `\x3E` escaping;
R11 does not apply to them). For a metadata input the YAML writer (`serialize::yaml`) or the
JSON writer (`serialize::json`) is used, matching the input format; R11 does not apply.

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
decompressed input, the GFF3 `##gff-version` line stays first and unchanged, and ordinary `;`
comment lines are not header lines and are kept wherever they are. The header lines use `\n`
(as `combine` writes them) whatever the payload's line endings are.

## M6 Caller operations (JSON Patch)

### M6.1 Engine form

An RFC 6902 array. Supported operations: `add`, `replace`, `remove`, `test`. `move` and `copy`
are a usage error (`unsupported-operation`): a value moved by the caller is a value the caller
can write with `add`. Each operation is an object with exactly the RFC's members (`op`, `path`,
and `value` for `add`/`replace`/`test`); an unknown member is a usage error (`bad-operation`).

- Pointers follow RFC 6901 (`~0` = `~`, `~1` = `/`); `-` appends to an array (`add` only). The
  root pointer `""` is a usage error (`reserved-pointer`): migrate is not a record replacement.
- Values are read with the engine's JSON reader: exact numbers, duplicate keys refused (R8),
  non-finite numbers refused (R13).
- `test` compares by value: objects by members (order ignored), arrays by order, numbers by
  exact value (`1` equals `1.0`), strings by code points.
- Operations apply in order to the source record, before any automatic change, and atomically:
  if one fails, none applies and the call is a usage error (`pointer-not-found`, `test-failed`).

### M6.2 Reserved pointers

- `/schemaVersion` (and anything under it): migrate owns it (A2). Usage error
  `reserved-pointer`.
- `/checksum` for a file input: migrate owns it (A6). For a metadata input the caller may set
  it (A6' keeps it otherwise).
- `/schema` is allowed. A2's rule then applies to the patched value: an FHR V5 record whose
  `schema` the caller replaces with a FAIR-bioHeaders URL migrates; otherwise it stays in
  `needs`.
- `/derivedFrom/N/checksum` is allowed; a value the caller sets is not replaced by the ledger
  unless it equals a ledger `old`.

### M6.3 CLI form (`bioheaders migrate`)

| Option | Becomes |
| --- | --- |
| `--set POINTER=VALUE` | `replace` when POINTER resolves, else `add`; VALUE is a string (everything after the first `=`, kept exactly) |
| `--set-json POINTER=JSON` | the same with a JSON value (`--set-json /metadataAuthor/-='{"name":"A. Person"}'`) |
| `--remove POINTER` | `remove` |
| `--patch FILE` | the operations of an RFC 6902 document (`-` for standard input) |

`--patch` operations come first, then `--set`/`--set-json`/`--remove` in command-line order.
Because `--set` picks `replace` or `add` against the source record, it never inserts into the
middle of an array by accident (an RFC `add` at `/genomeSynonym/0` inserts; `--set` replaces).

### M6.4 Usage errors

A usage error is a failed call, not a status: `MigrateError::Usage { code, pointer, message }`
in Rust, `FH_E_ARG` in the C ABI, a `ValueError` in PyO3, `FH_E_ARG` with the code in the error
document in Wasm, exit 2 in the CLI. The codes (append-only, M11.2): `bad-options`,
`bad-operation`, `unsupported-operation`, `reserved-pointer`, `pointer-not-found`,
`test-failed`, `bad-ledger`, `ledger-conflict`, `unsupported-container`, `no-target`,
`already-current`.

## M7 Needs input

After M6 and M5 the working record is validated under the target contract with the engine's
ordinary schema and family checks. Each remaining error becomes one entry of `needs[]` and one
`MIGRATE.needs-input` diagnostic (error) at the same pointer. Migrate never changes these fields.
If `needs[]` is not empty the status is `needs-input`, nothing is written, and no ledger entry
is returned.

A need:

```json
{
  "pointer": "/taxon/uri",
  "reason": "taxon-uri-missing",
  "code": "SCHEMA.fhr",
  "message": "'uri' is a required property",
  "suggestions": [
    [{"op": "add", "path": "/taxon/uri",
      "value_hint": "an accepted taxon URL, e.g. https://identifiers.org/taxonomy:<taxid>"}]
  ],
  "cli": ["--set /taxon/uri=<taxon URL>"]
}
```

- `code` is the underlying diagnostic's registry code (`SCHEMA.fhr`, `P1.schema`, `G2.schema`,
  `R4.non-canonical-checksum`, ...); `message` is the engine's message (not part of the
  contract).
- `suggestions` is a list of alternatives; each alternative is a list of operations that
  together resolve the need. An operation has `value` when migrate can compute it, else
  `value_hint` (prose, not a value; never applied). Applying a suggestion that has only `value`
  members is always safe to automate; one with `value_hint` needs a person.
- `cli` gives the same alternatives as `bioheaders migrate` options.
- Entries are ordered by pointer (RFC 6901 code-point order), then by reason.

Reasons (append-only, M11.2). The mapping from a target-contract error to a reason is by the
failing keyword and the instance location; anything not in the table is `schema-error`.

| Reason | Target-contract error | Suggestions |
| --- | --- | --- |
| `blank-value` | `minLength`/non-blank pattern on a required string (`/genome`, `/proteome`, `/annotation`, `/version`, a software or source `name`) or an optional one (`/taxon/name`) | `replace` with `value_hint`; for an optional field also `remove` |
| `blank-item` | a blank string list item (`/genomeSynonym/N`, `/instrument/N`, `.../commandLineOption/N`, `/identifier/N` after its prefix), or the legacy FHR `assemblySoftware` string | `remove` the item; or `replace` with `value_hint` |
| `empty-author-list` | `minItems` on `/metadataAuthor` or `/assemblyAuthor` | `add` at `<list>/-` of `{"name": ...}` (`value_hint`) |
| `author-name-missing` | `required: name` on an author | `add` at `<author>/name` (`value_hint`) |
| `taxon-uri-missing` | `required: uri` on `/taxon` | `add /taxon/uri` (`value_hint`) |
| `taxon-uri-form` | the `taxon.uri` pattern (an unlisted form, `taxonomy:0`) | `replace /taxon/uri` (`value_hint` listing the accepted forms) |
| `author-id-name-type` | the `nameType` `if`/`then` (ORCID on `Organizational`, ROR on `Personal`) | `remove <author>/uri`; or `replace <author>/uri` with the right kind of identifier (`value_hint`); or `replace <author>/nameType` with the other value (`value`) |
| `link-form` | the R14 link pattern on a link field | `replace` (`value_hint`: ASCII, percent-encoded, punycode host); or `remove` |
| `schema-not-fair-bioheaders` | FHR `schema` pattern (a V5 value that A1 does not rewrite) | (a) keep the old value as a link: `add /relatedLink/-` (or `add /relatedLink` with a one-item array when absent) with `value` = the old value, and `replace /schema` with `value` = the v1.0.0 URL; (b) drop it: `replace /schema` with the v1.0.0 URL. Never applied by migrate (plan decision 6). |
| `parent-checksum-non-canonical` | the canonical pattern on `/derivedFrom/N/checksum`, no ledger entry | `replace` with `value` = the canonical spelling of the same digest, with the warning text that the parent may since have been migrated (then its new checksum is the right value) |
| `number-not-representable` | M5.2 | `replace` with `value` = the written value |
| `root-checksum-non-canonical` | metadata input only: the canonical pattern on `/checksum` | `replace` with `value` = the canonical spelling; or combine the metadata with its sequence |
| `schema-error` | any other target-contract error | none; the message explains |

A migrated output never needs R11, R14-warning or R4 handling of its own: A5 escapes markers,
links that fail the pattern are needs, and A6 writes a canonical checksum.

## M8 Parent checksums and the ledger

Migrating a file changes its checksum, and files derived from it name the old one
(`derivedFrom[].checksum`). Parents are migrated first; the ledger carries their new checksums
to the children.

Document (`--ledger FILE`; the `ledger` option):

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
- Two entries whose `old` digests are equal and whose `new` differ: usage error
  `ledger-conflict`. Identical entries are one entry.
- A `migrated` file input returns `ledger_entry` = `{file: label, header_type, old: verified
  source checksum, new: stamped checksum}`. The CLI appends it to `--ledger FILE` (creating
  the file; rewriting it atomically; skipping an identical entry) unless `--ledger-read-only`.
  `needs-input`, `refused`, `unchanged` and `--check` append nothing. A metadata input
  returns no entry (its checksum was not recomputed).
- For each `derivedFrom[N].checksum` of the working record:
  - equal (by digest) to a ledger `old`: replaced (A4);
  - equal to a ledger `new`: already updated; nothing;
  - otherwise: kept, with warning `MIGRATE.parent-unmapped` at the pointer ("the parent may have
    been migrated; migrate it first and pass --ledger"), with or without a ledger. A
    non-canonical unmatched value is a need instead (`parent-checksum-non-canonical`).
- One hop only: an entry's `new` is not looked up again as an `old`. A 3.0 parent is
  `unchanged`, so a chain cannot arise from migrate alone.

Order for a set of files: every FHR file, then FHP and FHGFF3 files whose parents are all FHR,
then FHP files derived from FHP files, parents before children. Ordering a directory is a host
convenience (not in this slice); the engine handles one file per call. `bioheaders verify-links`
after migration checks the result against the migrated parents.

## M9 The result document (`report_version` 1.0)

The same document from every binding and from `bioheaders migrate --report FILE` (standard error
when `--report` is not given and the output goes to standard output; standard output for
`--check`). Keys are `snake_case`, like every engine result document; diagnostics have the
existing flattened form (`severity`, `code`, `rule`, `layer`, `message`, `header_line`,
`byte_offset`, `byte_len`, `json_pointer`). Every key is always present (null when it does not
apply); keys are only ever added (M11.3).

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
  "provenance": {"engine_version": "0.11.0", "profile_id": "family-1", "bundle_id": "…", "spec_commit": "…"}
}
```

(`…` abbreviates in this document only.)

| Key | Meaning |
| --- | --- |
| `status` | M3 |
| `source` | the selection of the source; null when it did not select |
| `target` | null unless the source is migratable |
| `checksum` | `before`: the stated checksum; `verified`: the checksum layer passed (always false for metadata); `after`: the stamped checksum (`migrated` file input only) |
| `changes[]` | in application order: caller operations (`kind: "operation"`, `op`, `pointer`), then M5 A1 to A6 and the M5.1 items. `from`/`to` are JSON values. |
| `needs[]` | M7 |
| `source_warnings[]` | warnings the source carried (not repeated in `warnings`) |
| `warnings[]` | migrate's own (`MIGRATE.parent-unmapped`, `MIGRATE.comment-removed`, `MIGRATE.checksum-not-recomputed`) and any warning of validating the output under the target contract |
| `diagnostics[]` | errors: the refusal (`MIGRATE.*` and the source's errors) or one `MIGRATE.needs-input` per need |
| `ledger_entry` | M8 |
| `output_bytes` | bytes of output (`migrated`), else 0 |

The output bytes themselves are the result's data (bindings) or the output file (CLI), never in
the document. A `--check` run reports what a real run would, with `output_bytes` the size that
would be written and `checksum.after` the checksum that would be stamped (`check_only` still runs
both hashes).

## M10 Invariants (tested)

1. **Validity**: `migrated` ⇒ the output verifies (every layer) under v1.0.0 with the engine's
   default profile, and its selection is the target contract.
2. **Payload identity**: `migrated` ⇒ `strip(output) == strip(decompress(input))`.
3. **Idempotence**: `migrate(output)` is `unchanged` with no warnings of its own. Running the
   same call twice on the same input gives the same bytes and the same document (no clock, no
   randomness, no environment). With operations, an `unchanged` source accepts them only if
   applying them to it changes nothing (they act as tests: rerunning a successful
   `--set ... ` command line is `unchanged`, exit 0); otherwise usage error `already-current`
   (exit 2): migrate is not an editor; use `combine`.
4. **No laundering**: a file whose checksum does not verify is never `migrated`, whatever the
   options; nor is a file invalid under its own contract.
5. **No invention**: every difference between the source record and the output record is in
   `changes[]` and is either a caller operation or one of A1 to A4/A6.
6. **No partial output**: on any status but `migrated`, and on any error, the path variant
   leaves no output file (temporary file beside it, renamed only on success, as
   `combine_path`); `--in-place` leaves the input untouched.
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
| `MIGRATE.fhgm-carrier` | Error | Model | M4: FHGFF3 carrying `x-fhgm-models` |
| `MIGRATE.needs-input` | Error | Schema | M7: one per need |
| `MIGRATE.input-changed` | Error | Checksum | M12: the input differed between the two passes |
| `MIGRATE.parent-unmapped` | Warning | Model | M8 |
| `MIGRATE.comment-removed` | Warning | Yaml | M5.1 |
| `MIGRATE.checksum-not-recomputed` | Warning | Checksum | M5 A6' |

Tasks T054 listed `unsupported-source`, `needs-input`, `parent-unmapped`, `checksum-mismatch`;
this contract adds the other five.

### M11.2 Other closed vocabularies (append-only)

Kept as `&'static str` enums with `as_str()`, snapshotted in `diagnostics.snapshot.json` under
their own keys, and never renamed: `status` values (M3), usage error codes (M6.4), `needs[].reason`
(M7), `changes[].kind` (M5, M5.1, `operation`). A consumer must treat an unknown value as
"something else" (the Rust enums are `#[non_exhaustive]`).

### M11.3 `report_version`

`"1.0"` for this document. Adding a key or a vocabulary value is not a version change. Removing
or retyping a key, or changing a value's meaning, is a new major (`"2.0"`), which needs a toolkit
major after 1.0 (docs/STABILITY.md).

## M12 Memory, streaming and the never-trap rule

| Variant | Held in memory | Bound |
| --- | --- | --- |
| `migrate_bytes` (file) | the input, the output (one buffer, sized as `combine_value` sizes it), the header and record | header ≤ `header_bytes` (1 MiB) and `header_lines`; record ≤ `yaml_nodes`, `yaml_depth`, `scalar_bytes`; gzip input ≤ `in_memory_decompressed_bytes` |
| `migrate_bytes` (metadata) | the input, the record, the output | `metadata_bytes` (64 MiB) and the YAML limits |
| `migrate_path` | the header, the record, the options, buffers | independent of the payload's size (two streaming passes) |
| `migrate_stream` | the same; plus one call's output | the output budget, as `CombineStream::with_output_budget` |
| options | the patch and the ledger documents | each ≤ `metadata_bytes`; operation values count toward the working record's `yaml_nodes` |

The working record and the written header are checked against the same limits as a read
record: a working record that the operations push over a limit is refused with the `LIMIT.*`
diagnostic (`MIGRATE.source-invalid` is not used for it; the `LIMIT.*` code stands alone,
status `refused`).

**Two passes for files.** Pass 1 reads the whole input once: it frames the header, reads and
selects the source record, decides the working record and the new header (with the placeholder
checksum), and feeds the covered bytes to two hashers, the old coverage (to verify the stated
checksum) and the new (`lead + new header + body`). At the end of pass 1 the status is decided
(M3.1). Only `migrated` has a pass 2, which writes `lead + new header (with the new checksum) +
body` from a second read of the input, and checks that a keyed digest and the length of the
stripped stream equal pass 1's (else `refused`, `MIGRATE.input-changed`), as `combine_path`
does. `migrate_bytes` runs both passes over the buffer; `check_only` runs pass 1 only.

**Wasm and the bindings never trap on input.** As for every engine operation since Wasm
interface 0.10: every allocation that scales with the input or the result is fallible; running
out is `MigrateError::OutOfMemory` (C `FH_E_RANGE`, Python `MemoryError`, Wasm `FH_E_RANGE`), never an
abort, and the instance stays usable; result documents over the host's cap are refused by the
host before allocation (`FhCore.MAX_RESULT_JSON_BYTES`). The only traps left are those the Wasm
contract already documents (the allocator's emergency block spent with under about 1 KiB free).
`needs[]`, `changes[]` and `diagnostics[]` are bounded by the record's node count, so the
document is bounded by the limits above.

## M13 API

### M13.1 Rust (`fair-bioheaders-tools`, new module `migrate.rs`)

```rust
/// Options of one migration.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct MigrateOptions {
    pub operations: Vec<PatchOperation>,
    pub ledger: Ledger,
    pub check_only: bool,
    pub label: Option<String>,
}

impl MigrateOptions {
    /// Parse the bindings' options document (M2). Errors are usage errors.
    pub fn from_json(engine: &Engine, json: &[u8]) -> Result<MigrateOptions, MigrateError>;
}

#[derive(Clone, Debug, PartialEq)]
pub enum PatchOperation {
    Add { path: Pointer, value: Value },
    Replace { path: Pointer, value: Value },
    Remove { path: Pointer },
    Test { path: Pointer, value: Value },
}

/// Parse an RFC 6902 document (subset, M6.1).
pub fn parse_patch(engine: &Engine, json: &[u8]) -> Result<Vec<PatchOperation>, MigrateError>;

#[derive(Clone, Debug, Default)]
pub struct Ledger { /* entries keyed by decoded old digest */ }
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

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum MigrateError {
    /// M6.4; exit 2.
    Usage { code: UsageCode, pointer: Option<String>, message: String },
    /// M12; never an abort.
    OutOfMemory(String),
    /// I/O, invalid argument, internal.
    Engine(EngineError),
}

impl Engine {
    pub fn migrate_bytes(&self, container: Container, input: &[u8], options: &MigrateOptions)
        -> Result<Migration, MigrateError>;
    /// Two passes over `input`; writes `output` (temporary file beside it, renamed on
    /// `Migrated` only). `output: None` is a check. `output == input` is the in-place mode.
    pub fn migrate_path(&self, container: Container, input: &Path, output: Option<&Path>,
        options: &MigrateOptions) -> Result<Migration, MigrateError>;
    /// The push form (M12): `hash` × n, `end_hash`, then (when `Write`) `write` × n, `finish`.
    pub fn migrate_stream(&self, container: Container, options: MigrateOptions)
        -> Result<MigrateStream, MigrateError>;
}

impl MigrateStream {
    pub fn with_output_budget(self, bytes: usize) -> MigrateStream;
    pub fn hash(&mut self, chunk: &[u8]) -> Result<(), MigrateError>;
    /// `Write` when the status is `Migrated` and not `check_only`; otherwise `Done(Migration)`.
    pub fn end_hash(&mut self) -> Result<MigratePhase, MigrateError>;
    pub fn write(&mut self, chunk: &[u8], out: &mut Vec<u8>) -> Result<usize, MigrateError>;
    pub fn finish(&mut self, out: &mut Vec<u8>) -> Result<Migration, MigrateError>;
}
```

`Change`, `Need`, `Target`, `UsageCode` and `MigratePhase` carry the M5, M7, M6.4 and M12
fields. All public enums are `#[non_exhaustive]` from the start (docs/STABILITY.md); every call
runs under `engine::guard` (panic containment) like `combine`.

### M13.2 Bindings (P10 to P12; summarised, each binding's contract doc is normative)

| Binding | Calls |
| --- | --- |
| C ABI 0.8 | `fh_engine_migrate_bytes(engine, container, input, len, options_json, options_len, fh_migrated **out)`, `fh_engine_migrate_file(engine, container, in_path, out_path /* NULL = check */, options_json, options_len, fh_migrated **out)`; `fh_migrated_status`, `fh_migrated_output(const uint8_t **, size_t *)`, `fh_migrated_report_json`, `fh_migrated_free`. Usage error: `FH_E_ARG` with the code in `fh_last_error`. |
| PyO3 | `Engine.migrate(data, container, operations=None, ledger=None, check=False, label=None) -> dict` (the M9 document plus `output: bytes \| None`); `Engine.migrate_path(input, output=None, container="auto", ...)`. `operations` and `ledger` take Python lists/dicts or JSON text. |
| Wasm 0.12 | `fh_migrate_bytes(e, c, p, n, opts_p, opts_n)` (result document; data = output); `fh_migrate_stream_new(e, c, opts_p, opts_n)`, `_hash(s, p, n)`, `_hash_end(s)` (`{"progress": "write" \| "done"}`, with the document when done), `_write(s, p, n)`, `_finish(s)`. JS `engine.migrate(...)`, `engine.migrateStream(...)`; Java `FhEngine.migrate(...)`. |

### M13.3 CLI (`bioheaders migrate`, Tools-Python H1; JS and Java hosts mirror it)

```text
bioheaders migrate INPUT [-o OUT | --in-place] [--check] [--type fasta|gfa|gff3|yaml|json]
                   [--set P=V]... [--set-json P=J]... [--remove P]... [--patch FILE]
                   [--ledger FILE [--ledger-read-only]] [--report FILE]
```

- `INPUT` `-` is standard input; the CLI spools it to a temporary file for the two passes.
- Without `-o`/`--in-place` the output goes to standard output and the report to standard error.
- `--in-place` and `-o` together, or `--in-place` with `-`: usage error.
- Human summary on standard error unless `--report -` takes it: the status, each change on one
  line, each need with its `cli` alternatives.

## M14 Test matrix

### M14.1 Unit (P8, `migrate.rs`)

| Area | Cases |
| --- | --- |
| JSON Patch | RFC 6902 appendix A cases for `add`/`remove`/`replace`/`test` (A.1–A.8, A.10, A.13–A.16 where they use these ops); `move`/`copy` refused; `-` append; `~0`/`~1`; root pointer refused; atomic failure (second op fails ⇒ record untouched); `test` number equality `1` vs `1.0`; duplicate keys in a value refused |
| Reserved pointers | `/schemaVersion`, `/schemaVersion/x`, `/checksum` (file) refused; `/checksum` (metadata) allowed; `/schema` allowed |
| `--set` mapping | resolves ⇒ `replace`; absent member ⇒ `add`; array index never inserts |
| A1 | raw-main FHR and FAIR-bioHeaders repository names, raw tag URL, w3id with and without trailing slash, FHP/FHGFF3 citations; V5 value untouched + `schema-not-fair-bioheaders` with both alternatives; caller `replace /schema` then migrates |
| A2 | always the quoted string; `"2.1"` → `'3.0'` written |
| A3 | `taxonomy:09606` → `9606`; `taxonomy:0`/`000` → need `taxon-uri-form`; caller-supplied `http://identifiers.org/...` not rewritten → need `taxon-uri-form`; other forms untouched |
| A4 / ledger | exact match; non-canonical spelling of `old` matched (`non_canonical: true`); value equal to `new` untouched, no warning; unmatched ⇒ `MIGRATE.parent-unmapped`; unmatched non-canonical ⇒ need; conflict ⇒ usage error; identical duplicate entries accepted; `bad-ledger` on non-canonical `old` |
| Needs mapping | one fixture per M7 row; exact pointer, reason, `code`, suggestion ops; ordering |
| Numbers | M5.2: a 20-digit decimal ⇒ need with the written value; integers of 5,000 digits pass exactly |
| Values not trimmed | `" a "` kept; `"   "` ⇒ `blank-value`, not removed; U+FEFF-only ⇒ blank (shared `is_schema_space`); U+200B-only ⇒ non-blank (as the schema) |

### M14.2 Files and streams (P9)

| Area | Cases |
| --- | --- |
| R11 | the C-V100 vector `fasta-schema-raw-main-version-2-1-raw-record-markers` migrates with two `marker-escaped` and the output has no raw `>`/`@` on any `;~` line; a folded `>-` documentation value (the shape of `fasta-fhr3-folded-scalar-indicator`, but stating `2.1`) ⇒ `block-scalar-requoted`, value identical; literal `|` too; a `;~# QC by @alice` comment and a trailing comment ⇒ `comment-removed` ×2 and the warning; an ordinary `;` line with `>` before the header (shape of `fasta-fhr3-comment-record-markers`) kept byte for byte; GFA/GFF3 values with `>` not escaped |
| Checksum | stated checksum wrong in header ⇒ refused `MIGRATE.checksum-mismatch`; payload byte flipped ⇒ refused; header value changed without restamp ⇒ refused; two checksum lines (R2) ⇒ refused; never `migrated` for any of them under any options |
| Compression | gzip and BGZF input ⇒ plain output, same `strip`; truncated gzip ⇒ refused (R1 code) |
| GFF3 | `##gff-version` line kept first; FHGFF3 with `x-fhgm-models` ⇒ refused `MIGRATE.fhgm-carrier` |
| Unchanged | FHR 3.0, FHP 2.0, FHGFF3 2.0, FHT 1.0 inputs ⇒ `unchanged`, no output; with a no-op `--set` ⇒ `unchanged`; with a changing op ⇒ `already-current` |
| Refused sources | FHR 1 (V6 and v0.3.x citations) ⇒ `unsupported-source`; FHT draft (V7) ⇒ `unsupported-source`; v1.0.0 URL stating `"2.1"` ⇒ `source-invalid` |
| Path variant | output on success only; `needs-input` leaves no file; in-place rename; output equal to input without `--in-place` refused; input changed between passes ⇒ `MIGRATE.input-changed` (test hook as in `combine_path`) |
| Stream | chunk sizes 1, 7, 64 KiB, whole; output budget 1 byte and 64 KiB; same bytes and document as `migrate_bytes` |
| Limits / OOM | header at `header_bytes` after migration growth (escapes add 3 bytes each) ⇒ `LIMIT.header-bytes`, refused; fault injection of the output allocation ⇒ `OutOfMemory` after (not before) a refusal the input already decides |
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
  - Then the sweep supplies values: for each need whose first alternative has only `value`
    members it applies them; for the others it uses fixed test values per reason (taxon
    `https://identifiers.org/taxonomy:9606`, author `{"name": "Test author"}`, link
    `https://example.org/`, remove for blank items) and reruns: the status must be
    `migrated`, with the invariants above.
- **valid vector, already at the target major or FHT**: `unchanged`.
- **valid vector, FHR 1 or draft**: `refused`, `MIGRATE.unsupported-source`.
- **invalid vector**: `refused` (`MIGRATE.source-invalid` or `MIGRATE.checksum-mismatch`, or
  `unsupported-source`), never `migrated` or `needs-input` (no laundering).
- **JSON-LD and microdata vectors**: usage error `unsupported-container` from the API's
  container mapping (counted, not skipped).

Every vector is accounted for in the receipt, as the corpus harness requires (a missing corpus
fails, never skips). The ledger chain is tested with the corpus's canonical-parent vectors
(`fhp-fasta-schema-canonical-raw-main-canonical-parent`,
`fhgff3-schema-raw-main-canonical-parent`) and a generated FHR parent whose checksum they cite:
FHR migrated with a ledger, then each child: its `derivedFrom/0/checksum` is the parent's new
checksum and `verify-links` with the migrated parent reports a match.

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
`marker-escaped` (`/documentation`, 2), `block-scalar-requoted` (`/documentation`, `>-`),
`comment-removed` (line 8, `# curated by @alice`), `header-rewritten`, `checksum`. Warnings:
`MIGRATE.comment-removed`. Source warnings: `V8.earlier-major`, `R11.record-marker`. The ledger
gains `{file: "genome.fhr.fa", header_type: "FHR", old: "F7Y4…Y0c=", new: "kz1v…0Hg="}`. (Whether
`version` is written plain or quoted is the writer's rule, the same as `combine`'s: `1.0.0`
does not read as another type, so it is plain. The value is the same string.)

### M15.2 A missing `taxon.uri` (exit 3, then 0)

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
`out.fa` is `unchanged` (M10.3: the operations change nothing there).

### M15.3 Parent first, then the derived file (ledger)

```console
$ bioheaders migrate genome.fhr.fa -o v3/genome.fhr.fa --ledger ledger.json      # exit 0, entry appended
$ bioheaders migrate proteins.fhp.fa -o v3/proteins.fhp.fa --ledger ledger.json  # exit 0
$ bioheaders verify-links v3/proteins.fhp.fa v3/genome.fhr.fa                      # matched
```

The FHP report lists `{"kind": "parent-checksum", "pointer": "/derivedFrom/0/checksum",
"from": "F7Y4…Y0c=", "to": "kz1v…0Hg="}`. Without `--ledger`, the FHP file still migrates
(exit 0) with `MIGRATE.parent-unmapped` at `/derivedFrom/0/checksum`, and `verify-links`
against the migrated genome reports `not matched`.

### M15.4 A tampered file (exit 1)

A one-byte change in the sequence of a valid FHR 2.1 file: status `refused`, diagnostics
`MIGRATE.checksum-mismatch` and `R3.checksum-mismatch`, nothing written, no ledger entry, even
with `--set` options and even when the record also needs input (M3.1 step 2 comes first).

### M15.5 A non-FAIR-bioHeaders `schema` (exit 3)

FHR record with `schema: https://example.org/my-profile.json` (V5; FHR 2.1 valid with the V5
warning). Need `schema-not-fair-bioheaders` at `/schema`, two alternatives:

```text
--set-json /relatedLink/-='"https://example.org/my-profile.json"' --set /schema=https://w3id.org/fair-bioheaders/fhr/v1.0.0
--set /schema=https://w3id.org/fair-bioheaders/fhr/v1.0.0
```

(The first uses `add /relatedLink` with a one-item array when the record has no `relatedLink`.)

### M15.6 Metadata YAML (exit 0, checksum kept)

`bioheaders migrate genome.fhr.yaml -o genome.v3.fhr.yaml`: the YAML is rewritten by the YAML
writer with A1 to A3; `checksum` is kept with `MIGRATE.checksum-not-recomputed`; no ledger
entry. `bioheaders combine genome.v3.fhr.yaml genome.fa` then stamps the 3.0 checksum.

## M16 Decisions (2026-12-21)

Taken under the maintainer's standing mandate on the first review of this contract (Adam may
still override):

1. Header YAML comments are dropped and each is reported (M5.1).
2. Every block scalar, literal `|` included, is rewritten as a quoted scalar: one writer (M5.1).
3. An FHGFF3 record carrying `x-fhgm-models` is refused (`MIGRATE.fhgm-carrier`) until FHGM C1
   is decided on #330; the message says so and says to keep the carrier on FHGFF3 1.2 (M4).
4. A source citing v1.0.0 but stating an earlier version is refused (`MIGRATE.source-invalid`, M4).
5. Operations on an already-current record act as tests: no change ⇒ `unchanged`, any change ⇒
   usage error `already-current`, exit 2 (M10.3).
6. On `unchanged` the CLI copies the input to `-o` (M3.2).
7. Metadata-only migration keeps `checksum` and warns `MIGRATE.checksum-not-recomputed` (M5 A6').
8. A decimal the writer would round is needs-input, `number-not-representable` (M5.2).
9. The result document uses `snake_case` keys and `report_version` (M9).
10. Migrate uses exit codes 0/1/2/3 only (M3).
11. No `http` → `https` taxon normalisation (unreachable from valid sources). The leading-zero
    fix stays: the FHR 2.x, FHP 1.x and FHGFF3 1.x taxon pattern `[0-9]+` admits leading zeros,
    so a valid source can hold one (M5 A3).

## M17 Out of scope for P8/P9

- Reading parents (`--parent OLD=NEW` sugar that builds a ledger) and directory migration in
  dependency order: host conveniences, later.
- JSON-LD and microdata writers.
- FHR 1 → 2 migration; FHT and FHGM migrations; FHGFF3 2.0 FHGM carriers (C1).
- Keeping YAML comments or block scalar styles (M5.1; would need a byte-preserving YAML editor).
