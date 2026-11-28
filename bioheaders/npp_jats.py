# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""JATS verified-metadata projection for the adopted NPP/Janeway slice (PR-B).

This module renders the one artifact the accepted crosswalk commits the tool to
generate: the deterministic JATS table fragment for a verified FHR record, with
its taxonomic keyword group, data-creation date, related-object and conditional
supplementary-material links. It is PR-B of FAIR-bioHeaders-Tools#169 against
the maintainer-accepted mapping slice (specification #249, profile_version
``0.1.0-draft.2``, ``official: false``).

What this is NOT, in the adopted slice's own words:

* it is not a registered or deployed exporter - projections are offline
  artifacts; publication, deposit and DOI registration stay repository and
  publisher actions, and the Janeway plugin NEVER registers dataset DOIs
  (maintainer decision 2026-11-26);
* a successful projection is not JATS-schema validation and not production
  publisher compatibility - Q3b remains open, and the fragment root comment
  records tbd(Q3b) exactly as the accepted harness does;
* projection outcome stays a SEPARATE layer from integrity, schema and
  parent-link results (acceptance criterion 2); a table never certifies
  biology, and manuscript authors, dataset creators, assembly authors and
  metadata preparers keep distinct subjects - this module copies values only
  where the accepted table says so, and the identity-conflict guards below
  block rather than guess.

