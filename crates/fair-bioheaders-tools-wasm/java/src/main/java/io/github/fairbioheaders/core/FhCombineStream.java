// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.io.ByteArrayOutputStream;
import java.io.IOException;
import java.util.Objects;

/**
 * A chunked combine (interface 0.9): the sequence is fed twice, as the engine's {@code
 * combine_path} reads its file twice, and the output is {@link FhEngine#combine}'s for the same
 * sequence however either pass is split (the passes may be split differently).
 *
 * <p>Pass 1: {@link #hash} consumes each whole chunk and returns true once the input is rejected;
 * {@link #endHash} computes the checksum and validates the stamped header, and returns true when
 * pass 2 has something to write (false when rejected). Pass 2: {@link #write(byte[], int, int,
 * FhStripStream.PayloadSink)} copies a chunk into the module once and hands each output piece it
 * releases to a sink, one module call per piece of at most about 2 MiB (the header first). {@link
 * #finish} returns the combine result ({@code json}) and the last output bytes ({@code data}). The
 * module holds one chunk, one output piece and the stamped header, never the sequence.
 *
 * <p>A rejection is a result: {@link #rejected} turns true, later calls of the pass ignore their
 * chunk, and {@link #finish} returns the {@code rejected} result. Pass 2 must feed the bytes pass
 * 1 did: when it does not, {@link #finish} throws {@link FhException} code 3 (the output already
 * handed out is wrong: discard it), and one that frames differently ends {@code rejected}. Calls
 * out of order ({@code write} before {@code endHash}, {@code hash} after it) throw code 5 (state).
 * A call failure (code 4 when the module's memory runs out) finishes the stream (but not a call
 * refused before it began: README, Limits): later calls throw
 * code 5; after {@link #close} they throw code 2 (invalid handle), and closing twice is harmless.
 * A chunk that cannot be copied into the module (code 4, from the host) leaves the stream as it
 * was. The instance stays usable in every case.
 */
public final class FhCombineStream implements AutoCloseable {
    private final FhCore core;
    private final int handle;
    private boolean rejected;

    FhCombineStream(FhCore core, int handle, boolean rejected) {
        this.core = core;
        this.handle = handle;
        this.rejected = rejected;
    }

    /** The stream handle in its instance. */
    public int handle() {
        return handle;
    }

    /** Whether the input was rejected (the metadata when the stream was made, or a pass). */
    public boolean rejected() {
        return rejected;
    }

    /**
     * Pass 1: hash a chunk (all of it); true once the input is rejected.
     *
     * @throws NullPointerException if {@code chunk} is null
     */
    public boolean hash(byte[] chunk) {
        Objects.requireNonNull(chunk, "chunk");
        if (core.checked("fh_combine_stream_hash", handle, chunk).json().contains("\"rejected\"")) {
            rejected = true;
        }
        return rejected;
    }

    /** The end of pass 1: true when pass 2 is to write, false when the input is rejected. */
    public boolean endHash() {
        if (core.checked("fh_combine_stream_hash_end", handle).json().contains("\"rejected\"")) {
            rejected = true;
        }
        return !rejected;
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
                        "fh_combine_stream_write", handle, Integer.toUnsignedLong(p) + done, len - done);
                if (r.json().contains("\"rejected\"")) {
                    rejected = true;
                }
                if (r.data().length > 0) {
                    sink.accept(r.data());
                }
                if (rejected) {
                    return;
                }
                long consumed = FhStripStream.numberOf(r.json(), "consumed");
                // The module consumes something of a non-empty chunk unless it rejects; a call
                // that does not would make this loop spin.
                if (consumed <= 0 && done < len) {
                    throw new FhException(9, "fh_combine_stream_write: consumed nothing of a non-empty chunk");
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

    /** Finish: the combine result ({@code json}) and the output bytes released at the end ({@code data}). */
    public FhCore.Result finish() {
        return core.checked("fh_combine_stream_finish", handle);
    }

    /** Release the stream. */
    @Override
    public void close() {
        if (!core.poisoned()) {
            core.call("fh_stream_free", handle);
        }
    }
}
