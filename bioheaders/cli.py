"""Shared command implementations for FHR metadata and sequence files."""

import argparse
import base64
import hashlib
import os
import re
import stat
import struct
import sys
import tempfile
import warnings
import zlib
from contextlib import contextmanager
from copy import deepcopy
from datetime import date
from functools import partial
from itertools import chain
from pathlib import Path

import yaml
from jsonschema.exceptions import ValidationError

from . import (
    DATA,
    END,
    GFF3_VERSION,
    HEADER,
    MAX_METADATA_BYTES,
    NonFiniteValueError,
    __version__,
    _engine,
    cross_check,
    extensions,
    fhgm,
    fhr,
    gff3_directive,
    header_text,
    is_gff3_version_line,
    jsonld,
    link_scheme_warnings,
    load_yaml,
)
from . import metadata as typed_metadata
from . import (
    read_chunks,
    record_marker_warnings,
    required_value_warnings,
    schema_warnings,
    selection,
    sequence_parts,
    validation_message,
)
from .faidx import GZIP_MAGIC, build_index
from .fhgff3_microdata import ExperimentalMicrodataWarning

# A compared GFF3 directive line is short (a taxon URL, an assembly name); this
# bounds the buffer so a hostile or broken file cannot grow it without limit.
MAX_DIRECTIVE_BYTES = 64 * 2**10

FORMATS = {
    ".json": "json",
    ".yaml": "yaml",
    ".yml": "yaml",
    ".fa": "fasta",
    ".fasta": "fasta",
    ".fas": "fasta",
    ".fna": "fasta",
    ".faa": "fasta",
    ".ffn": "fasta",
    ".frn": "fasta",
    ".fsa": "fasta",
    ".mpfa": "fasta",
    ".gfa": "gfa",
    ".gff3": "gff3",
    ".gff": "gff3",
    ".html": "microdata",
    ".jsonld": "jsonld",
}

# Sequence extensions a default combine output replaces. Other suffixes, such as
# an accession version (GCF_000001405.40), are kept and the header extension is
# appended, so separate inputs keep separate default outputs. Derived from FORMATS
# so every suffix combine replaces is also one the other commands infer.
SEQUENCE_SUFFIXES = tuple(
    suffix for suffix, kind in FORMATS.items() if kind in ("fasta", "gfa", "gff3")
)


# Output paths with these extensions are written as BGZF; input compression is
# detected from the gzip magic bytes, not the extension.
COMPRESSED_SUFFIXES = (".gz", ".bgz")
FORMAT_NAMES = {
    "json": "json",
    "yaml": "yaml",
    "fasta": "fasta",
    "gfa": "gfa",
    "gff3": "gff3",
    "html": "microdata",
    "jsonld": "jsonld",
}
STANDARD_STREAM = "-"


def is_compressed_path(path):
    return Path(path).suffix.lower() in COMPRESSED_SUFFIXES


def _uncompressed_path(path):
    path = Path(path)
    return path.with_suffix("") if is_compressed_path(path) else path


def file_format(path):
    try:
        return FORMATS[_uncompressed_path(path).suffix.lower()]
    except KeyError:
        raise ValueError(f"Unsupported file extension: {path}") from None


class _PrefixedStream:
    """A readable stream that returns ``prefix`` before the rest of ``stream``."""

    def __init__(self, prefix, stream):
        self.prefix = prefix
        self.stream = stream

    def read(self, size=-1):
        if not self.prefix:
            return self.stream.read(size)
        if size is None or size < 0:
            data, self.prefix = self.prefix + self.stream.read(), b""
            return data
        data, self.prefix = self.prefix[:size], self.prefix[size:]
        if len(data) < size:
            data += self.stream.read(size - len(data)) or b""
        return data


class _GzipStream:
    """Stream gzip/BGZF with R1 header CRC and trailing-data checks.

    zlib's gzip mode checks FHCRC; GzipFile silently ignores it. Members are
    decoded separately so final NUL padding remains allowed without accepting
    arbitrary trailing bytes. Output chunks stay bounded for pipe inputs.
    """

    def __init__(self, stream, name):
        self.stream = stream
        self.name = name
        self.decoder = zlib.decompressobj(31)
        self.pending = b""
        self.output = bytearray()
        self.finished = False
        self.padding = False

    def _chunk(self):
        if not self.pending:
            self.pending = self.stream.read(65536)
        if self.decoder.eof:
            if not self.pending:
                self.finished = True
                return
            if self.pending.startswith(b"\0") or self.padding:
                self.padding = True
                if self.pending.strip(b"\0"):
                    raise ValueError("non-gzip data after final member")
                self.pending = b""
                return
            self.decoder = zlib.decompressobj(31)
        if not self.pending:
            raise EOFError("truncated gzip member")
        self.output.extend(self.decoder.decompress(self.pending, 65536))
        self.pending = (
            self.decoder.unused_data
            if self.decoder.eof
            else self.decoder.unconsumed_tail
        )

    def read(self, size=-1):
        try:
            if size == 0:
                return b""
            while not self.finished and (size < 0 or len(self.output) < size):
                self._chunk()
            if size < 0:
                result = bytes(self.output)
                self.output.clear()
            else:
                result = bytes(self.output[:size])
                del self.output[:size]
            return result
        except (EOFError, zlib.error, ValueError) as error:
            reason = str(error) or type(error).__name__
            raise ValueError(f"Invalid gzip input {self.name}: {reason}") from None


@contextmanager
def open_input(path):
    """Open ``path`` (``-`` for stdin) for reading bytes.

    Gzip and BGZF input, recognized by its magic bytes, is decompressed as it is
    read, so checksums cover the decompressed FASTA/GFA bytes.
    """
    if path == STANDARD_STREAM:
        stream, name = sys.stdin.buffer, "<stdin>"
        context = None
    else:
        stream = context = Path(path).open("rb")
        name = os.fspath(path)
    try:
        magic = b""
        while len(magic) < len(GZIP_MAGIC):
            data = stream.read(len(GZIP_MAGIC) - len(magic))
            if not data:
                break
            magic += data
        result = _PrefixedStream(magic, stream)
        yield _GzipStream(result, name) if magic == GZIP_MAGIC else result
    finally:
        if context is not None:
            context.close()


BGZF_BLOCK_SIZE = 0xFF00  # Uncompressed bytes per block, as in htslib.
BGZF_MAX_BLOCK = 0x10000  # Compressed block size limit, header and trailer included.
BGZF_EOF = bytes.fromhex("1f8b08040000000000ff0600424302001b0003000000000000000000")


class BgzfWriter:
    """Write BGZF (blocked gzip, as read by htslib and ``samtools faidx``).

    Each block of at most ``BGZF_BLOCK_SIZE`` bytes is a gzip member whose ``BC``
    extra subfield gives its total size minus one; the standard empty block
    marks the end of the file. ``close`` writes the remaining data and the end
    marker but does not close the underlying stream.
    """

    def __init__(self, stream, level=zlib.Z_DEFAULT_COMPRESSION):
        self.stream = stream
        self.level = level
        self.buffer = b""

    def write(self, data):
        size = len(data)
        data = bytes(data)
        if self.buffer:
            needed = BGZF_BLOCK_SIZE - len(self.buffer)
            self.buffer += data[:needed]
            data = data[needed:]
            if len(self.buffer) < BGZF_BLOCK_SIZE:
                return size
            self._block(self.buffer)
            self.buffer = b""
        start = 0
        while len(data) - start >= BGZF_BLOCK_SIZE:
            self._block(data[start : start + BGZF_BLOCK_SIZE])
            start += BGZF_BLOCK_SIZE
        self.buffer = data[start:]
        return size

    def writelines(self, lines):
        for line in lines:
            self.write(line)

    def _block(self, data):
        compressor = zlib.compressobj(self.level, zlib.DEFLATED, -15)
        compressed = compressor.compress(data) + compressor.flush()
        if 18 + len(compressed) + 8 > BGZF_MAX_BLOCK:  # Incompressible: split.
            half = len(data) // 2
            self._block(data[:half])
            self._block(data[half:])
            return
        header = struct.pack(
            "<4BI2BH2BHH",
            0x1F,
            0x8B,
            8,  # Deflate.
            4,  # FEXTRA.
            0,  # MTIME.
            0,
            0xFF,  # Unknown OS.
            6,  # XLEN.
            ord("B"),
            ord("C"),
            2,
            18 + len(compressed) + 8 - 1,  # BSIZE.
        )
        trailer = struct.pack("<II", zlib.crc32(data), len(data))
        self.stream.write(header + compressed + trailer)

    def close(self):
        if self.buffer:
            self._block(self.buffer)
            self.buffer = b""
        self.stream.write(BGZF_EOF)


def read_metadata(path, content=None, format_name=None, ignore_unknown_terms=False):
    """Read metadata in any format; ``ignore_unknown_terms`` applies to JSON-LD only."""
    format_name = format_name or file_format(path)
    data = fhr()
    read = getattr(data, "input_" + format_name)
    if format_name == "jsonld":
        read = partial(read, ignore_unknown_terms=ignore_unknown_terms)
    if content is None:
        with open_input(path) as stream:
            read(stream)
    else:
        read(content)
    return data


def write_metadata(data, path, format_name=None, **options):
    format_name = format_name or file_format(path)
    content = getattr(data, "output_" + format_name)(**options)
    if format_name == "gff3":
        # A GFF3 file must begin with ##gff-version 3, and its FHR header lines
        # must follow it (docs/FHGFF3.md G1). output_gff3 writes only the header,
        # so convert adds the version line that combine puts before it.
        content = GFF3_VERSION.decode("ascii") + "\n" + content
    if path == STANDARD_STREAM or is_compressed_path(path):
        write_to(path, lambda output: output.write(content.encode("utf-8")))
    else:
        write_output(path, lambda output: output.write(content), "w", encoding="utf-8")


def write_to(path, write):
    """Call ``write`` with a binary file object for ``path`` (``-`` for stdout).

    Paths ending in ``.gz`` or ``.bgz`` receive BGZF and other paths plain bytes,
    written atomically by ``write_output``. Stdout is never compressed.
    """
    if path == STANDARD_STREAM:
        write(sys.stdout.buffer)
        sys.stdout.buffer.flush()
    elif is_compressed_path(path):

        def compressed(output):
            stream = BgzfWriter(output)
            write(stream)
            stream.close()

        write_output(path, compressed)
    else:
        write_output(path, write)


def write_output(path, write, mode="wb", **options):
    """Call ``write`` with a file object, then atomically replace ``path``.

    A temporary file in the destination directory receives the output and only
    replaces the destination once ``write`` has succeeded, so a failure never
    leaves partial output. Existing non-regular files such as ``/dev/null`` are
    written directly.
    """
    target = os.path.realpath(path)
    try:
        status = os.stat(target)
    except FileNotFoundError:
        umask = os.umask(0)
        os.umask(umask)
        permissions = 0o666 & ~umask
    else:
        if not stat.S_ISREG(status.st_mode):
            with open(path, mode, **options) as output:
                write(output)
            return
        permissions = stat.S_IMODE(status.st_mode)
    directory, name = os.path.split(target)
    try:
        descriptor, temporary = tempfile.mkstemp(
            prefix=f".{name}.", suffix=".tmp", dir=directory
        )
    except OSError as error:
        # Report the requested path, as a direct write would.
        raise type(error)(error.errno, error.strerror, os.fspath(path)) from None
    try:
        with os.fdopen(descriptor, mode, **options) as output:
            os.chmod(temporary, permissions)
            write(output)
        os.replace(temporary, target)
    except BaseException:
        try:
            os.unlink(temporary)
        except OSError:
            pass
        raise


