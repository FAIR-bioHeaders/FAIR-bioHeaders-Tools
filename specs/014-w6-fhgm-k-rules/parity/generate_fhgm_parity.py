"""Generate the FHGM model-check parity manifest (Tools#214, W6 slice C).

Not run in CI. Run once against a Tools-Python checkout (the reference) and a
FHGM-Specification checkout at the suite revision the reference pins
(``drafts.FHGM.suite.revision`` in ``bioheaders/schemas/bundled.json``), then
commit the JSON it writes. The Rust lane
(``crates/fair-bioheaders-tools/tests/fhgm_parity.rs``) reads only the
manifest: every input is embedded, deduplicated by SHA-256.

usage: python -I generate_fhgm_parity.py REFERENCE_CHECKOUT FHGM_SPECIFICATION \
           OUTPUT_JSON

Each entry is one reference call, ``bioheaders.fhgm.check_models(data,
predecessors)`` with ``BIOHEADERS_EXPERIMENTAL_FHGM`` and
``BIOHEADERS_FHGM_CONTRACT`` set as the entry states, recorded as the report's
``layers()`` and ``text()`` plus every warning it emitted, or the exception it
raised (type, ``str``, the ``rule`` of a ``ModelCheckError``, and for a PyYAML
error its full class).

Inputs:

* ``suite``: every vector of the pinned FHGM suite, sealed and as the
  digest-pinned 1.2 twin the owning runner derives (``twin_bytes``), each with
  the predecessors its ``context`` names, under both contract selections;
* ``toolkit``: the carriers ``tests/fhgm_test.py`` builds, built with its own
  helpers, under both selections;
* ``mutation``: generated header, transport, record-contract, URI, identity,
  inventory, reference and history mutations, under both selections;
* ``lane``: the gate and the contract selection values.
"""

import argparse
import base64
import copy
import gzip
import hashlib
import importlib.util
import json
import os
import subprocess
import sys
import warnings
from pathlib import Path

parser = argparse.ArgumentParser()
for name in ("reference", "fhgm_specification", "output"):
    parser.add_argument(name)
options = parser.parse_args()
os.environ.pop("BIOHEADERS_ENGINE", None)
os.environ.pop("BIOHEADERS_FHGM_MAX_BYTES", None)
sys.path.insert(0, options.reference)

import yaml  # noqa: E402

from bioheaders import fhgm, fhr, selection  # noqa: E402
from bioheaders.cli import checksum, combine  # noqa: E402

REFERENCE = Path(options.reference)
SPEC = Path(options.fhgm_specification)
CONFORMANCE = SPEC / "development/conformance"


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def sha256(data):
    return hashlib.sha256(data).hexdigest()


PIN = selection.BUNDLED["modelContracts"]["FHGM"]["suite"]
assert PIN["revision"] == selection.BUNDLED["drafts"]["FHGM"]["suite"]["revision"]
MANIFEST_BYTES = (CONFORMANCE / "manifest.json").read_bytes()
assert sha256(MANIFEST_BYTES) == PIN["sha256"], "suite manifest is not the pinned one"
RUNNER_PATH = CONFORMANCE / "run_conformance.py"
MATRIX_PATH = CONFORMANCE / "base_matrix.json"
assert sha256(RUNNER_PATH.read_bytes()) == PIN["runnerSha256"]
assert sha256(MATRIX_PATH.read_bytes()) == PIN["matrixSha256"]
# K3 normalises with the reference's unicodedata, whose version depends on the
# interpreter; the engine follows current Unicode data. The manifest records the
# version (reference.unicodedata) so the pinned differences can be read against it.
RUNNER = load_module("fhgm_twin_authority", RUNNER_PATH)
MATRIX = {v["id"]: v for v in json.loads(MATRIX_PATH.read_bytes())["vectors"]}
T = load_module("fhgm_toolkit_tests", REFERENCE / "tests/fhgm_test.py")

BLOBS = {}


def blob(data):
    digest = sha256(data)
    # gzip (mtime 0) then base64: the lane decompresses and checks the digest.
    BLOBS[digest] = base64.b64encode(gzip.compress(data, mtime=0)).decode("ascii")
    return digest


def yaml_class(error):
    for klass in type(error).__mro__:
        if klass.__module__.startswith("yaml"):
            return f"{type(error).__module__}.{type(error).__name__}"
    return None


def run(data, predecessors=(), contract="0.1", enabled="1"):
    if enabled is None:
        os.environ.pop(fhgm.DRAFT_ENV, None)
    else:
        os.environ[fhgm.DRAFT_ENV] = enabled
    if contract is None:
        os.environ.pop(fhgm.CONTRACT_ENV, None)
    else:
        os.environ[fhgm.CONTRACT_ENV] = contract
    with warnings.catch_warnings(record=True) as caught:
        warnings.simplefilter("always")
        try:
            report = fhgm.check_models(data, predecessors=list(predecessors))
        except Exception as error:  # noqa: BLE001
            out = {
                "raises": {
                    "type": type(error).__name__,
                    "message": str(error),
                }
            }
            if getattr(error, "rule", None):
                out["raises"]["rule"] = error.rule
            klass = yaml_class(error)
            if klass:
                out["raises"]["yaml_class"] = klass
        else:
            out = {"layers": report.layers(), "text": report.text()}
    out["warnings"] = [
        {"category": w.category.__name__, "message": str(w.message)} for w in caught
    ]
    return out


ENTRIES = []


def add(family, name, data, predecessors=(), contracts=("0.1", "draft"), **extra):
    for contract in contracts:
        result = run(data, predecessors, contract=contract)
        ENTRIES.append(
            {
                "id": f"{family}/{name}@{contract}",
                "family": family,
                "contract": contract,
                "enabled": "1",
                "input": blob(data),
                "predecessors": [blob(p) for p in predecessors],
                **extra,
                **result,
            }
        )


# --- suite -------------------------------------------------------------------

SUITE = json.loads(MANIFEST_BYTES)["vectors"]
SUITE_FILES = {}
for vector in SUITE:
    if vector.get("retired"):
        continue
    data = (CONFORMANCE / vector["file"]).read_bytes()
    assert sha256(data) == vector["bytes"]["sha256"]
    SUITE_FILES[vector["file"]] = sha256(data)
    prior = []
    for relative in vector.get("context", {}).get("predecessors", []):
        prior_bytes = (CONFORMANCE / relative).read_bytes()
        SUITE_FILES[relative] = sha256(prior_bytes)
        prior.append(prior_bytes)
    add("suite", f"{vector['id']}/sealed", data, prior, vector=vector["id"])
    twin, _method, _old = RUNNER.twin_bytes(data, vector["layers"]["checksum"])
    assert sha256(twin) == MATRIX[vector["id"]]["twin"]["sha256"]
    add("suite", f"{vector['id']}/twin", twin, prior, vector=vector["id"])

# --- toolkit carriers (tests/fhgm_test.py helpers) ---------------------------

record, header, carrier, forced, BODY = T.record, T.header, T.carrier, T.forced, T.BODY
V050, V060, RAW_MAIN, SEQCOL = T.V050, T.V060, T.RAW_MAIN, T.SEQCOL


def toolkit(name, data, predecessors=()):
    add("toolkit", name, data, predecessors)


toolkit("valid-v060", carrier(header([record()])))
toolkit("no-models", carrier(header(None)))
toolkit("empty-models", carrier(header([])))
toolkit("version-1.0", forced(header([record()], schema=V050, version="1.0")))
for index, (schema, version) in enumerate(
    [
        (V050, "1.1"),
        (V060, "1.2"),
        (V060, "1.1"),
        (
            "https://raw.githubusercontent.com/FAIR-bioHeaders/"
            "FAIR-bioHeaders-Specification/v0.5.0/fhgff3.json",
            "1.1",
        ),
        (
            "https://raw.githubusercontent.com/FAIR-bioHeaders/"
            "FHR-Specification/v0.6.0/fhgff3.json",
            "1.2",
        ),
    ]
):
    toolkit(
        f"citation-{index}", carrier(header([record()], schema=schema, version=version))
    )
