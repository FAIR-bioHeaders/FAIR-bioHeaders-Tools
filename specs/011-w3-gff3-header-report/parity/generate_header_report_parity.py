"""Generate the GFF3 header-report parity manifest from the Python reference.

Not run in CI. Run once against a Tools-Python checkout (the reference), this
Tools checkout, the two pinned specification corpora and a gff3-validator
checkout, then commit the JSON it writes. The Rust lane
(`crates/fair-bioheaders-tools/tests/header_report_parity.rs`) reads only the
manifest and the corpus bytes it digests.

usage: python -I generate_header_report_parity.py REFERENCE_CHECKOUT \
           TOOLS_CHECKOUT SPEC_34BBE21A SPEC_V060 GFF3_VALIDATOR OUTPUT_JSON

Each entry is one reference `bioheaders.gff3.header_report(path, genome)` call
(Tools-Python inventory row 19; gff3-validator's `headers` extra calls exactly
this): the whole result dict, or the exception the call raises (type and
`str`). The target is copied to `input.gff3` in a scratch directory and the
genome to its label there, so every path in a message is the label the engine
is given.

Inputs:

* every `.gff3`/`.gff` file (and gzip form) of the two corpora and of this
  repository's tests/ and examples/ (the toolkit's data: byte-identical to
  Tools-Python's), and every FASTA or GFA file there in which the reference,
  reading it as GFF3, finds a header or fails placement;
* every GFF3 file of gff3-validator (its conformance suite, fixtures and the
  HDR tests' inputs), embedded in the manifest as base64 because CI has no
  gff3-validator checkout;
* deterministic mutations of FHGFF3 headers (schema errors in number and
  depth, genome-link errors, R4, unsupported versions, header families,
  YAML, UTF-8, placement, checksum lines, directives, compression), embedded;
* genome pairings: every target whose genome link the reference accepts
  with two core genomes, and up to three such targets per distinct genome
  link (annotates checksums, genomeReference) with every genome of a fixed
  set (matching and stale FHR genomes, plain and gzip FASTA, an FHP genome,
  SeqCol-recording FHR genomes whose ID or accession matches or not,
  accessionID shapes, unsupported names, unreadable framing, gzip and YAML).
"""

import argparse
import base64
import contextlib
import gzip
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser()
for name in (
    "reference",
    "tools",
    "spec_34bbe21a",
    "spec_v060",
    "gff3_validator",
    "output",
):
    parser.add_argument(name)
options = parser.parse_args()
sys.path.insert(0, options.reference)
os.environ.pop("BIOHEADERS_ENGINE", None)

import yaml  # noqa: E402

from bioheaders import cli, fhr  # noqa: E402
from bioheaders.gff3 import header_report  # noqa: E402

ROOTS = {
    "{REPO}": Path(options.tools),
    "{CORP}/spec-34bbe21a": Path(options.spec_34bbe21a),
    "{CORP}/spec-v060": Path(options.spec_v060),
}
GFF3V = Path(options.gff3_validator)
TARGET = "input.gff3"
# A canonical-looking checksum to stamp over (FORMAT.md R4 and R5 refuse
# anything else on the checksum line, so a placeholder must look like one).
PLACEHOLDER = "A" * 43 + "="
NAMES = (".gff3", ".gff", ".fa", ".fasta", ".fna", ".gfa")


def sha256(data):
    return hashlib.sha256(data).hexdigest()