def _output_is_input(output, inputs):
    if output == STANDARD_STREAM:
        return False
    output = Path(output)
    inputs = [Path(path) for path in inputs if path != STANDARD_STREAM]
    if any(output.resolve() == path.resolve() for path in inputs):
        return True
    # case-folded realpath aliasing: on case-insensitive filesystems two
    # ABSENT destinations (Preview.xml / preview.xml) are the SAME future
    # file and resolve() cannot know that; over-rejecting case-variants on
    # case-sensitive systems is the safe bias (review #224 High)
    # casefold ALONE still misses Unicode-equivalent spellings (composed e+
    # acute vs e+combining) that APFS resolves to one file: normalize to a
    # common form as well (review #224 closing round, High)
    import unicodedata

    def _folded(text):
        return unicodedata.normalize("NFD", os.path.realpath(str(text)).casefold())

    folded = _folded(output)
    if any(folded == _folded(path) for path in inputs):
        return True
    return output.exists() and any(
        output.samefile(path) for path in inputs if path.exists()
    )


def _prefix(kind):
    return b";~" if kind == "fasta" else b"#~"


def _parts(chunks, kind):
    """``sequence_parts`` for a sequence kind (``fasta``, ``gfa`` or ``gff3``)."""
    return sequence_parts(chunks, _prefix(kind), gff3=kind == "gff3")


def strip_parts(chunks, kind):
    """Yield the bytes of FASTA/GFA/GFF3 chunks except FHR header lines."""
    for part, data in _parts(chunks, kind):
        if part is DATA:
            yield data


def _stripped(path, kind):
    with open_input(path) as stream:
        yield from strip_parts(read_chunks(stream), kind)


def _drain(parts):
    for _ in parts:
        pass


def strip_header(content, kind):
    return b"".join(strip_parts(read_chunks(content), kind))


# The root checksum line after its prefix (FORMAT.md R5): indentation, the key,
# spaces, a colon, spaces, the canonical base64 value (R4), plain or quoted, spaces.
_CHECKSUM_VALUE = rb"[A-Za-z0-9+/]{42}[AEIMQUYcgkosw048]="
CHECKSUM_LINE = re.compile(
    rb" *checksum *: +(?:"
    + _CHECKSUM_VALUE
    + rb"|'"
    + _CHECKSUM_VALUE
    + rb"'|\""
    + _CHECKSUM_VALUE
    + rb"\") *"
)


class SequenceScan:
    """FHR header lines and checksum state of FASTA/GFA bytes read in one pass.

    Every byte is hashed as it streams except the scalar checksum line: the root
    indentation of header lines can only decrease as lines arrive, so at most one
    candidate checksum line stays valid, and a digest copied before it excludes it.

    ``observer``, when given, is fed every chunk in that same pass. The draft FHGM
    lane uses it to keep the carrier's exact bytes for its feature-row inventory
    without reading a pipe or stdin twice; nothing else passes one, and the
    released scan is byte-for-byte unchanged."""

    def __init__(self, chunks, kind, observer=None):
        self.observer = observer
        self.prefix = _prefix(kind)
        # GFF3: the first value of each compared native directive in the
        # leading block (docs/FHGFF3.md, "Native directives").
        self.directives = {}
        # A possibly compared directive line so far, and whether the next DATA
        # piece continues the current physical line (so it cannot start one).
        self._directive_line = None
        self._continued_line = False
        in_block = True
        self.pattern = re.compile(
            b"^" + re.escape(self.prefix) + rb"[ \t]*checksum[ \t]*:"
        )
        self.header = []
        self.root_indent = None
        self.matches = 0
        self.checksum_line = None
        self.excluded = None
        try:
            self.digest = hashlib.new("sha512_256")
        except ValueError:
            self.digest = None
        self.hash_available = self.digest is not None
        for part, data in _parts(self._observed(chunks), kind):
            if part is HEADER:
                self._header_line(data)
            elif part is END:
                in_block = False
                # No more header lines: keep only the digest that can be used.
                self.digest = None
                if self.matches != 1:
                    self.excluded = None
            else:
                if in_block and kind == "gff3":
                    # Comment lines can end at a chunk boundary; hold a possible
                    # directive until its line ends so its value is not cut short.
                    self._directive_part(data)
                self._update(data)
        if in_block and kind == "gff3":
            self._finish_directive()

    def _observed(self, chunks):
        """Yield every chunk, handing each to the observer as it passes.

        The observer sees the raw stream, before ``sequence_parts`` splits it into
        header and data pieces, so the bytes it keeps are the file's exact bytes.
        With no observer this returns ``chunks`` untouched: the released path runs
        the same generator it always did."""
        if self.observer is None:
            return chunks

        def feed():
            for chunk in chunks:
                self.observer(chunk)
                yield chunk

        return feed()

    def _directive_part(self, data):
        """Buffer one DATA piece, which is a line fragment from ``sequence_parts``.

        A piece can continue the previous physical line, so a leading ``#`` is
        only a line start when the previous piece ended with a terminator. Only
        a line that starts with ``#`` is held, and at most
        ``MAX_DIRECTIVE_BYTES`` of it: values longer than that are not recorded
        (they are still hashed), so a hostile file cannot grow the buffer.
        """
        if self._continued_line:
            if self._directive_line is not None:
                if len(self._directive_line) + len(data) > MAX_DIRECTIVE_BYTES:
                    self._directive_line = None
                else:
                    self._directive_line.extend(data)
        elif data.startswith(b"#") and not self._recorded_directive_prefix(data):
            self._directive_line = (
                bytearray(data) if len(data) <= MAX_DIRECTIVE_BYTES else None
            )
        else:
            # A fresh non-comment line, or a repeat of a directive already kept:
            # drop it without buffering its continuations.
            self._directive_line = None
        self._continued_line = not data.endswith((b"\n", b"\r"))
        if not self._continued_line:
            self._finish_directive()

    def _recorded_directive_prefix(self, data):
        """Whether ``data`` repeats a native directive already recorded.

        The name must match whole: ``#!genome-build`` is a different directive
        from the recorded ``#!genome-build-accession``, not a prefix of it. An
        exact-name piece counts only when it ends the line, since otherwise the
        next chunk continues the same line (for example into ``-accession``).
        """
        text = data.rstrip(b"\r\n")
        for name in self.directives:
            encoded = name.encode("ascii")
            if text.startswith(encoded) and (
                (len(text) == len(encoded) and len(text) < len(data))
                or text[len(encoded) : len(encoded) + 1] in (b" ", b"\t")
            ):
                return True
        return False

    def _finish_directive(self):
        """Record the complete compared directive line in ``directives``, if any."""
        line = self._directive_line
        self._directive_line = None
        if line is None:
            return
        found = gff3_directive(line)
        if found is not None and found[0] not in self.directives:
            self.directives[found[0]] = found[1]

    def _update(self, data):
        if self.digest is not None:
            self.digest.update(data)
        if self.excluded is not None:
            self.excluded.update(data)

    def _header_line(self, line):
        self.header.append(line)
        metadata = line[len(self.prefix) :]
        if (
            metadata.strip()
            and not metadata.lstrip().startswith(b"#")
            and not re.match(
                rb"^(?:%|---(?:[ \t]|$)|\.\.\.(?:[ \t]|$))",
                metadata.lstrip(b" \t"),
            )
        ):
            indent = len(metadata) - len(metadata.lstrip(b" \t"))
            if self.root_indent is None or indent < self.root_indent:
                self.root_indent = indent
                self.matches = 0
                self.excluded = None
            if indent == self.root_indent and self.pattern.match(line):
                self.matches += 1
                self.checksum_line = line
                self.excluded = None
                if self.matches == 1 and self.digest is not None:
                    self.excluded = self.digest.copy()
                if self.digest is not None:
                    self.digest.update(line)
                return
        self._update(line)

    def checksum(self):
        """Return the FHR checksum after checking the checksum header line."""
        if self.matches != 1:
            raise ValueError("Expected exactly one scalar checksum header line")
        prefix = self.prefix
        # Decode and parse exactly as input_fasta/input_gfa would.
        header = load_yaml("\n".join(header_text(line, prefix) for line in self.header))
        # The excluded line must hold the whole value; continuation lines are hashed.
        try:
            value = load_yaml(header_text(self.checksum_line, prefix))
        except yaml.YAMLError:
            value = None
        if not (
            isinstance(value, dict)
            and list(value) == ["checksum"]
            and isinstance(value["checksum"], str)
            and value["checksum"]
            and isinstance(header, dict)
            and header.get("checksum") == value["checksum"]
        ):
            raise ValueError(
                "The checksum header line must contain the complete checksum value "
                "as a single-line scalar"
            )
        # The excluded line may hold nothing but the value (FORMAT.md R4, R5).
        if not CHECKSUM_LINE.fullmatch(
            self.checksum_line[len(prefix) :].rstrip(b"\r\n")
        ):
            raise ValueError(
                "The checksum header line must hold only the checksum value: 44 "
                "canonical base64 characters, optionally quoted, with no comment, "
                "tag, tab or other text (FAIR-bioHeaders-Specification "
                "docs/FORMAT.md R4 and R5)"
            )
        if not self.hash_available:
            raise ValueError(
                "SHA-512/256 is unavailable in this Python build; "
                "use a Python distribution with OpenSSL support"
            )
        return base64.b64encode(self.excluded.digest()).decode("ascii")


def checksum(content, kind):
    """Hash all original bytes except the one scalar checksum metadata line."""
    return SequenceScan(read_chunks(content), kind).checksum()


def validate_header_family(data, kind):
    """Require a header family supported by the sequence serialization."""
    allowed = {"fasta": ("FHR", "FHP"), "gfa": ("FHR",), "gff3": ("FHGFF3",)}
    if selection.fht_available():
        # PREP (FHT-Specification#9): the draft transcriptome header rides the
        # existing FASTA machinery; only the gate opens this. GFA stays FHR —
        # the FHT contract is FASTA-only (FHT-Spec docs and its fht.json).
        allowed = {**allowed, "fasta": (*allowed["fasta"], "FHT")}
    family = data.header_type()
    if family not in allowed[kind]:
        raise ValueError(
            f"{family} metadata is incompatible with {kind.upper()}; "
            f"expected {' or '.join(allowed[kind])} metadata"
        )


def combined_header(data, body, kind, lead=b""):
    """Return the header that combines ``data`` with stripped ``body`` chunks.

    ``lead`` is written before the header: a GFF3 file's ``##gff-version`` line
    (docs/FHGFF3.md G1), which ``body`` then does not include.
    """
    validate_header_family(data, kind)
    data = fhr(**deepcopy(data.__dict__))
    data.checksum = "A" * 43 + "="
    preliminary = getattr(data, "output_" + kind)().encode("utf-8")
    data.checksum = SequenceScan(chain([lead, preliminary], body), kind).checksum()
    data.fhr_validate()
    return getattr(data, "output_" + kind)().encode("utf-8")