toolkit("raw-main", carrier(header([record()], schema=RAW_MAIN, version="1.1")))
toolkit(
    "superseded",
    forced(
        header(
            [record()],
            schema="https://w3id.org/fair-bioheaders/fhgff3/v0.4.0",
            version="1.0",
        )
    ),
)
missing_schema = header([record()])
del missing_schema["schema"]
toolkit("missing-schema", forced(missing_schema))
for index, broken in enumerate(
    [
        {"modelVersion": 1},
        {"reference": "not-an-object"},
        {"zzz": 1},
        {"modelId": "model-a "},
        {"featureId": ""},
        {"evidence": [{"description": "d", "uri": "not a uri"}]},
        {"evidence": [{"description": "d", "uri": "javascript:void(0)"}]},
        {"evidence": [{"description": "d", "uri": "https://user@/"}]},
        {"publication": {"article": "not-a-doi"}},
    ]
):
    fields = dict(record())
    fields.update(broken)
    toolkit(f"k2-shape-{index}", carrier(header([fields])))
no_reference = record()
del no_reference["reference"]
toolkit("k2-no-reference", carrier(header([no_reference])))
toolkit(
    "k3-duplicate",
    carrier(header([record(modelId="model-a"), record(modelId="model-a")])),
)
toolkit(
    "k3-nfc",
    carrier(header([record(modelId="cafe\u0301-a"), record(modelId="caf\u00e9-a")])),
)
toolkit(
    "k3-before-k4",
    carrier(
        header(
            [
                record(modelId="model-a", featureId="toy-a-rna"),
                record(modelId="model-a", featureId="toy-a-rna", modelVersion="2"),
            ]
        )
    ),
)
toolkit(
    "k2-before-k3",
    carrier(
        header([record(modelId="model-a", modelVersion=1), record(modelId="model-a")])
    ),
)
toolkit("k4-absent", carrier(header([record(featureId="absent")])))
toolkit("k4-transcript", carrier(header([record(featureId="toy-a-rna")])))
GL = b"##gff-version 3\n"
ROW = b"toy\tsynthetic\tgene\t10\t30\t.\t+\t.\t"
toolkit(
    "k4-gene-with-parent",
    carrier(
        header([record()]),
        body=GL
        + ROW
        + b"ID=toy-a;Parent=toy-rna\n"
        + b"toy\tsynthetic\tmRNA\t10\t30\t.\t+\t.\tID=toy-rna\n",
    ),
)
toolkit(
    "k4-duplicate-rows",
    carrier(
        header([record()]),
        body=GL
        + ROW
        + b"ID=toy-a\n"
        + b"toy\tsynthetic\tgene\t60\t80\t.\t+\t.\tID=toy-a\n",
    ),
)
toolkit(
    "k4-so-gene",
    carrier(
        header([record()]),
        body=GL + b"toy\tsynthetic\tSO:0000704\t10\t30\t.\t+\t.\tID=toy-a\n",
    ),
)
toolkit("k4-percent", carrier(header([record()]), body=GL + ROW + b"ID=toy%2Da\n"))
toolkit(
    "k4-percent-raw",
    carrier(header([record(featureId="toy%2Da")]), body=GL + ROW + b"ID=toy%2Da\n"),
)
toolkit(
    "k4-space-key", carrier(header([record()]), body=GL + ROW + b"Name=x; ID=toy-a\n")
)
toolkit(
    "k4-empty-parent",
    carrier(header([record()]), body=GL + ROW + b"ID=toy-a;Parent=\n"),
)
toolkit("k4-truncated", carrier(header([record()]), body=GL + ROW + b"ID=toy%2\n"))
toolkit(
    "k4-undecodable",
    carrier(header([record(featureId="\ufffd")]), body=GL + ROW + b"ID=toy%FF-a\n"),
)
toolkit(
    "k4-after-fasta", carrier(header([record()]), body=GL + b"##FASTA\n>toy-a\nACGT\n")
)
toolkit(
    "k4-eight-columns",
    carrier(
        header([record()]), body=GL + b"toy\tsynthetic\tgene\t10\t30\t.\t+\tID=toy-a\n"
    ),
)
MALFORMED = [
    b"other\tsynthetic\tgene\t10\t30\t.\t+\tID=other\n",
    b"other\tsynthetic\tgene\t10\t30\t.\t+\t.\tID=other%2\n",
    b"other\tsynthetic\tgene\t10\t30\t.\t+\t.\tID=other%ZZ\n",
    b"other\tsynthetic\tgene\t10\t30\t.\t+\t.\tID=other%FF\n",
    b"other\tsynthetic\tgene\t10\t30\t.\t+\t.\t ID=other\n",
    b"other\tsynthetic\tgene\t10\t30\t.\t+\t.\tID=other;ID=other2\n",
    b"other\tsynthetic\tgene\t10\t30\t.\t+\t.\tID=\n",
    b"other\tsynthetic\tgene\t10\t30\t.\t+\t.\tID\n",
]
for index, row in enumerate(MALFORMED):
    for present in (False, True):
        body = GL + (ROW + b"ID=toy-a\n" if present else b"") + row
        toolkit(
            f"k4-untrustworthy-{index}-{int(present)}",
            carrier(header([record()]), body=body),
        )
toolkit(
    "k5-contradicts",
    carrier(
        header(
            [
                record(
                    reference={
                        "genomeReference": {"accession": "OTHER.1", "seqcol_id": SEQCOL}
                    }
                )
            ]
        )
    ),
)
toolkit(
    "k5-incomparable",
    carrier(
        header(
            [record(reference={"annotates": "B" * 43 + "="})],
            schema=V050,
            version="1.1",
        )
    ),
)
parent = carrier(header(None))
linked = header(
    [record(reference={"annotates": checksum(parent, "gff3")})],
    schema=V050,
    version="1.1",
)
del linked["genomeReference"]
linked["derivedFrom"] = [
    {
        "headerType": "FHR",
        "relationship": "annotates",
        "checksum": checksum(parent, "gff3"),
    }
]
toolkit("k5-annotates", combine(fhr(**linked), BODY, "gff3"))


def pointer(data, model="model-a", version="1"):
    return {
        "annotationChecksum": checksum(data, "gff3"),
        "modelId": model,
        "modelVersion": version,
    }


toolkit(
    "k6-unsupplied",
    carrier(
        header(
            [
                record(
                    modelVersion="2",
                    predecessor={
                        "annotationChecksum": "m" * 43 + "=",
                        "modelId": "model-a",
                        "modelVersion": "1",
                    },
                )
            ]
        )
    ),
)
OLD = carrier(header([record(modelVersion="1")], schema=V050, version="1.1"))
for name, ptr, version in [
    ("k6-resolves", pointer(OLD), "2"),
    ("k6-d2", pointer(OLD, model="model-b"), "2"),
    ("k6-version", pointer(OLD, version="9"), "2"),
    ("k6-reuse", pointer(OLD), "1"),
]:
    new = carrier(
        header(
            [record(modelVersion=version, predecessor=ptr)], schema=V050, version="1.1"
        )
    )
    toolkit(name, new, [OLD])
    if name == "k6-resolves":
        toolkit("k6-resolves-unsupplied", new)
        toolkit("k6-resolves-twice", new, [OLD, OLD])
