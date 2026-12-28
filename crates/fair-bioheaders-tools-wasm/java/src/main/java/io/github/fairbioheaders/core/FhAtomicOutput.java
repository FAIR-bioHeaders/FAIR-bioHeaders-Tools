// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

package io.github.fairbioheaders.core;

import java.io.IOException;
import java.io.OutputStream;
import java.nio.ByteBuffer;
import java.nio.channels.FileChannel;
import java.nio.file.FileAlreadyExistsException;
import java.nio.file.Files;
import java.nio.file.NoSuchFileException;
import java.nio.file.Path;
import java.nio.file.StandardCopyOption;
import java.nio.file.StandardOpenOption;
import java.nio.file.attribute.DosFileAttributeView;
import java.nio.file.attribute.PosixFileAttributeView;
import java.nio.file.attribute.PosixFilePermission;
import java.security.SecureRandom;
import java.util.Objects;
import java.util.Set;

/**
 * A file written beside its target and renamed into place (specs/020 contracts/migrate.md M10.6,
 * the engine's {@code AtomicOutput}). {@link #create} follows a symbolic target (the link is kept
 * and its target replaced), refuses one that exists and is not a regular file ({@link
 * FhException} code 3, reason {@code "bad-options"}) and creates {@code .NAME.fhmigrate-XXXXXX}
 * in the target's directory (NAME cut to 64 characters and 128 bytes) with exclusive create and
 * the target's permissions; when it cannot (a read-only directory) it is code 6 and nothing is touched. {@link #commit} syncs the file,
 * renames it over the target and syncs the directory; a failure deletes the temporary file and
 * leaves the target as it was. A write that fails deletes the temporary file too: what was
 * written is incomplete. {@link #close} without a commit deletes the temporary file
 * (commits are explicit); a write or commit after a failed write, a commit or a close is code 5.
 */
public final class FhAtomicOutput extends OutputStream {
    private static final String LETTERS = "abcdefghijklmnopqrstuvwxyz0123456789";
    private static final SecureRandom RANDOM = new SecureRandom();

    private final Path target;
    private final Path at;
    private final Path temporary;
    private FileChannel channel;
    private String state = "open";

    private FhAtomicOutput(Path target, Path at, Path temporary, FileChannel channel) {
        this.target = target;
        this.at = at;
        this.temporary = temporary;
        this.channel = channel;
    }

    /**
     * A temporary file beside {@code target}.
     *
     * @throws FhException code 3 (reason {@code "bad-options"}) when the target exists and is not a
     *     regular file, names an open descriptor or has a name this JVM cannot decode exactly, code
     *     6 when the temporary file cannot be created
     */
    public static FhAtomicOutput create(Path target) throws IOException {
        Objects.requireNonNull(target, "target");
        Path at = FhMigratePaths.finalTarget(target).toAbsolutePath();
        FhMigratePaths.writable("the output " + target, target, at);
        Set<PosixFilePermission> mode = null;
        if (Files.exists(at)) {
            if (!Files.isRegularFile(at)) {
                throw new FhException(3, "the output " + target + " is not a regular file", "bad-options");
            }
            PosixFileAttributeView posix = Files.getFileAttributeView(at, PosixFileAttributeView.class);
            if (posix != null) {
                mode = posix.readAttributes().permissions();
            }
        }
        Path dir = at.getParent();
        String name = cut(FhMigratePaths.name(at));
        for (int attempt = 1; ; attempt++) {
            StringBuilder suffix = new StringBuilder();
            for (int i = 0; i < 6; i++) {
                suffix.append(LETTERS.charAt(RANDOM.nextInt(LETTERS.length())));
            }
            Path temporary = dir.resolve("." + name + ".fhmigrate-" + suffix);
            FileChannel channel;
            try {
                channel = FileChannel.open(temporary, StandardOpenOption.CREATE_NEW, StandardOpenOption.WRITE);
            } catch (FileAlreadyExistsException e) {
                if (attempt < 16) {
                    continue;
                }
                throw new FhException(6, "cannot create a temporary file beside " + target + "; nothing was written", e);
            } catch (IOException | SecurityException e) {
                throw new FhException(6, "cannot create a temporary file beside " + target + " (" + e
                        + "); nothing was written", e);
            }
            try {
                if (mode != null) {
                    Files.setPosixFilePermissions(temporary, mode);
                }
            } catch (IOException | UnsupportedOperationException e) {
                channel.close();
                Files.deleteIfExists(temporary);
                throw new FhException(6, "cannot set the permissions of a temporary file beside " + target, e);
            }
            return new FhAtomicOutput(target, at, temporary, channel);
        }
    }