def split_lead(chunks, kind):
    """Return ``(lead, rest)``: the GFF3 version line and the remaining chunks.

    Other kinds have no lead. A GFF3 body must start with ``##gff-version 3``,
    optionally followed by a ``.x.y`` version.
    """
    chunks = iter(chunks)
    if kind != "gff3":
        return b"", chunks
    first = b""
    for chunk in chunks:
        first += chunk
        end = min(
            (i for i in (first.find(b"\n"), first.find(b"\r")) if i >= 0), default=-1
        )
        if end >= 0:
            if first[end : end + 2] == b"\r\n":
                end += 1
            break
    else:
        end = len(first) - 1
    lead, rest = first[: end + 1], first[end + 1 :]
    if not is_gff3_version_line(lead):
        raise ValueError(
            "GFF3 must begin with ##gff-version 3, optionally with a .x.y version "
            "(FAIR-bioHeaders-Specification docs/FHGFF3.md G1)"
        )
    return lead, chain([rest], chunks)


def combine(data, content, kind):
    validate_header_family(data, kind)
    body = strip_header(content, kind)
    lead, rest = split_lead([body], kind)
    rest = b"".join(rest)
    return lead + combined_header(data, [rest], kind, lead) + rest


def parser(description):
    result = argparse.ArgumentParser(description=description)
    result.add_argument("--version", action="version", version=__version__)
    return result


# The header-type prefix for the messages run() emits. It starts as "FHR" —
# the historical label, correct while the header type is genuinely unknown (an
# unreadable file, a header whose lines cannot even be parsed) — and each
# command calls note_header_type() once the input's record has resolved its
# type, so a failure on an FHP/FHGFF3/FHT file no longer claims to be an FHR
# problem (issue #162). run() resets it per invocation; the CLI is single
# command per process, so a module global is enough and keeps every action
# signature unchanged.
_failure_label = "FHR"


def note_header_type(header_type_name):
    """Label later run() messages with this record's resolved header type."""
    global _failure_label
    _failure_label = header_type_name or "FHR"


def message_label():
    """The header-type prefix in force for messages emitted now."""
    return _failure_label


def _cli_warning(shown):
    """A ``warnings.showwarning`` for the CLI: the experimental-draft warnings
    (they carry a ``header_type``) print as ``TYPE: warning: message`` lines,
    once per run however many times the library warns, instead of Python's
    source-path-and-line form. Other warnings keep the default display."""

    def show(message, category, filename, lineno, file=None, line=None):
        label = getattr(category, "header_type", None)
        if label is None:
            return _default_showwarning(message, category, filename, lineno, file, line)
        text = f"{label}: warning: {message}"
        if text not in shown:
            shown.add(text)
            print(text, file=sys.stderr if file is None else file)

    return show


_default_showwarning = warnings.showwarning


def _label(error):
    """The label for ``error``: an input whose header type is known before its
    record loads (an HTML item scope's itemtype) carries it on the error."""
    return getattr(error, "header_type", None) or _failure_label


def run(action):
    global _failure_label
    _failure_label = "FHR"
    with warnings.catch_warnings():
        # "always": the per-run dedupe above replaces the per-location registry,
        # which would hide a second run's warning in the same process.
        for category in (
            selection.ExperimentalDraftWarning,
            fhgm.FHGMDraftWarning,
            ExperimentalMicrodataWarning,
        ):
            warnings.simplefilter("always", category)
        warnings.showwarning = _cli_warning(set())
        return _run(action)


def _run(action):
    try:
        return action() or 0
    except ValidationError as error:
        print(
            f"{_label(error)}: schema validation failed at {error.json_path}: "
            f"{validation_message(error)}",
            file=sys.stderr,
        )
        return 1
    except NonFiniteValueError as error:
        print(error, file=sys.stderr)
        return 1
    except RecursionError as error:
        print(f"{_label(error)}: metadata is nested too deeply", file=sys.stderr)
        return 1
    except MemoryError as error:
        print(
            f"{_label(error)}: out of memory while reading the input",
            file=sys.stderr,
        )
        return 1
    except BrokenPipeError as error:
        # The reader of stdout exited; avoid another error when Python exits.
        descriptor = os.open(os.devnull, os.O_WRONLY)
        try:
            os.dup2(descriptor, sys.stdout.fileno())
        finally:
            os.close(descriptor)
        print(f"{_label(error)}: output pipe closed", file=sys.stderr)
        return 1
    except (
        OSError,
        ValueError,
        TypeError,
        AttributeError,
        yaml.YAMLError,
    ) as error:
        print(f"{_label(error)}: {error}", file=sys.stderr)
        return 1
    except Exception as error:  # A bug: report it without a traceback.
        print(
            f"{_label(error)}: unexpected error " f"({type(error).__name__}): {error}",
            file=sys.stderr,
        )
        return 1


def _format_option(args_parser, flag, dest, description):
    args_parser.add_argument(
        flag,
        dest=dest,
        choices=sorted(FORMAT_NAMES),
        help=description + " (default: from the file extension; required for -)",
    )


def _format(path, name):
    if name:
        return FORMAT_NAMES[name]
    if path == STANDARD_STREAM:
        raise ValueError("Give the format of - with --from or --to")
    return file_format(path)


def _check_sequence_path(path, kind, what):
    if path != STANDARD_STREAM and file_format(path) != kind:
        raise ValueError(f"Expected a {kind.upper()} {what}")


# Each command is an ``add_arguments(parser)`` function and an action taking the
# parsed arguments; sequence actions also take the kind (``fasta`` or ``gfa``).
# The ``fhr-*`` commands and the ``bioheaders`` subcommands share them.


def _ignore_unknown_terms_option(args_parser):
    args_parser.add_argument(
        "--ignore-unknown-terms",
        action="store_true",
        help="JSON-LD input only: report terms that do not map to an FHR field as "
        "warnings instead of errors",
    )


def _convert_arguments(args_parser):
    args_parser.add_argument("input", help="input file, or - for stdin")
    args_parser.add_argument("output", help="output file, or - for stdout")
    _format_option(args_parser, "--from", "input_format", "input format")
    _format_option(args_parser, "--to", "output_format", "output format")
    _ignore_unknown_terms_option(args_parser)
    args_parser.add_argument(
        "--export-context",
        metavar="FILE",
        help="JSON-LD output only: an export context applies to the FHR schema.org "
        "export (id, url and keywords, which are not FHR fields); FHP has no export "
        "profile (provisional)",
    )
    args_parser.add_argument(
        "--jsonld-profile",
        choices=("canonical", "export"),
        default="canonical",
        help="JSON-LD output only: canonical (default) writes the round-trip form; "
        "export writes the one-way schema.org graph of FHR metadata "
        "(FAIR-bioHeaders-Specification docs/SCHEMAORG-EXPORT.md), which cannot be "
        "read back; FHP supports canonical only (provisional)",
    )


def _read_export_context(path):
    with open_input(path) as stream:
        content = stream.read(MAX_METADATA_BYTES + 1)
    if len(content) > MAX_METADATA_BYTES:
        raise ValueError("Export context exceeds the metadata size limit")
    return load_yaml(content.decode("utf-8"))


# Forms that carry no extension fields (FAIR-bioHeaders-Specification rules
# J9 and M5): the writer reports what it leaves out. FHGFF3 has the reviewed
# HTML microdata form (FHGFF3 docs/FHGFF3-MICRODATA.md, FAIR-bioHeaders-Tools
# #104) but still no JSON-LD form.
NO_EXTENSION_FORMATS = ("jsonld", "microdata")
# Sequence writers whose output can be read back only for the header families
# each format supports (see validate_header_family). Checking every direction
# stops convert from writing, for example, FHGFF3 metadata to .fasta or .gfa or
# FHP metadata to .gfa, which verify would then reject.
SEQUENCE_OUTPUT_FORMATS = ("fasta", "gfa", "gff3")


def _convert(args):
    input_format = _format(args.input, args.input_format)
    output_format = _format(args.output, args.output_format)
    if args.export_context and output_format != "jsonld":
        raise ValueError("--export-context applies only to JSON-LD output")
    if args.jsonld_profile != "canonical" and output_format != "jsonld":
        raise ValueError("--jsonld-profile applies only to JSON-LD output")
    if _output_is_input(args.output, [args.input]):
        raise ValueError("Output must differ from the input file")
    options = {}
    if args.export_context:
        options["export"] = jsonld.check_export(
            _read_export_context(args.export_context)
        )
    data = read_metadata(
        args.input,
        format_name=input_format,
        ignore_unknown_terms=args.ignore_unknown_terms,
    )
    note_header_type(data.header_type())
    _warn_schema(data)
    data.fhr_validate()
    _warn_required_values(data)
    if output_format == "jsonld" and data.header_type() == "FHGFF3":
        # JSON-LD stays unsupported for FHGFF3: its binding was not reviewed
        # or published, and #104 deliberately does not invent one downstream.
        raise ValueError("JSON-LD output is not available for FHGFF3 metadata yet")
    if output_format == "jsonld" and data.header_type() == "FHT":
        # Same discipline for the FHT draft (FHT-Specification#9): no reviewed
        # FHT JSON-LD binding, and the FHR context must not be stretched.
        raise ValueError("JSON-LD output is not available for FHT metadata yet")
    if output_format in SEQUENCE_OUTPUT_FORMATS:
        validate_header_family(data, output_format)
    if output_format in NO_EXTENSION_FORMATS:
        # JSON-LD, the export and microdata carry no extension fields (J9, M5).
        form = "export" if args.jsonld_profile == "export" else output_format
        message = extensions.left_out_message(data.__dict__, form)
        if message:
            print(f"{data.header_type()}: warning: {message}", file=sys.stderr)
    if output_format == "jsonld" and data.header_type() == "FHP":
        if args.jsonld_profile == "export":
            raise ValueError(
                "the schema.org export profile is not available for FHP metadata; "
                "FHP supports canonical JSON-LD only"
            )
        if "export" in options:
            raise ValueError(
                "an export context is not available for FHP metadata; "
                "FHP supports canonical JSON-LD only"
            )
        for path in jsonld.fhp_unmapped_keys(data.__dict__):
            print(
                f"FHP: JSON-LD: {path} has no JSON-LD term; linked-data consumers "
                "will ignore it",
                file=sys.stderr,
            )
    elif output_format == "jsonld" and args.jsonld_profile == "export":
        options["profile"] = "export"
        for path in jsonld.export_unmapped_keys(data.__dict__):
            print(
                f"FHR: JSON-LD export: {path} has no export target; it was left out",
                file=sys.stderr,
            )
    elif output_format == "jsonld":
        for path in jsonld.unmapped_keys(data.__dict__):
            print(
                f"FHR: JSON-LD: {path} has no JSON-LD term; linked-data consumers "
                "will ignore it",
                file=sys.stderr,
            )
        if "export" in options:
            missing = jsonld.bioschemas_missing(
                jsonld.to_jsonld(data.__dict__, export=options["export"])
            )
            if missing:
                print(
                    "FHR: JSON-LD: not claiming Bioschemas Dataset conformance; "
                    f"missing: {', '.join(missing)}",
                    file=sys.stderr,
                )
    write_metadata(data, args.output, output_format, **options)