SELF = carrier(header(None))
toolkit("k6-self", carrier(header([record(predecessor=pointer(SELF))])))
AMBIGUOUS = carrier(
    header(
        [record(modelVersion="1"), record(modelVersion="1")], schema=V050, version="1.1"
    )
)
toolkit(
    "k6-ambiguous-history",
    carrier(
        header(
            [record(modelVersion="2", predecessor=pointer(AMBIGUOUS))],
            schema=V050,
            version="1.1",
        )
    ),
    [AMBIGUOUS],
)
valid = carrier(header([record()]))
toolkit("b1-stale", valid.replace(b"ID=toy-a", b"ID=toy-z"))

# --- mutations ---------------------------------------------------------------


def mutation(name, data, predecessors=()):
    add("mutation", name, data, predecessors)


def with_records(records, **kwargs):
    return carrier(header(records, **kwargs))


def forced_records(records, **kwargs):
    return forced(header(records, **kwargs))


# Citations and stated versions.
CITATIONS = []
for row in fhgm.base_registry():
    CITATIONS.extend(row["schemaUrls"])
CITATIONS += [
    RAW_MAIN,
    "https://w3id.org/fair-bioheaders/fhgff3/v0.4.0",
    "https://w3id.org/fair-bioheaders/fhgff3/v0.7.0",
    "https://w3id.org/fair-bioheaders/fhgff3/v0.6.0 ",
    "https://w3id.org/fair-bioheaders/fhgff3/V0.6.0",
    "https://w3id.org/fair-bioheaders/fhr/v0.6.0",
    "https://w3id.org/fair-bioheaders/fhp/v0.6.0",
]
for c_index, citation in enumerate(CITATIONS):
    for version in ("1.0", "1.1", "1.2", "1.3"):
        mutation(
            f"citation-{c_index}-{version}",
            forced_records([record()], schema=citation, version=version),
        )
for name, value in [("int", 5), ("null", None), ("list", [V060]), ("empty", "")]:
    metadata = header([record()])
    metadata["schema"] = value
    mutation(f"citation-{name}", forced(metadata))
for name, value in [("int", 1.2), ("missing", None), ("bool", True)]:
    metadata = header([record()])
    if value is None:
        del metadata["schemaVersion"]
    else:
        metadata["schemaVersion"] = value
    mutation(f"version-{name}", forced(metadata))

# The models array itself.
for name, value in [
    ("null", None),
    ("object", {"modelId": "model-a"}),
    ("string", "model-a"),
    ("number", 1),
    ("list-of-number", [1]),
    ("list-of-list", [[]]),
    ("list-of-null", [None]),
    ("list-mixed", [record(), 1]),
    ("empty-object", [{}]),
]:
    metadata = header(None)
    metadata[fhgm.MODELS] = value
    mutation(f"models-{name}", forced(metadata))

# Released base (B1) failures with an admissible transport.
for name, change in [
    ("no-taxon", {"taxon": None}),
    ("no-author", {"metadataAuthor": None}),
    ("unknown-key", {"zzz": 1}),
    ("taxon-string", {"taxon": "Tribolium"}),
    ("version-number", {"version": 1}),
    ("date-bad", {"dateCreated": "2026-13-40"}),
    ("no-genome-link", {"genomeReference": None}),
    ("two-problems", {"taxon": None, "zzz": 1}),
]:
    metadata = header([record()])
    for key, value in change.items():
        if value is None:
            metadata.pop(key, None)
        else:
            metadata[key] = value
    mutation(f"base-{name}", forced(metadata))
    mutation(
        f"base-{name}-v050", forced(dict(metadata, schema=V050, schemaVersion="1.1"))
    )

# Record-contract (K2) mutations, one field at a time.
TEXTS = {
    "leading-space": " a",
    "trailing-space": "a ",
    "tab": "a\tb",
    "nul": "a\x00b",
    "fs": "\x1ca",
    "nel-inner": "a\x85b",
    "nbsp-lead": "\xa0a",
    "zwsp": "a\u200bb",
    "bidi": "a\u202eb",
    "bom": "\ufeffa",
    "bom-inner": "a\ufeffb",
    "empty": "",
    "number": 5,
    "float": 1.5,
    "null": None,
    "bool": True,
    "list": ["a"],
    "object": {"a": "b"},
    "unicode": "mod\u00e8le-\u03b1",
}
for field in ("modelId", "modelVersion", "featureId", "reuseConditions"):
    for name, value in TEXTS.items():
        fields = record()
        fields[field] = value
        mutation(f"k2-{field}-{name}", with_records([fields]) if field != "x" else b"")
for field in ("modelId", "modelVersion", "featureId"):
    fields = record()
    del fields[field]
    mutation(f"k2-missing-{field}", with_records([fields]))
GR = {"accession": T.ACCESSION, "seqcol_id": SEQCOL}
REFERENCES = {
    "empty": {},
    "both": {"genomeReference": dict(GR), "annotates": "B" * 43 + "="},
    "extra": {"genomeReference": dict(GR), "zzz": 1},
    "gr-missing-seqcol": {"genomeReference": {"accession": T.ACCESSION}},
    "gr-missing-accession": {"genomeReference": {"seqcol_id": SEQCOL}},
    "gr-short-seqcol": {
        "genomeReference": {"accession": T.ACCESSION, "seqcol_id": "S" * 31}
    },
    "gr-bad-seqcol": {
        "genomeReference": {"accession": T.ACCESSION, "seqcol_id": "S" * 31 + "="}
    },
    "gr-space-accession": {
        "genomeReference": {"accession": "A B", "seqcol_id": SEQCOL}
    },
    "gr-accession-number": {"genomeReference": {"accession": 5, "seqcol_id": SEQCOL}},
    "gr-assembly": {"genomeReference": dict(GR, assemblyName="Tcas5.2")},
    "gr-assembly-bad": {"genomeReference": dict(GR, assemblyName=" x")},
    "gr-extra": {"genomeReference": dict(GR, zzz=1)},
    "gr-string": {"genomeReference": "GCF_1"},
    "annotates-short": {"annotates": "B" * 42 + "="},
    "annotates-noeq": {"annotates": "B" * 44},
    "annotates-number": {"annotates": 5},
    "list": [GR],
    "null": None,
}
for name, value in REFERENCES.items():
    fields = record(reference=value)
    mutation(f"k2-reference-{name}", with_records([fields]))
PREDECESSORS = {
    "string": "x",
    "empty": {},
    "missing-version": {"annotationChecksum": "m" * 43 + "=", "modelId": "model-a"},
    "bad-checksum": {
        "annotationChecksum": "m",
        "modelId": "model-a",
        "modelVersion": "1",
    },
    "extra": {
        "annotationChecksum": "m" * 43 + "=",
        "modelId": "model-a",
        "modelVersion": "1",
        "zzz": 1,
    },
    "id-space": {
        "annotationChecksum": "m" * 43 + "=",
        "modelId": " a",
        "modelVersion": "1",
    },
}
for name, value in PREDECESSORS.items():
    mutation(
        f"k2-predecessor-{name}",
        with_records([record(modelVersion="2", predecessor=value)]),
    )
ORCID = "https://orcid.org/0000-0002-1825-0097"
CONTRIBUTORS = {
    "ok": [{"name": "A", "role": "curator"}],
    "ok-uri": [{"name": "A", "role": "curator", "uri": ORCID, "nameType": "Personal"}],
    "empty": [],
    "object": {"name": "A", "role": "curator"},
    "no-role": [{"name": "A"}],
    "nametype": [{"name": "A", "role": "r", "nameType": "Person"}],
    "uri-x": [
        {"name": "A", "role": "r", "uri": "https://orcid.org/0000-0002-1825-009X"}
    ],
    "uri-http": [
        {"name": "A", "role": "r", "uri": "http://orcid.org/0000-0002-1825-0097"}
    ],
    "uri-space": [{"name": "A", "role": "r", "uri": ORCID + " "}],
    "uri-newline": [{"name": "A", "role": "r", "uri": ORCID + "\n"}],
    "uri-number": [{"name": "A", "role": "r", "uri": 5}],
    "extra": [{"name": "A", "role": "r", "zzz": 1}],
    "second-bad": [{"name": "A", "role": "r"}, {"name": "", "role": "r"}],
}
for name, value in CONTRIBUTORS.items():
    mutation(f"k2-contributors-{name}", with_records([record(contributors=value)]))
