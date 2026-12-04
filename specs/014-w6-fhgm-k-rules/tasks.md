# Tasks: W6 slice C (part 1)

- [x] T001 Claim and proposed split on #214 (7366627353).
- [x] T002 Read `fhgm.py`, `schema_validator.py`, the registry rows, the four `fhgm_*` suites and the owning runner (research R1, R2).
- [x] T003 Generator and manifest (1,657 calls after review round 1; reproducible).
- [x] T004 Bundle the pinned bytes and registry; `tests/fhgm_registry.rs`.
- [x] T005 `schema.rs`: raw `jsonschema` messages, `minProperties`, FHGM ordering, `json_path` quoting.
- [x] T006 `fhgm.rs`: selection, gate, report, B1, K1, K2, RFC 3986 `uri`.
- [x] T007 `tests/fhgm_parity.rs` with pinned counts, typed divergences and a tamper guard.
- [x] T008 CHANGELOG; fmt, clippy, workspace tests, MSRV 1.85; generator isort, black and ruff.
- [x] T009 PR #270, CI green; independent review (Claude Sonnet 5.5: approve with fixes).
- [x] T009a Review round 1: `json_path` final line feed; accession, nested-key and U+FEFF-value divergences pinned; tamper guard over K1/K2 evidence, label and warnings; registry test asserts under CI; spec notes.
- [x] T010 Part 2: `unicode-normalization` added (deny, MSRV 1.85, notices regenerated); K3, K4 and K5 ported; unported count 729 → 503.
- [x] T011 Part 2 PR #275, CI green; independent review (Claude Sonnet 5.5).
- [x] T011a Review round: lone-surrogate divergence; K6 evidence guarded; exact count asserted. A `=0.1.23` pin was tried and reverted by Adam's decision (follow current Unicode); `NewerUnicode` restored with 12 tightly checked pins (3 NFD pairs, 3 combining-class reorderings).
- [x] T012 Part 3: K6, predecessors in the reference's order, full comparison (unported 503 → 0); pass-safety test; tightened accession pin.
- [x] T013 Part 3 PR #278, CI green; independent review (Claude Sonnet 5.5).
- [x] T013a Review round: 26 predecessor-position divergences pinned with strict checks; named extra passes; U+FEFF carrier outcome pinned in full; YAMLError looseness documented.