def _validate_arguments(args_parser):
    args_parser.add_argument("input", help="input file, or - for stdin")
    _format_option(args_parser, "--from", "input_format", "input format")
    _ignore_unknown_terms_option(args_parser)


def _warn_schema(data):
    """Print schema-selection warnings (rule V6: a deprecated FHR 1 citation).

    Printed before validation, so a schema error that follows is read as FHR 1."""
    for message in schema_warnings(data.__dict__):
        print(f"{data.header_type()}: warning: {message}", file=sys.stderr)


def _warn_required_values(data):
    """Print conformity warnings for empty required values and for URI values
    without a link scheme (docs/FORMAT.md R14); never an error."""
    kind = data.header_type()
    for message in required_value_warnings(data.__dict__):
        print(f"{kind}: warning: {message}", file=sys.stderr)
    for message in link_scheme_warnings(data.__dict__):
        print(f"{kind}: warning: {message}", file=sys.stderr)


def _validate(args):
    input_format = _format(args.input, args.input_format)
    data = read_metadata(
        args.input,
        format_name=input_format,
        ignore_unknown_terms=args.ignore_unknown_terms,
    )
    note_header_type(data.header_type())
    _warn_schema(data)
    data.fhr_validate()
    _warn_required_values(data)
    if input_format == "fasta" and args.input != STANDARD_STREAM:
        for warning in record_marker_warnings(*_leading_header(args.input, "fasta")):
            print(f"{data.header_type()}: warning: {warning}", file=sys.stderr)
    print(f"{data.header_type()} metadata is valid.")


def _leading_header(path, kind):
    """Return the FHR header lines of ``path`` and their prefix, reading only the
    leading header block."""
    prefix = _prefix(kind)
    lines = []
    with open_input(path) as stream:
        for part, data in sequence_parts(read_chunks(stream), prefix):
            if part is END:
                break
            if part is HEADER:
                lines.append(data)
    return lines, prefix


def _stream_path(path):
    """Return whether ``path`` names an already-open descriptor (stdin, /dev/fd).

    These paths may report a regular file when stdin is redirected, but reopening
    them shares the descriptor's position (on some platforms it reads nothing the
    second time), so they are copied like a pipe.
    """
    text = os.fspath(path)
    return (
        text == "/dev/stdin"
        or text.startswith("/dev/fd/")
        or text.startswith("/proc/self/fd/")
    )


def _default_combine_output(sequence, kind, header="FHR"):
    if sequence == STANDARD_STREAM:
        return STANDARD_STREAM
    path = Path(sequence)
    if _stream_path(path):
        return STANDARD_STREAM
    try:
        regular = stat.S_ISREG(os.stat(path).st_mode)
    except OSError:
        regular = True  # Let opening the sequence report the error.
    if not regular:
        # A pipe, FIFO or device has no sensible default file name: write stdout.
        return STANDARD_STREAM
    plain = _uncompressed_path(path)
    if plain.suffix.lower() in SEQUENCE_SUFFIXES:
        output = plain.with_suffix(f".{header.lower()}.{kind}")
    else:
        # Keep version-like suffixes: GCF_000001405.39 and .40 get distinct names.
        output = plain.with_name(plain.name + f".{header.lower()}.{kind}")
    if is_compressed_path(path):
        output = output.with_name(output.name + path.suffix)
    return str(output)


def _combine_arguments(args_parser):
    args_parser.add_argument("metadata")
    args_parser.add_argument("sequence", help="sequence file, or - for stdin")
    args_parser.add_argument("-o", "--output", help="output file, or - for stdout")


@contextmanager
def _rereadable(path):
    """Yield ``path``, or a temporary copy if it can't be read twice (a FIFO,
    process substitution or device). Commands that read their input twice would
    otherwise see it empty the second time and write a file without data."""
    if path == STANDARD_STREAM:
        yield path
        return
    if not _stream_path(path) and stat.S_ISREG(os.stat(path).st_mode):
        yield path
        return
    with tempfile.TemporaryDirectory() as directory:
        copy = os.path.join(directory, "input")
        with open(path, "rb") as source, open(copy, "wb") as target:
            for chunk in iter(lambda: source.read(2**20), b""):
                target.write(chunk)
        yield copy


def _combine(args, kind):
    with _rereadable(args.sequence) as sequence:
        _combine_from(args, kind, sequence)


def _combine_from(args, kind, sequence):
    data = None
    output = args.output
    if output is None:
        # The default name follows the header type (X.fhr.fasta, X.fhp.fasta).
        data = read_metadata(args.metadata)
        note_header_type(data.header_type())
        output = _default_combine_output(args.sequence, kind, data.header_type())
    if _output_is_input(output, [args.sequence, args.metadata]):
        raise ValueError("Output must differ from the input files")
    if args.output is None and output != STANDARD_STREAM and os.path.lexists(output):
        raise ValueError(
            f"Default output {output} already exists; give -o to replace it"
        )
    if data is None:
        data = read_metadata(args.metadata)
        note_header_type(data.header_type())
    _warn_schema(data)
    validate_header_family(data, kind)
    if sequence != STANDARD_STREAM:
        # Hash the stripped sequence, then read it again to write it.
        lead, rest = split_lead(_stripped(sequence, kind), kind)
        header = combined_header(data, rest, kind, lead)
        _warn_required_values(data)

        def write(output):
            lead, rest = split_lead(_stripped(sequence, kind), kind)
            output.write(lead)
            output.write(header)
            output.writelines(rest)

        write_to(output, write)
        return
    # Stdin can be read only once: spool the stripped sequence while hashing.
    with tempfile.TemporaryFile() as spool:

        def spooled():
            for data in _stripped(STANDARD_STREAM, kind):
                spool.write(data)
                yield data

        lead, rest = split_lead(spooled(), kind)
        header = combined_header(data, rest, kind, lead)
        _warn_required_values(data)
        spool.seek(0)

        def write(output):
            lead, rest = split_lead(read_chunks(spool), kind)
            output.write(lead)
            output.write(header)
            output.writelines(rest)

        write_to(output, write)


def _strip_arguments(args_parser):
    args_parser.add_argument("input", help="input file, or - for stdin")
    args_parser.add_argument(
        "output", nargs="?", help="output file, or - for stdout (the default)"
    )


def _strip(args, kind):
    output = args.output or STANDARD_STREAM
    if _output_is_input(output, [args.input]):
        _drain(_stripped(args.input, kind))  # Report input errors first.
        raise ValueError("Output must differ from the input file")
    with _rereadable(args.input) as source:
        if output == STANDARD_STREAM and source != STANDARD_STREAM:
            # Find input errors before writing anything to stdout.
            _drain(_stripped(source, kind))
        write_to(output, lambda stream: stream.writelines(_stripped(source, kind)))


def _verify_arguments(args_parser):
    args_parser.add_argument("input", help="input file, or - for stdin")
    args_parser.add_argument(
        "--fhgm-predecessor",
        action="append",
        default=[],
        metavar="FILE",
        help=f"FHGM model checks only ({fhgm.DRAFT_ENV}=1): one prior annotation "
        "snapshot a model record's predecessor pointer may resolve against; repeat "
        "per snapshot. The lane resolves against supplied history only and never "
        "scans a directory for candidates",
    )


def directive_warnings(data, scan, kind):
    """Cross-check warnings for a GFF3 file's FHGFF3 header (never errors)."""
    if kind != "gff3" or data.header_type() != "FHGFF3":
        return []
    return cross_check(data.__dict__, scan.directives)


def _verify(args, kind):
    # The FHGM model checker needs the carrier's exact bytes as well as the scan,
    # because K4 resolves a record against the whole feature-row inventory. The
    # bytes are therefore collected inside the same single pass, up to a bound: a
    # pipe or stdin is still read exactly once, a file is not opened twice, and an
    # oversize input drops the copy and reports the model layer as not-run rather
    # than reading without limit.
    _fhgm_gate(args, kind)
    lane = fhgm.draft_support_enabled() and kind == "gff3"
    if _engine.active() and not lane:
        return _verify_engine(args, kind)
    return _verify_python(args, kind, lane)


def _verify_engine(args, kind):
    """``verify`` with the opt-in Rust engine (Project 14): the engine scans,
    parses, validates and checks the checksum; the advisory warnings and the
    output are the Python reader's."""
    metadata, engine_warnings = _engine.verify(
        args.input, kind, open_input, lambda: _verify_python(args, kind, False)
    )
    data = fhr()
    data.__dict__.update(metadata)
    note_header_type(data.header_type())
    _warn_schema(data)
    _warn_required_values(data)
    for warning in engine_warnings:
        print(f"{data.header_type()}: warning: {warning}", file=sys.stderr)
    print("Checksum verified.")
    return None


def _verify_python(args, kind, lane):
    sink = fhgm.ByteSink(fhgm.MAX_LANE_BYTES) if lane else None
    with open_input(args.input) as stream:
        scan = SequenceScan(
            read_chunks(stream), kind, observer=sink.feed if sink else None
        )
    data = fhr()
    data._input_header_lines(scan.header, scan.prefix)
    note_header_type(data.header_type())
    _warn_schema(data)
    data.fhr_validate()
    validate_header_family(data, kind)
    if data.checksum != scan.checksum():
        raise ValueError("Checksum verification failed")
    _warn_required_values(data)
    for warning in directive_warnings(data, scan, kind):
        print(f"{data.header_type()}: warning: {warning}", file=sys.stderr)
    if kind == "fasta":
        for warning in record_marker_warnings(scan.header, scan.prefix):
            print(f"{data.header_type()}: warning: {warning}", file=sys.stderr)
    print("Checksum verified.")
    if sink is None or not fhgm.carries_models(data.__dict__):
        return None
    if sink.dropped:
        print(
            f"{fhgm.lane_label()}: model result: {fhgm.NOT_RUN} (B1): the carrier is "
            f"larger than the model checker keeps in memory "
            f"({fhgm.MAX_LANE_BYTES} bytes), so no model verdict was computed"
        )
        return None
    return _fhgm_report(args, sink.bytes())


def _fhgm_gate(args, kind):
    """Refuse FHGM history input that no model checker will read.

    ``--fhgm-predecessor`` names prior snapshots for the model layer's K6
    resolution. Silently dropping it would report a pointer as unresolvable
    because of a missing option, so both the closed gate and the wrong carrier
    are errors, and the default run cannot reach either."""
    given = getattr(args, "fhgm_predecessor", None)
    if not given:
        return
    if kind != "gff3":
        raise ValueError(
            "--fhgm-predecessor applies only to GFF3 input: FHGM records ride the "
            "FHGFF3 annotation header"
        )
    if not fhgm.draft_support_enabled():
        raise ValueError(
            f"--fhgm-predecessor needs the {fhgm.lane_label()}: set {fhgm.DRAFT_ENV}=1 "
            "(model checks are explicitly opt-in and remain separate from the header verdict)"
        )