URIS = [
    "https://example.org/a",
    "HTTPS://EXAMPLE.ORG/A",
    "http://example.org",
    "ftp://example.org/x",
    "https://example.org:8080/x",
    "https://example.org:/x",
    "https://example.org:x/",
    "https://user@example.org/",
    "https://user:pw@example.org/",
    "https://@example.org/",
    "https://user@/",
    "https://[::1]/x",
    "https://[v1.x]/",
    "https://[zz]/",
    "https://[::1/",
    "https://example.org/a b",
    "https://example.org/%41",
    "https://example.org/%zz",
    "https://example.org/%4",
    "https://example.org/\u00e9",
    "https://example.org/<x>",
    "https://example.org/a\\b",
    "https://example.org/a^b",
    "https://example.org/a`b",
    "https://example.org/a{b}",
    "https://example.org/a|b",
    'https://example.org/a"b',
    "https://example.org/?q=[x]",
    "https://example.org/#a#b",
    "https://example.org/#[x]",
    "https://example.org?x",
    "https://example.org#x",
    "https://exa_mple.org/",
    "https://example.org/a\x7fb",
    "https://example.org/a\tb",
    "https://",
    "https:///x",
    "https:",
    "https:x",
    "urn:isbn:0451450523",
    "URN:x",
    "urn:",
    "doi:10.1000/182",
    "info:x",
    "mailto:a@example.org",
    "javascript:void(0)",
    "data:text/plain,x",
    "not a uri",
    "",
    "//example.org/x",
    "/relative",
    "1https://example.org/",
    "https://ex%41mple.org/",
    "https://example.org/a%20b",
    "https://example.org/\u3000",
    "https://\u00e9xample.org/",
    "https://example.org:99999/",
    "https://example.org/a\x85",
    "ftp://example.org",
    "Http://example.org/x",
    "https://example.org/?a=1&b=2;c",
    "https://example.org/!$&'()*+,;=:@",
    "https://example.org/x?y#z",
    "https://exa mple.org/",
]
for index, uri in enumerate(URIS):
    mutation(
        f"k2-uri-evidence-{index}",
        with_records([record(evidence=[{"description": "d", "uri": uri}])]),
    )
    mutation(
        f"k2-uri-software-{index}",
        with_records([record(methods={"software": [{"name": "s", "uri": uri}]})]),
    )
    mutation(
        f"k2-uri-protocol-{index}", with_records([record(methods={"protocol": uri})])
    )
for name, value in {
    "empty": [],
    "no-description": [{"uri": "https://example.org/"}],
    "description-only": [{"description": "d"}],
    "extra": [{"description": "d", "zzz": 1}],
    "number-uri": [{"description": "d", "uri": 5}],
    "object": {"description": "d"},
}.items():
    mutation(f"k2-evidence-{name}", with_records([record(evidence=value)]))
for name, value in {
    "empty": {},
    "software-empty": {"software": []},
    "software-no-name": {"software": [{"version": "1"}]},
    "software-ok": {"software": [{"name": "s", "version": "1"}]},
    "software-version-bad": {"software": [{"name": "s", "version": "1 "}]},
    "limitations": {"limitations": ["a", "b"]},
    "limitations-empty": {"limitations": []},
    "limitations-bad": {"limitations": ["a", ""]},
    "extra": {"zzz": 1},
    "string": "x",
}.items():
    mutation(f"k2-methods-{name}", with_records([record(methods=value)]))
for name, value in {
    "empty": {},
    "doi": {"article": "10.1000/182"},
    "doi-nested": {"article": "10.1000.5/x"},
    "doi-space": {"article": "10.1000/a b"},
    "doi-newline": {"article": "10.1000/ab\n"},
    "doi-prefix": {"article": "doi:10.1000/182"},
    "deposit": {"deposit": ["ENA:PRJEB1"]},
    "deposit-bad": {"deposit": ["PRJEB1"]},
    "deposit-space": {"deposit": ["ENA: x"]},
    "deposit-empty": {"deposit": []},
    "deposit-lead": {"deposit": [" ENA:x"]},
    "extra": {"zzz": 1},
}.items():
    mutation(f"k2-publication-{name}", with_records([record(publication=value)]))
mutation("k2-extra-and-type", with_records([dict(record(modelVersion=1), zzz=1)]))
mutation(
    "k2-two-records-second-bad",
    with_records([record(), record(modelId="b", featureId=5)]),
)
mutation(
    "k2-two-records-both-bad",
    with_records([record(featureId=5), record(modelId="b", modelVersion=" x")]),
)
mutation("k2-many-errors", with_records([{"zzz": 1, "modelId": 5, "reference": 5}]))
mutation(
    "k2-nested-order",
    with_records(
        [
            record(
                evidence=[{"description": "d", "uri": "x y"}],
                methods={"software": [{"name": ""}]},
                publication={"article": "x"},
            )
        ]
    ),
)

# Identity (K3).
for name, ids in {
    "three": ["a", "a", "a"],
    "two-pairs": ["b", "b", "a", "a"],
    "nfc-three": ["e\u0301", "\u00e9", "e\u0301"],
    "nfc-order": ["\u00e9", "e\u0301"],
    "nfkc-only": ["\ufb01", "fi"],
    "case": ["A", "a"],
    "angstrom": ["\u212b", "\u00c5"],
    "hangul": ["\u1100\u1161", "\uac00"],
    "quote": ["it's", "it's"],
    "both-quotes": ["a'\"", "a'\""],
}.items():
    mutation(
        f"k3-{name}",
        with_records(
            [record(modelId=i, modelVersion=str(n)) for n, i in enumerate(ids)]
        ),
    )

# Inventory (K4).
BODIES = {
    "crlf": GL.replace(b"\n", b"\r\n") + ROW + b"ID=toy-a\r\n",
    "cr": b"##gff-version 3\r" + ROW + b"ID=toy-a\r",
    "blank-lines": GL + b"\n\n" + ROW + b"ID=toy-a\n\n",
    "comment": GL + b"# c\n" + ROW + b"ID=toy-a\n",
    "whitespace-line": GL + b"   \n" + ROW + b"ID=toy-a\n",
    "id-comma": GL + ROW + b"ID=toy-a,b\n",
    "id-second": GL + ROW + b"Name=x;ID=toy-a\n",
    "id-trailing-semicolon": GL + ROW + b"ID=toy-a;\n",
    "id-equals": GL + ROW + b"ID=toy=a\n",
    "parent-key-space": GL + ROW + b"ID=toy-a;Parent =x\n",
    "parent-bare": GL + ROW + b"ID=toy-a;Parent\n",
    "id-lower": GL + ROW + b"id=toy-a\n",
    "percent-lower": GL + ROW + b"ID=toy%2da\n",
    "percent-utf8": GL + ROW + b"ID=toy%C3%A9\n",
    "percent-utf8-bad": GL + ROW + b"ID=toy%C3\n",
    "percent-end": GL + ROW + b"ID=toy-a%\n",
    "percent-mid-bad": GL + ROW + b"ID=to%y-a\n",
    "raw-utf8": GL + ROW + "ID=toy-\u00e9\n".encode(),
    "raw-bad-utf8": GL + ROW + b"ID=toy-\xff\n",
    "ten-columns": GL + ROW + b"ID=toy-a\textra\n",
    "tabs-in-attr": GL + b"toy\tsynthetic\tgene\t10\t30\t.\t+\t.\tID=toy-a\tx\n",
    "gene-type-case": GL + b"toy\tsynthetic\tGene\t10\t30\t.\t+\t.\tID=toy-a\n",
    "no-rows": GL,
    "directive-only": GL + b"##sequence-region toy 1 100\n" + ROW + b"ID=toy-a\n",
    "fasta-lower": GL + b"##fasta\n" + ROW + b"ID=toy-a\n",
}
for name, body in BODIES.items():
    mutation(f"k4-{name}", carrier(header([record()]), body=body))
