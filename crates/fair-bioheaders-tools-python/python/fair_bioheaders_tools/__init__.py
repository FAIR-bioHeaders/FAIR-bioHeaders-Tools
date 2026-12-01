# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""FAIR-bioHeaders read/validate/verify engine (Rust) for Python.

One implementation of header framing, exact SHA-512/256 checksum coverage,
portable YAML/JSON metadata with exact numbers, strict gzip/BGZF input,
record-aware schema selection (V1-V7), JSON Schema 2020-12 validation and
family predicates for FASTA, GFA, FHP-FASTA and FHGFF3 files and YAML/JSON
metadata files, framing-only header removal (:meth:`Engine.strip`) and
``derivedFrom`` parent-link identity (:meth:`Engine.verify_parent_links`).
JSON-LD, microdata and model checks are outside this engine and are reported
as not run.

Verdicts are returned in a :class:`Report`; call failures raise
:class:`EngineError` subclasses.
"""

import io
import mmap
import os
import stat
import tempfile
from dataclasses import dataclass
from importlib.metadata import PackageNotFoundError
from importlib.metadata import version as _version
from typing import Any, Dict, Optional, Sequence, Tuple

from . import _native

__all__ = [
    "ABI_VERSION",
    "ENGINE_VERSION",
    "CancelledError",
    "Checksum",
    "Diagnostic",
    "Engine",
    "EngineError",
    "IncompatibleEngineError",
    "InternalError",
    "LayerResult",
    "ParentClaim",
    "ParentLinkReport",
    "ParentRow",
    "ProfileError",
    "Report",
    "Selection",
    "StateError",
    "Stream",
    "StripResult",
    "__version__",
]

try:
    __version__ = _version("fair-bioheaders-tools")
except PackageNotFoundError:  # pragma: no cover - running from a source tree
    __version__ = "0+unknown"

ENGINE_VERSION: str = _native.ENGINE_VERSION
ABI_VERSION: str = _native.ABI_VERSION

EngineError = _native.EngineError
InternalError = _native.InternalError
CancelledError = _native.CancelledError
StateError = _native.StateError
ProfileError = _native.ProfileError


class IncompatibleEngineError(EngineError, ImportError):
    """The installed engine is not the version a caller requires."""


#: Containers accepted by ``container=``.
CONTAINERS = (
    "auto",
    "fasta",
    "fhp-fasta",
    "gfa",
    "gff3",
    "metadata-yaml",
    "metadata-json",
)

#: Bytes read per feed when a file object is given.
CHUNK_SIZE = 1 << 20


@dataclass(frozen=True)
class Diagnostic:
    """A structured diagnostic. ``code`` and ``rule`` are the contract; the
    message is informative English and may change."""

    severity: str
    code: str
    rule: Optional[str]
    layer: str
    message: str
    header_line: Optional[int]
    byte_offset: Optional[int]
    byte_len: Optional[int]
    json_pointer: Optional[str]


@dataclass(frozen=True)
class LayerResult:
    """One pipeline layer's status and, when not run, the reason."""

    layer: str
    status: str
    not_run_reason: Optional[str]


@dataclass(frozen=True)
class Selection:
    """The schema a record selected."""

    header_type: str
    release: str
    schema_file: str
    schema_sha256: str
    rule: str
    draft: bool


@dataclass(frozen=True)
class Checksum:
    """The covered-bytes checksum result."""

    stated: Optional[str]
    computed: Optional[str]
    matches: Optional[bool]
    covered_bytes: int


