// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;

/** An engine in an {@link FhCore} instance. Results are JSON documents (see the crate README). */
public final class FhEngine implements AutoCloseable {
    private final FhCore core;
    private final int handle;

    FhEngine(FhCore core, int handle) {
        this.core = core;
        this.handle = handle;
    }

    /** The engine handle in its instance. */
    public int handle() {
        return handle;
    }

    /** Versions, capabilities and provenance (JSON). */
    public String info() {
        return core.checked("fh_engine_info", handle).json();
    }

    /** Verify ({@link FhCore#OP_VERIFY}) or validate one input held whole; the report (JSON). */
    public String verify(byte[] data, int op, int container) {
        return core.checked("fh_verify_bytes", handle, op, container, data).json();
    }

    /** {@code verify(data, OP_VERIFY, C_AUTO)}. */
    public String verify(byte[] data) {
        return verify(data, FhCore.OP_VERIFY, FhCore.C_AUTO);
    }

    /** {@code verify(data, OP_VALIDATE, container)}. */
    public String validate(byte[] data, int container) {
        return verify(data, FhCore.OP_VALIDATE, container);
    }

    /**
     * A chunked read, for inputs not held whole, in bounded memory (interface 0.10): the module
     * holds the header block (or a metadata file), never the sequence; memory that runs out is
     * {@link FhException} code 4 (range), which finishes the stream (but not a call refused
     * before it began: README, Limits), and the instance stays usable.
     */
    public FhStream stream(int op, int container) {
        return new FhStream(core, core.checked("fh_stream_new", handle, op, container).handle(), op);
    }

    /**
     * Verify or validate {@code in}, read in chunks of {@code chunkSize} bytes (stopping early
     * for validate once the verdict is decided, as {@code verify_reader} does). The report (JSON).
     */
    public String verify(InputStream in, int op, int container, int chunkSize) throws IOException {
        checkChunkSize(chunkSize);
        try (FhStream s = stream(op, container)) {
            byte[] buffer = new byte[chunkSize];
            int n;
            while ((n = in.readNBytes(buffer, 0, buffer.length)) > 0) {
                byte[] chunk = n == buffer.length ? buffer : java.util.Arrays.copyOf(buffer, n);
                if (s.feed(chunk) && op == FhCore.OP_VALIDATE) {
                    break;
                }
            }
            return s.finish();
        }
    }

    /**
     * The FHGFF3 header report of GFF3 bytes (JSON), as Tools-Python
     * {@code bioheaders.gff3.header_report(path, genome)} returns it for the file at {@code
     * label}. Without a genome, pass {@code genomeContainer = C_NO_GENOME} (the genome arguments
     * are then ignored).
     */
    public String headerReport(
            String label, byte[] data, int genomeContainer, String genomeLabel, byte[] genome) {
        return core.checked(
                        "fh_gff3_header_report",
                        handle,
                        label.getBytes(StandardCharsets.UTF_8),
                        data,
                        genomeContainer,
                        (genomeLabel == null ? "" : genomeLabel).getBytes(StandardCharsets.UTF_8),
                        genome == null ? new byte[0] : genome)
                .json();
    }

    /** {@code headerReport} without a genome. */
    public String headerReport(String label, byte[] data) {
        return headerReport(label, data, FhCore.C_NO_GENOME, null, null);
    }

    /** Strip the header block: the result (JSON) and the payload as {@link FhCore.Result#data}. */
    public FhCore.Result strip(byte[] data, int container) {
        return core.checked("fh_strip_bytes", handle, container, data);
    }

    /** A chunked strip, in bounded memory (see {@link FhStripStream}). */
    public FhStripStream stripStream(int container) {
        return new FhStripStream(core, core.checked("fh_strip_stream_new", handle, container).handle());
    }

    /**
     * Strip {@code in} into {@code out}, read in chunks of {@code chunkSize} bytes, in bounded
     * memory (each write to {@code out} is at most about 2 MiB, whatever the compression ratio);
     * the strip result (JSON), whose status is {@code stripped}.
     *
     * @throws FhStripRejectedException when the input is rejected (a late header line, or a
     *     truncated or corrupt gzip member, which only the end of the input reveals). {@code out}
     *     may already hold payload by then ({@link FhStripRejectedException#writtenBytes}): write
     *     to a temporary file and rename it only on success.
     * @throws IllegalArgumentException when {@code chunkSize} is not positive.
     */
    public String strip(InputStream in, java.io.OutputStream out, int container, int chunkSize)
            throws IOException {
        checkChunkSize(chunkSize);
        FhCore.Result result;
        try (FhStripStream s = stripStream(container)) {
            byte[] buffer = new byte[chunkSize];
            int n;
            while ((n = in.readNBytes(buffer, 0, buffer.length)) > 0) {
                s.feed(buffer, 0, n, out::write);
                if (s.rejected()) {
                    break;
                }
            }
            result = s.finish();
            out.write(result.data());
        }
        if (!result.json().contains("\"status\":\"stripped\"")) {
            throw new FhStripRejectedException(result.json());
        }
        return result.json();
    }