mutation(
    "k4-percent-target",
    carrier(
        header([record(featureId="toy-\u00e9")]), body=GL + ROW + b"ID=toy%C3%A9\n"
    ),
)
mutation(
    "k4-raw-target",
    carrier(
        header([record(featureId="toy-\u00e9")]),
        body=GL + ROW + "ID=toy-\u00e9\n".encode(),
    ),
)
mutation(
    "k4-surrogate-target",
    carrier(header([record(featureId="toy-a")]), body=GL + ROW + b"ID=toy%ED%A0%80\n"),
)
mutation(
    "k4-two-models-second-bad",
    carrier(header([record(), record(modelId="b", featureId="toy-a-rna")])),
)

# References (K5).
FILE_LINKS = {
    "gr-only": {},
    "derived": {
        "genomeReference": None,
        "derivedFrom": [
            {
                "headerType": "FHR",
                "relationship": "annotates",
                "checksum": "C" * 43 + "=",
            }
        ],
    },
    "both": {
        "derivedFrom": [
            {
                "headerType": "FHR",
                "relationship": "annotates",
                "checksum": "C" * 43 + "=",
            }
        ],
    },
}
RECORD_REFS = {
    "gr": {"genomeReference": dict(GR)},
    "gr-other-accession": {"genomeReference": dict(GR, accession="OTHER.1")},
    "gr-other-seqcol": {"genomeReference": dict(GR, seqcol_id="T" * 32)},
    "annotates": {"annotates": "C" * 43 + "="},
    "annotates-other": {"annotates": "D" * 43 + "="},
    "both": {"genomeReference": dict(GR), "annotates": "C" * 43 + "="},
    "both-annotates-other": {"genomeReference": dict(GR), "annotates": "D" * 43 + "="},
}
for f_name, change in FILE_LINKS.items():
    for r_name, ref in RECORD_REFS.items():
        metadata = header([record(reference=ref)])
        for key, value in change.items():
            if value is None:
                metadata.pop(key, None)
            else:
                metadata[key] = value
        mutation(f"k5-{f_name}-{r_name}", forced(metadata))

# History (K6).
V1 = carrier(header([record(modelVersion="1")]))
V2 = carrier(header([record(modelVersion="2", predecessor=pointer(V1))]))
V2B = carrier(header([record(modelVersion="2b", predecessor=pointer(V1))]))
V3 = carrier(header([record(modelVersion="3", predecessor=pointer(V2))]))
SKIP = carrier(header([record(modelVersion="3", predecessor=pointer(V1))]))
mutation("k6-chain-v2", V2, [V1])
mutation("k6-chain-v3", V3, [V2])
mutation("k6-chain-v3-full", V3, [V1, V2])
mutation("k6-skip-recorded-successor", SKIP, [V1, V2])
mutation("k6-skip-without-successor", SKIP, [V1])
mutation("k6-sibling-successors", V2, [V1, V2B])
mutation("k6-history-stale", V2, [V1.replace(b"ID=toy-a", b"ID=toy-z")])
mutation(
    "k6-history-bad-k4",
    V2,
    [carrier(header([record(modelVersion="1")]), body=GL + ROW + b"ID=toy%2\n")],
)
mutation("k6-history-no-models", V2, [carrier(header(None))])
mutation("k6-history-not-a-carrier", V2, [b"##gff-version 3\n"])
OTHER_GENOME = carrier(
    header(
        [
            record(
                modelVersion="1",
                reference={"genomeReference": dict(GR, accession="OTHER.1")},
            )
        ],
        genomeReference=dict(GR, accession="OTHER.1"),
    )
)
mutation(
    "k6-assembly-mismatch",
    carrier(header([record(modelVersion="2", predecessor=pointer(OTHER_GENOME))])),
    [OTHER_GENOME],
)
ANNOTATES_OLD = header(
    [record(modelVersion="1", reference={"annotates": "C" * 43 + "="})]
)
ANNOTATES_OLD["derivedFrom"] = FILE_LINKS["both"]["derivedFrom"]
ANNOTATES_OLD = forced(ANNOTATES_OLD)
mutation(
    "k6-record-reference-mismatch",
    carrier(header([record(modelVersion="2", predecessor=pointer(ANNOTATES_OLD))])),
    [ANNOTATES_OLD],
)
mutation(
    "k6-missing-model",
    carrier(
        header(
            [
                record(
                    modelId="model-z",
                    modelVersion="2",
                    predecessor=pointer(V1, model="model-z"),
                )
            ]
        )
    ),
    [V1],
)
TWO = carrier(
    header(
        [
            record(modelVersion="2", predecessor=pointer(V1)),
            record(
                modelId="model-b",
                featureId="toy-b",
                modelVersion="2",
                predecessor=pointer(V1, model="model-b"),
            ),
        ]
    )
)
mutation("k6-two-pointers-one-bad", TWO, [V1])

# Header, framing and checksum boundary.
VALID = carrier(header([record()]))
lines = VALID.splitlines(keepends=True)
checksum_at = next(i for i, line in enumerate(lines) if line.startswith(b"#~checksum:"))
FRAMES = {
    "crlf": VALID.replace(b"\n", b"\r\n"),
    "lone-cr": VALID.replace(b"\n", b"\r"),
    "bom": b"\xef\xbb\xbf" + VALID,
    "no-version-line": VALID[len(GL) :],
    "gzip": gzip.compress(VALID, mtime=0),
    "no-header": BODY,
    "empty": b"",
    "two-checksum-lines": b"".join(
        lines[: checksum_at + 1] + [lines[checksum_at]] + lines[checksum_at + 1 :]
    ),
    "no-checksum-line": b"".join(lines[:checksum_at] + lines[checksum_at + 1 :]),
    "checksum-comment": VALID.replace(
        lines[checksum_at], lines[checksum_at].rstrip(b"\n") + b" # c\n"
    ),
    "checksum-quoted": VALID.replace(
        lines[checksum_at],
        b"#~checksum: '"
        + lines[checksum_at][len(b"#~checksum: ") :].rstrip(b"\n")
        + b"'\n",
    ),
    "header-after-body": VALID + b"#~zzz: 1\n",
    "bad-yaml": VALID.replace(lines[checksum_at], lines[checksum_at] + b"#~a: b: c\n"),
    "tab-yaml": VALID.replace(lines[checksum_at], lines[checksum_at] + b"#~a:\tb\n"),
    "duplicate-key": VALID.replace(
        lines[checksum_at], lines[checksum_at] + b"#~version: '2'\n"
    ),
    "non-utf8": VALID.replace(
        lines[checksum_at], lines[checksum_at] + b"#~zzz: \xff\n"
    ),
    "u2028": VALID.replace(
        lines[checksum_at], lines[checksum_at] + "#~zzz: a\u2028b\n".encode()
    ),
    "list-header": b"##gff-version 3\n#~- a\n" + BODY[len(GL) :],
    "scalar-header": b"##gff-version 3\n#~a\n" + BODY[len(GL) :],
    "anchor": VALID.replace(lines[checksum_at], lines[checksum_at] + b"#~zzz: &a 1\n"),
    "inf": VALID.replace(lines[checksum_at], lines[checksum_at] + b"#~zzz: .inf\n"),
    "int-key": VALID.replace(lines[checksum_at], lines[checksum_at] + b"#~1: a\n"),
    "trailing-stale": VALID + b"toy\tsynthetic\tgene\t1\t2\t.\t+\t.\tID=late\n",
}
for name, data in FRAMES.items():
    mutation(f"frame-{name}", data)