def git_head(path):
    return subprocess.run(
        ["git", "-C", str(path), "rev-parse", "HEAD"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()


def relative(path):
    path = Path(path).resolve()
    for token, root in ROOTS.items():
        try:
            return f"{token}/{path.relative_to(root.resolve()).as_posix()}"
        except ValueError:
            continue
    raise ValueError(path)


def run(target, genome=None):
    """The reference's result for ``target`` bytes and an optional
    ``(label, bytes)`` genome."""
    with tempfile.TemporaryDirectory() as scratch:
        Path(scratch, TARGET).write_bytes(target)
        label = None
        if genome is not None:
            label, data = genome
            Path(scratch, label).parent.mkdir(parents=True, exist_ok=True)
            Path(scratch, label).write_bytes(data)
        cwd = os.getcwd()
        os.chdir(scratch)
        try:
            with contextlib.redirect_stderr(io.StringIO()):
                report = header_report(TARGET, label)
        except Exception as error:  # noqa: BLE001 - the reference's error is the datum
            return {"raises": {"type": type(error).__name__, "message": str(error)}}
        finally:
            os.chdir(cwd)
    return {"report": report}


def stem(path):
    name = path.name.lower()
    for suffix in (".gz", ".bgz"):
        if name.endswith(suffix):
            name = name[: -len(suffix)]
    return name


# ---------------------------------------------------------------- inputs


def corpus_files():
    roots = [
        Path(options.spec_34bbe21a),
        Path(options.spec_v060),
        Path(options.tools) / "tests",
        Path(options.tools) / "examples",
    ]
    seen = set()
    for root in roots:
        for path in sorted(root.rglob("*")):
            if ".git" in path.parts or not path.is_file():
                continue
            if not stem(path).endswith(NAMES):
                continue
            data = path.read_bytes()
            if len(data) > 1 << 20 or sha256(data) in seen:
                continue
            seen.add(sha256(data))
            yield relative(path), data


def validator_files():
    seen = set()
    for path in sorted(GFF3V.rglob("*")):
        if ".git" in path.parts or not path.is_file():
            continue
        if not stem(path).endswith((".gff3", ".gff")):
            continue
        data = path.read_bytes()
        if len(data) > 1 << 20 or sha256(data) in seen:
            continue
        seen.add(sha256(data))
        yield f"gff3-validator/{path.relative_to(GFF3V).as_posix()}", data


def gff3v_case(name):
    manifest = json.loads((GFF3V / "conformance/manifest.json").read_text())
    case = next(c for c in manifest["cases"] if c["id"] == name)
    return (GFF3V / "conformance" / case["file"]).read_bytes()


def split(data):
    """(lead lines before the header, header lines, rest) of a GFF3 file."""
    lines = data.splitlines(keepends=True)
    first = next(i for i, line in enumerate(lines) if line.startswith(b"#~"))
    end = first
    while end < len(lines) and lines[end].startswith(b"#~"):
        end += 1
    return lines[:first], lines[first:end], lines[end:]


def header_dict(header):
    text = "\n".join(line[2:].decode().rstrip("\r\n") for line in header)
    return yaml.safe_load(text)


def render(metadata):
    """Header lines for ``metadata`` as the reference writes them."""
    data = fhr()
    data.__dict__.update(metadata)
    return data.output_gff3().encode()


def stamp(data):
    """Restamp the scalar checksum line so the checksum layer passes when
    the header is otherwise readable (left as it is when it cannot be)."""
    try:
        scan = cli.SequenceScan(cli.read_chunks(io.BytesIO(data)), "gff3")
        computed = scan.checksum()
    except Exception:  # noqa: BLE001
        return data
    line = scan.checksum_line
    value = line[2:].split(b":", 1)[1].strip()
    return data.replace(line, line.replace(value, computed.encode()), 1)


def build(lead, metadata, rest, checksum=True):
    """A GFF3 file from lead lines, a metadata dict and the rest."""
    metadata = dict(metadata)
    if checksum:
        metadata.setdefault("checksum", PLACEHOLDER)
    return stamp(b"".join(lead) + render(metadata) + b"".join(rest))


def mutations():
    """Deterministic header mutations of FHGFF3 files, as (name, bytes)."""
    valid = gff3v_case("fhgff3-header-valid")
    lead, header, rest = split(valid)
    meta = header_dict(header)
    out = []

    def add(name, data):
        out.append((f"mutation/{name}", data))

    def edit(name, change, checksum=True, base=None):
        record = json.loads(json.dumps(base if base is not None else meta))
        change(record)
        add(name, build(lead, record, rest, checksum))

    add("restamped-valid", build(lead, meta, rest))
    # Genome links (G2, D-03).
    edit("no-link", lambda m: m.pop("derivedFrom"))
    edit(
        "two-annotates",
        lambda m: m["derivedFrom"].append(dict(m["derivedFrom"][0])),
    )
    edit(
        "annotates-fhp",
        lambda m: m["derivedFrom"][0].__setitem__("headerType", "FHP"),
    )
    edit(
        "annotates-fhp-and-missing-required",
        lambda m: (
            m["derivedFrom"][0].__setitem__("headerType", "FHP"),
            m.pop("annotation"),
        ),
    )
    reference = {
        "accession": "GCF_000001405.40",
        "seqcol_id": "aVzHaGFlUDUNF2IEmNdzS_A8lCY0LFeE",
    }
    edit(
        "reference-only",
        lambda m: (m.pop("derivedFrom"), m.update(genomeReference=reference)),
    )
    edit("both-links", lambda m: m.update(genomeReference=reference))
    edit(
        "reference-missing-seqcol",
        lambda m: (
            m.pop("derivedFrom"),
            m.update(genomeReference={"accession": "GCF_1"}),
        ),
    )
    edit(
        "reference-not-object",
        lambda m: (m.pop("derivedFrom"), m.update(genomeReference="GCF_1")),
    )
    edit(
        "reference-not-object-with-annotates",
        lambda m: m.update(genomeReference="GCF_1"),
    )
    edit(
        "derivedfrom-not-list",
        lambda m: m.update(derivedFrom={"headerType": "FHR"}),
    )
    edit(
        "derivedfrom-item-not-object",
        lambda m: m["derivedFrom"].append("x"),
    )
    edit(
        "annotates-without-checksum",
        lambda m: m["derivedFrom"][0].pop("checksum"),
    )
    edit(
        "annotates-null-checksum-then-real",
        lambda m: m["derivedFrom"].insert(
            0, {"headerType": "FHR", "relationship": "annotates"}
        ),
    )
    edit(
        "non-annotates-parent",
        lambda m: m["derivedFrom"].append(
            {
                "headerType": "FHP",
                "checksum": "6UjQVCrNR/WgS34wN5FAEPIe/SbF5MCkR+vNFOFp1D4=",
                "relationship": "translates",
            }
        ),
    )
    # R4: a non-canonical standard checksum.
    edit(
        "r4-noncanonical-parent",
        lambda m: m["derivedFrom"][0].__setitem__(
            "checksum", "6UjQVCrNR/WgS34wN5FAEPIe/SbF5MCkR+vNFOFp1D5="
        ),
    )
    edit(
        "r4-noncanonical-parent-and-no-annotation",
        lambda m: (
            m["derivedFrom"][0].__setitem__(
                "checksum", "6UjQVCrNR/WgS34wN5FAEPIe/SbF5MCkR+vNFOFp1D5="
            ),
            m.pop("annotation"),
        ),
    )
    # Schema errors, one and many, shallow and deep.
    edit("missing-annotation", lambda m: m.pop("annotation"))
    edit(
        "missing-several",
        lambda m: [m.pop(k) for k in ("annotation", "taxon", "version")],
    )
    edit("version-number", lambda m: m.update(version=1.1))
    edit("version-int", lambda m: m.update(version=2))
    edit("version-bool", lambda m: m.update(version=True))
    edit("date-bad", lambda m: m.update(dateCreated="2026-13-45"))
    edit("date-number", lambda m: m.update(dateCreated=20261013))
    edit("taxon-uri-bad", lambda m: m["taxon"].update(uri="not a uri"))
    edit("taxon-not-object", lambda m: m.update(taxon="Homo sapiens"))
    edit("author-empty", lambda m: m.update(metadataAuthor=[]))
    edit("author-not-list", lambda m: m.update(metadataAuthor="me"))
    edit("author-item-missing-name", lambda m: m.update(metadataAuthor=[{}]))
    edit("unknown-field", lambda m: m.update(colour="blue"))
    edit("extension-old-version", lambda m: m.update({"x-lab": "a"}))
    edit(
        "extension-new-version",
        lambda m: m.update({"x-lab": "a", "schemaVersion": "1.1"}),
    )
    edit(
        "extension-bad-key-new-version",
        lambda m: m.update({"x-": "a", "schemaVersion": "1.1"}),
    )
    edit("schemaversion-number", lambda m: m.update(schemaVersion=1.0))
    edit("schemaversion-unknown", lambda m: m.update(schemaVersion="9.9"))
    edit(
        "seven-errors",
        lambda m: m.update(
            version=3,
            dateCreated="x",
            annotation=4,
            taxon={"name": 5, "uri": "y"},
            metadataAuthor=[{"name": 6}],
            colour="z",
        ),
    )
    edit(
        "many-errors-no-link",
        lambda m: (
            m.pop("derivedFrom"),
            m.update(version=3, dateCreated="x", annotation=None, extra=1),
        ),
    )
    edit(
        "nested-derived-errors",
        lambda m: m.update(
            derivedFrom=[
                {"headerType": "FHR", "checksum": 7, "relationship": "annotates"},
                {"headerType": "XYZ", "relationship": 8},
            ]
        ),
    )
    # Header families and selection (V4/V5).
    edit(
        "unsupported-version",
        lambda m: m.update(schema="https://w3id.org/fair-bioheaders/fhgff3/v0.0.0"),
    )
    edit(
        "unsupported-version-fhr",
        lambda m: m.update(schema="https://w3id.org/fair-bioheaders/fhr/v0.0.0"),
    )
    edit("schema-missing", lambda m: m.pop("schema"))
    edit("schema-number", lambda m: m.update(schema=4))
    edit(
        "schema-unknown-url",
        lambda m: m.update(schema="https://example.org/schema.json"),
    )
    edit(
        "schema-legacy-fhr-json",
        lambda m: m.update(schema="https://example.org/fhr.json"),
    )
    edit(
        "fhr-schema",
        lambda m: m.update(schema="https://w3id.org/fair-bioheaders/fhr/v0.4.0"),
    )
    edit(
        "fhp-schema",
        lambda m: m.update(schema="https://w3id.org/fair-bioheaders/fhp/v0.4.0"),
    )
    edit(
        "fht-schema",
        lambda m: m.update(schema="https://w3id.org/fair-bioheaders/fht/v0.6.0"),
    )
    for release in ("v0.5.0", "v0.6.0"):
        edit(
            f"release-{release}",
            lambda m, r=release: m.update(
                schema=f"https://w3id.org/fair-bioheaders/fhgff3/{r}"
            ),
        )

    # Directive cross-checks (D-07): agree, disagree, absent IDs.
    def directives(name, lines, change=None):
        record = json.loads(json.dumps(meta))
        if change:
            change(record)
        add(
            f"directives-{name}",
            build([lead[0]] + lines + lead[1:], record, rest),
        )

    directives("species-agree", [b"##species https://identifiers.org/taxonomy:9606\n"])
    directives(
        "species-disagree",
        [
            b"##species http://www.ncbi.nlm.nih.gov/Taxonomy/Browser/wwwtax.cgi?id=10090\n"
        ],
    )
    directives("species-no-id", [b"##species Homo sapiens\n"])
    directives(
        "build-agree",
        [
            b"##genome-build NCBI GRCh38\n",
            b"#!genome-build-accession NCBI_Assembly:GCF_000001405.40\n",
        ],
        lambda m: m.update(genomeReference=reference),
    )
    directives(
        "build-disagree",
        [
            b"##genome-build NCBI GRCh37\n",
            b"#!genome-build-accession NCBI_Assembly:GCF_000001405.25\n",
            b"#!genome-build GRCh37.p13\n",
        ],
        lambda m: m.update(genomeReference=reference),
    )
    directives(
        "repeated",
        [
            b"##species https://identifiers.org/taxonomy:10090\n",
            b"##species https://identifiers.org/taxonomy:9606\n",
        ],
    )
    directives(
        "fhr-header-with-directives",
        [b"##species https://identifiers.org/taxonomy:10090\n"],
        lambda m: m.update(schema="https://w3id.org/fair-bioheaders/fhr/v0.4.0"),
    )
    # The v1.0.0 taxon forms (specs/020 T022c): the OBO PURL and ITIS URL in
    # ##species and taxon.uri. Under these FHGFF3 1.x contracts neither is
    # read (the engine and the toolkit read them under FHGFF3 2.0 only), and
    # a trailing `&id=` after the ITIS prefix is an NCBI taxid. Added
    # 2026-12-23. Their reference results were produced from this
    # checkout's `bioheaders` and reproduce exactly with the pinned
    # Tools-Python 3380f95 `header_report` (cross_check is unchanged for
    # FHGFF3 1.x).
    itis = "https://www.itis.gov/servlet/SingleRpt/SingleRpt?search_topic=TSN&search_value="
    species = [
        ("species-obo-http", "http://purl.obolibrary.org/obo/NCBITaxon_9606", None),
        ("species-obo-https", "https://purl.obolibrary.org/obo/NCBITaxon_9606", None),
        (
            "species-obo-mismatch",
            "https://purl.obolibrary.org/obo/NCBITaxon_10090",
            None,
        ),
        ("species-itis", f"{itis}180092", None),
        ("species-itis-9606", f"{itis}9606", None),
        ("species-itis-id-suffix", f"{itis}180092&id=9606", None),
        (
            "taxon-obo-species-ncbi",
            "https://identifiers.org/taxonomy:9606",
            "https://purl.obolibrary.org/obo/NCBITaxon_9606",
        ),
        ("taxon-itis-species-itis", f"{itis}180092", f"{itis}180092"),
        (
            "taxon-itis-species-ncbi",
            "https://identifiers.org/taxonomy:9606",
            f"{itis}180092",
        ),
    ]
    for name, value, uri in species:
        directives(
            name,
            [f"##species {value}\n".encode()],
            (lambda m, uri=uri: m["taxon"].update(uri=uri)) if uri else None,
        )
    # Text-level mutations: YAML, UTF-8, placement, checksum lines.
    good = build(lead, meta, rest)
    glead, gheader, grest = split(good)

    def text(name, data):
        add(name, data)

    def with_header(name, lines, restamp=True):
        data = b"".join(glead) + b"".join(lines) + b"".join(grest)
        text(name, stamp(data) if restamp else data)

    annotation = next(
        i for i, line in enumerate(gheader) if line.startswith(b"#~annotation")
    )
    with_header(
        "yaml-duplicate-key",
        gheader[: annotation + 1]
        + [b"#~annotation: again\n"]
        + gheader[annotation + 1 :],
    )
    with_header(
        "yaml-bad-indent",
        gheader[:annotation]
        + [b"#~   annotation: x\n", b"#~ y: z\n"]
        + gheader[annotation + 1 :],
    )
    with_header(
        "yaml-tab",
        gheader[:annotation] + [b"#~annotation:\tx\n"] + gheader[annotation + 1 :],
    )
    with_header(
        "yaml-unclosed-quote",
        gheader[:annotation] + [b"#~annotation: 'x\n"] + gheader[annotation + 1 :],
    )
    with_header(
        "yaml-mapping-values",
        gheader[:annotation] + [b"#~annotation: a: b\n"] + gheader[annotation + 1 :],
    )
    with_header("yaml-list-root", [b"#~- a\n", b"#~- b\n"])
    with_header("yaml-scalar-root", [b"#~just text\n"])
    with_header("yaml-empty", [b"#~\n"])
    with_header("yaml-comment-only", [b"#~# nothing\n"])
    with_header(
        "yaml-alias-undefined",
        gheader[:annotation] + [b"#~annotation: *nope\n"] + gheader[annotation + 1 :],
    )
    with_header(
        "yaml-nonfinite",
        gheader[:annotation] + [b"#~annotation: .inf\n"] + gheader[annotation + 1 :],
    )
    with_header(
        "yaml-int-key", gheader[:annotation] + [b"#~1: x\n"] + gheader[annotation:]
    )
    with_header(
        "yaml-deep",
        gheader[:annotation]
        + [b"#~annotation: " + b"[" * 200 + b"]" * 200 + b"\n"]
        + gheader[annotation + 1 :],
    )
    with_header(
        "utf8-invalid-start",
        gheader[:annotation] + [b"#~annotation: caf\xff\n"] + gheader[annotation + 1 :],
        False,
    )
    with_header(
        "utf8-invalid-continuation",
        gheader[:annotation]
        + [b"#~annotation: caf\xc3x\n"]
        + gheader[annotation + 1 :],
        False,
    )
    with_header(
        "utf8-truncated",
        gheader[:annotation]
        + [b"#~annotation: caf\xe2\x82\n"]
        + gheader[annotation + 1 :],
        False,
    )
    with_header(
        "utf8-surrogate",
        gheader[:annotation]
        + [b"#~annotation: \xed\xa0\x80\n"]
        + gheader[annotation + 1 :],
        False,
    )
    with_header(
        "u2028",
        gheader[:annotation]
        + ["#~annotation: a b\n".encode()]
        + gheader[annotation + 1 :],
        False,
    )
    with_header(
        "bom-in-header",
        gheader[:annotation]
        + ["#~annotation: ﻿x\n".encode()]
        + gheader[annotation + 1 :],
    )
    checksum_at = next(
        i for i, line in enumerate(gheader) if line.startswith(b"#~checksum")
    )
    with_header("checksum-twice", gheader + [gheader[checksum_at]], False)
    with_header(
        "checksum-missing", gheader[:checksum_at] + gheader[checksum_at + 1 :], False
    )
    with_header(
        "checksum-continued",
        gheader[:checksum_at]
        + [b"#~checksum: >-\n", b"#~  " + gheader[checksum_at].split(b": ")[1]]
        + gheader[checksum_at + 1 :],
        False,
    )
    with_header(
        "checksum-nested-only",
        gheader[:checksum_at]
        + [b"#~extra:\n", b"#~  checksum: abc\n"]
        + gheader[checksum_at + 1 :],
        False,
    )
    with_header(
        "checksum-empty",
        gheader[:checksum_at] + [b"#~checksum: ''\n"] + gheader[checksum_at + 1 :],
        False,
    )
    with_header(
        "checksum-number",
        gheader[:checksum_at] + [b"#~checksum: 12\n"] + gheader[checksum_at + 1 :],
        False,
    )
    with_header(
        "checksum-comment",
        gheader[:checksum_at]
        + [gheader[checksum_at].rstrip(b"\n") + b" # c\n"]
        + gheader[checksum_at + 1 :],
        False,
    )
    text("feature-changed", good.replace(b"\t+\t", b"\t*\t"))
    text("crlf", stamp(good.replace(b"\n", b"\r\n")))
    text("crlf-unstamped", good.replace(b"\n", b"\r\n"))
    text("cr-only", stamp(good.replace(b"\n", b"\r")))
    text("bom", stamp(b"\xef\xbb\xbf" + good))
    text("no-final-newline", stamp(good.rstrip(b"\n")))
    text("header-after-feature", b"".join(glead) + b"".join(grest) + b"".join(gheader))
    text(
        "header-split",
        b"".join(glead)
        + b"".join(gheader[:3])
        + b"##sequence-region chr2 1 5\n"
        + b"".join(gheader[3:])
        + b"".join(grest),
    )
    text("header-before-version", b"".join(gheader) + b"".join(glead) + b"".join(grest))
    text("no-version-line", b"".join(glead[1:]) + b"".join(gheader) + b"".join(grest))
    text("header-only", stamp(b"".join(glead) + b"".join(gheader)))
    text("version-only", b"##gff-version 3\n")
    text("empty", b"")
    text("fasta-section", stamp(good + b"##FASTA\n>chr1\nACGT\n"))
    text(
        "header-after-fasta",
        b"".join(glead)
        + b"".join(grest)
        + b"##FASTA\n>chr1\nACGT\n"
        + b"".join(gheader),
    )
    text(
        "hash-tilde-in-feature",
        stamp(good + b"chr1\t.\tgene\t95\t100\t.\t+\t.\tNote=#~x\n"),
    )
    text("gzip", gzip.compress(good, mtime=0))
    text("gzip-truncated", gzip.compress(good, mtime=0)[:-9])
    text(
        "gzip-bad-crc",
        gzip.compress(good, mtime=0)[:-8]
        + b"\0\0\0\0"
        + gzip.compress(good, mtime=0)[-4:],
    )
    text("gzip-header-only", b"\x1f\x8b")
    text("not-gzip-magic-only", b"\x1f")
    text("binary", bytes(range(256)))
    text("nul-in-feature", stamp(good + b"chr1\t.\tgene\t1\t2\t.\t+\t.\tID=\x00\n"))
    # Review of Tools#264: characters PyYAML's reader refuses, a leading
    # document end, lone surrogates, unindented flow continuations, an empty
    # block key, gzip edge cases and non-string directive comparisons.
    for code in [0x01, 0x08, 0x0B, 0x0C, 0x0E, 0x1F, 0x7F, 0x80, 0x9F, 0xFFFE, 0xFFFF]:
        line = "#~annotation: a" + chr(code) + "b\n"
        with_header(
            f"yaml-control-{code:04x}",
            gheader[:annotation] + [line.encode()] + gheader[annotation + 1 :],
            False,
        )
    with_header(
        "yaml-control-in-comment",
        [b"#~# note \x07\n"] + gheader,
        False,
    )
    for name, first in [
        ("yaml-document-end", b"#~...\n"),
        ("yaml-document-end-space", b"#~... \n"),
        ("yaml-document-end-comment", b"#~... #c\n"),
        ("yaml-document-end-after-comment", b"#~# c\n#~...\n"),
    ]:
        with_header(name, [first] + gheader)
    with_header(
        "yaml-document-end-last",
        gheader + [b"#~...\n"],
    )
    with_header(
        "yaml-lone-surrogate",
        gheader[:annotation]
        + [b'#~annotation: "a\\ud800b"\n']
        + gheader[annotation + 1 :],
    )
    with_header(
        "yaml-flow-unindented",
        gheader[:annotation]
        + [b"#~annotation: [\n", b"#~a\n", b"#~]\n"]
        + gheader[annotation + 1 :],
    )
    with_header("yaml-empty-key", [b"#~: a\n"] + gheader)
    with_header(
        "yaml-empty-key-later",
        gheader[:annotation] + [b"#~: a\n"] + gheader[annotation:],
    )
    with_header(
        "yaml-null-key", gheader[:annotation] + [b"#~~: a\n"] + gheader[annotation:]
    )
    # Review of FAIR-bioHeaders-Tools#280: flow forms YAML 1.2 reads and
    # PyYAML refuses or reads otherwise, key-error order, duplicate keys
    # compared as Python dict keys, Python's integer limit and a header
    # number Python reads as another value.
    for name, lines in [
        ("yaml-flow-long-key", [b"#~x-review: {" + b"a" * 1025 + b": 1}\n"]),
        ("yaml-flow-key-1024", [b"#~x-review: {" + b"a" * 1024 + b": 1}\n"]),
        ("yaml-flow-literal", [b"#~x-review: [1, |.5]\n"]),
        ("yaml-flow-folded-value", [b"#~x-review: {a: >b}\n"]),
        ("yaml-flow-question", [b"#~x-review: [1, 2? ]\n"]),
        ("yaml-flow-question-adjacent", [b"#~x-review: [?x]\n"]),
        ("yaml-flow-empty-key", [b"#~x-review: {: b}\n"]),
        ("yaml-flow-empty-key-sequence", [b"#~x-review: [1, : 2.5]\n"]),
        ("yaml-flow-multiline-key", [b"#~x-review: [1, {a\n", b"#~: b}]\n"]),
        ("yaml-flow-error-before-tag", [b"#~x-review: [15, {a: :!x b}]\n"]),
        ("yaml-block-empty-key-entry", [b"#~x-review:\n", b"#~- : a\n"]),
        ("yaml-block-empty-key-entry-bare", [b"#~x-review:\n", b"#~- :\n"]),
        ("yaml-block-empty-key-nested-entry", [b"#~x-review:\n", b"#~- - : a\n"]),
        (
            "yaml-block-empty-key-explicit-value",
            [b"#~x-review:\n", b"#~  ? a\n", b"#~  : : b\n"],
        ),
        (
            "yaml-block-empty-key-indentless",
            [b"#~x-review: \n", b"#~  k:\n", b"#~  - : a\n"],
        ),
        (
            "yaml-block-explicit-key-paired",
            [b"#~x-review:\n", b"#~  ? a\n", b"#~  : b\n"],
        ),
        ("yaml-nested-key-then-root-key", [b"#~x-review: {1: 2}\n", b"#~1: w\n"]),
        (
            "yaml-duplicate-float-keys",
            [b"#~x-review: {0.99999999999999999999: 1, 1: 2}\n"],
        ),
        ("yaml-duplicate-nan-keys", [b"#~x-review: {.nan: 1, .nan: 2}\n"]),
        (
            "yaml-duplicate-rounded-keys",
            [b"#~x-review: {9007199254740993.0: 1, 9007199254740992.0: 2}\n"],
        ),
        (
            "yaml-distinct-int-float-keys",
            [b"#~x-review: {9007199254740993: 1, 9007199254740992.0: 2}\n"],
        ),
        ("yaml-int-decimal-4301", [b"#~x-review: " + b"9" * 4301 + b"\n"]),
        ("yaml-int-hex-3572", [b"#~x-review: 0x" + b"f" * 3572 + b"\n"]),
        ("yaml-int-hex-3571", [b"#~x-review: 0x" + b"f" * 3571 + b"\n"]),
        (
            "number-complete-single-excess",
            [
                b"#~completeness:\n",
                b"#~  lineageDataset: insecta_odb10\n",
                b"#~  total: 1\n",
                b"#~  completeSingle: 0.99999999999999999999\n",
                b"#~  completeDuplicated: 0\n",
                b"#~  fragmented: 0\n",
                b"#~  missing: 0\n",
            ],
        ),
    ]:
        with_header(name, gheader[:annotation] + lines + gheader[annotation:])
    with_header("yaml-root-list-nested-key", [b"#~- {1: 2}\n"])
    packed = gzip.compress(good, mtime=0)
    text("gzip-trailing-one-byte", packed + b"X")
    text("gzip-trailing-two-bytes", packed + b"XY")
    text("gzip-trailing-magic-byte", packed + b"\x1f")
    text("gzip-padding-then-junk", packed + b"\0\0X")
    text("gzip-three-bytes-bad-method", b"\x1f\x8b\x07")
    text("gzip-four-bytes-bad-method", b"\x1f\x8b\x07\x00")
    text("gzip-bad-flags", b"\x1f\x8b\x08\xe0" + packed[4:])
    corrupt = bytearray(packed)
    corrupt[10] = 0xFF  # invalid deflate block type
    text("gzip-deflate-error", bytes(corrupt))
    two_faults = bytearray(gzip.compress(b"\xef\xbb\xbf" + good, mtime=0))
    two_faults[-8] ^= 0xFF  # a CRC fault after a BOM (a framing fault)
    text("gzip-two-faults", bytes(two_faults))
    for name, value in [("int", 1), ("float", 1.5), ("negative", -1), ("true", True)]:
        edit(f"derivedfrom-{name}", lambda m, v=value: m.update(derivedFrom=v))
    # Where the reference's TypeError starts and stops (review of #267).
    edit("derivedfrom-zero", lambda m: m.update(derivedFrom=0))
    edit("derivedfrom-false", lambda m: m.update(derivedFrom=False))
    edit("derivedfrom-string", lambda m: m.update(derivedFrom="abc"))
    edit(
        "derivedfrom-int-fhr-schema",
        lambda m: m.update(
            derivedFrom=1, schema="https://w3id.org/fair-bioheaders/fhr/v0.4.0"
        ),
    )
    edit(
        "derivedfrom-int-with-accession",
        lambda m: m.update(derivedFrom=1, genomeReference=dict(reference)),
    )
    edit(
        "derivedfrom-int-unsupported",
        lambda m: m.update(
            derivedFrom=1, schema="https://w3id.org/fair-bioheaders/fhgff3/v0.0.0"
        ),
    )
    edit(
        "derivedfrom-int-unsupported-with-accession",
        lambda m: m.update(
            derivedFrom=1,
            genomeReference=dict(reference),
            schema="https://w3id.org/fair-bioheaders/fhgff3/v0.0.0",
        ),
    )
    for name, value in [
        ("int", 40),
        ("false", False),
        ("list", ["GCF_1"]),
        ("object", {"a": 1}),
        ("text", "GCF_000001405.40"),
    ]:
        directives(
            f"accession-{name}",
            [
                b"#!genome-build-accession NCBI_Assembly:GCF_000001405.40\n",
                b"##genome-build NCBI GRCh38\n",
            ],
            lambda m, v=value: m.update(
                genomeReference={
                    **reference,
                    "accession": v,
                    "assemblyName": json.loads(json.dumps(v)),
                }
            ),
        )
    return out


def genomes():
    """The fixed genome set: (label, bytes)."""
    fhr_genome = (GFF3V / "conformance/genomes/genome.fhr.fa").read_bytes()
    plain = (GFF3V / "conformance/genomes/genome.fa").read_bytes()
    plain_gz = (GFF3V / "conformance/genomes/genome.fa.gz").read_bytes()
    out = [
        ("genome.fhr.fa", fhr_genome),
        ("genomes/genome.fhr.fasta", fhr_genome),
        ("genome.fhr.fa.gz", gzip.compress(fhr_genome, mtime=0)),
        ("genome.fa", plain),
        ("genome.fa.gz", plain_gz),
        ("genome.txt", fhr_genome),
        ("genome.gfa", fhr_genome),
        ("genome.json", fhr_genome),
    ]
    stale = fhr_genome.replace(b"ATGCCCCCCCC", b"ATGCCCCCCCA")
    out.append(("stale.fhr.fa", stale))
    head = [
        line for line in fhr_genome.splitlines(keepends=True) if line.startswith(b";~")
    ]
    body = b"".join(
        line
        for line in fhr_genome.splitlines(keepends=True)
        if not line.startswith(b";~")
    )
    meta = yaml.safe_load("\n".join(line[2:].decode().rstrip("\n") for line in head))

    def fasta(record):
        data = fhr()
        data.__dict__.update(record)
        return stamp_fasta(data.output_fasta().encode() + body)

    seqcol = dict(meta, seqcol_id="aVzHaGFlUDUNF2IEmNdzS_A8lCY0LFeE")
    seqcol["checksum"] = PLACEHOLDER
    out.append(("seqcol-match.fhr.fa", fasta(seqcol)))
    out.append(
        (
            "seqcol-accession-match.fhr.fa",
            fasta(dict(seqcol, accessionID={"name": "GCF_000001405.40"})),
        )
    )
    out.append(
        (
            "seqcol-accession-differs.fhr.fa",
            fasta(dict(seqcol, accessionID={"name": "GCF_000001405.25"})),
        )
    )
    out.append(
        (
            "seqcol-differs.fhr.fa",
            fasta(dict(seqcol, seqcol_id="differentdigestdifferentdigest00")),
        )
    )
    out.append(("seqcol-number.fhr.fa", fasta(dict(seqcol, seqcol_id=5))))
    out.append(
        (
            "accession-not-object.fhr.fa",
            fasta(dict(seqcol, accessionID="GCF_000001405.40")),
        )
    )
    out.append(
        ("accession-list.fhr.fa", fasta(dict(seqcol, accessionID=["GCF_000001405.40"])))
    )
    out.append(("accession-empty.fhr.fa", fasta(dict(seqcol, accessionID={}))))
    out.append(("accession-zero.fhr.fa", fasta(dict(seqcol, accessionID=0))))
    out.append(
        ("accession-name-number.fhr.fa", fasta(dict(seqcol, accessionID={"name": 40})))
    )
    out.append(
        ("accession-name-null.fhr.fa", fasta(dict(seqcol, accessionID={"name": None})))
    )
    fhp = dict(
        meta,
        schema="https://w3id.org/fair-bioheaders/fhp/v0.4.0",
        seqcol_id=seqcol["seqcol_id"],
    )
    out.append(("protein.fhp.fa", fasta(dict(fhp, checksum=PLACEHOLDER))))
    out.append(
        ("legacy.fhr.fa", fasta(dict(seqcol, schema="https://example.org/fhr.json")))
    )
    out.append(
        (
            "unknown-schema.fhr.fa",
            fasta(dict(seqcol, schema="https://example.org/s.json")),
        )
    )
    out.append(
        (
            "no-checksum-line.fhr.fa",
            b"".join(
                line
                for line in fhr_genome.splitlines(keepends=True)
                if not line.startswith(b";~checksum")
            ),
        )
    )
    out.append(("bad-framing.fhr.fa", b"ACGT\n" + fhr_genome))
    out.append(("bad-yaml.fhr.fa", b";~a: b: c\n" + fhr_genome))
    out.append(("duplicate-key.fhr.fa", b";~genome: x\n" + fhr_genome))
    out.append(("bad-utf8.fhr.fa", b";~genome: \xff\n" + fhr_genome))
    out.append(("bad-gzip.fhr.fa.gz", b"\x1f\x8b\x08\x00garbage"))
    out.append(("empty.fa", b""))
    out.append(("annotation.gff3", gff3v_case("fhgff3-header-valid")))
    return out


def stamp_fasta(data):
    try:
        scan = cli.SequenceScan(cli.read_chunks(io.BytesIO(data)), "fasta")
        computed = scan.checksum()
    except Exception:  # noqa: BLE001
        return data
    line = scan.checksum_line
    value = line[2:].split(b":", 1)[1].strip()
    return data.replace(line, line.replace(value, computed.encode()), 1)


NUMERIC_PAIRS = [
    # (name, target genomeReference.accession, genome accessionID.name), as
    # YAML literals. PyYAML decodes decimals to binary64 and Python compares
    # int with float exactly (review of #264, Codex P2).
    ("decimal-2p53p1-vs-int-2p53p1", "9007199254740993.0", "9007199254740993"),
    ("decimal-2p53p1-vs-int-2p53", "9007199254740993.0", "9007199254740992"),
    ("int-2p53p1-vs-int-2p53p1", "9007199254740993", "9007199254740993"),
    ("int-2p53m1-vs-decimal-2p53m1", "9007199254740991", "9007199254740991.0"),
    ("decimal-2p53-vs-decimal-2p53p1", "9007199254740992.0", "9007199254740993.0"),
    ("exp-1e16-vs-int", "1.0e+16", "10000000000000000"),
    ("exp-1e16-vs-int-plus-1", "1.0e+16", "10000000000000001"),
    ("negative-zero-vs-zero", "-0.0", "0"),
    ("float-beyond-2p63-vs-int", "9.3e+18", "9300000000000000000"),
    ("int-2p64p1-vs-float-2p64", "18446744073709551617", "1.8446744073709552e+19"),
    ("int-2p64-vs-float-2p64", "18446744073709551616", "1.8446744073709552e+19"),
    ("one-vs-true", "1", "true"),
    ("one-point-oh-vs-true", "1.0", "true"),
    ("string-control", "'9007199254740993'", "'9007199254740993'"),
]


def numeric_pairs():
    """(name, target bytes, genome label, genome bytes) for NUMERIC_PAIRS."""
    valid = gff3v_case("fhgff3-header-valid")
    lead, header, rest = split(valid)
    meta = header_dict(header)
    meta.pop("derivedFrom")
    seqcol = "aVzHaGFlUDUNF2IEmNdzS_A8lCY0LFeE"
    meta["genomeReference"] = {"accession": "ACCX", "seqcol_id": seqcol}
    target_base = build(lead, meta, rest)
    fhr_genome = (GFF3V / "conformance/genomes/genome.fhr.fa").read_bytes()
    lines = fhr_genome.splitlines(keepends=True)
    head = [line for line in lines if line.startswith(b";~")]
    body = b"".join(line for line in lines if not line.startswith(b";~"))
    gmeta = yaml.safe_load("\n".join(line[2:].decode().rstrip("\n") for line in head))
    gmeta.update(seqcol_id=seqcol, accessionID={"name": "NAMEX"}, checksum=PLACEHOLDER)
    data = fhr()
    data.__dict__.update(gmeta)
    genome_base = data.output_fasta().encode() + body
    out = []
    for name, accession, genome_name in NUMERIC_PAIRS:
        target = stamp(
            target_base.replace(b"accession: ACCX", b"accession: " + accession.encode())
        )
        genome = stamp_fasta(
            genome_base.replace(b"name: NAMEX", b"name: " + genome_name.encode())
        )
        out.append((name, target, f"numeric/{name}.fhr.fa", genome))
    return out


def main():
    entries = []
    files = {}  # Embedded inputs, once each, by SHA-256.

    def add(source, data, embedded, genome=None):
        entry = {"target": source, "target_sha256": sha256(data)}
        if embedded:
            entry["embedded"] = True
            files[sha256(data)] = base64.b64encode(data).decode()
            EMBEDDED[sha256(data)] = data
        if genome is not None:
            label, gdata = genome
            entry["genome"] = label
            entry["genome_sha256"] = sha256(gdata)
        entry.update(run(data, genome))
        entries.append(entry)
        return entry

    targets = []
    for source, data in corpus_files():
        # A file with another name is kept only when the reference finds a
        # header in it (it then exercises GFF3 framing of foreign bytes).
        if ".gff" not in source:
            result = run(data)
            if "report" in result and not result["report"]["present"]:
                continue
        targets.append(add(source, data, False))
    for source, data in validator_files():
        targets.append(add(source, data, True))
    for source, data in mutations():
        targets.append(add(source, data, True))
    # The HDR tests' derived inputs (gff3-validator tests/test_header.py).
    valid = gff3v_case("fhgff3-header-valid")
    w3id = b"https://w3id.org/fair-bioheaders/fhgff3/v0.4.0"
    values = [w3id + b"/"]
    for repository in (b"FHR-Specification", b"FAIR-bioHeaders-Specification"):
        raw = b"https://raw.githubusercontent.com/FAIR-bioHeaders/" + repository + b"/"
        values += [raw + b"v0.4.0/fhgff3.json", raw + b"main/fhgff3.json"]
    for index, value in enumerate(values):
        targets.append(
            add(f"hdr-test/release-url-{index}", valid.replace(w3id, value), True)
        )
    targets.append(add("hdr-test/bad-feature", valid.replace(b"\t+\t", b"\t*\t"), True))

    genome_set = genomes()
    genome_data = {label: data for label, data in genome_set}
    # Every genome with up to three targets of each distinct genome link
    # (the annotates checksums and the genomeReference); the core genomes
    # with every target whose link the reference accepts.
    core = ("genome.fhr.fa", "seqcol-match.fhr.fa")
    signatures = {}
    paired = 0
    for target in targets:
        report = target.get("report")
        if not report or report["genome_link"]["ok"] is not True:
            continue
        data = target_bytes(target)
        metadata = header_dict(split(data)[1]) if not data.startswith(b"\x1f") else {}
        signature = (
            json.dumps(
                [
                    [
                        item.get("checksum")
                        for item in metadata.get("derivedFrom") or []
                        if isinstance(item, dict)
                        and item.get("relationship") == "annotates"
                    ],
                    metadata.get("genomeReference"),
                ],
                sort_keys=True,
            )
            if isinstance(metadata, dict)
            else "?"
        )
        signatures[signature] = signatures.get(signature, 0) + 1
        for genome in genome_set:
            if signatures[signature] <= 3 or genome[0] in core:
                add(target["target"], data, target.get("embedded", False), genome)
                paired += 1
    for name, target_data, label, genome_data_ in numeric_pairs():
        add(f"numeric/{name}", target_data, True, (label, genome_data_))
        genome_set.append((label, genome_data_))
    # One target whose link fails, with a genome: the genome is never read.
    for target in targets:
        if target.get("report") and target["report"]["genome_link"]["ok"] is False:
            data = target_bytes(target)
            add(
                target["target"],
                data,
                target.get("embedded", False),
                ("bad-framing.fhr.fa", genome_data["bad-framing.fhr.fa"]),
            )
            break

    manifest = {
        "reference": {
            "repository": "FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python",
            "commit": git_head(options.reference),
            "python": sys.version.split()[0],
            "pyyaml": yaml.__version__,
            "jsonschema": __import__("importlib.metadata").metadata.version(
                "jsonschema"
            ),
            "code_path": "bioheaders.gff3.header_report(path, genome)",
            "target_label": TARGET,
        },
        "inputs": {
            "tools": git_head(options.tools),
            "spec-34bbe21a": git_head(options.spec_34bbe21a),
            "spec-v060": git_head(options.spec_v060),
            "gff3-validator": {
                "repository": "FAIR-bioHeaders/gff3-validator",
                "commit": git_head(GFF3V),
            },
        },
        "genomes": {
            label: base64.b64encode(data).decode() for label, data in genome_set
        },
        "files": files,
        "count": len(entries),
        "entries": entries,
    }
    # One entry per line keeps the manifest small and its diffs readable.
    head = json.dumps(
        {k: v for k, v in manifest.items() if k != "entries"}, indent=1, sort_keys=True
    )
    lines = ",\n".join(json.dumps(e, sort_keys=True) for e in entries)
    Path(options.output).write_text(
        head[:-2] + ',\n "entries": [\n' + lines + "\n ]\n}\n"
    )
    raises = sum("raises" in e for e in entries)
    print(
        f"{len(entries)} entries ({len(targets)} targets, {paired} genome pairings): "
        f"{len(entries) - raises} reports, {raises} raise",
        file=sys.stderr,
    )


def resolve(rel):
    for token, root in ROOTS.items():
        if rel.startswith(token + "/"):
            return root / rel[len(token) + 1 :]
    raise ValueError(rel)


EMBEDDED = {}


def target_bytes(entry):
    if entry.get("embedded"):
        return EMBEDDED[entry["target_sha256"]]
    return resolve(entry["target"]).read_bytes()


main()