    /**
     * The GA4GH sequence collection of a FASTA held whole (its FHR header skipped, gzip/BGZF
     * decoded), as JSON: {@code status} ({@code computed}, {@code rejected} with the framing
     * {@code diagnostic} or, when the collection would hold more than the engine's {@code
     * seqcol_memory_bytes} limit (interface 0.5; 256 bytes per record plus twice its name; default 2 GiB,
     * about 7 million records with 16-25-byte names, more than this host's memory under 2 GiB, so
     * memory may run out first; lower it with the engine option {@code limits}), a {@code
     * LIMIT.seqcol-memory-bytes} one,
     * reported once the whole input was read so that a later framing error wins, or {@code
     * not-utf8} with the reference's {@code message}), {@code digest}, {@code level1}, {@code
     * names}, {@code lengths}, {@code sequences} and {@code warnings}.
     *
     * <p>The module's memory (under 2 GiB) holds the input beside the collection, which grows to
     * about the limit plus the allocator's fragmentation: read a large FASTA with {@link
     * #seqcol(InputStream, int)} instead. If memory runs out first, the call throws an {@link
     * FhException} with code 4 (range) saying so (a condition of the host, not a verdict about the
     * file); the instance stays usable.
     */
    public String seqcol(byte[] data) {
        return core.checked("fh_seqcol_bytes", handle, data).json();
    }

    /** A chunked SeqCol (see {@link FhSeqColStream}). */
    public FhSeqColStream seqcolStream() {
        return new FhSeqColStream(core, core.checked("fh_seqcol_stream_new", handle).handle());
    }

    /**
     * The SeqCol of {@code in}, read in chunks of {@code chunkSize} bytes: {@link #seqcol(byte[])}
     * of the whole input, in memory proportional to the chunk size and the collection's records and
     * names. Each
     * chunk is digested synchronously, which for a highly compressed chunk can take a while: use
     * modest chunks (64 KiB to a few MiB).
     *
     * @throws IllegalArgumentException when {@code chunkSize} is not positive.
     */
    public String seqcol(InputStream in, int chunkSize) throws IOException {
        checkChunkSize(chunkSize);
        try (FhSeqColStream s = seqcolStream()) {
            byte[] buffer = new byte[chunkSize];
            int n;
            while ((n = in.readNBytes(buffer, 0, buffer.length)) > 0) {
                byte[] chunk = n == buffer.length ? buffer : java.util.Arrays.copyOf(buffer, n);
                if (s.feed(chunk)) {
                    break;
                }
            }
            return s.finish();
        }
    }

    /**
     * {@code vitalStats} of a FASTA held whole (its FHR header skipped, gzip/BGZF decoded), as
     * JSON: {@code status} ({@code computed}, {@code rejected} with the framing {@code
     * diagnostic}, or {@code no-stats} with the reference's {@code message}), {@code
     * total_base_pairs}, {@code number_contigs}, {@code number_scaffolds}, {@code contig_nx} and
     * {@code scaffold_nx} ({@code [N50, L50, N90, L90]}), {@code gc_hundredths} and {@code
     * warnings}.
     */
    public String vitalStats(byte[] data) {
        return core.checked("fh_vital_stats_bytes", handle, data).json();
    }

    /** A chunked vitalStats (interface 0.8; see {@link FhVitalStatsStream}). */
    public FhVitalStatsStream vitalStatsStream() {
        return new FhVitalStatsStream(core, core.checked("fh_vital_stats_stream_new", handle).handle());
    }

    /**
     * The vitalStats of {@code in}, read in chunks of {@code chunkSize} bytes: {@link
     * #vitalStats(byte[])} of the whole input, in memory bounded by the chunk size, one 1 MiB
     * window of decompressed input and the contig and scaffold length lists (8 bytes a length,
     * up to about 16 after a list doubles and about 24 while it moves), so a file of any size can be read. Reading stops once the verdict is known. Each chunk is read
     * synchronously: use modest chunks (64 KiB to a few MiB).
     *
     * @throws NullPointerException if {@code in} is null
     * @throws IllegalArgumentException when {@code chunkSize} is not positive.
     */
    public String vitalStats(InputStream in, int chunkSize) throws IOException {
        java.util.Objects.requireNonNull(in, "in");
        checkChunkSize(chunkSize);
        try (FhVitalStatsStream s = vitalStatsStream()) {
            byte[] buffer = new byte[chunkSize];
            int n;
            while ((n = in.readNBytes(buffer, 0, buffer.length)) > 0) {
                byte[] chunk = n == buffer.length ? buffer : java.util.Arrays.copyOf(buffer, n);
                if (s.feed(chunk)) {
                    break;
                }
            }
            return s.finish();
        }
    }

    /**
     * Combine FHR metadata with a sequence held whole, as the C ABI's {@code
     * fh_engine_combine_bytes} and PyO3 {@code combine_bytes}: any existing header is replaced and
     * the checksum stamped. {@code metadataContainer} is {@link FhCore#C_METADATA_YAML}, {@link
     * FhCore#C_METADATA_JSON} or a sequence container whose header is read; {@code container} is
     * the sequence's ({@link FhCore#C_FASTA}, {@link FhCore#C_FHP_FASTA}, {@link FhCore#C_GFA} or
     * {@link FhCore#C_GFF3}); neither may be {@link FhCore#C_AUTO}. The sequence may be gzip/BGZF;
     * the output is plain. Restamping a file is this call with the file as both inputs.
     *
     * <p>The result's JSON is {@code status} ({@code written}, or {@code rejected} with one {@code
     * diagnostic}: the metadata did not read, its family does not fit the container, the
     * sequence's framing failed, or the stamped record is invalid), {@code header_type}, {@code
     * checksum}, {@code output_bytes} and {@code warnings}; the output is {@link
     * FhCore.Result#data} (empty when rejected). The module holds both inputs and the output (about
     * the stripped sequence) at once, in a linear memory under 2 GiB; the same array passed as both
     * inputs (a restamp) is copied in once. The output buffer and working room for the rest of the
     * call (reading the metadata, the header, framing) are reserved first; memory that runs out
     * there is an {@link FhException} with code 4 (range), and the instance stays usable. The room
     * is measured, not a bound: metadata of a shape it did not cover can still run out where it
     * traps (see the README's memory section).
     */
    public FhCore.Result combine(int metadataContainer, byte[] metadata, int container, byte[] sequence) {
        return core.checked("fh_combine_bytes", handle, metadataContainer, metadata, container, sequence);
    }

