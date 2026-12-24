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
    private final String reason;
    private final String document;

    public FhException(int code, String message) {
        this(code, message, (String) null);
    }

    FhException(int code, String message, String reason) {
        this(code, message, reason, null);
    }

    FhException(int code, String message, String reason, String document) {
        super(message);
        this.code = code;
        this.reason = reason;
        this.document = document;
    }

    FhException(int code, String message, Throwable cause) {
        super(message, cause);
        this.code = code;
        this.reason = null;
        this.document = null;
    }

    static FhException of(FhCore.Result r) {
        // The failure JSON is {"error", "code", "message"} with an optional "reason" and, for a
        // failed migrate call (interface 0.12), "document" last.
        String message = messageOf(r.json());
        return new FhException(
                r.rc(), message == null ? r.json() : message, stringOf(r.json(), "reason"),
                documentOf(r.json()));
    }

    // The "document" member: an object, the failure document's last member, after the message
    // (and the reason) end; null when there is none.
    static String documentOf(String json) {
        int from = Math.max(0, Math.max(endOf(json, "message"), endOf(json, "reason")));
        String key = ",\"document\":{";
        int start = json.indexOf(key, from);
        if (start < 0 || !json.endsWith("}")) {
            return null;
        }
        return json.substring(start + key.length() - 1, json.length() - 1);
    }

    static String messageOf(String json) {
        return stringOf(json, "message");
    }

    // A top-level string member of a failure document, scanned by hand (no regex: a
    // backtracking pattern recurses per character and overflows the stack on long messages).
    // Other members follow "message" in the document (sorted or inserted after it), so they
    // are searched for after the message ends: a message containing "reason": is skipped.
    static String stringOf(String json, String name) {
        int from = 0;
        if (!name.equals("message")) {
            int end = endOf(json, "message");
            from = end < 0 ? 0 : end;
        }
        String key = "\"" + name + "\":\"";
        int start = json.indexOf(key, from);
        if (start < 0) {
            return null;
        }
        int i = start + key.length();
        int j = closing(json, i);
        return j < 0 ? null : unescape(json.substring(i, j));
    }

    private static int endOf(String json, String name) {
        String key = "\"" + name + "\":\"";
        int start = json.indexOf(key);
        return start < 0 ? -1 : closing(json, start + key.length());
    }

    private static int closing(String json, int i) {
        for (int j = i; j < json.length(); j++) {
            char c = json.charAt(j);
            if (c == '\\') {
                j++;
            } else if (c == '"') {
                return j;
            }
        }
        return -1;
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

    /**
     * A machine-readable reason for a few failures, or null. Interface 0.9 has one:
     * {@code "sequence-changed"}, a combine stream whose second pass differs from its first
     * ({@code invalid-argument}). Interface 0.12 adds a migrate usage error's code ({@code
     * "pointer-not-found"}, {@code "bad-options"}, {@code "bad-ledger"}, {@code
     * "ledger-conflict"}, ...), and this host's own {@code "same-file"} and {@code "bad-options"}
     * ({@link FhMigratePaths}, {@link FhAtomicOutput}).
     */
    public String reason() {
        return reason;
    }

    /**
     * A failed migrate call's M9.2 error document (interface 0.12; JSON, {@code snake_case}:
     * {@code status} {@code "usage-error"} or {@code "error"}, {@code error}, ...), or null (for
     * other calls, for host misuse, code 5, and for this host's own path checks).
     */
    public String document() {
        return document;
    }

    /** The code's name ({@code invalid-argument}, {@code internal}, ...). */
    public String error() {
        return code >= 0 && code < NAMES.length ? NAMES[code] : "unknown";
    }
}
