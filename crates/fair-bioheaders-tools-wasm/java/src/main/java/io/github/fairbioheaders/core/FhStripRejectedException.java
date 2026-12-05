// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.io.IOException;

/**
 * A strip that was rejected (a late header line, a truncated or corrupt gzip member, ...), thrown
 * by {@link FhEngine#strip(java.io.InputStream, java.io.OutputStream, int, int)}. Payload may
 * already have been written: {@link #writtenBytes} says how much (it depends on the chunk
 * boundaries), so discard the output. {@link #json} is the full strip result.
 */
public final class FhStripRejectedException extends IOException {
    private final String json;
    private final long writtenBytes;
    private final String code;

    FhStripRejectedException(String json) {
        this(json, FhStripStream.numberOf(json, "written_bytes"), FhStripStream.stringOf(json, "code"));
    }

    private FhStripRejectedException(String json, long writtenBytes, String code) {
        super("strip rejected (" + code + "): " + FhException.messageOf(json) + "; " + writtenBytes
                + " payload bytes were already written");
        this.json = json;
        this.writtenBytes = writtenBytes;
        this.code = code;
    }

    /** The strip result (JSON), status {@code rejected}. */
    public String json() {
        return json;
    }

    /** Payload bytes already written to the output before the rejection. */
    public long writtenBytes() {
        return writtenBytes;
    }

    /** The diagnostic code, e.g. {@code R10.late-header} or {@code R1.gzip-truncated}. */
    public String code() {
        return code;
    }
}
