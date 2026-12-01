/* Header smoke test: compiles against fhcore.h and links libfhcore. */
#include "fhcore.h"
#include <stdio.h>
#include <string.h>

int main(void) {
    if (fh_abi_major() != 0) return 10;
    fh_engine *engine = NULL;
    fh_error *err = NULL;
    if (fh_engine_new(NULL, &engine, &err) != FH_OK) return 11;
    const char *text = "a: [";
    fh_result *result = NULL;
    if (fh_verify_bytes(engine, FH_OP_VALIDATE, FH_C_METADATA_YAML, (const uint8_t *)text, strlen(text), &result, &err) != FH_OK) return 12;
    if (fh_result_outcome(result) != FH_OUTCOME_INVALID) return 13;
    if (fh_result_diagnostic_count(result) == 0) return 14;
    const uint8_t *p = NULL;
    size_t n = 0;
    if (fh_diag_text(result, 0, FH_DIAG_CODE, &p, &n) != FH_OK || n == 0 || p[n] != 0) return 15;
    printf("%.*s\n", (int)n, (const char *)p);
    fh_result_free(result);
    /* ABI 0.2: strip a header through the C header's declarations. */
    const char *fasta = ";~a: 1\n>s\nACGT\n";
    fh_strip *stripped = NULL;
    if (fh_engine_strip_bytes(engine, FH_C_FASTA, (const uint8_t *)fasta, strlen(fasta), &stripped, &err) != FH_OK) return 16;
    if (fh_strip_status(stripped) != FH_STRIP_STRIPPED) return 17;
    uint64_t lines = 0;
    if (fh_strip_count(stripped, FH_STRIP_HEADER_LINES, &lines) != FH_OK || lines != 1) return 18;
    if (fh_strip_payload(stripped, &p, &n) != FH_OK || n != 8 || memcmp(p, ">s\nACGT\n", 8) != 0) return 19;
    fh_strip_free(stripped);
    fh_strip_free(NULL);
    /* ABI 0.2: parent links through the builder; the result outlives it. */
    fh_parent_set *set = NULL;
    size_t index = 99;
    if (fh_parent_set_new(&set) != FH_OK) return 20;
    if (fh_parent_set_add(set, (const uint8_t *)"p.fa", 4, FH_C_AUTO, (const uint8_t *)fasta, strlen(fasta), &index) != FH_OK || index != 0) return 21;
    fh_parentlinks *links = NULL;
    if (fh_engine_verify_parent_links(engine, FH_C_FASTA, (const uint8_t *)fasta, strlen(fasta), set, FH_PL_REQUIRE_ALL, &links, &err) != FH_OK) return 22;
    fh_parent_set_free(set);
    if (fh_parentlinks_status(links) != FH_PL_NOT_RUN) return 23;
    if (fh_parentlinks_parent_count(links) != 1) return 24;
    int32_t disposition = -1;
    if (fh_parentlinks_parent(links, 0, &disposition) != FH_OK || disposition != FH_PARENT_UNCHECKED) return 25;
    if (fh_parentlinks_parent_label(links, 0, &p, &n) != FH_OK || n != 4) return 26;
    const fh_result *target = NULL;
    if (fh_parentlinks_target(links, &target) != FH_OK || fh_result_outcome(target) < 0) return 27;
    fh_parentlinks_free(links);
    fh_parentlinks_free(NULL);
    /* ABI 0.3: convert, combine and vitalStats. */
    const char *yaml = "schema: https://w3id.org/fair-bioheaders/fhr/v0.6.0\n";
    fh_written *written = NULL;
    if (fh_engine_convert_bytes(engine, FH_C_METADATA_YAML, (const uint8_t *)yaml, strlen(yaml), FH_C_METADATA_JSON, &written, &err) != FH_OK) return 28;
    if (fh_written_status(written) != FH_WRITTEN_REJECTED) return 29;
    if (fh_written_diagnostic_count(written) != 1) return 30;
    if (fh_written_output(written, &p, &n) != FH_E_RANGE) return 31;
    fh_written_free(written);
    if (fh_engine_combine_bytes(engine, FH_C_METADATA_YAML, (const uint8_t *)yaml, strlen(yaml), FH_C_FASTA, (const uint8_t *)fasta, strlen(fasta), &written, &err) != FH_OK) return 32;
    if (fh_written_status(written) != FH_WRITTEN_REJECTED) return 33;
    fh_written_free(written);
    fh_written_free(NULL);
    fh_stats *stats = NULL;
    if (fh_engine_vital_stats_bytes(engine, (const uint8_t *)fasta, strlen(fasta), &stats, &err) != FH_OK) return 34;
    uint64_t value = 0;
    if (fh_stats_status(stats) != FH_STATS_COMPUTED) return 35;
    if (fh_stats_value(stats, FH_STATS_TOTAL_BASE_PAIRS, &value) != FH_OK || value != 4) return 36;
    if (fh_stats_value(stats, FH_STATS_GC_HUNDREDTHS, &value) != FH_OK || value != 5000) return 37;
    fh_stats_free(stats);
    fh_stats_free(NULL);
    fh_engine_free(engine);
    fh_engine_free(NULL);
    return 0;
}