@dataclass(frozen=True)
class Report:
    """The result of one read."""

    outcome: str
    container: str
    layers: Dict[str, LayerResult]
    diagnostics: Tuple[Diagnostic, ...]
    selection: Optional[Selection]
    checksum: Optional[Checksum]
    metadata: Optional[Dict[str, Any]]
    provenance: Dict[str, Any]

    @property
    def valid(self) -> bool:
        """Whether the outcome is ``valid``."""
        return self.outcome == "valid"

    def first_error(self) -> Optional[Diagnostic]:
        """The first error in pipeline order (what a single-exception caller raises)."""
        return next((d for d in self.diagnostics if d.severity == "error"), None)

    def warnings(self) -> Tuple[Diagnostic, ...]:
        """Warnings in order."""
        return tuple(d for d in self.diagnostics if d.severity == "warning")

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "Report":
        return cls(
            outcome=raw["outcome"],
            container=raw["container"],
            layers={
                name: LayerResult(name, status, reason)
                for name, status, reason in raw["layers"]
            },
            diagnostics=tuple(Diagnostic(**d) for d in raw["diagnostics"]),
            selection=(
                Selection(**raw["selection"]) if raw["selection"] is not None else None
            ),
            checksum=(
                Checksum(**raw["checksum"]) if raw["checksum"] is not None else None
            ),
            metadata=raw["metadata"],
            provenance=raw["provenance"],
        )


@dataclass(frozen=True)
class StripResult:
    """The result of one strip. ``status`` is ``"stripped"`` or ``"rejected"``
    (a framing rejection is a verdict, carrying ``diagnostic``; call failures
    raise). ``payload`` is the plain payload when it was returned in memory.
    The counters are ``None`` when rejected, except ``written_bytes``: the
    payload bytes already handed to an output before a streaming rejection
    (0 for an in-memory rejection, which returns nothing)."""

    status: str
    payload: Optional[bytes]
    header_lines: Optional[int]
    header_bytes: Optional[int]
    payload_bytes: Optional[int]
    written_bytes: int
    diagnostic: Optional[Diagnostic]

    @property
    def stripped(self) -> bool:
        """Whether the header block was removed."""
        return self.status == "stripped"

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "StripResult":
        diagnostic = raw["diagnostic"]
        return cls(
            status=raw["status"],
            payload=raw["payload"],
            header_lines=raw["header_lines"],
            header_bytes=raw["header_bytes"],
            payload_bytes=raw["payload_bytes"],
            written_bytes=raw["written_bytes"],
            diagnostic=Diagnostic(**diagnostic) if diagnostic is not None else None,
        )


@dataclass(frozen=True)
class ParentClaim:
    """One ``derivedFrom`` claim. ``parents`` are 0-based indices into the
    ``parents`` sequence passed in: the matching parents (``checked-pass``),
    the compared ones (``checked-fail``) or the unreadable ones
    (``not-checked`` with ``reason == "no-readable-parent-of-type"``).
    ``header_type`` and ``checksum`` are ``None`` for an incomplete claim
    (``reason == "incomplete-claim"``), as the C ABI reports them absent."""

    index: int
    header_type: Optional[str]
    checksum: Optional[str]
    relationship: Optional[str]
    verdict: str
    reason: Optional[str]
    parents: Tuple[int, ...]


@dataclass(frozen=True)
class ParentRow:
    """One supplied parent, in call order. ``disposition`` is
    ``recorded-match``, ``not-recorded``, ``unchecked`` (``code`` and
    ``message`` say why) or ``compared-no-match``. ``report`` is the parent's
    own verify report, which never changes the link ``status``."""

    label: str
    disposition: str
    code: Optional[str]
    message: Optional[str]
    report: Report


@dataclass(frozen=True)
class ParentLinkReport:
    """The result of :meth:`Engine.verify_parent_links`. ``status`` is
    ``pass``, ``fail`` or ``not-run``; ``not-run`` never means verified.
    A match confirms file identity only (``notices``)."""

    status: str
    require_all: bool
    claims: Tuple[ParentClaim, ...]
    parents: Tuple[ParentRow, ...]
    target: Report
    diagnostics: Tuple[Diagnostic, ...]
    diagnostic_parents: Tuple[Optional[int], ...]
    notices: Tuple[str, ...]

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "ParentLinkReport":
        diagnostics = []
        diagnostic_parents = []
        for d in raw["diagnostics"]:
            d = dict(d)
            diagnostic_parents.append(d.pop("parent"))
            diagnostics.append(Diagnostic(**d))
        return cls(
            status=raw["status"],
            require_all=raw["require_all"],
            claims=tuple(
                ParentClaim(**{**c, "parents": tuple(c["parents"])})
                for c in raw["claims"]
            ),
            parents=tuple(
                ParentRow(**{**p, "report": Report._from_native(p["report"])})
                for p in raw["parents"]
            ),
            target=Report._from_native(raw["target"]),
            diagnostics=tuple(diagnostics),
            diagnostic_parents=tuple(diagnostic_parents),
            notices=tuple(raw["notices"]),
        )


