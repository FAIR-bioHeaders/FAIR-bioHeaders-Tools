// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.io.IOException;
import java.math.BigInteger;
import java.nio.file.Files;
import java.nio.file.InvalidPathException;
import java.nio.file.LinkOption;
import java.nio.file.NoSuchFileException;
import java.nio.file.NotDirectoryException;
import java.nio.file.Path;
import java.nio.file.attribute.BasicFileAttributes;
import java.nio.file.attribute.PosixFileAttributeView;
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

    /** As the engine's {@code MAX_LINKS}: this many links in a row are followed. */
    private static final int MAX_LINKS = 40;

    /**
     * A named path. {@code attributes} of an existing file; for a new one, {@code at} the path a
     * write would create, {@code parent} its directory (null when there is none) and {@code name}
     * its folded name (null when it is not exact as a string: only the paths are compared then).
     */
    private record Named(String role, Path path, BasicFileAttributes attributes, Path at, Path parent,
            String name) {
        boolean written() {
            return !role.equals("input") && !role.equals("patch");
        }
    }

    /**
     * Check the named paths of one migrate call; any of them may be null ({@code ledgers} may be
     * empty). Every pair that names the same file is {@link FhException} code 3 with reason
     * {@code "same-file"}, naming both roles: two existing paths by identity ({@link
     * Files#isSameFile}, so hard links and symbolic links are caught), two new paths by their
     * resolved parent directory and their name folded (NFC, upper case, lower case, NFC: {@code
     * New.fa} and {@code new.fa} collide on every system), a final symbolic link resolved first
     * even when it dangles. An output, report or ledger that exists and is not a regular file, that
     * names an open descriptor ({@code /dev/stdout}, {@code /dev/fd/N}), or whose name this JVM
     * cannot decode exactly (bytes that are not in its file name encoding) is code 3 with reason
     * {@code "bad-options"}. Ledgers are numbered from 1 in messages. Call it before anything else and again before each
     * later commit: what stays racy is another process replacing a path between a check and the
     * write that follows.
     *
     * @throws IOException when a path cannot be examined
     */
    public static void check(Path input, Path output, Path report, List<Path> ledgers, Path patch)
            throws IOException {
        checked(input, output, report, ledgers, patch);
    }

    /** {@link #check}, returning the input's attributes as it saw them (null: there is none). */
    static BasicFileAttributes checked(Path input, Path output, Path report, List<Path> ledgers, Path patch)
            throws IOException {
        List<Named> named = new ArrayList<>();
        add(named, "input", input);
        add(named, "output", output);
        add(named, "report", report);
        if (ledgers != null) {
            for (int i = 0; i < ledgers.size(); i++) {
                add(named, "ledger " + (i + 1), ledgers.get(i));
            }
        }
        add(named, "patch", patch);
        for (Named n : named) {
            if (!n.written()) {
                continue;
            }
            writable("the " + n.role() + " " + n.path(), n.path(), n.attributes() == null ? n.at() : finalTarget(n.path()));
            if (n.attributes() != null && !n.attributes().isRegularFile()) {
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
        return named.isEmpty() || !named.get(0).role().equals("input") ? null : named.get(0).attributes();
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
        try {
            named.add(new Named(role, p, Files.readAttributes(p, BasicFileAttributes.class), null, null, null));
            return;
        } catch (IOException e) {
            if (!absent(p, e)) {
                throw new FhException(6, "cannot read " + p + ": " + e, e);
            }
        }
        Path at = finalTarget(p);
        Path parent = at.toAbsolutePath().getParent();
        named.add(new Named(role, p, null, at, parent != null && Files.isDirectory(parent) ? parent : null,
                exact(at) ? fold(name(at)) : null));
    }

    /**
     * Whether {@code e}, from looking at {@code p}, says that there is no such file: also when
     * something in its directory part is a file, for which the JDK has no exception of its own.
     */
    private static boolean absent(Path p, IOException e) {
        if (e instanceof NoSuchFileException || e instanceof NotDirectoryException) {
            return true;
        }
        for (Path up = p.toAbsolutePath().getParent(); up != null; up = up.getParent()) {
            if (Files.exists(up)) {
                return !Files.isDirectory(up);
            }
        }
        return false;
    }

    /** Whether the last name of {@code p} is exact as a string (FS-9). */
    private static boolean exact(Path p) {
        Path name = p.getFileName();
        try {
            return name == null || name.getFileSystem().getPath(name.toString()).equals(name);
        } catch (InvalidPathException e) {
            return false;
        }
    }

    /** The last name of {@code p}, empty when it has none. */
    static String name(Path p) {
        Path name = p.getFileName();
        return name == null ? "" : name.toString();
    }

    /**
     * Refuse a written role that names an open descriptor, whatever is behind it (a redirected
     * file would be replaced under the process that has it open), or whose name is not exact as a
     * string: two such names could look equal (FS-3 and FS-9 of specs/021
     * contracts/host-file-safety.md). A link whose text ends in a separator is an
     * I/O error (FS-1).
     */
    static void writable(String what, Path p, Path resolved) throws IOException {
        // Only a link's text can end in a separator here: Path.of drops one, readSymbolicLink does not.
        if (resolved.getFileName() != null && resolved.toString().endsWith(resolved.getFileSystem().getSeparator())) {
            if (Files.isDirectory(resolved)) {
                throw new FhException(3, what + " is not a regular file", "bad-options");
            }
            throw new FhException(6, what + " is a link to a directory's name, and there is none: nothing was written");
        }
        if (!exact(resolved)) {
            throw new FhException(3, what + " has a name that this JVM cannot decode exactly", "bad-options");
        }
        if (namesDescriptor(p, resolved)) {
            throw new FhException(3, what + " is an open descriptor, not a regular file", "bad-options");
        }
    }

    private static boolean namesDescriptor(Path p, Path resolved) {
        if (Files.getFileAttributeView(p, PosixFileAttributeView.class) == null) {
            return false; // Windows
        }
        Path at = p;
        for (int hops = 0; hops <= MAX_LINKS; hops++) {
            if (descriptorEntry(at)) {
                return true;
            }
            try {
                at = at.resolveSibling(Files.readSymbolicLink(at));
            } catch (IOException | UnsupportedOperationException e) {
                break;
            }
        }
        // Any other link the kernel follows although its text names nothing.
        return Files.exists(p) && !Files.exists(resolved, LinkOption.NOFOLLOW_LINKS);
    }

    /**
     * Whether {@code p} itself, before any link in its final component is followed, is an entry
     * for an open descriptor: {@code /dev/stdout}, {@code /dev/fd/N}, {@code /proc/PID/fd/N}, in
     * any spelling of the directory (the engine's {@code descriptor_entry}). N is ASCII digits, at
     * most 2^32 - 1.
     */
    private static boolean descriptorEntry(Path p) {
        String name = name(p);
        boolean number = name.matches("[0-9]+") && new BigInteger(name).bitLength() <= 32;
        if (!number && !name.equals("stdin") && !name.equals("stdout") && !name.equals("stderr")) {
            return false;
        }
        Path parent = p.toAbsolutePath().getParent();
        if (parent == null) {
            return false;
        }
        try {
            String directory = parent.toRealPath().toString();
            return number ? directory.equals("/dev/fd") || directory.matches("/proc/(.*/)?fd") : directory.equals("/dev");
        } catch (IOException e) {
            return false;
        }
    }

    /**
     * {@code p} with its final component resolved while it is a symbolic link (even a dangling
     * one: it names the file a write would create), in a directory the system resolved ({@link
     * Path#toRealPath}). A {@code ..} is never collapsed lexically: {@code link/..} is the link
     * target's parent, as the kernel reads it. With a directory that does not exist the path is
     * left as written: nothing can be created there.
     */
    static Path finalTarget(Path p) throws IOException {
        Path at = p.toAbsolutePath();
        Path written = p;
        try {
            for (int hops = 0; hops <= MAX_LINKS; hops++) {
                Path name = at.getFileName();
                Path parent = at.getParent();
                if (name == null || parent == null || name.toString().equals(".") || name.toString().equals("..")) {
                    try {
                        return at.toRealPath();
                    } catch (IOException e) {
                        if (absent(at, e)) {
                            return written;
                        }
                        throw e;
                    }
                }
                Path dir;
                try {
                    dir = parent.toRealPath();
                } catch (IOException e) {
                    if (absent(at, e)) {
                        return written;
                    }
                    throw e;
                }
                at = dir.resolve(name);
                if (!Files.isSymbolicLink(at)) {
                    return at;
                }
                // Path.resolve keeps a ".." of the link's text for the next round's toRealPath.
                Path to = Files.readSymbolicLink(at);
                at = dir.resolve(to);
                written = written.resolveSibling(to);
            }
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
        if ((a.attributes() == null) != (b.attributes() == null)) {
            return false;
        }
        if (a.attributes() != null) {
            return sameFile(a.path(), a.attributes(), b.path(), b.attributes());
        }
        if (a.parent() == null || b.parent() == null || a.name() == null || b.name() == null) {
            // As written: Windows paths are equal in any case, their strings are not.
            return a.at().equals(b.at()) && a.at().toString().equals(b.at().toString());
        }
        return a.name().equals(b.name())
                && sameFile(a.parent(), Files.readAttributes(a.parent(), BasicFileAttributes.class), b.parent(),
                        Files.readAttributes(b.parent(), BasicFileAttributes.class));
    }

    /** By file key (device and inode); where there is none (Windows) by the system (FS-10). */
    private static boolean sameFile(Path a, BasicFileAttributes ofA, Path b, BasicFileAttributes ofB)
            throws IOException {
        if (ofA.fileKey() != null && ofB.fileKey() != null) {
            return ofA.fileKey().equals(ofB.fileKey());
        }
        try {
            return Files.isSameFile(a, b);
        } catch (NoSuchFileException | NotDirectoryException e) {
            return false;
        }
    }
}
