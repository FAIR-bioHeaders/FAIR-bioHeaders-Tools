// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

/** A call failure (never a verdict): an {@code FH_E_*} code and the engine's message. */
public final class FhException extends RuntimeException {
    private static final String[] NAMES = {
        "ok", "null-arg", "invalid-handle", "invalid-argument", "range",
        "state", "io", "cancelled", "incompatible", "internal",
    };

    private final int code;

    public FhException(int code, String message) {
        super(message);
        this.code = code;
    }

    FhException(int code, String message, Throwable cause) {
        super(message, cause);
        this.code = code;
    }

    static FhException of(FhCore.Result r) {
        // The failure JSON is {"error", "code", "message"}; only the message is needed here.
        String message = messageOf(r.json());
        return new FhException(r.rc(), message == null ? r.json() : message);
    }

    // The "message" string of a failure document, scanned by hand (no regex: a backtracking
    // pattern recurses per character and overflows the stack on long messages).
    static String messageOf(String json) {
        String key = "\"message\":\"";
        int start = json.indexOf(key);
        if (start < 0) {
            return null;
        }
        int i = start + key.length();
        for (int j = i; j < json.length(); j++) {
            char c = json.charAt(j);
            if (c == '\\') {
                j++;
            } else if (c == '"') {
                return unescape(json.substring(i, j));
            }
        }
        return null;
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
