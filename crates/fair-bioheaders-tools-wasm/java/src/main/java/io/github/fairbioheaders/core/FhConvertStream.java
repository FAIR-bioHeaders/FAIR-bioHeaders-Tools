// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.util.Objects;

/**
 * A chunked convert (interface 0.10): {@link FhEngine#convert(int, byte[], int)} of the
 * concatenated chunks however they are split, for a sequence file not held whole. Each {@link
 * #feed} consumes its whole chunk; {@link #finish} returns the convert result (JSON), with the
 * converted document as {@link FhCore.Result#data} (empty when rejected). The module holds the
 * header block (or a metadata file), never the sequence.
 *
 * <p>A feed returns true once the read has failed (the convert is rejected): later feeds read
 * nothing and return true again, and {@link #finish} returns the rejection. A call failure
 * ({@link FhException} code 4 when the module's memory runs out) finishes the stream (but not a call
 * refused before it began: README, Limits): later calls
 * throw code 5 (state); after {@link #close} they throw code 2 (invalid handle), and closing twice
 * is harmless. A chunk that cannot be copied into the module (code 4, from the host) leaves the
 * stream as it was. The instance stays usable in every case.
 */
public final class FhConvertStream implements AutoCloseable {
    private final FhCore core;
    private final int handle;

    FhConvertStream(FhCore core, int handle) {
        this.core = core;
        this.handle = handle;
    }

    /**
     * Feed a chunk; true once the read has failed (later chunks are ignored).
     *
     * @throws NullPointerException if {@code chunk} is null
     */
    public boolean feed(byte[] chunk) {
        Objects.requireNonNull(chunk, "chunk");
        return FhCore.progressComplete(core.checked("fh_convert_stream_feed", handle, chunk).json());
    }

    /** Finish: the convert result (JSON) and the converted document as its data. */
    public FhCore.Result finish() {
        return core.checked("fh_convert_stream_finish", handle);
    }

    /** Release the stream. */
    @Override
    public void close() {
        if (!core.poisoned()) {
            core.call("fh_stream_free", handle);
        }
    }
}
