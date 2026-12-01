# Research: W1 parent-link and strip exports

## R1. Reference C3 classification (Tools-Python `bioheaders/cli.py` at `702d7d9`)

`_parent(path)` returns `(computed, found_type, reason, metadata)`. `computed` is `None` exactly when header reading or checksum recomputation raised, and in that case `found_type` is also `None`. `_verify_links`:

- `matches` = parents with `computed is not None and computed == claim.checksum`, regardless of type.
- otherwise `same_type` = parents with `computed is not None and found == claim.headerType`, so a non-empty `same_type` is a mismatch. **This is the P2 point:** the engine can know a parent's type without a digest (selection succeeded, checksum didn't), so it must also require a digest.
- otherwise *not checked*, listing **every** undigestible parent (`p[1] is None`) or "no supplied file of that header type".
- per parent: a digest that no match used → "not a recorded parent" (the CLI text doesn't separate compared from uncompared; the engine's `ComparedNoMatch` is a refinement that the projection maps back to that text); no digest and not listed by a claim → "not checked (reason)".

**Decision:** FR-001/FR-002 as specified. **Recorded divergences kept from #229:** FHT/FHGFF3 parents are digestible in the engine; the `/fhr.json` legacy quirk isn't reproduced (ratification: it retires at #215).

## R2. Limits

**Decision:** `LimitKind::ParentLinkParents` and `LimitKind::ParentLinkLabelBytes` are appended to `LimitKind::ALL`, so existing C indices 0–7 are unchanged and the new ones are 8 and 9. Defaults are 4096. Raising them needs `raise_limit`, as for every other kind. **Alternative rejected:** fields on `ParentLinkOptions`, because the ratified C entry point has `flags` only, so C callers couldn't raise them. **Consequence:** `provenance.limits_applied` gains two entries in every report. The change is additive and recorded in the CHANGELOG.

## R3. Escaping set (condition 3)

The escaped characters are C0 (U+0000–U+001F), DEL (U+007F), C1 (U+0080–U+009F), the bidi controls U+061C, U+200E, U+200F, U+202A–U+202E and U+2066–U+2069, and the backslash itself (so the output is unambiguous). Each becomes `\xHH` (for values up to U+00FF) or `\u{HHHH}`. This matches the intent of the toolkit's `terminal_escape_test.py`. Only message text is escaped. `label` fields stay verbatim.

## R4. Strip verdict shape

A framing rejection is a verdict (`FH_OK`, status `FH_STRIP_REJECTED`) carrying one diagnostic. I/O and container errors are `fh_rc` errors. The result owns the payload. The file variant streams through `Engine::strip_reader` from a `File` to a `BufWriter<File>`, creating or truncating the output. A rejected file result reports `written_bytes`, and the partial output is left in place for the caller to remove, matching the engine contract (#231 module docs).

## R5. ABI version sequencing

B bumps to 0.2 and C adds more 0.2 symbols. Exact-match development ABIs (decision 14) allow this only while no `core-v*` tag sits between B and C, so the PR bodies say so. Tools-Python moves `REQUIRED_ABI` and the pin once, in D.

## R6. Parity evidence

- **B:** the `tests/strip_parity.rs` manifest (577 entries, #231) is replayed through the C ABI (a Rust integration test calling the extern functions) and through PyO3 (pytest reading the same manifest).
- **C:** the C-FHT C3 lane is replayed through the C ABI and PyO3, and each result is compared field by field with the Rust API.
- **A:** regression vectors are built in the test from the C-FHT corpus: a parent whose checksum line is removed (typed, no digest) and a tampered same-type parent. The expected outcome is derived from the reference rules in R1, and the derivation is cited in the test.
