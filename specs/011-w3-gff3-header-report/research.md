# Research: W3, the GFF3 header report

## R1. Where the report is built

**Decision**: A new module, `header_report.rs`, built on the engine's existing pieces. A crate-private `Engine::scan_sequence` gives it the framed scan (`Verifier` transport and framer, then the raw `Scan` instead of a `Report`). The W0 YAML reader, the selector, the compiled schemas, `family::directive_warnings` and the checksum `Scan` are reused as they are.
**Rationale**: The report must go on after failures (checksum and schema are both reported), which `Report` doesn't model, and its texts are the reference's, not registry diagnostics.
**Alternatives**: Deriving it from `verify_bytes`'s `Report`. That would lose the reference's ordering and texts and stop at the first blocking layer.

## R2. Python `jsonschema` order and messages

**Decision**: The Rust validator (`jsonschema` 0.63, the engine's, with ECMA patterns and asserted formats) decides which errors exist. `Schemas::python_errors` then puts them in the reference's order. That order is a stable sort by `absolute_path` over `iter_errors`, which walks the schema depth-first in key order. To reproduce it, a parallel depth-first walk of the schema over the instance numbers each (instance location, keyword location) pair the first time it is reached. Keyword locations are absolute, as the Rust validator reports them: `$ref` continues at its target, and `then`/`else` are numbered at `if`, where Python's `if` yields their errors. `propertyNames` errors are unwrapped to the inner error at the object's path, as Python yields them. Messages are `validation_message`: the R15 extension texts, the genome-link texts, the FHR `const` text, the "quote the value" hint, and otherwise `jsonschema` 4.26's per-keyword wording. Instances are shown with Python `repr` of the reader's values (`int`, `float` via `py_float_repr`, `True`, `None`). `_is_link_error` classifies.
**Result**: All 544 schema failures in the manifest are exact, including the multi-error ones (seven errors across paths, nested `derivedFrom` errors, required lists, `if`/`then` `const`).
**Alternatives**: A second validator written for Python order. It would duplicate validity decisions the engine already makes.

## R3. YAML messages

**Decision**: A PyYAML syntax error is reported with the engine reader's text, and the check is listed in `inexact` (20 entries in the manifest). Characters PyYAML's reader refuses before scanning (U+0001–0008, 000B, 000C, 000E–001F, 007F, 0080–009F except 0085, U+FFFE/FFFF) are refused by the W0 reader too, after the review of #264. Here the text is exact: `unacceptable character #x…: special characters are not allowed`, with PyYAML's `in "<unicode string>", position N`. A header whose first token is a document end (`...`) and a block-context empty key (`: a`) are now refused with PyYAML's problem text (inexact, as marked errors). Reader errors with Python wording are exact: object with string keys, R13, U+0085/U+2028/U+2029, and CPython's UTF-8 decode errors, computed here from the bytes. The `ok` outcome is always compared.
**Rationale**: PyYAML's `str(MarkedYAMLError)` carries context and problem marks with source snippets from its own scanner. Matching them would mean a second YAML front end. A routed Tools-Python (PR c) can replay Python for the text, as W0's verify does.

## R4. gzip texts

**Decision**: The reference reports zlib's words ("Error -3 while decompressing data: header crc mismatch / incorrect data check / incorrect length check / incorrect header check / unknown compression method / unknown header flags set") and `truncated gzip member` / `non-gzip data after final member`, after `Invalid gzip input <path>:`. The engine maps its decoder's errors onto those texts. Deflate-data errors ("invalid deflate data (...)") and an over-long header field (an engine limit) are inexact. Shared changes: the decoder now says "incorrect header check (not a gzip member)" when the bytes after a member are neither NUL padding nor a gzip magic. Like zlib, it needs two bytes to judge a member's magic and four to judge its method and flags, so shorter input is a truncated member. Inherent divergence: the reference decompresses 64 KiB of compressed input per call and loses that call's output when zlib fails, so in gzip input that has both a framing fault and a later gzip fault it can report the gzip fault first. The engine reports the framing fault, and the check is marked inexact whenever the input also has a gzip fault (same `ok`). It used to say "non-gzip data after final member", which zlib (and the reference) say only after padding. The code (`R1.gzip-trailing-data`) is unchanged.

## R5. Genome reading (`_parent`)

**Decision**: The genome is framed by `scan_sequence` with the container from its name (`container_for_name`). The rest follows `_parent` exactly: a missing header, an unreadable header (`ValueError` kinds) and checksum-line failures become the "reason"; framing or gzip failures and PyYAML errors raise, as they do in the reference. The header type comes from `selection.parse` or the legacy `/fhr.json` rule. `genome_reference_result` for one parent compares the recorded `seqcol_id` (a string) and the accession (`(accessionID or {}).get("name")`, with Python truthiness and `AttributeError` for a truthy non-object) using Python `==`.

## R6. Limits and divergences

**Deliberate divergence (raise vs report)**: a truthy non-iterable `derivedFrom` (`1`, `1.5`, `-1`, `true`) makes the reference raise `TypeError` from `_link_form`/`cross_check` (and gff3-validator crash with it). The engine returns the report, whose schema check already says `derivedFrom` is not an array. The lane pins the four manifest entries. Tools-Python routing needs no fallback for it: the engine's report is the better result, and the routed toolkit then returns it where Python would crash.

**Further reader divergences (pinned)**: a lone-surrogate escape (`"\ud800"`; a Rust string cannot hold one), and a flow sequence whose continuation lines are not indented (PyYAML ignores indentation inside flow collections). The engine refuses both and PyYAML reads both.


**Decision**: Engine limits are `HeaderReportError::Limit`. The manifest has one, a 200-deep flow sequence: the engine stops at depth 64, and the reference says "metadata is nested too deeply" at its recursion limit. The W0 reader refuses U+FEFF inside a document (YAML 1.2), while PyYAML accepts it. That is one target, three entries, pinned as a known reader divergence and raised on #214 as a decision. It isn't changed here, because it would change verify outcomes.

## R7. Exposure (for the #214 proposal, not this PR)

gff3-validator is Python and calls `bioheaders.gff3.header_report(path, genome)`. The useful exposure is PyO3: `Engine.gff3_header_report(path_or_bytes, genome=None)` returning a dict in the reference's shape plus `inexact`, with raises mapped to `ValueError`/`AttributeError`/a YAML-error marker. That is ABI 0.4 if C gets it too. PyO3-only would still change the extension, so it would still follow the three-PR procedure, because development ABIs match exactly (`REQUIRED_ABI`). Tools-Python would then route `header_report` under `BIOHEADERS_ENGINE=rust`: the engine for regular files, Python when `inexact` isn't empty, on `Raised` and on `Limit`, with traced fallbacks. Python would stay the default.
