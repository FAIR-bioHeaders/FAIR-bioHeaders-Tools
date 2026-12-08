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

    /** A chunked read, for inputs not held whole. */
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
     * in_memory_decompressed_bytes} (256 bytes per record plus twice its name; default 1 GiB, about
     * 4.16 million short-named records; raise it with the engine option {@code raise_limits}, to
     * at most about 1.5 GiB on this host), a {@code LIMIT.in-memory-decompressed-bytes} one,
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
