# Data model: W2 slice D

| Rust | C (`fh_written` / `fh_stats`) | Python |
| --- | --- | --- |
| `Combined.output` | `fh_written_output` (in memory) | `CombineResult.output` |
| `Combined.checksum`, `CombineSummary.checksum` | `fh_written_text(FH_WRITTEN_CHECKSUM)` | `.checksum` |
| `header_type` | `fh_written_text(FH_WRITTEN_HEADER_TYPE)` | `.header_type` |
| `output.len()`, `CombineSummary.output_bytes` | `fh_written_output_bytes` | `.output_bytes` |
| `warnings: Vec<Diagnostic>` | `fh_written_diag_*` (i < count) | `.warnings` |
| `CombineError::Rejected(d)` | `FH_WRITTEN_REJECTED`, diagnostic 0 | `.status == "rejected"`, `.diagnostic` |
| `CombineError::Engine(e)` | return code + `fh_error` | exception (`ValueError`, `OSError`, ...) |
| `Converted` | as `Combined`, no checksum (`FH_E_RANGE`) | `ConvertResult` |
| `VitalStats.total_base_pairs` .. `scaffold_nx` | `fh_stats_value(0..10)` | `.total_base_pairs` .. `.scaffold_nx` |
| `VitalStats.contig_nx: Option<[u64;4]>` | fields 3..6, `FH_E_RANGE` when None | `.contig_nx` (None) |
| `VitalStats.gc_hundredths: Option<u64>` | `FH_STATS_GC_HUNDREDTHS` | `.gc_hundredths`; `.values["gcContent"]` |
| warnings `Vec<String>` | `fh_stats_warning_*` | `.warnings` |
| `VitalStatsError::Framing(d)` | `FH_STATS_REJECTED`, `fh_stats_diag_*` | `"rejected"`, `.diagnostic` |
| `VitalStatsError::Data(m)` | `FH_STATS_NO_STATS`, `fh_stats_message` | `"no-stats"`, `.message` |
| `VitalStatsError::Engine(e)` | return code | exception |
