# Research: W6 slice C — FHGM model checks

## R1. The reference

Tools-Python `3380f95`, `bioheaders/fhgm.py` (1,106 lines; this repository's `bioheaders/fhgm.py` is byte-identical). Run with Python 3.13.14, PyYAML 6.0.4, `jsonschema` 4.26.0 (the lock pins 4.25.1; `_keywords.py` and `json_path` are identical) and `rfc3987` 1.3.8.

`check_models(data, predecessors)` runs in this order:

1. `FHGMReport()`, whose label needs `active_entry()`, so an unknown selection refuses even when the gate is closed.
2. The gate.
3. The V7 replay warning and the digest-checked pinned bytes.
4. `parse_snapshot`. Framing and header-line decoding raise. A YAML or non-object header is a B1 refusal.
5. `released_verdict`, which is header selection, not K1.
6. `cli.checksum`. Its `ValueError` leaves the model `not-run` with no rule. A stale checksum is a B1 reject.
7. `check_snapshot`: K1 base selection, B1 base schema, the K1 transport overlay, K1 records, K2 per record, then K3, K4 and K5.
8. Predecessors, each through `check_snapshot`.
9. K6.

A refusal still reports the base the citation selects and the declared record count.

## R2. Python semantics kept

- Errors are `sorted(validator.iter_errors(x), key=lambda e: str(e.path))`, a stable sort of `jsonschema`'s iteration order by the `repr` of the `deque` path. The first error is reported as `error.json_path` and `error.message` (raw `jsonschema` text, not `validation_message`).
- The engine ranks Rust errors by the existing Python iteration-order walk (`schema::Order`). It sorts by `py_deque_repr`, and `schema::python_error` gains a `raw` mode: `jsonschema`'s own `additionalProperties`/`not` texts and `minProperties`.
- `json_path` quotes a key that is not `^[a-zA-Z][a-zA-Z0-9_]*$` (`$['x-fhgm-models']`). The shared `schema::json_path` now does too. W3's parity has no such path, and its 2,170 entries are unchanged.
- `shown(value)` is `repr`, and a refused selection is `repr` of `repr`.
- The contract checker is `draft_validator`: the header corrections plus `format: uri`, which is `rfc3987` `URI` when that is installed. It is installed in the reference environment (`jsonschema[format]`).

## R3. The manifest

`parity/generate_fhgm_parity.py` writes `crates/fair-bioheaders-tools/tests/corpus/fhgm-parity.json`. It is reproducible: regenerated twice, the bytes are identical. Inputs are embedded, gzip and base64, keyed by SHA-256.

| Family | Entries | Calls |
| --- | --- | --- |
| `suite` | 368 | The 92 vectors of the pinned suite, sealed and as the runner's digest-checked 1.2 twin, with their context predecessors, under both selections. |
| `toolkit` | 136 | The `tests/fhgm_test.py` carriers, built with its helpers. |
| `mutation` | 1,118 | Citations by version, model arrays, base failures, every record field, 64 URIs in 3 positions, identity, inventory, references, history, framing, YAML and checksum. |
| `lane` | 35 | Gate values by selection, and the selection values. |

What is constant for a selection is stored once under `selections`: the contract row, disclosure, label, feature reason and replay warning. For entries outside `toolkit` and `lane`, report text is omitted after the generator asserts that it is `render(layers)`, a copy of `FHGMReport.lines`.

Outcomes:

- 423 `pass`;
- B1 140, K1 106, K2 630, K3 38, K4 86, K5 50 and K6 76 rejects;
- not-run: K4 60, K3 6, K1 2, B1 2, and 4 with no rule;
- 34 raised: 20 `FHGMLaneError`, 10 `ValueError`, 2 `UnicodeDecodeError` and 2 `TypeError`.

## R4. Divergences (pinned by name and shape)

- **ECMA `\s` in K2 text fields** (16 entries, decision 9). For a field starting with U+001C or U+FEFF, `^\S` and the `not` pattern swap roles. Both reject under K2, and only the message differs.
- **ECMA `\s` in an accession** (24 entries, decision 9; review round 1). `^\S+$` decides the verdict:
  - At B1 through the base schema's `genomeReference.accession` (and the header layer), and at K2 in the record's.
  - U+0085 and U+001C–U+001F: the reference rejects and the engine passes that rule.
  - U+FEFF: the reverse.
- **Non-string keys** (12 entries).
  - **At the top level (2).** PyYAML reads `1: a`, and the reference raises `TypeError` in its pattern matching, outside the report. The engine's reader refuses it as every released command does, giving B1 "cannot be read".
  - **Below it (10; review round 1).** The reference reads the key as data: an `x-` value passes, a record or `genomeReference` gives a K2 `additionalProperties` reject, and a base object gives B1. The engine's reader refuses it at any depth.
  - This is W0 reader behaviour, raised on #214 as a decision.
- **A plain-scalar U+FEFF in a header value** (4 entries; review round 1). PyYAML reads it. The engine refuses it under the U+FEFF ruling (#214 comment 7358197481). Quoted and escaped forms match the reference.
- **A predecessor the reference cannot read** (2 entries, part 3). The reference raises `ValueError` from the predecessor's checksum. The engine does not read predecessors yet.

## R4b. Part 2 (K3–K5)

- Six new entries (`k3-unicode-after-15-1-*`) pair a character assigned after Unicode 15.1 with its canonical decomposition, as the engine's normalisation data reads it. There are three pairs, under both selections. The reference passes them; the engine rejects under K3. They are pinned as `NewerUnicode`. I found them by probing every code point whose NFD differs under `unicode-normalization` 0.1.26 but not under Python's `unicodedata` 15.1.0. All 20 such code points are unassigned in 15.1.
- Every other K3, K4 and K5 outcome in the manifest matches exactly. That covers 38 K3 rejects, 86 K4 rejects, 60 K4 `not-run` and 50 K5 rejects. The unported count falls from 729 to 501, and those 501 entries are the ones the reference carries to K6 or into a predecessor.

## R5. Not done here

- K3, K4 and K5: done in part 2.
- K6 and predecessor snapshots, per-snapshot evidence and pointer lines: part 3. The manifest already holds their entries.
- Exports. ABI/PyO3 exposure and Tools-Python routing are agreed on #214 after W3's ABI 0.4 settles.
