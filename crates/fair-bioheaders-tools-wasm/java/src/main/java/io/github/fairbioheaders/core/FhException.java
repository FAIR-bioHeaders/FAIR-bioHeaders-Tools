// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.util.regex.Matcher;
import java.util.regex.Pattern;

/** A call failure (never a verdict): an {@code FH_E_*} code and the engine's message. */
public final class FhException extends RuntimeException {
    private static final String[] NAMES = {
        "ok", "null-arg", "invalid-handle", "invalid-argument", "range",
        "state", "io", "cancelled", "incompatible", "internal",
    };
    private static final Pattern MESSAGE = Pattern.compile("\"message\":\"((?:[^\"\\\\]|\\\\.)*)\"");

    private final int code;

    public FhException(int code, String message) {
        super(message);
        this.code = code;
    }

    static FhException of(FhCore.Result r) {
        // The failure JSON is {"error", "code", "message"}; only the message is needed here.
        Matcher m = MESSAGE.matcher(r.json());
        String message = m.find() ? unescape(m.group(1)) : r.json();
        return new FhException(r.rc(), message);
    }

    private static String unescape(String s) {
        StringBuilder out = new StringBuilder();
        for (int i = 0; i < s.length(); i++) {
            char c = s.charAt(i);
            if (c != '\\' || i + 1 == s.length()) {
                out.append(c);
                continue;
            }
            char e = s.charAt(++i);
            switch (e) {
                case 'n' -> out.append('\n');
                case 't' -> out.append('\t');
                case 'r' -> out.append('\r');
                case 'b' -> out.append('\b');
                case 'f' -> out.append('\f');
                case 'u' -> {
                    out.append((char) Integer.parseInt(s.substring(i + 1, i + 5), 16));
                    i += 4;
                }
                default -> out.append(e);
            }
        }
        return out.toString();
    }

    /** The {@code FH_E_*} code. */
    public int code() {
        return code;
    }

    /** The code's name ({@code invalid-argument}, {@code internal}, ...). */
    public String error() {
        return code >= 0 && code < NAMES.length ? NAMES[code] : "unknown";
    }
}