    /**
     * A chunked combine (interface 0.9; see {@link FhCombineStream}) of {@code metadata} (read
     * whole, as {@link #combine}'s) with a sequence fed twice. Metadata that does not read, or
     * whose family does not fit the container, gives a stream that is already {@link
     * FhCombineStream#rejected}. The containers are checked as {@link #combine}'s.
     *
     * @throws NullPointerException if {@code metadata} is null
     */
    public FhCombineStream combineStream(int metadataContainer, byte[] metadata, int container) {
        java.util.Objects.requireNonNull(metadata, "metadata");
        FhCore.Result r = core.checked("fh_combine_stream_new", handle, metadataContainer, metadata, container);
        return new FhCombineStream(core, r.handle(), r.json().contains("\"rejected\""));
    }

    /** Opens the sequence for one pass of {@link #combine(int, byte[], int, SequenceSource, java.io.OutputStream, int)}. */
    @FunctionalInterface
    public interface SequenceSource {
        InputStream open() throws IOException;
    }

    /**
     * Combine {@code metadata} with a sequence read twice in chunks of {@code chunkSize} bytes
     * ({@code sequence.open()} once a pass; each stream is closed), writing the output to {@code
     * out} in pieces of at most about 2 MiB: {@link #combine(int, byte[], int, byte[])} without
     * holding the sequence or the output, so a sequence of any size (past 4 GiB too) can be
     * combined. Returns the result JSON ({@code output_bytes} counts what went to {@code out}).
     * Output starts only once pass 1 has ended and the stamped header is valid; a rejection there
     * (or of the metadata) writes nothing and does not read the sequence again. A second read that
     * differs from the first (the file changed) throws {@link FhException} code 3, and one that
     * frames differently ends {@code rejected}, both after output went to {@code out}: write to a
     * temporary file and keep it only when the status is {@code written}.
     *
     * @throws NullPointerException if {@code metadata}, {@code sequence} or {@code out} is null,
     *     or {@code sequence.open()} returns null
     * @throws IllegalArgumentException when {@code chunkSize} is not positive.
     */
    public String combine(int metadataContainer, byte[] metadata, int container, SequenceSource sequence,
            java.io.OutputStream out, int chunkSize) throws IOException {
        java.util.Objects.requireNonNull(metadata, "metadata");
        java.util.Objects.requireNonNull(sequence, "sequence");
        java.util.Objects.requireNonNull(out, "out");
        checkChunkSize(chunkSize);
        try (FhCombineStream s = combineStream(metadataContainer, metadata, container)) {
            byte[] buffer = new byte[chunkSize];
            if (!s.rejected()) {
                try (InputStream in = java.util.Objects.requireNonNull(sequence.open(), "sequence.open()")) {
                    int n;
                    while ((n = in.readNBytes(buffer, 0, buffer.length)) > 0) {
                        if (s.hash(n == buffer.length ? buffer : java.util.Arrays.copyOf(buffer, n))) {
                            break;
                        }
                    }
                }
            }
            if (s.endHash()) {
                try (InputStream in = java.util.Objects.requireNonNull(sequence.open(), "sequence.open()")) {
                    int n;
                    while ((n = in.readNBytes(buffer, 0, buffer.length)) > 0) {
                        s.write(buffer, 0, n, out::write);
                        if (s.rejected()) {
                            break;
                        }
                    }
                }
            }
            FhCore.Result result = s.finish();
            out.write(result.data());
            return result.json();
        }
    }

    /**
     * Convert FHR metadata held whole, as the C ABI's {@code fh_engine_convert_bytes} and PyO3
     * {@code convert_bytes}: {@code from} is any container but {@link FhCore#C_AUTO} (a sequence
     * container reads that file's header), {@code to} is {@link FhCore#C_METADATA_YAML}, {@link
     * FhCore#C_METADATA_JSON} or a sequence container (a header block, after {@code ##gff-version
     * 3} for GFF3). The record is validated, not stamped: the JSON is as {@link #combine}'s with
     * {@code checksum} null, and the converted document is {@link FhCore.Result#data}.
     */
    public FhCore.Result convert(int from, byte[] data, int to) {
        return core.checked("fh_convert_bytes", handle, from, data, to);
    }

    /**
     * A chunked convert (interface 0.10; see {@link FhConvertStream}): {@code from} and {@code to}
     * as for {@link #convert(int, byte[], int)}.
     */
    public FhConvertStream convertStream(int from, int to) {
        return new FhConvertStream(core, core.checked("fh_convert_stream_new", handle, from, to).handle());
    }

