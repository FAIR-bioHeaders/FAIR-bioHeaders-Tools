# Research: W6 slice B — `genomeReference` D-08

## R1. The reference

Tools-Python `3380f95`, `bioheaders/cli.py`:

- `_links_report` calls `genome_reference_result(reference, parents)` when the target's `genomeReference` is truthy, prints `genomeReference {reference.get('accession')}: {status} ({detail})`, adds the matched paths to the used parents (so they are not reported as "not a recorded parent"), and counts `not matched` as a mismatch and `not checked` as unchecked (exit 3 with `--require-all`).
- `genome_reference_result`: genomes are the parents with a computed checksum and header type `FHR`; recorded ones have a string `seqcol_id`; each is compared as `seqcol_id == reference.get("seqcol_id") and (accession is None or accession == reference.get("accession"))` with `accession = (metadata.get("accessionID") or {}).get("name")`.
- Parents are `[(path,) + _parent(path) for path in args.parents]`, all read before any comparison; `_parent` raises for unreadable framing, gzip or YAML.

## R2. Python semantics kept

- Python `==` between decoded YAML values (`40 == 40.0`, `"40" != 40`, `True == 1`): W3's `py_eq`.
- `x.get` on a non-`dict` raises `AttributeError: '<type>' object has no attribute 'get'`, in the reference's evaluation order: the genome's `accessionID` first, then the reference's `seqcol_id`, then (only when the IDs are equal and an accession is recorded) its `accession`.
- Labels are the paths as given; the detail joins matched labels with `, ` and differing ones with `; `.

## R3. The manifest

A pool of 25 parents (embedded), 14 `genomeReference` values, every reference with no parent and with each parent alone, 400 seeded combinations of two to four parents (repeats under a second label), and every FASTA of both corpora's `conformance/valid` as a parent alone and beside a matching genome: 998 calls. Outcomes: 63 matched, 329 not matched, 287 not checked, 196 `AttributeError`, 64 `ValueError`, 59 PyYAML `ScannerError` (whose text is the engine reader's, as in W3; the generator records each one's full class, `yaml.scanner.ScannerError`, and the lane pins the count per class).

## R4. Not done here

- No SeqCol digest is computed (spec 007 D-08). Comparing a genome's computed digest (slice A) with `genomeReference.seqcol_id` would be a specification change; it can be proposed separately.
- No caller. The `verify-links` caller (printing the line, using `matched`, folding the status into the exit code) is a follow-up with its own parity lane against `_links_report`; it must also cover `genomeReference` values that only YAML headers produce, which this lane's JSON-fed references do not.
- No export. Tools-Python's engine routing of `verify-links` keeps D-08 on the Python path until an ABI/PyO3 export is agreed on #214 (after W3's ABI 0.4).
