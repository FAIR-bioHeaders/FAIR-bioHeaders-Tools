# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""FAIR-bioHeaders read/validate/verify engine (Rust) for Python.

One implementation of header framing, exact SHA-512/256 checksum coverage,
portable YAML/JSON metadata with exact numbers, strict gzip/BGZF input,
record-aware schema selection (V1-V8), JSON Schema 2020-12 validation and
family predicates for FASTA, GFA, FHP-FASTA and FHGFF3 files and YAML/JSON
metadata files, framing-only header removal (:meth:`Engine.strip`),
``derivedFrom`` parent-link identity (:meth:`Engine.verify_parent_links`),
and the writers: combine and checksum stamping (:meth:`Engine.combine`),
conversion between the JSON, YAML and header forms (:meth:`Engine.convert`)
and FASTA ``vitalStats`` (:meth:`Engine.vital_stats`), the FHGFF3
header report of a GFF3 file (:meth:`Engine.gff3_header_report`), GA4GH
SeqCol digests (:meth:`Engine.seqcol`), the ``genomeReference`` comparison
of ``verify-links`` (:meth:`Engine.genome_reference_result`) and the
opt-in FHGM model checks (:meth:`Engine.fhgm_check_models`). JSON-LD and
microdata are outside this engine and are reported as not run.

``Engine()`` uses the ``family-1`` profile: raw-main reads as Specification
v1.0.0, a record that states an earlier major is read by rule V8 with a
warning, and :meth:`Engine.migrate` and :meth:`Engine.migrate_path` bring such
a record to FHR 3.0, FHP 2.0 or FHGFF3 2.0. ``Engine("python")`` is the
separate profile of the ``fair-bioheaders`` toolkit: raw-main reads as v0.8.0,
and it has no migration targets.