def restamp(data):
    """``data`` with its stated checksum replaced by the one its bytes produce."""
    line = next(
        line
        for line in data.splitlines(keepends=True)
        if line.startswith(b"#~checksum: ")
    )
    value = line[len(b"#~checksum: ") :].strip()
    return data.replace(value, checksum(data, "gff3").encode(), 1)


for name in ("crlf", "lone-cr", "inf", "trailing-stale"):
    mutation(f"frame-{name}-restamped", restamp(FRAMES[name]))
mutation(
    "frame-nan-restamped",
    restamp(VALID.replace(lines[checksum_at], lines[checksum_at] + b"#~zzz: .nan\n")),
)
mutation(
    "frame-unprintable",
    VALID.replace(lines[checksum_at], lines[checksum_at] + b"#~zzz: a\x07b\n"),
)
mutation(
    "frame-deep",
    restamp(
        VALID.replace(
            lines[checksum_at],
            lines[checksum_at] + b"#~zzz: " + b"[" * 40 + b"]" * 40 + b"\n",
        )
    ),
)

# Review round 1 (#270): white space the ECMA and Python `\\s` sets disagree
# on, in the base schema's accession pattern (B1) and the record's (K2).
for name, char in [("nel", "\x85"), ("fs", "\x1c"), ("us", "\x1f"), ("bom", "\ufeff")]:
    weird = dict(GR, accession=f"GCF{char}1")
    mutation(
        f"b1-accession-{name}-header", forced(header([record()], genomeReference=weird))
    )
    mutation(
        f"b1-accession-{name}-both",
        forced(
            header(
                [record(reference={"genomeReference": dict(weird)})],
                genomeReference=dict(weird),
            )
        ),
    )
    mutation(
        f"k2-accession-{name}-record",
        with_records([record(reference={"genomeReference": weird})]),
    )

# Non-string keys below the top level, which PyYAML reads.
NESTED = {
    "extension": header([record()], **{"x-y": {1: "a"}}),
    "extension-deep": header([record()], **{"x-y": {"a": [{2: "b"}]}}),
    "record": header([{**record(), 3: "a"}]),
    "record-genome": header([record(reference={"genomeReference": {**GR, 4: "a"}})]),
    "taxon": header([record()], taxon={"name": "Tribolium castaneum", 5: "a"}),
}
for name, metadata in NESTED.items():
    mutation(f"frame-nested-key-{name}", forced(metadata))

# U+FEFF inside header values (#214 comment 7358197481).
for name, line in [
    ("plain", "#~x-y: \ufeffa\n"),
    ("plain-alone", "#~x-y: \ufeff\n"),
    ("single-quoted", "#~x-y: '\ufeffa'\n"),
    ("double-quoted", '#~x-y: "\ufeffa"\n'),
    ("escaped", '#~x-y: "\\ufeffa"\n'),
]:
    mutation(
        f"frame-bom-value-{name}",
        restamp(VALID.replace(lines[checksum_at], lines[checksum_at] + line.encode())),
    )

# Part 2: characters assigned after the reference's Unicode 15.1 whose
# canonical decomposition the engine's normalisation data (Unicode 18.0)
# knows, so the two NFC forms differ for them.
for name, composed, decomposed in [
    ("105c9", "\U000105c9", "\U000105d2\u0307"),
    ("11383", "\U00011383", "\U00011382\U000113c9"),
    ("16d68", "\U00016d68", "\U00016d67\U00016d67"),
]:
    mutation(
        f"k3-unicode-after-15-1-{name}",
        with_records(
            [
                record(modelId=composed, modelVersion="1"),
                record(modelId=decomposed, modelVersion="2"),
            ]
        ),
    )

# Review round (#275): canonical combining-class reordering inside NFC
# (U+1AD0's class), and a lone surrogate in featureId, which PyYAML decodes.
mutation(
    "k3-ccc-reorder",
    with_records(
        [
            record(modelId="a\u1ad0\u0323", modelVersion="1"),
            record(modelId="\u1ea1\u1ad0", modelVersion="2"),
        ]
    ),
)
for name, mark in [("0897", "\u0897"), ("10ecb", "\U00010ecb")]:
    mutation(
        f"k3-ccc-reorder-{name}",
        with_records(
            [
                record(modelId=f"a{mark}\u0323", modelVersion="1"),
                record(modelId=f"\u1ea1{mark}", modelVersion="2"),
            ]
        ),
    )
mutation(
    "k3-ccc-reorder-distinct",
    with_records(
        [
            record(modelId="a\u0323\u1ad0", modelVersion="1"),
            record(modelId="a\u1ad0", modelVersion="2"),
        ]
    ),
)
mutation(
    "k3-ccc-reorder-collides",
    with_records(
        [
            record(modelId="a\u0323\u0301", modelVersion="1"),
            record(modelId="a\u0301\u0323", modelVersion="2"),
        ]
    ),
)
SURROGATE = carrier(header([record(featureId="surrogate-placeholder")]))
mutation(
    "k4-lone-surrogate",
    restamp(SURROGATE.replace(b"surrogate-placeholder", b'"t\\ud800"', 1)),
)

# Part 3: predecessors that cannot establish history, read in the
# reference's order (the checksum first, then the snapshot).
mutation("k6-history-bad-yaml", V2, [FRAMES["bad-yaml"]])
mutation("k6-history-bom", V2, [FRAMES["bom"]])
mutation("k6-history-non-utf8", V2, [FRAMES["non-utf8"]])
mutation("k6-history-no-checksum-line", V2, [FRAMES["no-checksum-line"]])
mutation("k6-history-two-checksum-lines", V2, [FRAMES["two-checksum-lines"]])
mutation("k6-history-list-header", V2, [FRAMES["list-header"]])
mutation("k6-history-empty", V2, [b""])
mutation("k6-history-gzip", V2, [gzip.compress(V1, mtime=0)])
mutation("k6-history-k2", V2, [carrier(header([record(modelVersion=1)]))])
mutation(
    "k6-history-raw-main",
    V2,
    [carrier(header([record(modelVersion="1")], schema=RAW_MAIN, version="1.1"))],
)
mutation("k6-history-repeated", V3, [V1, V2, V1])
mutation("k6-history-repeated-successor", SKIP, [V2, V1, V2])
mutation("k6-history-second-bad", V2, [V1, FRAMES["bad-yaml"]])

# Review round (#278): reader and decision-9 differences reached through a
# predecessor rather than the carrier.
PC = "C" * 43 + "="
ANNOTATES = [{"headerType": "FHR", "relationship": "annotates", "checksum": PC}]


def annotates_pair(char):
    """A predecessor whose header and record carry the accession, linked to
    its carrier only by an FHR annotates checksum, and that carrier."""
    weird = {"accession": f"SYN{char}X.1", "seqcol_id": "S" * 32}
    prior = forced(
        header(
            [
                record(
                    modelVersion="1",
                    reference={"genomeReference": dict(weird), "annotates": PC},
                )
            ],
            schema=V050,
            version="1.1",
            genomeReference=dict(weird),
            derivedFrom=copy.deepcopy(ANNOTATES),
        )
    )
    metadata = header(
        [
            record(
                modelVersion="2",
                reference={"annotates": PC},
                predecessor=pointer(prior),
            )
        ],
        schema=V050,
        version="1.1",
        derivedFrom=copy.deepcopy(ANNOTATES),
    )
    del metadata["genomeReference"]
    return forced(metadata), prior