    /**
     * Convert {@code in}, read in chunks of {@code chunkSize} bytes: {@link #convert(int, byte[],
     * int)} of the whole input, in memory bounded by the chunk size and the header block (or the
     * metadata file), so a sequence file of any size can be read. Reading stops once the read has
     * failed.
     *
     * @throws NullPointerException if {@code in} is null
     * @throws IllegalArgumentException when {@code chunkSize} is not positive.
     */
    public FhCore.Result convert(int from, InputStream in, int to, int chunkSize) throws IOException {
        java.util.Objects.requireNonNull(in, "in");
        checkChunkSize(chunkSize);
        try (FhConvertStream s = convertStream(from, to)) {
            byte[] buffer = new byte[chunkSize];
            int n;
            while ((n = in.readNBytes(buffer, 0, buffer.length)) > 0) {
                byte[] chunk = n == buffer.length ? buffer : java.util.Arrays.copyOf(buffer, n);
                if (s.feed(chunk)) {
                    break;
                }
            }
            return s.finish();
        }
    }

    /**
     * Verify the target's {@code derivedFrom} parent claims (rule C3) against candidate parents
     * held whole, as the C ABI's {@code fh_engine_verify_parent_links} and PyO3 {@code
     * verify_parent_links}. Each parent's identity in the result is its index in {@code parents};
     * {@code targetContainer} is {@link FhCore#C_AUTO} or any container; the target and parents
     * may be gzip/BGZF; {@code requireAll} reports unchecked claims as failures.
     *
     * <p>The result (JSON) is {@code status} ({@code pass}, {@code fail} or {@code not-run}, never
     * {@code pass} unless every claim matched), {@code require_all}, {@code claims} (each with its
     * {@code verdict}, {@code reason} and the parent indices it names), {@code parents} (each with
     * its {@code disposition}, an unchecked one's first error {@code code} and {@code message},
     * its own verify {@code report}, and {@code reference}, the view of the reference reader
     * Tools-Python {@code cli._parent}: {@code status} {@code read}, {@code unread}, {@code
     * raised} or {@code limit}, with {@code exact}, whether a reason or message is the
     * reference's own text), {@code target} (the target's report), {@code diagnostics} (each with
     * {@code parent}, an index or null) and {@code notices}. A match confirms file identity only.
     *
     * <p>More parents than the engine's {@code parent_link_parents} limit or a label over {@code
     * parent_link_label_bytes} (4096 each, raisable with {@code raise_limits}) is an {@link
     * FhException} with code 3. The module holds the target and every parent at once (one copy of
     * an array given twice) and reserves working room before each input and for the result;
     * memory that runs out is code 4 (range), and the instance stays usable.
     *
     * <p>Numbers in the result are exact, as in the metadata: a report may carry a number of
     * hundreds or thousands of digits (a parent's {@code x-} field, say). Jackson's default {@code
     * StreamReadConstraints} refuse a number over 1,000 digits ({@code StreamConstraintsException});
     * read the result with a raised cap, for example {@code new ObjectMapper(JsonFactory.builder()
     * .streamReadConstraints(StreamReadConstraints.builder().maxNumberLength(Integer.MAX_VALUE)
     * .build()).build())}, or with any reader that keeps numbers as text.
     *
     * @throws NullPointerException if {@code target}, {@code parents} or a parent is null
     */
    public String verifyParentLinks(
            int targetContainer, byte[] target, java.util.List<FhParent> parents, boolean requireAll) {
        java.util.Objects.requireNonNull(target, "target");
        java.util.Objects.requireNonNull(parents, "parents");
        for (int i = 0; i < parents.size(); i++) {
            java.util.Objects.requireNonNull(parents.get(i), "parent " + i);
        }
        FhCore.Result r = core.rawParentLinks(
                handle, targetContainer, target, parents, requireAll ? FhCore.PL_REQUIRE_ALL : 0);
        if (r.rc() != 0) {
            throw FhException.of(r);
        }
        return r.json();
    }

    /** {@code verifyParentLinks(C_AUTO, target, parents, false)}. */
    public String verifyParentLinks(byte[] target, java.util.List<FhParent> parents) {
        return verifyParentLinks(FhCore.C_AUTO, target, parents, false);
    }