def _fhgm_report(args, raw):
    """Print the FHGM block apart from the released verdict, and report its exit.

    The released lines - the header verdict and ``Checksum verified.`` - were
    already printed by the released path; this appends the selected model block
    and returns 1 when a model rule rejects. Nothing here rewrites the released
    verdict: an FHGM rejection is labelled ``FHGM``, never ``FHGFF3``."""
    predecessors = []
    for path in getattr(args, "fhgm_predecessor", None) or []:
        with open_input(path) as stream:
            prior = stream.read(fhgm.MAX_LANE_BYTES + 1)
        if len(prior) > fhgm.MAX_LANE_BYTES:
            raise ValueError(
                f"FHGM predecessor {path} is larger than the model checker keeps in "
                f"memory ({fhgm.MAX_LANE_BYTES} bytes)"
            )
        predecessors.append(prior)
    try:
        report = fhgm.check_models(raw, predecessors=predecessors)
    except fhgm.FHGMLaneError as error:
        print(f"FHGM: {error}", file=sys.stderr)
        return 1
    for line in report.lines():
        print(line)
    return 1 if report.model == fhgm.REJECT else None


def _faidx_arguments(args_parser):
    args_parser.add_argument("input", help="FASTA file, plain or BGZF-compressed")
    args_parser.add_argument(
        "-o", "--output", help="index file, or - for stdout (default: INPUT.fai)"
    )
    args_parser.add_argument(
        "--gzi",
        help="BGZF block index file, for BGZF input only (default: INPUT.gzi)",
    )


def _faidx(args):
    source = args.input
    if source == STANDARD_STREAM or _stream_path(source):
        raise ValueError(
            "faidx needs a regular file: tools cannot use an index of stdin or a pipe"
        )
    if not stat.S_ISREG(os.stat(source).st_mode):
        raise ValueError(f"faidx needs a regular file: {source} is not one")
    if args.gzi == STANDARD_STREAM:
        raise ValueError("--gzi needs a file path; the .gzi cannot go to stdout")
    fai_path = args.output or f"{source}.fai"
    if _output_is_input(fai_path, [source]) or (
        args.gzi and _output_is_input(args.gzi, [source])
    ):
        raise ValueError("Output must differ from the input file")
    with open(source, "rb") as stream:
        fai, gzi, warnings = build_index(stream, source)
    if gzi is None and args.gzi:
        raise ValueError("--gzi applies only to BGZF input")
    gzi_path = args.gzi or f"{source}.gzi"
    if gzi is not None:
        if _output_is_input(gzi_path, [source]):
            raise ValueError("Output must differ from the input file")
        if _output_is_input(fai_path, [gzi_path]):
            raise ValueError("The .fai and .gzi outputs must differ")
    for warning in warnings:
        print(f"FHR: warning: {warning}", file=sys.stderr)

    def write_fai(*_):
        if fai_path == STANDARD_STREAM:
            sys.stdout.buffer.write(fai)
            sys.stdout.buffer.flush()
        else:
            write_output(fai_path, lambda output: output.write(fai))

    if gzi is None:
        write_fai()
    else:
        # The .gzi replaces its destination only after the .fai is written, so
        # a failure to write the .fai leaves no new .gzi without it.
        write_output(gzi_path, lambda output: (output.write(gzi), write_fai()))


METADATA_EPILOG = """\
Required: --genome, --taxon-name, --taxon-id, --version, --metadata-author,
--assembly-author, --date-created and --masking. Nothing required is invented.
The output has no checksum: bioheaders combine computes it, for example

  bioheaders metadata ... -o metadata.yaml
  bioheaders combine metadata.yaml genome.fa -o genome.fhr.fa
  bioheaders verify genome.fhr.fa

--stats-from counts every FASTA record with bases as a scaffold and splits
contigs at every run of N or n; leading and trailing N runs belong to no
contig. gcContent is 100*(G+C)/(A+C+G+T+U); other codes, N included, are
left out of both counts.

--json FILE (- for stdin) reads the same options from a JSON object whose keys
are the options without their dashes, for example

  {"genome": "mHomSap1", "taxon-name": "Homo sapiens", "taxon-id": "9606",
   "version": "1", "date-created": "2024-01-02", "masking": "soft-masked",
   "metadata-author": [{"name": "Jane Doe",
                        "orcid": "https://orcid.org/0000-0002-1825-0097"}],
   "assembly-author": [{"name": "VGP"}],
   "assembly-software": [{"name": "hifiasm", "version": "0.19.8"}],
   "stat": [{"key": "readTechnology", "value": "hifi"}]}

Repeatable options are lists; null or [] means not given. Unknown keys are
refused, and only -o and --format may accompany --json."""


def _metadata_arguments(args_parser):
    add = args_parser.add_argument
    add(
        "--type",
        dest="header_type",
        choices=typed_metadata.TYPES,
        help="header type (default: fhr; fhp and fhgff3 are not supported yet)",
    )
    add("--genome", help="name of the genome (genome)")
    add(
        "--genome-synonym",
        action="append",
        metavar="NAME",
        help="other common name of the genome; repeatable (genomeSynonym)",
    )
    add("--taxon-name", help="species name (taxon.name)")
    add(
        "--taxon-id",
        help="NCBI taxonomy id, digits only; written as "
        "https://identifiers.org/taxonomy:ID (taxon.uri)",
    )
    add(
        "--version",
        dest="assembly_version",
        help="version of the genome assembly, e.g. 1 (version)",
    )
    for flag, field in (
        ("--metadata-author", "metadataAuthor"),
        ("--assembly-author", "assemblyAuthor"),
    ):
        add(
            flag,
            action="append",
            metavar="AUTHOR",
            help="'Name' or 'Name <https://orcid.org/XXXX-XXXX-XXXX-XXXX>'; "
            f"repeatable ({field})",
        )
    add(
        "--date-created",
        metavar="YYYY-MM-DD",
        help="date the genome assembly was created, not today's date unless it "
        "was created today (dateCreated)",
    )
    add(
        "--masking",
        choices=typed_metadata.MASKING,
        help="masking applied to the assembly (masking)",
    )
    add("--voucher-specimen", help="description of the physical sample")
    add("--accession", help="accession name (accessionID.name)")
    add("--accession-url", metavar="URL", help="accession URL (accessionID.url)")
    add(
        "--instrument",
        action="append",
        help="instrument used to create the assembly; repeatable (instrument)",
    )
    add("--scholarly-article", metavar="DOI", help="DOI without a resolver prefix")
    add("--documentation", help="documentation about the genome")
    add(
        "--identifier",
        action="append",
        metavar="PREFIX:ACCESSION",
        help="identifier of the genome; repeatable (identifier)",
    )
    add(
        "--related-link",
        action="append",
        metavar="URL",
        help="related URL; repeatable (relatedLink)",
    )
    add("--funding", help="grant line item (funding)")
    add("--reuse-conditions", help="license and reuse conditions (reuseConditions)")
    add(
        "--assembly-software",
        action="append",
        metavar="NAME[=VERSION[=URI]]",
        help="assembly software; repeatable (assemblySoftware)",
    )
    add(
        "--assembly-protocol",
        metavar="URL",
        help="URI of the assembly protocol or workflow (assemblyProtocol)",
    )
    add("--seqcol-id", help="GA4GH sequence collection digest, supplied (seqcol_id)")
    add(
        "--stats-from",
        metavar="FASTA",
        help="compute vitalStats from this FASTA (plain, gzip or BGZF; - for "
        "stdin); an existing FAIR-bioHeaders header is ignored",
    )
    add(
        "--stat",
        action="append",
        metavar="KEY=VALUE",
        help="set one vitalStats field, e.g. readTechnology=hifi or a value from "
        "another statistics tool; repeatable; not a key --stats-from computes",
    )
    add(
        "--extra",
        action="append",
        metavar="x-KEY=VALUE",
        help="extension field with a string value (docs/FORMAT.md R15); repeatable",
    )
    add(
        "--json",
        dest="json_options",
        metavar="FILE",
        help="read the metadata options from this JSON document (- for stdin) "
        "instead of the command line; only -o and --format may be given with it",
    )
    add(
        "--format",
        dest="output_format",
        choices=("yaml", "json"),
        help="output format (default: from the -o extension, otherwise yaml)",
    )
    add("-o", "--output", default=STANDARD_STREAM, help="output file (default: -)")


def _read_json_options(args):
    """Fill ``args`` from the ``--json`` document; refuse metadata options given
    on the command line with it."""
    given = [
        "--" + key
        for key, (name, _) in typed_metadata.JSON_OPTIONS.items()
        if getattr(args, name) is not None
    ]
    if given:
        raise ValueError(
            f"--json: {', '.join(given)} cannot be given with --json; put "
            f"{'them' if len(given) > 1 else 'it'} in the JSON document (only -o "
            "and --format may accompany --json)"
        )
    if args.json_options == STANDARD_STREAM:
        content = sys.stdin.buffer.read(typed_metadata.MAX_JSON_BYTES + 1)
    else:
        if _output_is_input(args.output, [args.json_options]):
            raise ValueError("Output must differ from the --json document")
        with open(args.json_options, "rb") as handle:
            content = handle.read(typed_metadata.MAX_JSON_BYTES + 1)
    options = typed_metadata.options_from_json(content)
    if options.get("stats_from") == STANDARD_STREAM == args.json_options:
        raise ValueError(
            "--json -: stats-from cannot also read standard input; give a path"
        )
    for name, value in options.items():
        setattr(args, name, value)


def _metadata(args):
    if args.json_options is not None:
        _read_json_options(args)
    if args.header_type is None:
        args.header_type = "fhr"
    if args.header_type not in typed_metadata.TYPES:  # from --json
        raise ValueError(
            f"--type: {args.header_type!r} is not one of "
            f"{', '.join(typed_metadata.TYPES)}"
        )
    if args.header_type not in typed_metadata.SUPPORTED_TYPES:
        raise ValueError(
            f"--type {args.header_type}: only fhr metadata can be written yet"
        )
    # Before reading a FASTA that may be large.
    typed_metadata.require(args)
    output_format = args.output_format
    if args.output != STANDARD_STREAM:
        named = FORMATS.get(_uncompressed_path(args.output).suffix.lower())
        if named is not None and output_format not in (None, named):
            # An extension names another format (.html, .jsonld): a file named
            # for one format must not hold another.
            raise ValueError(
                f"{args.output}: --format {output_format} contradicts the extension"
            )
        if named not in ("json", "yaml") and output_format is None:
            raise ValueError(
                f"{args.output}: give a .yaml, .yml or .json output, or --format, "
                "so combine can read the metadata back"
            )
        output_format = output_format or named
    output_format = output_format or "yaml"
    if args.stats_from is not None and _output_is_input(args.output, [args.stats_from]):
        raise ValueError("Output must differ from the --stats-from FASTA")
    # Every typed value is checked before a possibly large FASTA is read.
    typed_metadata.check_record(typed_metadata.build_record(args))
    vital_stats = None
    if args.stats_from is not None:
        vital_stats, warnings = typed_metadata.fasta_stats(
            _stripped(args.stats_from, "fasta")
        )
        for warning in warnings:
            print(f"FHR: warning: {warning}", file=sys.stderr)
    record = typed_metadata.build_record(args, vital_stats)
    typed_metadata.check_record(record)
    if record["dateCreated"] > date.today().isoformat():
        print(
            f"FHR: warning: --date-created {record['dateCreated']} is in the future",
            file=sys.stderr,
        )
    gc = record.get("vitalStats", {}).get("gcContent")
    if gc is not None and 0 < gc < 1:
        print(
            f"FHR: warning: gcContent {gc} means {gc} percent, not a fraction; "
            f"write {gc * 100:g} for {gc * 100:g} percent",
            file=sys.stderr,
        )
    content = typed_metadata.render(record, output_format).encode("utf-8")
    write_to(args.output, lambda output: output.write(content))