for name, char in [("nel", "\x85"), ("fs", "\x1c"), ("us", "\x1f"), ("bom", "\ufeff")]:
    data, prior = annotates_pair(char)
    mutation(f"k6-prior-accession-{name}-annotates", data, [prior])
    weird = dict(GR, accession=f"GCF{char}1")
    prior = forced(
        header(
            [record(modelVersion="1", reference={"genomeReference": dict(weird)})],
            genomeReference=dict(weird),
        )
    )
    mutation(
        f"k6-prior-accession-{name}-normal-carrier",
        carrier(header([record(modelVersion="2", predecessor=pointer(prior))])),
        [prior],
    )


def prior_with_line(line):
    return restamp(
        V1.replace(
            V1.splitlines(keepends=True)[checksum_at],
            V1.splitlines(keepends=True)[checksum_at] + line,
            1,
        )
    )


for name, prior in [
    ("nested-key", forced(header([record(modelVersion="1")], **{"x-y": {1: "a"}}))),
    ("lone-surrogate", prior_with_line(b'#~x-y: "t\\ud800"\n')),
    ("bom-value", prior_with_line("#~x-y: \ufeffa\n".encode())),
]:
    mutation(
        f"k6-prior-reader-{name}",
        carrier(header([record(modelVersion="2", predecessor=pointer(prior))])),
        [prior],
    )
for name, first, second in [
    ("1ad0", "a\u1ad0\u0323", "\u1ea1\u1ad0"),
    ("105c9", "\U000105c9", "\U000105d2\u0307"),
]:
    prior = carrier(
        header(
            [
                record(modelId=first, modelVersion="1"),
                record(modelId=second, modelVersion="1"),
            ]
        )
    )
    mutation(
        f"k6-prior-unicode-{name}",
        carrier(
            header(
                [
                    record(
                        modelId=first,
                        modelVersion="2",
                        predecessor=pointer(prior, model=first),
                    )
                ]
            )
        ),
        [prior],
    )

# Review round (#279): differences the engine's divergence marks must cover.
# ECMA-262's `.` excludes U+000D, U+2028 and U+2029; Python's only U+000A, so
# the FHGFF3 identifier pattern `^[A-Za-z0-9._-]+:.+$` decides otherwise.
for name, char in [("cr", "\r"), ("ls", "\u2028"), ("ps", "\u2029")]:
    mutation(
        f"identifier-dot-{name}",
        forced(header([record()], identifier=[f"ncbi:a{char}b"])),
    )
    prior = forced(header([record(modelVersion="1")], identifier=[f"ncbi:a{char}b"]))
    mutation(
        f"k6-prior-identifier-dot-{name}",
        carrier(header([record(modelVersion="2", predecessor=pointer(prior))])),
        [prior],
    )
# A raise after a divergence was touched: the reference reports instead.
UNREADABLE = b"##gff-version 3\n"
data, prior = annotates_pair("\x85")
mutation("k6-prior-nel-then-unreadable", data, [prior, UNREADABLE])
NEL_GR = dict(GR, accession="SYN\x85X.1")
mutation(
    "carrier-nel-then-unreadable",
    forced(
        header(
            [record(reference={"genomeReference": dict(NEL_GR)})],
            genomeReference=dict(NEL_GR),
        )
    ),
    [UNREADABLE],
)
# A `repr` that judges printability above U+00FF (Unicode-version dependent):
# U+1FAE8 (Unicode 15.0) and U+1CC00 (Unicode 16.0, unassigned in 15.1).
for name, char in [("1fae8", "\U0001fae8"), ("1cc00", "\U0001cc00")]:
    mutation(
        f"repr-identifier-{name}",
        forced(header([record()], identifier=[f"bad {char}"])),
    )
    mutation(
        f"repr-duplicate-id-{name}",
        carrier(
            header(
                [
                    record(modelId=f"m{char}"),
                    record(modelId=f"m{char}", featureId="toy-b"),
                ]
            )
        ),
    )

# Review of Tools-Python #30: numbers Python's `float` reads as another value,
# non-finite floats and integers over Python's 4,300-digit limit, in the base
# schema's integer fields (B1) and in an unconstrained key. The reference reads
# YAML numbers as Python `int` and `float`; the engine keeps exact values.
COMPLETENESS = (
    "#~completeness:\n#~  lineageDataset: insecta_odb10\n#~  total: {total}\n"
    "#~  completeSingle: {single}\n#~  completeDuplicated: 0\n#~  fragmented: 0\n"
    "#~  missing: 0\n"
)


def with_lines(text):
    """VALID with ``text`` (header lines) after its checksum line, restamped
    where the reference can compute the checksum (it cannot read an integer
    over its limit, so that header keeps its stale checksum)."""
    data = VALID.replace(lines[checksum_at], lines[checksum_at] + text.encode())
    try:
        return restamp(data)
    except Exception:  # noqa: BLE001 - an unreadable header keeps its checksum
        return data


NUMBERS = {
    "excess-precision": "0.99999999999999999999",
    "excess-precision-up": "1.00000000000000000001",
    "underflow": "1.0e-400",
    "negative-underflow": "-1.0e-400",
    "subnormal-underflow": "2.0e-324",
    "overflow": "1.0e+400",
    "overflow-max": "1.7976931348623159e+308",
    "past-2-53": "9007199254740993.0",
    "negative-zero": "-0.0",
    "inf": ".inf",
    "negative-inf": "-.inf",
    "nan": ".nan",
    # Unmarked controls: Python's `repr` of the float is the exact value.
    "one-tenth": "0.1",
    "integral-exponent": "1.0e+2",
    "max-finite": "1.7976931348623157e+308",
    "smallest-subnormal": "5.0e-324",
    "big-exact-int": "9" * 30,
}
for name, number in NUMBERS.items():
    mutation(
        f"number-total-{name}", with_lines(COMPLETENESS.format(total=number, single=1))
    )
    mutation(
        f"number-single-{name}", with_lines(COMPLETENESS.format(total=5, single=number))
    )
    mutation(f"number-free-{name}", with_lines(f"#~x-number: {number}\n"))
for name, number in {
    "decimal-4300": "9" * 4300,
    "decimal-4301": "9" * 4301,
    "negative-decimal-4301": "-" + "9" * 4301,
    "hex-3571": "0x" + "f" * 3571,
    "hex-3572": "0x" + "f" * 3572,
}.items():
    mutation(f"number-int-{name}", with_lines(f"#~x-number: {number}\n"))
    mutation(
        f"number-int-{name}-total",
        with_lines(COMPLETENESS.format(total=number, single=1)),
    )
# A predecessor with such a number.
for name, number in [
    ("inf", ".inf"),
    ("hex-3572", "0x" + "f" * 3572),
    ("underflow", "1.0e-400"),
]:
    prior = with_lines(f"#~x-number: {number}\n")
    mutation(
        f"number-prior-{name}",
        carrier(header([record(modelVersion="2", predecessor=pointer(prior))])),
        [prior],
    )