Verdicts are returned in a :class:`Report`; call failures raise
:class:`EngineError` subclasses.
"""

import decimal
import errno
import io
import json
import math
import mmap
import operator
import os
import secrets
import stat
import unicodedata
from dataclasses import dataclass
from importlib.metadata import PackageNotFoundError
from importlib.metadata import version as _version
from typing import Any, Dict, Optional, Sequence, Tuple

from . import _native

__all__ = [
    "ABI_VERSION",
    "ENGINE_VERSION",
    "AtomicOutput",
    "CancelledError",
    "Checksum",
    "CombineResult",
    "ConvertResult",
    "Diagnostic",
    "Engine",
    "EngineError",
    "FhgmResult",
    "GenomeReferenceResult",
    "HeaderReportResult",
    "IncompatibleEngineError",
    "PY_UNICODE_VERSION",
    "InternalError",
    "LayerResult",
    "MigrateResult",
    "MigrateUsageError",
    "OPERATIONS",
    "ParentClaim",
    "ParentLinkReport",
    "ParentReference",
    "ParentRow",
    "PathMigration",
    "ProfileError",
    "Report",
    "Selection",
    "SeqColResult",
    "StateError",
    "Stream",
    "StripResult",
    "VitalStatsResult",
    "__version__",
    "container_for_name",
    "fhgm_bundle",
    "migrate_check_paths",
]

try:
    __version__ = _version("fair-bioheaders-tools")
except PackageNotFoundError:  # pragma: no cover - running from a source tree
    __version__ = "0+unknown"

ENGINE_VERSION: str = _native.ENGINE_VERSION
ABI_VERSION: str = _native.ABI_VERSION
#: The read operation names :meth:`Engine.stream` and the read calls accept:
#: ``"validate"`` (header-only), ``"verify"``, and ``"validate-whole"``, a
#: validate that frames and decodes the whole input as verify does (late FHR
#: lines, transport damage after the header block), without the checksum.
#: The C ABI has no ``"validate-whole"``; detect it here (specs/018).
OPERATIONS: Tuple[str, ...] = tuple(_native.OPERATIONS)
#: The Unicode version of the engine's Python ``repr`` printability table
#: (CPython 3.13's ``unicodedata.unidata_version``). See :class:`FhgmResult`.
PY_UNICODE_VERSION: str = _native.PY_UNICODE_VERSION

EngineError = _native.EngineError
InternalError = _native.InternalError
CancelledError = _native.CancelledError
StateError = _native.StateError
ProfileError = _native.ProfileError
#: A migrate usage error (contracts/migrate.md M6.5): a ``ValueError`` with
#: ``code`` (``bad-options``, ``pointer-not-found``, ``same-file``, ...),
#: ``pointer`` (or None) and ``document``, the M9.2 error document.
MigrateUsageError = _native.MigrateUsageError


def _label_text(value) -> str:
    """The text the reference prints for a path: ``str``/``PathLike`` as
    given (surrogate escapes kept), ``bytes`` decoded with ``os.fsdecode``."""
    value = os.fspath(value)
    return os.fsdecode(value) if isinstance(value, bytes) else value


def _engine_text(text: str) -> str:
    """``text`` as UTF-8 the engine can hold; undecodable path bytes
    (surrogate escapes) become U+FFFD, which only matters for a suffix,
    and a suffix in FORMATS is ASCII."""
    return text.encode("utf-8", "surrogateescape").decode("utf-8", "replace")


def fhgm_bundle(contract: str = "native") -> Dict[str, Any]:
    """This engine's copy of an FHGM lane (``contract`` ``"native"`` or
    ``"draft"``): ``{"contract", "entry", "sha256"}``, the bundled registry
    entry verbatim and the SHA-256 of the bytes this build carries for every
    file it names (None for one it does not carry). A caller with its own
    copy compares them before trusting the engine's verdicts: any difference
    (a changed or extra base row, a changed transport overlay) means the
    engine may judge otherwise."""
    if not isinstance(contract, str):
        raise TypeError("contract must be 'native' or 'draft'")
    return json.loads(_native.fhgm_bundle(contract))


def container_for_name(name) -> Optional[str]:
    """The container the reference (Tools-Python ``_parent``) reads a genome
    path as: ``"fasta"``, ``"gfa"`` or ``"gff3"`` from the name's suffix
    after one ``.gz``/``.bgz``, or None ("unsupported file type"). ``name``
    is a ``str``, ``bytes`` or ``PathLike`` path, undecodable bytes
    included."""
    return _native.container_for_name(_engine_text(_label_text(name)))


def _relabel(value, tokens):
    """``value`` (a report part) with each placeholder token replaced by the
    label it stands for."""
    if isinstance(value, str):
        for token, label in tokens.items():
            value = value.replace(token, label)
        return value
    if isinstance(value, dict):
        return {key: _relabel(item, tokens) for key, item in value.items()}
    if isinstance(value, list):
        return [_relabel(item, tokens) for item in value]
    return value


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
        """Whether the strip succeeded, also for input that has no header.

        A header was there when ``header_lines > 0``. After a rejection the
        header counters are ``None``."""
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
class ParentReference:
    """How the reference reader (Tools-Python ``cli._parent``) reads one
    parent, from the same scan as the row's own report (ABI 0.5).

    ``status`` is ``"read"`` (``checksum``, ``header_type`` and ``metadata``:
    the reference's ``(checksum, header type, None, metadata)``),
    ``"unread"`` (``reason``: its ``(None, None, reason, None)``),
    ``"raised"`` (it raises: ``type`` and ``message``) or ``"limit"`` (an
    engine limit: ``diagnostic``). ``exact`` says whether an unread reason
    or a raised message is the reference's text exactly. When it is false
    the status itself can differ too (the reference may read, or give
    another reason, where this view raises), so a caller that must behave
    as the reference falls back for any inexact view. The reference
    types a file by its name; this view types it by the container the
    parent was given, so pass the one :func:`container_for_name` gives."""

    status: str
    checksum: Optional[str]
    header_type: Optional[str]
    metadata: Any
    reason: Optional[str]
    type: Optional[str]
    message: Optional[str]
    exact: Optional[bool]
    diagnostic: Optional[Diagnostic]

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "ParentReference":
        diagnostic = raw["diagnostic"]
        return cls(
            **{
                **raw,
                "diagnostic": (
                    Diagnostic(**diagnostic) if diagnostic is not None else None
                ),
            }
        )


@dataclass(frozen=True)
class ParentRow:
    """One supplied parent, in call order. ``disposition`` is
    ``recorded-match``, ``not-recorded``, ``unchecked`` (``code`` and
    ``message`` say why) or ``compared-no-match``. ``report`` is the parent's
    own verify report, which never changes the link ``status``.
    ``reference`` is how the reference reader reads the same bytes (ABI
    0.5): it can refuse a parent this engine reads."""

    label: str
    disposition: str
    code: Optional[str]
    message: Optional[str]
    report: Report
    reference: ParentReference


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
                ParentRow(
                    **{
                        **p,
                        "report": Report._from_native(p["report"]),
                        "reference": ParentReference._from_native(p["reference"]),
                    }
                )
                for p in raw["parents"]
            ),
            target=Report._from_native(raw["target"]),
            diagnostics=tuple(diagnostics),
            diagnostic_parents=tuple(diagnostic_parents),
            notices=tuple(raw["notices"]),
        )


def _diagnostics(raw) -> Tuple[Diagnostic, ...]:
    return tuple(Diagnostic(**d) for d in raw)


@dataclass(frozen=True)
class CombineResult:
    """The result of :meth:`Engine.combine`. ``status`` is ``"written"`` or
    ``"rejected"`` (a verdict carrying ``diagnostic``; call failures raise).
    ``output`` is the combined file when it was returned in memory;
    ``output_bytes`` counts what was produced (0 when rejected). ``checksum``
    is the stamped SHA-512/256 and ``warnings`` the advisory diagnostics of
    the stamped record (V5-V7, R14)."""

    status: str
    output: Optional[bytes]
    checksum: Optional[str]
    header_type: Optional[str]
    output_bytes: int
    warnings: Tuple[Diagnostic, ...]
    diagnostic: Optional[Diagnostic]

    @property
    def written(self) -> bool:
        """Whether the output was produced."""
        return self.status == "written"

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "CombineResult":
        diagnostic = raw["diagnostic"]
        return cls(
            status=raw["status"],
            output=raw["output"],
            checksum=raw["checksum"],
            header_type=raw["header_type"],
            output_bytes=raw["output_bytes"],
            warnings=_diagnostics(raw["warnings"]),
            diagnostic=Diagnostic(**diagnostic) if diagnostic is not None else None,
        )


@dataclass(frozen=True)
class ConvertResult:
    """The result of :meth:`Engine.convert`: as :class:`CombineResult`
    without a checksum (convert validates, it does not stamp)."""

    status: str
    output: Optional[bytes]
    header_type: Optional[str]
    output_bytes: int
    warnings: Tuple[Diagnostic, ...]
    diagnostic: Optional[Diagnostic]

    @property
    def written(self) -> bool:
        """Whether the output was produced."""
        return self.status == "written"

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "ConvertResult":
        diagnostic = raw["diagnostic"]
        return cls(
            status=raw["status"],
            output=raw["output"],
            header_type=raw["header_type"],
            output_bytes=raw["output_bytes"],
            warnings=_diagnostics(raw["warnings"]),
            diagnostic=Diagnostic(**diagnostic) if diagnostic is not None else None,
        )


@dataclass(frozen=True)
class VitalStatsResult:
    """The result of :meth:`Engine.vital_stats`. ``status`` is
    ``"computed"``, ``"rejected"`` (the FASTA's framing failed:
    ``diagnostic``) or ``"no-stats"`` (no records or no bases: ``message``,
    the reference's text without its ``--stats-from: `` prefix). ``contig_nx``
    and ``scaffold_nx`` are ``(N50, L50, N90, L90)``; ``contig_nx`` is None
    when every base is N, ``gc_hundredths`` when there is no A/C/G/T/U.
    ``warnings`` are the reference's records-without-bases notices."""

    status: str
    total_base_pairs: Optional[int]
    number_contigs: Optional[int]
    number_scaffolds: Optional[int]
    contig_nx: Optional[Tuple[int, int, int, int]]
    scaffold_nx: Optional[Tuple[int, int, int, int]]
    gc_hundredths: Optional[int]
    warnings: Tuple[str, ...]
    message: Optional[str]
    diagnostic: Optional[Diagnostic]

    @property
    def values(self) -> Optional[Dict[str, Any]]:
        """The ``vitalStats`` object as the reference builds it (key order,
        ``gcContent`` a float), or None when not computed."""
        if self.status != "computed":
            return None
        stats: Dict[str, Any] = {
            "totalBasePairs": self.total_base_pairs,
            "numberContigs": self.number_contigs,
            "numberScaffolds": self.number_scaffolds,
        }
        if self.contig_nx is not None:
            stats.update(zip(("N50", "L50", "N90", "L90"), self.contig_nx))
        stats.update(
            zip(
                ("scaffoldN50", "scaffoldL50", "scaffoldN90", "scaffoldL90"),
                self.scaffold_nx,
            )
        )
        if self.gc_hundredths is not None:
            stats["gcContent"] = self.gc_hundredths / 100
        return stats

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "VitalStatsResult":
        diagnostic = raw["diagnostic"]
        tup = lambda v: tuple(v) if v is not None else None  # noqa: E731
        return cls(
            status=raw["status"],
            total_base_pairs=raw["total_base_pairs"],
            number_contigs=raw["number_contigs"],
            number_scaffolds=raw["number_scaffolds"],
            contig_nx=tup(raw["contig_nx"]),
            scaffold_nx=tup(raw["scaffold_nx"]),
            gc_hundredths=raw["gc_hundredths"],
            warnings=tuple(raw["warnings"]),
            message=raw["message"],
            diagnostic=Diagnostic(**diagnostic) if diagnostic is not None else None,
        )


@dataclass(frozen=True)
class HeaderReportResult:
    """The result of :meth:`Engine.gff3_header_report`. ``reference_raises``
    is ``{"type", "message"}`` where the engine reports on an input the
    reference raises on (a truthy non-iterable ``derivedFrom``: ``TypeError``),
    a deliberate divergence. ``status`` is
    ``"report"`` (``report`` is Tools-Python ``bioheaders.gff3.header_report``'s
    dict, field for field), ``"raised"`` (the reference raises: ``raised`` is
    ``{"type", "message", "exact"}``, ``type`` ``"YAMLError"`` for any PyYAML
    class) or ``"limit"`` (an engine limit; ``diagnostic``). ``inexact``
    names the checks the engine cannot give as the reference does: a
    message that is the engine's text (a PyYAML syntax error, a
    deflate-data failure), or a ``schema`` verdict judged on a header
    number Python reads as another value (``python-number``), where ``ok``
    itself can differ. A caller that must behave as the reference falls
    back for any inexact check."""

    status: str
    report: Optional[Dict[str, Any]]
    inexact: Tuple[str, ...]
    raised: Optional[Dict[str, Any]]
    diagnostic: Optional[Diagnostic]
    reference_raises: Optional[Dict[str, str]] = None

    @property
    def exact(self) -> bool:
        """Whether this is the reference's result in full: a report whose
        every message is the reference's text, for an input the reference
        reports on too (``reference_raises`` is None)."""
        return (
            self.status == "report"
            and not self.inexact
            and self.reference_raises is None
        )

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "HeaderReportResult":
        diagnostic = raw["diagnostic"]
        return cls(
            status=raw["status"],
            report=raw["report"],
            inexact=tuple(raw["inexact"]),
            raised=raw["raised"],
            diagnostic=Diagnostic(**diagnostic) if diagnostic is not None else None,
            reference_raises=raw["reference_raises"],
        )


@dataclass(frozen=True)
class SeqColResult:
    """The result of :meth:`Engine.seqcol`: the GA4GH sequence collection of
    a FASTA as the reference (refget 0.14.0 / gtars 0.12.0) computes it.
    ``status`` is ``"computed"``, ``"rejected"`` (the FASTA's FHR framing or
    gzip stream failed, or the collection would hold more than the engine's
    ``seqcol_memory_bytes`` limit, diagnostic ``LIMIT.seqcol-memory-bytes``:
    ``diagnostic``) or
    ``"not-utf8"`` (``message``, the reference's text). ``digest`` is the level-0 digest; ``level1`` maps
    ``names``, ``lengths`` and ``sequences`` to their level-1 digests;
    ``names``, ``lengths`` and ``sequences`` are the level-2 arrays in file
    order. ``warnings`` are notices about the reading (line endings of CR
    alone), not part of the collection."""

    status: str
    digest: Optional[str]
    level1: Optional[Dict[str, str]]
    names: Tuple[str, ...]
    lengths: Tuple[int, ...]
    sequences: Tuple[str, ...]
    warnings: Tuple[str, ...]
    message: Optional[str]
    diagnostic: Optional[Diagnostic]

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "SeqColResult":
        diagnostic = raw["diagnostic"]
        return cls(
            status=raw["status"],
            digest=raw["digest"],
            level1=raw["level1"],
            names=tuple(raw["names"]),
            lengths=tuple(raw["lengths"]),
            sequences=tuple(raw["sequences"]),
            warnings=tuple(raw["warnings"]),
            message=raw["message"],
            diagnostic=Diagnostic(**diagnostic) if diagnostic is not None else None,
        )


@dataclass(frozen=True)
class GenomeReferenceResult:
    """The result of :meth:`Engine.genome_reference_result`, the
    ``genomeReference`` check of ``verify-links`` (spec 007 D-08). ``status``
    is ``"report"`` (``match`` is ``"matched"``, ``"not matched"`` or ``"not
    checked"``, ``detail`` the reference's text and ``matched`` the indices
    of the matching genomes in call order), ``"raised"`` (the reference
    raises reading a genome: ``raised`` is ``{"type", "message", "exact"}``)
    or ``"limit"`` (an engine limit; ``diagnostic``)."""

    status: str
    match: Optional[str]
    detail: Optional[str]
    matched: Tuple[int, ...]
    raised: Optional[Dict[str, Any]]
    diagnostic: Optional[Diagnostic]

    @property
    def exact(self) -> bool:
        """Whether this is the reference's result: a comparison (the
        comparison's text is always the reference's)."""
        return self.status == "report"

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "GenomeReferenceResult":
        diagnostic = raw["diagnostic"]
        return cls(
            status=raw["status"],
            match=raw["match"],
            detail=raw["detail"],
            matched=tuple(raw["matched"]),
            raised=raw["raised"],
            diagnostic=Diagnostic(**diagnostic) if diagnostic is not None else None,
        )


@dataclass(frozen=True)
class FhgmResult:
    """The result of :meth:`Engine.fhgm_check_models`. ``status`` is
    ``"report"``, ``"lane"`` (the reference's ``FHGMLaneError``: ``message``),
    ``"raised"`` (the reference raises reading the carrier or a predecessor:
    ``raised`` is ``{"type", "message", "exact"}``) or ``"limit"``
    (``diagnostic``).

    ``report`` holds Tools-Python ``FHGMReport``'s attributes (``label``,
    ``contract``, ``model``, ``header``, ``checksum``, ``feature``,
    ``feature_reason``, ``rule``, ``reason``, ``base``, ``base_sha256``,
    ``records``, ``pointers``, ``history``, ``disclosure``, ``rules``,
    ``snapshots``), plus ``warnings`` (the reference's ``FHGMDraftWarning``
    texts) and ``lines`` (its ``lines()``). ``inexact`` names fields whose
    text is the engine's own. ``divergences`` names the pinned divergences
    the run touched, where the reference's verdict or text may differ:
    ``"ecma-whitespace"``, ``"ecma-line-terminator"``, ``"unicode"``,
    ``"python-number"`` (a number Python's ``float`` reads as another value,
    a NaN or infinity, or an integer over Python's 4,300-digit limit) and
    ``"unicode-repr"``. For a ``"raised"`` result they are the ones touched
    before the raise, and the reference may then report instead.
    ``"unicode-repr"`` (a message's ``repr`` judged a character above
    U+00FF) does not count where this interpreter's
    ``unicodedata.unidata_version`` is :data:`PY_UNICODE_VERSION`. A caller
    that must behave as the reference trusts only an :attr:`exact` result,
    or a ``"raised"`` result whose ``raised["exact"]`` is true and whose
    :attr:`effective_divergences` is empty."""

    status: str
    report: Optional[Dict[str, Any]]
    inexact: Tuple[str, ...]
    divergences: Tuple[str, ...]
    message: Optional[str]
    raised: Optional[Dict[str, Any]]
    diagnostic: Optional[Diagnostic]

    @property
    def effective_divergences(self) -> Tuple[str, ...]:
        """``divergences``, less ``"unicode-repr"`` when this interpreter's
        Unicode version is the engine's table's."""
        same = unicodedata.unidata_version == PY_UNICODE_VERSION
        return tuple(d for d in self.divergences if not (same and d == "unicode-repr"))

    @property
    def exact(self) -> bool:
        """Whether this is the reference's report in full: a report with no
        engine-own text and no divergence that counts here."""
        return (
            self.status == "report"
            and not self.inexact
            and not self.effective_divergences
        )

    @classmethod
    def _from_native(cls, raw: Dict[str, Any]) -> "FhgmResult":
        diagnostic = raw["diagnostic"]
        report = raw["report"]
        if report is not None:
            report = dict(report, contract=json.loads(report["contract"]))
        return cls(
            status=raw["status"],
            report=report,
            inexact=tuple(raw["inexact"]),
            divergences=tuple(raw["divergences"]),
            message=raw["message"],
            raised=raw["raised"],
            diagnostic=Diagnostic(**diagnostic) if diagnostic is not None else None,
        )


class Stream:
    """A push stream: ``feed`` chunks, then ``finish``. ``cancel`` is safe from
    another thread. Use as a context manager to release it exactly once."""

    def __init__(self, native):
        self._native = native

    def feed(self, chunk) -> bool:
        """Feed bytes. True once later bytes cannot change the report, so a
        reader may stop: for ``"validate"`` once the header block has ended
        (or failed); for ``"validate-whole"`` and ``"verify"``, only after a
        failure."""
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


def _input(data, what: str):
    """A parent-link input: a path (``str``/``PathLike``, as ``str``) the
    engine reads, or a buffer as :func:`_buffer` gives it."""
    if isinstance(data, (str, os.PathLike)):
        path = os.fspath(data)
        if isinstance(path, bytes):
            raise TypeError(f"{what}: a path must be str or a str PathLike, not bytes")
        if "\0" in path:
            raise ValueError(f"{what}: embedded null byte in path")
        if os.path.isdir(path):
            raise ValueError(f"{what} {path} is a directory")
        return path
    return _buffer(data, what)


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


def _write_all(output, data: bytes) -> None:
    """Write all of ``data`` to a binary file object. The object itself is
    written first (a writer may require ``bytes``); after a short write the
    rest follows as memoryview slices. ``None`` (a non-blocking stream with
    no room) and 0 are errors, as in the engine's own writer."""
    view = None
    done = 0
    while True:
        count = output.write(data if view is None else view[done:])
        if count is None:
            raise ValueError(
                "the output returned None (non-blocking streams are not supported)"
            )
        count = operator.index(count)
        remaining = len(data) - done
        if count == 0 and remaining:
            raise OSError("the output accepted no bytes")
        if not 0 <= count <= remaining:
            raise ValueError("invalid byte count returned by output.write")
        done += count
        if done >= len(data):
            return
        if view is None:
            view = memoryview(data)


def _flush_standard_streams() -> None:
    """Flush Python's own standard streams (when open) before writing through
    a duplicate of a descriptor, so their buffered text comes first."""
    import sys

    for stream in (sys.stdout, sys.stderr):
        if stream is not None and not getattr(stream, "closed", False):
            try:
                stream.flush()
            except (OSError, ValueError):
                pass


class _Descriptor:
    """A binary writer over a duplicate of descriptor ``number`` (named by
    ``path`` in errors); written in place at its position."""

    def __init__(self, number: int, path: str):
        _flush_standard_streams()
        try:
            self.stream = os.fdopen(os.dup(number), "wb", buffering=0)
        except OverflowError:  # past a C int: no descriptor has this number
            raise OSError(errno.EBADF, f"{path}: {os.strerror(errno.EBADF)}") from None
        except OSError as error:
            raise OSError(error.errno or errno.EBADF, f"{path}: {error}") from None

    def __enter__(self):
        return self.stream

    def __exit__(self, *exc):
        self.stream.close()
        return False


def _descriptor_number(path: str) -> Optional[int]:
    """The descriptor ``path`` names on Unix (``/dev/stdout`` 1,
    ``/dev/stderr`` 2, ``/dev/fd/N``, ``/proc/self/fd/N``), else None. Such an
    output is written through a duplicate of that descriptor, in place, even
    when it is a redirected regular file (as the engine does). N is ASCII
    digits, at most ``u32::MAX``, as the engine reads it; any other path is an
    ordinary one."""
    if os.name == "nt":
        return None
    if path in ("/dev/stdout", "/dev/stderr"):
        return 1 if path == "/dev/stdout" else 2
    for prefix in ("/dev/fd/", "/proc/self/fd/"):
        rest = path[len(prefix) :]
        if path.startswith(prefix) and rest.isascii() and rest.isdigit():
            # Cut before int(), which refuses thousands of digits.
            digits = rest.lstrip("0") or "0"
            number = int(digits) if len(digits) <= 10 else 2**32
            return number if number < 2**32 else None
    return None


def _same_file(output: str, source: str) -> bool:
    """Whether ``output`` (followed through links, as it would be written)
    is the file ``source``."""
    try:
        return os.path.samefile(output, source)
    except OSError:
        return False


def _about(error: OSError, path: str) -> OSError:
    """``error`` naming ``path``, what the caller asked for, instead of the
    temporary file."""
    return OSError(error.errno, error.strerror, path, getattr(error, "winerror", None))


#: The most symbolic links followed in a row (as the engine).
_MAX_LINKS = 40


def _follow_links(path: str) -> str:
    """``path`` with its final component's symbolic links followed, even a
    dangling one. Nothing else changes: ``realpath`` would also drop a
    separator at the end, and ``in.fa/`` is not the file ``in.fa``."""
    at = path
    for _ in range(_MAX_LINKS + 1):
        if not os.path.islink(at):
            return at
        at = os.path.join(os.path.dirname(at), os.readlink(at))
    raise OSError(errno.ELOOP, os.strerror(errno.ELOOP), path)


def _random_suffix() -> str:
    alphabet = "abcdefghijklmnopqrstuvwxyz0123456789"
    return "".join(secrets.choice(alphabet) for _ in range(6))


def _create_beside(target: str, mode: int) -> Tuple[int, str]:
    """A new file ``.NAME.fhstrip-XXXXXX`` beside ``target``, open for
    writing, and its path; 16 names are tried."""
    directory, base = os.path.split(target)
    # At most 64 characters and 128 bytes of the name (as the engine does),
    # so the temporary name stays within NAME_MAX.
    name = ""
    for ch in base[:64]:
        if len(os.fsencode(name + ch)) > 128:
            break
        name += ch
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_BINARY", 0)
    for _ in range(16):
        temporary = os.path.join(directory, f".{name}.fhstrip-{_random_suffix()}")
        try:
            return os.open(temporary, flags, mode), temporary
        except FileExistsError:
            pass
    raise FileExistsError(
        errno.EEXIST, "no free name for the temporary file beside it", target
    )


def _sync_directory(target: str) -> None:
    """Sync ``target``'s directory after a rename, where the system allows
    it (not on Windows); a failure only weakens durability."""
    if os.name == "nt":
        return
    try:
        descriptor = os.open(os.path.dirname(target) or ".", os.O_RDONLY)
    except OSError:
        return
    try:
        os.fsync(descriptor)
    except OSError:
        pass
    finally:
        os.close(descriptor)


def _write_existing(path: str, payload: bytes, *, regular: bool) -> None:
    """Write ``payload`` into the existing file ``path`` itself. It is never
    created: Linux refuses ``O_CREAT`` on another user's FIFO in ``/tmp``."""
    flags = os.O_WRONLY | getattr(os, "O_BINARY", 0) | (os.O_TRUNC if regular else 0)
    with os.fdopen(os.open(path, flags), "wb") as stream:
        stream.write(payload)
        if regular:
            stream.flush()
            os.fsync(stream.fileno())


def _replace(path: str, payload: bytes) -> None:
    """Write ``payload`` to ``path`` the way :meth:`Engine.strip` writes a
    path output (the same rules as the engine's path-to-path strip; specs/021
    contracts/host-file-safety.md, profile ``replace-or-in-place``).

    A symbolic link (even a dangling one) is followed to its final target,
    which is written; the link is kept. A regular target is replaced
    all-or-nothing through a temporary file beside it (keeping its
    permissions, not its owner). Written in place instead: an existing
    non-regular target (a device or FIFO; a FIFO with no reader blocks), and
    an existing target whose directory is not writable."""
    number = _descriptor_number(path)
    if number is not None:
        # A redirected stream (`> file` or `>> file`): written through a
        # duplicate of the descriptor, at its position, never replaced.
        with _Descriptor(number, path) as stream:
            _write_all(stream, payload)
        return

    def status_of(name: str) -> Optional[os.stat_result]:
        try:
            return os.stat(name)
        except FileNotFoundError:
            return None

    # Stat the path as given (following links, as open() does) before
    # resolving anything: an existing non-regular file, including "magic"
    # links such as /proc/self/fd/N of a pipe whose link text names no real
    # path, is written through the original path.
    status = status_of(path)
    if status is not None and not stat.S_ISREG(status.st_mode):
        _write_existing(path, payload, regular=False)
        return
    target = _follow_links(path)
    status = status_of(target)
    if status is not None and not stat.S_ISREG(status.st_mode):
        _write_existing(target, payload, regular=False)
        return
    if os.path.basename(target) in ("", os.curdir, os.pardir):
        # `new.fa/` names a directory, and there is none (the engine's codes).
        code = (
            errno.ENOTDIR if target and not os.path.basename(target) else errno.ENOENT
        )
        raise OSError(code, os.strerror(code), path)
    # Never set-user-ID, set-group-ID or sticky. Not on Windows, whose only
    # bit is read-only.
    mode = None if status is None or os.name == "nt" else status.st_mode & 0o777
    try:
        descriptor, temporary = _create_beside(target, 0o666 if mode is None else mode)
    except PermissionError as error:
        if status is None:
            raise _about(error, path) from None
        _write_existing(target, payload, regular=True)
        return
    except OSError as error:
        raise _about(error, path) from None
    try:
        try:
            with os.fdopen(descriptor, "wb") as stream:
                if mode is not None:
                    os.fchmod(descriptor, mode)  # os.open() applied the umask
                stream.write(payload)
                stream.flush()
                os.fsync(descriptor)
            os.replace(temporary, target)
        except OSError as error:
            raise _about(error, path) from None
    except BaseException:
        try:
            os.unlink(temporary)
        except OSError:
            pass
        raise
    _sync_directory(target)


class _GenomePath(str):
    """A genome path the engine reads itself (ABI 0.6)."""


def _utf8(text: str) -> bool:
    try:
        text.encode("utf-8")
        return True
    except UnicodeEncodeError:
        return False


def _read_whole(path: str) -> bytes:
    with open(path, "rb") as stream:
        return stream.read()


def _placeholders(texts, blobs):
    """A function giving each label text the engine can hold as UTF-8 as
    itself, and any other (surrogate-escaped path bytes) a placeholder
    token, with the token-to-text map for :func:`_relabel`. A token carries
    a random nonce and is checked against every label and input, so no real
    text can be taken for it."""
    tokens = {}

    def engine_label(text):
        try:
            text.encode("utf-8")
            return text
        except UnicodeEncodeError:
            while True:
                token = f"\x00fh-label-{secrets.token_hex(16)}\x00"
                if not any(token in label for label in texts) and not any(
                    token.encode() in blob for blob in blobs
                ):
                    break
            tokens[token] = text
            return token

    return engine_label, tokens


def _strict_json(value) -> bytes:
    """``value`` as a UTF-8 JSON document the engine reads back as the same
    Python value: ``None``, ``bool``, ``int``, finite ``float``, ``str``,
    ``list`` and ``dict`` with ``str`` keys only. Anything else raises
    ``TypeError``; a non-finite float or a string with a lone surrogate
    raises ``ValueError`` (``UnicodeEncodeError``)."""

    def check(item):
        if item is None or isinstance(item, (bool, int, str)):
            return
        if isinstance(item, float):
            if not math.isfinite(item):
                raise ValueError(f"a non-finite float ({item!r}) has no JSON form")
            return
        if isinstance(item, list):
            for element in item:
                check(element)
            return
        if isinstance(item, dict):
            for key, element in item.items():
                if not isinstance(key, str):
                    raise TypeError(
                        f"a mapping key must be a str, not {type(key).__name__}"
                    )
                check(element)
            return
        raise TypeError(f"{type(item).__name__} has no exact JSON form")

    check(value)
    return json.dumps(value, ensure_ascii=False, allow_nan=False).encode("utf-8")


class Engine:
    """An immutable engine for one consumer support profile.

    ``profile`` defaults to ``"family-1"``, the Rust, C and Wasm default:
    raw-main reads as Specification v1.0.0 and earlier-major records by rule
    V8 with a warning, and :meth:`migrate` has its v1.0.0 targets (specs/020
    T022b; earlier releases defaulted to ``"python"``). ``"python"`` is the
    profile of the ``fair-bioheaders`` toolkit 0.13 and later, which names it
    explicitly (raw-main read as Specification v0.8.0).
    ``limits`` lowers bounds (names as in ``provenance["limits_applied"]``,
    for example ``in_memory_decompressed_bytes``); ``raise_limits`` raises
    them above the specification values explicitly. ``draft_lanes`` opens
    opt-in draft lanes allowed by the profile (``("fht",)``).
    ``exact_decimals=True`` returns decimals as :class:`decimal.Decimal`.
    """

    def __init__(
        self,
        profile: str = "family-1",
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

    def validate_whole(self, source, *, container: str = "auto") -> Report:
        """Every layer except the checksum, over the whole input: framing and
        decoding run to its end as for :meth:`verify` (a late FHR line, R10;
        transport damage after the header block), with no digest.

        A path is opened and read as :meth:`verify` reads it (a FIFO or
        ``/dev/stdin`` to its end; a directory raises the read's
        :class:`OSError`). The report has the shape of a :meth:`validate`
        report (checksum ``not-run``, reason ``not-requested``); it does not
        say which operation produced it, so the caller tracks that."""
        return self._run("validate-whole", source, container)

    def stream(self, operation: str = "verify", *, container: str = "auto") -> Stream:
        """A push stream (``operation`` is one of :data:`OPERATIONS`)."""
        return Stream(self._native.stream(operation, container))

    def strip(self, source, *, container: str = "auto", output=None) -> StripResult:
        """Remove the leading FAIR-bioHeaders header block and change nothing
        else (framing only: the header is not validated). Input without a
        header succeeds and comes back whole (``header_lines`` is then 0).

        **Input** (``source``)

        - Bytes-like, a path or a binary file object. An :class:`mmap.mmap`
          counts as bytes-like and is read from offset 0 whatever its
          position. One other than ``bytes`` (``bytearray``, ``memoryview``,
          ``mmap``) is copied once first.
        - gzip/BGZF input is decompressed; the payload is always plain.
        - A metadata container raises :class:`ValueError`. So does a directory
          when ``output`` is a path; otherwise it is the system's
          :class:`OSError`.

        **Without** ``output`` the payload is returned in
        :attr:`StripResult.payload`. It is buffered whole in memory (roughly
        twice the payload while it is handed to Python).

        **With an** ``output`` **path** the result is all-or-nothing:

        - The payload goes to a temporary file beside the output that replaces
          it only on success, so a rejection or failure leaves no partial or
          stray file and an existing output untouched (``written_bytes`` is
          then 0). This needs write access to the output's directory.
        - The output keeps its permissions (not set-user-ID, set-group-ID or
          sticky) but not its owner, and other hard links to it keep the old
          content.
        - A symbolic link (even a dangling one) is followed and its target
          written; the link is kept.
        - An output that is the ``source`` path itself (same path, hard or
          symbolic link) raises :class:`ValueError`.
        - From a bytes-like or file-object source the payload is buffered,
          then written by the same rules.

        Written in place instead, and **not** all-or-nothing:

        - an existing non-regular output (``/dev/null``; a FIFO, which blocks
          until a reader opens it);
        - an existing output whose directory is not writable;
        - a descriptor path (``/dev/stdout``, ``/dev/fd/N``), at the
          descriptor's position.

        **With a writable binary file object** as ``output`` the payload is
        streamed into it (from a bytes-like source: buffered, then written).
        A late header line rejected after payload bytes were streamed leaves
        them there (``written_bytes`` counts them).

        **Threads**: engine work on bytes and paths runs without the GIL;
        streaming from or to Python file objects holds it, since each read and
        write calls into Python.
        """
        if isinstance(source, mmap.mmap):
            source = memoryview(source)
        if isinstance(source, (bytes, bytearray, memoryview)):
            raw = self._native.strip_bytes(
                container, source if isinstance(source, bytes) else bytes(source)
            )
            return self._deliver(StripResult._from_native(raw), output)
        is_path = isinstance(source, (str, os.PathLike))
        if is_path:
            source = os.fsdecode(source)
        out_path = isinstance(output, (str, os.PathLike))
        if out_path:
            output = os.fsdecode(output)
        number = _descriptor_number(output) if out_path else None
        if is_path and number is not None:
            # Through this process's own duplicate of the descriptor (the
            # engine refuses numbers other than 1 and 2 by path).
            if os.path.isdir(source):
                raise ValueError(f"input {source} is a directory")
            if _same_file(output, source):
                raise ValueError(
                    f"output {output} is the input file; it would be "
                    "truncated before it is read"
                )
            with open(source, "rb") as stream:
                with _Descriptor(number, output) as sink:
                    return StripResult._from_native(
                        self._native.strip_stream(container, stream, sink)
                    )
        if is_path and (output is None or out_path):
            return StripResult._from_native(
                self._native.strip_path(container, source, output)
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
            _replace(os.fsdecode(output), result.payload)
        else:
            _write_all(output, result.payload)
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
        object that is not a buffer raises :class:`TypeError`. Each may
        instead be a path (``str`` or ``os.PathLike``, ABI 0.6): the engine
        opens it during the call and reads it to its end in chunks, never
        holding it whole, with the report its bytes give as a buffer. Every
        path is opened before any is read. A path must name a regular file:
        a directory, FIFO, device or socket raises :class:`ValueError`
        without being read (read such an input yourself and pass the bytes),
        as does a path with a NUL. A file that cannot be opened or read
        raises :class:`OSError` with its ``errno`` and ``filename`` (no
        report). ``bytes`` is always data, never a path: ``os.fsencode(path)``
        passed as data is verified as content, not opened. ``parents``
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
            normalized.append((label, _input(item[1], "parent data"), container))
        target = _input(target, "target")
        return ParentLinkReport._from_native(
            self._native.verify_parent_links(
                target, normalized, require_all, target_container
            )
        )

    def combine(
        self,
        metadata,
        sequence,
        *,
        metadata_container: str,
        container: str,
        output=None,
    ) -> CombineResult:
        """Combine ``metadata`` with ``sequence``, stamping the checksum, as
        ``bioheaders combine`` does: the sequence's own header block (if any)
        is replaced, a GFF3 ``##gff-version`` line stays first, and the
        stamped record is validated. Restamping a file is combining it with
        itself.

        ``metadata_container`` is ``metadata-yaml``, ``metadata-json`` or a
        sequence container whose header is read (the whole file is framed).
        ``container`` is the sequence's: ``fasta``, ``fhp-fasta``, ``gfa`` or
        ``gff3`` (no sniffing). Both inputs are buffers (``bytes`` without a
        copy, any other C-contiguous buffer copied once) or paths. gzip/BGZF
        sequence input is decoded; the output is always plain.

        A path ``sequence`` is read twice (hash, then write) and hashed with
        SHA-512/256 once; the second read is checked against a keyed digest of
        the first, and a change raises :class:`ValueError`; a sequence that
        is not a regular file raises
        :class:`ValueError` (it cannot be read twice). With an ``output``
        path the result is all-or-nothing by the rules of :meth:`strip`
        (temporary file beside it, symbolic links followed; written in place:
        non-regular outputs, an existing output in a read-only directory, and
        descriptor paths such as ``/dev/stdout``). In-place outputs may retain
        partial bytes after a late failure. An output that is the
        sequence or the metadata path (by any link, in every form) raises
        :class:`ValueError` before the sequence is read. With a writable binary file object as ``output``
        nothing is written until the header has been computed and validated;
        the second read then streams into it and cannot be rolled back.
        Without ``output`` the combined
        file is returned in :attr:`CombineResult.output`.

        A buffer ``sequence`` is combined in memory; an ``output`` then
        receives the result only after validation. An output path must not
        alias the metadata path. A binary stream must accept the entire result.
        In memory the engine holds one output buffer (about the stripped,
        decompressed sequence) beside the inputs: memory that runs out there,
        or while the output becomes ``bytes``, raises :class:`MemoryError`
        (whose message may be empty in the second case).
        """
        if isinstance(sequence, mmap.mmap):
            sequence = memoryview(sequence)
        if isinstance(metadata, mmap.mmap):
            metadata = memoryview(metadata)
        meta_is_path = isinstance(metadata, (str, os.PathLike))
        if meta_is_path:
            metadata = os.fsdecode(metadata)
        out_is_path = isinstance(output, (str, os.PathLike))
        if out_is_path:
            output = os.fsdecode(output)
        if meta_is_path and os.path.isdir(metadata):
            raise ValueError(f"input {metadata} is a directory")
        if isinstance(sequence, (str, os.PathLike)):
            meta = metadata if meta_is_path else _buffer(metadata, "metadata")
            source = os.fsdecode(sequence)
            number = _descriptor_number(output) if out_is_path else None
            if number is not None:
                # Through this process's own duplicate of the descriptor, as
                # the buffer form writes it (the engine refuses numbers other
                # than 1 and 2 by path).
                for source_path in ([meta] if meta_is_path else []) + [source]:
                    if _same_file(output, source_path):
                        raise ValueError("Output must differ from the input files")
                with _Descriptor(number, output) as stream:
                    raw = self._native.combine_stream(
                        metadata_container, meta, container, source, stream
                    )
                return CombineResult._from_native(raw)
            if output is None or out_is_path:
                raw = self._native.combine_path(
                    metadata_container,
                    meta,
                    container,
                    source,
                    output,
                )
            elif hasattr(output, "write"):
                raw = self._native.combine_stream(
                    metadata_container, meta, container, source, output
                )
            else:
                raise TypeError(
                    "output must be a path or a writable binary file object"
                )
            return CombineResult._from_native(raw)
        if output is not None and not out_is_path and not hasattr(output, "write"):
            raise TypeError("output must be a path or a writable binary file object")
        metadata_stat = None
        if meta_is_path:
            if out_is_path and _same_file(output, metadata):
                raise ValueError("Output must differ from the input files")
            with open(metadata, "rb") as stream:
                if out_is_path:
                    metadata_stat = os.fstat(stream.fileno())
                metadata = stream.read()
        raw = self._native.combine_bytes(
            metadata_container,
            _buffer(metadata, "metadata"),
            container,
            _buffer(sequence, "sequence"),
        )
        result = CombineResult._from_native(raw)
        if output is None or not result.written:
            return result
        if out_is_path:
            if metadata_stat is not None:
                try:
                    same = os.path.samestat(metadata_stat, os.stat(output))
                except FileNotFoundError:
                    same = False
                if same:
                    raise ValueError("Output must differ from the input files")
            _replace(output, result.output)
        else:
            _write_all(output, result.output)
        return CombineResult(
            result.status,
            None,
            result.checksum,
            result.header_type,
            result.output_bytes,
            result.warnings,
            None,
        )

    def convert(self, source, *, from_container: str, to: str) -> ConvertResult:
        """Convert metadata between the engine's forms, as ``bioheaders
        convert`` does: read ``source`` (``metadata-yaml``, ``metadata-json``,
        or the header of a ``fasta``/``fhp-fasta``/``gfa``/``gff3`` file,
        gzip/BGZF decoded), validate it, and write it as ``to`` (the same six
        names; a GFF3 output starts with ``##gff-version 3``). The record is
        written as read: no checksum is stamped. HTML microdata and JSON-LD
        are not engine forms. ``source`` is a buffer or a path (read whole).
        """
        if isinstance(source, (str, os.PathLike)):
            with open(source, "rb") as stream:
                source = stream.read()
        if isinstance(source, mmap.mmap):
            source = memoryview(source)
        return ConvertResult._from_native(
            self._native.convert_bytes(from_container, _buffer(source, "source"), to)
        )

    def vital_stats(self, source) -> VitalStatsResult:
        """``vitalStats`` of a FASTA (``metadata --stats-from``): its FHR
        header skipped, gzip/BGZF decoded, read in the reference's 1 MiB
        chunks. ``source`` is a buffer, a path (streamed, without the GIL) or
        a readable binary file object (streamed, holding the GIL)."""
        if isinstance(source, (str, os.PathLike)):
            return VitalStatsResult._from_native(
                self._native.vital_stats_path(os.fspath(source))
            )
        if hasattr(source, "read") and not isinstance(source, mmap.mmap):
            return VitalStatsResult._from_native(
                self._native.vital_stats_stream(source)
            )
        if isinstance(source, mmap.mmap):
            source = memoryview(source)
        return VitalStatsResult._from_native(
            self._native.vital_stats_bytes(_buffer(source, "source"))
        )

    def gff3_header_report(
        self, source, genome=None, *, label=None
    ) -> HeaderReportResult:
        """The FHGFF3 header report of a GFF3 file, as Tools-Python
        ``bioheaders.gff3.header_report(path, genome)`` returns it
        (HDR-004..010 for gff3-validator).

        ``source`` is a path (``str`` or ``PathLike``, read whole into
        memory) or a buffer. ``label`` is the name the reference would print
        for it (default: the path as given, or ``"<buffer>"``); ``str``,
        ``bytes`` and ``PathLike`` are accepted, undecodable bytes included.
        ``genome`` is None, a path or ``(label, buffer)``. A genome path is
        read only when the reference would read it (a readable name and a
        passing genome link); that costs a second scan of ``source``, the
        first deciding whether the genome is needed. A path that cannot be
        opened raises ``OSError``, as the reference does."""
        tokens = {}
        given = []  # every label text, so no placeholder can occur in one
        inputs = []  # the input bytes in hand, likewise

        def engine_label(text):
            # A label the engine cannot hold as UTF-8 (surrogate-escaped
            # path bytes) goes in as a placeholder, put back afterwards. The
            # placeholder carries a random nonce and is checked against every
            # label and the input, so no real text can be taken for it.
            try:
                text.encode("utf-8")
                return text
            except UnicodeEncodeError:
                while True:
                    token = f"\x00fh-label-{secrets.token_hex(16)}\x00"
                    if not any(token in label for label in given) and not any(
                        token.encode() in blob for blob in inputs
                    ):
                        break
                tokens[token] = text
                return token

        if isinstance(source, (str, os.PathLike)):
            if label is None:
                label = source
            with open(source, "rb") as stream:
                source = stream.read()
        elif label is None:
            label = "<buffer>"
        if isinstance(source, mmap.mmap):
            source = memoryview(source)
        data = _buffer(source, "source")
        label_text = _label_text(label)
        genome_text = None
        if genome is not None:
            genome_text = _label_text(
                genome[0] if isinstance(genome, tuple) else genome
            )
            given.append(genome_text)
        given.append(label_text)
        inputs.append(data)
        if isinstance(genome, tuple) and isinstance(genome[1], (bytes, bytearray)):
            inputs.append(bytes(genome[1]))
        native_label = engine_label(label_text)

        def run(native_genome=None):
            raw = self._native.gff3_header_report(native_label, data, native_genome)
            if tokens:
                raw = _relabel(raw, tokens)
            return HeaderReportResult._from_native(raw)

        native_genome = None
        if genome is not None:
            if isinstance(genome, tuple):
                _, gdata = genome
                path = None
            else:
                gdata, path = None, genome
            gtext = genome_text
            container = container_for_name(gtext)
            if gdata is None:
                gdata = b""
                if container is not None:
                    # The reference opens the genome only for a readable name
                    # and a passing link, so a missing genome path only
                    # matters then: decide first, then read it.
                    probe = run()
                    if (
                        probe.status == "report"
                        and probe.reference_raises is None
                        and probe.report["genome_link"]["ok"]
                    ):
                        with open(path, "rb") as stream:
                            gdata = stream.read()
                    else:
                        return probe
            elif isinstance(gdata, mmap.mmap):
                gdata = memoryview(gdata)
            native_genome = (engine_label(gtext), container, _buffer(gdata, "genome"))
        return run(native_genome)

    def microdata_export(self, text, *, family: str = "FHR", format: str = "yaml"):
        """Export one article-table record as a metadata DOCUMENT (YAML or
        JSON), metadata-only by construction: no checksum is computed or
        invented. ``family`` is ``"FHR"``, ``"FHP"`` or ``"FHGFF3"`` (FHT is
        not yet supported and is refused). Returns a dict with ``status``,
        ``document`` (bytes), ``document_text``, ``record``, ``warnings``,
        ``losses`` and ``provenance``.
        """
        if not isinstance(text, str):
            text = (
                text.decode("utf-8")
                if isinstance(text, (bytes, bytearray))
                else str(text)
            )
        return self._native.microdata_export(text, family, format)

    def microdata_embed(
        self, text, sequence, *, family: str = "FHR", container: str = "fasta"
    ):
        """Emit a file-bound FH* artifact from an article table. The FH
        checksum (``combined["checksum"]``) is stamped by the combine layer
        over the emitted artifact's content — an existing header block in
        ``sequence`` is stripped and gzip/BGZF input is decoded first, as
        :meth:`combine` does — not over the raw supplied bytes. The result's
        ``sequence_sha256`` is a distinct value: the SHA-256 digest of the
        exact supplied ``sequence`` buffer, including any existing header or
        compression framing, before combine strips/decodes it. ``sequence``
        is bytes or a C-contiguous buffer. Returns a dict with ``status``,
        ``combined`` (output bytes, checksum, header_type, warnings),
        ``record``, ``warnings``, ``losses``, ``provenance`` and
        ``sequence_sha256``.
        """
        if not isinstance(text, str):
            text = (
                text.decode("utf-8")
                if isinstance(text, (bytes, bytearray))
                else str(text)
            )
        return self._native.microdata_embed(
            text, family, _buffer(sequence, "sequence"), container
        )

    def seqcol(self, source) -> SeqColResult:
        """The GA4GH sequence collection (SeqCol) digests of a FASTA, as
        ``refget.utils.seqcol_digest(fasta_to_seqcol_dict(path))`` computes
        them (refget 0.14.0, gtars 0.12.0): its FHR header skipped, gzip/BGZF
        decoded. ``source`` is a buffer (``bytes`` included), a path (``str``
        or ``PathLike``, undecodable bytes included; streamed, without the
        GIL) or a readable binary file
        object (streamed, holding the GIL). Memory grows with the number of
        records and the length of their names, never with the sequence, and
        is proportional to the ``seqcol_memory_bytes`` limit (default 2 GiB, 2**31
        bytes, separate from ``in_memory_decompressed_bytes`` since ABI 0.7;
        each record counts 256 bytes plus twice its name; over it the result
        is ``"rejected"`` with ``LIMIT.seqcol-memory-bytes``, after the whole input
        was read; lower it with ``Engine(limits={"seqcol_memory_bytes": n})`` or
        raise it with ``Engine(raise_limits={"seqcol_memory_bytes": n})``). If
        memory runs out below that limit, in the engine or while the
        collection becomes Python objects, it raises ``MemoryError`` (a
        condition of the machine, not a verdict about the file); raised
        while the Python objects are built, its message can be empty. A path
        that cannot be opened or read raises the ``OSError`` subclass
        ``open()``/``read()`` would (``IsADirectoryError`` for a directory),
        with ``errno`` and ``filename``."""
        if isinstance(source, (str, os.PathLike)):
            # A bytes path (a PathLike may give one) as text with surrogate
            # escapes, which the binding turns back into the same bytes.
            path = os.fsdecode(os.fspath(source))
            return SeqColResult._from_native(self._native.seqcol_path(path))
        if hasattr(source, "read") and not isinstance(source, mmap.mmap):
            return SeqColResult._from_native(self._native.seqcol_stream(source))
        if isinstance(source, mmap.mmap):
            source = memoryview(source)
        return SeqColResult._from_native(
            self._native.seqcol_bytes(_buffer(source, "source"))
        )

    def genome_reference_result(self, reference, genomes=()) -> GenomeReferenceResult:
        """The ``genomeReference`` check of ``verify-links`` (spec 007 D-08),
        as Tools-Python ``cli.genome_reference_result(reference, parents)``
        decides it for the genome files ``parents`` names, read as
        ``cli._parent(path)`` reads them. No SeqCol digest is computed: each
        supplied FHR genome's recorded ``seqcol_id`` (and
        ``accessionID.name``) is compared with ``reference``.

        ``reference`` is the decoded ``genomeReference`` value (see
        :func:`_strict_json` for what it may hold). Each genome is a path
        (``str``, ``bytes`` or ``PathLike``; read only when its name is one
        the reference reads) or ``(label, buffer)``; its label is the path as
        given and appears in ``detail``, undecodable bytes included. Genomes
        are read in order; a path that cannot be opened raises ``OSError``, as
        the reference does, unless a genome before it already makes the
        reference raise. A buffer genome is held in memory. Each path is
        opened once here; a regular file is then read by the engine in chunks
        during the call (ABI 0.6), and anything else (a FIFO, a device) is
        read whole from that open. The paths of a call with a label that is
        not UTF-8 are read whole too.

        A ``reference`` that is not strict JSON raises ``TypeError`` or
        ``ValueError`` before the engine runs; a reader limit in it (depth,
        size, nodes) is a ``"limit"`` result, as a genome's is."""
        document = _strict_json(reference)
        entries = []  # (label text, container, bytes)
        failure = None
        for genome in genomes:
            if isinstance(genome, tuple):
                label, data = genome
                text = _label_text(label)
                if isinstance(data, mmap.mmap):
                    data = memoryview(data)
                data = _buffer(data, "genome")
            else:
                text = _label_text(genome)
                data = b""
                if container_for_name(text) is not None:
                    # Opened once, here, so an unopenable path raises the
                    # OSError the reference raises. A regular file is then
                    # read by the engine by path, in chunks; anything else (a
                    # FIFO, a device) is read whole from this one open, as the
                    # engine reads only regular files.
                    try:
                        with open(genome, "rb") as stream:
                            if stat.S_ISREG(os.fstat(stream.fileno()).st_mode):
                                data = _GenomePath(os.fsdecode(os.fspath(genome)))
                            else:
                                data = stream.read()
                    except OSError as error:
                        failure = error
                        break
            entries.append((text, container_for_name(text), data))
        if not all(_utf8(text) for text, _, _ in entries):
            # A placeholder label must be checked against every genome's
            # bytes (_placeholders), so this call reads its paths whole.
            entries = [
                (
                    text,
                    container,
                    _read_whole(data) if isinstance(data, _GenomePath) else data,
                )
                for text, container, data in entries
            ]
        engine_label, tokens = _placeholders(
            [text for text, _, _ in entries], [data for _, _, data in entries]
        )
        native = [
            (engine_label(text), container, data) for text, container, data in entries
        ]
        raw = self._native.genome_reference_result(document, native)
        if tokens:
            raw = _relabel(raw, tokens)
        result = GenomeReferenceResult._from_native(raw)
        if failure is not None and result.status == "report":
            raise failure
        return result

    def fhgm_check_models(
        self, data, predecessors=(), *, enabled: bool = False, contract: str = "native"
    ) -> FhgmResult:
        """FHGM model checks over one carrier's exact bytes, as Tools-Python
        ``bioheaders.fhgm.check_models(data, predecessors)`` runs them with
        ``BIOHEADERS_EXPERIMENTAL_FHGM`` open (``enabled``) and
        ``BIOHEADERS_FHGM_CONTRACT`` selecting ``contract`` (``"native"``,
        the published 0.1, or ``"draft"``, the historical V7 replay). The
        engine reads no environment: both are arguments, and a closed lane
        is a ``"lane"`` result with the reference's text.

        ``data`` and each predecessor are a buffer or a path (read whole):
        the carrier as the reference's library receives it (already
        decompressed), and the prior snapshots, the only history a revision
        pointer resolves against. Everything is held in memory."""

        def whole(item, what):
            if isinstance(item, (str, os.PathLike)):
                with open(item, "rb") as stream:
                    return stream.read()
            if isinstance(item, mmap.mmap):
                item = memoryview(item)
            return _buffer(item, what)

        if not isinstance(enabled, bool):
            # "0" or 0 must never open the lane by truthiness.
            raise TypeError(f"enabled must be a bool, not {type(enabled).__name__}")
        carrier = whole(data, "data")
        prior = [whole(item, "predecessor") for item in predecessors]
        return FhgmResult._from_native(
            self._native.fhgm_check_models(carrier, prior, enabled, contract)
        )

    def migrate(
        self,
        data,
        container,
        operations=None,
        edits=None,
        ledger=None,
        check=False,
        label=None,
    ) -> Dict[str, Any]:
        """Migrate one FHR 2.x, FHP 1.x or FHGFF3 1.x record held in memory
        to FHR 3.0, FHP 2.0 or FHGFF3 2.0 (Specification v1.0.0;
        ``specs/020-spec-v1-support/contracts/migrate.md``).

        ``data`` is a buffer: a file (plain, gzip or BGZF; ``container``
        ``"auto"`` sniffs it, or ``"fasta"``, ``"fhp-fasta"``, ``"gfa"``,
        ``"gff3"``) or a metadata file (``"metadata-yaml"``,
        ``"metadata-json"``). ``operations`` (RFC 6902, M6.1), ``edits``
        (``{"op": "set"|"remove", "path", "value"}``, M6.3) and ``ledger``
        (``{"source": NAME, "document": TEXT}`` items, M8) are each a list
        or JSON text. ``check=True`` is a dry run. ``label`` is written as
        ``file`` in the returned ledger entry.

        Returns a :class:`MigrateResult`: the M9 document as a dict
        (``snake_case`` keys, ``report_version`` ``"1.0"``; ``status``
        ``migrated``, ``unchanged``, ``needs-input`` or ``refused``) plus
        ``output``: the migrated bytes, always plain, for ``migrated``
        without ``check``, else None. Its ``report_json`` attribute is the
        engine's document text, unchanged: write that for a report file.
        In the dict a decimal number is the nearest ``float`` unless the
        engine has ``exact_decimals=True`` (:class:`decimal.Decimal`). A
        failed call raises
        (:class:`MigrateUsageError`, ``MemoryError``, ``OSError``, ...; each
        with ``document``, the M9.2 error document). Migrating needs a
        profile with the v1.0.0 targets (the default ``"family-1"``); the
        ``"python"`` profile gives the usage error ``no-target``."""
        report, output, report_json = self._native.migrate_bytes(
            container,
            _buffer(data, "data"),
            *_migrate_options(self, operations, edits, ledger, check, label),
        )
        result = MigrateResult(report)
        result["output"] = output
        result.report_json = report_json
        return result

    def migrate_path(
        self,
        input,
        output=None,
        container="auto",
        report=None,
        ledgers=(),
        patch=None,
        *,
        operations=None,
        edits=None,
        ledger=None,
        check=False,
        label=None,
    ) -> "PathMigration":
        """Migrate a file by path, in two passes and bounded memory
        (M13.1 ``migrate_path``); the input is never written.

        ``output`` is the target; it is None exactly when ``check=True``
        (otherwise ``bad-options``). ``report``, ``ledgers`` and ``patch``
        name the host's other files for the same-file check only
        (:func:`migrate_check_paths`, which runs first): the engine never
        opens them, so pass the ledgers' text in ``ledger``. The other
        arguments are :meth:`migrate`'s.

        Returns a :class:`PathMigration`: ``report`` is the M9 document
        and ``report_json`` its text, unchanged (write that for a report
        file);
        for ``migrated`` the output waits in a temporary file beside
        ``output`` until :meth:`PathMigration.commit`. Use it as a context
        manager: leaving the block without a commit deletes the temporary
        file. ``unchanged`` writes nothing: the host copies the input
        itself (M3.2)."""
        native = self._native.migrate_path(
            container,
            _migrate_path(self, input, "input"),
            _optional_path(self, output, "output"),
            _optional_path(self, report, "report"),
            _ledger_paths(self, ledgers),
            _optional_path(self, patch, "patch"),
            *_migrate_options(self, operations, edits, ledger, check, label),
        )
        return PathMigration(native, self)

    def ledger_merge(self, ledger_json, entry, *, source: str = "ledger") -> str:
        """The ledger document (M8: ``snake_case``, ``ledger_version``
        ``"1.0"``) with ``entry`` merged into ``ledger_json``.
        ``ledger_json`` is the current ledger's text (None, or only white
        space, is an empty ledger); ``entry`` is a report's
        ``ledger_entry`` dict, or None to normalise the ledger. ``source``
        names the ledger in messages. A ledger that does not read, or one
        this engine reads but cannot write back without dropping data (a
        later minor ``ledger_version``, unknown keys), is ``bad-ledger``; a
        conflicting entry is ``ledger-conflict`` (M8.1). The host writes the
        result through :class:`AtomicOutput`, and only after the output it
        names is committed (M8.3). This call cannot know whether that output
        is committed: :meth:`PathMigration.ledger_merge`, which enforces
        the order, is the safe route for a file."""
        if not isinstance(source, str):
            raise TypeError(f"source must be a str, not {type(source).__name__}")
        return self._native.ledger_merge(
            _ledger_text(self, ledger_json, "ledger_json"),
            _ledger_entry(self, entry),
            _migrate_text(self, source, "source"),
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
            # header block complete, so no body bytes are read after it;
            # validate-whole reads to the end or to its first failure (feed()
            # True), after which later bytes cannot change the report, as
            # Engine::validate_whole_reader does. A buffered reader's read(n) waits for n bytes or
            # EOF (a live pipe such as sys.stdin.buffer), so validate uses
            # read1() when the source has it: at most one underlying read per
            # call.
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
                    if stream.feed(chunk) and operation in (
                        "validate",
                        "validate-whole",
                    ):
                        break
                return stream.finish()
        raise TypeError("source must be bytes, a path or a binary file object")


# ---------------------------------------------------------------- migrate


# Bits per chunk that ``int.__repr__`` converts in one step: 2000 bits are
# at most 603 digits, under the least limit ``sys.set_int_max_str_digits``
# accepts (640), so no setting of that limit can refuse a chunk.
_INT_CHUNK_BITS = 2000


def _int_text(value: int) -> str:
    """The decimal digits of ``value``, exactly, at any size: neither
    Python's integer string-conversion limit (``sys.set_int_max_str_digits``,
    4300 digits by default) nor the ``decimal`` module (the pure-Python
    ``_pydecimal`` converts through ``str`` too) is involved. A large value
    is split by ``divmod`` with a power of ten, each half converted the same
    way, the low half zero-padded."""
    value = int.__int__(value)  # an int subclass by its value
    if value.bit_length() <= _INT_CHUNK_BITS:
        return int.__repr__(value)
    return ("-" if value < 0 else "") + _magnitude_text(abs(value), 0)


def _magnitude_text(value: int, width: int) -> str:
    """The digits of ``value`` >= 0, zero-padded to ``width``."""
    bits = value.bit_length()
    if bits <= _INT_CHUNK_BITS:
        return int.__repr__(value).zfill(width)
    # About half the digits go to the low part (log10(2) < 0.30103).
    low_digits = max(1, bits * 30103 // 200000)
    high, low = divmod(value, 10**low_digits)
    high_text = _magnitude_text(high, max(width - low_digits, 0))
    return high_text + _magnitude_text(low, low_digits)


def _exact_json(value) -> str:
    """``value`` as JSON text the engine reads back exactly: ``None``,
    ``bool``, ``int``, finite ``float`` (its ``repr``), finite
    :class:`decimal.Decimal` (its exact digits), ``str``, ``list``/``tuple``
    and ``dict`` with ``str`` keys. Anything else raises ``TypeError``; a
    non-finite number raises ``ValueError``."""

    def emit(item, out):
        if item is None:
            out.append("null")
        elif item is True:
            out.append("true")
        elif item is False:
            out.append("false")
        elif isinstance(item, int):
            out.append(_int_text(item))
        elif isinstance(item, float):
            if not math.isfinite(item):
                raise ValueError(f"a non-finite float ({item!r}) has no JSON form")
            out.append(float.__repr__(item))
        elif isinstance(item, decimal.Decimal):
            if not item.is_finite():
                raise ValueError(f"a non-finite Decimal ({item!r}) has no JSON form")
            out.append(str(item))
        elif isinstance(item, str):
            out.append(json.dumps(item, ensure_ascii=False))
        elif isinstance(item, (list, tuple)):
            out.append("[")
            for index, element in enumerate(item):
                if index:
                    out.append(", ")
                emit(element, out)
            out.append("]")
        elif isinstance(item, dict):
            out.append("{")
            for index, (key, element) in enumerate(item.items()):
                if not isinstance(key, str):
                    raise TypeError(
                        f"a mapping key must be a str, not {type(key).__name__}"
                    )
                if index:
                    out.append(", ")
                out.append(json.dumps(key, ensure_ascii=False))
                out.append(": ")
                emit(element, out)
            out.append("}")
        else:
            raise TypeError(f"{type(item).__name__} has no exact JSON form")

    out: list = []
    emit(value, out)
    return "".join(out)


class MigrateResult(dict):
    """An :meth:`Engine.migrate` result: the M9 document as a dict (plus
    ``output``) and ``report_json``, the engine's document text unchanged.

    The dict converts numbers as every result does: an integer exactly, a
    decimal as the nearest ``float`` (so a number the engine reports as not
    representable reads as its nearest float, and ``1e-400`` as ``0.0``)
    unless the engine has ``exact_decimals=True``. ``report_json`` keeps
    the engine's digits: write it for a report file (the CLI's ``--report
    FILE``). A negative zero is ``0.0`` in both: the engine's document
    gives it so, though the migrated output keeps ``-0.0``.

    ``report_json`` is an attribute of this object only: ``result.copy()``,
    ``dict(result)`` and other copies are plain dicts without it."""

    report_json: str


def _bad_options(engine, message: str) -> Exception:
    """The ``bad-options`` :class:`MigrateUsageError`, with its document."""
    return engine._native.migrate_bad_options(message)


def _migrate_text(engine, text: str, what: str) -> str:
    """``text`` checked to encode as UTF-8: a lone surrogate is
    ``bad-options`` (a ``ValueError`` with a document)."""
    try:
        text.encode("utf-8")
    except UnicodeEncodeError as error:
        raise _bad_options(
            engine,
            f"{what} holds a lone surrogate (U+{ord(error.object[error.start]):04X}), "
            "which has no UTF-8 form",
        ) from None
    return text


def _json_part(engine, value, what: str) -> Optional[bytes]:
    """An ``operations``, ``edits`` or ``ledger`` argument as JSON text for
    the engine: None (none), JSON text (``str`` or a buffer, passed as it
    is) or a list (serialised exactly). A wrong type is ``TypeError``; a
    lone surrogate or a non-finite number is ``bad-options``."""
    if value is None:
        return None
    if isinstance(value, str):
        return _migrate_text(engine, value, what).encode("utf-8")
    if isinstance(value, (bytes, bytearray, memoryview)):
        return bytes(value)
    if isinstance(value, (list, tuple)):
        try:
            text = _exact_json(value)
        except ValueError as error:
            raise _bad_options(engine, f"{what}: {error}") from None
        return _migrate_text(engine, text, what).encode("utf-8")
    raise TypeError(
        f"{what} must be a list, JSON text or None, not {type(value).__name__}"
    )


def _migrate_options(engine, operations, edits, ledger, check, label):
    if not isinstance(check, bool):
        # "0" or 0 must never decide a dry run by truthiness.
        raise TypeError(f"check must be a bool, not {type(check).__name__}")
    if label is not None and not isinstance(label, str):
        raise TypeError(f"label must be a str or None, not {type(label).__name__}")
    return (
        _json_part(engine, operations, "operations"),
        _json_part(engine, edits, "edits"),
        _json_part(engine, ledger, "ledger"),
        check,
        None if label is None else _migrate_text(engine, label, "label"),
    )


def _migrate_path(engine, value, what: str) -> str:
    """A named path (``str``, ``bytes`` or ``PathLike``) as ``str``;
    undecodable bytes are kept (surrogate escapes), so the engine sees the
    OS name exactly. A wrong type is ``TypeError``; a ``str`` the OS
    cannot encode (a lone surrogate other than a surrogate escape on POSIX)
    is ``bad-options``, a ``ValueError`` with the document."""
    try:
        path = os.fspath(value)
    except TypeError:
        raise TypeError(
            f"{what} must be a str, bytes or os.PathLike path, not {type(value).__name__}"
        ) from None
    if isinstance(path, bytes):
        return os.fsdecode(path)
    try:
        os.fsencode(path)
    except UnicodeEncodeError as error:
        raise _bad_options(
            engine,
            f"{what} holds U+{ord(error.object[error.start]):04X}, which the file "
            "system encoding cannot represent",
        ) from None
    return path


def _optional_path(engine, value, what: str) -> Optional[str]:
    return None if value is None else _migrate_path(engine, value, what)


def _ledger_paths(engine, ledgers) -> list:
    if isinstance(ledgers, (str, bytes, os.PathLike)):
        raise TypeError("ledgers is a sequence of paths, not one path")
    return [
        _migrate_path(engine, item, f"ledger path {i}")
        for i, item in enumerate(ledgers)
    ]


def _ledger_text(engine, ledger, what: str) -> bytes:
    if ledger is None:
        return b""
    if isinstance(ledger, str):
        return _migrate_text(engine, ledger, what).encode("utf-8")
    if isinstance(ledger, (bytes, bytearray, memoryview)):
        return bytes(ledger)
    raise TypeError(f"{what} must be JSON text or None, not {type(ledger).__name__}")


_LEDGER_ENTRY_KEYS = ("file", "header_type", "old", "new")


def _ledger_entry(engine, entry):
    """A report's ``ledger_entry`` (or None) as the native tuple."""
    if entry is None:
        return None
    if not isinstance(entry, dict):
        raise TypeError(
            f"entry must be a ledger_entry dict or None, not {type(entry).__name__}"
        )
    unknown = sorted(set(entry) - set(_LEDGER_ENTRY_KEYS), key=str)
    if unknown:
        raise TypeError(f"entry has unknown keys: {', '.join(map(repr, unknown))}")
    for key in ("header_type", "old", "new"):
        if not isinstance(entry.get(key), str):
            raise TypeError(f"entry[{key!r}] must be a str")
    if entry.get("file") is not None and not isinstance(entry["file"], str):
        raise TypeError("entry['file'] must be a str or None")
    for key in _LEDGER_ENTRY_KEYS:
        if entry.get(key) is not None:
            _migrate_text(engine, entry[key], f"entry[{key!r}]")
    return (entry.get("file"), entry["header_type"], entry["old"], entry["new"])


_DEFAULT_ENGINE = None


def _default_engine() -> "Engine":
    """The engine that gives an error document its provenance when a
    path-level call is given none (built once): ``Engine()``, the
    ``family-1`` profile with the default limits."""
    global _DEFAULT_ENGINE
    if _DEFAULT_ENGINE is None:
        _DEFAULT_ENGINE = Engine()
    return _DEFAULT_ENGINE


def migrate_check_paths(
    input, output=None, report=None, ledgers=(), patch=None, *, engine=None
) -> None:
    """Refuse the named paths of a migrate call (contracts/migrate.md M13.1
    ``check_paths``): two that are the same file are the usage error
    ``same-file``; a report or ledger target that is not a regular file or
    a new path is ``bad-options`` (both :class:`MigrateUsageError`); a
    symbolic-link loop is an ``OSError``. Nothing is opened for writing.
    Hosts call it before anything else and again before each later commit
    (the ledger, then the report); :meth:`Engine.migrate_path` calls it
    too. ``engine`` gives the error document its provenance; by default
    that of ``Engine()``, a ``family-1`` engine with the default limits."""
    engine = engine if engine is not None else _default_engine()
    engine._native.migrate_check_paths(
        _migrate_path(engine, input, "input"),
        _optional_path(engine, output, "output"),
        _optional_path(engine, report, "report"),
        _ledger_paths(engine, ledgers),
        _optional_path(engine, patch, "patch"),
    )


class PathMigration:
    """A :meth:`Engine.migrate_path` result (M13.1 ``PathMigration``).

    ``report`` is the M9 document (``snake_case``; numbers as
    :class:`MigrateResult` converts them) and ``report_json`` its text,
    unchanged: write that for a report file. ``report`` and
    :meth:`commit` return the same dict object. For ``migrated`` (not a
    check) the output is written and synced to a temporary file
    ``.NAME.fhmigrate-XXXXXX`` beside the target; :meth:`commit` renames it
    into place. Leaving a ``with`` block, or :meth:`close`, without a
    commit deletes it. On Windows the input stays open until then, so
    nothing can be renamed over it. Host misuse (a second commit, a commit after
    :meth:`close`, the ledger before a successful commit) raises
    ``RuntimeError``."""

    def __init__(self, native, engine):
        self._native = native
        self._engine = engine

    @property
    def report(self) -> Dict[str, Any]:
        """The M9 document."""
        return self._native.report

    @property
    def report_json(self) -> str:
        """The M9 document's JSON text, as the engine wrote it."""
        return self._native.report_json

    def commit(self) -> Dict[str, Any]:
        """Rename a ``migrated`` output into place (M10.6) and return the
        report. A result with no output (any other status, or a check)
        commits nothing, so a host may always call it. The output target is
        checked again first: one that has become the input is
        ``same-file`` and nothing is renamed. A failure deletes the
        temporary file and leaves the target as it was. A second commit,
        also after a failed one, raises ``RuntimeError``."""
        return self._native.commit()

    def ledger_merge(self, ledger_json=None, *, source: str = "ledger") -> str:
        """The ledger document (M8, ``snake_case``) with this result's entry
        merged into ``ledger_json`` (the current ledger's text; None or
        white space is an empty ledger), for the host to write back through
        :class:`AtomicOutput` after the commit (M8.3). ``source`` names the
        ledger in messages. ``RuntimeError``: a check (its would-be entry is
        in the report only) and a ``migrated`` result before a successful
        :meth:`commit`."""
        if not isinstance(source, str):
            raise TypeError(f"source must be a str, not {type(source).__name__}")
        engine = self._engine
        return self._native.ledger_merge(
            _ledger_text(engine, ledger_json, "ledger_json"),
            _migrate_text(engine, source, "source"),
        )

    def close(self) -> None:
        """Delete an uncommitted output now (idempotent)."""
        self._native.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
        return False


class AtomicOutput:
    """A file written beside ``target`` and renamed into place
    (contracts/migrate.md M13.1 ``AtomicOutput``): for a report, a ledger or
    an output the host compresses. Symbolic links in ``target`` are
    resolved; the temporary file ``.NAME.fhmigrate-XXXXXX`` is created with
    exclusive create and the target's permission bits. A target that exists
    and is not a regular file is ``bad-options``
    (:class:`MigrateUsageError`); a temporary file that cannot be created
    is an ``OSError``. :meth:`commit` renames it; leaving a ``with`` block,
    or :meth:`close`, without a commit deletes it. A write or a commit
    after a commit (also a failed one) or after :meth:`close` raises
    ``RuntimeError``, as does a :meth:`close` from another thread during a
    write (that write's file is deleted). After a write that failed
    (``OSError``: a full disk) the file is incomplete: another write or a
    commit raises :class:`StateError` and the target is kept. ``engine``
    gives an error document
    its provenance; by default that of ``Engine()``, a ``family-1`` engine
    with the default limits."""

    def __init__(self, target, *, engine=None):
        engine = engine if engine is not None else _default_engine()
        self._native = engine._native.atomic_output(
            _migrate_path(engine, target, "target")
        )

    def write(self, data) -> int:
        """Append ``data`` (``bytes`` or another C-contiguous buffer);
        returns its length. Another type is ``TypeError`` and the file is
        kept as it was."""
        return self._native.write(_buffer(data, "data"))

    def commit(self) -> None:
        """Flush and sync the file, rename it over the target and sync the
        directory (Unix). A failure deletes the temporary file and leaves
        the target as it was."""
        self._native.commit()

    def close(self) -> None:
        """Delete the temporary file of an uncommitted output (idempotent).
        During another thread's write it wins: that write deletes the file
        and raises ``RuntimeError``. A :meth:`commit` already running in
        another thread is not cancelled: it completes (or fails) as if
        ``close()`` had come after it."""
        self._native.close()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()
        return False