    /**
     * Run the selected FHGM model checks over one carrier's exact bytes, as Tools-Python {@code
     * bioheaders.fhgm.check_models(data, predecessors)}, the C ABI's {@code
     * fh_engine_fhgm_check_models} and PyO3 {@code fhgm_check_models}. {@code data} is the
     * carrier as the reference's library receives it (already decompressed); {@code
     * predecessors} are prior snapshots' bytes, the only history a revision pointer resolves
     * against. The engine reads no environment: {@code enabled} is the reference's {@code
     * BIOHEADERS_EXPERIMENTAL_FHGM}, and {@code contract} ({@code "native"}, the published 0.1, or
     * {@code "draft"}, the historical V7 replay) its {@code BIOHEADERS_FHGM_CONTRACT}. A closed
     * lane is a {@code lane} result with the reference's text.
     *
     * <p>The result (JSON) is {@code status} ({@code report}, {@code lane}, {@code raised} or
     * {@code limit}), {@code report} (Tools-Python {@code FHGMReport}'s attributes: the layer
     * verdicts {@code model}, {@code header}, {@code checksum}, {@code feature}, the {@code rule}
     * and {@code reason} of a rejection, {@code rules} K1..K6, {@code pointers}, {@code
     * snapshots}, {@code lines} and the rest; a model-rule rejection is inside it), {@code
     * inexact}, {@code divergences}, {@code message} (a lane refusal's text), {@code raised}
     * ({@code type}, {@code message}, {@code exact}) and {@code diagnostic} (a limit). A caller
     * that must behave as the reference trusts a report only when {@code inexact} and {@code
     * divergences} are empty, and a raise only when {@code raised.exact} is true and {@code
     * divergences} is empty.
     *
     * <p>This Java method retains the historical report (enabled flag 1 alone) on Wasm
     * interface 0.11 and later. The JavaScript method also requests D4 evidence with flag 4.
     *
     * <p>The module holds the carrier and every predecessor at once (one copy of an array given
     * twice) and reserves working room before each step that grows with them; memory that runs
     * out is an {@link FhException} with code 4 (range), and the instance stays usable.
     *
     * @throws NullPointerException if {@code data}, {@code predecessors}, a predecessor or {@code
     *     contract} is null
     * @throws IllegalArgumentException if {@code contract} is neither {@code "native"} nor {@code
     *     "draft"}
     */
    public String fhgmCheckModels(
            byte[] data, java.util.List<byte[]> predecessors, boolean enabled, String contract) {
        java.util.Objects.requireNonNull(data, "data");
        java.util.Objects.requireNonNull(predecessors, "predecessors");
        java.util.Objects.requireNonNull(contract, "contract");
        int code = switch (contract) {
            case "native" -> FhCore.FHGM_NATIVE;
            case "draft" -> FhCore.FHGM_DRAFT;
            default -> throw new IllegalArgumentException(
                    "unknown FHGM contract \"" + contract + "\" (use \"native\" or \"draft\")");
        };
        FhCore.Result r = core.rawFhgm(
                handle, data, predecessors, code, enabled ? FhCore.FHGM_ENABLED : 0);
        if (r.rc() != 0) {
            throw FhException.of(r);
        }
        return r.json();
    }

    /** {@code fhgmCheckModels(data, predecessors, enabled, "native")}. */
    public String fhgmCheckModels(byte[] data, java.util.List<byte[]> predecessors, boolean enabled) {
        return fhgmCheckModels(data, predecessors, enabled, "native");
    }

    /**
     * Migrate a file or metadata document held whole to FAIR-bioHeaders v1.0.0 (interface 0.12;
     * specs/020 contracts/migrate.md), as the C ABI's {@code fh_engine_migrate_bytes} and PyO3
     * {@code migrate_bytes}. {@code container} is any container ({@link FhCore#C_AUTO} sniffs);
     * {@code options} is the M2 options document (JSON: {@code operations}, {@code edits}, {@code
     * ledger} as {@code [{"source", "document"}]}, {@code check_only}, {@code label}), or null or
     * empty for the defaults.
     *
     * <p>The result's {@code json} is the M9 document ({@code snake_case}: {@code status} {@code
     * migrated}, {@code unchanged}, {@code needs-input} or {@code refused}, {@code changes}, {@code
     * needs}, {@code ledger_entry}, ...) and its {@code data} the migrated bytes (plain, whatever
     * the input's compression) for {@code migrated} without {@code check_only}, else empty. A
     * usage error (M6.5) is {@link FhException} code 3 whose {@link FhException#reason()} is its
     * code and whose {@link FhException#document()} is the M9.2 document; memory that runs out is
     * code 4 (with the document), and the instance stays usable.
     *
     * @throws NullPointerException if {@code data} is null
     */
    public FhCore.Result migrate(int container, byte[] data, String options) {
        java.util.Objects.requireNonNull(data, "data");
        return core.checked("fh_migrate_bytes", handle, container, data, optionsBytes(options));
    }

    /** {@code migrate(C_AUTO, data, null)}. */
    public FhCore.Result migrate(byte[] data) {
        return migrate(FhCore.C_AUTO, data, null);
    }

    /**
     * A chunked migrate (interface 0.12; see {@link FhMigrateStream}): the input fed twice, the
     * document and output {@link #migrate(int, byte[], String)}'s however either pass is split.
     * The options are decided when the stream is made (a usage error there is {@link
     * FhException} code 3 with the M9.2 document).
     */
    public FhMigrateStream migrateStream(int container, String options) {
        FhCore.Result r = core.checked("fh_migrate_stream_new", handle, container, optionsBytes(options));
        return new FhMigrateStream(core, r.handle());
    }

    /**
     * Migrate an input read twice in chunks of {@code chunkSize} bytes ({@code input.open()} once
     * a pass; each stream is closed), writing the output to {@code out} in pieces of about 1 MiB
     * (a metadata output whole at the end). Returns the document ({@link
     * #migrate(int, byte[], String)}'s JSON). The output is provisional until the end (T054a item
     * 27): a second read that differs from the first ends {@code refused} with {@code
     * MIGRATE.input-changed} after output went to {@code out}, so write to an {@link
     * FhAtomicOutput} and commit it only when the status is {@code migrated} ({@link
     * #migrateFile} does).
     *
     * @throws NullPointerException if {@code input} or {@code out} is null, or {@code
     *     input.open()} returns null
     * @throws IllegalArgumentException when {@code chunkSize} is not positive.
     */
    public String migrate(int container, SequenceSource input, java.io.OutputStream out, String options,
            int chunkSize) throws IOException {
        java.util.Objects.requireNonNull(input, "input");
        java.util.Objects.requireNonNull(out, "out");
        checkChunkSize(chunkSize);
        return migrateInto(container, input, out, options, chunkSize, new boolean[1]);
    }