Parity rule (#292, 2026-11-21): the verified-metadata table is
surface-independent - journal-article and repository-preprint contexts over the
same record and digest MUST render byte-identically, so generated and uploaded
files stay indistinguishable downstream. The golden test in
``tests/npp_jats_test.py`` pins this against the accepted fixture bytes.

Behaviour mirrors the specification's reference harness ``scripts/
npp_projection.py`` at the accepted commit; the vendored profile and fixture
bytes are drift-guarded against ``bioheaders/npp_profile/provenance.json``.
"""

import hashlib
import json
import re
import tempfile
from importlib.resources import files
from pathlib import Path
from xml.sax.saxutils import escape as xml_escape

import yaml


def escape(value):
    """Preserve carriage returns that XML otherwise normalizes to line feeds."""
    return xml_escape(value).replace("\r", "&#13;")


def escape_attr(value):
    """Attribute-context escaping: the harness's `escape` plus the quote.

    Text nodes stay byte-identical to the accepted golden (bare `"` is legal
    XML text); inside quoted attributes a bare quote would break well-formedness,
    so producers must escape it. Superset of the harness behaviour: outputs are
    identical whenever the value contains no quotes.
    """
    return (
        xml_escape(str(value), entities={'"': "&quot;"})
        .replace("\t", "&#9;")
        .replace("\n", "&#10;")
        .replace("\r", "&#13;")
    )


UNIT_LABELS = (
    {  # units asserted by the contract itself (FORMAT.md vitalStats definitions)
        "totalBasePairs": "bp",
        "N50": "bp",
        "N90": "bp",
        "scaffoldN50": "bp",
        "scaffoldN90": "bp",
        "gcContent": "% of A+C+G+T+U",
    }
)
LINK_OK = re.compile(r"^(https|ftp)://[^\s<>\"'`]+$")  # R14 approximation (documented)

_PROFILE_DIR = "npp_profile"


class ProfileDriftError(RuntimeError):
    """A vendored profile or fixture byte differs from the accepted commit."""


def _resource(name):
    return files("bioheaders").joinpath(_PROFILE_DIR, name)


def _read_resource(name, *, binary=False):
    """Read a vendored profile resource; a missing one is a structured drift."""
    try:
        handle = _resource(name)
        return handle.read_bytes() if binary else handle.read_text(encoding="utf-8")
    except (FileNotFoundError, OSError) as error:
        raise ProfileDriftError(
            f"vendored profile resource {name!r} is unreadable ({error}); the accepted "
            "slice's inputs are incomplete and projection is refused"
        ) from error


def load_profile(check_fixtures=False):
    """Return (profile_dict, entry_paths) from the drift-guarded vendored crosswalk."""
    prov = json.loads(_read_resource("provenance.json"))
    raw = _read_resource("npp-fhr-publication.yml", binary=True)
    import hashlib

    expected = prov["files"]["bioheaders/npp_profile/npp-fhr-publication.yml"]["sha256"]
    actual = hashlib.sha256(raw).hexdigest()
    if actual != expected:
        raise ProfileDriftError(
            f"vendored crosswalk differs from the accepted commit {prov['commit'][:9]}: "
            f"expected {expected}, got {actual}"
        )
    profile = yaml.safe_load(raw.decode("utf-8"))
    if (
        profile.get("profile_version") != prov["profile_version"]
        or profile.get("official") is not False
        or profile.get("status") != "adopted"
    ):
        raise ProfileDriftError(
            "vendored crosswalk status fields disagree with the recorded acceptance "
            f"(version {prov['profile_version']}, official false, status adopted)"
        )
    paths = {entry["path"] for entry in profile.get("entries", [])}
    return profile, paths


def check_fixture_bytes(rel_path):
    """Drift guard for vendored test fixtures: rel_path under tests/data/npp."""
    import hashlib

    prov = json.loads(_read_resource("provenance.json"))
    key = "tests/data/npp/" + rel_path
    entry = prov["files"].get(key)
    if entry is None:
        raise ProfileDriftError(
            f"fixture {rel_path} is not in the accepted provenance set"
        )
    data = Path("tests/data/npp") / rel_path
    if (
        not data.is_file()
    ):  # tests run from the repo root; fall back to package-external copy
        data = Path(__file__).resolve().parents[2] / "tests/data/npp" / rel_path
    actual = hashlib.sha256(data.read_bytes()).hexdigest()
    if actual != entry["sha256"]:
        raise ProfileDriftError(
            f"vendored fixture {rel_path} drifted from the accepted commit: "
            f"expected {entry['sha256']}, got {actual}"
        )
    return data


def flatten(value, prefix=""):
    """Leaves as (crosswalk-path-without-indices, display path, value).

    Ported byte-behaviour from the accepted harness so display paths and
    traversal ORDER match the golden vectors exactly: order is input
    traversal, which keeps nested objects grouped (per-contributor rows
    adjacent). It is NOT a flat contract-order sort - one was implemented,
    tested against the golden, and reverted because it re-groups nested
    contributors. The golden test is the order contract.
    """
    out = []
    if isinstance(value, dict):
        for key, sub in value.items():
            out.extend(flatten(sub, f"{prefix}.{key}" if prefix else key))
    elif isinstance(value, list):
        for index, sub in enumerate(value):
            out.extend(flatten(sub, f"{prefix}[{index}]"))
    else:
        base = re.sub(r"\[\d+\]", "[]", prefix)
        out.append((base, prefix, "" if value is None else str(value)))
    return out


def link_ok(value):
    return bool(LINK_OK.fullmatch(value or ""))


def _doi_key(value):
    """Compare DOI identity across existing resolver, prefix and case spellings.

    This is comparison only; supplied identifiers are never rewritten in output.
    Resolver parsing reuses the adopted assembly-export identity guard.
    """
    from .dcmi import _doi

    if not isinstance(value, str):
        return None
    value = value.strip()
    resolved = _doi(value)
    if resolved:
        return resolved
    bare = value[4:] if value.lower().startswith("doi:") else value
    return bare.casefold() if re.fullmatch(r"10\.[0-9]+/\S+", bare) else None


def _same_doi(left, right):
    # The context contract admits some spellings the recognizer cannot parse.
    # Preserve the original exact-identity check for those; two unknown keys
    # must neither bypass an exact collision nor turn distinct strings equal.
    if isinstance(left, str) and left == right:
        return True
    key = _doi_key(left)
    return key is not None and key == _doi_key(right)


def default_binding_note(profile, source):
    return (
        "profile=" + profile["profile_version"] + "; source-schema="
        f"{source['schema']}; schemaVersion={source['schemaVersion']}; "
        "emitter=bioheaders.npp_jats (prototype offline projection; not a registered "
        "or deployed exporter; JATS-schema and Q3b production-toolchain validation "
        "remain separate gates)"
    )


def build_fragment(
    source,
    source_digest,
    table_id="fh-metadata",
    binding_note=None,
    binding_comment=None,
    profile=None,
):
    """Render the deterministic JATS table fragment for one FHR record.

    ``source_digest`` is the SHA-512/256 of the associated file as verified by
    the caller (never recomputed or guessed here). Rows follow input traversal
    order (nested objects stay grouped; the accepted golden pins the exact
    order); values are XML-escaped; every leaf must exist in the accepted
    crosswalk entry set or the render refuses (the mapping, not this code, is
    the row set's source of truth; structured targets, captions and unit
    labels are implemented FROM the reviewed table's decisions - this code is
    the reviewed implementation, not a data-driven renderer of the YAML
    columns).
    """
    if profile is None:
        profile, entry_paths = load_profile()
    else:
        entry_paths = {entry["path"] for entry in profile.get("entries", [])}
    # Scope gate: the accepted slice pins FHR schemaVersion 2.1 records
    # (source_schema / source_schema_version in the vendored crosswalk). A valid
    # record OUTSIDE the pinned scope (e.g. FHR 2.0) must not project under a
    # 2.1 mapping - refuse explicitly rather than render an unreviewed row set.
    from . import selection

    wanted_version = str(profile.get("source_schema_version", "2.1"))
    got_version = str(source.get("schemaVersion", ""))
    got_type = selection.header_type(source.get("schema") or "")
    if got_type != "FHR" or got_version != wanted_version:
        raise ValueError(
            f"projection refused: the accepted slice covers FHR schemaVersion "
            f"{wanted_version} records only; this record is {got_type or '(unknown)'} "
            f"{got_version or '(no version)'}"
        )
    if binding_comment is None:
        note = binding_note or default_binding_note(profile, source)
        binding_comment = (
            f"<!-- binding: {note}; associated-file-sha512-256={source_digest} -->"
        )
    lines = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        binding_comment,
        "<!-- jats-fragment: single synthetic root so the file parses as XML; the real "
        "adapter inserts these elements into a pinned JATS 1.4 flow, toolchain slots "
        "tbd(Q3b) -->",
        '<jats-fragment xmlns:xlink="http://www.w3.org/1999/xlink">',
        f'<table-wrap id="{escape_attr(table_id)}" specific-use="fa-bioheaders">',
        "<label>FAIR-bioHeaders metadata (FHR)</label>",
        "<caption><title>Verified FAIR-bioHeaders header of the associated data file</title></caption>",
        "<table><thead><tr><th>Field</th><th>Value</th></tr></thead><tbody>",
    ]
    # rows follow INPUT traversal order: nested objects keep their grouping
    # (contributor name+uri stay adjacent per contributor). A flat sort by the
    # crosswalk's path list was tried and rejected - it re-interleaves those
    # groups away from the accepted golden. Order is pinned by golden test.
    for base, display, value in flatten(source):
        if base not in entry_paths:
            raise ValueError(
                f"projection refused: {display} (path {base}) is not in the accepted "
                "mapping slice; this module renders no value the table did not review"
            )
        unit = UNIT_LABELS.get(display.rsplit(".", 1)[-1])
        shown = f"{escape(value)} ({unit})" if unit and value else escape(value)
        lines.append(f"<tr><th>{escape(display)}</th><td>{shown}</td></tr>")
    lines += ["</tbody></table>", "</table-wrap>"]
    taxon = source["taxon"]
    lines.append('<kwd-group kwd-group-type="taxonomic-classification">')
    if "name" in taxon:
        lines.append(f"<kwd>{escape(taxon['name'])}</kwd>")
    if link_ok(taxon.get("uri", "")):
        lines.append(f'<kwd specific-use="uri">{escape_attr(taxon["uri"])}</kwd>')
    lines.append("</kwd-group>")
    year, month, day = (source["dateCreated"].split("-") + ["", ""])[:3]
    lines.append(
        f'<date date-type="data-creation"><year>{year}</year>'
        + (f"<month>{int(month):02d}</month>" if month else "")
        + (f"<day>{int(day):02d}</day>" if day else "")
        + "</date>"
    )
    accession = source.get("accessionID") or {}
    url = accession.get("url", "")
    accession_link = (
        f'<ext-link ext-link-type="uri" xlink:href="{escape_attr(url)}">'
        f"{escape(url)}</ext-link>"
        if link_ok(url)
        else ""
    )
    lines.append(
        f'<related-object object-type="dataset" document-id="{escape_attr(accession.get("name", source["genome"]))}"'
        f' content-type="genome-assembly">{accession_link}'
        f" {escape(source['genome'])} version {escape(str(source['version']))}</related-object>"
    )
    if source.get("funding"):
        lines.append(
            f"<funding-group><funding-statement>{escape(source['funding'])}</funding-statement></funding-group>"
        )
    links = []
    for key in ("documentation", "relatedLink", "assemblyProtocol"):
        value = source.get(key)
        for candidate in ([value] if isinstance(value, str) else (value or [])):
            if link_ok(candidate):
                links.append(candidate)
    for item in source.get("assemblySoftware", []):
        if isinstance(item, dict) and link_ok(item.get("uri", "")):
            links.append(item["uri"])
    for index, link in enumerate(links, 1):
        lines.append(
            f'<supplementary-material id="fh-link-{index}">'
            f'<ext-link ext-link-type="uri" xlink:href="{escape_attr(link)}">{escape(link)}</ext-link>'
            "</supplementary-material>"
        )
    lines.append("</jats-fragment>")
    import xml.etree.ElementTree as ET

    fragment = "\n".join(lines) + "\n"
    try:
        ET.fromstring(fragment)
    except ET.ParseError as error:
        raise ValueError(
            f"projection fragment is not well-formed XML: {error}"
        ) from error
    return fragment


def context_issues(context):
    """Validate a publication context against the vendored context contract.

    Built through the sanctioned ``schema_validator.draft_validator`` - stock
    ``Draft202012Validator``/``FormatChecker`` references outside the allowlisted
    modules are rejected by ``tests/schema_validator_routing_test.py``, and that
    routing guard is exactly the discipline this slice inherits (one corrected
    dialect, everywhere).
    """
    import hashlib

    from . import schema_validator

    raw = _resource("npp-fhr-publication.context.schema.json").read_bytes()
    prov = json.loads(_read_resource("provenance.json"))
    key = "bioheaders/npp_profile/npp-fhr-publication.context.schema.json"
    expected = prov["files"][key]["sha256"]
    actual = hashlib.sha256(raw).hexdigest()
    if actual != expected:
        return [
            f"PROFILE_DRIFT: context schema differs from accepted commit {prov['commit']}: "
            f"expected {expected}, got {actual}"
        ]
    schema = json.loads(raw)
    validator = schema_validator.draft_validator(schema)
    return [
        f"CONTEXT_SCHEMA: {e.json_path}: {e.message}"
        for e in validator.iter_errors(context)
    ]


def semantic_issues(source, context, source_digest, declared_digest=None):
    """Identity and provenance guards ported from the accepted harness.

    Values are NEVER moved between subjects to silence a guard: a conflict
    blocks the projection and is reported verbatim.
    """
    issues = []
    deposit = context.get("deposit", {})
    article_doi = context.get("article", {}).get("doi")
    if "agency" not in deposit:
        issues.append(
            "AGENCY_UNPINNED: no agency route in context; a DOI projection cannot be claimed"
        )
    dataset = deposit.get("datasetRecord") or {}
    if _same_doi(dataset.get("doi"), article_doi):
        issues.append(
            "IDENTITY_MIXUP: dataset record DOI equals the article DOI; identities must stay distinct"
        )
    for ident in source.get("identifier") or []:
        if _same_doi(ident, article_doi):
            issues.append(
                "IDENTITY_MIXUP: article/preprint DOI appears in FHR resource identifier[]; "
                "identities must stay distinct"
            )
    if (
        deposit.get("surface") == "journal-article"
        and source.get("scholarlyArticle")
        and article_doi
        and not _same_doi(source["scholarlyArticle"], article_doi)
    ):
        issues.append(
            f"ARTICLE_DOI_CONFLICT: FHR scholarlyArticle ({source['scholarlyArticle']}) "
            f"disagrees with context article.doi ({article_doi})"
        )
    if declared_digest is not None and declared_digest != source_digest:
        issues.append(
            f"CHECKSUM_MISMATCH: header states {declared_digest}, verified bytes hash to {source_digest}"
        )
    return issues


def project(
    source,
    context,
    source_digest,
    declared_digest=None,
    table_id="fh-metadata",
    binding_note=None,
    binding_comment=None,
):
    """Return (fragment_or_None, issues). Non-empty issues block projection."""
    try:
        issues = context_issues(context)
        if issues:
            return None, issues
        issues = semantic_issues(source, context, source_digest, declared_digest)
        if issues:
            return None, issues
    except (ValueError, ProfileDriftError, OSError) as error:
        return None, [f"PROJECTION_REFUSED: {error}"]
    try:
        fragment = build_fragment(
            source,
            source_digest,
            table_id=table_id,
            binding_note=binding_note,
            binding_comment=binding_comment,
        )
    except (ValueError, ProfileDriftError, OSError) as error:
        return None, [f"PROJECTION_REFUSED: {error}"]
    return fragment, []


def project_file(
    path,
    context,
    source_digest,
    table_id="fh-metadata",
    binding_note=None,
    binding_comment=None,
    expected_physical_sha256=None,
    expected_physical_bytes=None,
):
    """Parse one FHR-family FASTA/GFA header, then project with identity guards.

    The header is read through the same magic-aware scanner the verifiers use;
    ``source_digest`` must come from the CALLER's verified report - this helper
    never invents one - and the header's declared checksum is submitted as a
    guard, not as the digest.
    """
    # function-level imports: keep the package import graph acyclic (see
    # npp_report.build_report for the same convention)
    from . import fhr as fhr_factory
    from . import read_chunks
    from .cli import SequenceScan, file_format, open_input

    target = Path(path)
    kind = file_format(str(target))
    # Bind the physical digest and logical scan to ONE captured stream, rather
    # than hashing a path and then reopening potentially different bytes. Disk
    # spooling keeps memory bounded for large/compressed assemblies.
    try:
        with tempfile.TemporaryDirectory(prefix="bioheaders-npp-") as directory:
            snapshot = Path(directory) / "input"
            physical = hashlib.sha256()
            size = 0
            with target.open("rb") as original, snapshot.open("wb") as saved:
                for chunk in read_chunks(original):
                    physical.update(chunk)
                    size += len(chunk)
                    saved.write(chunk)
            if (
                expected_physical_sha256 is not None
                and physical.hexdigest() != expected_physical_sha256
            ) or (
                expected_physical_bytes is not None and size != expected_physical_bytes
            ):
                return None, [
                    "INPUT_REVISION_MISMATCH: projection input differs from the "
                    "physical revision bound by the verification report"
                ]
            with open_input(str(snapshot)) as stream:
                scan = SequenceScan(read_chunks(stream), kind)
            actual = scan.checksum()
            if actual != source_digest:
                return None, [
                    "CHECKSUM_MISMATCH: projection input recomputes to "
                    f"{actual}, verification report bound {source_digest}"
                ]
            data = fhr_factory()
            data._input_header_lines(scan.header, scan.prefix)
    except (OSError, ValueError) as error:
        return None, [f"INPUT_UNREADABLE: {type(error).__name__}: {error}"]
    declared = data.__dict__.get("checksum")
    return project(
        dict(data.__dict__),
        context,
        source_digest,
        declared_digest=declared,
        table_id=table_id,
        binding_note=binding_note,
        binding_comment=binding_comment,
    )
