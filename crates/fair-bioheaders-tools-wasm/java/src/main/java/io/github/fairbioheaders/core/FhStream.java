// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

/** A chunked read. */
public final class FhStream implements AutoCloseable {
    private final FhCore core;
    private final int handle;
    private final int op;

    FhStream(FhCore core, int handle, int op) {
        this.core = core;
        this.handle = handle;
        this.op = op;
    }

    /** The operation ({@link FhCore#OP_VALIDATE} or {@link FhCore#OP_VERIFY}). */
    public int op() {
        return op;
    }

    /** Feed a chunk; true once the read is complete (a validate verdict needs no more input). */
    public boolean feed(byte[] chunk) {
        return core.checked("fh_stream_feed", handle, chunk).json().contains("\"complete\"");
    }

    /** Finish the read: the report (JSON). */
    public String finish() {
        return core.checked("fh_stream_finish", handle).json();
    }

    /** Release the stream. */
    @Override
    public void close() {
        if (!core.poisoned()) {
            core.call("fh_stream_free", handle);
        }
    }
}
