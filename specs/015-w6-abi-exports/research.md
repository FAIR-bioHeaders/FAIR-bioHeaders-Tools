# Research: W6 exports

## R1. Passing the `genomeReference` value through C

**Decision.** A JSON or YAML document whose root is the value, read by the engine's own reader (`Engine::read_document_value`).

**Rationale.** The Rust API takes a `&Value`, and C has no value-builder type. The parity test already reads the manifest's references with the engine's JSON reader. Python serialises the decoded value as strict JSON. A float's `repr` round-trips, and the engine compares numbers as Python's decoded values do (#269, 46a7f11). Non-finite floats can't be sent, so the toolkit falls back for them.

**Rejected.**
- A C value builder: too much surface.
- Re-reading the target record: this differs from the Rust API.

## R2. Genome containers

**Decision.** Reuse `fh_parent_set`. `FH_C_AUTO` means "by the label, as the reference reads a path", which may be unsupported. The four sequence containers are accepted, and metadata containers are refused.

**Rationale.** `fh_parent_set_add` stays unchanged. The reference derives the container from the path's name.

## R3. FHGM divergence detection

The pinned divergences (`tests/fhgm_parity.rs`) fall into three classes:

- **W0 reader items** (non-string keys at any depth, U+FEFF in a plain scalar, a lone surrogate). These are already marked: by `inexact = ["reason"]` for the carrier (B1, reader text), and by a raise with `message_exact = false` for a predecessor.
- **Decision 9** (ECMA-262 `\s`). Every string scalar and key of each header read (the carrier and each predecessor) is scanned for U+FEFF, U+001C–U+001F and U+0085, and a hit gives `ecma-whitespace`. This is conservative, since it marks runs where the pattern would decide the same way.
- **K3 Unicode.** Data is only ever added to the Unicode character database, and decompositions and combining classes of assigned characters never change. So a `modelId` that is fixed by NFC and NFD and has no non-zero combining class normalises identically under any Unicode version from 13 up. Otherwise the run gives `unicode`. Starter pairs that compose (such as U+11382 U+113C9) aren't fixed by NFC, so they are caught. The claim holds up to the crate's Unicode version (18.0). No Python has newer data yet.

Review of #279 (Claude Fable 5.2) added two classes and one rule:

- **Decision 9 for `.`.** ECMA-262's `.` excludes U+000D, U+2028 and U+2029, and Python's excludes only U+000A. The FHGFF3 `identifier` pattern `^[A-Za-z0-9._-]+:.+$` then decides differently. Any header string or key with one of the three gives `ecma-line-terminator`. This is a separate mark from `ecma-whitespace`, because the cause (`.` rather than `\s`) differs and so do the affected patterns.
- **`repr` printability.** `py_repr`'s table is CPython 3.13's (Unicode 15.1). Tools-Python supports Python 3.10+ (Unicode 13 to 16), and a character above U+00FF may be escaped by one version and printed by another.
  - The engine records, per call (thread-local), whether any `repr` judged such a character, and if so gives `unicode-repr`.
  - The Python binding ignores that mark when `unicodedata.unidata_version == PY_UNICODE_VERSION`. That is sound, because the table is that interpreter's own, and precise, because CI's Python 3.13 keeps the engine for such runs.
  - The alternatives were rejected. Embedding a Unicode-13-to-16 stability table would be large and still wrong for future versions. Marking any non-ASCII header text would drop the engine for every non-English name.
- **Marks on raises.** A raise after a mark (in the carrier or an earlier predecessor) carries the marks and is inexact, because the reference may stop earlier and report.

Review of Tools-Python #30 (Claude Fable 5.2) added one class and two exports:

- **Python numbers.** The reference reads YAML numbers as Python `int` and `float`, and the engine keeps exact values. A decimal whose `float` is another value, a `.inf`/`.nan` (`None` in an engine message), or an integer over Python's 4,300-digit limit gives `python-number`.
  - The criterion is `Number::differs_in_python`: the binary64 rounding overflows, or its shortest round-trip text (`repr`) is not the exact value, or the value is a negative zero.
  - Where `repr` is the exact value, a type test, an integer bound, an equality and the printed text all agree, so `0.1` stays unmarked.
  - A mark on every inexact binary value (`0.1` included) was rejected: it would drop the engine for ordinary decimals and buy nothing for the schemas in use (no `multipleOf`).
- **The reference reader's view of a parent.** The engine's parent rows digest headers the reference's `_parent` refuses, so `verify-links` printed "not a recorded parent" where the reference prints "not checked (<reason>)".
  - `ParentRow::reference` is `_parent`'s reading of the same bytes, from the same scan (no second read).
  - The toolkit can then build the reference's tuples, and answer D-08 from them, without reading any genome twice.
  - The reader also applies Python's integer limit, as `int()` while the YAML is built and as `json.dumps` after.
- **The engine's FHGM bundle.** The toolkit compared only the base rows it could name. `fhgm_bundle_json` gives the registry entry verbatim and the digest of every file the engine carries, so the toolkit compares all of it: rows, `schemaUrls`, digests and the transport overlay.

## R4. Toolkit FHGM routing level

**Decision.** The routing goes in `bioheaders.fhgm.check_models` (library level), as `gff3.header_report` does for W3.

The engine runs first and emits nothing. If its result is exact, the toolkit emits the draft warning (`_warn_draft`) and builds an `FHGMReport` from the engine's fields. Otherwise the Python function runs in full, and it warns itself. Lane errors and raises always take the Python path, so the exception text is Python's own.

## R5. SeqCol in the toolkit

Tools-Python computes no SeqCol digest (README; `cli.genome_reference_result` compares recorded digests only), so nothing routes. The reference is refget/gtars, not the toolkit.