    // The chunked migrate; {@code wrote[0]} is set when pass 2 ran (the input migrates and the
    // call is not a check), the only case whose output may be committed.
    private String migrateInto(int container, SequenceSource input, java.io.OutputStream out, String options,
            int chunkSize, boolean[] wrote) throws IOException {
        try (FhMigrateStream s = migrateStream(container, options)) {
            byte[] buffer = new byte[chunkSize];
            try (InputStream in = java.util.Objects.requireNonNull(input.open(), "input.open()")) {
                int n;
                while ((n = in.readNBytes(buffer, 0, buffer.length)) > 0) {
                    s.hash(n == buffer.length ? buffer : java.util.Arrays.copyOf(buffer, n));
                }
            }
            if (s.endHash()) {
                wrote[0] = true;
                try (InputStream in = java.util.Objects.requireNonNull(input.open(), "input.open()")) {
                    int n;
                    while ((n = in.readNBytes(buffer, 0, buffer.length)) > 0) {
                        s.write(buffer, 0, n, out::write);
                    }
                }
            }
            FhCore.Result result = s.finish();
            out.write(result.data());
            return result.json();
        }
    }

    /**
     * Migrate the file {@code input} into {@code output} (M10.6). The two paths are checked
     * first ({@link FhMigratePaths#check(java.nio.file.Path, java.nio.file.Path)}: the same file
     * is {@link FhException} code 3 with reason {@code "same-file"}, an output that exists and is
     * not a regular file reason {@code "bad-options"}); call {@link FhMigratePaths#check(
     * java.nio.file.Path, java.nio.file.Path, java.nio.file.Path, java.util.List,
     * java.nio.file.Path)} first when a report, ledgers or a patch are named too. The input is
     * opened once (a regular file, the one the path named: a directory is code 3 {@code
     * "bad-options"}, a missing or unreadable file code 6, one replaced between the check and its
     * opening code 3 {@code "same-file"}) and read twice through that one channel, never written.
     * When the path names another file later, the status is {@code refused} with {@code
     * MIGRATE.input-changed}. The JDK gives no identity of an open file, so a replacement is seen
     * by the path's file key (device and inode), and on Windows, which has none, by its size and
     * times: one with the same size, modification and creation time (elsewhere: the same device
     * and inode) stays unnoticed. Once pass 1 says the input migrates, the output is written through
     * an {@link FhAtomicOutput} beside {@code output} (a temporary file that cannot be created
     * there, in a read-only directory say, is code 6 and nothing is touched) and renamed into
     * place only when the status is {@code migrated}, after the paths are checked again; any
     * other status, a second read that differs from the first, or a failure deletes the
     * temporary file and leaves {@code output} as it was. An input that does not migrate creates
     * nothing. A check ({@code {"check_only":true}}) takes a null {@code output}: given one, it
     * is code 3 {@code "bad-options"} before any file is touched (it writes nothing), and so is
     * a null {@code output} for an input that migrates without {@code check_only}. Returns the
     * document. Write the ledger ({@link #ledgerMerge}) only after this returns {@code
     * migrated} (M8.3).
     *
     * @throws NullPointerException if {@code input} is null
     * @throws IllegalArgumentException when {@code chunkSize} is not positive.
     */
    public String migrateFile(java.nio.file.Path input, java.nio.file.Path output, int container,
            String options, int chunkSize) throws IOException {
        java.util.Objects.requireNonNull(input, "input");
        checkChunkSize(chunkSize);
        // A check writes nothing: it takes no output (as the JS host, before any file is
        // touched). The options are only scanned for a top-level "check_only": true here; the
        // module reads them.
        if (output != null && checkOnly(options)) {
            throw new FhException(3, "a check writes nothing: pass a null output", "bad-options");
        }
        var seen = FhMigratePaths.checked(input, output, null, java.util.List.of(), null);
        Input opened = openInput(input, seen, () -> moments.accept("before-open"));
        try (java.nio.channels.FileChannel in = opened.channel();
                FhMigrateStream s = migrateStream(container, options)) {
            byte[] buffer = new byte[chunkSize];
            readInput(in, buffer, input, (b, n) -> s.hash(n == b.length ? b : java.util.Arrays.copyOf(b, n)));
            boolean writes = s.endHash();
            moments.accept("between-passes");
            if (!writes) {
                FhCore.Result r = s.finish();
                // Pass 1 decided the status; "migrated" with no pass 2 is a check (refused above
                // when it named an output, so this is a safety net).
                if (output != null && "migrated".equals(FhStripStream.stringOf(r.json(), "status"))) {
                    throw new FhException(3, "a check writes nothing: pass a null output", "bad-options");
                }
                return r.json();
            }
            if (output == null) {
                throw new FhException(3, "the input migrates: an output is required unless the options set "
                        + "check_only", "bad-options");
            }
            // A second pass that differs from the first is how the module is told that the input
            // changed: here one without a byte.
            if (opened.replaced()) {
                return s.finish().json();
            }
            // The temporary file is made only now, when there is output (as the engine's
            // migrate_path): an input that does not migrate needs no writable directory.
            try (FhAtomicOutput out = FhAtomicOutput.create(output)) {
                readInput(in, buffer, input, (b, n) -> s.write(b, 0, n, out::write));
                moments.accept("second-pass");
                // Or here one byte longer, which is never written. (A result that would have been
                // refused for another reason says input-changed then, which is true as well.)
                if (opened.replaced()) {
                    s.write(new byte[] {'\n'}, 0, 1, piece -> {});
                }
                FhCore.Result r = s.finish();
                out.write(r.data());
                moments.accept("before-commit");
                if ("migrated".equals(FhStripStream.stringOf(r.json(), "status"))) {
                    // The output target, as it is now, must not have become the input: by the
                    // paths, and by the identity of the file opened.
                    FhMigratePaths.check(input, output);
                    opened.notTheOutput(output);
                    out.commit();
                }
                return r.json();
            }
        }
    }

