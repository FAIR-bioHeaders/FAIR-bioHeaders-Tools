// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.io.ByteArrayOutputStream;
import java.io.IOException;

/**
 * A chunked strip. {@link #feed(byte[], int, int, PayloadSink)} copies a chunk into the module
 * once and hands each payload piece it releases to a sink, one module call per piece; each call
 * stops once it has released about 1 MiB (at most about 2 MiB, whatever the compression ratio),
 * so memory stays bounded even for highly compressible gzip. The payload runs a little behind the
 * input: the framer holds a partial line and the header block until it can decide. {@link
 * #feed(byte[])} returns the same bytes concatenated (so it holds what the whole chunk releases).
 *
 * <p>A rejection is a result, not an exception: {@link #rejected} turns true, later chunks are
 * ignored, and {@link #finish} returns the {@code rejected} result, whose {@code written_bytes}
 * counts the payload already released (the pieces and the finish's data). That count depends on
 * where the chunks fall. A late header line is found while feeding; a truncated or corrupt gzip
 * member only at {@link #finish}, after its whole payload went out. A caller that needs
 * all-or-nothing writes a temporary file and keeps it only when {@code finish} says {@code
 * stripped}.
 */
public final class FhStripStream implements AutoCloseable {
    /** Receives payload pieces. */
    @FunctionalInterface
    public interface PayloadSink {
        void accept(byte[] piece) throws IOException;
    }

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

    /** Whether the input was rejected while feeding. */
    public boolean rejected() {
        return rejected;
    }

    /** Feed {@code chunk[off, off + len)}, handing each payload piece it releases to {@code sink}. */
    public void feed(byte[] chunk, int off, int len, PayloadSink sink) throws IOException {
        java.util.Objects.checkFromIndexSize(off, len, chunk.length);
        byte[] data = off == 0 && len == chunk.length ? chunk : java.util.Arrays.copyOfRange(chunk, off, off + len);
        int p = core.hold(data);
        try {
            // At least one call, so a finished stream reports FH_E_STATE even for an empty chunk.
            long done = 0;
            do {
                FhCore.Result r = core.checkedAt(
                        "fh_strip_stream_feed", handle, Integer.toUnsignedLong(p) + done, len - done);
                if (r.json().contains("\"rejected\"")) {
                    rejected = true;
                }
                if (r.data().length > 0) {
                    sink.accept(r.data());
                }
                if (rejected) {
                    return;
                }
                long consumed = numberOf(r.json(), "consumed");
                // The module consumes something of a non-empty chunk unless it rejects; a call
                // that does not would make this loop spin.
                if (consumed <= 0 && done < len) {
                    throw new FhException(9, "fh_strip_stream_feed: consumed nothing of a non-empty chunk");
                }
                done += consumed;
            } while (done < len);
        } finally {
            core.unhold(p, len);
        }
    }

    /** Feed a chunk: every payload byte it releases, concatenated (possibly none). */
    public byte[] feed(byte[] chunk) {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        try {
            feed(chunk, 0, chunk.length, out::write);
        } catch (IOException e) {
            throw new java.io.UncheckedIOException(e);
        }
        return out.toByteArray();
    }

    /** Finish: the strip result ({@code json}) and the payload bytes released at the end ({@code data}). */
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

    // A non-negative integer member of a module JSON document, scanned by hand.
    static long numberOf(String json, String key) {
        String k = "\"" + key + "\":";
        int i = json.indexOf(k);
        if (i < 0) {
            throw new FhException(9, "internal error: no " + key + " in " + json);
        }
        long n = 0;
        for (int j = i + k.length(); j < json.length() && Character.isDigit(json.charAt(j)); j++) {
            n = n * 10 + (json.charAt(j) - '0');
        }
        return n;
    }

    // The first string member {@code key} (no escapes expected: diagnostic codes).
    static String stringOf(String json, String key) {
        String k = "\"" + key + "\":\"";
        int i = json.indexOf(k);
        if (i < 0) {
            return null;
        }
        int start = i + k.length();
        int end = json.indexOf('"', start);
        return end < 0 ? null : json.substring(start, end);
    }
}