# Review of FAIR-bioHeaders-Tools#280: flow forms YAML 1.2 reads and PyYAML
# refuses or reads otherwise, key-error order and duplicate keys compared as
# Python dict keys.
for name, text in {
    "flow-long-key": "#~x-review: {" + "a" * 1025 + ": 1}\n",
    "flow-key-1024": "#~x-review: {" + "a" * 1024 + ": 1}\n",
    "flow-literal": "#~x-review: [1, |.5]\n",
    "flow-folded-value": "#~x-review: {a: >b}\n",
    "flow-question": "#~x-review: [1, 2? ]\n",
    "flow-question-adjacent": "#~x-review: [?x]\n",
    "flow-empty-key": "#~x-review: {: b}\n",
    "flow-empty-key-sequence": "#~x-review: [1, : 2.5]\n",
    "flow-multiline-key": "#~x-review: [1, {a\n#~: b}]\n",
    "flow-error-before-tag": "#~x-review: [15, {a: :!x b}]\n",
    "block-empty-key-entry": "#~x-review:\n#~- : a\n",
    "block-empty-key-entry-bare": "#~x-review:\n#~- :\n",
    "block-empty-key-nested-entry": "#~x-review:\n#~- - : a\n",
    "block-empty-key-explicit-value": "#~x-review:\n#~  ? a\n#~  : : b\n",
    "block-empty-key-indentless": "#~x-review: \n#~  k:\n#~  - : a\n",
    "block-explicit-key-paired": "#~x-review:\n#~  ? a\n#~  : b\n",
    "nested-key-then-root-key": "#~x-review: {1: 2}\n#~1: w\n",
    "duplicate-float-keys": "#~x-review: {0.99999999999999999999: 1, 1: 2}\n",
    "duplicate-nan-keys": "#~x-review: {.nan: 1, .nan: 2}\n",
    "duplicate-rounded-keys": "#~x-review: {9007199254740993.0: 1, 9007199254740992.0: 2}\n",
    "distinct-int-float-keys": "#~x-review: {9007199254740993: 1, 9007199254740992.0: 2}\n",
}.items():
    mutation(f"yaml-{name}", with_lines(text))

# --- the lane itself ---------------------------------------------------------

for enabled in (None, "0", "", "1", "true", "YES", " on ", "enabled", "2"):
    for contract in (None, "0.1", "draft"):
        result = run(VALID, contract=contract, enabled=enabled)
        ENTRIES.append(
            {
                "id": f"lane/enabled={enabled!r}@{contract}",
                "family": "lane",
                "contract": contract,
                "enabled": enabled,
                "input": blob(VALID),
                "predecessors": [],
                **result,
            }
        )
for contract in ("", " 0.1 ", " draft", "0.2", "DRAFT", "1", "native", "0.1.0"):
    result = run(VALID, contract=contract)
    ENTRIES.append(
        {
            "id": f"lane/contract={contract!r}",
            "family": "lane",
            "contract": contract,
            "enabled": "1",
            "input": blob(VALID),
            "predecessors": [],
            **result,
        }
    )

ids = [entry["id"] for entry in ENTRIES]
assert len(ids) == len(set(ids)), "duplicate entry ids"

# --- compaction --------------------------------------------------------------
#
# What is constant for a contract selection (the contract row, the disclosure,
# the label, the feature reason and the historical replay warning) is recorded
# once under "selections"; an entry names its selection and states only what
# differs. Rule evidence omits the initial not-run state and writes a standard
# pass as "pass". The report text is kept for the toolkit and lane families;
# for every other entry the generator asserts that the text is `render` of the
# layers (a copy of FHGMReport.lines), so the omitted text adds nothing.

NOT_RUN_RULE = {"status": fhgm.NOT_RUN, "reason": "prerequisite not met"}
STANDARD_PASS = {
    "K1": "transport evaluated",
    "K2": "all record shapes evaluated",
    "K3": "all model identities evaluated",
    "K4": "complete inventory evaluated",
    "K5": "all references compared",
    "K6": "selected-file revision claims evaluated",
}
CONSTANT = ("contract", "disclosure", "feature_reason")


def render(layers, label):
    records = "unread" if layers["records"] is None else str(layers["records"])
    out = [
        f"{label}: model result: {layers['model']}"
        + (f" ({layers['rule']}): {layers['reason']}" if layers["reason"] else ""),
        f"{label}: released FHGFF3 header: {layers['header']}",
        f"{label}: file checksum: {layers['checksum']}",
        f"{label}: GFF3 feature syntax/biology: {layers['feature']} "
        f"- {layers['feature_reason']}",
        f"{label}: base: {layers['base'] or 'not selected'}"
        + (f" (sha256 {layers['base_sha256']})" if layers["base_sha256"] else ""),
        f"{label}: records: {records}; prior snapshots supplied: {layers['history']}",
    ]
    for pointer in layers["pointers"]:
        out.append(
            f"{label}: model {pointer['modelId']!r} predecessor is "
            f"{pointer['verdict']}: {pointer['detail']}"
        )
    if layers["pointers"]:
        out.append(
            f"{label}: a resolvable pointer identifies a predecessor "
            "record; it never asserts curator acceptance"
        )
    if layers["disclosure"]:
        out.append(f"{label}: {layers['disclosure']}")
    return "\n".join(out)


def compact_rules(rules):
    out = {}
    for rule, value in rules.items():
        if value == NOT_RUN_RULE:
            continue
        if value == {"status": fhgm.PASS, "reason": STANDARD_PASS[rule]}:
            out[rule] = "pass"
        else:
            out[rule] = value
    return out


SELECTIONS = {}
for entry in ENTRIES:
    if "layers" not in entry:
        continue
    layers = entry["layers"]
    name = "native" if layers["contract"]["status"] == "released" else "draft"
    label = "FHGM model 0.1" if name == "native" else "FHGM draft lane"
    constant = {key: layers[key] for key in CONSTANT}
    constant["label"] = label
    if name == "draft":
        constant["warnings"] = entry["warnings"]
    SELECTIONS.setdefault(name, constant)
    assert SELECTIONS[name] == constant, entry["id"]
for entry in ENTRIES:
    if "layers" in entry:
        layers = entry["layers"]
        name = "native" if layers["contract"]["status"] == "released" else "draft"
        selection_row = SELECTIONS[name]
        entry["selection"] = name
        assert entry["text"] == render(layers, selection_row["label"]), entry["id"]
        for key in CONSTANT:
            del layers[key]
        layers["rules"] = compact_rules(layers["rules"])
        for snapshot in layers["snapshots"]:
            snapshot["rules"] = compact_rules(snapshot["rules"])
        if entry["family"] not in ("toolkit", "lane"):
            del entry["text"]
    if not entry["warnings"]:
        del entry["warnings"]
    elif entry["warnings"] == SELECTIONS["draft"]["warnings"]:
        entry["warnings"] = "selection"


def git(*args, cwd):
    return subprocess.run(
        ["git", *args], cwd=cwd, capture_output=True, text=True, check=True
    ).stdout.strip()


manifest = {
    "description": "Tools-Python bioheaders.fhgm.check_models parity (Tools#214 W6 slice C); "
    "generated by specs/014-w6-fhgm-k-rules/parity/generate_fhgm_parity.py",
    "reference": {
        "repository": "FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python",
        "commit": git("rev-parse", "HEAD", cwd=REFERENCE),
        "python": sys.version.split()[0],
        "pyyaml": yaml.__version__,
        "jsonschema": __import__("importlib.metadata").metadata.version("jsonschema"),
        "rfc3987": __import__("importlib.metadata").metadata.version("rfc3987"),
        "unicodedata": __import__("unicodedata").unidata_version,
    },
    "suite": {
        "repository": "FAIR-bioHeaders/FHGM-Specification",
        "commit": git("rev-parse", "HEAD", cwd=SPEC),
        "manifestSha256": sha256(MANIFEST_BYTES),
        "files": dict(sorted(SUITE_FILES.items())),
    },
    "selections": SELECTIONS,
    "count": len(ENTRIES),
    "entries": ENTRIES,
    "blobs": dict(sorted(BLOBS.items())),
}
Path(options.output).write_text(
    json.dumps(manifest, indent=1, ensure_ascii=True) + "\n"
)
print(len(ENTRIES), "entries,", len(BLOBS), "blobs")