    /** For tests in this package: told each moment of {@link #migrateFile} another process may use. */
    java.util.function.Consumer<String> moments = moment -> {};

    /**
     * The migrate input opened once for both passes (M13.1): a regular file, the one the path
     * named when it was checked, with its attributes as opened.
     */
    private record Input(java.nio.file.Path path, java.nio.channels.FileChannel channel,
            java.nio.file.attribute.BasicFileAttributes attributes) {
        /** Whether the path no longer names the file opened: the input changed (M12). */
        boolean replaced() {
            try {
                return !sameInput(attributes, java.nio.file.Files.readAttributes(path,
                        java.nio.file.attribute.BasicFileAttributes.class));
            } catch (IOException e) {
                return true;
            }
        }

        /**
         * Refuse an output that is now the file opened as the input: by its {@code fileKey}, and
         * where the system gives none (Windows) by {@link java.nio.file.Files#isSameFile} with
         * the input's path.
         */
        void notTheOutput(java.nio.file.Path output) {
            try {
                Object key = attributes.fileKey();
                boolean same = key != null
                        ? key.equals(java.nio.file.Files.readAttributes(output,
                                java.nio.file.attribute.BasicFileAttributes.class).fileKey())
                        : java.nio.file.Files.isSameFile(path, output);
                if (same) {
                    throw new FhException(3, "the output " + output + " is now the input that was read; migrate "
                            + "never replaces its input", "same-file");
                }
            } catch (java.nio.file.NoSuchFileException e) {
                // A new output is not the input.
            } catch (IOException e) {
                throw new FhException(6, "cannot compare the output " + output + " with the input " + path + ": " + e, e);
            }
        }
    }

    /**
     * Whether two looks at the input's path saw one file: its {@code fileKey} (device and inode)
     * where the system gives one, else (Windows) its size, modification and creation times.
     */
    private static boolean sameInput(java.nio.file.attribute.BasicFileAttributes a,
            java.nio.file.attribute.BasicFileAttributes b) {
        if (a.fileKey() != null || b.fileKey() != null) {
            return a.fileKey() != null && a.fileKey().equals(b.fileKey());
        }
        return b.isRegularFile() && a.size() == b.size() && a.lastModifiedTime().equals(b.lastModifiedTime())
                && a.creationTime().equals(b.creationTime());
    }

    /**
     * Open the migrate input. The JDK gives no {@code fstat} of an open channel, so the path's
     * attributes when the paths were checked ({@code seen}), right before the open and right after
     * it are compared ({@link #sameInput}). A replacement in that window is refused ({@code
     * same-file}). What stays open is a replacement that these do not show: on Windows by a file
     * with the same size and times, elsewhere one that is undone again in the window. A directory,
     * a FIFO or a device is {@code bad-options} (checked before the open), any other failure code
     * 6; the channel is closed on every failure. The JDK has no non-blocking open: a FIFO swapped
     * in for the file between that check and {@link java.nio.channels.FileChannel#open} would
     * block the open (the JS host opens with {@code O_NONBLOCK}).
     */
    private static Input openInput(java.nio.file.Path input, java.nio.file.attribute.BasicFileAttributes seen,
            Runnable beforeOpen) {
        java.nio.channels.FileChannel channel = null;
        try {
            var before = java.nio.file.Files.readAttributes(input, java.nio.file.attribute.BasicFileAttributes.class);
            if (!before.isRegularFile()) {
                throw new FhException(3, "the input " + input + " is not a regular file", "bad-options");
            }
            beforeOpen.run();
            channel = java.nio.channels.FileChannel.open(input, java.nio.file.StandardOpenOption.READ);
            var after = java.nio.file.Files.readAttributes(input, java.nio.file.attribute.BasicFileAttributes.class);
            if ((seen != null && !sameInput(seen, before)) || !sameInput(before, after)
                    || (after.fileKey() == null && after.size() != channel.size())) {
                throw new FhException(3, "the input " + input + " changed identity between the path check and its "
                        + "opening", "same-file");
            }
            Input opened = new Input(input, channel, after);
            channel = null;
            return opened;
        } catch (IOException e) {
            throw new FhException(6, "cannot read the input " + input + ": " + e, e);
        } finally {
            if (channel != null) {
                try {
                    channel.close();
                } catch (IOException ignored) {
                    // The failure above is the one reported.
                }
            }
        }
    }