IDENTITY_NOTICE = (
    "A match confirms file identity only, not that the translations are correct."
)
# FHGFF3 files (FAIR-bioHeaders-Specification spec 007 contracts/cli.md) get a wider notice.
ANNOTATION_NOTICE = (
    "A match confirms file identity only, not that the annotation or translations "
    "are correct."
)


def _links_arguments(args_parser):
    args_parser.add_argument(
        "input", help="FASTA, GFA or GFF3 file whose header records its parent files"
    )
    args_parser.add_argument(
        "parents",
        nargs="*",
        metavar="PARENT",
        help="candidate parent files (FASTA, GFA or GFF3, plain or gzip/BGZF)",
    )
    args_parser.add_argument(
        "--require-all",
        action="store_true",
        help="also fail when a recorded parent could not be checked",
    )


def _parent(path):
    """Return (computed checksum, header type, reason, metadata) for a candidate.

    The checksum is computed from the file's bytes (FAIR-bioHeaders-Specification R1 to R4).
    The header type comes from a FAIR-bioHeaders schema URL (FAIR-bioHeaders-Specification
    docs/SCHEMA-VERSIONS.md), or is FHR for another URL ending in /fhr.json, and is
    otherwise unknown (``None``). When no checksum can be
    computed, the checksum and metadata are ``None`` and ``reason`` says why.
    """
    suffix = _uncompressed_path(Path(path)).suffix.lower()
    kind = FORMATS.get(suffix)
    if kind not in SEQUENCE_KINDS:
        return None, None, "unsupported file type", None
    with open_input(path) as stream:
        scan = SequenceScan(read_chunks(stream), kind)
    data = fhr()
    try:
        data._input_header_lines(scan.header, scan.prefix)
        computed = scan.checksum()
    except ValueError as error:
        return None, None, str(error), None
    schema = data.__dict__.get("schema")
    if selection.parse(schema) is not None:
        found = selection.header_type(schema)
    elif isinstance(schema, str) and schema.endswith("/fhr.json"):
        found = "FHR"
    else:
        found = None
    return computed, found, None, data.__dict__


def genome_reference_result(reference, parents):
    """Compare a ``genomeReference`` with supplied FHR genomes (spec 007 D-08).

    Returns ``(status, detail, matched paths)``. Only an FHR genome whose own
    header records a SeqCol digest can be compared; no digest is computed.
    """
    genomes = [p for p in parents if p[1] is not None and p[2] == "FHR"]
    if not genomes:
        return "not checked", "no FHR genome supplied", []
    recorded = [p for p in genomes if isinstance(p[4].get("seqcol_id"), str)]
    if not recorded:
        names = ", ".join(p[0] for p in genomes)
        return "not checked", f"{names}: no seqcol_id recorded", []
    matched, different = [], []
    for path, _, _, _, metadata in recorded:
        accession = (metadata.get("accessionID") or {}).get("name")
        same = metadata["seqcol_id"] == reference.get("seqcol_id") and (
            accession is None or accession == reference.get("accession")
        )
        (matched if same else different).append(path)
    if matched:
        return "matched", ", ".join(matched), matched
    return (
        "not matched",
        "; ".join(
            f"{path} records seqcol_id {meta['seqcol_id']}"
            for path, _, _, _, meta in recorded
        ),
        [],
    )


def _verify_links(args, kind):
    """Compare recorded derivedFrom parents with files; never write anything."""
    with open_input(args.input) as stream:
        scan = SequenceScan(read_chunks(stream), kind)
    data = fhr()
    data._input_header_lines(scan.header, scan.prefix)
    note_header_type(data.header_type())
    _warn_schema(data)
    data.fhr_validate()
    if data.checksum != scan.checksum():
        raise ValueError("Checksum verification failed")
    parents = [(path,) + _parent(path) for path in args.parents]
    entries = data.__dict__.get("derivedFrom") or []
    reference = data.__dict__.get("genomeReference")
    used, explained = set(), set()
    mismatch = unchecked = False
    if not entries and not reference:
        print("no parent files recorded")
    for index, entry in enumerate(entries):
        label = f"derivedFrom[{index}] {entry['headerType']} {entry['relationship']}"
        matches = [p for p in parents if p[1] is not None and p[1] == entry["checksum"]]
        if matches:
            used.update(p[0] for p in matches)
            print(f"{label}: matched ({', '.join(p[0] for p in matches)})")
            continue
        same_type = [
            p for p in parents if p[1] is not None and p[2] == entry["headerType"]
        ]
        if same_type:
            mismatch = True
            detail = "; ".join(f"{p[0]} has checksum {p[1]}" for p in same_type)
            print(f"{label}: not matched ({detail})")
            continue
        unchecked = True
        unsupported = [p for p in parents if p[1] is None]
        explained.update(p[0] for p in unsupported)
        reason = (
            "; ".join(f"{p[0]}: {p[3]}" for p in unsupported)
            or "no supplied file of that header type"
        )
        print(f"{label}: not checked ({reason})")
    if reference:
        status, detail, matched = genome_reference_result(reference, parents)
        used.update(matched)
        mismatch = mismatch or status == "not matched"
        unchecked = unchecked or status == "not checked"
        print(f"genomeReference {reference.get('accession')}: {status} ({detail})")
    for path, computed, _, reason, _ in parents:
        if computed is not None and path not in used:
            print(f"{path}: not a recorded parent")
        elif computed is None and path not in explained:
            print(f"{path}: not checked ({reason})")
    for warning in directive_warnings(data, scan, kind):
        print(f"warning: {warning}")
    print(ANNOTATION_NOTICE if data.header_type() == "FHGFF3" else IDENTITY_NOTICE)
    if mismatch or (args.require_all and unchecked):
        return 3
    return 0


def _command(description, add_arguments, perform):
    def action():
        args_parser = parser(description)
        add_arguments(args_parser)
        return perform(args_parser.parse_args())

    return run(action)


def _sequence_command(description, add_arguments, perform, kind, path, what):
    def checked(args):
        _check_sequence_path(getattr(args, path), kind, what)
        return perform(args, kind)

    return _command(description, add_arguments, checked)


def convert_main():
    return _command(
        "Convert FAIR-bioHeaders metadata between JSON, YAML, JSON-LD, FASTA, "
        "GFA, GFF3, and HTML (FHP supports JSON-LD and HTML; FHGFF3 supports "
        "HTML microdata, not JSON-LD; FHT supports JSON/YAML/FASTA/typed HTML only when its released contract is bundled, or in an explicit development lane)",
        _convert_arguments,
        _convert,
    )


def validate_main():
    return _command(
        "Validate FHR metadata against the bundled schema",
        _validate_arguments,
        _validate,
    )


def combine_main(kind):
    return _sequence_command(
        f"Combine metadata with {kind.upper()} and calculate its FHR checksum",
        _combine_arguments,
        _combine,
        kind,
        "sequence",
        "sequence file",
    )


def strip_main(kind):
    return _sequence_command(
        f"Strip FHR metadata from {kind.upper()} without changing other bytes",
        _strip_arguments,
        _strip,
        kind,
        "input",
        "file",
    )


def checksum_main(kind):
    return _sequence_command(
        f"Validate {kind.upper()} metadata and its FHR checksum",
        _verify_arguments,
        _verify,
        kind,
        "input",
        "file",
    )


def fasta_combine_main():
    return combine_main("fasta")


def fasta_strip_main():
    return strip_main("fasta")


def fasta_validate_main():
    return checksum_main("fasta")


def gfa_combine_main():
    return combine_main("gfa")


def gfa_strip_main():
    return strip_main("gfa")


def gfa_validate_main():
    return checksum_main("gfa")


def gff3_combine_main():
    return combine_main("gff3")


def gff3_strip_main():
    return strip_main("gff3")


def gff3_validate_main():
    return checksum_main("gff3")


SEQUENCE_KINDS = ("fasta", "gfa", "gff3")


class Subcommand:
    """A ``bioheaders`` subcommand.

    ``sequence`` names the FASTA/GFA path argument of commands that take a
    ``--type``; their action receives the kind given or detected from it.
    """

    def __init__(self, name, summary, description, add_arguments, perform, **options):
        self.name = name
        self.summary = summary
        self.description = description
        self.add_arguments = add_arguments
        self.perform = perform
        self.aliases = options.get("aliases", ())
        self.sequence = options.get("sequence")
        self.epilog = options.get("epilog")

    def add_to(self, subparsers):
        extra = {}
        if self.epilog:
            extra = {
                "epilog": self.epilog,
                "formatter_class": argparse.RawDescriptionHelpFormatter,
            }
        args_parser = subparsers.add_parser(
            self.name,
            aliases=list(self.aliases),
            help=self.summary,
            description=self.description,
            **extra,
        )
        self.add_arguments(args_parser)
        if self.sequence:
            args_parser.add_argument(
                "--type",
                dest="sequence_type",
                choices=SEQUENCE_KINDS,
                help="sequence file type (default: from the file extension, "
                "ignoring .gz or .bgz; required for -)",
            )
        args_parser.set_defaults(subcommand=self)

    def __call__(self, args):
        if not self.sequence:
            return self.perform(args)
        path = getattr(args, self.sequence)
        return self.perform(args, sequence_kind(path, args.sequence_type))


def sequence_kind(path, name=None):
    """Return ``name``, or the FASTA/GFA kind of ``path`` from its extension."""
    if name:
        return name
    if path == STANDARD_STREAM:
        raise ValueError("Give the type of - with --type fasta, gfa or gff3")
    kind = file_format(path)
    if kind not in SEQUENCE_KINDS:
        raise ValueError(f"Expected a FASTA, GFA or GFF3 file: {path}")
    return kind


ASSESS_TYPES = ("auto", "fasta", "gff3", "gaf", "vcf", "gfa")
ASSESS_EPILOG = """\
Reports, for each of the 41 RDA FAIR Data Maturity Model indicators, a status
with the header lines it rests on and a suggestion for each gap. There is no
score. No network access is made unless --online is given; then only the
identifiers and URLs in the header are resolved (through doi.org,
identifiers.org or the URL itself), never file contents. Exit codes:
0 assessed (any statuses), 1 an input could not be read, 2 usage error,
3 --fail-on-mismatch and a recorded link did not match the related file.

Indicator identifiers and titles from: FAIR Data Maturity Model Working Group
(2020). FAIR Data Maturity Model. Specification and Guidelines. Research Data
Alliance. doi:10.15497/rda00050. Licensed CC BY 4.0
(https://creativecommons.org/licenses/by/4.0/). File-header interpretations
are adaptations by FAIR-bioHeaders and are not endorsed by the RDA."""


def _non_negative(text):
    value = int(text)
    if value < 0:
        raise argparse.ArgumentTypeError("must be 0 or more")
    return value


def _positive_seconds(text):
    value = float(text)
    if not value > 0 or value == float("inf"):
        raise argparse.ArgumentTypeError("must be a positive number of seconds")
    return value


