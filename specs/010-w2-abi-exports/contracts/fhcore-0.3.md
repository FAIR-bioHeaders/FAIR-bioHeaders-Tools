# Contract: fhcore.h ABI 0.3 (additive over 0.2)

Every 0.2 symbol, constant and behaviour is unchanged. `fh_abi_minor()` returns 3. The conventions are 0.2's: opaque handles, pointer plus `size_t` length (paths as OS bytes), borrowed outputs with an uncounted trailing NUL, NULL-tolerant frees, `fh_rc` plus `fh_error**`, a verdict is `FH_OK` with a result.

## Combine and convert: `fh_written`

```c
#define FH_WRITTEN_OK 0
#define FH_WRITTEN_REJECTED 1
#define FH_WRITTEN_HEADER_TYPE 0   /* text fields */
#define FH_WRITTEN_CHECKSUM 1      /* combine only */

typedef struct fh_written fh_written;

/* Combine in memory (Engine::combine_bytes). meta_c: a metadata container or a
 * sequence container whose header is read; seq_c: FASTA, FHP-FASTA, GFA or
 * GFF3 (no AUTO). The sequence may be gzip/BGZF; the output is plain.
 * Restamping is this call with the same buffer and container twice. */
fh_rc fh_engine_combine_bytes(const fh_engine *e,
                              int32_t meta_c, const uint8_t *meta, size_t meta_n,
                              int32_t seq_c, const uint8_t *seq, size_t seq_n,
                              fh_written **out, fh_error **err);

/* Combine path to path (Engine::read_metadata_path + Engine::combine_path):
 * the metadata is read streaming, the sequence twice (SHA-512/256 once; the
 * second read is checked against a keyed digest of the first). All-or-nothing
 * through a temporary file beside the output, as fh_engine_strip_file.
 * FH_E_INVALID_ARGUMENT before anything is created: an output that is the
 * sequence or the metadata file (same path, hard or symbolic link), a
 * directory sequence, a bad container. FH_E_INVALID_ARGUMENT after reading,
 * output untouched: the sequence changed between the reads. */
fh_rc fh_engine_combine_file(const fh_engine *e,
                             int32_t meta_c, const uint8_t *meta_path, size_t meta_n,
                             int32_t seq_c, const uint8_t *seq_path, size_t seq_n,
                             const uint8_t *out_path, size_t out_n,
                             fh_written **out, fh_error **err);

/* Convert in memory (Engine::convert_bytes): from_c any container but AUTO,
 * to_c one of METADATA_YAML, METADATA_JSON, FASTA, FHP_FASTA, GFA, GFF3. */
fh_rc fh_engine_convert_bytes(const fh_engine *e,
                              int32_t from_c, const uint8_t *data, size_t n,
                              int32_t to_c,
                              fh_written **out, fh_error **err);

int32_t fh_written_status(const fh_written *r);                               /* -1 bad handle */
fh_rc fh_written_output(const fh_written *r, const uint8_t **p, size_t *n);   /* FH_E_RANGE: rejected or written to a file */
fh_rc fh_written_text(const fh_written *r, int32_t field, const uint8_t **p, size_t *n); /* FH_E_RANGE: rejected, or checksum of a convert */
fh_rc fh_written_output_bytes(const fh_written *r, uint64_t *v);               /* bytes written (0 when rejected) */
size_t fh_written_diagnostic_count(const fh_written *r);                      /* warnings, or the one rejection */
fh_rc fh_written_diag_text(const fh_written *r, size_t i, int32_t field, const uint8_t **p, size_t *n);
fh_rc fh_written_diag_int(const fh_written *r, size_t i, int32_t field, int64_t *v);
void  fh_written_free(fh_written *r);
```

## vitalStats: `fh_stats`

```c
#define FH_STATS_COMPUTED 0
#define FH_STATS_REJECTED 1       /* framing: one diagnostic */
#define FH_STATS_NO_STATS 2       /* data: the reference's message, no code */

#define FH_STATS_TOTAL_BASE_PAIRS 0
#define FH_STATS_NUMBER_CONTIGS 1
#define FH_STATS_NUMBER_SCAFFOLDS 2
#define FH_STATS_N50 3            /* contig statistics 3..6 absent when every base is N */
#define FH_STATS_L50 4
#define FH_STATS_N90 5
#define FH_STATS_L90 6
#define FH_STATS_SCAFFOLD_N50 7
#define FH_STATS_SCAFFOLD_L50 8
#define FH_STATS_SCAFFOLD_N90 9
#define FH_STATS_SCAFFOLD_L90 10
#define FH_STATS_GC_HUNDREDTHS 11 /* gcContent * 100, half up; absent without A/C/G/T/U */

typedef struct fh_stats fh_stats;

fh_rc fh_engine_vital_stats_bytes(const fh_engine *e, const uint8_t *data, size_t n,
                                  fh_stats **out, fh_error **err);
fh_rc fh_engine_vital_stats_file(const fh_engine *e, const uint8_t *path, size_t n,
                                 fh_stats **out, fh_error **err);
int32_t fh_stats_status(const fh_stats *r);                               /* -1 bad handle */
fh_rc fh_stats_value(const fh_stats *r, int32_t field, uint64_t *v);      /* FH_E_RANGE: absent or not computed */
size_t fh_stats_warning_count(const fh_stats *r);
fh_rc fh_stats_warning_at(const fh_stats *r, size_t i, const uint8_t **p, size_t *n);
fh_rc fh_stats_message(const fh_stats *r, const uint8_t **p, size_t *n);  /* FH_STATS_NO_STATS only */
fh_rc fh_stats_diag_text(const fh_stats *r, int32_t field, const uint8_t **p, size_t *n); /* FH_STATS_REJECTED only */
fh_rc fh_stats_diag_int(const fh_stats *r, int32_t field, int64_t *v);
void  fh_stats_free(fh_stats *r);
```

## PyO3 (`fair_bioheaders_tools`)

- `Engine.combine(metadata, sequence, *, metadata_container, container, output=None) -> CombineResult`: buffers or paths; `output` a path (path inputs: `fh_engine_combine_file`'s rules; buffer inputs: the result is written by the strip shim's `_replace` rules) or a writable binary file object (path inputs: streamed after pass 1 has validated the header).
- `Engine.convert(source, *, from_container, to) -> ConvertResult`: a buffer.
- `Engine.vital_stats(source) -> VitalStatsResult`: a buffer, a path or a readable binary file object.
- `CombineResult(status, output, checksum, header_type, output_bytes, warnings, diagnostic)`, `ConvertResult(status, output, header_type, warnings, diagnostic)`, `VitalStatsResult(status, values, total_base_pairs, number_contigs, number_scaffolds, contig_nx, scaffold_nx, gc_hundredths, warnings, message, diagnostic)`, where `values` is the reference's `vitalStats` dict (`gcContent` a float).
