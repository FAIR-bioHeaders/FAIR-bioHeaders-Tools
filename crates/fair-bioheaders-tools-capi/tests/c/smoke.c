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
    /* ABI 0.5: the reference reader's view of the parent (no header: unread). */
    int32_t view = -1, exact = -1;
    if (fh_parentlinks_parent_reference(links, 0, &view) != FH_OK || view != FH_PARENT_REFERENCE_UNREAD) return 57;
    if (fh_parentlinks_parent_reference_text(links, 0, 2, &p, &n) != FH_OK || n == 0) return 58;
    if (fh_parentlinks_parent_reference_text(links, 0, 0, &p, &n) != FH_E_RANGE) return 59;
    if (fh_parentlinks_parent_reference_exact(links, 0, &exact) != FH_OK || exact != 1) return 60;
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
    /* ABI 0.5: SeqCol, genomeReference D-08 and FHGM model checks. */
    fh_seqcol *seqcol = NULL;
    if (fh_engine_seqcol_bytes(engine, (const uint8_t *)fasta, strlen(fasta), &seqcol, &err) != FH_OK) return 38;
    if (fh_seqcol_status(seqcol) != FH_SEQCOL_COMPUTED || fh_seqcol_count(seqcol) != 1) return 39;
    if (fh_seqcol_digest(seqcol, &p, &n) != FH_OK || n != 32 || p[n] != 0) return 40;
    if (fh_seqcol_length_at(seqcol, 0, &value) != FH_OK || value != 4) return 41;
    fh_seqcol_free(seqcol);
    fh_seqcol_free(NULL);
    const char *reference = "{\"accession\": \"GCF_1\"}";
    fh_genome_reference *genome = NULL;
    if (fh_engine_genome_reference_result(engine, FH_C_METADATA_JSON, (const uint8_t *)reference, strlen(reference), NULL, &genome, &err) != FH_OK) return 42;
    int32_t match = -1;
    if (fh_genome_reference_match(genome, &match, &p, &n) != FH_OK || match != FH_HR_MATCH_NOT_CHECKED) return 43;
    if (fh_genome_reference_matched_count(genome) != 0) return 44;
    fh_genome_reference_free(genome);
    fh_genome_reference_free(NULL);
    const char *gff3 = "##gff-version 3\n";
    fh_fhgm *fhgm = NULL;
    if (fh_engine_fhgm_check_models(engine, (const uint8_t *)gff3, strlen(gff3), NULL, NULL, 0, FH_FHGM_NATIVE, 0, &fhgm, &err) != FH_OK) return 45;
    if (fh_fhgm_status(fhgm) != FH_FHGM_LANE || fh_fhgm_message(fhgm, &p, &n) != FH_OK) return 46;
    fh_fhgm_free(fhgm);
    if (fh_engine_fhgm_check_models(engine, (const uint8_t *)gff3, strlen(gff3), NULL, NULL, 0, FH_FHGM_NATIVE, FH_FHGM_ENABLED, &fhgm, &err) != FH_OK) return 47;
    int32_t layer = -1;
    if (fh_fhgm_status(fhgm) != FH_FHGM_REPORT || fh_fhgm_layer(fhgm, FH_FHGM_FEATURE, &layer) != FH_OK || layer != FH_FHGM_NOT_RUN) return 48;
    if (fh_fhgm_rule_count(fhgm, FH_FHGM_CARRIER) != 6 || fh_fhgm_text(fhgm, FH_FHGM_TEXT, &p, &n) != FH_OK) return 49;
    /* The list accessors: counts, and FH_E_RANGE past each count. */
    size_t warnings = fh_fhgm_warning_count(fhgm);
    size_t inexact = fh_fhgm_inexact_count(fhgm);
    size_t divergences = fh_fhgm_divergence_count(fhgm);
    if (warnings != 0 || inexact != 0 || divergences != 0) return 50;
    if (fh_fhgm_warning_at(fhgm, warnings, &p, &n) != FH_E_RANGE) return 51;
    if (fh_fhgm_inexact_at(fhgm, inexact, &p, &n) != FH_E_RANGE) return 52;
    if (fh_fhgm_divergence_at(fhgm, divergences, &p, &n) != FH_E_RANGE) return 53;
    if (fh_py_unicode_version(&p, &n) != FH_OK || n != 6 || memcmp(p, "15.1.0", 7) != 0) return 54;
    /* The engine's copy of the FHGM lane: JSON text, NUL-terminated. */
    if (fh_fhgm_bundle(FH_FHGM_NATIVE, &p, &n) != FH_OK || n < 2 || p[0] != '{' || p[n] != 0) return 55;
    if (fh_fhgm_bundle(FH_FHGM_DRAFT + 1, &p, &n) != FH_E_INVALID_ARGUMENT) return 56;
    fh_fhgm_free(fhgm);
    fh_fhgm_free(NULL);
    /* ABI 0.6: file slots and file targets; a file that cannot be read is FH_E_IO. */
    const char *nowhere = "fhcore-smoke-no-such-file.fa";
    if (fh_parent_set_new(&set) != FH_OK) return 61;
    if (fh_parent_set_add_file(set, (const uint8_t *)"p.fa", 4, FH_C_AUTO, (const uint8_t *)nowhere, strlen(nowhere), &index) != FH_OK || index != 0) return 62;
    if (fh_parent_set_add_file(set, (const uint8_t *)"p.fa", 4, FH_C_AUTO, (const uint8_t *)"", 0, NULL) != FH_E_INVALID_ARGUMENT) return 63;
    links = NULL;
    err = NULL;
    if (fh_engine_verify_parent_links(engine, FH_C_FASTA, (const uint8_t *)fasta, strlen(fasta), set, 0, &links, &err) != FH_E_IO || links != NULL) return 64;
    if (fh_error_code(err) != FH_E_IO) return 65;
    fh_error_free(err);
    err = NULL;
    if (fh_engine_verify_parent_links_file(engine, FH_C_FASTA, (const uint8_t *)nowhere, strlen(nowhere), NULL, 0, &links, &err) != FH_E_IO || links != NULL) return 66;
    fh_error_free(err);
    fh_parent_set_free(set);
    /* ABI 0.7: the SeqCol collection's own limit kind; over it, LIMIT.seqcol-memory-bytes. */
    if (FH_LIMIT_SEQCOL_MEMORY_BYTES != 10) return 67;
    fh_options *small = NULL;
    if (fh_options_new(&small) != FH_OK) return 68;
    if (fh_options_set_limit(small, FH_LIMIT_SEQCOL_MEMORY_BYTES, 1024) != FH_OK) return 69;
    fh_engine *limited = NULL;
    if (fh_engine_new(small, &limited, &err) != FH_OK) return 70;
    fh_options_free(small);
    if (fh_engine_seqcol_bytes(limited, (const uint8_t *)fasta, strlen(fasta), &seqcol, &err) != FH_OK) return 71;
    if (fh_seqcol_status(seqcol) != FH_SEQCOL_REJECTED) return 72;
    if (fh_seqcol_diag_text(seqcol, FH_DIAG_CODE, &p, &n) != FH_OK || n != 25 || memcmp(p, "LIMIT.seqcol-memory-bytes", 26) != 0) return 73;
    fh_seqcol_free(seqcol);
    fh_engine_free(limited);
    /* ABI 0.8: migrate (contracts/migrate.md M13.2); an FHR 2.1 metadata record. */
    if (fh_abi_minor() != 8) return 74;
    const char *record = "{\"schema\": \"https://raw.githubusercontent.com/FAIR-bioHeaders/FHR-Specification/main/fhr.json\", "
        "\"schemaVersion\": \"2.1\", \"genome\": \"Synthetic genome\", "
        "\"taxon\": {\"name\": \"Homo sapiens\", \"uri\": \"https://identifiers.org/taxonomy:9606\"}, "
        "\"version\": \"1.0.0\", \"metadataAuthor\": [{\"name\": \"A. Person\"}], "
        "\"assemblyAuthor\": [{\"name\": \"A. Person\"}], \"dateCreated\": \"2026-12-20\", "
        "\"masking\": \"not-masked\", \"checksum\": \"caPY59m/5GoHrL9jOutg0Il2fM0uDvhKgWBB6iWE6aE=\"}";
    fh_migrated *migrated = NULL;
    if (fh_engine_migrate_bytes(engine, FH_C_METADATA_JSON, (const uint8_t *)record, strlen(record), NULL, 0, &migrated, &err) != FH_OK) return 75;
    if (fh_migrated_status(migrated) != FH_MIGRATE_MIGRATED) return 76;
    if (fh_migrated_output(migrated, &p, &n) != FH_OK || n == 0 || p[n] != 0) return 77;
    if (fh_migrated_report_json(migrated, &p, &n) != FH_OK || n < 22 || memcmp(p, "{\"reportVersion\":\"1.0\"", 22) != 0) return 78;
    if (fh_migrated_diagnostic_count(migrated, FH_MIGRATE_DIAGNOSTICS) != 0) return 79;
    if (fh_migrated_refused_by_limit(migrated) != 0 || fh_migrated_refused_by_limit(NULL) != -1) return 86;
    /* An in-memory result has nothing to commit: FH_E_STATE, plain text (host misuse). */
    err = NULL;
    if (fh_migrated_commit(migrated, &err) != FH_E_STATE || fh_error_code(err) != FH_E_STATE) return 80;
    if (fh_error_message(err, &p, &n) != FH_OK || n == 0 || p[0] == '{') return 81;
    fh_error_free(err);
    err = NULL;
    /* Its ledger: no entry for metadata (M15.6), so the empty ledger, snake_case. */
    if (fh_migrated_ledger_json(migrated, NULL, 0, &p, &n, &err) != FH_OK || n == 0 || strstr((const char *)p, "ledger_version") == NULL) return 82;
    fh_migrated_free(migrated);
    fh_migrated_free(NULL);
    /* A usage error: FH_E_INVALID_ARGUMENT and the document. */
    const char *bad = "{\"unknown\": 1}";
    if (fh_engine_migrate_bytes(engine, FH_C_METADATA_JSON, (const uint8_t *)record, strlen(record), (const uint8_t *)bad, strlen(bad), &migrated, &err) != FH_E_INVALID_ARGUMENT || migrated != NULL) return 83;
    if (fh_error_message(err, &p, &n) != FH_OK || strstr((const char *)p, "\"bad-options\"") == NULL) return 84;
    fh_error_free(err);
    err = NULL;
    /* Paths: the output named as the input is same-file; nothing is opened. */
    const char *same = "fhcore-smoke-in.fa";
    if (fh_migrate_check_paths(engine, (const uint8_t *)same, strlen(same), (const uint8_t *)same, strlen(same), NULL, 0, NULL, NULL, 0, NULL, 0, &err) != FH_E_INVALID_ARGUMENT) return 85;
    fh_error_free(err);
    err = NULL;
    fh_atomic_output_free(NULL);
    fh_engine_free(engine);
    fh_engine_free(NULL);
    return 0;
}