    /**
     * Whether an options document sets a top-level {@code "check_only": true}: a scan of the
     * top-level members only (strings and nested values skipped whole), so a {@code
     * "check_only"} inside a label or an operation does not count. Malformed text is mostly
     * false here (the module refuses it), but text that is malformed after a top-level {@code
     * "check_only": true} (with an output named) gets this host's "a check writes nothing"
     * {@code bad-options} rather than the module's message: the same code and reason.
     */
    static boolean checkOnly(String options) {
        if (options == null) {
            return false;
        }
        int[] at = {skipSpace(options, 0)};
        if (at[0] >= options.length() || options.charAt(at[0]) != '{') {
            return false;
        }
        at[0]++;
        boolean check = false;
        while (true) {
            at[0] = skipSpace(options, at[0]);
            if (at[0] >= options.length() || options.charAt(at[0]) != '"') {
                return check;
            }
            String key = readString(options, at);
            if (key == null) {
                return false;
            }
            at[0] = skipSpace(options, at[0]);
            if (at[0] >= options.length() || options.charAt(at[0]) != ':') {
                return false;
            }
            at[0] = skipSpace(options, at[0] + 1);
            int start = at[0];
            if (!skipValue(options, at)) {
                return false;
            }
            if (key.equals("check_only")) {
                check = options.substring(start, at[0]).strip().equals("true");
            }
            at[0] = skipSpace(options, at[0]);
            if (at[0] < options.length() && options.charAt(at[0]) == ',') {
                at[0]++;
                continue;
            }
            return check;
        }
    }

    private static int skipSpace(String s, int i) {
        while (i < s.length() && " \t\r\n".indexOf(s.charAt(i)) >= 0) {
            i++;
        }
        return i;
    }

    /** The string at {@code at[0]} (an opening quote), decoded; {@code at[0]} past it. */
    private static String readString(String s, int[] at) {
        StringBuilder out = new StringBuilder();
        int i = at[0] + 1;
        while (i < s.length()) {
            char c = s.charAt(i++);
            if (c == '"') {
                at[0] = i;
                return out.toString();
            }
            if (c != '\\') {
                out.append(c);
                continue;
            }
            if (i >= s.length()) {
                return null;
            }
            char e = s.charAt(i++);
            switch (e) {
                case 'u' -> {
                    if (i + 4 > s.length()) {
                        return null;
                    }
                    try {
                        out.append((char) Integer.parseInt(s.substring(i, i + 4), 16));
                    } catch (NumberFormatException x) {
                        return null;
                    }
                    i += 4;
                }
                case 'n' -> out.append('\n');
                case 't' -> out.append('\t');
                case 'r' -> out.append('\r');
                case 'b' -> out.append('\b');
                case 'f' -> out.append('\f');
                default -> out.append(e);
            }
        }
        return null;
    }

    /** Skip the value at {@code at[0]}: a string, a nested object or array, or a literal. */
    private static boolean skipValue(String s, int[] at) {
        int depth = 0;
        int i = at[0];
        while (i < s.length()) {
            char c = s.charAt(i);
            if (c == '"') {
                at[0] = i;
                if (readString(s, at) == null) {
                    return false;
                }
                i = at[0];
                if (depth == 0) {
                    return true;
                }
                continue;
            }
            if (c == '{' || c == '[') {
                depth++;
            } else if (c == '}' || c == ']') {
                if (depth == 0) {
                    at[0] = i;
                    return true;
                }
                depth--;
                if (depth == 0) {
                    at[0] = i + 1;
                    return true;
                }
            } else if (c == ',' && depth == 0) {
                at[0] = i;
                return true;
            }
            i++;
        }
        at[0] = i;
        return depth == 0;
    }

    private interface Chunk {
        void accept(byte[] buffer, int n) throws IOException;
    }

    /** One pass over the open input, from its start. */
    private static void readInput(java.nio.channels.FileChannel in, byte[] buffer, java.nio.file.Path input,
            Chunk chunk) throws IOException {
        long at = 0;
        while (true) {
            java.nio.ByteBuffer b = java.nio.ByteBuffer.wrap(buffer);
            int n;
            try {
                while (b.hasRemaining()) {
                    int r = in.read(b, at + b.position());
                    if (r < 0) {
                        break;
                    }
                }
                n = b.position();
            } catch (IOException e) {
                throw new FhException(6, "cannot read the input " + input + ": " + e, e);
            }
            if (n == 0) {
                return;
            }
            at += n;
            chunk.accept(buffer, n);
        }
    }

    /**
     * The ledger document (M8, {@code snake_case}, {@code ledger_version} "1.0") with {@code
     * entry} (a migrate document's {@code ledger_entry} as JSON, or null to normalise) merged into
     * {@code ledger} (the current ledger's text; null or empty is an empty ledger). A ledger that
     * does not read, or that this engine reads but cannot write back without dropping data, is
     * {@link FhException} code 3 with reason {@code "bad-ledger"}; a conflicting entry {@code
     * "ledger-conflict"}; an entry that is not a ledger entry {@code "bad-options"}. This call
     * cannot know whether the output the entry names is in place: write the ledger (through an
     * {@link FhAtomicOutput}) only after that output is committed (M8.3).
     */
    public String ledgerMerge(String ledger, String entry) {
        byte[] l = ledger == null ? new byte[0] : ledger.getBytes(StandardCharsets.UTF_8);
        byte[] e = entry == null ? new byte[0] : entry.getBytes(StandardCharsets.UTF_8);
        return new String(core.checked("fh_migrate_ledger_merge", handle, l, e).data(), StandardCharsets.UTF_8);
    }

    private static byte[] optionsBytes(String options) {
        return options == null ? new byte[0] : options.getBytes(StandardCharsets.UTF_8);
    }

    private static void checkChunkSize(int chunkSize) {
        if (chunkSize <= 0) {
            throw new IllegalArgumentException("chunkSize must be positive, not " + chunkSize);
        }
    }

    /** Release the engine (streams made from it stay usable). */
    @Override
    public void close() {
        if (!core.poisoned()) {
            core.call("fh_engine_free", handle);
        }
    }
}
