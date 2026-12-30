# FAIR-bioHeaders-Tools core changelog

The Rust engine (`crates/`) and its Python distribution `fair-bioheaders-tools`
are released together from `core-vX.Y.Z` tags; see
[release/ENGINE-RELEASE.md](../release/ENGINE-RELEASE.md). The toolkit
(`fair-bioheaders`, `fhr`) has its own history in Tools-Python.

## Unreleased

## 0.11.0 — 2026-12-30

This release reads the FAIR-bioHeaders Specification v1.0.0 (FHR 3.0, FHP 2.0,
FHGFF3 2.0) and adds `migrate`, which moves a file from an earlier contract to
the v1.0.0 one. `migrate` is available in Rust, the C ABI, Python, JavaScript
and Java. The C ABI is 0.8 and the Wasm interface 0.12. The engine's hosts now
share one layer for options, results and errors, and follow one written set of
rules for reading and replacing files. As before, the Wasm module, npm package
and Maven jars are attached to the GitHub Release and are not published by CI.

Upgrading:
- **The default profile is `family-1` on every host, Python included.** A
  record that cites the unversioned raw-main schema is read as v1.0.0. One that
  states FHR 2.0 or 2.1, or FHP or FHGFF3 1.0 to 1.2, is read against v0.8.0
  with a `V8.earlier-major` warning. FHR 1 records are read as before (V6).
  Select the `python` profile to keep the 0.10.0 reading. Files that cite a tagged release are read as before.
- **Under `python` and `test-narrow` a v1.0.0 citation is
  `NOTRUN.outside-profile`**: it is not checked, and never reported as valid.
- **Reports name Specification v1.0.0's commit** in `spec_commit`
  (`fde0e6d`), the newest release the engine bundles, under every profile. The
  profile and the record's own selection say which release was applied.
- **The C ABI moves from 0.7 to 0.8.** The change is additive (`migrate`), but
  development ABIs must match exactly, so the Python toolkit's engine mode
  needs a toolkit that requires ABI 0.8.
