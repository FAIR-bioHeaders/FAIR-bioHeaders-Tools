// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.io.IOException;
import java.nio.file.Files;
import java.nio.file.NoSuchFileException;
import java.nio.file.NotDirectoryException;
import java.nio.file.Path;
import java.text.Normalizer;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/**
 * The named-path check of one migrate call (specs/020 contracts/migrate.md M13.1 {@code
 * check_paths}, M10.6). The module has no file system, so this check is this host's own: its
 * failures carry a {@link FhException#reason()} and no {@link FhException#document()}.
 */
public final class FhMigratePaths {
    private FhMigratePaths() {}

    private record Named(String role, Path path, Path at, boolean exists, Object key, boolean regular,
            Object parent, String name) {}

    /**
     * Check the named paths of one migrate call; any of them may be null ({@code ledgers} may be
     * empty). Every pair that names the same file is {@link FhException} code 3 with reason
     * {@code "same-file"}, naming both roles: two existing paths by identity ({@link
     * Files#isSameFile}, so hard links and symbolic links are caught), two new paths by their
     * resolved parent directory and their name folded (NFC, upper case, lower case, NFC: {@code
     * New.fa} and {@code new.fa} collide on every system), a final symbolic link resolved first
     * even when it dangles. An output, report or ledger that exists and is not a regular file is
     * code 3 with reason {@code "bad-options"}. Call it before anything else and again before each
     * later commit: what stays racy is another process replacing a path between a check and the
     * write that follows.
     *
     * @throws IOException when a path cannot be examined
     */
    public static void check(Path input, Path output, Path report, List<Path> ledgers, Path patch)
            throws IOException {
        List<Named> named = new ArrayList<>();
        add(named, "input", input);
        add(named, "output", output);
        add(named, "report", report);
        if (ledgers != null) {
            for (int i = 0; i < ledgers.size(); i++) {
                add(named, "ledger " + i, ledgers.get(i));
            }
        }
        add(named, "patch", patch);
        for (Named n : named) {
            if (n.exists() && !n.regular() && !n.role().equals("input") && !n.role().equals("patch")) {
                throw new FhException(3, "the " + n.role() + " " + n.path() + " is not a regular file", "bad-options");
            }
        }
        for (int i = 0; i < named.size(); i++) {
            for (int j = i + 1; j < named.size(); j++) {
                Named a = named.get(i);
                Named b = named.get(j);
                if (same(a, b)) {
                    throw new FhException(3, "the " + a.role() + " " + a.path() + " and the " + b.role() + " "
                            + b.path() + " are the same file; migrate never replaces its input", "same-file");
                }
            }
        }
    }

    /** {@code check(input, output, null, List.of(), null)}. */
    public static void check(Path input, Path output) throws IOException {
        check(input, output, null, List.of(), null);
    }

    private static void add(List<Named> named, String role, Path p) throws IOException {
        if (p == null) {
            return;
        }
        // An existing file by the attributes of the path as given (the system follows its links
        // and reads its "..", so other/link/../in.fa is the file the kernel opens), never a path
        // rewritten first.
        java.nio.file.attribute.BasicFileAttributes attrs = null;
        try {
            attrs = Files.readAttributes(p, java.nio.file.attribute.BasicFileAttributes.class);
        } catch (NoSuchFileException | NotDirectoryException e) {
            attrs = null;
        } catch (IOException e) {
            throw new FhException(6, "cannot read " + p + ": " + e, e);
        }
        if (attrs != null) {
            named.add(new Named(role, p, p, true, attrs.fileKey(), attrs.isRegularFile(), null, null));
            return;
        }
        Path at = finalTarget(p);
        Path parent = at.getParent();
        Object parentKey = null;
        if (parent != null && Files.isDirectory(parent)) {
            Object key = Files.readAttributes(parent, java.nio.file.attribute.BasicFileAttributes.class).fileKey();
            parentKey = key != null ? key : parent.toRealPath();
        }
        Path file = at.getFileName();
        named.add(new Named(role, p, at, false, null, false, parentKey, fold(file == null ? "" : file.toString())));
    }

    /**
     * {@code p} absolute, its final component resolved while it is a symbolic link (even a
     * dangling one: it names the file a write would create), in a directory the system resolved
     * ({@link Path#toRealPath}). A {@code ..} is never collapsed lexically: {@code link/..} is the
     * link target's parent, as the kernel reads it. A directory that does not exist is left as
     * written: nothing can be created there.
     */
    static Path finalTarget(Path p) throws IOException {
        Path at = p.toAbsolutePath();
        try {
            for (int hops = 0; hops < 40; hops++) {
                Path name = at.getFileName();
                Path parent = at.getParent();
                if (name == null || parent == null || name.toString().equals(".") || name.toString().equals("..")) {
                    try {
                        return at.toRealPath();
                    } catch (NoSuchFileException | NotDirectoryException e) {
                        return at.normalize();
                    }
                }
                Path dir;
                try {
                    dir = parent.toRealPath();
                } catch (NoSuchFileException | NotDirectoryException e) {
                    return at.normalize();
                }
                at = dir.resolve(name);
                if (!Files.isSymbolicLink(at)) {
                    return at;
                }
                // Path.resolve keeps a ".." of the link's text for the next round's toRealPath.
                at = dir.resolve(Files.readSymbolicLink(at));
            }
        } catch (FhException e) {
            throw e;
        } catch (IOException e) {
            throw new FhException(6, "cannot read " + p + ": " + e, e);
        }
        throw new FhException(6, p + ": too many levels of symbolic links");
    }

    static String fold(String name) {
        String nfc = Normalizer.normalize(name, Normalizer.Form.NFC);
        return Normalizer.normalize(nfc.toUpperCase(Locale.ROOT).toLowerCase(Locale.ROOT), Normalizer.Form.NFC);
    }

    private static boolean same(Named a, Named b) throws IOException {
        if (a.exists() != b.exists()) {
            return false;
        }
        if (a.exists()) {
            if (a.key() != null && b.key() != null) {
                return a.key().equals(b.key());
            }
            try {
                return Files.isSameFile(a.at(), b.at());
            } catch (NoSuchFileException | NotDirectoryException e) {
                return false;
            }
        }
        if (a.parent() == null || b.parent() == null) {
            return a.at().equals(b.at());
        }
        return a.parent().equals(b.parent()) && a.name().equals(b.name());
    }
}
