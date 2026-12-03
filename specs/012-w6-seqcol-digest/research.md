# Research: W6 slice A — SeqCol digests

## R1. How the reference reads a FASTA (gtars 0.12.0)

`refget.utils.fasta_to_seqcol_dict` calls `gtars.refget.digest_fasta`, which is `gtars_refget::fasta::digest_fasta` → `parse_fasta_file(path, DIGEST_ONLY)` (gtars 0.12.0 sdist, sha256 `b4b6f46a…`, `gtars-refget/src/fasta.rs`):

- The file is opened with `gtars_core::utils::get_dynamic_reader`: gzip is detected by its magic bytes (never the file name) and decoded with flate2's `MultiGzDecoder`, so BGZF and concatenated members are read whole.
- Lines are read with `BufRead::read_line` into a `String`: lines end at LF only, and any byte sequence that is not UTF-8 fails the whole call (`stream did not contain valid UTF-8`).
- A line starting with `>` ends the previous record and starts one. The name is `parse_fasta_header(&line[1..])`: `trim()`, then `split_once(char::is_whitespace)`, the part before. So the name is the first run of non-whitespace characters, possibly empty; the description is not used.
- Lines before the first record are ignored (this is what skips an FHR header in the reference, and also what silently loses a first record behind a byte order mark).
- Every other line of a record is sequence: `line.trim_end()`, `to_ascii_uppercase()`, hashed; the length is `trimmed.len()` in bytes. Leading and inner whitespace, `;` lines, digits, `*`, `-`, `.`, control characters and a CR before the line end (a CR-only file is one line) are all sequence bytes. Blank lines add nothing.
- Whitespace is Unicode `White_Space` (`char::is_whitespace`: U+0009–U+000D, U+0020, U+0085, U+00A0, U+1680, U+2000–U+200A, U+2028, U+2029, U+202F, U+205F, U+3000); U+001C–U+001F are not whitespace.
- Empty records give length 0 and the digest of the empty string; repeated names are kept.

The engine reproduces this with the same Rust primitives (`char::is_whitespace`, `make_ascii_uppercase`) in a streaming state machine, without holding a line: whitespace inside a sequence line is held only until the next other character on that line, and a header line's name is collected while the description is skipped.

## R2. How the reference digests (refget 0.14.0)