- **Pair Wasm interface 0.12 with the hosts of this release.** The
  `fhgmCheckModels` result changed (Tools#326).
- **Output files:** `migrate` refuses an output that is a descriptor path such
  as `/dev/stdout`, and no writer accepts an output that ends in a separator.
  An output that replaces a file no longer keeps its set-user-ID, set-group-ID
  or sticky bit.
- **Python: check the permissions of new `strip` and `combine` outputs.** An
  output written from bytes, a buffer or a file object now gets the
  permissions your umask gives, as an output from a path does. It was always
  readable by its owner only (`0600`).
- **Messages changed; verdicts did not.** Python's engine errors begin with
  their kind (`invalid argument: …`). A failed `anyOf` or `oneOf` in a schema
  is reported in Python `jsonschema`'s words, at the most relevant value, under
  every profile.
- **JavaScript and Java: an engine option given twice is refused.** 0.10.0
  kept the last one.

Known issues:
- C ABI: passing a live handle of the wrong type (an options handle as an
  engine, for example) returns `FH_E_INVALID_HANDLE`, but the check itself
  relies on behaviour Rust does not guarantee (Tools#374). Pass each function
  the handle type it declares.
- Raising the YAML depth limit far above its default of 64 lets a file nested
  thousands of levels deep overflow the stack and end the process (Tools#205).
  The default limit is not affected.

### File safety on every host (specs/021)

The engine, the JavaScript and Java hosts and the Python wrapper follow one
written contract, `specs/021-shared-binding-layer/contracts/host-file-safety.md`,
and run one set of cases in CI.

- **`migrate` file to file: four fixes** (specs/021 PR-15), in the engine, the C
  ABI and Python:
  - an input that is not a regular file is `bad-options` before it is opened;
    a FIFO nobody writes to blocked the call for ever (F11);
  - an output whose name is longer than 237 bytes works: the temporary file's
    name holds at most 64 characters and 128 bytes of it (F13);
  - `/dev/stdout` and other descriptor paths, also through a link, are
    `bad-options` as an output, report or ledger. A pipe passed the path check
    and failed later as an I/O error; a redirected file was replaced (F15);
  - after a write to an `AtomicOutput` that failed (a full disk), a commit is a
    state error. It renamed the incomplete file over the target (F17).
- **Strip and combine write their output as `migrate` does** (specs/021 PR-16),
  through one writer in the engine:
  - an output that replaces a file no longer inherits its set-user-ID,
    set-group-ID or sticky bit (F1);
  - the temporary file is `.NAME.fhstrip-XXXXXX` (it was
    `.NAME.PID.N.fhstrip.tmp`), and after 16 names that are taken the call is
    an I/O error (F7);
  - an output behind 40 symbolic links in a row works; the 41st is refused
    (F16);
  - the output's directory is synced after the rename, where the system allows
    it, and strip syncs an output it had to write in place, as combine does.
- **Java: `migrateFile`, `FhMigratePaths` and `FhAtomicOutput` follow the
  engine's file rules** (specs/021 PR-19), checked with the engine's shared
  cases:
  - an input replaced between the check and its opening is `same-file` (it was
    `bad-options`, F12); replaced later, the result is `refused` with
    `MIGRATE.input-changed` (it went unnoticed);
  - on Windows the output is compared with the input again at the commit (F5),
    and the directories of new paths by the system, not by name (FS-10);
  - `/dev/stdout` and other descriptor paths, and a name the JVM cannot decode
    exactly, are `bad-options` as an output, report or ledger;
  - an output that is a link to a name with a separator at its end (`new.fa/`)
    is code 6 for `FhAtomicOutput` too (it was `bad-options`);
  - a path through a file (`in.fa/x`) is a new path for `check`, as for the
    engine; writing there is still code 6;
  - paths in a directory that does not exist are compared as written (F6);
  - the temporary file's name is lower case and holds at most 64 characters and
    128 bytes of the output's, in at most 16 attempts (F7);
  - an output behind 40 symbolic links in a row works;
  - after a write to an `FhAtomicOutput` that failed, a commit is code 5; it put
    the incomplete file in place;
  - messages number ledgers from 1, as the engine's do.
- **Node on Windows: files are compared correctly with libuv 1.49 and 1.50** (Node
  22.12 to 22.16, 23.1 and later, 24.0 and 24.1; specs/021 PR-21). On a Windows
  that has the new `stat` (11 24H2, Server 2025) those read the device number of
  a path from the wrong field:
  - `migrateFile` refused its input as `same-file`, because it differed from
    itself once opened;
  - `checkPaths` could miss that an output is a symbolic link to the input.

  The file index alone decides there, so two files on different volumes that
  have one index are refused.
- The hosts' shared file-safety cases run on Windows in CI, under Node and Java
  (specs/021 PR-21).
- **Python: the outputs `strip` and `combine` write from bytes, buffers and file
  objects follow the engine's file rules** (specs/021 PR-20), checked with the
  engine's shared cases; outputs from paths are the engine's own (PR-16):
  - an output that replaces a file no longer inherits its set-user-ID,
    set-group-ID or sticky bit (F1);
  - a new output has the permissions the umask gives, as from a path; it was
    always `0600`;
  - `new.fa/` is an error; it created `new.fa`;
  - the temporary file is `.NAME.fhstrip-XXXXXX`, 16 names are tried (F7), and
    an error names the output, not the temporary file;
  - the output is synced before the rename, and its directory after it;
  - `/dev/fd/N` with a number no descriptor can have is an ordinary path; 5,000
    digits raised a `ValueError` about integer strings (D5);
  - path objects whose `__fspath__` is `bytes` work for the inputs and the
    output; they raised `TypeError` (F8).
- **Python documentation** (#395): `StripResult.stripped` also holds for input
  without a header, the module overview covers rule V8 and the profiles, and
  `Engine.strip` is described by kind of input and output.
- **JS: `migrateFile`, `checkPaths` and `AtomicOutput` follow the engine's file
  rules** (specs/021 PR-18), checked with the engine's shared cases:
  - an output that ends in a separator, or is a link to such a name, is
    `FhError` 6. `migrateFile("in.fa", "in.fa/")` replaced its input;
  - paths may be `Buffer`s or `file:` URLs, taken as they are at the call; a
    name that is not UTF-8 works as a `Buffer`. A string with an unpaired
    surrogate is `bad-options`. The `temporary` of an `AtomicOutput` is a
    `Buffer` when its name is not UTF-8;
  - an input replaced between the check and its opening is `same-file` (it was
    `bad-options`, F12); replaced later, the result is `refused` with
    `MIGRATE.input-changed` (it went unnoticed);
  - `/dev/stdout` and other descriptor paths are `bad-options` as an output,
    report or ledger; a redirected file was replaced;
  - paths in a directory that does not exist are compared as written (F6);
  - the temporary file's name is lower case and holds at most 64 characters and
    128 bytes of the output's, in at most 16 attempts (F7);
  - an output behind 40 symbolic links in a row works;
  - after a write to an `AtomicOutput` that failed, a commit is `FhError` 5; it
    put the incomplete file in place;
  - on Windows a read-only output is kept (`FhError` 6), and its attribute is
    not copied to a new file;
  - messages number ledgers from 1, as the engine's do.
- **An output that ends in a separator is refused before anything is written**
  (specs/021 PR-18), by `migrate`, strip and combine. It is an I/O error,
  as on Unix before, where the system's rename at the end refused it.
  `check_paths` now refuses such an output, report or ledger too.
- **Windows: a hard link to the input is the same file** (specs/021 PR-17), in
  the path checks of `migrate`, strip and combine: files are compared by volume
  serial number and file index, no longer by path (F4). `migrate` also checks
  there that the input it opened is the file it checked, and strip and combine
  no longer take two distinct files for one (F10). The input stays open until
  the `PathMigration` is committed or dropped. Windows builds
  gain `same-file`, `winapi-util` and `windows-sys`; other builds do not.
### One shared layer behind the C, Python and Wasm bindings (specs/021)

Reading options, writing documents, mapping errors and planning memory are each
done once, for all three.

- **Python: an engine error's message names its kind**, as the C ABI's and the
  Wasm module's do (specs/021 PR-13): `invalid argument: limit header_bytes
  must be positive` was `limit header_bytes must be positive`. So do
  `incompatible profile:`, `invalid state:`, `internal error:` and, for an I/O
  error without an errno, `I/O error:`. The exception classes are the same.
- **Python's migrate options, errors and results come from the shared layer**
  (specs/021 PR-13); the results are equal to before. The native module's
  header report has its keys in the document's order (`reference_raises`
  before `raised`); the public `HeaderReportResult` is unchanged.
- **Python: memory that runs out while a result or an exception is built is
  `MemoryError`** (specs/021 PR-13). Until now a `PanicException` was raised
  or, for an exception's message, the process aborted. An exception never
  arrives without its attributes: when one cannot be built, what is raised is
  a plain `MemoryError`. Reading a call's arguments is PyO3's own code and can
  still panic or abort when no memory is left at all.
- **The C ABI's JSON texts are counted and written once, in the shared layer**
  (specs/021 PR-12): the migrate report, error documents and ledger,
  `fh_result_json`, `fh_parentlinks_json`, the applied limits and a parent's
  metadata. Their bytes are unchanged; `fhcore.h` changes in two comments only
  (ABI 0.8). When memory for the text cannot be had the call is `FH_E_RANGE`
  (`fh_result_json` then gives NULL and 0), and an error keeps its code with
  its message as plain text; until now the process aborted. Other allocations
  that fail still abort.
- **A chunked SeqCol in the Wasm module returns `FH_E_RANGE` when memory runs
  out holding the FHR header** (specs/021 PR-11). Its buffer grew infallibly,
  so a gzip input with a long header line could trap.
- **Asking the Wasm module for a genome name's container allocates nothing**
  (specs/021 PR-11). A name whose extension is over 4 KiB trapped with memory
  full.
- **Every call of the Wasm module begins by reserving a little over 4 KiB**
  (specs/021 PR-11), and one that cannot have it is refused at once with
  `FH_E_RANGE` ("memory ran out before the call began"), having touched
  nothing: the same call on the same stream works once memory is free. A
  chunked SeqCol's feed can now answer so too; until now it left running out
  of memory to `finish`. With almost no memory free such a call could trap.
  The buffers that hold a header, a name or a GFF3 version line also leave 8
  KiB free after they grow, a chunked SeqCol needs 256 KiB free when it is
  made, and the engine's info about 20 KiB. The parent-link, FHGM,
  SeqCol and vitalStats documents and the engine's info are written with the
  shared binding layer: the same bytes, but the message for a SeqCol document
  that does not fit in memory changed.
- **The Wasm module writes its reports, header reports and its combine,
  convert and strip results with the shared binding layer** (specs/021
  PR-10). The documents are the same bytes. Each of these calls now
  reserves room for its answer and its errors before it starts. The message
  for a document that does not fit in memory changed.
- **The Wasm module's GFF3 header report returns `FH_E_RANGE` when memory
  runs out.** It reserved no room and could trap. It now reserves what
  verify does, so a module with little memory left can refuse a report that
  it gave before (a header of 1,200 genome links takes about 12 MB).
- **Two traps with memory nearly full are fixed in the Wasm module:** a
  record refused for a long text whose message escapes it (50,000 DEL
  characters in `version`), in combine and convert; and YAML whose tokens the
  parser queues before its first event, such as a one-line list of 40,000
  items where a key could start, in every call that reads YAML in reserved
  room. Both are now `FH_E_RANGE`. The parser's queue is counted first
  (`yaml_queue`), and such a text now needs that room free.
- The memory estimate for a record counts the zeros of a number such as
  `9e999` exactly, where it could count none (specs/021 F14; no input reached
  it, as such a number is refused first), none for a fraction whose own digits
  fill it (`0.777`), and all digits of a long number, where a long integer
  was charged 32 bytes. Combine, convert, verify, validate, migrate, FHGM and
  the header report use it.
- **The Wasm module reads its engine options with the engine's own reader**
  (specs/021 PR-09). A key given twice, which 0.10.0 accepted and kept the
  last of, is now `FH_E_INVALID_ARGUMENT`, as every other options document
  already refused it (F3). So is a text over the default `metadata_bytes` or
  `yaml_nodes` (more than 19,998 draft lanes), and a number written as
  `{"$serde_json::private::Number": "1000"}`, which was read by accident. An
  unknown profile or lane over `scalar_bytes` (1 MiB) was `FH_E_INCOMPATIBLE`
  and is now `FH_E_INVALID_ARGUMENT` too. Other refused options keep their
  code, but the message may differ: for a text that is not JSON or not an
  object, one over `yaml_depth`, and a limit of `1e999`; and an error found
  while reading the text now comes before an unknown option or a wrong type.
  `fh_engine_new` reserves room for the text and for the engine (2.75 MiB)
  first, so memory that runs out is `FH_E_RANGE` where it could trap. The
  module's memory grows about 0.4 MiB more than before for the first engine,
  and up to 2.75 MiB more, once, in a host that frees an engine and makes
  another while a later one is still in use.

- **The Wasm module's `migrate` reads its options, writes its documents and
  plans its memory with the code the other bindings use** (specs/021 PR-08).
  Results and errors are the same bytes. Fixed on the way, in calls that no
  release has: a path of many short tokens (`/a` 500,000 times), or an edit's
  path that an error quotes at six times its length, trapped when memory ran
  out and is now `FH_E_RANGE`, as is a ledger conflict that names long texts;
  a ledger entry whose `file` is `NaN` or `Infinity` was read as null and is
  now `bad-options` (for `header_type`, `old` and `new`, which were refused
  before, the message now says the number is not finite). Most calls with
  large options need less memory than before; each call of a stream needs
  512 KiB free (256 KiB before), also with the default options.

- **A Wasm call that finds memory full is refused, not trapped** (specs/021
  PR-08): when an earlier call used the module's emergency block and memory
  is still too full to take it back, every call that returns a result gives
  `FH_E_RANGE` before it touches anything. Its streams and handles stay
  usable, and the same call works once memory is free.

- **`MigrateError::out_of_memory_message`** (specs/021 PR-05): the message of
  an out-of-memory error without the `out of memory: ` that `Display` puts
  before it, `None` for any other error. The Wasm module uses it; what the
  bindings return is unchanged.

- **JSON objects with many keys read in time proportional to their size**
  (specs/021 PR-04). The duplicate-key check compared each key with every
  earlier one: migrate options with 40,000 keys took 1.8 s to read, now
  12 ms. Many values under a very long key were as slow. The results, the
  errors and their lines are the same.

### Specification v1.0.0 and `migrate` (specs/020), and the rest

- A `migrate` report keeps the sign of a decimal negative zero (`-0.0`) in
  `changes[].from`, `changes[].to`, a suggestion's `value` and the
  `--set-json` or `--patch` option it gives in `cli`, as the migrated
  record does; it said `0.0` (Specification#330). The message for a number
  that would be written as `-0.0`, such as `-1e-400`, says so too. Other reports' `metadata`
  still gives the exact value, `0.0`, in the C and Wasm interfaces.
- **CI: the ABI 0.8 change completed the three-PR sequence.** #385 set
  `TOOLKIT_ABI_TRANSITION: '0.8'`. It is now cleared, and the toolkit jobs
  run Tools-Python at `ce1f609`: main after its #57, with `REQUIRED_ABI`
  0.8 and its engine pin at Tools main `3f4103b` (#385). The engine-mode
  toolkit suite runs again, and `preflight` allows a `core-v*` release again
  (release/ENGINE-RELEASE.md, "Changing the ABI").

**Breaking for hosts that do not choose a profile:** the engine's default
profile is now `family-1`, which reads raw-main as the prepared
Specification v1.0.0 (FHR 3.0, FHP 2.0, FHGFF3 2.0), and the new rule V8
reads records that state an earlier major. Also: the v1.0.0 contracts are
bundled as a prepared release, an engine compiles only its profile's
schemas, the v1.0.0 non-blank rules are pinned with a shared `is_schema_space`
predicate and schema errors follow Python `best_match` for `anyOf`/`oneOf`,
the FHGFF3 `##species` cross-check reads the v1.0.0 taxon forms under the
FHGFF3 2.0 contract, a link the v1.0.0 pattern rejects gets its schema
error without an R14 warning, a non-canonical checksum under the v1.0.0
contracts gets one `R4.non-canonical-checksum` and no schema error beside
it, a raw `>` or `@` on a FASTA header line is an error
(`R11.raw-record-marker`) for a record that states FHR 3.0 or FHP 2.0,
one engine fix (`python-number` ties), and release tooling (a
manually triggered `Maven Central` workflow signs and uploads the attested
Wasm Maven files of a `core-v*` release for a maintainer to publish;
`engine_release.py maven-bundle` builds the bundle; CI still does not
publish to npm). The Wasm interface moves to 0.11 for the separate FHGM
evidence report (Tools#326), which is breaking for JavaScript callers of
`fhgmCheckModels`; see below. The C ABI moves to 0.8 for `migrate`
(additive: every 0.7 symbol is unchanged); see below. The Python binding gains
`migrate`, and its `Engine()` default profile moves from `python` to
`family-1` (behaviour change for callers that pass no profile); see below.
The Wasm interface moves to 0.12 for `migrate` (additive; hosts refuse
0.11); see below.

Fixed:
- **`python-number` follows Python's choice between equally short texts
  (Tools#348).** Among equally short round-trip texts Python's `repr` takes
  the correctly rounded one, ties to even; Rust's `{:e}`, which
  `Number::differs_in_python` compared with, rounds a tie up. For a binary64
  exactly halfway between two such texts the answer was therefore wrong
  both ways: `2171989563243622.3` (Python prints `…622.2`) was not marked
  and is now marked, and Python's own text `2171989563243622.2` was marked
  and no longer is. This applies to the FHGM `python-number` divergence and
  to the header report's `schema` inexact mark. A caller that falls back
  on the mark now gets it where it was missing, and fewer spurious marks
  where the engine already matched Python.

Added:
- **`yaml::portable_plain_tag`, `yaml::Tag` and `Tag::as_str` are public
  (Tools#370).** Language wrappers can ask the engine whether a plain YAML
  scalar resolves the same under YAML 1.1 and 1.2 (the R12 portability
  decision) instead of keeping their own resolver copies. This is additive
  and changes no behaviour: the loader's enforcement path is untouched. `Tag`
  is `#[non_exhaustive]`, so a later release can add a tag (for example one of
  the YAML 1.1 types that now fold into `Str`). The `as_str` spellings `null`,
  `bool`, `int`, `float`, `str`, `merge` and `value` are part of the 1.x
  promise. `portable_plain_tag` never returns `Merge` or `Value`. A unit test
  pins the public classifications, including the edges of the leading-zero
  and hexadecimal rules.

Changed (specs/020 P3, FAIR-bioHeaders-Specification#330):
- **Non-blank values, `minItems` and the required author `name` are
  checked by the bundled v1.0.0 JSON Schemas.** Under `family-1`, a blank
  required text, author/software/source name, `taxon.name`, list item,
  `identifier` suffix (`'doi: '`), DOI suffix or whole-token value
  (`scholarlyArticle`, FHGFF3 `featureType`), a legacy FHR
  `assemblySoftware` string, an empty author list and a nameless author
  are rejected with the schema's message at the value's JSON Pointer, e.g.
  `'\ufeff' does not match '[^\\t-\\r \\x1c-\\x1f…\\ufeff]'` at `/version`,
  `[] should be non-empty` at `/metadataAuthor`, `'name' is a required
  property` at `/metadataAuthor/0`; U+200B is text. Each C-V100 vector for
  these rules gives one error, with one exception: an empty string fails
  both `minLength` and the class, and both are reported (as Python
  `jsonschema`'s `iter_errors` does), `minLength` first. Combine, convert
  and the microdata export validate what they write, so none of them
  emits a blank value under 3.0; FHR 2.1 (v0.8.0, or raw-main by V8)
  keeps accepting blank values, as its contract does. The vectors are
  pinned by code, pointer and message (`v100_non_blank_by_vector`).
- **New `text` module (hidden, unstable until P9's migrate uses it):
  `is_schema_space` and `is_blank`, the contracts' non-blank class.** It
  equals the compiled schema pattern on every code point (tested U+0000
  to U+10FFFF) and differs from `char::is_whitespace` and `str::trim`
  exactly on U+001C–U+001F and U+FEFF. No engine check needed it yet: the
  native `trim`/`is_whitespace` uses (Python `\s` parity in R14 and G2,
  HTML whitespace in microdata, SeqCol and the header report's message
  folding) are not blank checks on contract values.
- **Schema errors in verify reports and combine/convert rejections follow
  Python `jsonschema` for `anyOf`/`oneOf`, under every contract and
  profile.** A failed `anyOf`/`oneOf` is reported as Python's `best_match`
  reports it: the most relevant branch error (deepest, then earliest
  path, preferring a branch whose `type` matches the value) at that
  error's pointer, so a blank name in FHR 3.0's `assemblySoftware` list is
  `' ' does not match …` at `/assemblySoftware/0/name`, and the legacy
  string `' '` the class error at `/assemblySoftware`. When the two most
  relevant branch errors tie, the `anyOf`/`oneOf` itself is reported, now
  in Python's words (`… is not valid under any of the given schemas`,
  not the Rust validator's `… is not valid under any of the schemas
  listed in the 'anyOf' keyword`); several valid `oneOf` branches read
  `… is valid under each of …`. This applies equally to FHR 1/2.x
  `assemblySoftware`, FHP `geneticCode` and FHT `derivedFrom` and
  `Sample`: e.g. an FHT `derivedFrom` item with `headerType: FHR` and
  `relationship: filteredFrom` now reads `'FHT' was expected` at
  `/derivedFrom/0/headerType` instead of the `anyOf` at `/derivedFrom/0`. These FHT
  messages are kept for Python parity, like the others.
  Verdicts and codes are unchanged; only that message and, where a branch
  is chosen, the pointer change. When the two most relevant branch errors tie, the
  whole field is still reported: an empty item (`''` fails `minLength` and
  the class) or a non-URI `uri` inside FHR 3.0's `assemblySoftware` list
  reports the `anyOf` at `/assemblySoftware`. For the `uri` this differs
  from Python, whose default `FormatChecker` does not check `format: uri`
  and so reports the single pattern error at `/assemblySoftware/0/uri`;
  the difference is in the message and pointer only, the verdict and code
  are the same. The FHGFF3 genome-link `anyOf` keeps its
  own message. The value shown in a message is the record value's Python
  repr (a float as Python prints it, `1e-05`), the same repr as the
  toolkit-parity path. The W2 writer golden is regenerated.

Changed (specs/020 P4, FAIR-bioHeaders-Specification#330):
- **Under the FHGFF3 2.0 contract the `##species` cross-check reads every
  NCBI `taxon.uri` form and skips ITIS.** When the selected contract is
  `fhgff3-2.0.json`, the OBO PURL
  `http(s)://purl.obolibrary.org/obo/NCBITaxon_<id>` yields its taxid
  (identifiers.org `taxonomy:`, NCBI `wwwtax.cgi?id=` and
  `datasets/taxonomy/<id>/` already did), so such a file no longer gets a
  spurious `FHGFF3.directive-mismatch` "not compared" warning, and an ITIS
  `taxon.uri` (exactly the SingleRpt form with a TSN of 1 or more) is not
  compared with `##species` and gets no warning, as docs/FHGFF3.md "Native
  directives" says. Every other selection (an earlier release, V8, a
  pinned v0.8.0 citation, the `python` and `test-narrow` profiles, an
  unsupported or outside-profile citation) compares exactly as before. That
  keeps parity with the Python toolkit's `cross_check`, because the new
  forms apply only under the v1.0.0 contract, which the Python reader
  lacks. The verify report and the GFF3 header report agree.
- **`taxon.uri` forms and ORCID/ROR by `nameType` are pinned by vector.**
  Under `family-1` the bundled v1.0.0 schemas accept the six `taxon.uri`
  forms (taxid or TSN 1 or more, no leading zero), and an author `uri`,
  when given, must be an ORCID iD for a `Personal` and a ROR identifier
  for an `Organizational` author; a contradicting `uri` is reported once,
  with the `then` branch's pattern, at e.g. `/metadataAuthor/0/uri`. The
  C-V100 FASTA, GFA, FHP and FHGFF3 vectors for these rules are pinned by
  code, pointer and message (`v100_taxon_and_author_identifiers_by_vector`);
  the JSON-LD vector `jsonld-fhr3-ror-personal` (J6) is outside this
  verify suite.

Changed (specs/020 P5, FAIR-bioHeaders-Specification#330):
- **Under the v1.0.0 contracts a rejected link gets its schema error and
  no `R14.link-scheme` warning.** FHR 3.0, FHP 2.0 and FHGFF3 2.0 put a
  `pattern` beside `format: uri` on every link field (and narrower ones on
  `taxon.uri` and the author `uri`), so R14 is the schema rule there
  (docs/FORMAT.md R14). `family::link_scheme_warnings` now skips such a
  field when the selected contract patterns every `format: uri` field, so
  a `javascript:` or `https:///x` link, or a non-link `taxon.uri`, is
  reported only by its schema error at its pointer (e.g.
  `/relatedLink/0`), where it used to get that error plus an
  `R14.link-scheme` warning. Verdicts do not change: those values were
  already invalid. The validation warnings that convert, combine and the
  exports carry follow the same rule. The choice follows the selected contract, not the
  stated `schemaVersion`: a v1.0.0 citation stating `'2.1'` skips; V8
  (raw-main stating `'2.1'`), pinned earlier releases and the `python` and
  `test-narrow` profiles select a 2.x or 1.x contract and keep every
  warning and message as before, including on `taxon.uri` and the ORCID
  `uri`, which those contracts also pattern. FHT 1.0 is unchanged. No
  message text changes for any contract.
- **The v1.0.0 patterns compile in both `regress` and `regex`, and the two
  agree.** A new test takes every `pattern` and `patternProperties` key
  of the contracts v1.0.0 introduces (FHR 3.0, FHP 2.0, FHGFF3 2.0),
  compiles it in `regress` (ECMA-262, `u`) and, with `\uXXXX` written
  `\x{XXXX}`, in the `regex` crate, rejects lookaround and the `\d`,
  `\w`, `\b`, `\s` shorthands, and checks that both engines give the
  same answer on a probe set with a match and a non-match for each
  pattern (research R-03). This does **not** cover hosts whose `$` also
  matches before a final line feed (Python `re`, PCRE, Java): there most
  `$`-anchored v1.0.0 patterns accept a trailing `\n` (a `taxon.uri`,
  an ORCID or ROR `uri`, a link, `schema`, an identifier, `masking`);
  only `checksum` and `seqcol_id` (`maxLength`), `schemaVersion`
  (`enum`) and the R15 keys (`propertyNames`) are protected. A second
  test pins that list as a known Specification gap; the engine, on
  ECMA-262 semantics, is unaffected. `regex` is a new dev-dependency
  only; 1.13.2 was already in the lockfile through `jsonschema`, so no
  crate is added to the build. FHT 1.0, carried over unchanged from
  v0.7.0, keeps four lookahead patterns and is outside the check.
- The engine decides once per compiled schema whether a contract states
  R14 by pattern, instead of per record.

Changed (specs/020 P6, FAIR-bioHeaders-Specification#330):
- **Under the v1.0.0 contracts a non-canonical checksum is one
  `R4.non-canonical-checksum`, with no schema error beside it.** FHR 3.0,
  FHP 2.0 and FHGFF3 2.0 pattern the root `checksum` and every
  `derivedFrom[].checksum` with the canonical class
  (`^[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]=$`), so a non-canonical value
  failed both that `pattern` (`SCHEMA.fhr`, `P1.schema` or `G2.schema`)
  and the engine's own R4 check. Under those contracts the engine now
  reports `R4.non-canonical-checksum` once per non-canonical checksum at
  its JSON Pointer (`/checksum`, `/derivedFrom/N/checksum`), every one of
  them rather than the first only, and leaves out the schema's `pattern`,
  `minLength` and `maxLength` errors on that value. R4 survives because it
  is the specific code, the one every earlier contract already gives for
  the same value, and the one the Python reference appends after its
  schema errors (research R-04, FR-009); a non-string checksum keeps its
  schema `type` error. Verdicts do not change. The C-V100 vectors
  `fhp-fasta-fhp2-noncanonical-checksum`, `fhp-fasta-fhp2-noncanonical-parent`
  and `fhgff3-fhgff3v2-noncanonical-genome-checksum` are pinned by code,
  pointer and message. The choice follows the selected contract's bytes
  (every `checksum` it declares carries the canonical pattern), not the
  stated `schemaVersion`: a v1.0.0 citation stating `'2.1'` gets one R4;
  V8, pinned earlier releases, the `python` and `test-narrow` profiles and
  FHT 1.0 (canonical parents, not its own checksum) report exactly as
  before: the first non-canonical checksum only, beside the schema errors
  their 43-character pattern gives. A before/after run of every C-FROZEN,
  C-SOURCE and C-V100 vector under all three profiles differs only in
  those three vectors under `family-1`. `Schemas::validate` is unchanged:
  it still returns every schema error, the checksum `pattern` error under
  FHR 3.0 included; the engine's report runs the schema check and R4
  together. The GFF3 header report keeps the Python toolkit's form (the
  schema errors, then the R4 line) under every contract.
- **The R15 minor gate applies only under a contract that spans minors.**
  `R15.extension-not-in-version` for an `x-` key in a record that states
  an older minor is now reported only when the selected contract's
  `schemaVersion` lists more than one value (FHR 2.1, FHP and FHGFF3 1.1
  and 1.2, the only bundled contracts that carry the gate). FHR 3.0, FHP
  2.0 and FHGFF3 2.0 list one minor and allow extension fields in every
  record they read, whatever it states (`fasta-fhr3-extension-field`).
  The gate is live in the toolkit-parity path (the GFF3 header report and
  the convert/combine validation messages); in the verify report the
  `^x-` arm stays unreachable until `propertyNames` errors are unwrapped
  there (T028b). No output changes: no single-minor bundled contract
  carries the gate.
- **The FHR 3.0 `schema` pattern is pinned.** A V5 value (any other
  `schema` string) stating `'3.0'` selects FHR 3.0, whose pattern admits
  only a FAIR-bioHeaders FHR URL (raw-main under either repository name,
  a release's raw tag URL or its w3id URL), so it is invalid with one
  `SCHEMA.fhr` error at `/schema`; with a trailing line feed the
  not-line-feed guard is reported first. The same value stating `'2.1'`
  reads FHR 2.1 (V8) and is valid; under `python` it reads FHR 2.1.
  `tests/v100_checksum_schema.rs` pins the vectors
  (`fasta-fhr3-schema-other-value`, `fasta-fhr3-schema-trailing-newline`)
  and the selection table.

Changed (specs/020 P7, FAIR-bioHeaders-Specification#330):
- **A raw `>` or `@` on a FASTA header line is an error for a record that
  states FHR 3.0 or later, or FHP 2.0 or later (new code
  `R11.raw-record-marker`, severity error, layer `family`).** FORMAT.md
  R11 keys the rule to the stated version: under `family-1`, when
  selection (V1–V8) reports FHR and the root `schemaVersion` is a string
  `"M.N"` (each part `0` or without a leading zero) of at least `"3.0"`,
  or FHP and at least `"2.0"`, compared as numbers of any size (`"3.10"`,
  `"10.0"` and `"99999999999999999999.0"` count), each `;~` line holding a raw `>` or `@` gets one
  error at its file line, in a value, a folded block scalar indicator
  (`key: >-`), a block scalar's content or a YAML comment alike. The
  message names the selected type (`FHP header line N …` in FHP files)
  and gives FORMAT.md R11's advice for where the character sits: write
  `\x3E`/`\x40` in a double-quoted value; write the value as a literal
  block (`|`) or a quoted scalar, not a folded one; write a block
  scalar's value as a double-quoted scalar, since a block cannot escape;
  remove the character from the YAML comment. It ends with `(an error
  from FHR 3.0 and FHP 2.0; FAIR-bioHeaders-Specification docs/FORMAT.md
  R11)`. Every other record keeps the `R11.record-marker` warning,
  unchanged: one stating an earlier version (a v1.0.0 citation stating
  `'2.1'` included), an unreadable version (`'3'`, the number `3.0`,
  `'03.0'`, none), a record that does not load and an unsupported or
  out-of-profile selection. Ordinary `;` comment lines, GFA and GFF3 are
  not checked, as before. A record citing an earlier release but stating
  `'3.0'`, already invalid by that contract's `schemaVersion`, now also
  gets the error. The `python` and `test-narrow` profiles, whose current
  contracts predate the rule, always warn: a before/after run of every
  C-FROZEN, C-SOURCE and C-V100 vector under all three profiles differs
  only in the 8 C-V100 R11 vectors under `family-1`, which are now
  invalid as their manifest expects. The C-V100 expected-gap list is
  empty: all 409 vectors in the engine's scope pass.
  `tests/v100_raw_markers.rs`.

Changed (specs/020 T054a, David Molik's decisions of 2026-12-23):
- **`Migration::container`, `Migration::compression`,
  `Migration::operations_applied` and the `Compression` type are
  crate-private** (item 9: private until a consumer shows a need). The M9
  document still writes `container`, `compression` and
  `operations_applied`, and the snapshot keeps `migrateCompression`; read
  them from `Migration::to_json`. Breaking only against the unreleased P9
  API. The module's public surface is now documented, exhaustively, in its
  rustdoc and in `contracts/migrate.md` M13.1 (item 19).
- **The options and patch documents may hold at most five times
  `yaml_nodes` nodes** (item 13), not five times plus 16; their limits
  saturate. Over it: `bad-options`.
- **A blank value is one need** (item 17): a blank link that also fails
  `format: uri` is `blank-value` or `blank-item` only, no longer also
  `link-form`. The same fix answers review thread #380 (`needs.rs:360`);
  see "Fixed" below.
- **Pass 2 compares the whole input** (item 28): a change to the header
  lines alone between the two passes is now `refused`
  (`MIGRATE.input-changed`), as a changed payload already was.
- **The held lines refuse whatever else applies** (item 21, after the
  review of these decisions): a file whose lines before or among the
  header lines pass `header_bytes` is `refused` (`LIMIT.header-bytes`)
  even when the record has needs, is unchanged or already current, or an
  operation would be a step-5 usage error; before, that limit applied to a
  `migrated` result only. It is decided after the precondition: a step-2
  usage error (`no-target`, `reserved-pointer`) and an M4 refusal (a
  tampered file stays `MIGRATE.checksum-mismatch`, exit 1) come first. The
  written-header limit still applies only to a result that would
  otherwise be `migrated`.
- **Pass 2's whole-input digest is of the raw bytes as fed** (item 28): the
  same records under another compression in pass 2 are
  `MIGRATE.input-changed` too.
- Tests for every decision except item 11 (open: no C-V100 migration
  vectors yet) and item 27 (documentation only): ledger and options read limits at and over each
  (and with limits raised to `u64::MAX`), a limit before a step-5 usage
  error and a transient peak, append and index edits against the record,
  platform path collisions (a folding-file-system probe; a Windows
  read-only target), needs before the written-header limit, physical file
  lines of removed comments, the held-lines limit over needs, and a
  header-only change (plain, gzip, BGZF, of another length, a GFF3 lead).
  The SC-003 sweep keys its test values on reason and instance pointer,
  fails on a value that does not clear its need, and its ORCID, ROR,
  taxon and default link values are shown to clear real needs on a
  synthetic record (item 23); JSON-LD and microdata vectors are
  counted as excluded, not passes (item 25); the FHT round trip is an FHT
  parent and child (item 24). `contracts/migrate.md` states every decision
  (M16.1). Migration conformance is not claimed: C-V100 has no migration
  vectors yet (item 11).

Fixed (automated review threads on Tools#378, #380 and #381):
- **`family::record_marker_warnings` is back**, deprecated, as a shim over
  `record_markers(lines, prefix, None)`: it was public from 0.1.0 to
  0.10.0 and P7 had removed it.
- **`Ledger::merge` is atomic**: a conflict, or running out of memory
  (room for every entry is reserved first), leaves the ledger as it was
  (before, entries before the conflicting one were already merged).
- **A blank link is one need, not also `link-form`** (#380, `needs.rs:360`):
  the same change as T054a item 17 under "Changed" above.
- **Ledger conflict lines count a lone CR as a line end** (as LF and CRLF).
- **`check_paths` keeps the invalid parts of names that are not UTF-8**:
  two distinct such new names were folded through U+FFFD into one and
  refused as `same-file`. Their valid runs are still case folded, so
  `OUT\xff.fa` and `out\xff.fa` remain one name.
- **The migrate side scan treats a YAML alias as a node**: after
  `b: *x` a later block scalar was listed under the wrong pointer
  (`block-scalar-requoted`). An alias used as a mapping key is the
  anchored scalar's value.
- **Migrate reserves per-call working room in Wasm** before each pass-1 and
  pass-2 call, as `CombineStream` does (natively a no-op), so the restamp
  hashing cannot trap on memory in the coming Wasm binding.

Added (specs/020 P8, FAIR-bioHeaders-Specification#330):
- **`migrate` record transform (new module `fair_bioheaders_tools::migrate`,
  tasks T050 to T054; `specs/020-spec-v1-support/contracts/migrate.md`).**
  The P8 half of `migrate`: options (`MigrateOptions`, with
  `MigrateOptions::from_json` for the bindings' `snake_case` options
  document), the RFC 6902 subset (`parse_patch`, `PatchOperation`: `add`,
  `replace`, `remove`, `test`; `move` and `copy` are
  `unsupported-operation`) and the CLI edits (`Edit`: `set`, `remove`,
  validated and applied as M6.3 says), the precondition and its one
  summary code (M4, with the M4.1 exception for non-canonical parent
  checksums), the already-current rules (M3.3: operations act as tests;
  a ledger match relinks), the automatic changes A1 (`schema`), A2
  (`schemaVersion`), A3 (`taxon.uri` leading zeros), A4/A4' (ledger) and
  A6' (`checksum-kept`), the parent ledger (`Ledger`, `LedgerEntry`,
  `LedgerSource`: merged by `old`, line-numbered conflicts, written in
  `snake_case` with `ledger_version`), the needs report (M7: v1.0.0
  errors mapped by schema path to reasons, suggestions with
  `mechanical`/`lossy`/`review` flags, defaults and `bioheaders migrate`
  options), the M9 result and error documents (`Migration::to_json`,
  `MigrateError::to_json`, `snake_case`, `report_version` `1.0`), and the
  path helpers `check_paths`/`MigratePaths` and `AtomicOutput` (M13.1).
  Every public type is `#[non_exhaustive]`. Reading files and streams,
  writing the header or document (A5, A7, M5.1), restamping the checksum
  (A6) and the `Engine` entry points are P9 (below). Also:
  `Ledger::entries`, `Ledger::lookup`, `Ledger::from_json_with` and
  `Ledger::from_sources_with` (an engine's `metadata_bytes` limit),
  `Ledger::rewrite_json` (a ledger read from a later minor
  `ledger_version` or with unknown keys is read but not rewritten),
  `Migration::refused_by_limit` (exit 4 against 1) and `FromStr` for
  `Pointer`. Operation and edit values count toward the record limits as
  they apply, measured without recursion (M12), so no composition of
  operations and no value built in Rust can overflow the stack; over a
  limit the migration is `refused` with the `LIMIT.*` diagnostic alone.
  Every public function runs under the engine's panic guard.
- **Ten `MIGRATE.*` diagnostic codes** (rule none; layers as M11.1:
  `source-invalid` Schema, `checksum-mismatch` Checksum,
  `unsupported-source` Selection, `fhgm-carrier` Model, `needs-input`
  Schema, `input-changed` Checksum, and the warnings `parent-unmapped`
  Model, `parent-checksum-recoded` Model, `comment-removed` Yaml,
  `checksum-not-recomputed` Checksum), and the migrate vocabularies
  (statuses, usage codes, need reasons, change kinds, operation names,
  error kinds) in `diagnostics.snapshot.json` under their own keys, checked
  append-only by the registry test. No existing code, layer, report or
  output changes; the frozen profiles are untouched.

Added (specs/020 P9, FAIR-bioHeaders-Specification#330):
- **`migrate` files and streams: `Engine::migrate_bytes`,
  `Engine::migrate_path` and `Engine::migrate_stream`** (tasks T055, T056;
  `contracts/migrate.md` M2, M5, M10, M12, M13.1). A FASTA, FHP FASTA, GFA
  or GFF3 file (plain, gzip or BGZF; `Auto` sniffs) or a YAML or JSON
  metadata document is migrated in two passes: pass 1 reads the source
  with `Verify` (or `Validate` for metadata) and, once the header block
  ends, hashes the migrated file's coverage through the `combine` stamp
  path; pass 2 writes `lead + header + body` from a second read, and a
  keyed digest of the stripped stream must equal pass 1's, else the result
  is `refused` with `MIGRATE.input-changed`. The header is written by the
  engine's PyYAML-identical writer (A5: FASTA markers escaped, block
  scalars rewritten, comments dropped), the root checksum recomputed (A6),
  and every byte outside the header kept (M5.3: lines before or among the
  header lines follow the new header, as `combine` writes them). A
  metadata document is rewritten by the YAML or JSON writer (A7). The
  dropped spelling is listed in `changes[]` (`marker-escaped`,
  `block-scalar-requoted`, `comment-removed` with its line and text,
  `bom-removed`, `header-rewritten`, `document-rewritten`, `checksum`),
  with one `MIGRATE.comment-removed` warning. A migrated file returns its
  ledger entry once it is checked against the ledger (M3.1 step 9,
  `ledger-conflict`), and the written output is verified again in full
  under the target contract (M10.1): a failure there is an internal error
  (`migrate bug [tag]`), never `migrated`. Lines before or among the header
  lines count against `header_bytes` (`LIMIT.header-bytes`, exit 4; raise
  the limit to migrate); lines after the last header line (GFF3
  directives, say) are not held and do not count. A written header over the
  header limits is refused by the limit (M3.1 step 7). `no-target` and
  `reserved-pointer` (M3.1 step 2) are returned as soon as the header block
  has ended, before the payload is read. `check_only` runs pass 1 only and reports the size,
  checksum and ledger entry a real run would give. `migrate_path` calls
  `check_paths`, re-checks the opened input's identity (Unix), reads both
  passes through one handle, writes to an `AtomicOutput` beside the target
  and returns a `PathMigration` whose `commit` renames it into place
  (dropping it deletes the temporary file). An input replaced between the
  passes is `refused` (`MIGRATE.input-changed`); an output target that has
  become the input is `same-file`, checked before the output is created and
  again at `commit`. `MigrateStream` is the push form (`hash`, `end_hash`
  giving `MigratePhase::Write { output_bytes }` or `MigratePhase::Done`,
  `write` with an output budget that may be set at any point, `finish`; a
  metadata output is released whole by `finish`). New public items:
  `MigratePhase`, `MigrateStream`, `PathMigration`, `ErrorContext` and
  `MigrateError::engine_error` (the `Migration` fields `container`,
  `compression` and `operations_applied` and the `Compression` type were
  public here too, and are crate-private again: see "Changed (specs/020
  T054a)" above). `MigrateError`'s variants are
  struct variants (`Usage`, `OutOfMemory { message, context }`,
  `Engine { error, context }`, each `#[non_exhaustive]`) whose opaque
  `ErrorContext` fills the M9.2 error document's `source`, `container` and
  `compression` once selection has run. The
  `migrate` module is no longer `#[doc(hidden)]`: STABILITY.md section 8
  applies. Every entry point runs under the engine's panic guard; in Wasm
  room is reserved for the working record and the record checks
  (`SchemaRoom`) before the record is migrated (M12).
- **Tests:** `tests/migrate_corpus.rs` sweeps every vector of C-FROZEN,
  C-SOURCE and C-V100 (SC-003, M14.3), resolving `needs-input` with the
  default suggestions, and pins every decision in
  `tests/data/migrate/sweep.json`; a ledger chain FHR to FHP and FHGFF3
  built from corpus shapes; unit tests for payload identity, idempotence,
  determinism, tampered headers and payloads, gzip (multi-member,
  truncated) and BGZF (several blocks), the M15.1 worked example, the
  stream split every way (FASTA, CRLF, GFF3, metadata), the path variant
  and the limits; and a `migrate` fuzz target that builds valid files and
  compares the stream form with `migrate_bytes` (scheduled in CI). The
  sweep's golden pins need, warning and diagnostic codes and the output
  checksum, and every migrated output is checked against `changes[]`
  (M10.5).
- Internal, no behaviour change: `StripPump` can keep its header lines,
  report where the header block ended and where the latest header line was,
  and record a sniffed metadata container (it grows by about 40 bytes, also
  on wasm32); `combine` gains a deferred restamp (`Restamp`) and a stream
  that starts in its write pass; the YAML reader's block-scalar helpers
  are shared with migrate's side scan. Every existing output, including
  the frozen `python` and `test-narrow` profiles, is unchanged.

Added (specs/020 P10, FAIR-bioHeaders-Specification#330):
- **C ABI 0.8: `migrate` through the C API** (task T060;
  `contracts/migrate.md` M13.2). `fh_engine_migrate_bytes` and
  `fh_engine_migrate_file` (paths as pointer plus length; the ledger paths
  as arrays of pointers and lengths; no in-place output) take the M2
  options as one `snake_case` JSON document (NULL with length 0 is the
  defaults; a NULL `out_path` needs `check_only`) and return an
  `fh_migrated`: `fh_migrated_status` (`FH_MIGRATE_MIGRATED`,
  `_UNCHANGED`, `_NEEDS_INPUT`, `_REFUSED`), `fh_migrated_refused_by_limit`
  (exit 4), `fh_migrated_output`, `fh_migrated_report_json` (the M9 document with
  its keys in `camelCase`, as `fh_result_json` writes a report:
  `reportVersion`, `ledgerEntry`, `headerLine`; record content and
  vocabulary values are not re-cased; built from the engine's JSON value,
  never from re-parsed text), `fh_migrated_diagnostic_count`,
  `fh_migrated_diag_text` and `fh_migrated_diag_int` over three lists
  (`FH_MIGRATE_DIAGNOSTICS`, `_WARNINGS`, `_SOURCE_WARNINGS`),
  `fh_migrated_ledger_json` (the `snake_case` ledger with the result's
  entry merged into the caller's, written by `Ledger::rewrite_json`: a
  later minor `ledger_version` or an unknown key is `bad-ledger`, never
  downgraded; `FH_E_STATE` for a `check_only` result and for a migrated
  file result before a successful commit), `fh_migrated_commit` (renames a file result's output into
  place; `FH_E_STATE` for a second commit or an in-memory result) and
  `fh_migrated_free` (deletes an uncommitted temporary file). Also
  `fh_migrate_check_paths` with the file call's path arguments, and
  `fh_atomic_output_create`, `_write`, `_commit` and `_free`. A failed
  call returns `FH_E_INVALID_ARGUMENT` (usage error; an unknown container,
  an unreadable path or an input that is a directory is `bad-options`, also
  on Windows, which refuses to open a directory as a file),
  `FH_E_IO`, `FH_E_RANGE` (out of memory where the engine reports it, or
  copying the output, report or ledger for the C caller; building the
  documents themselves is not fallible), `FH_E_STATE` (host misuse) or
  `FH_E_INTERNAL`, and `fh_error_message` is the M9.2 error document in
  `camelCase` (plain text for `FH_E_NULL_ARG`, `FH_E_INVALID_HANDLE`,
  `FH_E_STATE` and a panic in the C layer itself; T054a item 29). No return code is added. The
  check-paths and atomic-output calls take the engine only to give their
  error document its provenance. Every entry point runs under the
  boundary's panic guard. `fh_abi_minor` is 8 (`ABI_VERSION` 0.8, so
  `fair_bioheaders_tools.ABI_VERSION` and every result's `abi_version`
  are `"0.8"`); `fhcore.h` is regenerated. `engine-python.yml` set
  `TOOLKIT_ABI_TRANSITION: '0.8'` until Tools-Python required ABI 0.8
  (release/ENGINE-RELEASE.md, "Changing the ABI"); the first Unreleased
  entry records that it is cleared. The capi README
  documents the binding and the behaviour changes the C ABI took under
  0.7 (the `family-1` default profile, V8, R11); `contracts/migrate.md`
  M13.2 lists the shipped signatures.
- **Engine additions for the bindings:** `MigrateError::bad_options`,
  `MigrateError::out_of_memory` and `MigrateError::out_of_memory_after`
  (with what the call had read) are public, and `Migration::to_json_value`
  and `MigrateError::to_json_value` (`#[doc(hidden)]`) give the documents
  as JSON values. `migrate_bytes` reserves one spare byte past the
  output, so a binding that appends a NUL does not copy it. An engine
  `InvalidArgument` (an input that is a directory, not a regular file,
  not seekable or replaced during the call) is now the usage error
  `bad-options` (exit 2), not an `Engine` error (exit 1), so the C return
  code, the document and the CLI exit code agree.
- **Tests:** `tests/migrate_abi.rs` (output byte-identical to
  `Engine::migrate_bytes` for plain and gzip input, the document equal to
  `Migration::to_json` modulo key style, needs-input resolved by edits,
  refused, unchanged, `check_only`, ledger merge and conflict, usage
  errors as documents, the file call with commit, free, same-file, I/O
  and argument errors, `fh_migrate_check_paths`, the atomic output), a
  unit test of the key conversion, a fault-injection test (the result's
  conversion running out of memory is `FH_E_RANGE` with the M9.2
  document, and the engine works afterwards) and the C header smoke test.
  After the review: a ledger the engine cannot rewrite, a record value
  200 deep under a raised `yaml_depth`, every document position of real
  migrated, needs-input, refused and error documents walked for
  `snake_case` keys (record keys with `_` and upper case kept), the
  ledger refused until a commit succeeds (and after one fails),
  `fh_migrated_refused_by_limit`, wrong-type and freed handles for every
  call, failed commits of both handles, a non-NULL empty path, a NULL
  ledger-path entry; the fault test covers metadata and FASTA input, and
  the tests that combine there share a lock (the hook is process-wide).

Added (specs/020 P11, FAIR-bioHeaders-Specification#330):
- **`migrate` in the Python binding** (task T061;
  `specs/020-spec-v1-support/contracts/migrate.md` M13.2; the binding copies
  the C ABI 0.8 choices). `Engine.migrate(data, container, operations=None,
  edits=None, ledger=None, check=False, label=None)` returns a
  `MigrateResult`: the M9 document as a dict (`snake_case`, `report_version`
  1.0) plus `output` (the migrated bytes, always plain, or None), with
  `report_json`, the document's text exactly as the engine wrote it (the
  dict's decimals are `float` unless `exact_decimals`, so write
  `report_json` for a report file). `Engine.migrate_path(input, output=None,
  container="auto", report=None, ledgers=(), patch=None, *, operations,
  edits, ledger, check, label)` returns a `PathMigration`: `report`, `report_json`,
  `commit()` (renames the temporary output into place), `ledger_merge()`
  (only after a successful commit of a migrated file, never for a check),
  `close()`, and a context manager that deletes an uncommitted output.
  `Engine.ledger_merge(ledger_json, entry, *, source="ledger")` writes the
  `snake_case` ledger through `Ledger::rewrite_json`;
  `fair_bioheaders_tools.migrate_check_paths(...)` and
  `AtomicOutput(target)` (`write`, `commit`, `close`, context manager) are
  the path checks and atomic writes for the host's report, ledger and
  compressed output. `operations`, `edits` and `ledger` take lists (Decimal
  values kept exactly) or JSON text; each part is read on its own
  (`MigrateOptions::from_part_json`, doc-hidden), under its own M12 options
  limits, so text cannot set another option, and a message names the part
  and counts positions from its start. A `close()` from another thread
  during an `AtomicOutput` write wins (the write deletes the file and
  raises), and a `write` of the wrong type is `TypeError` and keeps the
  file. Errors: a usage error is
  `MigrateUsageError` (a `ValueError`, with `code`, `pointer` and
  `document`, the M9.2 error document), including `bad-options` for an
  unknown container, an empty or NUL path, a `str` path the file system
  encoding cannot represent, a string with a lone surrogate or a
  non-finite number (an `int` past CPython's integer string-conversion
  limit is passed, and returned, exactly, whatever
  `sys.set_int_max_str_digits` sets and without the `decimal` C module, so
  also where only `_pydecimal` is built, as on CPython 3.15 runners; on
  Windows a lone surrogate in a `str` path is a valid WTF-16 name, and a
  hard link to the input is not caught, M13.1's open gap; a name the file
  system refuses, as APFS refuses bytes that are not UTF-8, is an
  `OSError`); a wrong Python type is `TypeError`; out of memory is `MemoryError`,
  I/O an `OSError` errno subclass, and engine failures the binding's usual
  exceptions, each with `document`; host misuse of a result's state (a
  second commit, a commit after `close`, a write after a commit, the ledger
  of a check or of an uncommitted migrated file) is `RuntimeError` with
  plain text (T054a item 29). Engine work runs with the interpreter
  detached; converting arguments and building the Python objects hold the
  GIL.

Added (specs/020 P12, FAIR-bioHeaders-Specification#330):
- **Wasm interface 0.12: `migrate` in the module and its hosts** (task
  T062; `contracts/migrate.md` M13.2, `specs/017-wasm-core/contracts/
  wasm-interface.md`). Seven exports: `fh_migrate_bytes(e, c, p, n,
  opts_p, opts_n)` (the M9 document in `snake_case`, `Migration::to_json`'s
  bytes; data = the output for `migrated` without `check_only`),
  `fh_migrate_stream_new/hash/hash_end/write/finish` (the input fed twice,
  as `migrate_path` reads its file twice: `hash_end` answers `write` with
  `output_bytes`, or `done` with the document; output is provisional until
  `finish`, and a pass 2 that differs ends `refused` with
  `MIGRATE.input-changed`) and `fh_migrate_ledger_merge(e, ledger_p,
  ledger_n, entry_p, entry_n)` (the ledger, `Ledger::rewrite_json`'s bytes,
  with one entry merged). Errors copy the C ABI's codes: a usage error is
  `FH_E_INVALID_ARGUMENT` with `"reason"` its code, memory that runs out
  `FH_E_RANGE` (never a trap: each `hash` and `write` reserves 256 KiB
  first, and every call reserves room in proportion to its options
  document, ledger and entry before reading them), and every failed
  migrate call but host misuse (`FH_E_STATE`, plain) carries the M9.2
  error document as a new trailing `"document"` key of the failure JSON
  (built in room sized from the error; absent when that does not fit,
  `"reason"` authoritative). An entry is read with the engine's bounded
  JSON reader: a duplicate or unknown key is `bad-options`. `fh_stream_free` frees a migrate stream. Hosts
  accept only 0.12. JS: `engine.migrate`, `migrateStream`
  (`MigrateStream`), `migrateChunks`, `ledgerMerge`, and on Node
  `migrateFile`, `checkPaths` and `AtomicOutput` (the module has no file
  system, so the same-file check and the atomic write, M10.6, are the
  host's); `FhError.document`. Java: `FhEngine.migrate` (whole and from a
  `SequenceSource` read twice), `migrateStream` (`FhMigrateStream`),
  `ledgerMerge`, `migrateFile`, `FhMigratePaths`, `FhAtomicOutput`;
  `FhException.document()`. Both hosts' `migrateFile` opens the input
  once, makes the temporary file only when there is output, and refuses
  a check with an output and a migrating input without one
  (`bad-options`); their same-file check reads an existing path as given
  and a new one by its system-resolved parent (`link/..` is never
  collapsed as text). The C ABI is unchanged; the engine gains two hidden
  accessors for the module's room estimates
  (`MigrateError::context_migration`, `Migration::source_record_values`),
  and holds a ledger's source name once per ledger rather than once per
  entry (a long name over many entries no longer costs entries × its
  length; internal, no API change), and gains the hidden
  `Number::text_bytes_bound` (a number's source and canonical text,
  bounded without building either) and `Number::canonical_zeros` (the
  zeros an exponent expands to, exactly). JS `AtomicOutput` copies only a
  target's permission bits (never setuid, setgid or sticky).
- **Tests:** 915 parity cases (`migrate`, `migrate_stream`,
  `ledger_merge`; 44,607 in all) replayed byte for byte in Node and
  Chicory; `tests/shapes.rs` checks the M14.4 parity set's documents,
  outputs, usage-error document and ledger against the engine's, and that
  the PyO3 and C ABI sources build theirs from the same values (T063);
  `js/test/migrate-atomic.test.mjs` and `MigrateAtomicTest.java` (a
  read-only directory, a failure before the rename, no stray temporary
  file, same-file by identity, link and folded name, a symbolic output);
  API tests in both hosts; memory sweeps of the chunked migrate
  (`api-memory-10.test.js`, `FhCoreTest`): `FH_E_RANGE` or the result at
  every step from 0 bytes free, in `hash` and `write`, plain and gzip, and
  of large options, ledgers and entries (`api-memory-11.test.js`,
  `FhCoreTest`). CI runs `test/*.test.mjs` too.

Changed (specs/020 T022b, T022c):
- **Behaviour change: the Python binding's `Engine()` default profile is
  now `family-1`**, the Rust, C and Wasm default (raw-main read as v1.0.0,
  rule V8, and the v1.0.0 targets `migrate` needs). Pass `"python"` to keep
  the previous reading; Tools-Python names it explicitly
  (`_engine.PROFILE`). The binding's tests that compare with the
  toolkit 0.13 reference run `python` explicitly.
- **The GFF3 header-report parity manifest gains nine `##species` /
  `taxon.uri` OBO and ITIS entries** (2437 entries, one Wasm parity
  case each: 43,692 cases; T022c). Under the
  FHGFF3 1.x contracts neither form is read; their results reproduce
  exactly with the pinned Tools-Python `3380f95`. The matching
  `cross_check` change (OBO PURL and exact ITIS TSN comparison under an
  FHGFF3 2.0 contract) is a Tools-Python PR, as `bioheaders/` is
  Tools-Python's. The header-report guard samples entries by a digest of
  their identity, so added entries no longer reshuffle it.

Specification v1.0.0 while it was prepared (#331 at `896341a`; this release
bundles the same schema bytes from the v1.0.0 tag):
- **The prepared v1.0.0 bundle now tracks Specification `896341a`**
  (was `6c89838`; kept reachable by the Specification branch
  `prep/v1.0.0-896341a`). FHR 3.0, FHP 2.0 and FHGFF3 2.0 add a
  trailing-line-feed guard, `"not": {"pattern": "\n"}`, beside every
  `$`-anchored string pattern, so hosts whose `$` also matches before a
  final line feed (Python `re`, PCRE, Java) reject a value ending in `\n`
  too. The `C-V100` suite has 478 vectors (was 470): the 8 new
  trailing-line-feed vectors all pass, and the 8 known R11 gaps (P7) are
  unchanged (since cleared by P7). No verdict changes; the engine (ECMA-262 `$`) already rejected
  those values. Under the v1.0.0 contracts such a value now gets one more
  schema error per guarded pattern at the same pointer, the guard's, before
  that pattern's (an author `uri` has two: `agentUri` and its `nameType`'s
  `then`), worded as Python `jsonschema` does (`'…\n' should not be valid
  under {'pattern': '\n'}`). In the header report, convert and combine
  (the toolkit-parity messages), the R15 "the key … contains a line feed"
  wording is now used only for the R15 key guard under `propertyNames`, not
  for the same `not` beside a value's pattern. The validate report's
  diagnostics never used that wording for keys: an extension key with a
  line feed still gets `R15.unknown-field` plus a `SCHEMA.*` error there
  (a follow-up in specs/020 tasks.md). A failing v1.0.0 author `uri` with a
  trailing line feed now quotes its value in five error messages (about
  six copies with the record's own), against
  the 4 bytes per text byte the Wasm schema room reserves
  (`PER_SCHEMA_TEXT_BYTE`); the room is to be re-measured for v1.0.0
  records (specs/020 tasks.md). The pattern-portability test's list of
  unguarded fields is now empty (no field relies on `format: uri` alone),
  and it pins 16, 26 and 29 `$`-anchored patterns in FHR 3.0, FHP 2.0 and
  FHGFF3 2.0, of which 12, 18 and 20 carry the line-feed guard. The
  released `python` and `test-narrow` profiles select the same bytes as
  before; reports' `bundle_id` and `bundle_manifest_sha256` change because
  the manifest does.

Breaking (specs/020 P2, FAIR-bioHeaders-Specification#330):
- **The engine's default profile is `family-1`: raw-main reads as
  Specification v1.0.0 (FHR 3.0, FHP 2.0, FHGFF3 2.0).**
  `EngineBuilder::new`/`Engine::new` (`DEFAULT_PROFILE`), `fh_options_new`
  and `fh_engine_new` without options (C ABI) and `engine()` without a
  profile (Wasm: JS and Java) now use the new `family-1` profile: every
  bundled release from v0.3.0 to v1.0.0, current release v1.0.0, the `fht`
  draft lane. A raw-main citation, and a `schema` value rule V5 reads as FHR,
  selects the v1.0.0 contract (`main (v1.0.0)` in V4 messages; the V5
  near-miss suggestion names `…/fhr/v1.0.0`). Reports carry
  `profile_id: "family-1"` and its digest. The `python` and `test-narrow`
  profiles keep their bytes and their behaviour: select `python` to keep
  reading raw-main as v0.8.0. The Python binding's `Engine()` followed
  later in this release (specs/020 T022b, above).
  The profile default changes neither interface version: the C ABI stays
  0.7, and a C or Wasm host detects the default through the result provenance (`FH_PROV_PROFILE_ID`,
  `provenance.profile_id`) or the profile list (`FH_CAP_PROFILES`,
  `capabilities.profiles`, where `family-1` is now listed first, before
  `python` and `test-narrow`). On C and Wasm hosts that keep the default,
  raw-main FHR 2.x and FHP/FHGFF3 1.x files stay valid but now carry a
  `V8.earlier-major` warning, and `capabilities().rules` gains `V8`.
- **Rule V8 (earlier-major compatibility).** A raw-main `fhr.json`,
  `fhp.json` or `fhgff3.json` citation (either repository name), or an FHR
  value V5 reads, whose `schemaVersion` is a string `"M.N"` with M below the
  profile's current major reads against the highest profile release (prepared
  releases skipped) whose contract of that type is `M.K` with K ≥ N: under
  `family-1` that is v0.8.0 for FHR `"2.0"`/`"2.1"` and FHP/FHGFF3
  `"1.0"`–`"1.2"`. Selection reports `rule: "V8"`, and a new warning
  `V8.earlier-major` (selection layer, pointer `/schema`; registry append
  only) names the stated version and the release read, for example
  `schemaVersion "2.1" via the raw-main schema URL is read as FHR 2.1
  (v0.8.0); cite https://w3id.org/fair-bioheaders/fhr/v0.8.0
  or move to schemaVersion "3.0"`. Not covered, as SCHEMA-VERSIONS V8 says:
  a version no release carries (`"2.5"`), leading zeros (`"2.01"`), the FHR
  strings `"1.0"` and `"1"`, numbers, versioned URLs (V2, V3), FHR 1 (V6) and
  drafts (V7). V8 never applies under `python` or `test-narrow` (their
  current majors are the earliest with a two-part version). The C-FROZEN and
  C-SOURCE suites pass unchanged under `family-1`. A V5 value in the
  warning is quoted and escaped like every other `schema` in a message. A
  record V8 reads gets no "read as FHR against the current schema … did
  you mean …/fhr/v1.0.0?" near-miss beside it; a type mismatch keeps a
  shorter V5 note, e.g. `schema 'https://w3id.org/fair-bioheaders/fhp/2.0.0'
  is not a FAIR-bioHeaders schema URL; read as FHR, not FHP (rule V5)`.
- **The microdata export and read select by the engine's profile.**
  `Engine::microdata_export`, `microdata_embed`, `microdata_read` and the
  `*_family` entry points used `python` whatever the engine's profile; under
  `family-1` they now read raw-main as v1.0.0, accept `…/fhr/v1.0.0`, and
  read a raw-main record that states `"2.1"` as `v0.8.0` (rule V8). The free
  functions `read_article_record` and `build_microdata_contract` keep
  `python`; `read_article_record_in` and `build_microdata_contract_for`
  take a profile; `build_microdata_contract_for` returns a `Result`, and a
  profile whose current release ships no schema for the family (e.g.
  `test-narrow` and FHT) is an unsupported-microdata error, not a panic.
  In the Python binding,
  `Engine(profile="family-1")` or `Engine(profile="test-narrow")` now gets
  that profile's microdata export, embed and read. Untyped
  `schemaVersion` text (no `data-fhr-type`) selects as the string that
  validation sees, except text whose number is exactly 1 (`1`, `1.0`,
  `1e0`), which still binds V6: untyped `2.1` under `family-1` reads as
  v0.8.0 instead of failing with a contract mismatch.
- **The V6 warning names the current FHR contract version from the bundle's
  `contracts` table** (`move to schemaVersion "3.0"` under `family-1`,
  `"2.1"` under `python`, as before).
- **Start-up cost of the default engine.** `family-1` compiles fourteen
  schemas (the `python` profile eleven): measured natively over 40
  `Engine::new` runs, 5.2 ms and 3.11 MB live heap instead of 3.9 ms and
  2.38 MB (`python`, unchanged). A Wasm engine built with the default
  options holds the same extra 0.73 MB.
- **`test-v1-prepared` is removed** (it was test-only); `family-1` replaces
  it in the profile lists (`capabilities().profiles`, `FH_CAP_PROFILES`, the
  Wasm engine info and the Python binding), listed first. Tests that compare
  with the toolkit 0.13 reference (combine, convert and header report parity,
  the C ABI writer projections) run the `python` profile explicitly.

Prepared (specs/020 P1, FAIR-bioHeaders-Specification#330):
- **The v1.0.0 contracts are bundled as a prepared release.** FHR 3.0,
  FHP 2.0 and FHGFF3 2.0 from FAIR-bioHeaders-Specification#331 at
  `6c89838` (not yet merged or tagged; now `896341a`, see the refresh
  entry above) are compiled in, digest-pinned, with
  a `v1.0.0` release row, a `prepared` entry naming that commit and a
  `contracts` table (file → header type and contract version) for rule V8.
  The released `python` and `test-narrow` profiles do not list v1.0.0: under
  them a v1.0.0 citation was still an unsupported schema version (V4) while
  the release was prepared, and is `NOTRUN.outside-profile` in this release;
  their bytes are unchanged. Reports' `bundle_id` and
  `bundle_manifest_sha256` change because the manifest does. The `C-V100`
  conformance suite runs the #331 vectors under `family-1`: at `896341a`,
  401 of the 409 vectors in the engine's scope pass and the other 8 are
  listed gaps (R11 as an error, P7), each pinned to its observed wrong
  outcome (since cleared by P7). `engine_release.py preflight`
  refuses to release an engine whose bundle holds a prepared release;
  `refresh_bundle.py --spec` refreshes the row from the v1.0.0 tag first
  (the tag must exist in the canonical repository and clear `preRelease`;
  every byte is read from the commit).
- **An engine compiles only the schemas its profile can select** (and every
  FHGFF3 base the FHGM registry names). The `python` profile compiles the
  same eleven files as before, so its `Engine::new` time and memory are
  unchanged.

Breaking change for JavaScript (Tools#326):
- Pair Wasm interface 0.11 with the matching hosts. The enabled
  `fhgmCheckModels` result now includes B1, separates blocked prerequisites
  from model rejections and preserves independent K2 through K5 evidence.
  Unknown options are rejected. Raw callers add flag 4 to request this
  report. Flag 1 alone retains the historical report.

## 0.10.0 — 2026-12-19

Engine fixes since 0.9.0, mostly for the Wasm module's behaviour at the
edges of its memory and for very long numbers: a very long number is read
and written in time linear in its digits (Tools#307), the gzip decoder's
memory is a typed error and a Wasm gzip decoder made with memory nearly
full is `FH_E_RANGE` instead of a trap (Tools#310, Tools#329), the
whole-input combine returns a sequence's rejection before reserving its
output (Tools#314), the Wasm SeqCol stream no longer traps with almost no
memory free (Tools#320), a YAML flow collection with very many items is
`FH_E_RANGE` in Wasm (Tools#336), and several number edge cases (exponents
at the `i64` limits, integers past 1,000 digits, very long fractions) are
exact (Tools#334, Tools#335, Tools#333). The Java host's compiled-module
cache is corrected (Tools#338). Rust code that matches `EngineError`
exhaustively needs a new arm (Upgrading, below). The C ABI stays 0.7 and
the Wasm interface 0.10, so the toolkit's pin is unchanged and 0.10 Wasm
hosts keep working. As in 0.9.0, the Wasm module, npm package and Maven
jars are attached to the GitHub Release and are not published by CI. No
dependency changed: the notices change only in the workspace crates'
versions.

Upgrading:
- **Rust source break for exhaustive matches (Tools#329).** The public
  `EngineError` enum in `core-v0.9.0` allowed callers to match all six
  variants without a wildcard. Those matches now fail to compile with
  E0004. Add an `EngineError::DecoderMemory(err)` arm and report
  `err.out_of_memory_message()` as a resource failure. Input validity
  remains unknown when the gzip decoder runs out of memory.
  This is the next minor release the variant was held for; any 0.9.x
  backport must preserve the six-variant enum. The C ABI stays at 0.7
  and the Wasm interface at 0.10.
- **The C ABI is unchanged at 0.7**: no symbol or signature changed. The C
  library maps the new `EngineError::DecoderMemory` to `FH_E_RANGE` (a
  stream fed into it is poisoned, as for an internal error); the toolkit
  keeps working with this engine under its ABI 0.7 pin.
- **Behaviour changes (native and Wasm).** The canonical text of an
  integer of more than 1,000 digits is its digits, not `<digits>e0`, and
  metadata JSON writes it as digits (Tools#335); a decimal with a very long
  fraction is valid where it was refused as infinite, and a decimal with
  an exponent of -655,360 or below and a mantissa of about 65,213 digits
  or more is no longer read as a larger value (infinity, or a wrong
  nonzero value) (Tools#333); numbers with exponents at the `i64` limits
  are read where they were an internal error (a debug-build panic, or a
  Wasm trap that poisoned the instance), and a written exponent of
  `-9223372036854775808` is now accepted, so their canonical text reads
  back (Tools#334). Details under "Changes".

Known issues: none open at the time of the release.

Changes:

Fixed:
- **An integer of more than 1,000 digits is written as its digits, so
  its JSON reads back as an integer (spec 017 T093, Tools#335).** Its
  canonical text (`Number::canonical()`, so `json_text()`, `Display` and
  the C ABI's `fh_value_number_text`) was `<digits>e0`, a decimal's
  form, and metadata JSON (`Value::to_json`: Wasm `metadata`, the C
  ABI's parent-link reference metadata) wrote `<digits>e+0`, which reads
  back as a decimal: a 50,000-digit integer written this way then failed
  R13. Integers are now plain digits at any length; decimals keep the
  exponent form past 1,000 digits. The same integers' schema messages
  and YAML duplicate-key messages show the digits, as Python does.
  Emitted headers, checksums and every validation outcome are
  unchanged (header lines already wrote the digits). A Python host that
  reads such metadata JSON with `json.loads` now gets Python's
  4,300-digit `ValueError` for a longer integer, where `<digits>e+0`
  loaded silently as `inf`.
- **A finite decimal with a very long fraction is no longer refused as
  infinite (spec 017 T094, Tools#333).** A decimal with 655,360 or more
  digits after its point, such as `1.000…01`, was read as infinity on its
  way to `f64` (Rust's float parser stops reading an exponent at 65,536),
  so R13 refused it. More generally, a decimal with an exponent of
  -655,360 or below and a mantissa of about 65,213 digits or more was
  read as a larger value: infinity (long fractions of values near
  `f64::MAX` or of tiny values too), or a finite nonzero value where the
  value underflows to 0. R13 now decides overflow from
  the digit count and the exponent (a value overflows binary64 only when
  its magnitude rounds above `f64::MAX`), and such a value's nearest
  binary64 is rounded correctly, as Python's `float()` reads it: the
  record is valid and its header writes `1.0`. Every other number's
  `to_f64` and R13 result is unchanged. The Python binding's
  `exact_decimals` now builds each `Decimal` from its sign, digits and
  exponent (the same value), so a decimal of more than 4,300 digits also
  loads where `decimal` is the pure-Python `_pydecimal`, which refused it.
- **Java (Chicory): a second parse of the same module runs compiled (spec
  017 T091, Tools#338).** `new FhCore(module, true)` reused a compiled
  machine factory for any module *equal* to one already compiled, and
  Chicory's modules compare by structure, so a second `Parser.parse` of the
  same bytes, or a module differing only in custom sections, failed with
  `IllegalArgumentException("Instance module does not match factory
  module")`. Its cache also never released a module, its classes or their
  class loader. Translated class bytes are now cached by the module's digest
  (SHA-256 of its bytes; softly held, about 2 MB for the bundled module), and
  each module object gets its own copy of the classes from them (a fraction
  of a second rather than seconds of translation; each live module object
  costs its own class metadata), shared by its instances and collected with
  the last of them. A module without a digest is translated for every
  instance. `FhCore.load()` and `FhCore.loadInterpreted()` are unchanged, and
  `new FhCore(FhCore.bundledModule(), true)` (which was not affected) still
  translates once and keeps its classes for the life of the JVM.
- **Numbers whose exponent is at the `i64` limits are written exactly,
  not a panic, and their texts read back (spec 017 T092, Tools#334).**
  `Number::canonical()` (so `json_text()`, `Display` and `==`) and
  `expanded_digits()` overflowed `i64` for a nonzero number whose
  exponent is `i64::MIN` or within its digit count of `i64::MAX`. R13
  refuses the large ones before any of these calls, but not the tiny
  ones: a record with `x-n: 0.1e-9223372036854775807` (JSON or YAML)
  failed when read, validated, combined or converted: natively an
  internal error ("attempt to negate with overflow" in a debug build,
  "capacity overflow" in a release build), and in Wasm a trap that
  poisoned the instance (FH_E_INTERNAL, "canonical number text is valid
  JSON: EOF while parsing a value", from `Value::to_json`). Such numbers
  are now read as any other; their canonical text is the exponent form
  (`1e-9223372036854775808`), exact, and no allocation grows with the
  exponent. So that this text reads back, the written exponent of a
  decimal may now be any `i64`, `-9223372036854775808` included (before,
  `-9223372036854775807` to `9223372036854775807`); a number is still
  refused when its written exponent is past `i64` or, less the digits
  after its point, goes below `i64::MIN` (`0.1e-9223372036854775808`).
  Every number read before reads and is written as before.
- **Wasm: a YAML flow collection with very many items is `FH_E_RANGE`, not
  a trap (spec 017 T090, Tools#336).** The YAML reader checks an outermost
  flow collection (`[...]`, `{...}`) against PyYAML's reading whole before
  its first node is read, and that check's tables (the text as chars, its
  tokens, its events, each scalar's text and the copies the events keep)
  grew with every item, past `yaml_nodes`, beyond the working room a read
  reserves (charged by nodes up to that limit). So combining YAML metadata
  whose `x-m:` was a one-line list of 150,001 items trapped from about 16
  to 20.9 MiB free ("memory allocation of 4194304 bytes failed"), and so
  did validate, verify, convert (whole and chunked), restamp, the chunked
  combine, the parent-link call and FHGM for that shape, flow mappings,
  nested flow lists and strings over 4 KiB after or before many items. The
  check now keeps events only for the nodes the node limit lets through,
  and scalar text only for as many scalar tokens (every scalar event
  within the limit comes from one of them), building none for a scalar
  token past them (the loader never compares those; the scan still reads
  the whole collection, so every refusal is found as before). In Wasm, in
  every call that reserves room for its record checks, everything the
  check allocates grows fallibly: running out is that call's `FH_E_RANGE`
  (in combine, "memory ran out reserving room to check the metadata").
  Such collections also need less memory (the first combine result for the
  list of integers at 15.8 MiB free, was 20.9; a flow mapping of 150,001
  keys at 31.2 MiB, was none by 48). A read within the node limit
  allocates exactly as before, so its least memory is unchanged; natively
  nothing changes but that saving. Results are unchanged whenever memory
  suffices (parity cases identical). The FHGFF3 header report, which
  reserves no room for reading records, is as before. C ABI 0.7, Wasm
  interface 0.10.
- **Wasm: a gzip decoder made with memory nearly full is `FH_E_RANGE`, not
  a trap (spec 017 T088, Tools#310).** zlib-rs (under flate2) asserts that
  its inflater's allocation succeeds, so making a gzip decoder with memory
  nearly full panicked, and the calls that reserve no working room before
  the decoder trapped there (`FH_E_INTERNAL`, the instance poisoned): the
  chunked SeqCol's first gzip feed with under about 110 KiB free, and the
  FHGFF3 header report (`fh_gff3_header_report`) of a gzip target or
  genome. `gzip::Decoder::try_new` reserves the decoder's 64 KiB output
  buffer fallibly and, in Wasm, a block of the inflater's exact layout
  (`gzip::INFLATER_BYTES`, `INFLATER_ALIGN`), which the module's allocator
  hands to the inflater; every caller reports the failure as its
  out-of-memory error (`FH_E_RANGE`, `MemoryError`), never a verdict (for
  the header report, which still reserves no room, only the decoder's
  construction is covered). Whenever memory suffices results are
  unchanged, and each call's least memory is unchanged within
  build-to-build variation (about 10 KiB). No dependency change: a
  fallible constructor in zlib-rs and flate2 would make the hand-off
  unnecessary (the residual is in `specs/017-wasm-core/tasks.md`, T088).
  C ABI 0.7, Wasm interface 0.10.
- **Reading a very long number no longer takes time quadratic in its
  digits (spec 017 T089, Tools#307).** A number keeps its mantissa as the
  decimal digits of its literal (ranges of the lexeme, no copy) instead of
  a `num-bigint` `BigInt` built with its quadratic decimal parse; the
  canonical text, the JSON text the schema check reads, the header
  writer's `str(int)` and Python's digit-limit checks come from those
  digits (and `as_i64` past 19 digits, where their count decides; for 19
  digits or fewer it still builds the value), and a decimal's trailing
  zeros are dropped by counting them (they were divided out one at a
  time, also quadratic). A binary
  integer is built only where arithmetic needs one (`Number::to_bigint`:
  Python dict keys, the GFF3 header report's comparisons, FHT C1, the
  PyO3 conversion), by halves (O(M(n) log n), new internal `radix`
  module). A `0x`/`0o` literal's value stays binary, as before, and is
  written in decimal by `num-bigint` (which already works by halves)
  where a text needs it.
  Measured on one machine (release builds; `x-n: 1000...0` in an
  otherwise valid FHR record, 900,000 digits): natively, validating then
  reading the metadata 2.88 s → 0.14 s (YAML) and 2.82 s → 0.010 s (JSON),
  `combine_bytes` 4.80 s → 0.18 s; in Wasm under Node, verify 20.7 s →
  0.08 s and combine 32.2 s → 0.27 s; under Chicory (JDK 21, the jar's
  translated module, first call in a fresh JVM, on a loaded machine)
  verify 48 s → 1.5 s and combine 178 s → 3.9 s. Time is now linear in
  the digits (3,000,000 digits under raised limits: natively validate and
  read 54 s → 0.39 s, combine 66 s → 0.61 s; Node 0.28 s and 0.91 s); a
  decimal of 270,000 digits ending in zeros took about 44 s to read and
  now takes milliseconds. A long `0x` literal still costs `num-bigint`'s
  decimal printing at each step that writes it, as before (natively
  0.32 s per read of 900,000 hex digits, before and after). Memory is
  lower for decimal literals (natively 28.9 → 24.9 MB to read 900,000
  digits, 32.3 → 27.7 MB to combine them; in Wasm the least free memory
  a combine needs and the linear memory after it are the same or
  smaller) and the same for `0x` literals. Every result is
  byte-identical:
  the value, its texts, diagnostics and outputs (a differential test
  against the previous implementation over generated literals, 4,000 by
  default and more through `FH_NUMBER_ROUNDS` (150,000 were run in
  development): signs, leading and trailing zeros, `0x`/`0X`/`0o`,
  points, exponents to the `i64` limits, malformed text, up to 41,000
  digits; the parity cases unchanged). No digit limit is added: integers
  stay exact at any length (W0). The Rust API, C ABI (0.7) and Wasm
  interface (0.10) are unchanged.
- **Wasm: a SeqCol stream no longer traps with almost no memory free**
  (Tools#320, review of #327). A small allocation that met full memory
  released the allocator's 64 KiB emergency block, the collection (a long
  name's buffer, or the names and identifiers of later records) then grew
  fallibly into it, and the feed's small result allocation trapped and
  poisoned the instance (or, before a byte that is not UTF-8, the error's
  message did). Now the digester drops the collection before it builds any
  error, and the SeqCol stream checks after each step, and a SeqCol call
  before writing its document, that the block is held, taking it back if
  it was released; when it cannot be taken back (that needs 64 KiB free in
  one piece, so also when the block was only released and partly used),
  the reading stops as out of memory, the collection dropped: `FH_E_RANGE`
  from `finish` (or the whole-input call), and the instance stays usable.
  Results are unchanged whenever memory suffices. A call in which the
  block was released needs up to 64 KiB more free memory than before, or
  is `FH_E_RANGE`. Native builds, the C ABI (0.7) and the Wasm interface
  (0.10) are unchanged. New Rust API (additive):
  `SeqColDigester::fail_out_of_memory`.
- **The in-memory combine returns a sequence's rejection before reserving
  its output, and no longer inflates a gzip sequence whole before framing
  it (spec 017 T087, Tools#314).** `Engine::combine_value`, so
  `combine_bytes`/`restamp_bytes` in every binding (C
  `fh_engine_combine_bytes`, PyO3 `Engine.combine` on bytes, Wasm
  `fh_combine_bytes`):
  - A gzip/BGZF sequence is first measured by a dry run of the strip (the
    strip's own pipeline into a sink that keeps nothing), replacing the
    pass that inflated the whole sequence only to count it. The dry run
    returns what the single pass returns first, in its order: the strip's
    rejection or call failure (R7, R10, G1, `LIMIT.*`, R1 for a truncated
    or trailing-garbage stream), then a GFF3 line 1 that is not a version
    line (G1, judged as the payload passes), then a header that cannot be
    written, then for a GFF3 sequence that is one version line with no
    line end the G1 its stamped header gets. It stops at the first
    rejected byte. Rejections that come only once the header is stamped
    (a stamped record failing validation, a generated header past
    `header_bytes`/`header_lines`) still come after the output buffer, as
    before. Otherwise it gives the
    payload's exact size, which the output buffer is reserved at.
  - A plain sequence whose output buffer (or, in Wasm, the room beside it)
    does not fit gets the same dry run before the error.
  - So a sequence rejected at its first bytes (a BOM, a late header line,
    a GFF3 header before its version line, a header over `header_bytes`)
    whose output would not fit is that rejection instead of
    `FH_E_RANGE`/`MemoryError`, and a gzip one is rejected in milliseconds
    instead of after a full inflate. Measured (a loaded 8-core machine, so
    timings are approximate): a gzip FASTA of a BOM and 5 GiB, Node,
    26.0 s and `FH_E_RANGE` before, 0.036 s and R7 now (a late header,
    G1 and a header over the limit likewise, 20-26 s before, 0.04-0.09 s
    now); natively 0.53 s before, under 1 ms now. With 8 MiB free beside
    the inputs, every 64 MiB rejected shape (plain, gzip, BGZF) was
    `FH_E_RANGE` before and is its rejection now. A combine that is
    written takes the same time within noise (natively 1 GiB gzip
    3.3-3.6 s, 512 MiB plain 1.7 s, both before and after): the dry run
    replaces the counting pass, and a plain sequence runs it only when its
    buffer does not fit.
  - In Wasm the framer's room for a gzip/BGZF sequence, and its GFF3
    lead's, are sized by what the dry run measured (three times the header
    block it held, three times its line 1), not charged at `header_bytes`.
    The least memory a gzip combine needs falls to a plain one's (Node,
    a 2 MiB FASTA: 5.5 MiB free beside the inputs before, 2.5 MiB now; a
    gzip GFF3: 10.1 MiB before, 2.1 MiB now), and under a raised
    `header_bytes` (1 GiB) a gzip combine, which was `FH_E_RANGE` at any
    memory (it was charged several GiB of room), gives its result from
    2.5 MiB free.
  - Whenever memory suffices the outputs, checksums, diagnostics and their
    order are unchanged: the parity cases are byte-identical to 0.9.0's,
    and the whole-input combine now joins the chunked combine's
    differential against `combine_path` (every parity input plain, gzip
    and BGZF, and the synthetic shapes under default and narrow limits).
    The C ABI stays 0.7 and the Wasm interface 0.10: only some
    `FH_E_RANGE`/`MemoryError` became the result.

## 0.9.0 — 2026-12-13

Wasm interface 0.10 (0.9 in 0.8.0): a chunked convert, so a Wasm host
converts a FASTA of any size in bounded memory, and a verify stream whose
memory is bounded and reserved like the other streams', so verify,
`fh_verify_bytes` and `fh_convert_bytes` run out of memory as `FH_E_RANGE`
instead of trapping. A header block over both the header limit and the
in-memory limit now reports the limit crossed first in byte order, however
the input is split (Tools#319): some inputs over both limits get a
different diagnostic (Upgrading, below). The C ABI stays 0.7, so the
toolkit's pin is unchanged. Native results are otherwise unchanged. As in
0.8.0, the Wasm module, npm package and Maven jars are attached to the
GitHub Release and are not published by CI. No dependency changed: the
notices change only in the workspace crates' versions.

Upgrading:
- **Wasm hosts must use a 0.10 module.** The 0.10 JS and JVM hosts refuse
  every other 0.x module, 0.9 included (minors match exactly), and older
  hosts refuse a 0.10 module. Use the npm package and jar from the same
  release as the module.
- **New host API (additive).** JS: `engine.convertStream`,
  `engine.convertChunks`, `ConvertStream`. Java: `FhEngine.convertStream`,
  `FhEngine.convert(from, InputStream, to, chunkSize)`, `FhConvertStream`.
- **New Rust API (additive).** `Engine::convert_stream`,
  `Engine::try_convert_bytes`, `ConvertStream`, `Engine::try_verify_bytes`,
  `Verifier::bounded`, `Verifier::try_feed`, `Verifier::try_finish`,
  `VerifyError`, `VERIFY_ROOM`.
- **The C ABI is unchanged at 0.7**: no symbol or signature changed, and the
  toolkit (`fair-bioheaders`) keeps working with this engine in
  `BIOHEADERS_ENGINE=rust` mode under its ABI 0.7 pin.
- **Behaviour changes:**
  - **Changed limit diagnostics (Tools#319).** For inputs over both
    `header_bytes` and `in_memory_decompressed_bytes` where the in-memory
    limit (three copies a header byte) is crossed first, `LIMIT.header-bytes`
    becomes `LIMIT.in-memory-decompressed-bytes`: from the whole-input calls
    that frame a plain input in one piece (`strip_bytes`, `try_strip_bytes`,
    `combine_bytes`, `combine_stream_bytes`, and their C, PyO3 and Wasm
    forms) and from any stream fed such a block in large pieces, in every
    binding. A metadata input over both `metadata_bytes` and the in-memory
    limit likewise reports the one crossed first (never with the default
    limits). The FHGM model check now applies the in-memory limit to its
    carrier's header block, so it reports
    `LIMIT.in-memory-decompressed-bytes` where it read the carrier or
    reported `LIMIT.header-bytes`. Inputs over one limit, or where the
    header limit is crossed first or at the same byte, are unchanged.
    Details and examples under "Changed" below.
  - In Wasm, verify, the verify stream and convert reserve their working
    room: they now need about 518 KiB free beside the engine (the fixed
    512 KiB evaluation room; table below) where plain verify needed none,
    and they return `FH_E_RANGE` (host code 4) when short instead of
    trapping. A 1 MiB chunk now needs about 0.5 MiB beside the chunk
    (about 3.1 MB before).

Known issues:
- Reading a very long integer takes time quadratic in its digits (about 35 s
  for 900,000 digits in Wasm; Tools#307; fixed in 0.10.0).
- Constructing a gzip decoder can trap when the Wasm module's memory is
  nearly full (Tools#310; fixed in 0.10.0).
- The whole-input combine's count-then-reserve can turn a cheap sequence
  rejection into `FH_E_RANGE` and a full inflate (Tools#314; fixed in 0.10.0).
- The Wasm SeqCol stream can trap instead of returning `FH_E_RANGE` on a
  64 KiB chunk of one long name with no memory free (Tools#320; fixed in 0.10.0).

Changes:

Wasm interface 0.10: a chunked convert (`fh_convert_stream_new/feed/finish`),
the verify stream's read of a sequence file with convert's writer at its
finish, so a Wasm host converts a FASTA of any size in bounded memory. The
verify stream's memory is now bounded and reserved as the other streams'
is: each feed and the finish reserve room, a chunk is framed in place
rather than copied (except while the transport, the container or a header
line is undecided), the header block, the GFF3 directives it compares and
the report are allocated fallibly and exactly sized, the record's
evaluation room is reserved and its checks run under the check room. So
the verify stream, `fh_verify_bytes` and `fh_convert_bytes` run out of
memory as `FH_E_RANGE` instead of trapping. The C ABI stays 0.7.
Native results are unchanged except for the limit order of Tools#319
(Changed, below).

Least memory in Node (free bytes beside the engine; measured with a
581-byte FASTA, bisected then swept in 256-byte steps, memory held in one
block or in every free block):

| Call | main (0.9) | 0.10 |
| --- | --- | --- |
| `fh_verify_bytes`, plain | 0 (fits in the emergency block) | 530,176 / 611,072 |
| `fh_verify_bytes`, gzip | traps below about 57-122 KB | 643,072 / 724,224 |
| verify stream, plain | 0 | 530,176 / 600,576 |
| verify stream, gzip | traps below about 57-122 KB | 643,072 / 724,224 |
| `fh_convert_bytes` | traps when short | 530,176 / 648,704 |
| convert stream | - | 530,176 / 640,000 |
| convert stream, gzip | - | 643,072 / 762,368 |
| any of them, 1 MiB body | traps (the verify stream copied a 1 MiB chunk twice: about 3.1 MB) | about 0.5 MiB beside the chunk |

The floor is the fixed 512 KiB of the record's evaluation room; it no
longer grows with the input (the same for a 2 MiB and a 16 MiB FASTA in
64 KiB chunks), only with the header block or metadata (12 bytes a byte,
512 a YAML node, plus the check room: about 23.5 MiB for a header of 5,000
short lines). Near the floor a fresh engine can fit or not at random
within a narrow band, since its lazily compiled schema validator follows
the CSPRNG-seeded hashing: `FH_E_RANGE` or the result, never a trap.

Changed:
- **Limit order: the first limit crossed, in byte order (Tools#319; decided
  2026-12-13).** A header block over both `header_bytes` and
  `in_memory_decompressed_bytes` reports the limit crossed first, however
  the input is split, in every stream and whole-input call (verify and
  validate, strip, SeqCol, vitalStats, combine, convert; bytes, reader and
  path; CLI, PyO3, C ABI, Wasm). `header_bytes` H is crossed at header
  byte H + 1 (prefixes and line breaks counted from the start of the
  block); the in-memory limit M, which charges each header byte three
  times, at header byte floor(M / 3) + 1; a byte crossing both reports
  `LIMIT.header-bytes`. Before, a piece that crossed both reported
  `LIMIT.header-bytes`, so large pieces, and the whole-input calls that
  frame a plain input in one piece (`strip_bytes`, `try_strip_bytes`,
  `combine_bytes`, `combine_stream_bytes`), could differ from a file or
  smaller pieces.
  Changed diagnostics, all for inputs over both limits where the
  in-memory limit is crossed first:
  - `LIMIT.header-bytes` becomes `LIMIT.in-memory-decompressed-bytes`
    (message `FHR header lines held in memory (3 copies) exceed the
    in-memory limit of M bytes`, same line). For example a 2 MiB header
    line under the default `header_bytes` (1 MiB) and
    `in_memory_decompressed_bytes` 70,000 (crossed at header byte 23,334)
    was, plain, `LIMIT.header-bytes` from `strip_bytes`, `try_strip_bytes`,
    `combine_bytes` and `combine_stream_bytes` and from any stream fed it
    in one piece; it is now `LIMIT.in-memory-decompressed-bytes`
    everywhere, as a file, verify, convert, SeqCol, vitalStats and every
    gzip input already gave. With `header_bytes` 900 and the in-memory
    limit 900, a 1,100-byte header line was `LIMIT.header-bytes` from
    every whole-input and file call and
    `LIMIT.in-memory-decompressed-bytes` in pieces that put header bytes
    301 and 901 (the two crossing points) apart; it is now the latter from
    all of them.
  - A metadata file over both `metadata_bytes` and the in-memory limit
    reports the one crossed first (byte `metadata_bytes` + 1 against M +
    1, `LIMIT.metadata-bytes` on a tie): `LIMIT.metadata-bytes` becomes
    `LIMIT.in-memory-decompressed-bytes` when M < `metadata_bytes` and one
    piece crossed both (the defaults, 64 MiB and 1 GiB, never do).
  - The FHGM model check (`fhgm_check_models`, `fh_engine_fhgm_check_models`,
    `fh_fhgm_check_models`) now applies `in_memory_decompressed_bytes` to its
    carrier's header block as the reader does; it applied only
    `header_bytes` and `header_lines`. A carrier over the in-memory limit
    is now `LIMIT.in-memory-decompressed-bytes` where FHGM read it or
    reported `LIMIT.header-bytes` (for example a 1,100-byte header line
    with both limits 900 bytes, or with `header_bytes` 2,000 and the
    in-memory limit 900), so FHGM and verify report the same limit.
  Inputs over one limit, or where the header limit is crossed first or at
  the same byte, are unchanged. The Wasm interface stays 0.10 and the C ABI
  0.7: no symbol, export, signature or code
  changes. The rule is in spec 006 FR-031 and the Wasm contract.

## 0.8.0 — 2026-12-12

Wasm interface 0.9 (0.5 in 0.7.0): parent links and the FHGM model check on
bytes, and chunked vitalStats and combine, so a Wasm host can compute
vitalStats or combine a FASTA of any size in a few MiB of memory. The
whole-input strip and vitalStats run out of memory as `FH_E_RANGE`
(`MemoryError` in Python) instead of trapping or aborting. (Whole-input
combine already did so in 0.7.0; in Wasm a long GFF3 version line in
`fh_combine_bytes` is now `FH_E_RANGE` rather than a trap too.) The C ABI stays
0.7, so the toolkit's pin is unchanged. Natively vitalStats is 1.6 to 2.8
times faster, and `combine_path` runs the new push passes with unchanged
results. As in 0.7.0, the Wasm module, npm package and Maven jars are
attached to the GitHub Release and are not published by CI. No dependency
changed: the notices change only in the workspace crates' versions.

Upgrading:
- **Wasm hosts must use a 0.9 module.** The 0.9 JS and JVM hosts refuse
  every other 0.x module, 0.5 to 0.8 included (minors match exactly), and
  older hosts refuse a 0.9 module. Use the npm package and jar from the
  same release as the module.
- **New host API (additive).** JS: `engine.verifyParentLinks`,
  `engine.fhgmCheckModels`, `engine.vitalStatsStream`/`vitalStatsChunks`,
  `engine.combineStream`/`combineChunks`, `FhError.reason`. Java:
  `FhEngine.verifyParentLinks` (`FhParent`), `fhgmCheckModels`,
  `vitalStatsStream`/`vitalStats(InputStream, chunkSize)`,
  `combineStream`/`combine(..., SequenceSource, OutputStream, chunkSize)`,
  `FhException.reason()`. JS now refuses some arguments it used to coerce
  (a string or detached buffer as a SeqCol chunk, a non-integer container
  code, options that are not an object) with `FhError` 3.
- **The C ABI is unchanged at 0.7**: no symbol or signature changed, and the
  toolkit (`fair-bioheaders`) keeps working with this engine in
  `BIOHEADERS_ENGINE=rust` mode under its ABI 0.7 pin.
- **Behaviour changes:**
  - Memory that runs out in vitalStats (C `fh_engine_vital_stats_bytes` and
    `_file`, PyO3 `vital_stats`) and in the whole-input strip (C
    `fh_engine_strip_bytes`, PyO3 `strip` on bytes) is `FH_E_RANGE` /
    `MemoryError` instead of aborting the process; in Wasm, the whole-input
    strip and vitalStats return `FH_E_RANGE` (host code 4) instead of
    trapping, and so do the Wasm strip stream (it reserves its payload
    fallibly) and a long GFF3 version line in `fh_combine_bytes`.
  - A strip stream (native `strip_stream` and the Wasm strip stream) given a
    GFF3 line 1 at the header limit, split just after its CR, now answers
    `rejected` under every chunking, as `strip_bytes` and `strip_path` do; it
    answered `stripped` before.
  - In Wasm, verify and the verify stream need about 64 KiB more free memory
    (plain `fh_verify_bytes` 431,872 bytes, from 369,152). The new calls
    reserve working room and need, measured under Node: about 256 KiB free
    for a strip stream, 1.6 MiB for the parent-link golden vector, 0.25 to
    1.0 MiB for a small FHGM check, and, for 4.5 GiB of plain input under
    Node, 7.8 MiB of linear memory for a chunked vitalStats (8.3 MiB gzip)
    and 6.7 MiB for a chunked combine.
    Large or adversarial inputs need much more (entries below).
  - The Wasm whole-input strip makes a counting dry run first: about 1.65
    times as long for gzip and 15-30% longer for plain input. Strip large
    inputs in chunks.

Known issues:
- Reading a very long integer takes time quadratic in its digits (about 35 s
  for 900,000 digits in Wasm; Tools#307).
- Constructing a gzip decoder can trap when the Wasm module's memory is
  nearly full (Tools#310).
- The whole-input combine's count-then-reserve can turn a cheap sequence
  rejection into `FH_E_RANGE` and a full inflate (Tools#314).
- Which of `LIMIT.header-bytes` and `LIMIT.in-memory-decompressed-bytes` a
  header line over both limits reports depends on how the input is chunked
  (Tools#319; fixed in 0.9.0).
- The Wasm SeqCol stream can trap instead of returning `FH_E_RANGE` on a
  64 KiB chunk of one long name with no memory free (Tools#320).

Changes:

- **A chunked combine in the Wasm module (spec 017 T013f; Wasm interface
  0.9).** New exports `fh_combine_stream_new(e, meta_c, meta_p, meta_n,
  seq_c)`, `fh_combine_stream_hash(s, p, n)`, `fh_combine_stream_hash_end(s)`,
  `fh_combine_stream_write(s, p, n)` and `fh_combine_stream_finish(s)`
  (freed by `fh_stream_free`): the metadata is given whole and the host
  feeds the sequence twice, as `combine_path` reads its file twice. Pass 1
  hashes each chunk whole; its end stamps the checksum and validates the
  header (`write` or `rejected`); pass 2 releases the output in pieces
  below 2.1 MiB (plus the header the first time), answering how much of the
  chunk it consumed; the finish gives the rest and the written document,
  whose `output_bytes` counts every byte released. Output and document
  equal the native `combine_path` on a file of the sequence however either
  pass is split (and `fh_combine_bytes` on the whole sequence except for
  inputs with two faults, where whole-input and file calls already
  differ). Nothing is released before the header is valid. A pass 2
  that differs from pass 1 (by a keyed digest and the length of the
  stripped stream, as natively) fails at the finish with
  `FH_E_INVALID_ARGUMENT` with `"reason": "sequence-changed"` (JS
  `FhError.reason`, Java `FhException.reason()`; a new optional member of
  the failure JSON), one that frames differently ends `rejected`; in both
  cases output already went out, so output is provisional until `finish`.
  The digest is keyed from WASI `random_get`, which must be a CSPRNG. Memory is the record and header, the
  gzip decoder, the framer's header lines and one call's output: a 4.5 GiB
  FASTA in 6.7 MiB of linear memory under Node (about 45 seconds). Running
  out of memory is `FH_E_RANGE` and finishes only that stream; calls out of
  order are `FH_E_STATE` and finish it too. Hosts: JS
  `engine.combineStream(metadata, opts)` (`CombineStream`: `hash`,
  `endHash`, `pieces`, `write`, `finish`, `free`) and
  `engine.combineChunks(metadata, sequence, onOutput, opts)` (`sequence`
  called once a pass); Java `FhEngine.combineStream(...)`,
  `FhEngine.combine(..., SequenceSource, OutputStream, chunkSize)`,
  `FhCombineStream`. JS refuses chunks that are not bytes, strings
  included (`FhError` 3); Java checks null arguments. The 0.9 hosts refuse
  a 0.8 module and a 0.8 host refuses 0.9. The C ABI stays 0.7.
  - **Engine:** `Engine::combine_stream(record, container)` and
    `Engine::combine_stream_bytes(metadata, metadata_container, container)`
    returning `CombineStream` (`hash`, `end_hash`, `write`, `finish`,
    `phase`, `checksum`, `with_output_budget`), `CombinePhase`,
    `combine::STREAM_ROOM`. `combine_path` (and so the C ABI's
    `fh_engine_combine_file` and PyO3 `combine_path`) runs the same push
    passes over 64 KiB reads: outputs, documents and messages unchanged
    (main's PyO3 and C ABI against the new ones over 496 adversarial
    cases). A GFF3 line 1 is held to `header_bytes` + 16 bytes while it may
    be a version line (a longer one is rejected as before).
  - **Review of #318:** in Wasm a long GFF3 version line's copies are
    reserved as room, so it is `FH_E_RANGE` instead of a trap, in the
    stream and in `fh_combine_bytes`; the allocator's emergency block now
    serves only allocations of at most 4 KiB (a fallible 64 KiB buffer
    could take it and leave the failure to trap); the strip stream reserves
    its payload fallibly and runs out as `FH_E_RANGE` (it could trap); the
    framer judges a GFF3 line 1 ending in a CR just past the header cap
    the same however the CR is split from what follows (natively too); a
    gzip write's buffer is presized as for the default budget whatever the
    budget. **Verdict change:** a strip stream (native `strip_stream` with any
    reader, and the Wasm strip stream) given a GFF3 line 1 at the header
    limit split just after its CR used to answer `stripped` where
    `strip_bytes` and `strip_path` answer `rejected`; it now rejects under
    every chunking, as they do. **Least memory:** verify and the verify
    stream (which the contract already allows to trap when memory runs out)
    no longer get the emergency block for their 64 KiB buffer, so they need
    about 64 KiB more free memory than before (plain `fh_verify_bytes`
    369,152 to 431,872 bytes; verify stream 133,568 to 198,016; gzip verify
    stream 119,936 to 184,448); the strip stream needs about 256 KiB free
    for its room, about 393 KiB for a 64 KiB plain chunk. The framer's order of the header-size and in-memory limits on
    one header line over both is chunk-dependent, as before this PR (every
    stream; a whole-input call and a file call can differ).

- **A chunked vitalStats in the Wasm module (spec 017 T013e; Wasm interface
  0.8).** New exports `fh_vital_stats_stream_new(e)`,
  `fh_vital_stats_stream_feed(s, p, n)` and `fh_vital_stats_stream_finish(s)`
  (freed by `fh_stream_free`): the host pushes a FASTA (plain, gzip or BGZF)
  of any size in chunks of any size, empty ones included, and the finish
  gives `fh_vital_stats_bytes`'s document for the whole input, byte for
  byte, however it is split. A feed answers `{"progress": "need-more"}`, or
  `"complete"` once the verdict is known (a rejection, a reference raise or
  no statistics); later feeds read nothing. Memory is one 1 MiB window, its
  payload and the contig and scaffold length lists (7.8 MiB of linear
  memory for 4.5 GiB plain under Node, 8.3 MiB gzip, plain or gzip, in 15 to 18 seconds).
  Running out of memory is `FH_E_RANGE`, and finishes only that stream; it
  is never a trap unless the allocator's 64 KiB emergency block is already spent and almost nothing (under about 1 KiB) is left free (as for every call; README, Limits) (later feeds and the finish are `FH_E_STATE`; the free still
  works); the instance stays usable. The whole-input `fh_vital_stats_bytes`
  is one feed of the same stream, so it too is `FH_E_RANGE` where it could
  trap, and its document is written into one buffer of its exact size.
  Hosts: JS `engine.vitalStatsStream()`, `engine.vitalStatsChunks(chunks)`
  (stops reading at the verdict), `VitalStatsStream`; Java
  `FhEngine.vitalStatsStream()`, `FhEngine.vitalStats(InputStream,
  chunkSize)`, `FhVitalStatsStream`. JS rejects a chunk that is not bytes
  or whose buffer is detached, and chunks that are not iterable or are a
  string (`FhError` 3); `seqcolChunks` and `SeqColStream.feed` now refuse
  the same (a string's characters were fed one by one, a detached buffer
  read as an empty chunk); Java checks null arguments. Other calls take
  bytes as before (a Uint8Array, an ArrayBuffer, any typed array or
  DataView, including a view on a SharedArrayBuffer, or a string as
  UTF-8); a bare SharedArrayBuffer is not bytes (`TypeError`, `FhError` 3
  for the vitalStats stream). The 0.8 hosts refuse a 0.7 module and a 0.7 host refuses 0.8.
  The C ABI stays 0.7.
  - **Engine:** `Engine::vital_stats_stream()` returning `VitalStatsStream`
    (`update(chunk)`, `finish()`), the windowed reader as a push state
    machine; `vital_stats_reader` and `vital_stats_bytes` are built on it.
    The results are unchanged whenever memory suffices (the parity
    manifest; every parity input, gzip and BGZF, at many splits, against
    the whole input; the previous statistics code over 20,000 shaped inputs
    at random splits; the previous release's PyO3 against this one, bytes
    and path, over 8,798 varied inputs). The statistics no longer copy
    their input, and a full window inside a chunk is framed in place:
    natively faster (measured: 2.5 to 2.8 times on line input, 1.6 to 1.8
    times on 40 million tiny records). New
    `VitalStatsError::OutOfMemory`: every buffer that grows is grown
    fallibly, so running out of memory is this error (C ABI `FH_E_RANGE`,
    documented on `fh_engine_vital_stats_bytes` and `_file` in `fhcore.h`
    with no ABI version change; PyO3 `MemoryError`) where it aborted the
    process. A failed update
    leaves the stream failed.

- **The FHGM model check on bytes in the Wasm module (spec 017 T013d;
  Wasm interface 0.7).** New export `fh_fhgm_check_models(e, p, n, d_p,
  d_n, contract, flags)`: the selected model contract's rules (B1, K1 to
  K6) over one carrier's exact bytes, with prior snapshots as the only
  history a revision pointer resolves against, as the C ABI's
  `fh_engine_fhgm_check_models`, PyO3 `fhgm_check_models` and Tools-Python
  `bioheaders.fhgm.check_models(data, predecessors)` do, with the C ABI's
  argument checks in its order (the carrier, the flags, the contract, the
  table, each predecessor) and the PyO3 dict's shape (`status` `report`,
  `lane`, `raised` or `limit`; the layered report with `rules`, `pointers`,
  `snapshots`, `warnings` and `lines`; `inexact`, `divergences`; the lane
  message, the raise or the limit diagnostic). The report's `contract` is
  an object whose text is PyO3's and the C ABI's compact JSON. The
  predecessors are a descriptor table of 8 bytes each (data pointer and
  length); bytes only, no paths, no environment (the lane is closed unless
  the host sets `FH_FHGM_ENABLED`). Hosts: JS `engine.fhgmCheckModels(data,
  predecessors, { enabled, contract })`, `core.rawFhgm` and `FHGM`; Java
  `FhEngine.fhgmCheckModels(data, predecessors, enabled, contract)`,
  `FhCore.rawFhgm` and `FhCore.FHGM_*`. A buffer given as several
  predecessors (or as the carrier too) is copied in once. JS rejects
  options that are not an object, an `enabled` that is not a boolean, an
  unknown contract, predecessors that are not an array, a carrier or a
  predecessor that is not bytes (null, undefined, a hole in a sparse
  array, a number, a plain object) and raw codes that are not 32-bit
  integers (`FhError` 3; other calls still throw `TypeError` for
  non-bytes); Java checks null
  arguments and refuses an unknown contract. The 0.7 hosts refuse a 0.6
  module and a 0.6 host refuses 0.7. The C ABI stays 0.7.
  - **Engine (additive):** `Engine::try_fhgm_check_models` returning
    `FhgmTryError` (`Fhgm(FhgmError)` or `OutOfMemory(message)`). Natively
    it is `fhgm_check_models` (which now shares its body). In Wasm, where
    memory only grows, it reserves and releases working room before each
    step whose memory grows with the inputs: the first run's registry and
    compiled contracts (1 MiB, once per instance), the report's tables (per
    predecessor), each header read (combine's estimate for a plain GFF3
    header, `Engine::plain_header_room`), each schema check (combine's
    `SchemaRoom`: more for a check that fails), the checksum, the K3
    identities, the K4/K5 row inventory (per row with an `ID=`, its IDs'
    text and the widest row's column table), each kept snapshot, each
    refusal and the K6 pointers. The registry and compiled contracts are
    now module-level statics (they were function-local), so the room is
    charged only on a first run. The Wasm document is counted, then
    written without a JSON tree into one fallibly reserved buffer of its
    exact size. Memory that runs out is `FH_E_RANGE` (host code 4), never a
    verdict and never a trap; the instance stays usable. Argument failures
    come first, whatever the memory.
  - Review of #316: a row ID that is not UTF-8 with a bad percent escape
    trapped (its refusal's text, backslash-replaced and `repr`'d, grew by
    doubling past the room charged); `py_repr` and the backslash
    replacement now build their text at its exact size (`yaml::py_repr_len`,
    `push_py_repr`), with the same output. A closed lane is charged only
    the registry's room, not the contracts'. Natively a record's check no
    longer formats its step name, and in Wasm a record that passes its
    schema is validated once.
  - Whenever memory suffices the document is the native one, byte for
    byte: 2,633 new parity cases (every selectable entry of
    `fhgm-parity.json`, 1,916, each checked natively against its
    reference projection; a quarter again under narrow header limits and a
    tenth with the lane closed; carrier variants: empty, gzip, CRLF,
    truncated, without a final newline, NUL, not UTF-8, a BOM; predecessor
    sets: none, empty, gzip, repeated, the carrier itself, every passing
    entry, 300; synthetic carriers up to 400 models and 20,000 rows as
    plain, revision and unresolved; argument failures) replay identically
    under Node and Chicory (31,175 cases in all), and a differential
    against PyO3's dicts over 7,088 inputs (the parity cases and seeded
    mutations of them) found no difference.
  - Swept across the point where memory runs out, 0 traps: under Node 30
    shapes (a revision native and draft, the lane closed, gzip, stale,
    20,000 rows, 400 models, 500 records with and without the predecessor,
    300 predecessors, a revision of 20,000 rows with its 1.1 MB
    predecessor, header, transport and record items failing their schema,
    a record failing at the node limit, control text, a 500 KB schema URL,
    an extension at the node limit, an escaped feature ID, long versions,
    a row of 2,000,000 columns, a 500 KB row ID, row IDs that are not
    UTF-8 with a bad escape in the carrier and in a predecessor, a raise,
    a header over its limit), under Chicory 7. The least free memory a
    call needs, the inputs included (Node): about 0.25 MiB for a closed
    lane, 1.0 MiB for a small revision, 1.4 MiB with 300 predecessors,
    5.8 MiB for 20,000 rows, 15 MiB for a revision of 500 records, 18.6
    MiB for a row ID of 420,000 bytes of 0xff with a bad escape, 21 MiB
    for a record failing its schema 4,000 times, 28.5 MiB for a row of
    2,000,000 columns and 113 MiB for a record failing at the 20,000-node
    limit. The room is
    measured, not a bound, as combine's is.
- **Parent links on bytes in the Wasm module (spec 017 T013c; Wasm
  interface 0.6).** New export `fh_verify_parent_links(e, target_c, t_p,
  t_n, d_p, d_n, flags)`: the target's `derivedFrom` claims checked against
  candidate parents held whole (rule C3), as the C ABI's
  `fh_engine_verify_parent_links` and PyO3 `verify_parent_links` do, with
  their argument checks and the PyO3 dict's shape (claims, parent rows with
  each parent's report and the reference reader's view and its `exact`
  flag, the target's report, diagnostics with their parent, notices). The
  parents are a descriptor table of 20 bytes each (label, container, data);
  bytes only, no paths. More parents than `parent_link_parents` or a label
  over `parent_link_label_bytes` (4096 each, raisable) is
  `FH_E_INVALID_ARGUMENT`, checked before anything sized by the parents is
  allocated. Hosts: JS `engine.verifyParentLinks(target, [{label, data,
  container}], {requireAll, targetContainer})` and `core.rawParentLinks`;
  Java `FhEngine.verifyParentLinks` with `FhParent`. A buffer given as
  several parents (or as the target too) is copied in once. The 0.6 hosts
  refuse a 0.5 module and a 0.5 host refuses 0.6. The C ABI stays 0.7.
  - **Engine (additive):** `Engine::try_verify_parent_links` returning
    `ParentLinkError` (`Engine(EngineError)` or `OutOfMemory(message)`),
    `Engine::try_verify_parent_links_with` (the same, the parents given by
    index through a closure, so a caller builds no table before the
    limits are checked), and `Engine::check_parent_link_limits` (the limit check
    `verify_parent_links` makes, with its messages, callable first).
    Natively it is `verify_parent_links`. In Wasm, where memory only grows,
    it reserves and releases working room before each step whose memory
    grows with the inputs: the call's tables (per parent), each input's
    read (combine's estimate for reading that container, now
    `Engine::metadata_room`, once for the target and twice for a parent,
    whose reference view reads its header again), and the verdicts
    (counted exactly first). The Wasm document is written piece by piece
    into one fallibly reserved buffer of its exact size, with room for the
    largest piece reserved first. Memory that runs out is `FH_E_RANGE`
    (host code 4), never a verdict and never a trap; the instance stays
    usable. Argument and limit failures come first, whatever the memory.
  - Whenever memory suffices the document is the native one, byte for
    byte: 299 new parity cases (every configuration of
    `c3-parentlink-golden.json`, each also checked natively against the
    golden summary the C ABI and PyO3 suites pin, with gzip and BGZF
    parents and targets; every pooled read of
    `genome-reference-parity.json`; the C ABI suite's reference views;
    labels, limits, empty inputs, every container, argument failures)
    replay identically under Node and Chicory (28,542 cases in all).
  - Swept across the point where memory runs out, in 64 KiB steps, 0
    traps: under Node 18 shapes (the golden vector, a 2 MiB parent, gzip
    parents plain and sniffed, large headers plain and gzip, a dense
    header, large metadata, 1,000 parents, 2,000 claims against 100
    parents, a large target, and since review records that fail their
    schema item by item, empty FHT claims, links that warn, a `*` in
    prose, a failing list at the node limit), under Chicory 6 (coarser
    steps). The room raises the least memory a call needs: about 1.6 MiB
    free for the golden vector, 7.6 to 8 MiB for a small gzip parent or
    1,000 parents, 26 to 28 MiB for headers of about 220 KB, 42 MiB for
    2,000 claims against 100 parents, 23 MiB for a record failing its
    schema 4,000 times and 119 MiB for a failing list at the node limit
    (Node).
    The room is measured, not a bound, as combine's is.
  - The JS host turns a result document whose string cannot be allocated
    into `FH_E_RANGE` (it poisoned the instance before), as it already did
    for binary data.
  - **Review of #315.**
    - **Checking a record** (its schema, its family's checks) could trap in
      the parent-link call and in the merged combine: a record that fails
      its schema item by item (say `relatedLink: [v, v, ...]`, 13,000 items
      or more) has several errors a node, all built at once, past the
      read's room. Now, in Wasm, a call with room armed (combine, the
      parent-link call) reserves and releases room for each record's checks
      once it is read, counted from the record: 512 KiB plus 1 KiB a node
      and twice its text, and, when it fails its schema, 4 KiB more a node
      of the fields its schema describes (an unknown or extension field is
      one node) and four times its text (measured natively at up to about
      4,070 and 610 bytes a node). A record without a checksum (combine's
      metadata) fails for this only by more than the checksum's absence.
      A check whose room does not fit is skipped and the call is
      `FH_E_RANGE`. Swept in both hosts with such records as the
      target, a parent, metadata and a restamp.
    - **An emergency block** of 64 KiB is held back by the module's
      allocator: an allocation of at most that size that fails releases it
      and is tried again, so a call that runs out of memory with almost
      nothing left beside its inputs builds its `FH_E_RANGE` failure rather
      than trapping, while the block is held. A call that spends it leaves
      none: it is taken back after a later call that returns a result,
      when memory allows, and until then a failing call with under about
      1 KiB free can trap. The host's buffers never use it. A whole-input
      SeqCol reserves 256 KiB before it starts.
    - **Tighter room:** an alias charges the node limit only when the text
      has an anchor and an alias where tokens start (a `*` in prose charged
      a 1.3 KB parent the whole node limit's room); the verdicts' diagnostics are charged by
      their messages, counted from the labels and claim text they show,
      instead of 16 KiB each (an FHT target of thousands of claims was
      charged hundreds of MiB).
    - The parent-link limits are checked once per call
      (`Engine::try_verify_parent_links_with`, which takes the parents by
      index, so the module builds no table before the check). JS rejects a
      container code that is not a 32-bit integer (it was coerced: 1.5 to
      1, NaN to 0) and options that are not an object (`null` was a bare
      `TypeError`) with `FhError` 3, in every call that takes options;
      Java checks null arguments with named messages and documents
      Jackson's 1,000-digit number cap. The contract gives the argument
      checks' real order. CI: the Chicory sweeps are coarser and the job's
      timeout is 45 minutes; the largest Node sweeps are coarser and the
      node job's timeout is 30 minutes.

- **The whole-input strip runs out of memory as an error, not a trap or an
  abort (spec 017 T013g).** New `Engine::try_strip_bytes`, returning
  `StripBytesError` (`Strip(StripError)`, or `OutOfMemory(message)`): the
  same payload, summary and diagnostics as `Engine::strip_bytes`, with the
  payload buffer allocated fallibly. `Engine::strip_bytes` is unchanged.
  - **Wasm** (`fh_strip_bytes`):
    - The strip first does a dry run of the same pipeline into a counting
      sink. A rejection or a call failure comes from it exactly as before,
      before anything input-sized is reserved, so a cheap rejection is
      never `FH_E_RANGE`. Otherwise it gives the payload's exact size.
    - The buffer is then reserved once at that size (never grown by
      doubling), with room reserved and released beside it: 512 KiB for a
      gzip input, which also reserves 512 KiB before the dry run for its
      inflater; 16 KiB for a plain input (plus the input up to 64 KiB when
      its container is sniffed), so a small plain strip still works with
      little memory free.
    - The dry run costs time. Measured under Node, a realistic gzip strip
      takes about 1.65 times as long (128 MiB of ACGT: 0.84 s before,
      1.39 s now), and a plain one 15-30% longer (1 GiB: 2.70 s before,
      3.55 s now). The native bindings and the chunked strip
      (`fh_strip_stream_*`) are unaffected. For large inputs, strip in
      chunks.
    - The framer's buffers grow fallibly.
    - A payload, room or header block that does not fit is `FH_E_RANGE`
      (host code 4: "memory ran out holding the stripped payload in memory
      (n bytes or more); use a host with more memory, or strip in chunks
      or file to file where the binding can"), and the instance stays
      usable. Before, it trapped and poisoned the instance. A payload over
      one buffer's limit (2^31 - 1 bytes) says so instead of asking for
      more memory.
    - Swept across the point where memory runs out in both hosts, 0 traps:
      plain, gzip, BGZF, sniffed, a rejection, and gzip GFF3 that is one
      line, whose line 1 is split across members or led by blanks, at the
      default and a 1 GiB `header_bytes`.
    - Whenever memory suffices, payloads, documents, diagnostics and call
      failures are unchanged (the parity cases are byte-identical to
      0.7.0's).
    - The Wasm interface stays 0.5 and the C ABI 0.7: only a trap or an
      abort became `FH_E_RANGE`, a code every host already handles.
    - Combine has the same count-then-reserve shape: Tools#314.
  - **GFF3's line 1, split across decoder pieces, grows by doubling up to
    what is kept, not straight to the cap (review of #313).** Under a
    raised `header_bytes` a short version line split across gzip members
    reserved the whole limit (1 GiB). Combine's framer room is unchanged:
    a gzip line 1 is charged twice the cap, which bounds the doubling
    (each step is capped there), and a plain line 1 arrives in one piece.
  - **C ABI** (`fh_engine_strip_bytes`) and **PyO3** (`Engine.strip_bytes`,
    so `fair_bioheaders_tools.Engine.strip` on bytes): memory that runs out
    holding the payload is `FH_E_RANGE` / `MemoryError` instead of an
    abort; in Python the payload's `bytes` copy is fallible too (it
    panicked with `PyObject pointer is null`), on `strip_path` without an
    output as well. Natively the strip is still one pass with the same allocations
    (the input's size first, growing as before), each now fallible, so
    nothing else changes; no room is reserved there. The ABI stays 0.7
    (no symbol or signature changed).
  - A sniffed container buffers at most the 64 KiB sniffing reads, and the
    rest of a piece is framed in place. Before, a whole plain input was
    copied into the sniffing buffer, and so was a large chunk after a short
    first one. This applies to every binding: one input-sized allocation
    fewer for `auto`.
  - `strip::fault::fail_output_allocation` (fault injection) makes the
    payload allocation fail; a C test checks the `FH_E_RANGE` arm, and a
    Python test under `RLIMIT_AS` the `MemoryError` arm (a 512 MiB strip).

## 0.7.0 — 2026-12-10

C ABI 0.7 (additive over 0.6: SeqCol's own limit, `seqcol_memory_bytes`),
Wasm interface 0.5 (SeqCol and vitalStats, combine and convert on bytes),
and bounded SeqCol and combine memory. This is the first release whose GitHub
Release also carries the Wasm module, the npm package and the Maven jars and
pom. CI does not publish them to npm or Maven Central; a maintainer may
publish the attested files later. Dependency updates (`serde_json`,
`jsonschema`, `serde`) change the notices and the supplement; see the last
entry.

Upgrading:
- A SeqCol collection is now charged against `seqcol_memory_bytes` (default
  2 GiB), not `in_memory_decompressed_bytes` (1 GiB). A collection over the
  new limit is rejected with the new code `LIMIT.seqcol-memory-bytes`.
- That rejection code changed in Wasm too, so the Wasm interface is 0.5. The
  JS and JVM hosts refuse 0.4 modules.
- ABI 0.x versions must match exactly. The toolkit (`fair-bioheaders`) uses
  this engine in `BIOHEADERS_ENGINE=rust` mode only from a release or pin
  that requires ABI 0.7.

Known issues: reading a very long integer takes time quadratic in its digits
(about 35 s for 900,000 digits in Wasm; Tools#307). Constructing a gzip
decoder can trap when the Wasm module's memory is nearly full (Tools#310).

- **CI: the ABI 0.7 change completed the three-PR sequence.** #309 set
  `TOOLKIT_ABI_TRANSITION: '0.7'`. It is now cleared, and the toolkit jobs
  run Tools-Python at `8d62a52`: main after its #46, with `REQUIRED_ABI`
  0.7 and its engine pin at Tools main `9e22533` (#309). The engine-mode
  toolkit suite runs again, and `preflight` allows a `core-v*` release again
  (release/ENGINE-RELEASE.md, "Changing the ABI"). The toolkit jobs now also
  fetch the assessment contracts that Tools-Python pins between Specification
  releases (`bioheaders/pins.json`), as its own CI does; its suite reads one
  at Specification `a98d105`.

- **SeqCol has its own memory limit, `seqcol_memory_bytes` (2 GiB): C ABI 0.7,
  Wasm interface 0.5 (maintainer decision 2026-12-09; specs/019).** The
  SeqCol collection is no longer charged against
  `in_memory_decompressed_bytes` (1 GiB, about 3.6 million records with
  16-25-byte names) but against a new limit kind, `seqcol_memory_bytes`
  (`LimitKind::SeqColMemoryBytes`), default 2 GiB (2^31 bytes): about 8.3
  million records with 1-character names and about 7 million with
  16-25-byte names. What it counts is unchanged (`seqcol::RECORD_BYTES`
  per record plus twice each name's bytes as JSON, the growing name's
  buffers, `seqcol::DOCUMENT_BYTES`). A collection over it is
  `SeqColError::Limit` with the new diagnostic code `LIMIT.seqcol-memory-bytes`
  (layer `framing`, severity `error`, appended to the registry; PyO3
  status `rejected`, C `FH_SEQCOL_REJECTED`, Wasm `rejected`), whose
  message says to raise `seqcol_memory_bytes`; running out of memory below the
  limit is still a call failure (`FH_E_RANGE`, `MemoryError`, Wasm host
  code 4), and its message now names `seqcol_memory_bytes`. In Wasm, memory (at
  most 4 GiB, under 2 GiB on Chicory) can run out before the 2 GiB default
  is reached, and a collection with more than about 512 MiB of names,
  which the native bindings compute at the default, always has a document
  over the hosts' result bound (2^29 - 24 bytes), found after the work is
  done; both are `FH_E_RANGE`, never a trap or a `rejected` result, and
  lowering `seqcol_memory_bytes` to 1 GiB (2^30) gives a `rejected` result
  instead. `in_memory_decompressed_bytes` keeps its default and
  still bounds buffered input and the FHR header lines the strip stage
  holds (on the SeqCol path too, with `LIMIT.in-memory-decompressed-bytes`);
  every other path's results and diagnostics are unchanged. The kind is
  appended to `LimitKind::ALL`, so `provenance.limits_applied` lists one
  more entry, last, and the C ABI's kinds 0-9 keep their numbers. (The
  collection's bound by `in_memory_decompressed_bytes`, below, was not
  released; 0.6.0's SeqCol had none.)
  - **C ABI 0.7** (additive over 0.6): `FH_LIMIT_SEQCOL_MEMORY_BYTES` (10), which
    `fh_options_set_limit` and `fh_options_raise_limit` now accept (11 is
    still refused). `fh_abi_minor()` returns 7 and `ABI_VERSION` is
    `"0.7"`; development ABIs match exactly, so Tools-Python must move to
    ABI 0.7 (release/ENGINE-RELEASE.md, "Changing the ABI"):
    `TOOLKIT_ABI_TRANSITION` was `'0.7'` until it did; the first entry above
    records that it is cleared.
  - **Python**: `Engine(limits={"seqcol_memory_bytes": n})` and
    `Engine(raise_limits={"seqcol_memory_bytes": n})`;
    `provenance["limits_applied"]["seqcol_memory_bytes"]`.
  - **Fixed (review of #309):** the Wasm SeqCol document's size is counted
    in 64 bits. On wasm32 a document of 2^32 bytes or more (possible
    under a raised limit) wrapped the count and panicked, poisoning the
    instance; it is now `FH_E_RANGE`. The C SeqCol result moves the
    collection's names and identifiers into its buffers fallibly instead
    of copying them, so memory that runs out there is `FH_E_RANGE`, not an
    abort. The gzip decoder's construction can still trap in a nearly full
    Wasm memory (Tools#310).
  - **Wasm interface 0.5**: no export changes; the engine options accept
    `seqcol_memory_bytes` and a SeqCol rejection's code is `LIMIT.seqcol-memory-bytes`.
    A changed code is outside what a minor may change, so the JS and JVM
    hosts speak 0.5 and refuse 0.4 modules.

- **Entry-point differential testing (Tools#212 G1 follow-up; Tools#215).**
  A new fuzz target `verify_paths`, in the scheduled fuzz job, and a seeded
  test, `tests/entry_points.rs` (3000 cases per run;
  `FH_DIFFERENTIAL_ROUNDS` raises it), check that the same bytes give the
  same report or call error through `verify_bytes`, the push stream split at
  random points (1-byte and empty feeds included), `verify_reader` over the
  buffer and over a reader returning short reads and `Interrupted`, and
  `verify_path` over a real file, for Verify and Validate and every
  container selector. The whole-input Validate entry points
  (`validate_whole` of bytes and of a path, `validate_whole_path`,
  `validate_whole_reader`, `validate_whole_stream`) are checked against
  each other and against Verify outside the checksum layer (outcome
  included). A reader failing part way gives the same `EngineError::Io`
  through both reader entry points. `large_inputs_agree` crosses the 64 KiB
  feed and sniff limits and the 1 MiB read buffer (FASTA, stored gzip, GFF3
  with `##FASTA`, compressed multi-member gzip, GFA, FHP, JSON after blank
  lines); the fuzz target amplifies one input in eight, up to about
  1.25 MiB, and runs with `-max_len=2097152 -timeout=60`. Valid,
  checksummed seeds for every container are checked in as
  `fuzz/corpus/verify_paths/seed-*`. Test-only; the engine is unchanged.
- **Wasm release packaging (specs/017, T014; Tools#249).** Each `core-v*`
  release now also carries the Wasm module (`fhcore-X.Y.Z.wasm`), the npm
  package `@fair-bioheaders/core` (`fair-bioheaders-core-X.Y.Z.tgz`) and the
  Maven jars and pom of `io.github.fair-bioheaders:fair-bioheaders-core-wasm`,
  built and checked by `wasm.yml` and attached under the release's
  SHA256SUMS, attestations and a second SBOM. Nothing is published to npm or
  Maven Central by CI. Both packages carry `LICENSE`, the Wasm workspace's
  own third-party notices (new:
  `crates/fair-bioheaders-tools-wasm/THIRD-PARTY-LICENSES.yaml`, generated
  with the existing supplement), the supplement and the CPython licence.
  `release/engine_release.py` gains `check-wasm`, `check-dist --wasm` and
  `notices --supplement-root`; `stage-release.sh` gains `--wasm`, and
  `preflight` requires the Wasm packages to be at the tagged version. The
  Python SBOM attestation now covers only the wheels and the sdist. The
  wheels, the sdist, their notices and the C ABI are unchanged.
- **JVM host: the module translated at build time.** `FhCore.load()` runs
  the module that Chicory's Maven plugin translated to JVM bytecode when the
  jar was built, so the first instance in a JVM starts in about 1.3-1.8 s
  rather than 3-7 s; warm verify throughput is unchanged (research R10).
  `FhCore.loadInterpreted()` runs the interpreter; `new FhCore(module,
  true)` still translates at run time. JS: `FhCore.load()` with no argument
  loads the packaged `fhcore.wasm`.
- **Wasm interface 0.4: combine and convert on bytes (specs/017, T013b).**
  New exports `fh_combine_bytes` (add or replace the FHR header of a
  sequence file held whole and stamp its checksum; restamping is the file
  as both inputs) and `fh_convert_bytes` (metadata between YAML, JSON and
  the FASTA/GFA/GFF3 header forms), with the C ABI's arguments and the
  PyO3 dicts' shapes (the output is the result's binary data). JS
  `engine.combine` and `engine.convert`; Java `FhEngine.combine` and
  `FhEngine.convert`. Both hosts bound a result's binary output
  (`MAX_RESULT_DATA_BYTES`, lowerable): a larger one, or (JS) one the
  heap cannot copy, is `FH_E_RANGE` and the instance stays usable. The
  same buffer passed as both inputs (a restamp) is copied into the module
  once. Convert's memory, about 8 times the metadata (about 0.5 GiB at the
  default `metadata_bytes`), is not reserved: running out there traps. The
  hosts refuse a 0.3 module. Whole-input only: the engine has no push form
  of combine (it reads the sequence twice: hash, then write); a chunked
  combine is task T013f.
- **In-memory combine holds one output buffer, allocated fallibly (all
  bindings).** `Engine::combine_value` (and `combine_bytes`, PyO3
  `combine_bytes`, C `fh_engine_combine_bytes`) strips the sequence into
  one buffer with room for the header, whose length the placeholder
  checksum fixes, and inserts the header in place, instead of building a
  second copy: beside the inputs it now holds about the output, not twice
  it. For a gzip/BGZF sequence the buffer is sized by a first inflating
  pass that counts the decompressed bytes (it held up to about 3.5 times
  the output while it doubled). Measured in the Wasm module: a 256 MiB
  plain FASTA grows linear memory by input + output (2.002 of the output,
  with the working room below), its gzip by 1.017 of the output. The allocation is fallible: memory that
  runs out is new `CombineError::OutOfMemory`, a call failure rather than
  an abort or a verdict (`FH_E_RANGE` in C and Wasm, `MemoryError` in
  Python, also when the output's copy into `bytes` cannot be made).
  In the Wasm module, working room for the rest of the call (reading the
  metadata, writing and validating the header, framing and inflating,
  hashing, the binding's result), which does not allocate fallibly, is
  reserved and released at once, so memory, which only grows there, keeps
  it free: before the metadata is read (512 KiB, 12 times the metadata
  read, 512 bytes per YAML node estimated from its delimiters) and with
  the output buffer (512 KiB, 16 times the header up to `header_bytes`,
  512 bytes per node of the record, and the framer's room: three times
  the sequence's header block, twice a GFF3's line 1). Swept across the
  point where the result fits, the combines swept were `FH_E_RANGE` or
  their result, in Node and Chicory, for plain, gzip, BGZF, restamp, GFF3
  one line, dense and large metadata (they trapped in windows up to a few
  MiB wide); other metadata shapes still trapped (see the third review's
  entry below). The room is measured, not a bound, and raises the least memory a
  combine needs in the module (about 0.5 MiB for small metadata, 3.4 MiB
  more for gzip, about 23 MiB for a gzip restamp's metadata, up to 12
  times large metadata's text plus 10 MiB for 20,000 nodes). Natively no room is reserved: a freed block goes back to
  the system, so it would prove nothing and could fail a combine that
  fits. Every
  successful output is byte-identical to before (an old-versus-new
  differential over every container, gzip/BGZF variant and convert pair),
  and so is every rejection's code: the sequence's errors still come
  before the header's when the header cannot be written (a record nested
  past the YAML depth limit read as JSON by an engine that raised it, with
  a late header in the sequence, is `R10.late-header`, as in the
  reference). The counting pass costs time: a gzip combine is about 26%
  slower natively; a plain one slightly faster. An export whose combine
  runs out of memory no longer labels it "metadata contract". A C
  fault-injection test (`combine::fault::fail_output_allocation`), a
  Python test under `RLIMIT_AS` and sweeps in both Wasm hosts cover the
  mapping.
- **Combine's working room, third review of #305 (all bindings; the room
  itself only in Wasm).** A gzip metadata file is charged by its
  decompressed size and text, measured by an inflating pass that keeps
  nothing (512 KiB reserved for the inflater first), not by its compressed
  bytes, in which a `*` byte charged the whole `yaml_nodes` limit; a gzip
  sequence file read as metadata (a gzip restamp) is scanned the same way
  for its header block, instead of being charged both header limits
  (about 23 MiB). A number with an exponent is charged 3 bytes per digit
  it expands to (the record is checked against the schema in exact
  positional notation: 19,000 numbers like `1.5e300` needed about 15 MiB
  to read where the room counted 12 MiB). Only a whole token that reads
  as a number where a value can start is charged (`1.e+300` included):
  text in quotes or comments, tokens such as `1e999x` and hex digests
  cost nothing; a number is charged its exponent plus its mantissa digits
  (normalizing moves the exponent by up to that many, so `10000e-1004`,
  held as `1e-1000`, is charged; re-review of #308), up to 1,000, and
  nothing only past that cutoff; and the charge is at most 1,000 digits
  per estimated node (review of #308, which found a valid 600 KB file
  charged about 350 MiB). Room for writing the header, 512 KiB plus 6
  times its size counted first without keeping it, is reserved before it
  is written, and the room with the output buffer adds 128 bytes per
  header line (a header of 300,000 short lines, which raised limits
  allow, needed a 12 MiB table after the room), so raised header limits
  are covered too. The header scan
  judges a blank line as the framer does (a vertical tab is blank).
  Comment, pragma and stray lines in the header phase cost nothing; only
  the inflating pass over a gzip file stops, after 64 MiB of them (a gzip
  FASTA of stray lines is not inflated to its end), charging the header
  limits and the most exponent expansion (re-review of #308: a bound on
  every scan charged a GFF3 of 60,000 `##sequence-region` lines about
  85 MiB). A metadata file past `metadata_bytes` is charged only the reader's buffer
  at the limit, so its rejection needs no more memory than before the
  room. A FASTA's header block is scanned as the framer reads it: a stray
  first line no longer hides the `;~` lines after it. The header is
  written only as far as the header limits (`serialize::header_within`,
  internal): past `header_bytes` or `header_lines` writing stops and
  combine is rejected with the same `LIMIT.header-bytes` or
  `LIMIT.header-lines` diagnostic, at the same line, as the whole header
  gives, so a record that expands when written (a scalar of line breaks,
  many large numbers) no longer needs memory the room did not count. The
  header framing no longer collects its lines first. The out-of-memory
  message's size is the output's; when the working room beside it is what
  did not fit, it says so and gives the room separately. Verdicts and
  outputs are unchanged (old-versus-new differential). The earlier claim
  that every swept combine is `FH_E_RANGE` or its result covered the
  shapes swept; the third review found metadata shapes that trapped, now
  swept too, and the docs say what the sweeps are evidence of.
- **A GFF3 whose first line is far longer than the header limit is not
  copied (all bindings).** The framer kept the whole first line while it
  decided whether it was a `##gff-version` line; it now keeps only the
  first `header_bytes + 2` bytes, which settle it, grown once to that cap
  rather than by doubling, and notes whether the rest holds text. A
  700 MiB input that is one line no longer traps a
  Chicory instance (it held a second copy). Verdicts are unchanged.
- **Wasm interface 0.3: SeqCol and vitalStats (specs/017, T013a).** New
  exports `fh_seqcol_bytes`, `fh_seqcol_stream_new/feed/finish` and
  `fh_vital_stats_bytes`, with the PyO3 dicts' shapes; the chunked SeqCol
  takes a genome past a runtime's single-call limit, in memory proportional
  to its records and names (not its sequence bytes), up to the limit
  below. JS `engine.seqcol`, `engine.seqcolChunks`, `engine.vitalStats`;
  Java `FhEngine.seqcol`, `FhEngine.vitalStats`. The hosts refuse a 0.2
  module. The C ABI and the PyO3 shapes are unchanged.
- **SeqCol memory is bounded (all bindings).** The digester no longer
  buffers a whitespace run inside a sequence line (it is hashed as read),
  and what a SeqCol holds is bounded by `in_memory_decompressed_bytes`
  (default 1 GiB): each record counts `seqcol::RECORD_BYTES` (256) bytes
  plus twice its name's bytes as JSON (the collection and the result), and
  a growing name's old and new buffers count while it grows. A finished
  name keeps no spare capacity, and the level-1 digests stream their
  canonical JSON into the hasher instead of copying the arrays (the
  digests are unchanged); the result document's fixed part is charged
  (`seqcol::DOCUMENT_BYTES`, 1024), so a collection within the default
  limit always has a document within the hosts' result bound. Measured at
  the largest record count the limit accepts, the heap requested natively
  is about 0.36-0.5 of the limit; a Wasm module, with its result
  document, grows to about the limit, plus up to about 20% for its
  allocator's fragmentation, plus the input of a whole-input call. A
  name's buffer and the arrays grow with fallible allocations (and the
  Wasm document too), and a sequence run is upper-cased on the stack, so
  memory that runs out below the limit is a call failure, not an abort or
  a verdict about the file: new `SeqColError::OutOfMemory`, `FH_E_RANGE`
  in C and Wasm, `MemoryError` in Python (raised too if memory runs out
  while the collection becomes Python objects, which is fallible and
  frees the Rust arrays as it goes), with a message suggesting more
  memory, or reading the input in chunks if it was passed whole; only a
  small allocation outside the collection meeting full memory can still
  trap. On
  Chicory, read large FASTAs in chunks and raise the limit to at most
  about 1.5 GiB. A FASTA over the limit (a small gzip of
  one huge name, of many long names or of millions of records) gives a
  `rejected` result with the diagnostic
  `LIMIT.in-memory-decompressed-bytes` (new `SeqColError::Limit`; PyO3
  status `rejected`, C `FH_SEQCOL_REJECTED`) instead of exhausting memory.
  The message gives the record reached and says to raise
  `in_memory_decompressed_bytes`. The default holds about 4.16 million
  records with 1-character names and about 3.6 million with 16-25-byte
  names; raise it with `raise_limits` (Python), `fh_options_raise_limit`
  (C) or the engine options' `raise_limits` (Wasm hosts, up to what their
  memory holds; above about 1 GiB a collection of long names has a
  document over the hosts' result bound, `FH_E_RANGE`). The rejection is
  reported once the whole input was read, so a framing rejection later in
  the input still wins; a stream's feeds answer need-more until its
  finish. `SeqColDigester::feed` and `finish`
  return `SeqColError`; `Engine::seqcol_digester` gives one under the
  engine's limit.
- **Hosts bound the result document.** The JS host refuses a result
  document over V8's longest string, and the JVM host one over
  `FhCore.MAX_RESULT_JSON_BYTES` (536,870,888 bytes), with `FH_E_RANGE`
  (`FhException`), and stay usable. The JS bound can be lowered, not
  raised. The Wasm SeqCol document is counted first and written into one
  allocation of its exact size.
- **The framer's in-memory limit message no longer depends on the split.**
  `FHR header lines held in memory (3 copies) exceed the in-memory limit of
  N bytes` replaces a message that counted the bytes buffered when the
  check failed, which differed between whole and chunked reads.
- **Dependencies and notices.** `serde_json` 1.0.154 -> 1.0.157 for
  RUSTSEC-2026-0649 and RUSTSEC-2026-0650 (both need the `raw_value` feature,
  which no crate here enables), with `jsonschema` 0.63.2 -> 0.65.0, which
  `serde_json` 1.0.157 requires. That update adds `jsonschema-graph` and drops
  `num-cmp` (#296). `serde` moves from 1.0.229, which was yanked, to 1.0.230
  (#306). Both lockfiles and all three `THIRD-PARTY-LICENSES.yaml` bundles
  follow, and the supplement's `jsonschema-*` entries move to 0.65.0 (27 crates
  supplemented). The Wasm Java host's test dependency `jackson-databind` moves
  to 2.23.0 (#297). The CPython licence is unchanged.
- **Docs.** The README pairs each Rust release tag with its version DOI in the
  FAIR bioHeader Tools archive (#295). The repository's agent skills moved under
  `.agent` (#300).

## 0.6.0 — 2026-12-06

C ABI 0.6 (additive over 0.5: streaming path APIs), `validate-whole`, and
fixes that make every read independent of how the input is split. Wasm
interface 0.2 and the other Wasm changes below are not release artifacts
(the module is unpublished). The release notices change only in the workspace
crates' versions.

- **Validate over the whole input, without a digest (specs/018, SC-006).**
  `Engine::validate_whole_stream`, `Engine::validate_whole`,
  `Engine::validate_whole_reader` and `Engine::validate_whole_path` (Python:
  operation `"validate-whole"`, `Engine.validate_whole`, `OPERATIONS`) run
  Validate's layers but frame and decode the whole input as Verify does: a
  late FHR line (R10) and gzip damage after the header block, including the
  end-of-input checks, are reported. The framing- and YAML-layer outcome and
  the metadata are Verify's on the same bytes for every split; the checksum
  layer is `not_run(not-requested)` and no SHA-512/256 is computed, so the
  report has a header-only Validate's shape and does not name its
  operation (the caller knows which it ran). A path is opened and read as
  `verify_path` reads it (a FIFO or `/dev/stdin` to its end, a directory's
  read error), stopping at the first failure. The
  toolkit's engine-mode read hook used Verify for this and discarded the
  checksum, so validate-only paid for a full digest. Header-only Validate
  scans no longer hash their header lines either (nothing read that digest).
  The C ABI, `ABI_VERSION` (0.6), the Wasm module and the dependencies are
  unchanged; the toolkit detects the operation through `OPERATIONS`.
  Verify is unchanged: its remaining SC-006 margin is the `sha2` 0.10
  digest, whose faster 0.11.1+ line needs Rust 1.88 and waits for a
  reviewed MSRV raise (research R2).

- **Split-independent reading: framing, sniffing and gzip fixes, and a faster
  gzip header (Tools#214; found by the #289 review harness).** These are
  older bugs on main, found once the fuzz targets compared whole and
  chunked reads.
  - **GFF3 line 1.** A line 1 that starts with blanks
    (`\t\t\t\t##gff-version 3x`) was `G1.bad-version-line` read whole but
    `INPUT.no-header` in small pieces, where strip even succeeded. The header
    phase now stays open until line 1 is complete while it may still be a
    version line, so it is G1 for every split, as in the reference. A line 1
    such as ` \t ##` is data however it arrives, so a `#~` line after it is
    late (R10), as in the reference.
  - **GFF3 line 1 over the header-bytes limit (1 MiB by default).** Such a
    line was refused as "too long" when one piece held it all, and accepted
    in smaller pieces. Line 1 is now "too long" only when its first
    limit + 1 bytes cannot settle whether it is a version line (all
    blanks, or a version line still running). So a long data line
    (`chr1\t` and then 2 MB) passes for every split, as in the reference.
  - **`Auto` sniffing.** Sniffing looked at whatever the first piece held
    (at least 16 bytes). JSON after 16 or more blank bytes was therefore
    `metadata-json` or `metadata-yaml` depending on the split. Sniffing now
    reads past blank bytes to the first other byte, up to 64 KiB, and never
    looks further. Verify and strip agree for every split. From 65,536
    leading blank bytes on, the input is YAML.
  - **Gzip header fields.** A FNAME or FCOMMENT over 1 MiB was refused only
    while its NUL had not yet arrived, so it was accepted or refused by
    split. Header fields are now read as they arrive and skipped without
    being held, so any length is accepted, as zlib and the reference accept
    it. Memory stays bounded. The engine-only `header field too long` error
    is gone. FHCRC is checked against a running CRC.
  - **Many gzip members in one buffer.** Each member header used to copy all
    the remaining input, which made decoding quadratic: a 64 MiB BGZF file
    took 869 ms as one buffer, against 135 ms in pieces. A header now takes
    only its own bytes, and the same file takes about 140 ms either way.
  - **Scope.** Behaviour only: no ABI or API change, and no
    conformance-manifest change. The verify fuzz target now checks Verify
    and Validate for all seven containers (`Auto`, FASTA, FHP FASTA, GFA,
    GFF3, YAML and JSON metadata). A whole read and a push stream must both
    succeed or both fail, and when both succeed their reports must be
    equal. Like the gzip target, it takes a two-byte chunk size of up to
    about 128 KiB.

- **Wasm interface 0.2: a chunked strip (Tools#249; specs/017-wasm-core slice 1b).**
  `fh_strip_stream_new/feed/finish` strip an input of any size in bounded
  memory, whatever its compression ratio: each feed stops once it has
  released about 1 MiB of payload (under 2.1 MiB in all) and reports how
  much input it `consumed`, the host feeds the rest again, and the finish
  returns the strip document and the rest of the payload. When the status
  is `stripped`, the concatenated payload and the document equal
  `fh_strip_bytes`'s. Any rejection can follow released payload (a late
  header line while feeding; a truncated or corrupt gzip member only at
  `finish`), and the document's `written_bytes` is exactly the payload
  already returned. `fh_stream_free` frees either kind of stream.
  - The JavaScript host adds `engine.stripStream`, `engine.stripChunks`
    (which awaits `onPayload`, for backpressure, and throws
    `FhStripRejected` on a rejection), `StripStream` (`pieces`, `feed`,
    `finish`) and `core.memoryBytes`. `Engine.strip().payload` is now an
    empty `Uint8Array` on a rejection, not `null`, as for the stream.
  - The JVM host adds `FhEngine.stripStream`,
    `FhEngine.strip(InputStream, OutputStream, ...)` (which throws
    `FhStripRejectedException` on a rejection), `FhStripStream` and
    `FhCore.memoryBytes`; a chunk size that is not positive is an
    `IllegalArgumentException` (also for `verify(InputStream, ...)`).
  - Both hosts now refuse a module of another minor while the major is 0
    (the 0.1 hosts checked only the major).
  - The parity cases grow to 14,391: every strip input at chunk sizes
    1 byte to 64 KiB, truncated and bad-CRC gzip, and a high-ratio gzip,
    under Node and Chicory. Under Node a 3.2 GB FASTA and a 3 GB gzip of N
    lines fed as one 11 MB chunk, and under Chicory a 2.5 GB FASTA and a
    2.6 GB such gzip, strip with at most 32 MiB of linear memory.
- **Engine: `Engine::stripper`, a push-mode strip.** Additive; no behaviour
  change. `Stripper::feed(chunk, out) -> consumed` and `finish(out)` drive
  the same pump as `strip_reader`, for callers that own the loop (the Wasm
  strip stream). A feed stops once it has released its output budget
  (`with_output_budget`, 1 MiB by default; one input step more at most,
  `Stripper::MAX_STEP_OUTPUT`). A test streams every strip parity input
  with its explicit container and `auto` at every chunk size from 1 byte to
  the whole input (799,642 strips, plus 6,988 with tiny budgets) and
  requires `strip_reader`'s result for the same input steps and, when
  stripped, `strip_bytes`'s; another bounds every feed of a 64 MiB gzip of
  N lines. The C ABI and PyO3 are unchanged (they already stream
  through `strip_reader`).
- **Gzip: bytes inflated before invalid deflate data are no longer dropped
  (Tools#214, found by David's supplemental fuzz run 47522655561).** When one
  decompression call met invalid deflate data, the bytes it had already
  inflated never reached the reader, so the outcome depended on how the
  compressed input was split. A `;~` line after a record followed by invalid
  deflate data in the same member was `R1.gzip-bad-data` read whole (a short
  file as bytes or by path) and `R10.late-header` in smaller pieces (a push
  stream, a reader). With a named container, every entry point now reports
  findings in input order whatever the split: here `R10.late-header`, the
  result small pieces already gave. Verify, SeqCol, strip and parent links
  share the decoder and all change alike.
  - **Deliberate divergence from the reference.** For such a file the
    reference (Tools-Python) reports the gzip error (R1). It loses its whole
    1 MiB read window to a zlib error, so its own answer depends on window
    boundaries. The R10 result is pinned by a targeted test. Where the
    engine gives the reference's text, a parent's framing failure in gzip
    input that also has a gzip fault is now marked inexact
    (`ParentRow.reference`, `message_exact: false`), as the FHGFF3 header
    report already did for its target (spec 011 research R4).
  - **Validate.** A header block followed in the same call by a damaged gzip
    body is now valid read whole, as it already was in pieces (the
    header-only decision of 2026-11-28).
  - **Named containers no longer wait for 16 bytes.** Verify with a named
    container (not `Auto`) now frames decoded bytes at once. Only sniffing
    needs 16 bytes. So a late line in the first 16 decoded bytes, followed by
    a gzip fault, is R10 on verify as on strip and SeqCol, not R1. With
    `Container::Auto`, a gzip fault before 16 decoded bytes still wins, since
    no container is known yet. This holds for verify and strip alike.
  - **strip with `Container::Auto`, read whole.** When the bytes before
    invalid deflate data sniff as metadata, strip now fails with
    `InvalidArgument` ("sniffed container ... has no FAIR-bioHeaders header
    block to strip") instead of the framing R1. This is what it already did
    in pieces.
  - **vitalStats is unchanged.** It frames the reference's 1 MiB windows, so
    a gzip error wins over a late line in the same window, as in the
    reference.
  - **A second split dependence is fixed too.** The strengthened gzip fuzz
    target found it: a call that filled the 64 KiB output buffer with no
    input left held the rest of its output back until the next push. A
    member cut short then passed on different bytes for different splits.
    The decoder now drains that output before it returns.
  - **Scope.** No ABI, API or conformance-manifest change. The gzip and
    verify fuzz targets now also compare whole and chunked reads. The gzip
    target takes a two-byte chunk size. `fuzz/Cargo.lock` pins the engine's
    flate2 and zlib-rs. The minimised inputs are regression tests and
    checked-in fuzz seeds (`fuzz/README.md`).

- **A WebAssembly build of the engine: Wasm interface 0.1 (Tools#249; specs/017-wasm-core).**
  `crates/fair-bioheaders-tools-wasm` builds one module, `fhcore_wasm.wasm`,
  for JavaScript and the JVM. It needs no native library, and nothing is
  published yet. The C ABI (0.6), PyO3, the main `Cargo.lock` and the
  release notices are unchanged.
  - **Exports.** Verify and validate, on whole inputs or chunked; the FHGFF3
    header report; strip; engine options and info; `container_for_name`.
    Inputs are bytes and each result is one JSON document. The semantics are
    the C ABI's (statuses, `FH_E_*` codes, limits), and the divergence markers
    (`reference_raises`, `inexact`, `raised.exact`) are result fields.
  - **Target.** `wasm32-wasip1`, with the 15 preview1 imports supplied by each
    host. There are no files and no environment. `wasm32-unknown-unknown`
    would import wasm-bindgen glue through getrandom.
  - **No SIMD.** The module is limited to rustc's default Wasm features, so
    Chicory runs it on Java 17 and 21. Because bytecount 0.6.9 compiles SIMD128
    on every wasm32 build, the crate is its own Cargo workspace and patches it
    (`vendor/bytecount`: three `cfg`s). A test keeps shared versions equal to
    the main lockfile's.
  - **Hosts.** `js/` is an ES module with TypeScript types. `java/` is a Maven
    project for Java 17+ on Chicory 1.7.5, with the module inside the jar.
  - **Parity.** `tests/parity_cases.rs` writes 9,761 cases with their native
    results. They cover C-FROZEN, C-SOURCE, C-FHT and C-POLICY (whole,
    61-byte and 1-byte chunks), every header-report and strip parity entry,
    every SeqCol and vitalStats input (files, inline and repeat recipes),
    engine options and bad arguments; each corpus's count is pinned and a
    missing file fails. The new `Wasm` workflow replays them under Node and
    under Chicory on Java 17 and 21, requires identical bytes and the native
    per-call counts, and uploads receipts. `tests/shapes.rs` pins every JSON
    object's keys to the PyO3 dicts and the C accessor fields.
  - **Limits.** Pointers and lengths are unsigned 32-bit values (the
    JavaScript host converts them, so results above 2 GiB of linear memory
    are read correctly). One input of up to about 2.1 GB (Node) or 2.0 GB
    (Chicory) verifies, and strip takes up to 2.1 GB (Node) or 1.05 GB
    (Chicory); an input the module cannot allocate is `FH_E_RANGE` without
    poisoning the instance.
  - **Size and speed.** The module is 4.45 MB raw and 1.23 MB gzipped.
    Checksum throughput is about 288 MiB/s under Node and 72 MiB/s under
    Chicory, against 515 MiB/s natively (330 MiB/s natively with the Wasm
    build profile).
  - **Engine: in-memory strip uses input + payload memory.** No behaviour
    change. `Engine::strip_bytes` sizes its output for the payload up front,
    and the strip transport sniff and the framer's header phase borrow the
    chunk instead of copying it. Peak memory for an in-memory strip falls from
    up to 4x the input to 2x, for every binding (`strip.rs`, `framing.rs`).

- **CI: the ABI 0.6 change completed the three-PR sequence.** #283 set
  `TOOLKIT_ABI_TRANSITION: '0.6'`. It is now cleared, and the toolkit jobs
  run Tools-Python at `a61e185`: main after its #34, with `REQUIRED_ABI`
  0.6, its engine pin at Tools main `395eb7f` (#283), and engine-mode
  `verify-links` passing the target and parents by path (no size limit).
  The engine-mode toolkit suite runs again, and `preflight` allows a
  `core-v*` release again (release/ENGINE-RELEASE.md, "Changing the ABI").

- **Parents and genomes read by path: C ABI 0.6 (Tools#214; specs/016-streaming-parent-paths).**
  The change is additive: every 0.5 symbol, constant and behaviour is unchanged,
  with two exceptions. A Python `str` target or parent data is now a path where
  it was a `TypeError`. The Rust `EngineError::Io` gains two fields. A path is
  read to its end in 1 MiB chunks (fed 64 KiB at a time), never held whole, and
  the result is the one the same bytes give as a buffer. Reading stops early
  once the stream has failed, because later bytes cannot change the result.
  - **Regular files only.** A path must name a regular file. A directory, FIFO,
    device or socket is refused without being opened: `EngineError::InvalidArgument`,
    `FH_E_INVALID_ARGUMENT` in C, `ValueError` in Python. A call therefore cannot
    block on a pipe with no writer or read a device such as `/dev/full` forever.
    A file is checked to be regular before it is opened and again once open (on
    Unix, the same device and inode).
  - **I/O failures.** A file that cannot be opened or read fails the call with
    `EngineError::Io` (`FH_E_IO` in C, `OSError` in Python). There is no partial
    result.
  - **Rust.**
    - `InputSource::{Bytes, Path}`, `ParentSource` and `GenomeSource`, with
      `Engine::verify_parent_links_sources` and
      `Engine::genome_reference_result_sources`. The buffer methods are
      unchanged and delegate to them.
    - Parent links open and close every file before reading any, so an
      unreadable last parent fails the call at once. Each file is then read in
      turn, checked to be the file first opened. Files are not held open
      meanwhile, because a call may name up to 4,096 parents.
    - D-08 opens its genomes in order, as the reference does: a genome that
      raises comes before a later one that cannot be opened, and a genome whose
      name the reference does not read is never opened.
    - `EngineError::Io` gains `os_error` (the OS error number) and `path` (the
      file concerned), with the constructors `EngineError::io` and
      `EngineError::io_at`. Strip, combine and vitalStats now name the file in
      their open errors too.
  - **C.**
    - `fh_parent_set_add_file` adds a file slot, which every call reading the
      set opens. `fh_engine_verify_parent_links_file` reads the target from a
      file. `fh_engine_verify_parent_links` and
      `fh_engine_genome_reference_result` read file slots.
    - Both verify functions check their arguments in 0.5's order (`out`, the
      engine, the container, then the target or path), so `*out` is NULL after
      every failure.
    - `fhcore.h` is regenerated, and the C smoke test covers both new functions.
  - **Python.**
    - `Engine.verify_parent_links` takes a `str` or `os.PathLike` target or
      parent data as a path. `bytes` is always data, never a path. A path with
      a NUL is `ValueError`.
    - An I/O failure is now `OSError(errno, strerror, filename)`, the errno's
      subclass (`FileNotFoundError`, `PermissionError`, ...), as `open()` raises
      it. This also applies to `strip`, `combine` and `vital_stats`, which
      raised a bare `OSError(message)` before.
    - `Engine.genome_reference_result` opens each genome path once itself, so
      an unopenable path raises Python's own `OSError` as before. A regular file
      is then read by the engine by path; anything else (a FIFO, a device) is
      read whole from that one open. A FIFO genome therefore works as it did in
      0.5.
    - A call with a label that is not UTF-8 still reads its paths whole, since
      its placeholder labels are checked against the bytes.
  - **Parity.** Path and buffer calls are compared over every input:
    - Rust (`genome_reference_parity.rs`): every D-08 manifest entry (all of
      them with the spec corpora, at least the pool entries without), and every
      pooled file as a parent against a target read by path;
    - a 5 MiB file, plain, gzip and multi-member gzip, and empty files;
    - a missing file, a directory, a FIFO with no writer, `/dev/null` and
      `/dev/full` as the target, a parent and a genome, and D-08's order;
    - C (`parentlink_abi.rs`, `w6_abi.rs`): the same pool alone and mixed with
      buffer slots, every D-08 entry as file slots, the argument order with a
      stale `*out`, the regular-file rule and `FH_E_IO`;
    - Python: the pool by `str` and `Path`, mixed; every D-08 entry; a FIFO
      genome beside a 32 MiB buffer genome; the errors and their `errno` and
      `filename`.
  - **Memory.** `test_large_parent_is_streamed` measures a fresh interpreter's
    peak RSS (`VmHWM`, read from `/proc/self/status` where it exists),
    launched from a small process so the test runner's own memory does not
    count. A 160 MiB parent read by path adds 1 MiB to a 31 MiB baseline, even
    when the runner holds 300 MiB. The test bounds the increase at 32 MiB. The
    same parent as a buffer adds at least half its size (measured: 160 MiB).
  - **Toolkit CI.** `TOOLKIT_ABI_TRANSITION` was `'0.6'` until Tools-Python
    required ABI 0.6 (release/ENGINE-RELEASE.md, "Changing the ABI"); the
    first entry above records that it is cleared.

## 0.5.0 — 2026-12-04

Fifth engine release (Project 14 W6, Tools#214). It exports the W6 ports to
the C ABI and Python: SeqCol level-0 digests of a FASTA, the
`genomeReference` D-08 check and the FHGM model checks, now complete through
K6 history. Parent links gain the reference reader's view of each parent
(`ParentRow::reference`), and the engine's FHGM bundle can be compared with a
caller's. The C ABI is now version **0.5**, which is additive over 0.4:
every 0.4 symbol is unchanged. Development ABIs match exactly, so a toolkit
has to move to ABI 0.5 at the same time (see "Upgrading" below).

The W0 YAML reader follows PyYAML more closely: flow collections are parsed
by a port of PyYAML's flow scanner and parser, and the reader now refuses
inputs PyYAML refuses (an over-long simple key, `|`, `>` or `?` in a flow
entry, an empty flow key, an empty block key after an indicator). Nothing it
used to refuse is read, so `verify` and `validate` results change only for
headers containing such inputs. A header number that Python reads as another
value is marked `python-number`, and Python's 4,300-digit integer limit is
followed where the reference applies it. SeqCol level-1 digests serialize
their fields as JSON strings (#274). No conformance vector changes. The
wheels are still `cp39-abi3` with `requires-python >=3.9`.

- **CI: the ABI 0.5 change completed the three-PR sequence.** #279 set
  `TOOLKIT_ABI_TRANSITION: '0.5'`. It is now cleared, and the toolkit jobs
  run Tools-Python at `598d3a9`: main after its #30, with `REQUIRED_ABI`
  0.5, its engine pin at Tools main `167c040` (#280), and `verify-links`
  parent rows, D-08 and `fhgm.check_models` routed through the engine in
  engine mode. The engine-mode toolkit suite runs again, and `preflight`
  allows a `core-v*` release again (release/ENGINE-RELEASE.md, "Changing
  the ABI").

- **W6 follow-up: review of Tools-Python #30 (C ABI 0.5).**
  Everything below is additive to ABI 0.5 except one Rust-API detail: `ParentRow`
  gains a public field. C and Python see only new symbols, constants and fields.
  - **`python-number` mark (FHGM).** A header number that Python reads differently
    from the engine's exact value now marks the run `python-number`. This covers:
    - a decimal whose `float` is another value: `0.99999999999999999999` reads as
      `1.0`, an integer; `1.0e-400` reads as `0.0`; `1.0e+400` reads as `inf`;
      `-0.0` and `9007199254740993.0` change too;
    - a `.inf` or `.nan`, which the engine prints `None` and the reference `inf`;
    - an integer over Python's 4,300-digit limit, which the reference cannot read
      (a decimal literal) or print (a long `0x` literal).

    A decimal whose Python `repr` is its exact value, such as `0.1`, is not marked;
    type tests, integer bounds, equality and printed text all agree there
    (`Number::differs_in_python`). The mark goes on a report or a raise, as
    `unicode-repr` does.

    The FHGM manifest gains 128 calls (64 mutations under both selections): every
    case above in the base schema's integer fields, in a free key and in a
    predecessor, with unmarked controls. The 42 that differ are pinned
    (`PythonNumber`). Eight are engine passes the reference rejects: an integer
    field holding a decimal that overflows binary64. These are listed in
    `ALLOWED_EXTRA_PASSES`. There are now 196 conservative marks (118 leaving out
    `unicode-repr`).
  - **The reference reader's limits (D-08, the GFF3 header report).** The engine
    now reads an FHR header as Tools-Python's `_input_header_lines` does where
    Python's integer limit applies:
    - a decimal integer literal over 4,300 digits is the reference's `ValueError`
      (`… value has N digits …`), raised while the YAML is built;
    - a longer value (`0x` plus 3,572 `f`s) is the `ValueError` `json.dumps`
      raises.

    Where construction order decides the text (two such literals of different
    lengths, or one beside a non-string key), the reason is marked inexact. A D-08
    genome holding one is therefore no longer `matched`. It is not a genome, as in
    the reference; an inexact reason raises inexactly, so a caller falls back.

    The D-08 manifest gains 26 calls over 13 refused or control genomes, and
    records `reads`, each pooled file as `cli._parent` reads it.
  - **`ParentRow::reference` (parent links).** Each parent row now carries the
    reference reader's view of the same bytes, read from the same scan with no
    second read. The view is one of:
    - `Read` (checksum, header type, metadata);
    - `Unread` (reason, and whether it is exact);
    - `Raised`;
    - `Limit`.

    The view can refuse a parent that the engine digests: a NaN or infinity, a
    non-string key, an over-limit integer, a U+0085/U+2028/U+2029 line or invalid
    UTF-8. Before this, `verify-links` callers saw "not a recorded parent" where
    the reference says "not checked (<reason>)".
    - C: `fh_parentlinks_parent_reference` (`FH_PARENT_REFERENCE_READ`,
      `_UNREAD`, `_RAISED`, `_LIMIT`), `fh_parentlinks_parent_reference_text`
      (fields 0–6, metadata as JSON) and `fh_parentlinks_parent_reference_exact`.
    - Python: `ParentRow.reference`, a `ParentReference`.
    - Parity: `genome_reference_parity.rs` checks that every pooled file's row
      view equals the recorded `_parent` reading, and `parentlink_abi.rs` checks
      that C equals Rust.
  - **`fhgm_bundle_json` / `fh_fhgm_bundle` / `fair_bioheaders_tools.fhgm_bundle`.**
    These return the engine's copy of an FHGM lane: the registry entry verbatim,
    and the SHA-256 of the bytes this build carries for every file the entry
    names. A caller compares this with its own copy (base rows, `schemaUrls`,
    digests, the transport overlay) before it trusts the engine's FHGM verdicts.
  - **Review of #280: the YAML reader follows PyYAML in flow context.** The reader
    now refuses more inputs; nothing it used to refuse is read.
    - **Flow collections** are scanned and parsed again with a port of PyYAML's
      flow scanner and parser (`yaml_flow.rs`). The engine refuses what PyYAML
      refuses:
      - a simple key over 1,024 characters;
      - `|` or `>` starting a flow entry;
      - `?` inside a flow entry (`[1, 2? ]`);
      - an empty flow key (`{: b}`, `[1, : 2.5]`).

      Each is a YAML error, raised inexactly as every PyYAML syntax error is, so a
      caller falls back. A flow collection that both read, but as different
      values (`[?x]` is a mapping in PyYAML), is refused the same way.
    - **Key errors in the reference's order.** A non-string key at the root, or
      a root that is not a mapping, is the reference's "FHR metadata must be an
      object with string keys", even after a nested one. A nested key alone is
      "Metadata object keys must be strings".
    - **Duplicate keys as Python dict keys.** Non-string keys are compared as
      PyYAML's dict compares them: a float as binary64, every `.nan` equal, and
      an integer equal to a float of the same value.
    - **Integer limit on the older routes.** The general reader (`verify`,
      `validate`, a `verify-links` target) keeps exact integers of any length,
      as its API promises. Tools-Python #30 falls back to its Python path for a
      record holding an integer over Python's 4,300-digit limit.
    - **`python-number` in the GFF3 header report.** A header number that Python
      reads as another value now marks the report's `schema` check inexact. The
      FHGM route already marked it, and `verify` and `validate` agree.
    - **`-0.0` keeps its sign.** A decimal `-0.0` converts to Python's `-0.0`
      (`Number::as_f64`), as PyYAML and `json` read it. Before, it was `0.0`, so
      a schema message naming it differed from the reference's.
    - An inexact reference view (`exact` false) can differ in status, not just in
      text. The docs now say so, and say that a caller falls back for any
      inexact view.
    - The D-08, FHGM and header-report manifests gain these cases (1,062, 1,921
      and 2,428 entries, with the second review's block cases).
  - **Second review of #280.**
    - **Duplicate keys in linear time.** Each mapping keeps its keys in a hash
      set, in a form whose equality is Python's dict-key equality (an integral
      float as its integer, other floats by bits, one NaN). This replaces a
      quadratic scan that converted both keys on every comparison (200 float
      keys took 16 s). `Number::to_f64` is the cheap conversion. The exact
      check in `as_f64` now runs only where its flag is used.
    - **Empty block keys after an indicator.** In `- : a`, `- - : a` and
      `? a` / `: : b`, a `:` follows a block indicator and has no key. PyYAML
      refuses these with "expected <block end>, but found ':'", and so does
      the engine now. It no longer reads them as a non-string key.
    - **Unchecked flow collections are refused.** A flow collection nested
      deeper than the PyYAML check follows (256 levels) is refused inexactly
      rather than read unchecked.
    - **Docs.** A header-report `inexact` check can differ in verdict
      (`schema` on a python-number), not only in its message.

- **W6 exports: C ABI 0.5 and PyO3 for SeqCol, genomeReference D-08 and FHGM
  (Tools#214; specs/015-w6-abi-exports).** The change is additive: every 0.4 symbol, constant and behaviour is unchanged.
  - **C.** There are three new handle families:
    - `fh_engine_seqcol_bytes`/`_file` with `fh_seqcol_*`;
    - `fh_engine_genome_reference_result` with `fh_genome_reference_*`. The reference value is a JSON or YAML document, and the genomes go in an `fh_parent_set`, where `FH_C_AUTO` takes the container from the label's name;
    - `fh_engine_fhgm_check_models` with `fh_fhgm_*`. This takes the gate as `FH_FHGM_ENABLED` and the contract as `FH_FHGM_NATIVE` or `FH_FHGM_DRAFT`.

    `fhcore.h` is regenerated. `fh_py_unicode_version` gives the Unicode version of the engine's Python `repr` table.

    `tests/header_exports.rs` checks two things:
    - every exported `fh_*` symbol (`nm`) has a prototype;
    - no `macro_rules!` exports a symbol, since cbindgen cannot see one.
  - **Python.** There are three new methods: `Engine.seqcol`, `Engine.genome_reference_result` and `Engine.fhgm_check_models`, returning `SeqColResult`, `GenomeReferenceResult` and `FhgmResult`.
  - **Rust.** There are two additions:
    - `FhgmReport::divergences` marks a run that touched a pinned divergence `inexact` doesn't already mark:
      - `ecma-whitespace`: decision 9's `\s`;
      - `ecma-line-terminator`: decision 9's `.`, over U+000D, U+2028 and U+2029;
      - `unicode`: K3 on the crate's Unicode data;
      - `unicode-repr`: a message `repr` that depends on the interpreter's Unicode version (`yaml::PY_UNICODE_VERSION`, 15.1.0).
    - `FhgmError::Raised` carries the marks touched before a raise. Its text is then marked inexact, because the reference may report instead.
    - The marks are conservative. Every pinned FHGM divergence is marked, and so are 142 exact calls. Leaving out `unicode-repr`, 64 exact calls are marked; that is what a caller on Unicode 15.1 falls back for.
    - `Engine::read_document_value` reads one JSON or YAML document as a `Value`. A reader limit is `HeaderReportError::Limit`, so a reference document's limit is the D-08 `limit` status (C and Python), as a genome's is.
  - **Parity.** `capi/tests/w6_abi.rs` projects every entry of the three W6 manifests through Rust and C (1,185 SeqCol with real BGZF, 998 D-08 and 1,746 FHGM calls when this was merged; 1,185, 1,062 and 1,921 at this release, with the follow-ups above), field by field, and compares them. The FHGM manifest gains 24 entries from the independent review of this change:
    - `.` over a line terminator, in the carrier and in a predecessor;
    - a raise after a U+0085 accession;
    - `repr` above U+00FF.

    The new divergences are pinned (`EcmaLineTerminator`, `MarkedRaise`). The digests are committed in `tests/corpus/w6-abi-projection.json`, and `test_w6.py` checks the Python projections against them.
  - **Toolkit CI.** `TOOLKIT_ABI_TRANSITION` was `'0.5'` until Tools-Python required ABI 0.5 (release/ENGINE-RELEASE.md, "Changing the ABI"); the first entry above records that it is cleared.

- **FHGM model checks, part 3: K6 history (W6 slice C, Tools#214, inventory
  row 18).** `Engine::fhgm_check_models` now reads the
  supplied predecessor snapshots, in the reference's order:
  1. each snapshot's checksum, raising as `SequenceScan.checksum` does.
     The exception type and text match, except that a PyYAML error the
     engine's reader words differently is raised as the base `YAMLError`
     about half the time, not as its subclass;
  2. the snapshot itself through K1–K5. A snapshot that cannot establish
     history leaves the model `not-run`, with its evidence under
     `snapshots`;
  3. each revision pointer against that history only (deviations D2 and D3,
     version reuse, assembly and record links).

  The engine now reports a model `pass` when every rule ran and passed.
  `UNPORTED_REASON` is removed (the crate is unpublished).
  - Parity: 1,727 calls generated from Tools-Python `3380f95`, all compared
    in full:
    - 1,617 are exact in every layer, pointer, history count and
      per-snapshot evidence, plus the report text where recorded;
    - 14 are PyYAML texts, now including predecessors' raised PyYAML errors;
    - 96 divergences are pinned by name, each with a strict check of the
      engine's outcome. 26 of them are new, and are decision-9 and W0
      reader differences reached through a predecessor.
  - A new test checks that every engine `pass` is a reference `pass` with
    equal layers, apart from 12 named exceptions. In all 12, decision 9
    accepts an accession with U+0085, U+001C or U+001F, carried by the
    header and record of the carrier (6) or of a predecessor linked by an
    FHR annotates checksum (6). The reference rejects that file at B1, so it
    reports `reject` for a carrier and `not-run` for a predecessor.
  - No dependency change. The C ABI and PyO3 exports are in "W6 exports"
    above.

- **FHGM model checks, part 2: K3, K4 and K5 (W6 slice C, Tools#214,
  inventory row 18).** `Engine::fhgm_check_models` now runs:
  - K3, NFC model identity, with the reference's ambiguity text;
  - K4, which resolves each `featureId` to exactly one local root `gene` or
    `SO:0000704` row. Row IDs are strictly percent-decoded as UTF-8, and an
    untrustworthy inventory (wrong column count, malformed escapes, disguised
    or duplicate IDs) leaves K4 `not-run`, never a rejection;
  - K5, the record reference against the file genome link.

  A carrier that passes K5 reports the model `not-run` under K6 until part 3,
  so the engine still never reports a model `pass`.
  - Parity is now 1,675 calls. 1,090 are exact, up from 860. 503 that the
    reference carries to K6 or into a predecessor are equal on every ported
    layer, down from 729. 10 are PyYAML texts. 72 divergences are pinned:
    part 1's 58, plus 2 lone-surrogate `featureId` escapes, which the W0
    reader refuses before K4, plus 12 `NewerUnicode` entries.
  - New dependency: `unicode-normalization` 0.1.26 (`(MIT OR Apache-2.0) AND
    Unicode-3.0`), a caret requirement, and its `tinyvec` 1.13.3 (`Zlib OR
    Apache-2.0 OR MIT`), for K3's NFC. Notices are regenerated. The C ABI
    and PyO3 exports are in "W6 exports" above.
  - K3 deliberately follows current Unicode data, which is 18.0 here (Adam's
    decision on #275). A Python reference uses its interpreter's
    `unicodedata`: 15.1.0 for this manifest, and Unicode 13–16 across Python
    3.10–3.14. The two differ on code points whose decomposition (20) or
    canonical combining class (80) is newer than 15.1, so K3 can reject a
    pair of IDs that the reference keeps apart. The `NewerUnicode` entries
    are 3 decomposition pairs and 3 combining-class reorderings (U+1AD0,
    U+0897, U+10ECB), each under both selections.

- **SeqCol level-1 serialization aliasing fix (#274).** `SeqColLevel1::digest`
  now emits its two public field values as canonical JSON string literals
  instead of raw interpolation. For the 32-character base64url digests the
  engine computes, the hashed bytes are unchanged (the full parity corpus of
  1,185 entries and both ruling-vector tests are byte-identical). For
  malformed caller-supplied strings the serialization is injective, closing
  the #274 reproducer where two different field pairs shared one digest.
  Engine 0.4.0 was published with the earlier behaviour and stays immutable;
  0.5.0 is the first release with the fix.
- **Python 3.9.** Unchanged from 0.4.0: the engine distribution keeps
  `requires-python >=3.9` and `cp39-abi3` wheels (PyO3 `abi3-py39`). Raising
  the engine floor to 3.10 remains an open maintainer decision; it is not
  part of this release.
- **Dependencies and notices.** The only new dependencies are
  `unicode-normalization` 0.1.26 and `tinyvec` 1.13.3 (FHGM part 2, above),
  whose notices were added then. For this release `THIRD-PARTY-LICENSES.yaml`
  (the wheel's and the container's) changes only in the workspace crates'
  versions; `THIRD-PARTY-LICENSES-SUPPLEMENT.json` and the CPython licence
  are unchanged.
- **Release tooling.** `engine_release.py`, `release.yml`, `build-wheel.sh`
  and the runbook are unchanged since 0.4.0.
- **Upgrading: the toolkit pin moves together with the engine.** A toolkit
  that pins `REQUIRED_ABI = "0.4"` refuses this engine in
  `BIOHEADERS_ENGINE=rust` mode. Tools-Python main already requires ABI 0.5
  (its #30, `598d3a9`) with `.github/engine-pin.json` on Tools `main`
  `167c040`; after this release it moves that pin to the `core-v0.5.0` tag
  commit, with version 0.5.0.

## 0.4.0

Fourth engine release (Project 14 W3 and W6, Tools#214). It brings the GFF3
header report (Tools-Python `gff3.header_report`) to the engine, the C ABI
and Python, and adds three ports to the Rust API only: SeqCol level-0
digests of a FASTA, the `genomeReference` D-08 check, and the first part of
the FHGM model checks (contracts, B1, K1 and K2). The C ABI is now version
**0.4**, which is additive over 0.3: every 0.3 symbol is unchanged.
Development ABIs match exactly, so a toolkit has to move to ABI
0.4 at the same time (see "Upgrading" below).

The W0 YAML reader now refuses three inputs that PyYAML refuses (control
characters, a leading document end, a block-context empty key), so `verify`
and `validate` results change for headers containing them; see "W0 reader,
closer to PyYAML". No conformance vector changes. The gzip decoder also
follows zlib's member-header length and its "incorrect header check"
message for bytes after a member. Each new port's parity
lane pins its deliberate divergences from the reference by name and count,
and the entries below list them: the reader's (U+FEFF inside a header,
lone-surrogate escapes, unindented flow continuation lines, non-string keys),
ECMA-262 `\s` in schema patterns (decision 9), FHR framing and gzip rules in
SeqCol, and the header report's `reference_raises`. The wheels are still
`cp39-abi3` with `requires-python >=3.9`.

- **GFF3 header report (Project 14 W3, Tools#214, inventory row 19).**
  `Engine::gff3_header_report(label, bytes, genome)` is the
  engine's port of Tools-Python `bioheaders.gff3.header_report`, which
  gff3-validator's `headers` extra maps to HDR-004..010. It covers
  placement, YAML, checksum, selection and schema (the first five errors in
  Python `jsonschema` order and wording, then R4), the genome link, the
  directive warnings, and the HDR-009 genome match, including the one-genome
  `genomeReference` (D-08) comparison. Parity: a 2392-entry manifest
  generated from Tools-Python `3380f95`, the two pinned corpora and
  gff3-validator `dbd98ea` (`tests/header_report_parity.rs`; specs/011).
  2222 reports equal the reference's field by field and 155 raises equal its
  exception. A PyYAML syntax error's text is the engine reader's, and the
  report lists such checks in `inexact` (20, plus 2 gzip/deflate
  placement messages). The other 15 entries are pinned divergences: 9 where
  the W0 reader refuses what PyYAML reads (a U+FEFF inside the header, a
  lone-surrogate escape, unindented flow continuation lines), 5 marked
  `reference_raises` (see the ABI 0.4 entry) and 1 at the engine's YAML
  depth limit. Where the reference raises (an unreadable genome), the call
  returns `HeaderReportError::Raised` with the Python exception type. The C
  ABI and Python exports are the next entry.
- **C ABI 0.4 and PyO3: the GFF3 header report (Project 14 W3, Tools#214).**
  This is additive: every 0.3 symbol is unchanged.
  - `fh_engine_gff3_header_report` returns an `fh_header_report` (status
    report, raised or limit), read through the `fh_header_report_*`
    accessors. `fh_container_for_name` gives the reference's genome-name
    rule.
  - In Python, `Engine.gff3_header_report(source, genome=None, *,
    label=None)` returns `HeaderReportResult`, whose `report` is Tools-Python
    `header_report`'s dict, and `container_for_name` is exported.
  - A deliberate divergence is marked, not hidden. Where the reference
    raises `TypeError` (a truthy non-iterable `derivedFrom`) and the engine
    reports, the report carries `reference_raises` (Rust field,
    `fh_header_report_reference_raises`, `HeaderReportResult.reference_raises`),
    and Python's `exact` is false. The lane checks the type and text for the
    5 such manifest entries and absence everywhere else.
  - A raised genome YAML error names PyYAML's class (`ReaderError`,
    `ParserError`, `ComposerError`, `ConstructorError`) where the engine's
    failure identifies it, and otherwise `YAMLError`. Many stay generic,
    such as scanner errors and the parser, composer and constructor errors the
    engine words differently. The class appears only for a genome header; a
    target-header YAML error is the report's `yaml` check.
  - Python labels and paths may be `str` with surrogate escapes, `bytes` or
    `PathLike`, as the reference handles them. A genome path costs a second
    scan of the target (the first decides whether the genome is read), and a
    path source is read whole into memory.
  - For every one of the 2392 manifest entries, the C export gives the Rust
    API's result field by field (`header_report_abi.rs`, buffers only; C has
    no path form), and the installed wheel (`test_header_report.py`, from
    buffers and from files for every entry, with key order and JSON types
    compared) matches the reference with the Rust lane's pinned counts.
  - `fh_abi_minor()` returns 4 and `ABI_VERSION` is `"0.4"`.
- **CI: the ABI 0.4 change followed the three-PR sequence.** #267 set
  `TOOLKIT_ABI_TRANSITION: '0.4'` in `engine-python.yml`; #272 cleared it,
  and the toolkit jobs run Tools-Python at `4ea935d` (main after its #28:
  `REQUIRED_ABI` 0.4, with `gff3.header_report` routed through the engine in
  engine mode), so the engine-mode toolkit suite runs again and `preflight`
  allows a `core-v*` release (release/ENGINE-RELEASE.md, "Changing the
  ABI").
- **W0 reader, closer to PyYAML** (review of #264). It now refuses what PyYAML refuses:
  - the characters PyYAML's reader refuses (U+0001–0008, 000B, 000C,
    000E–001F, 007F, 0080–009F except 0085, U+FFFE/FFFF), with PyYAML's
    "unacceptable character #x…: special characters are not allowed";
  - a header whose first token is a document end (`...`);
  - a block-context empty key (`: a`).

  These change verify and validate outcomes for such headers only. No
  conformance vector changes. Still pinned as divergences: U+FEFF inside a
  value, lone-surrogate escapes, and unindented flow continuation lines,
  which PyYAML reads and the reader refuses.
- The header report's HDR-009 accession comparison follows Python's decoded
  numbers: YAML decimals compare as binary64 floats, and integers with
  floats compare exactly, as CPython does. So `9007199254740993.0` does not
  match `9007199254740993`. Python `repr` keeps `-0.0`.
- FHGFF3 directive warnings compare a non-string
  `genomeReference.accession`/`assemblyName` as the reference does: never
  equal, shown as Python's `str()`.
- In-memory inputs (`verify_bytes` and the header report) are fed to the
  framer in 64 KiB pieces. A 380 MB GFF3 report peaks at the input's size
  plus well under a megabyte.
- The gzip decoder judges a member header with zlib's byte counts: two bytes
  for the magic, four for the method and flags. A shorter tail is a
  truncated member.
- The gzip decoder now says "incorrect header check (not a gzip member)",
  as zlib does, when the bytes after a member are neither NUL padding nor a
  new member. It used to say "non-gzip data after final member", which now
  means only bytes after padding. The code (`R1.gzip-trailing-data`) is
  unchanged.
- **SeqCol digests of a FASTA (W6 slice A, Tools#214, inventory row 17;
  Rust API only).** `Engine::seqcol_reader` and `Engine::seqcol_bytes`
  return the GA4GH sequence collection arrays `names`, `lengths` and
  `sequences` (`SeqCol`), with `level1()` and the level-0 `digest()`, as
  the reference chain of the 2026-11-27 ruling computes them
  (FAIR-bioHeaders-Specification#296: refget 0.14.0 + gtars 0.12.0,
  sha512t24u, canonical JSON, level 0 over `names` and `sequences`). The
  input is streamed through the strip stage, so gzip/BGZF and FHR-headed
  files work, and records are read exactly as gtars reads them
  (`specs/012-w6-seqcol-digest/research.md`). Parity: 1,185 manifest
  entries generated from the reference; 1,118 equal it and 67 are pinned
  divergences where the engine applies FHR framing (R7, R10, CR-terminated
  header lines, the header's bytes unread) or gzip rules (R1). The ruling's
  four parity vectors reproduce from the NCBI files. A line ending of CR
  alone after the header adds a warning (`SeqCol::warnings`), because gtars
  ends lines at LF only; a framing error wins over bytes that are not UTF-8
  wherever it is. No C ABI, PyO3 or dependency change.
- **`genomeReference` D-08 check (W6 slice B, Tools#214, inventory row 16;
  Rust API only).** `Engine::genome_reference_result(reference, parents)`
  is Tools-Python's `cli.genome_reference_result` with each parent read as
  `cli._parent` reads it: the `verify-links` comparison of an annotation's
  `genomeReference` with supplied FHR genomes' recorded `seqcol_id` and
  accession (spec 007 D-08; no SeqCol digest is computed). It returns the
  status, the reference's detail text and the matching parents, or the
  reference's exception. The W3 header report's genome match now uses the
  same code. Parity: 998 calls generated from Tools-Python `3380f95`, all
  equal (59 PyYAML messages are the engine reader's text, pinned). No C ABI,
  PyO3 or dependency change; `verify_parent_links` is unchanged.
- **FHGM model checks, part 1: contracts, B1, K1 and K2 (W6 slice C,
  Tools#214, inventory row 18; Rust API only).**
  `Engine::fhgm_check_models(data, predecessors, FhgmOptions)` ports
  Tools-Python `bioheaders.fhgm.check_models` up to the whole-record contract.
  - The opt-in and the contract selection are explicit options, because the
    engine reads no environment. `gate_value_enabled` and
    `FhgmContract::from_selection` read the values of
    `BIOHEADERS_EXPERIMENTAL_FHGM` and `BIOHEADERS_FHGM_CONTRACT` as the
    reference does. A closed gate refuses with the reference's text.
  - The pinned FHGM bytes (the native 0.1 record contract and the V7 record
    and transport snapshots) and the toolkit's `modelContracts.FHGM` and
    `drafts.FHGM` registry rows are bundled apart from `bundle.json`, so the
    bundle id and header selection are unchanged. The bundles crate exports
    them as `FHGM_REGISTRY`, `FHGM_FILES` and `fhgm_file(name)`.
  - The report keeps the layers apart: released header, file checksum, model
    with K1–K6 evidence, and the feature layer, which is never run. It has
    the reference's text, label, disclosure and V7 replay warning.
  - B1 covers the header read, the cited base schema and the checksum
    boundary. K1 covers base selection and the transport overlay. K2 checks
    the whole record, including `format: uri` by RFC 3986 `URI` as the
    reference's `rfc3987` checks it.
  - A carrier that passes K2 reports the model `not-run` under K3 until K3–K6
    are ported, so this engine never reports a model `pass`.
  - Parity: 1,657 calls generated from Tools-Python `3380f95`, covering the
    pinned FHGM suite (`d9d131a`, sealed and 1.2 twins), the
    `tests/fhgm_test.py` carriers and mutations, each under both contract
    selections. 860 are exact. 729 the reference carries past K2 are equal on
    every ported layer. 10 PyYAML messages are the engine reader's text. 58
    divergences are pinned by name and shape:
    - ECMA `\s` (decision 9): in K2 text fields only the message differs, but
      in an accession's `^\S+$` (B1 and K2) the verdict changes. U+0085 and
      U+001C–U+001F are rejected by the reference and not by the engine, and
      U+FEFF the reverse.
    - Non-string header keys: the engine's reader refuses them at any depth.
    - A plain-scalar U+FEFF in a header value: the engine refuses it, per the
      #214 U+FEFF ruling.
    - A predecessor the reference fails to read.
  - `schema::json_path` now quotes a key that is not an identifier, as
    `jsonschema`'s `json_path` does (`$['x-fhgm-models']`; one final line
    feed is admitted, as `re.match`'s `$` does). No existing parity entry
    reaches that case.
  - No C ABI, PyO3 or dependency change.
- **Python 3.9.** Unchanged from 0.3.0: the engine distribution keeps
  `requires-python >=3.9` and `cp39-abi3` wheels (PyO3 `abi3-py39`), and
  `engine-wheels.yml` still tests Python 3.9 and 3.10 on the five native
  hosts and Python 3.9 on AlmaLinux 8 at the glibc floor. Raising the engine
  floor to 3.10 remains an open maintainer decision; it is not part of this
  release.
- **Wheel builds: the pinned toolchain, installed explicitly (#263, #265).**
  `release/build-wheel.sh` installs the `rust-toolchain.toml` channel
  (minimal profile, without clippy or rustfmt) before pip can start a rustup
  proxy, then sets `RUSTUP_TOOLCHAIN` and `RUSTUP_AUTO_INSTALL=0`. pip's
  timed `rustc --version` call used to start rustup's auto-install and kill
  it part-way, which failed aarch64 container builds at random with a
  `cargo-clippy` conflict (including in the core-v0.3.0 release run). The
  script now refuses to build with any rustc other than the pinned one, with
  or without rustup.
- **Dependencies and notices.** `Cargo.lock` moves `pin-project-lite` from
  0.2.18, which was yanked, to 0.2.19 (#262); the notices follow. Otherwise
  `THIRD-PARTY-LICENSES.yaml` changes only in the workspace crates'
  versions, and `THIRD-PARTY-LICENSES-SUPPLEMENT.json` and the CPython
  licence are unchanged.
- **Alpine runtime-container candidate (#259, #262; Tools#210 container
  slice).** `crates/fair-bioheaders-tools-capi/container/` builds a
  `libfhcore` Alpine image candidate, and `container-alpine.yml` runs a Rust
  acceptance harness against the installed artifacts on linux/amd64. Its
  `PROVENANCE` takes the engine version and ABI from the compiled library,
  and its notices bundle (`container/notices/THIRD-PARTY-LICENSES.yaml`,
  `cargo-bundle-licenses` 5.0.0 with the engine's supplement) is regenerated
  and compared in CI. Nothing is pushed or published; the release does not
  ship the image.
- **Release tooling.** `engine_release.py`, `release.yml` and the runbook
  are unchanged since 0.3.0; the only release-path change is
  `build-wheel.sh` (above). The scheduled fuzz job gains a `seqcol` target.
- **Upgrading: the toolkit pin moves together with the engine.** A toolkit
  that pins `REQUIRED_ABI = "0.3"` refuses this engine in
  `BIOHEADERS_ENGINE=rust` mode. Tools-Python main already requires ABI 0.4
  (its #28, `4ea935d`) with `.github/engine-pin.json` on Tools `main`
  `f2e67d2`; after this release it moves that pin to the `core-v0.4.0` tag
  commit, with version 0.4.0.

## 0.3.0

Third engine release (Project 14 W2, Tools#214). It brings the writers to the
engine, the C ABI and Python: `combine` (with checksum stamping), `convert`
(JSON, YAML, FASTA, GFA and GFF3) and vitalStats, each matching every entry
of the reference toolkit's parity manifests. The C ABI is now version **0.3**,
which is additive over 0.2; development ABIs match exactly, so a toolkit has
to move to ABI 0.3 at the same time (see "Upgrading" below). The YAML and JSON
readers follow PyYAML and CPython more closely, and the engine gains a bounded
microdata reader/writer and metadata-export API for the Janeway article
tables (Tools#244; Rust API only). The wheels are still `cp39-abi3` with
`requires-python >=3.9`.

- **CI: the ABI 0.3 change followed the three-PR sequence.** The ABI 0.3
  PR set `TOOLKIT_ABI_TRANSITION: '0.3'` in `engine-python.yml`; it is now
  cleared, and the toolkit jobs run Tools-Python at `f8aae9e` (main after
  its #21 and #22: `REQUIRED_ABI` 0.3, with `combine`, `convert` and
  `metadata --stats-from` routed through the engine in engine mode), so the
  engine-mode toolkit suite runs again and `preflight` allows a `core-v*`
  release (release/ENGINE-RELEASE.md, "Changing the ABI").
- **Writer review fixes (post-merge review of #253).**
  - The Python shim completes short writes: `Engine.combine` and
    `Engine.strip` with an in-memory result and a file-object output loop
    until every byte is written (a raw stream that accepts 10 bytes a call
    used to get 10 bytes and a "written" status). The `bytes` object is
    written first and memoryview slices only after a short write.
    **Behaviour change:** a file object whose `write` returns `None` (a
    non-blocking stream with no room) now raises `ValueError` there, as the
    engine's own writer always did; it used to be accepted unchecked.
  - Path outputs follow one rule set in every form. An existing output in
    a read-only directory is written in place by `combine_path` too (as
    `strip_path` and the buffer form do; like them, NOT all-or-nothing: a
    failure after the header is validated leaves partial output). A missing
    output there fails with an error naming the output, not the temporary
    file, in the engine and the shim. The metadata path is refused as
    the output when the sequence is a buffer too. Output-is-input refusals
    now happen before the sequence is read.
  - Descriptor paths (`/dev/stdout`, `/dev/stderr`, `/dev/fd/N`,
    `/proc/self/fd/N`) are written in place even when they are a redirected
    regular file, through a duplicate of the descriptor, so `> file` and
    `>> file` keep what was written before and later writes on the
    descriptor continue after the output. They used to be resolved and
    replaced, dropping earlier output. The engine's path forms
    (`fh_engine_strip_file`, `fh_engine_combine_file`, `strip_path`,
    `combine_path`) do this for standard output and error only and refuse
    other descriptor numbers that name a regular file (`InvalidArgument`; a
    pipe or device behind one is written in place as before): the engine crate forbids
    `unsafe`, so it cannot duplicate an arbitrary descriptor, and reopening
    one would not advance the caller's position. The Python shim
    duplicates any descriptor itself (`os.dup`, after flushing
    `sys.stdout`/`sys.stderr`; a bad descriptor is an `OSError` naming the
    path), in path and buffer forms alike.
  - **Behaviour change:** `combine_path` (and so `fh_engine_combine_file`
    and `Engine.combine` with a path sequence) refuses a sequence that is not
    a regular file, `/dev/null`, FIFOs, pipes and devices included ("is not
    a regular file and cannot be read twice"); it used to read them and fail
    or write a header-only file. A directory as metadata is the same
    argument error as a directory sequence (it was an I/O error), in every
    form.
  - C ABI README: handles must not be used after their release function.
- **C ABI 0.3 and PyO3: the writers (W2 slice D, Tools#214).** Additive:
  every 0.2 symbol and constant is unchanged (the 0.2 path forms' output
  handling changed with the writer review fixes above), `fh_abi_minor()` is
  now 3 and Python's `ABI_VERSION` is `"0.3"`. New C exports
  `fh_engine_combine_bytes`, `fh_engine_combine_file` and
  `fh_engine_convert_bytes` with the `fh_written` result
  (`fh_written_status`, `_output`, `_text`, `_output_bytes`,
  `_diagnostic_count`, `_diag_text`, `_diag_int`, `_free`; `FH_WRITTEN_*`),
  and `fh_engine_vital_stats_bytes`/`_file` with the `fh_stats` result
  (`fh_stats_status`, `_value`, `_warning_count`, `_warning_at`, `_message`,
  `_diag_text`, `_diag_int`, `_free`; `FH_STATS_*`). A rejection is `FH_OK`
  with a "rejected" status and one diagnostic, as for strip. Python:
  `Engine.combine` (buffers or paths; output path, file object or memory),
  `Engine.convert`, `Engine.vital_stats` (buffer, path or file object) and
  `CombineResult`, `ConvertResult`, `VitalStatsResult`. Containers are
  explicit (no `auto`). Every entry of the combine (1057), convert (3021) and
  vitalStats (908) parity manifests gives the same field-by-field result
  through the Rust API, C (in memory and by file) and Python (every form);
  `tests/corpus/w2-abi-projection.json` pins the projections. New Rust API:
  `Engine::read_metadata_path` and `Engine::combine_path_writer`.
- **Combine hashes once.** `Engine::combine_path` no longer runs a second
  SHA-512/256 stream over what pass 2 writes: pass 1 also takes a keyed
  64-bit digest of the stripped stream (std's `DefaultHasher`, currently
  SipHash-1-3, with a fresh `RandomState` key per call) and its length, and
  pass 2 recomputes only those while writing; any difference still fails
  the call ("input … changed while combining (it differs between the two
  reads)"). An output replaced through a temporary file is unchanged on
  failure; in-place outputs and streams may retain partial bytes. std leaves the hasher's algorithm
  unspecified; combine relies only on the digest not depending on how the
  stream is split into writes, which a unit test pins. On an 860 MB FASTA,
  path to path, release builds of the parent commit and of this change run
  alternately on the same machine (load 3–5 on 8 cores): 5.1–5.4 s before,
  3.2–3.5 s after (six runs each).
- **Python buffered combine output.** A metadata file cannot also be the
  output, including through a symbolic or hard link. Short writes to a
  binary stream are retried instead of reporting truncated output as complete.
- **CI: the toolkit jobs run Tools-Python.** `engine-python.yml`'s
  `toolkit (python)` and `toolkit (rust)` jobs now install the
  FAIR-bioHeaders-Tools-Python toolkit at a pinned main commit
  (`TOOLKIT_COMMIT`) instead of the pre-relocation copy in this
  repository, and check its trace with Tools-Python's
  `scripts/check_engine_trace.py`. The interim step that rewrote the
  in-repo copy's `REQUIRED_ABI` for CI runs is removed. An ABI change now
  follows the three-PR sequence in release/ENGINE-RELEASE.md ("Changing the
  ABI"), with an explicit `TOOLKIT_ABI_TRANSITION` marker that
  `engine_release.py preflight` refuses at release.
- **vitalStats (W2, Tools#214, inventory row 7 part).** New `vitalstats`
  module: `FastaStats` (streaming, chunk-size independent), `nx_lx`,
  `gc_hundredths`, `VitalStats::to_value` and
  `Engine::vital_stats_reader`/`vital_stats_bytes`. They port the reference
  `metadata --stats-from` statistics over the header-free FASTA (gzip/BGZF
  decoded). Messages are the reference's without the host's `--stats-from: `
  prefix. The input is framed in the reference's 1 MiB read chunks: a late
  header line wins over a bad base in the same chunk, as in the reference,
  however the input is read. Parity: 908/908 reference results (647
  statistics, 261 errors) in `tests/corpus/vitalstats-parity.json`, each
  also read a few bytes at a time (header-bearing and gzip inputs
  included). The record builder (`build_record`, option parsing, `--json`
  from #197) is not part of this. New fuzz target `writers` (convert,
  combine, vitalStats, write/read-back) in the scheduled fuzz job.
- **Python `repr` in messages follows `str.isprintable`.** Every message
  that quotes a value the Python way (`yaml::py_repr`: vitalStats, YAML,
  JSON, selection and schema messages) now escapes all characters Python
  does: categories Cc, Cf, Cs, Co, Cn, Zl, Zp and Zs other than the space
  (NBSP, soft hyphen, U+2028, U+200B, U+FEFF, private-use, unassigned), as
  `\xHH`, `\uHHHH` or `\UHHHHHHHH`. Checked against CPython 3.13 for every
  code point; the table is generated from it.
- **JSON syntax errors carry Python's position.** `line L column C (char
  P)`, with P counted in characters; the trailing-comma messages, and the
  positions of bad escapes and unterminated strings, are CPython 3.13's.
- **Convert serializers (W2, Tools#214, inventory row 6).** New
  `serialize::json` (`json.dumps(indent=2, ensure_ascii=False)` plus a line
  feed, decimals as Python floats) and `Engine::validate_value`,
  `convert_value` and `convert_bytes` for JSON, YAML, FASTA, GFA and GFF3
  (GFF3 output starts with `##gff-version 3`). The record is validated as
  the reference's `fhr_validate` does, then R17 for sequence forms. HTML and
  JSON-LD stay W4. Parity: all 3021 reference results, 1129 outputs byte
  for byte with their warning lines and 1892 errors, in
  `tests/corpus/convert-parity.json`; the serializer
  manifest now also checks `output_json`. The engine limits that apply are
  listed in the `convert` docs.
- **YAML reader follows PyYAML on three points (W0 reader, found by the W2
  lanes).** A tab outside quoted scalars, block-scalar content and comments
  is refused, with PyYAML's message ("found character '\t' that cannot
  start any token", or its block-scalar header messages), where YAML 1.2
  read it as separation. A block scalar running to the end of a text that
  ends without a line break (every block scalar ending an FHR header) has
  no final line break. The YAML 1.1 float pattern is PyYAML 6.0.4's
  `\.[0-9][0-9_]*`, so `._`, `._1` and `._e+1` are strings. All C-SOURCE,
  C-FROZEN (v0.6.0), C-FHT and reader-policy outcomes are unchanged; the
  combine and convert lanes have no known reader divergences left. Still
  stricter than PyYAML (refused, never misread): a quoted scalar's
  continuation line indented no deeper than its block (or starting with a
  tab), and a block-scalar line indented less than an explicit indentation
  indicator asks for.
- **Combine and checksum stamp/restamp (W2, Tools#214, inventory row 5).**
  New `Engine::read_metadata`, `combine_value`, `combine_bytes`,
  `restamp_bytes` and `combine_path` (exported to C and Python by the ABI 0.3
  entry above).
  They port the reference `bioheaders combine`: read the metadata, check the
  family against the container (R17), strip the sequence, keep a GFF3
  `##gff-version` line first (G1), stamp the placeholder checksum, compute
  SHA-512/256 with the `verify` stream, stamp the result and validate the
  written header by reading it back. Output is plain; gzip/BGZF input is
  decoded. `combine_path` streams the sequence twice and fails if the
  second read differs from the first (see "Combine hashes once"). Parity:
  all 1057 reference results, 403 outputs byte for byte and 654 errors
  (Tools-Python `d104742`, PyYAML 6.0.4), in
  `tests/corpus/combine-parity.json`.
- **Serializers (W2, row 6 part).** New `serialize::yaml` and
  `serialize::header`: a port of PyYAML 6.0.4's emitter as the reference's
  `_Dumper`/`_FastaDumper` drive it (R12 quoting, YAML-only line breaks,
  R11 `\x3E`/`\x40`, width-80 folding). Decimals are written as the
  reference holds them, as binary64 with Python `repr` (the nearest of the
  shortest round-tripping strings, as CPython picks). 1156 adversarial
  records match in `tests/corpus/serializer-parity.json`. Values only one
  side reads (integers over 4,300 digits, lone surrogates) and the
  `serialize::MAX_DEPTH` nesting bound are listed in the `serialize` docs.

- **Microdata reader/writer and metadata export (Tools#244 slices 1 and 2;
  #250, #255, #258).** Rust API only: no ABI, PyO3 or dependency change.
  New `microdata` module, a bounded port of the reference
  `bioheaders/_microdata.py` (Tools-Python `d104742`) for the accepted
  FAIR-bioHeaders microdata dialect: typed reading into exact values (no
  binary64 rounding), contract selection from the record's own `schema`
  against caller-supplied roots (nothing fetched; unknown or repeated
  selections fail closed), `itemref` and extension-field refusal,
  the reference limits, and `write_scope`/`check_representable`, which refuse
  any record that would not read back identically. Character references
  decode as CPython's `html.unescape` does, from a generated HTML5 table
  (`html_entities.rs`, CPython 3.13.16 data under the PSF License; see
  "Licence files" below); an 11,953-vector
  differential corpus checks it. FHT itemtypes are refused by reader and
  writer alike until their dedicated port lands. New `export` module:
  `Engine::microdata_export` returns a metadata document (YAML or JSON) that
  never carries an invented checksum, and `Engine::microdata_embed` writes a
  file-bound header only from the supplied sequence bytes, through `combine`.
  Both refuse value changes (exact decimals and integers are compared before
  and after emitting) and a caller-selected contract root that differs from
  the validator the record selects.
- **Python 3.9.** The engine distribution keeps `requires-python >=3.9` and
  `cp39-abi3` wheels. The retained in-repo toolkit copy now requires Python
  3.10 (#254, mirroring Tools-Python#22), so installed acceptance in
  `engine-wheels.yml` keeps its Python 3.9 legs, adds Python 3.10 on all five
  native hosts alongside the latest Python, and still tests Python 3.9 on
  AlmaLinux 8 at the glibc floor. Raising the engine floor to 3.10 is an
  open maintainer decision for a later release.
- **Licence files: the PSF License ships with the engine.** Every wheel
  (`.dist-info/licenses/`) and the sdist (top level) now carry
  `CPYTHON-3.13.16-LICENSE.txt`, the licence of the CPython data in
  `html_entities.rs`, next to `LICENSE` and the notices, whether or not the
  table is linked into the native module. `engine_release.py check-dist`
  requires it; `--recovery` still accepts releases cut before 0.3.0 without
  it, but not a release that carries it in only some files.
- **Release tooling.** `engine_release.py preflight` (and so `release.yml`)
  refuses a tag while `TOOLKIT_ABI_TRANSITION` is set in
  `engine-python.yml`, and the runbook gains "Changing the ABI". The
  scheduled fuzz job runs the new `writers` target.
- **Upgrading: the toolkit pin moves together with the engine.** A toolkit
  that pins `REQUIRED_ABI = "0.2"` refuses this engine in
  `BIOHEADERS_ENGINE=rust` mode. Tools-Python main already requires ABI 0.3
  (its #21) with `.github/engine-pin.json` on a Tools `main` commit; after
  this release it moves that pin to the `core-v0.3.0` tag commit, with
  version 0.3.0.

## 0.2.0

Second engine release (Project 14 W1, Tools#214). It brings the strip and
parent-link exports to the C ABI and Python, and corrects parent-link
verification to match the reference. The C ABI is now version **0.2**, which
is additive over 0.1. Development ABIs match exactly, so a toolkit has to move
to ABI 0.2 at the same time (see "Upgrading" below). This is also the first
release whose wheels and sdist carry complete third-party notices: the 26
crates without a licence file get their texts from
`THIRD-PARTY-LICENSES-SUPPLEMENT.json` (Tools#237).

- **Parent links (C3), corrected to match the reference** (Tools#214, findings
  P2 and P3 on #229). A parent counts as compared only when its digest could
  be recomputed. A same-type parent without a digest now leaves the claim
  `NotChecked` (`NoReadableParentOfType`) instead of failing it. A parent that
  a failing claim compared, and that no claim matched, now gets the new
  disposition `ComparedNoMatch` instead of `NotRecorded`. A parent that
  selection reads as FHR only through the V5 fallback (no FAIR-bioHeaders
  schema URL) is untyped for comparison, as in the reference. A parent whose
  `schema` parses as a FAIR-bioHeaders URL that names a release the engine
  doesn't bundle (V4 unsupported, for example `…/fhr/v9.9.9` or a
  `refs/tags/…` raw URL) is typed by that URL, again as in the reference.
- **Recorded divergence, the legacy `/fhr.json` rule.** The reference types
  any other URL ending in `/fhr.json` (old FHR 1.x locations, such as a
  `FFRGS-Specification` raw URL) as FHR; the engine does not (ratification
  7263775462; the rule retires at #215). What users see for such a parent: if
  its digest doesn't match a claim, the claim is now `not-run`
  (`NoSuppliedParentOfType`; `fail` only under `require_all`) where the
  reference says `not matched` (exit 3). A digest match still passes, as
  before.
- **Parent-link API reshaped to the ratified form** (#214 comment
  7263775462). This breaks Rust API callers (the C ABI and PyO3 exports are
  described below). Verdicts name parents by 0-based call-order index.
  `ParentLinkReport.parents` is now `Vec<ParentRow>` (label, disposition and
  the parent's own `Verify` report). `diagnostic_parents` maps each diagnostic
  to its parent. `ParentInput` and `ParentLinkOptions` take containers.
- **Diagnostic message text is escaped and bounded.** Labels, claim
  `headerType` and `relationship`, and a parent's first-error message are
  escaped in message text (`escape_label`). That covers every Unicode control,
  format and surrogate character (Cc, Cf and Cs, the reference
  `escape_controls` set), plus U+2028 and U+2029, newline and tab, written
  `\xHH`, `\uHHHH` or `\UHHHHHHHH`. A **backslash is written `\\`**, so
  escaped text can't be confused with a literal backslash sequence. Each
  shown text is cut after 128 characters with a "(N more characters)"
  marker. A message lists at most 8 parents, then "and N more". Structured
  fields (`ParentRow.label`, the `compared`/`parents`/`unreadable` indices)
  keep everything.
- New limit kinds `parent_link_parents` and `parent_link_label_bytes` (4096
  each). Going over either is `InvalidArgument`. They are appended to
  `LimitKind::ALL`, so `provenance.limits_applied` lists two more entries.
  The C ABI exports them as `FH_LIMIT_PARENT_LINK_PARENTS` (8) and
  `FH_LIMIT_PARENT_LINK_LABEL_BYTES` (9); see the parent-link export below.
- **C ABI 0.2 (additive): the strip export** (Tools#214, W1 slice B). Adds
  `fh_engine_strip_bytes` (all-or-nothing, in memory) and
  `fh_engine_strip_file` (streaming, path to path, plain output,
  all-or-nothing through a temporary file beside the output; an output that
  is the input itself and a directory input are refused). A symbolic-link
  output, even a dangling one, is followed and its target written. The output
  keeps its permissions but not its owner. Other hard links to it keep the
  old content, and writing needs write access to the output's directory.
  Written in place, so not all-or-nothing: non-regular outputs (devices; a
  FIFO blocks until it has a reader) and an existing output whose directory
  is not writable. A non-regular output is opened through the path as
  given, without resolving links, so `/dev/stdout`, `/dev/fd/N` and
  `/proc/self/fd/N` work when they point at pipes. Then come the
  `fh_strip` result (`fh_strip_status`, `_payload`, `_count`, `_diag_text`,
  `_diag_int`, `_free`) and the `FH_STRIP_*` constants. A framing rejection
  is a verdict (`FH_OK`, `FH_STRIP_REJECTED`, one diagnostic); a metadata
  container is `FH_E_INVALID_ARGUMENT`. Every 0.1 symbol is unchanged, but
  `fh_abi_minor()` is now 2, and development ABIs match exactly.
- **C ABI 0.2: the parent-link export** (Tools#214, W1 slice C), in the
  ratified shape (comment 7263775462). The `fh_parent_set` builder copies
  labels and borrows data until the call returns.
  `fh_engine_verify_parent_links` and the `fh_parentlinks_*` accessors give
  claims with parent indices, parent rows with labels, dispositions, the
  unchecked reason (`fh_parentlinks_parent_unchecked`, an addition to the
  ratified list) and each parent's own `fh_result`. They also give
  diagnostics with `FH_DIAG_PARENT_INDEX`, notices and a JSON view.
  `FH_LIMIT_PARENT_LINK_PARENTS` and `FH_LIMIT_PARENT_LINK_LABEL_BYTES` are
  limit kinds 8 and 9, which `fh_options_set_limit` and
  `fh_options_raise_limit` now accept. `fh_diag_int` accepts `FH_DIAG_PARENT_INDEX` (-1 on
  ordinary results). `fh_result_free` is a no-op on results borrowed from an
  `fh_parentlinks`.
- **Python: `Engine.verify_parent_links(target, parents, *, require_all,
  target_container)`** returns a `ParentLinkReport` (`ParentClaim`,
  `ParentRow`). This deviates in shape from the ratification's sketch, which
  had a plain dict with `parents[j]["report"]`. The fields are the same but
  arrive as frozen dataclasses and tuples, with index tuples in
  `ParentClaim.parents`. `bytes` data is used without a copy. Any other
  C-contiguous buffer (bytearray, memoryview of any shape, mmap,
  array.array) is copied once; a non-contiguous buffer raises `ValueError`.
  The call runs detached. An incomplete claim's missing `header_type` or
  `checksum` is `None`, matching the C ABI's `FH_E_RANGE`.
- **Python: `Engine.strip(source, *, container="auto", output=None)`**
  returns a `StripResult`. Output paths are all-or-nothing for every source
  kind. Paths stream in Rust without the GIL. File objects stream through
  Python, holding the GIL. `ABI_VERSION` is `"0.2"`.
- **Engine: `Engine::strip_path(container, input, output)`**, the
  all-or-nothing path-to-path strip that both bindings use.
- **Upgrading: the toolkit pin moves together with the engine.**
  Development ABIs match exactly (decision 14), so a toolkit that pins `REQUIRED_ABI = "0.1"`
  (Tools-Python `bioheaders/_engine.py`) refuses an ABI 0.2 engine in
  `BIOHEADERS_ENGINE=rust` mode. Upgrade the engine wheel and move the
  toolkit's pin in the same step. The `engine-python.yml` step that rewrites
  the in-repo toolkit copy's pin for CI runs is interim: it goes away once
  Tools-Python moves its own pin to 0.2.
- **Release tooling.** `engine_release.py` gains a `notices` mode (supplement
  coverage check, also run by the `notices` CI job with `--previous`) and
  `check-dist --recovery`, which `release.yml`'s recovery path uses so an
  older release's assets can still be re-uploaded (Tools#235, #237).

## 0.1.0

First release of the Rust engine and of the `fair-bioheaders-tools` Python
distribution (Project 14 Phase 1).

- Read, validate and verify for FASTA, GFA, FHP-FASTA and FHGFF3 files and
  YAML/JSON metadata: header framing, exact SHA-512/256 checksum coverage,
  portable YAML/JSON with exact numbers, strict gzip/BGZF input, record-aware
  schema selection over digest-pinned bundles and JSON Schema 2020-12
  validation (specs/006).
- Rust API for parent-link verification (C3 `derivedFrom` identity, Tools#214)
  and the byte-preserving strip writer. The C ABI is version **0.1**; the
  parent-link export (ABI 0.2) is not part of this release.
- Python wheels (`cp39-abi3`, CPython 3.9+) for `manylinux_2_28` x86_64 and
  aarch64, `musllinux_1_2` x86_64 and aarch64, macOS arm64 (11.0+) and x86_64
  (10.12+) and Windows x86_64, plus an sdist (Rust 1.85 or later). Each wheel
  ships `LICENSE`, third-party notices and a CycloneDX SBOM; the release adds
  `SHA256SUMS`, a source SBOM and build-provenance attestations.
