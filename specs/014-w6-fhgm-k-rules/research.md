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

- **NFC and the Unicode version.** `unicode-normalization` 0.1.26 carries Unicode 18.0, and K3 follows it deliberately (Adam's decision on #275). The reference's `unicodedata` is its interpreter's: 15.1.0 here, recorded in the manifest. Compared over all code points:
  - **Decompositions:** 20 differ. All are unassigned in 15.1, and I found them with a code-point probe.
  - **Combining classes:** 80 more differ, as the review found (e.g. U+05C8, U+0897, U+1ACF–U+1AF0, U+10D69–U+10D6D, U+10ECB).

  For those code points, K3 can make two spellings one ID where the reference keeps them apart. A brief detour pinned the crate to `=0.1.23` (Unicode 15.1.0), which removed all 100 differences. It was reverted at Adam's direction, and the notices and lock are byte-identical to the first push.
- **Manifest entries.**
  - **`k3-unicode-after-15-1-*`:** three decomposition pairs.
  - **`k3-ccc-reorder`, `-0897` and `-10ecb`:** `a`+mark+U+0323 against U+1EA1+mark, for U+1AD0, U+0897 and U+10ECB.

  Both sets are pinned as `NewerUnicode(first, second)`, so 12 entries over the two selections. The check requires the reference's model `pass` and exactly the engine's K3 rejection, naming the first spelling, with every other layer equal.
  - **`k3-ccc-reorder-distinct`** and **`k3-ccc-reorder-collides`** (U+0323/U+0301 in either order) agree with the reference.
  - **`k4-lone-surrogate`** is a pinned divergence, because the W0 reader refuses the escape before K4.
- **Results.** Every other K3, K4 and K5 outcome matches exactly: 38 K3 rejects, 87 K4 rejects, 60 K4 `not-run` and 50 K5 rejects, plus the collision pair. The unported count falls from 729 to 503.

## R4c. Part 3 (K6)

- **Order of predecessor reading.** `check_models` evaluates `_checksum(bytes(prior))` before `check_snapshot`. `SequenceScan.checksum` loads the whole header, so a predecessor's PyYAML error, decoding error or non-mapping header is raised, not refused. The engine reads predecessors in that order (`check_prior`).
- **New manifest entries (`k6-history-*`, 13 mutations under both selections).** These cover:
  - unreadable, BOM, non-UTF-8, empty and gzip predecessors;
  - predecessors with no checksum line or with two;
  - a list header;
  - a K2-invalid predecessor and a raw-main citation;
  - repeated checksums, with and without a recorded successor;
  - a bad second predecessor.
- **Results.** Every entry is now compared in full. That retires the 503 unported entries and the 2 `PredecessorRaises` divergences:
  - 1,617 entries are exact.
  - 14 are inexact PyYAML texts. Two of those are predecessor `ScannerError`s, raised with the engine reader's text; their type is checked by `yaml_class`.
  - 96 divergences are pinned (70 before the review of #278).
- **Pass safety.** `engine_passes_only_where_the_reference_passes` checks every engine `pass`. The engine passes where the reference doesn't only in the 12 entries of `ALLOWED_EXTRA_PASSES`, each of which also passes its own strict divergence check:
  - 6 decision-9 carrier accessions (`b1-accession-*-both`);
  - 6 found by the review of #278, reached through a predecessor (`k6-prior-accession-*-annotates`): the reference rejects the predecessor at B1 and leaves the model `not-run`.
- **Review of #278: 26 predecessor-position entries, generated by the reference and pinned by name.**
  - `EcmaWhitespacePredecessor { pass }` (12): the annotates-linked pass, or a K6 reject beside a normal carrier.
  - `ByteOrderMarkAccessionPredecessor` (4): engine `not-run` B1.
  - `PredecessorReader` (6): the W0 reader's raised YAML error, with its text.
  - `NewerUnicodePredecessor` (4): engine `not-run` K3, with the snapshot's K3 evidence.

  The carrier-level U+FEFF accession entries now pin the engine's full outcome, not only which side rejects.
- **Raised PyYAML classes.** About half of the predecessor PyYAML errors are raised as the base `YAMLError`, because the engine's failure doesn't identify the subclass. The lane checks them against `yaml_class` and counts them as inexact.

## R5. Not done here

- K3, K4 and K5: done in part 2.
- K6: done in part 3.
- Exports. ABI/PyO3 exposure and Tools-Python routing are agreed on #214 after W3's ABI 0.4 settles.
