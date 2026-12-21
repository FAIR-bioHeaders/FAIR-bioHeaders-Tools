# FHGM report evidence (Tools #326)

David authorised using the recommended interpretation for this implementation.
The historical Python-compatible report remains available. This decision concerns
the new evidence report and the owning development suite.

* D4 distinguishes the combined checker outcome from the selected model verdict.
  A failed base selection, base check or checksum rejects B1. The selected model
  is not-run (JS not-checked). K1 checks the overlay only after B1 succeeds.
* A bad predecessor rejects its own rule. Keep the selected carrier's evidence,
  name the blocking rule and reason, and leave K6 and the full model not-run.
  Do not invent an unresolved pointer for unavailable history.
* After K1, evaluate independent predicates. K2 checks record shape. K3 needs
  usable model IDs, K4 needs target IDs and a trustworthy inventory, and K5
  checks references against the file link, including a missing reference.
  Report the first rejection in rule order and retain each independent rule's
  evidence. Missing inputs cannot earn passes. K6 needs all local and supplied
  snapshots to pass. Report no claims separately from all claims resolved.
* A selected model rule rejection is a model rejection. Engine, allocation and
  parsing errors that prevent a report remain errors.

## Proposed K4 input contract (reserved, not enabled)

Use exactly one of the following alternatives beside enabled and contract.
An omitted feature source uses only the decompressed carrier. Reject unknown
keys at every level, multiple sources, nulls, sparse arrays and wrong types
before evaluation. Do not merge external facts with local rows.

- `features: string | Uint8Array` supplies decompressed GFF3 text or bytes.
- `features: Row[]` supplies row facts. Row has required string id and type,
  optional positive safe integer line, and optional parent (absent, nested or
  indeterminate, default absent). Decode the encoded ID once. Preserve duplicate
  rows. Never decode a model's featureId.
- `features: {rows: Row[], problems: string[], featureRows?: number}` supplies
  the JS index. A count must be a non-negative safe integer at least rows.length.
  A reported problem, indeterminate root status or uncharacterised empty array
  cannot earn a pass. A complete empty inventory rejects an asserted target.
- `geneIds: string[]` asserts the complete decoded root-gene inventory.
  Preserve multiplicity and literal percent signs. An empty list asserts no genes.

Apply the source only to the selected snapshot. Retain file-local checks for
predecessors. Require bounded host and Wasm allocation, source provenance and
differential tests for duplicate, empty, malformed and encoded inputs before
enabling this interface. Until then reject both external keys explicitly.