- `sha512t24u`: SHA-512, first 24 bytes, base64url (32 characters, no padding needed).
- `canonical_str`: `json.dumps(item, separators=(",", ":"), ensure_ascii=False, allow_nan=False, sort_keys=True).encode()`. For arrays of strings and integers, this is RFC 8785: `"` and `\` escaped, U+0000–U+001F as `\b \t \n \f \r` or lowercase `\u00xx`, everything else (DEL, non-ASCII, U+2028) as UTF-8. The engine writes this directly (`seqcol::canonical_strings`, `canonical_integers`).
- `seqcol_dict_to_level1_dict` digests every attribute; `level1_dict_to_seqcol_digest` keeps the inherent attributes (`names`, `sequences`) and digests their canonical object. `lengths` has a level-1 digest but is not in level 0.
- `sequences` values are `SQ.` + gtars's per-record sha512t24u.

## R3. The GA4GH SeqCol specification and normalisation choices

- The specification defines the digest algorithm (level-2 arrays → level-1 digests of RFC 8785 canonical JSON → level-0 over inherent attributes, sha512t24u) and the schema (`names`, `lengths`, `sequences` required; `names` and `sequences` inherent). It does not define how a FASTA is parsed: that is the implementation's. Refget sequences v2 uppercases the sequence before digesting.
- The ruling notes that "GA4GH SeqCol v1.0.0" was a label from the MP-2 comments that was never checked against a normative document. This slice cites the algorithm as implemented by refget 0.14.0, the ruling's pin, and the GA4GH specification for the digest structure only.
- Choices, all following gtars rather than the toolkit's FASTA rules:
  1. `;` lines inside a record are sequence bytes (the toolkit's vitalStats treats them as comments). FHR files keep ordinary comments in the leading block, where both readers skip them.
  2. Non-IUPAC bytes are not refused; sequences are not validated.
  3. Only ASCII letters are uppercased.
  4. CR-only line ends are not line ends.
- Choices where the engine is stricter (pinned divergences): FHR framing (R7 byte order mark, R10 late `;~` line) is refused by the strip stage, as everywhere else in the engine; non-UTF-8 bytes inside the FHR header block are not read (the strip stage removes the block unread), where the reference refuses them; NUL padding after the last gzip member is accepted (R1), where gtars fails; gzip errors carry the engine's R1 message.

### Line endings of CR alone

gtars ends lines at LF only; FHR framing (the strip stage) ends them at LF, CRLF and a CR alone. The two disagree only when a CR is not followed by LF:

- **A CR-terminated header line** (a classic Mac file, or a mixed one such as the corpora's `fasta-mixed-endings` and `fasta-cr` vectors): the strip stage removes the header line; gtars reads it, and everything up to the next LF, as a line before the first record and ignores it, so on the whole file it usually finds fewer records. The engine gives the reference's result on the file without its header (the `cr-only-header` class, 23 entries, each checked against the reference's result on that payload).
- **A lone CR before a `;~` line that ends in LF** (`\r;~x\n>a\nAC\n`): FHR framing sees an empty line and a header line, which it removes; what remains, `\r>a\nAC\n`, is one line `\r>a` and a line `AC` to gtars, so the engine digests 0 records where the reference, reading `\r;~x` as one ignored line, digests 1.
- **A `;~` after a lone CR inside a record** (`>a\rAC\r;~x\r`): FHR framing sees a late header line and the engine refuses it (R10); gtars reads one header line.

So that none of this is silent, the engine adds the warning `LONE_CR` to `SeqCol::warnings` whenever what follows the header has a CR not followed by LF (refusing such files would refuse FASTA the reference digests). The parity lane checks, for every entry, that the warning is there exactly when the payload has such a CR.

### Error precedence

The strip stage frames the whole input even after the digester has found bytes that are not UTF-8, so a framing error (R1, R7, R10) wins wherever it is, and bytes that are not UTF-8 are reported only for an input whose framing is clean. Without this, which error won depended on how the input was read (the strip stage frames each read before passing its payload on). `error_precedence_and_lone_cr` checks both orders for plain, gzip and BGZF input read whole and in chunks of 1, 2 and 7 bytes; the `seqcol` fuzz target (`fuzz/fuzz_targets/seqcol.rs`) checks that any input read in chunks gives the same collection, warnings or error as read whole.

## R4. `verify_reference.py`

The spec FHGM `development/examples/s6k/verify_reference.py` pins the D. ananassae archive by sha256 `04ef43ac…`; the NCBI file `GCA_000005115.1_dana_caf1_genomic.fna.gz` used here has exactly that sha256. Its own reader and digest code give `JpZUOWCdrUxBuclH0rbvPszL9b8HpHZj` on that file (13,749 sequences) and `xbRRdgZ5pbSmZ_l1QFtR7nXSQD4CXTbo` on `GCF_001277935.1`, equal to the reference chain. It differs from gtars on edge cases (it strips leading whitespace from sequence lines, uses Python's `str.split`/`str.strip` whitespace, and reads text as ASCII), which is why the ruling pins refget + gtars instead.

## R5. The four ruling vectors

Fetched from NCBI (`genomes/all/…/<assembly>_genomic.fna.gz`), each md5-checked against the assembly's `md5checksums.txt`; two md5s are quoted in the ruling (`9a26a8ac…`, `a61689bd…`) and match. The reference chain gives the ruling's digests for all four, so rows 2 and 3 are no longer single-sourced. The manifest's `ruling` section records accession, file, md5, sha256, count, level-0 and level-1 digests, and the level-2 arrays for the three small assemblies.

## R6. Dependencies

`sha2` (SHA-512) and `data-encoding` (`BASE64URL_NOPAD`) are already engine dependencies; `flate2` is already a dev-dependency for the test's gzip/BGZF inputs. No new crate, so `cargo deny` and the notices are unchanged.
