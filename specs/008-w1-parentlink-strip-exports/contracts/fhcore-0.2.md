# Contract: fhcore.h ABI 0.2 (additive over 0.1)

Every 0.1 symbol, constant and behaviour is unchanged, with one exception: `fh_diag_int` with `FH_DIAG_PARENT_INDEX` returns `FH_OK` and -1 on an `fh_result` diagnostic, where 0.1 returned `FH_E_INVALID_ARGUMENT` for an unknown field. `fh_abi_minor()` returns 2. The conventions are the same: opaque handles, pointer plus `size_t` length, borrowed outputs, NULL-tolerant frees, `fh_rc` plus `fh_error**`, and JSON as a derived view only.

## Limits (both slices)

```c
#define FH_LIMIT_PARENT_LINK_PARENTS 8      /* default 4096 */
#define FH_LIMIT_PARENT_LINK_LABEL_BYTES 9  /* default 4096 */
```

## Strip (slice B)

```c
#define FH_STRIP_STRIPPED 0
#define FH_STRIP_REJECTED 1
#define FH_STRIP_HEADER_LINES 0
#define FH_STRIP_HEADER_BYTES 1
#define FH_STRIP_PAYLOAD_BYTES 2
#define FH_STRIP_WRITTEN_BYTES 3

typedef struct fh_strip fh_strip;

/* Atomic: on rejection no payload. Input may be gzip/BGZF; output is plain. */
fh_rc fh_engine_strip_bytes(const fh_engine *e, int32_t c, const uint8_t *data, size_t n,
                            fh_strip **out, fh_error **err);
/* Streaming file to file (paths as OS bytes); output created/truncated, plain.
 * On rejection the bytes already written stay; FH_STRIP_WRITTEN_BYTES says how many. */
fh_rc fh_engine_strip_file(const fh_engine *e, int32_t c,
                           const uint8_t *in_path, size_t in_n,
                           const uint8_t *out_path, size_t out_n,
                           fh_strip **out, fh_error **err);
int32_t fh_strip_status(const fh_strip *r);                                  /* -1 bad handle */
fh_rc fh_strip_payload(const fh_strip *r, const uint8_t **p, size_t *n);     /* FH_E_RANGE: rejected or file */
fh_rc fh_strip_count(const fh_strip *r, int32_t field, uint64_t *v);         /* FH_E_RANGE: absent */
fh_rc fh_strip_diag_text(const fh_strip *r, int32_t field, const uint8_t **p, size_t *n); /* FH_DIAG_* text */
fh_rc fh_strip_diag_int(const fh_strip *r, int32_t field, int64_t *v);       /* FH_DIAG_* int */
void  fh_strip_free(fh_strip *r);
```

A metadata container is `FH_E_INVALID_ARGUMENT`. Unreadable input or an unwritable output is `FH_E_IO`.

## Parent links (slice C): the ratified shape (7263775462)

These are the ratified constants and functions, verbatim (`FH_PL_*`, `FH_CLAIM_*`, `FH_NC_*`, `FH_PARENT_*`, `FH_CLAIM_HEADER_TYPE`/`CHECKSUM`/`RELATIONSHIP`, `FH_PL_REQUIRE_ALL`, `FH_DIAG_PARENT_INDEX 5`, `fh_parent_set_*`, `fh_engine_verify_parent_links`, `fh_parentlinks_*`), plus one accessor the ratified list lacked:

```c
#define FH_PARENT_CODE 0
#define FH_PARENT_MESSAGE 1
/* First-error code/message of an FH_PARENT_UNCHECKED parent; FH_E_RANGE otherwise. */
fh_rc fh_parentlinks_parent_unchecked(const fh_parentlinks *r, size_t j, int32_t field,
                                      const uint8_t **p, size_t *n);
```

The ratification says the first-error code "is already on that parent's `ParentDisposition::Unchecked`" but gives no C accessor for it. Without one, C callers couldn't read the reason.

Semantics:

- `fh_parent_set_add` copies the label (validated as UTF-8 and against the label limit at call time) and **borrows** `data` until `fh_engine_verify_parent_links` returns. `index_out` (optional) receives the 0-based index.
- The parent-count limit is checked in `fh_engine_verify_parent_links`, because limits belong to the engine and not to the builder. Too many parents, or an over-long label, gives `FH_E_INVALID_ARGUMENT` and no result.
- `flags` other than `FH_PL_REQUIRE_ALL` give `FH_E_INVALID_ARGUMENT`.
- `fh_parentlinks_claim` writes `not_checked_reason = -1` unless the verdict is `FH_CLAIM_NOT_CHECKED`. `derived_from_index` is the claim's position in `derivedFrom`.
- `fh_parentlinks_claim_parent_*` lists the matching indices (pass), the compared indices (fail), the unreadable indices (no readable parent of type), and nothing otherwise.
- `fh_parentlinks_claim_text` gives `FH_E_RANGE` for a missing relationship, and for an incomplete claim's missing type or checksum.
- `fh_parentlinks_target` and `fh_parentlinks_parent_result` return `fh_result` handles owned by the parent-link result. Don't free them; they are valid until `fh_parentlinks_free`.