def _positive(text):
    value = int(text)
    if value < 1:
        raise argparse.ArgumentTypeError("must be 1 or more")
    return value


def _assess_arguments(args_parser):
    args_parser.add_argument(
        "inputs",
        nargs="+",
        metavar="PATH",
        help="file to assess, or - for stdin; several files, or a directory with "
        "--recursive, run batch mode",
    )
    args_parser.add_argument(
        "--type",
        dest="assess_type",
        choices=ASSESS_TYPES,
        default="auto",
        help="input format (default: auto, from the content, then the file name; "
        "required for -)",
    )
    args_parser.add_argument(
        "--format",
        dest="report_format",
        choices=("text", "markdown", "json"),
        default="text",
        help="report format written to stdout (default: text)",
    )
    args_parser.add_argument(
        "--output",
        metavar="DIR",
        help="write NAME.assessment.json and NAME.assessment.md to DIR instead "
        "(batch mode: per-file reports mirroring the input tree, plus summary.json, "
        "summary.md and summary.tsv; required)",
    )
    args_parser.add_argument(
        "--recursive",
        action="store_true",
        help="descend into directories given as PATH (batch mode)",
    )
    args_parser.add_argument(
        "--include",
        action="append",
        default=[],
        metavar="GLOB",
        help="batch mode: assess only paths (relative to the directory) matching "
        "GLOB; repeatable. Hidden files are assessed only when a GLOB names them",
    )
    args_parser.add_argument(
        "--exclude",
        action="append",
        default=[],
        metavar="GLOB",
        help="batch mode: skip paths matching GLOB; repeatable",
    )
    args_parser.add_argument(
        "--jobs",
        type=_positive,
        metavar="N",
        help="batch mode: files assessed in parallel (default: CPU count, at most 8); "
        "the output does not depend on N",
    )
    args_parser.add_argument(
        "--pairs",
        metavar="TSV",
        help="batch mode: derived<TAB>related paths, relative to the directory; "
        "cannot be combined with --related",
    )
    args_parser.add_argument(
        "--record-limit",
        type=_non_negative,
        default=1000,
        metavar="N",
        help="data records sampled after the header (default: 1000; 0: header only)",
    )
    args_parser.add_argument(
        "--hash-inputs",
        action="store_true",
        help="add the SHA-256 of the whole input file (costs a full read)",
    )
    args_parser.add_argument(
        "--related",
        metavar="FILE",
        help="related file (usually the genome FASTA): verify the recorded links "
        "and compare sequence names and lengths",
    )
    args_parser.add_argument(
        "--online",
        action="store_true",
        help="resolve the identifiers and URLs in the header (opt-in; only those "
        "values are sent, never file contents; private addresses are refused)",
    )
    args_parser.add_argument(
        "--online-timeout",
        type=_positive_seconds,
        metavar="SECONDS",
        help="per-request timeout for --online (default: 10)",
    )
    args_parser.add_argument(
        "--fail-on-mismatch",
        action="store_true",
        help="exit 3 if a recorded link does not match the related file",
    )


def _assess_batch(args):
    from .assess import batch

    try:
        summary, mismatch = batch.run(
            args.inputs,
            args.output,
            pairs=args.pairs,
            jobs=args.jobs,
            related=args.related,
            include=args.include,
            exclude=args.exclude,
            recursive=args.recursive,
            record_limit=args.record_limit,
            hash_inputs=args.hash_inputs,
            type_option=None if args.assess_type == "auto" else args.assess_type,
            online=args.online,
            online_timeout=args.online_timeout,
            progress=print,
        )
    except batch.UsageError as error:
        print(f"FHR: {error}", file=sys.stderr)
        return 2
    print()
    print(batch.counts_table(summary), end="")
    print(f"\nSummary: {os.path.join(args.output, 'summary.md')}")
    for problem in summary["errors"]:
        print(f"FHR: {problem['path']}: {problem['message']}", file=sys.stderr)
    if summary["errors"]:
        return 1
    return 3 if args.fail_on_mismatch and mismatch else 0


def _assess(args):
    from .assess import assess_file, render

    if args.pairs and args.related:
        print("FHR: give --pairs or --related, not both", file=sys.stderr)
        return 2
    if args.online_timeout is not None and not args.online:
        print("FHR: --online-timeout needs --online", file=sys.stderr)
        return 2
    if (
        len(args.inputs) > 1
        or args.recursive
        and any(os.path.isdir(path) for path in args.inputs)
    ):
        return _assess_batch(args)
    (args.input,) = args.inputs
    if os.path.isdir(args.input):
        print(f"FHR: {args.input} is a directory: give --recursive", file=sys.stderr)
        return 2
    if args.pairs:
        print(
            "FHR: --pairs needs batch mode (a directory or several files)",
            file=sys.stderr,
        )
        return 2
    if args.input == STANDARD_STREAM and args.assess_type == "auto":
        print("FHR: give the format of - with --type", file=sys.stderr)
        return 2
    status = 0
    if args.related:
        from .assess import related

        scanned = related.scan(args.related)
        if scanned.error:
            print(f"FHR: related file: {scanned.error}", file=sys.stderr)
            status = 1
    report = assess_file(
        args.input,
        related=args.related,
        record_limit=args.record_limit,
        hash_inputs=args.hash_inputs,
        type_option=None if args.assess_type == "auto" else args.assess_type,
        online=args.online,
        online_timeout=args.online_timeout,
    )
    if report["input"]["scope"] == "error":
        print(f"FHR: {report['input']['error']}", file=sys.stderr)
        status = 1
    mismatch = any(
        (link.get("verification") or {}).get("verdict") == "mismatch"
        for link in report["links"]
    )
    if status == 0 and args.fail_on_mismatch and mismatch:
        status = 3
    if args.output:
        os.makedirs(args.output, exist_ok=True)
        name = "stdin" if args.input == STANDARD_STREAM else Path(args.input).name
        base = os.path.join(args.output, name + ".assessment")
        json_text = render.to_json(report)
        markdown = render.to_markdown(report)
        write_output(
            base + ".json",
            lambda out: out.write(json_text),
            "w",
            encoding="utf-8",
            newline="\n",
        )
        write_output(
            base + ".md",
            lambda out: out.write(markdown),
            "w",
            encoding="utf-8",
            newline="\n",
        )
        print(
            f"{args.input}: {report['input']['scope'].replace('_', ' ')}; report {base}.json"
        )
        return status
    render_format = {
        "text": render.to_text,
        "markdown": render.to_markdown,
        "json": render.to_json,
    }[args.report_format]
    sys.stdout.buffer.write(render_format(report).encode("utf-8"))
    sys.stdout.buffer.flush()
    return status


def _dcmi_arguments(parser):
    parser.add_argument("source", type=Path, help="complete FHR v0.4.0 JSON metadata")
    parser.add_argument(
        "context", type=Path, help="mapping-v1 assembly export context JSON"
    )
    parser.add_argument("output", type=Path, help="new preservation bundle directory")


def _export_dcmi(args):
    from .dcmi import export_assembly

    report = export_assembly(args.source, args.context, args.output)
    print(f"{report['status']}: {args.output / 'report.json'}")
    return 0 if report["status"] == "exported" else 1


def _npp_arguments(parser):
    parser.add_argument(
        "input",
        help="FASTA, GFA or GFF3 file to verify (its exact bytes are bound into "
        "the report)",
    )
    parser.add_argument(
        "--parent",
        dest="parents",
        action="append",
        default=[],
        metavar="FILE",
        help="candidate parent file for the header's recorded parents; repeat "
        "per candidate. With no candidate the parent-link layer reports not-run",
    )
    parser.add_argument(
        "--no-require-all",
        action="store_true",
        help="do not treat a recorded parent that could not be checked as a "
        "failure (default: require-all, mirroring verify-links)",
    )
    parser.add_argument(
        "--text",
        action="store_true",
        help="render a human-readable summary instead of the JSON report",
    )
    parser.add_argument(
        "--html-out",
        metavar="FILE",
        help="write the FHR HTML microdata preview (the same rendering as "
        "bioheaders convert); the html_preview layer reports its own outcome "
        "and never overrides the verification layers",
    )
    parser.add_argument(
        "--context",
        metavar="FILE",
        help="publication context YAML for the JATS projection layer (validated "
        "against the accepted slice's context contract; the projection is a "
        "separate outcome and never overrides integrity or schema results)",
    )
    parser.add_argument(
        "--jats-out",
        metavar="FILE",
        help="where to write the JATS table fragment (required with --context)",
    )


def _npp_projection(args, report):
    """Add the SEPARATE projection layer; never touches schema/integrity results.

    Prerequisites enforced here, not assumed: a fragment is only produced over
    a record whose schema AND integrity layers passed, with the digest taken
    from the verified recomputation. Identity guards from the accepted slice
    (agency pinned, no DOI conflation, declared-vs-verified checksum) can only
    BLOCK the projection; blocked states are explicit outcomes. The artifact is
    an offline deliverable: no registration, no deposit, no publication.
    """
    import hashlib

    from . import npp_jats

    # An attempted projection is an executed layer, including when blocked.
    report["not_run"].pop("jats_projection", None)
    integrity = report["layers"]["integrity"]
    schema = report["layers"]["schema"]
    if (
        schema["outcome"] != "valid"
        or integrity["outcome"] != "pass"
        or report["input"].get("stable_during_report") is not True
    ):
        report["layers"]["projection"] = {
            "outcome": "blocked",
            "issues": [
                "PREREQUISITE: schema and integrity must pass and the input must "
                "be stable during verification before any projection is claimed"
            ],
        }
    else:
        try:
            with Path(args.context).open("rb") as context_input:
                context_bytes = context_input.read(MAX_METADATA_BYTES + 1)
            if len(context_bytes) > MAX_METADATA_BYTES:
                raise ValueError("publication context exceeds metadata size limit")
            context = load_yaml(context_bytes.decode("utf-8"))
        except Exception as error:
            report["layers"]["projection"] = {
                "outcome": "blocked",
                "issues": [f"CONTEXT_UNREADABLE: {type(error).__name__}: {error}"],
            }
        else:
            fragment, issues = npp_jats.project_file(
                args.input,
                context,
                integrity["recomputed_sha512_256"],
                expected_physical_sha256=report["input"]["sha256_physical"],
                expected_physical_bytes=report["input"]["bytes"],
            )
            if issues:
                report["layers"]["projection"] = {
                    "outcome": "blocked",
                    "issues": issues,
                }
            else:
                out = Path(args.jats_out)
                try:
                    write_output(
                        out,
                        lambda output: output.write(fragment),
                        "w",
                        encoding="utf-8",
                        newline="\n",
                    )
                except OSError as error:
                    report["layers"]["projection"] = {
                        "outcome": "blocked",
                        "issues": [
                            f"OUTPUT_UNWRITABLE: {type(error).__name__}: {error}"
                        ],
                    }
                    report["outcome"] = "fail"
                    return
                report["layers"]["projection"] = {
                    "outcome": "pass",
                    "artifact": str(out),
                    "artifact_sha256": hashlib.sha256(
                        fragment.encode("utf-8")
                    ).hexdigest(),
                    "disclaimer": (
                        "offline artifact only: not registration, deposit, publication, "
                        "JATS-schema validation or production compatibility"
                    ),
                }
    if report["layers"]["projection"]["outcome"] != "pass":
        report["outcome"] = "fail"