    /** At most 64 characters and 128 bytes of {@code name}, never half a character (FS-5). */
    static String cut(String name) {
        int end = 0;
        int bytes = 0;
        for (int count = 0; count < 64 && end < name.length(); count++) {
            int c = name.codePointAt(end);
            bytes += c < 0x80 ? 1 : c < 0x800 ? 2 : c < 0x10000 ? 3 : 4;
            if (bytes > 128) {
                break;
            }
            end += Character.charCount(c);
        }
        return name.substring(0, end);
    }

    /** The target as given. */
    public Path target() {
        return target;
    }

    /** The temporary file. */
    public Path temporary() {
        return temporary;
    }

    @Override
    public void write(int b) throws IOException {
        write(new byte[] {(byte) b}, 0, 1);
    }

    @Override
    public void write(byte[] b, int off, int len) throws IOException {
        Objects.checkFromIndexSize(off, len, b.length);
        if (!state.equals("open")) {
            throw new FhException(5, stateMessage());
        }
        ByteBuffer buffer = ByteBuffer.wrap(b, off, len);
        try {
            while (buffer.hasRemaining()) {
                channel.write(buffer);
            }
        } catch (IOException e) {
            state = "incomplete";
            discard();
            throw new FhException(6, "cannot write the temporary file beside " + target + ": " + e, e);
        }
    }

    /** Sync the file, rename it over the target, sync the directory. */
    public void commit() throws IOException {
        if (!state.equals("open")) {
            throw new FhException(5, stateMessage());
        }
        state = "failed";
        try {
            channel.force(true);
            channel.close();
            channel = null;
            // A read-only target on Windows is kept, whether or not the system's rename would
            // replace it (FS-8).
            DosFileAttributeView dos = Files.getFileAttributeView(at, PosixFileAttributeView.class) == null
                    ? Files.getFileAttributeView(at, DosFileAttributeView.class) : null;
            if (dos != null && Files.exists(at) && dos.readAttributes().isReadOnly()) {
                throw new IOException("the target is read-only");
            }
            Files.move(temporary, at, StandardCopyOption.ATOMIC_MOVE, StandardCopyOption.REPLACE_EXISTING);
        } catch (Throwable e) {
            // Any failure (an I/O error, a runtime or JVM error): the temporary file goes, the
            // target stays.
            discard();
            if (e instanceof IOException) {
                throw new FhException(6, "cannot put the output in place at " + target + " (" + e
                        + "); it is unchanged", e);
            }
            throw e;
        }
        state = "committed";
        // The rename is durable once the directory is synced, where it can be.
        try (FileChannel d = FileChannel.open(at.getParent(), StandardOpenOption.READ)) {
            d.force(true);
        } catch (IOException | UnsupportedOperationException e) {
            // Not every platform syncs a directory.
        }
    }

    /** Close and delete the temporary file after a failure, which is what the caller reports. */
    private void discard() {
        if (channel != null) {
            try {
                channel.close();
            } catch (IOException ignored) {
                // Deleted next.
            }
            channel = null;
        }
        try {
            Files.deleteIfExists(temporary);
        } catch (IOException ignored) {
            // The failure before it is the one reported.
        }
    }

    private String stateMessage() {
        return switch (state) {
            case "committed" -> "the atomic output is already committed";
            case "failed" -> "the atomic output's commit failed: its temporary file is deleted and the target unchanged";
            case "incomplete" -> "an earlier write to the output failed: it is incomplete and replaces nothing";
            default -> "the atomic output is closed";
        };
    }

    /** Delete the temporary file of an uncommitted output (idempotent). */
    @Override
    public void close() throws IOException {
        if (!state.equals("open")) {
            return;
        }
        state = "closed";
        if (channel != null) {
            channel.close();
            channel = null;
        }
        try {
            Files.deleteIfExists(temporary);
        } catch (NoSuchFileException e) {
            // Already gone.
        }
    }
}
