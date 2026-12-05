// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

/**
 * A chunked strip. {@link #feed} returns the payload bytes a chunk released (often a little behind
 * the input: the framer holds a partial line and the header block until it can decide). A late
 * header line is a rejection, not an exception: {@link #rejected} turns true, later feeds return
 * nothing, and {@link #finish} returns the {@code rejected} result, whose {@code written_bytes}
 * counts the payload already released. That count depends on where the chunks fall, so a caller
 * that needs all-or-nothing holds the payload until {@code finish} says {@code stripped}.
 */
public final class FhStripStream implements AutoCloseable {
    private final FhCore core;
    private final int handle;
    private boolean rejected;

    FhStripStream(FhCore core, int handle) {
        this.core = core;
        this.handle = handle;
    }

    /** The stream handle in its instance. */
    public int handle() {
        return handle;
    }

    /** Whether a late header line rejected the input. */
    public boolean rejected() {
        return rejected;
    }

    /** Feed a chunk; the payload bytes it released (possibly none). */
    public byte[] feed(byte[] chunk) {
        FhCore.Result r = core.checked("fh_strip_stream_feed", handle, chunk);
        if (r.json().contains("\"rejected\"")) {
            rejected = true;
        }
        return r.data();
    }

    /** Finish: the strip result ({@code json}) and the payload bytes still held ({@code data}). */
    public FhCore.Result finish() {
        return core.checked("fh_strip_stream_finish", handle);
    }

    /** Release the stream. */
    @Override
    public void close() {
        if (!core.poisoned()) {
            core.call("fh_stream_free", handle);
        }
    }
}