class Stream:
    """A push stream: ``feed`` chunks, then ``finish``. ``cancel`` is safe from
    another thread. Use as a context manager to release it exactly once."""

    def __init__(self, native):
        self._native = native

    def feed(self, chunk) -> bool:
        """Feed bytes; True once a validate-only read may stop reading."""
        return self._native.feed(chunk)

    def finish(self) -> Report:
        """Finish and return the report."""
        return Report._from_native(self._native.finish())

    def cancel(self) -> None:
        """Cancel; a later feed or finish raises :class:`CancelledError`."""
        self._native.cancel()

    def close(self) -> None:
        """Release the stream's state now (idempotent)."""
        self._native.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
        return False


def _buffer(data, what: str) -> bytes:
    """``data`` as ``bytes``: itself when it is ``bytes``, else one copy of a
    C-contiguous buffer (bytearray, memoryview of any shape, mmap,
    array.array, ...)."""
    if isinstance(data, bytes):
        return data
    try:
        view = memoryview(data)
    except TypeError:
        raise TypeError(
            f"{what} must be bytes or another buffer, not {type(data).__name__}"
        ) from None
    with view:
        if not view.c_contiguous:
            raise ValueError(f"{what} must be a C-contiguous buffer")
        return view.tobytes()


def _replace(path: str, payload: bytes) -> None:
    """Write ``payload`` to ``path`` the way :meth:`Engine.strip` writes a
    path output (the same rules as the engine's path-to-path strip).

    A symbolic link (even a dangling one) is followed to its final target,
    which is written; the link is kept. A regular target is replaced
    all-or-nothing through a temporary file beside it (keeping its
    permissions, not its owner). Written in place instead: an existing
    non-regular target (a device or FIFO; a FIFO with no reader blocks), and
    an existing target whose directory is not writable."""
    # Stat the path as given (following links, as open() does) before
    # resolving anything: an existing non-regular file, including "magic"
    # links such as /dev/stdout or /proc/self/fd/N whose link text names no
    # real path, is written through the original path.
    try:
        status = os.stat(path)
    except FileNotFoundError:
        status = None
    if status is not None and not stat.S_ISREG(status.st_mode):
        with open(path, "wb") as stream:
            stream.write(payload)
        return
    target = os.path.realpath(path)
    directory = os.path.dirname(target)
    # At most 64 characters and 128 bytes of the name (as the engine does),
    # so the temporary name stays within NAME_MAX.
    name = ""
    for ch in os.path.basename(target)[:64]:
        if len(os.fsencode(name + ch)) > 128:
            break
        name += ch
    try:
        descriptor, temporary = tempfile.mkstemp(
            prefix=f".{name}.", suffix=".fhstrip.tmp", dir=directory
        )
    except PermissionError:
        if status is None:
            raise
        with open(target, "wb") as stream:
            stream.write(payload)
        return
    try:
        with os.fdopen(descriptor, "wb") as stream:
            stream.write(payload)
        if status is not None:
            os.chmod(temporary, stat.S_IMODE(status.st_mode))
        os.replace(temporary, target)
    except BaseException:
        try:
            os.unlink(temporary)
        except OSError:
            pass
        raise


