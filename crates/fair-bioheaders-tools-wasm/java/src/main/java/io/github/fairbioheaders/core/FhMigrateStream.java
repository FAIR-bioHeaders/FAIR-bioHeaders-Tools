// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.util.Objects;

/**
 * A chunked migrate (interface 0.12; specs/020 contracts/migrate.md): the input is fed twice, as
 * the engine's {@code migrate_path} reads its file twice, and the document and output are {@link
 * FhEngine#migrate(int, byte[], String)}'s for the same input however either pass is split.
 *
 * <p>Pass 1: {@link #hash} consumes each whole chunk; {@link #endHash} decides the status and
 * returns true when the input migrates (feed it again; {@link #outputBytes} is the output's size)
 * and false for every other status and for a check ({@link #finish} returns the document; there
 * is no pass 2). Pass 2: {@link #write(byte[], int, int, FhStripStream.PayloadSink)} copies a
 * chunk into the module once and hands each output piece it releases to a sink, one module call
 * per piece of about 1 MiB (the header first). {@link #finish} returns the document ({@code
 * json}, the M9 {@code snake_case} document) and the last output bytes ({@code data}; a metadata
 * output arrives whole here; empty unless {@code migrated}).
 *
 * <p>The output is provisional until {@link #finish} (T054a item 27): pass 2 must feed the bytes
 * pass 1 did (compared as the raw bytes fed); when it does not, {@link #finish} returns {@code
 * refused} with {@code MIGRATE.input-changed} and the output already handed out is wrong: discard
 * it. A usage error found once the header block has ended is {@link FhException} code 3 from
 * {@link #hash}, its {@link FhException#document()} the M9.2 document. Calls out of order throw
 * code 5 (state). A call failure (code 4 when the module's memory runs out) finishes the stream
 * (but not a call refused before it began: README, Limits):
 * later calls throw code 5; after {@link #close} they throw code 2, and closing twice is harmless.
 * The instance stays usable in every case.
 */
public final class FhMigrateStream implements AutoCloseable {
    private final FhCore core;
    private final int handle;
    private long outputBytes = -1;

    FhMigrateStream(FhCore core, int handle) {
        this.core = core;
        this.handle = handle;
    }

    /** The stream handle in its instance. */
    public int handle() {
        return handle;
    }

    /** The output's size once {@link #endHash} returned true; -1 before, and when it returned false. */
    public long outputBytes() {
        return outputBytes;
    }

    /**
     * Pass 1: hash a chunk (all of it).
     *
     * @throws NullPointerException if {@code chunk} is null
     */
    public void hash(byte[] chunk) {
        Objects.requireNonNull(chunk, "chunk");
        core.checked("fh_migrate_stream_hash", handle, chunk);
    }

    /** The end of pass 1: true when the input migrates and pass 2 is to write it, false when done. */
    public boolean endHash() {
        String json = core.checked("fh_migrate_stream_hash_end", handle).json();
        if (json.startsWith("{\"progress\":\"write\"")) {
            outputBytes = FhStripStream.numberOf(json, "output_bytes");
            return true;
        }
        return false;
    }

    /**
     * Pass 2: feed {@code chunk[off, off + len)}, handing each output piece it releases to {@code
     * sink}.
     *
     * @throws NullPointerException if {@code chunk} or {@code sink} is null
     * @throws IndexOutOfBoundsException if the range is outside {@code chunk}
     */
    public void write(byte[] chunk, int off, int len, FhStripStream.PayloadSink sink) throws IOException {
        Objects.requireNonNull(chunk, "chunk");
        Objects.requireNonNull(sink, "sink");
        Objects.checkFromIndexSize(off, len, chunk.length);
        byte[] data = off == 0 && len == chunk.length ? chunk : java.util.Arrays.copyOfRange(chunk, off, off + len);
        int p = core.hold(data);
        try {
            // At least one call, so a call out of order or on a finished stream fails even for an
            // empty chunk.
            long done = 0;
            do {
                FhCore.Result r = core.checkedAt(
                        "fh_migrate_stream_write", handle, Integer.toUnsignedLong(p) + done, len - done);
                if (r.data().length > 0) {
                    sink.accept(r.data());
                }
                long consumed = FhStripStream.numberOf(r.json(), "consumed");
                // The module consumes something of a non-empty chunk; a call that does not would
                // make this loop spin.
                if (consumed <= 0 && done < len) {
                    throw new FhException(9, "fh_migrate_stream_write: consumed nothing of a non-empty chunk");
                }
                done += consumed;
            } while (done < len);
        } finally {
            core.unhold(p, len);
        }
    }

    /**
     * Pass 2: feed a chunk; every output byte it releases, concatenated (possibly none).
     *
     * @throws NullPointerException if {@code chunk} is null
     */
    public byte[] write(byte[] chunk) {
        Objects.requireNonNull(chunk, "chunk");
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        try {
            write(chunk, 0, chunk.length, out::write);
        } catch (IOException e) {
            throw new java.io.UncheckedIOException(e);
        }
        return out.toByteArray();
    }

    /** Finish: the migrate document ({@code json}) and the output bytes released at the end ({@code data}). */
    public FhCore.Result finish() {
        return core.checked("fh_migrate_stream_finish", handle);
    }

    /** Release the stream. */
    @Override
    public void close() {
        if (!core.poisoned()) {
            core.call("fh_stream_free", handle);
        }
    }
}