def _npp_html_preview(args, report):
    """HTML microdata preview as its own independent layer (PR-C).

    Reuses the SUPPORTED convert path (FHR microdata binding, docs/MICRODATA.md);
    a preview is a rendering, not a verification: its outcome can neither raise
    nor soften schema/integrity/parent results. FHGFF3/FHT microdata stay
    experimental/refused per the matrix - this layer targets FHR, the accepted
    slice's source type.
    """
    import hashlib
    import subprocess

    schema = report["layers"]["schema"]
    if schema["outcome"] != "valid" or report["input"].get("header_type") != "FHR":
        report["layers"]["html_preview"] = {
            "outcome": "blocked",
            "reason": "a microdata preview requires a schema-valid FHR record",
        }
        report["outcome"] = "fail"
        return
    if args.html_out == STANDARD_STREAM:
        report["layers"]["html_preview"] = {
            "outcome": "blocked",
            "reason": "--html-out requires a file path, not stdout",
        }
        report["outcome"] = "fail"
        return
    try:
        with tempfile.TemporaryDirectory(prefix="bioheaders-npp-html-") as directory:
            snapshot = Path(directory) / "input"
            physical = hashlib.sha256()
            size = 0
            with Path(args.input).open("rb") as source, snapshot.open("wb") as saved:
                for chunk in iter(lambda: source.read(1 << 20), b""):
                    physical.update(chunk)
                    size += len(chunk)
                    saved.write(chunk)
            if (
                physical.hexdigest() != report["input"]["sha256_physical"]
                or size != report["input"]["bytes"]
            ):
                report["layers"]["html_preview"] = {
                    "outcome": "blocked",
                    "reason": (
                        "preview input differs from the physical revision bound by "
                        "the verification report"
                    ),
                }
                report["outcome"] = "fail"
                return
            done = subprocess.run(
                [
                    sys.executable,
                    "-m",
                    "bioheaders",
                    "convert",
                    "--from",
                    file_format(args.input),
                    "--to",
                    "html",
                    "--",
                    str(snapshot),
                    args.html_out,
                ],
                capture_output=True,
                env=dict(os.environ, PYTHONUTF8="1"),
            )
    except OSError as error:
        report["layers"]["html_preview"] = {
            "outcome": "fail",
            "reason": selection.escape_controls(f"{type(error).__name__}: {error}")[
                :300
            ],
        }
        report["outcome"] = "fail"
        return
    if done.returncode == 0 and not Path(args.html_out).is_file():
        # /dev/null and friends "succeed" without producing an artifact a
        # venue could consume: a passing preview REQUIRES a regular file
        # (review #224 Medium)
        report["layers"]["html_preview"] = {
            "outcome": "fail",
            "reason": "converter exited 0 but the destination is not a "
            "regular file; no artifact to report",
        }
        report["outcome"] = "fail"
        return
    if done.returncode == 0:
        try:
            raw = Path(args.html_out).read_bytes()
        except OSError as error:
            report["layers"]["html_preview"] = {
                "outcome": "fail",
                "reason": selection.escape_controls(
                    f"artifact unreadable: {type(error).__name__}: {error}"
                )[:300],
            }
            report["outcome"] = "fail"
            return
        report["layers"]["html_preview"] = {
            "outcome": "pass",
            "artifact": str(args.html_out),
            "artifact_sha256": hashlib.sha256(raw).hexdigest(),
            "disclaimer": (
                "rendering preview only: microdata carries header values, it "
                "verifies nothing and publishes nothing"
            ),
        }
    else:
        err = (done.stderr or b"").decode("utf-8", "replace").strip()
        report["layers"]["html_preview"] = {
            "outcome": "fail",
            "reason": selection.escape_controls(err)[:300],
        }
        report["outcome"] = "fail"


def _npp(args):
    """Layered verification report for the adopted NPP slice (prototype)."""
    import json

    from . import npp_report

    if args.context and not args.jats_out:
        print("ERROR: --jats-out is required with --context", file=sys.stderr)
        return 2
    if args.context and _output_is_input(
        args.jats_out, [args.input, args.context, *args.parents]
    ):
        print("ERROR: --jats-out must differ from all input files", file=sys.stderr)
        return 2
    try:
        report = npp_report.build_report(
            args.input, args.parents, require_all=not args.no_require_all
        )
    except (OSError, ValueError) as error:
        # the error string embeds the caller-supplied path: escape controls AND
        # collapse newlines so diagnostics cannot forge extra stderr lines
        # (review #221/#222 P3: escape_controls preserves LF by design)
        safe = " ".join(str(error).split())
        print(f"ERROR: {selection.escape_controls(safe)}", file=sys.stderr)
        return 1
    for destination in (args.html_out, args.jats_out):
        if (
            destination
            and destination != STANDARD_STREAM
            and os.path.exists(destination)
            and not os.path.isfile(destination)
        ):
            # opening a FIFO/socket destination (even through the converter's
            # own writer) can block forever: reject existing non-regular
            # destinations BEFORE any child runs (review #224 Medium); the
            # in-layer is_file check remains as the creation-race fallback
            print(
                f"ERROR: output destination {destination!r} is not a regular file",
                file=sys.stderr,
            )
            return 2
    if getattr(args, "html_out", None):
        if _output_is_input(
            args.html_out,
            [args.input, *args.parents]
            + ([args.context] if args.context else [])
            + ([args.jats_out] if args.jats_out else []),
        ):
            print(
                "ERROR: --html-out must differ from all inputs and --jats-out",
                file=sys.stderr,
            )
            return 2
        _npp_html_preview(args, report)
    if args.context:
        _npp_projection(args, report)
    if args.text:
        print(npp_report.render_text(report))
    else:
        print(json.dumps(report, indent=1, sort_keys=True))
    return npp_report.outcome_exit_code(report)


# FHR (reference genome) commands. Commands for other header types can be added
# as further subcommands or a separate list without changing these.
SUBCOMMANDS = (
    Subcommand(
        "convert",
        "convert metadata between JSON, YAML, JSON-LD, FASTA, GFA, GFF3, and HTML",
        "Convert FAIR-bioHeaders metadata between JSON, YAML, JSON-LD, FASTA, "
        "GFA, GFF3, and HTML (FHP supports JSON-LD and HTML; FHGFF3 supports "
        "HTML microdata, not JSON-LD; FHT supports JSON/YAML/FASTA/typed HTML only when its released contract is bundled, or in an explicit development lane)",
        _convert_arguments,
        _convert,
    ),
    Subcommand(
        "validate",
        "validate metadata against the bundled schema",
        "Validate FHR metadata against the bundled schema",
        _validate_arguments,
        _validate,
    ),
    Subcommand(
        "combine",
        "combine metadata with FASTA, GFA or GFF3 and calculate its checksum",
        "Combine metadata with FASTA, GFA or GFF3 and calculate its FHR checksum",
        _combine_arguments,
        _combine,
        sequence="sequence",
    ),
    Subcommand(
        "strip",
        "strip metadata from FASTA, GFA or GFF3 without changing other bytes",
        "Strip FHR metadata from FASTA, GFA or GFF3 without changing other bytes",
        _strip_arguments,
        _strip,
        sequence="input",
    ),
    Subcommand(
        "verify",
        "validate FASTA, GFA or GFF3 metadata and verify its checksum",
        "Validate FASTA, GFA or GFF3 metadata and its FHR checksum",
        _verify_arguments,
        _verify,
        aliases=("checksum",),
        sequence="input",
    ),
    Subcommand(
        "verify-links",
        "check recorded parent files (derivedFrom) against files on disk",
        "Check the parent files recorded in a FASTA, GFA or GFF3 header's "
        "derivedFrom against candidate files by their FAIR-bioHeaders checksums; "
        "nothing is written. Exit codes: 0 no recorded parent failed to match, 1 "
        "an input could not be read or validated, 2 usage error, 3 a recorded "
        "parent did not match (or, with --require-all, could not be checked).",
        _links_arguments,
        _verify_links,
        sequence="input",
    ),
    Subcommand(
        "assess",
        "assess how FAIR the header of a data file is (offline by default)",
        "Assess the header of a FASTA, GFF3, GAF, VCF, GFA or other text file "
        "against the RDA FAIR Data Maturity Model indicators, offline by default",
        _assess_arguments,
        _assess,
        epilog=ASSESS_EPILOG,
    ),
    Subcommand(
        "faidx",
        "write a samtools-compatible .fai (and .gzi) index for FASTA with a header",
        "Write the .fai index that samtools faidx would write, and a .gzi for BGZF "
        "input, for a FASTA file with or without a FAIR-bioHeaders header, so "
        "htslib-based tools (samtools faidx REGION, bcftools, pysam, bedtools, "
        "JBrowse, VEP) can read the file through the index. Offsets count the "
        "header bytes. Run it before those tools: samtools faidx without a region "
        "rebuilds the index and still rejects the header.",
        _faidx_arguments,
        _faidx,
    ),
    Subcommand(
        "metadata",
        "write schema-validated FHR metadata from typed fields (no checksum)",
        "Write FAIR-bioHeaders metadata (FHR) from typed command-line fields, "
        "validated against the bundled schema before it is written, optionally "
        "with vitalStats computed from a FASTA. The output has no checksum: "
        "bioheaders combine adds it.",
        _metadata_arguments,
        _metadata,
        epilog=METADATA_EPILOG,
    ),
    Subcommand(
        "export-dcmi",
        "export a fixed FHR assembly descriptive DCMI preservation bundle",
        "Project complete FHR v0.4.0 JSON and adopted mapping-v1 context to "
        "qualified DCMI Turtle, with original bytes and an explicit loss/error "
        "report. Offline; no deposit, reverse conversion or checksum verification.",
        _dcmi_arguments,
        _export_dcmi,
    ),
    Subcommand(
        "npp",
        "PROTOTYPE layered verification report for the adopted NPP/Janeway FHR slice",
        "Bind one file's exact bytes to independently decided layers - schema "
        "validity, SHA-512/256 integrity, parent-file identity (verify-links exit "
        "codes, never message text) - with unexecuted checks stated as not-run "
        "and the accepted mapping slice recorded as provenance. Exit codes: 0 all "
        "executed layers pass (recorded parents may be unchecked without "
        "--require-all candidates), 1 a layer failed or the input could not be "
        "read, 2 usage error. Prototype (FAIR-bioHeaders-Tools#169 PR-A): no JATS "
        "projection, no registration, no biological certification; production "
        "Janeway compatibility is an open gate (specification #249, Q3b).",
        _npp_arguments,
        _npp,
    ),
)


def main():
    """Run the ``bioheaders`` command."""

    def action():
        args_parser = parser(
            "Convert, validate, combine, strip, and verify FAIR-bioHeaders (FHR) "
            "metadata in JSON, YAML, JSON-LD, FASTA, GFA, GFF3, and HTML"
        )
        subparsers = args_parser.add_subparsers(
            title="commands", dest="command", metavar="COMMAND"
        )
        subparsers.required = True
        for subcommand in SUBCOMMANDS:
            subcommand.add_to(subparsers)
        args = args_parser.parse_args()
        return args.subcommand(args)

    return run(action)
