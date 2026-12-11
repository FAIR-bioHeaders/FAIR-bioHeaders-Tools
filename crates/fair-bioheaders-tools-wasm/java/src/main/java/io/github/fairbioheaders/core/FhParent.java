// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.nio.charset.StandardCharsets;
import java.util.Objects;

/**
 * One candidate parent of {@link FhEngine#verifyParentLinks}: its label (UTF-8 bytes, display
 * text only: echoed verbatim, escaped in messages, need not be unique), its container ({@code
 * FhCore.C_*}; {@link FhCore#C_AUTO} sniffs its content, never its label) and its bytes
 * (gzip/BGZF allowed). The parent's identity in the result is its index in the list. The arrays
 * are not copied: do not change them while a call reads them.
 */
public record FhParent(byte[] label, int container, byte[] data) {
    /** A parent; {@code label} and {@code data} must not be null. */
    public FhParent {
        Objects.requireNonNull(label, "label");
        Objects.requireNonNull(data, "data");
    }

    /** A parent with a text label. */
    public static FhParent of(String label, int container, byte[] data) {
        return new FhParent(label.getBytes(StandardCharsets.UTF_8), container, data);
    }

    /** A parent read with {@link FhCore#C_AUTO}. */
    public static FhParent of(String label, byte[] data) {
        return of(label, FhCore.C_AUTO, data);
    }
}
