// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.util.Objects;

/**
 * A chunked vitalStats (interface 0.8): each {@link #feed} consumes its whole chunk,
 * synchronously, in the reference's 1 MiB windows of decompressed input; {@link #finish} returns
 * the vitalStats document, as {@link FhEngine#vitalStats(byte[])} gives for the concatenated
 * chunks however they are split. The module holds one window and the contig and scaffold length
 * lists (8 bytes a length, up to about 16 after a list doubles and about 24 while it moves),
 * never the file, so a file of any size (past 4 GiB too) can be read.
 *
 * <p>A feed returns true once the verdict (a framing rejection, or no statistics) is known: later
 * feeds read nothing and return true again, and {@link #finish} returns its document. A call
 * failure ({@link FhException} code 4 when the module's memory runs out) finishes the stream
 * (but not a call refused before it began: README, Limits):
 * later calls throw code 5 (state); after {@link #close} they throw code 2 (invalid handle), and
 * closing twice is harmless. A chunk that cannot be copied into the module (code 4, from the host)
 * leaves the stream as it was. The instance stays usable in every case.
 */
public final class FhVitalStatsStream implements AutoCloseable {
    private final FhCore core;
    private final int handle;

    FhVitalStatsStream(FhCore core, int handle) {
        this.core = core;
        this.handle = handle;
    }

    /**
     * Feed a chunk; true once the verdict is known (later chunks are ignored).
     *
     * @throws NullPointerException if {@code chunk} is null
     */
    public boolean feed(byte[] chunk) {
        Objects.requireNonNull(chunk, "chunk");
        return FhCore.progressComplete(core.checked("fh_vital_stats_stream_feed", handle, chunk).json());
    }

    /** Finish: the vitalStats document (JSON). */
    public String finish() {
        return core.checked("fh_vital_stats_stream_finish", handle).json();
    }

    /** Release the stream. */
    @Override
    public void close() {
        if (!core.poisoned()) {
            core.call("fh_stream_free", handle);
        }
    }
}
