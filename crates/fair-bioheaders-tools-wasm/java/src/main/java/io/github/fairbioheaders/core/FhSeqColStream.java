// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

/**
 * A chunked SeqCol: each {@link #feed} consumes its whole chunk, synchronously (a highly
 * compressed chunk can take a while: feed modest chunks, 64 KiB to a few MiB); {@link #finish}
 * returns the SeqCol document, as {@link FhEngine#seqcol(byte[])} gives for the concatenated
 * chunks. A feed reports only a framing rejection; a collection over the seqcol_memory_bytes limit keeps
 * answering need-more and is rejected by {@link #finish}, so that a later framing error wins.
 */
public final class FhSeqColStream implements AutoCloseable {
    private final FhCore core;
    private final int handle;

    FhSeqColStream(FhCore core, int handle) {
        this.core = core;
        this.handle = handle;
    }

    /** Feed a chunk; true once the input is rejected (later chunks are ignored). */
    public boolean feed(byte[] chunk) {
        return core.checked("fh_seqcol_stream_feed", handle, chunk).json().contains("\"rejected\"");
    }

    /** Finish: the SeqCol document (JSON). */
    public String finish() {
        return core.checked("fh_seqcol_stream_finish", handle).json();
    }

    /** Release the stream. */
    @Override
    public void close() {
        if (!core.poisoned()) {
            core.call("fh_stream_free", handle);
        }
    }
}