class Engine:
    """An immutable engine for one consumer support profile.

    ``limits`` lowers bounds (names as in ``provenance["limits_applied"]``,
    for example ``in_memory_decompressed_bytes``); ``raise_limits`` raises
    them above the specification values explicitly. ``draft_lanes`` opens
    opt-in draft lanes allowed by the profile (``("fht",)``).
    ``exact_decimals=True`` returns decimals as :class:`decimal.Decimal`.
    """

    def __init__(
        self,
        profile: str = "python",
        *,
        limits: Optional[Dict[str, int]] = None,
        raise_limits: Optional[Dict[str, int]] = None,
        draft_lanes: Tuple[str, ...] = (),
        exact_decimals: bool = False,
    ):
        self._native = _native.NativeEngine(
            profile,
            list((limits or {}).items()),
            list((raise_limits or {}).items()),
            list(draft_lanes),
            exact_decimals,
        )

    @property
    def provenance(self) -> Dict[str, Any]:
        """Engine, ABI, bundle and profile identities and the applied limits."""
        return self._native.provenance

    def validate(self, source, *, container: str = "auto") -> Report:
        """Every layer except the checksum (the toolkit's ``validate``)."""
        return self._run("validate", source, container)

    def verify(self, source, *, container: str = "auto") -> Report:
        """Every layer including the covered-bytes checksum."""
        return self._run("verify", source, container)

    def stream(self, operation: str = "verify", *, container: str = "auto") -> Stream:
        """A push stream."""
        return Stream(self._native.stream(operation, container))

    def strip(self, source, *, container: str = "auto", output=None) -> StripResult:
        """Remove the leading FAIR-bioHeaders header block and change nothing
        else (framing only: the header is not validated).

        ``source`` is bytes-like (an :class:`mmap.mmap` counts, and is read
        from offset 0 whatever its position), a path or a binary file object.
        gzip/BGZF input is decompressed and the payload is always plain.

        Without ``output`` the payload is returned in
        :attr:`StripResult.payload`. It is buffered whole in memory (roughly
        twice the payload while it is handed to Python), and a bytes-like
        source other than ``bytes`` (``bytearray``, ``memoryview``, ``mmap``)
        is copied once first.

        With an ``output`` path the result is all-or-nothing: the payload
        goes to a temporary file beside it that replaces it only on success,
        so a rejection or failure leaves no partial or stray file and an
        existing output untouched (``written_bytes`` is then 0). This needs
        write access to the output's directory; the output keeps its
        permissions but not its owner, and other hard links to it keep the
        old content. A symbolic-link output (even a dangling one) is followed
        and its target written; the link is kept. Written in place instead,
        and not all-or-nothing: an existing non-regular output (``/dev/null``,
        a FIFO, which blocks until a reader opens it) and an existing output
        whose directory is not writable. An output that is the input itself
        (same path, hard or symbolic link), a directory input and a metadata
        container raise :class:`ValueError`. For a bytes-like or file-object
        source with an output path, the payload is buffered and then written
        by the same rules.

        With a writable binary file object as ``output`` the payload is
        streamed into it; a late header line rejected after payload bytes
        were written leaves them there (``written_bytes`` counts them).

        Engine work on bytes and paths runs without the GIL; streaming from or
        to Python file objects holds it, since each read and write calls into
        Python.
        """
        if isinstance(source, mmap.mmap):
            source = memoryview(source)
        if isinstance(source, (bytes, bytearray, memoryview)):
            raw = self._native.strip_bytes(
                container, source if isinstance(source, bytes) else bytes(source)
            )
            return self._deliver(StripResult._from_native(raw), output)
        is_path = isinstance(source, (str, os.PathLike))
        out_path = isinstance(output, (str, os.PathLike))
        if is_path and (output is None or out_path):
            return StripResult._from_native(
                self._native.strip_path(
                    container,
                    os.fspath(source),
                    os.fspath(output) if out_path else None,
                )
            )
        if is_path:
            with open(source, "rb") as stream:
                return StripResult._from_native(
                    self._native.strip_stream(container, stream, output)
                )
        if hasattr(source, "read"):
            if out_path:
                # Buffer, then replace the path all-or-nothing, so a
                # rejection leaves no stray file (as for path sources).
                raw = self._native.strip_stream(container, source, None)
                return self._deliver(StripResult._from_native(raw), output)
            return StripResult._from_native(
                self._native.strip_stream(container, source, output)
            )
        raise TypeError("source must be bytes, a path or a binary file object")

    @staticmethod
    def _deliver(result: StripResult, output) -> StripResult:
        """Write an in-memory result to ``output`` (path: all-or-nothing)."""
        if output is None or not result.stripped:
            return result
        if isinstance(output, (str, os.PathLike)):
            _replace(os.fspath(output), result.payload)
        else:
            output.write(result.payload)
        return StripResult(
            result.status,
            None,
            result.header_lines,
            result.header_bytes,
            result.payload_bytes,
            result.written_bytes,
            None,
        )

    def verify_parent_links(
        self,
        target,
        parents: Sequence[tuple] = (),
        *,
        require_all: bool = False,
        target_container: str = "auto",
    ) -> ParentLinkReport:
        """Check ``target``'s ``derivedFrom`` claims against candidate parent
        files (rule C3) by recomputing each parent's checksum from its bytes.

        ``target`` and each parent's data are buffers: ``bytes`` (used without
        a copy) or any other C-contiguous buffer (``bytearray``,
        ``memoryview``, ``mmap.mmap``, ``array.array``, ...), copied once into
        ``bytes``. A non-contiguous buffer raises :class:`ValueError`, and an
        object that is not a buffer raises :class:`TypeError`. ``parents``
        holds ``(label, data)`` or ``(label, data, container)`` tuples; the
        label is display text (at most 4096 UTF-8 bytes by default; labels
        need not be unique) and the parent's identity in every verdict is its
        index. ``require_all=True`` turns unchecked claims into a failure.
        More than 4096 parents, or a longer label, raises :class:`ValueError`
        (``raise_limits`` ``parent_link_parents`` and
        ``parent_link_label_bytes`` lift them).

        Returns a :class:`ParentLinkReport` of dataclasses and tuples (the
        ratification sketched plain dicts; the dataclasses carry the same
        fields).
        """
        normalized = []
        for item in parents:
            if not isinstance(item, tuple) or len(item) not in (2, 3):
                raise TypeError(
                    "each parent is a (label, data) or (label, data, container) tuple"
                )
            label = item[0]
            container = item[2] if len(item) == 3 else "auto"
            normalized.append((label, _buffer(item[1], "parent data"), container))
        target = _buffer(target, "target")
        return ParentLinkReport._from_native(
            self._native.verify_parent_links(
                target, normalized, require_all, target_container
            )
        )

    def _run(self, operation: str, source, container: str) -> Report:
        if isinstance(source, (bytes, bytearray, memoryview)):
            raw = self._native.verify_bytes(
                operation,
                container,
                bytes(source) if not isinstance(source, bytes) else source,
            )
            return Report._from_native(raw)
        if isinstance(source, (str, os.PathLike)):
            return Report._from_native(
                self._native.verify_path(operation, container, os.fspath(source))
            )
        if hasattr(source, "read"):
            # Verify reads to the end; validate stops once feed() reports the
            # header block complete, so no body bytes are read after it. A
            # buffered reader's read(n) waits for n bytes or EOF (a live pipe
            # such as sys.stdin.buffer), so validate uses read1() when the
            # source has it: at most one underlying read per call.
            read = source.read
            if operation == "validate" and hasattr(source, "read1"):
                read = source.read1
            with self.stream(operation, container=container) as stream:
                while True:
                    try:
                        chunk = read(CHUNK_SIZE)
                    except io.UnsupportedOperation:
                        if read == source.read:
                            raise
                        read = source.read  # a BufferedIOBase without read1
                        chunk = read(CHUNK_SIZE)
                    if not chunk:
                        break
                    if isinstance(chunk, str):
                        raise TypeError("expected a binary file object")
                    if stream.feed(chunk) and operation == "validate":
                        break
                return stream.finish()
        raise TypeError("source must be bytes, a path or a binary file object")
