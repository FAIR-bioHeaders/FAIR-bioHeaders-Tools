"""Generate the genomeReference (spec 007 D-08) parity manifest.

Not run in CI. Run once against a Tools-Python checkout (the reference), this
Tools checkout and the two pinned specification corpora, then commit the
JSON it writes. The Rust lane
(`crates/fair-bioheaders-tools/tests/genome_reference_parity.rs`) reads only
the manifest and the corpus bytes it digests.

usage: python -I generate_genome_reference_parity.py REFERENCE_CHECKOUT \
           TOOLS_CHECKOUT SPEC_34BBE21A SPEC_V060 OUTPUT_JSON

Each entry is one reference call
`cli.genome_reference_result(reference, [(path,) + cli._parent(path) for
path in parents])`, which is what `bioheaders verify-links` prints as
`genomeReference <accession>: <status> (<detail>)`: the status, the detail
and the matched paths, or the exception (type and `str`, and for a PyYAML
error its full class as `yaml_class`). Every parent is
written to its label in a scratch directory that is the working directory,
so every path in a message is the label the engine is given.

It also records `reads`: each pooled file as `cli._parent(path)` reads it,
which `verify-links` lists and the engine's parent rows (`ParentRow::reference`)
report.

Inputs:

* `genomes`: a fixed pool of parents (embedded as base64): FHR genomes with
  and without `seqcol_id`, matching and differing IDs and accessions, every
  `accessionID` shape (object, empty, falsy, string, list, a numeric or null
  name), a non-string `seqcol_id`, FHP, legacy-schema, unknown-schema and
  FHGFF3 parents, plain FASTA, gzip, unsupported names, and unreadable
  framing, gzip and YAML;
* `references`: `genomeReference` values: matching and differing SeqCol IDs
  and accessions, numeric accessions, missing keys, and truthy non-objects;
* entries: every reference with no parent and with each pool parent alone,
  and seeded combinations of two to four parents (repeats included) with
  every reference; and every FASTA of the two corpora's `conformance/valid`
  directories as a parent alone and beside a matching genome.
"""

import argparse
import base64
import contextlib
import gzip
import hashlib
import io
import json
import random
import subprocess
import sys
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser()
for name in ("reference", "tools", "spec_34bbe21a", "spec_v060", "output"):
    parser.add_argument(name)
options = parser.parse_args()
sys.path.insert(0, options.reference)

import yaml  # noqa: E402

from bioheaders import cli  # noqa: E402
from bioheaders import fhr  # noqa: E402

ROOTS = {
    "{REPO}": Path(options.tools),
    "{CORP}/spec-34bbe21a": Path(options.spec_34bbe21a),
    "{CORP}/spec-v060": Path(options.spec_v060),
}
SEQCOL = "aVzHaGFlUDUNF2IEmNdzS_A8lCY0LFeE"
OTHER = "differentdigestdifferentdigest00"
ACCESSION = "GCF_000001405.40"
PLACEHOLDER = "0" * 43 + "="


def relative(path):
    path = Path(path).resolve()
    for token, root in ROOTS.items():
        try:
            return f"{token}/{path.relative_to(root.resolve()).as_posix()}"
        except ValueError:
            continue
    raise ValueError(path)


def stamp_fasta(data):
    try:
        scan = cli.SequenceScan(cli.read_chunks(io.BytesIO(data)), "fasta")
        computed = scan.checksum()
    except Exception:  # noqa: BLE001
        return data
    line = scan.checksum_line
    value = line[2:].split(b":", 1)[1].strip()
    return data.replace(line, line.replace(value, computed.encode()), 1)


def genomes():
    """The parent pool: (label, bytes)."""
    base = (Path(options.reference) / "examples/example.fhr.fasta").read_bytes()
    lines = base.splitlines(keepends=True)
    head = [line for line in lines if line.startswith(b";~")]
    body = b"".join(line for line in lines if not line.startswith(b";~"))
    meta = yaml.safe_load("\n".join(line[2:].decode().rstrip("\n") for line in head))
    meta.pop("seqcol_id", None)
    meta["checksum"] = PLACEHOLDER

    def fasta(**changes):
        data = fhr()
        data.__dict__.update(dict(meta, **changes))
        return stamp_fasta(data.output_fasta().encode() + body)

    with_id = {"seqcol_id": SEQCOL}
    gff3 = (
        Path(options.reference) / "examples/fhgff3/annotation.fhgff3.gff3"
    ).read_bytes()
    out = [
        ("plain.fhr.fa", fasta()),
        ("match.fhr.fa", fasta(**with_id)),
        ("match-copy.fhr.fasta", fasta(**with_id)),
        ("other.fhr.fa", fasta(seqcol_id=OTHER)),
        ("acc-match.fhr.fa", fasta(**with_id, accessionID={"name": ACCESSION})),
        ("acc-differs.fhr.fa", fasta(**with_id, accessionID={"name": "GCF_1.1"})),
        ("acc-number.fhr.fa", fasta(**with_id, accessionID={"name": 40})),
        ("acc-null-name.fhr.fa", fasta(**with_id, accessionID={"name": None})),
        ("acc-empty.fhr.fa", fasta(**with_id, accessionID={})),
        ("acc-zero.fhr.fa", fasta(**with_id, accessionID=0)),
        ("acc-text.fhr.fa", fasta(**with_id, accessionID=ACCESSION)),
        ("acc-list.fhr.fa", fasta(**with_id, accessionID=[ACCESSION])),
        ("seqcol-number.fhr.fa", fasta(seqcol_id=5)),
        ("seqcol-null.fhr.fa", fasta(seqcol_id=None)),
        (
            "protein.fhp.fa",
            fasta(**with_id, schema="https://w3id.org/fair-bioheaders/fhp/v0.4.0"),
        ),
        ("legacy.fhr.fa", fasta(**with_id, schema="https://example.org/fhr.json")),
        ("unknown.fhr.fa", fasta(**with_id, schema="https://example.org/s.json")),
        ("match.fhr.fa.gz", gzip.compress(fasta(**with_id), mtime=0)),
        ("no-header.fa", b">chr1\nACGT\n"),
        ("genome.txt", fasta(**with_id)),
        ("annotation.gff3", gff3),
        ("empty.fa", b""),
        ("bad-gzip.fhr.fa.gz", b"\x1f\x8b\x08\x00garbage"),
        ("bad-yaml.fhr.fa", b";~a: b: c\n" + fasta(**with_id)),
        ("bad-framing.fhr.fa", b"ACGT\n" + fasta(**with_id)),
    ]
    return out


def refused(match):
    """Review of Tools-Python #30: genomes whose header the reference's reader
    refuses (`_parent` gives a reason, so the genome is not compared) and the
    engine's reader accepts, and the controls beside them: (label, bytes),
    each `match` (a matching genome) with one more header line."""
    out = []
    for label, line in [
        ("int-4300.fhr.fa", "x-junk: " + "9" * 4300),
        ("int-4301.fhr.fa", "x-junk: " + "9" * 4301),
        ("int-negative-4301.fhr.fa", "x-junk: -" + "9" * 4301),
        ("hex-3571.fhr.fa", "x-junk: 0x" + "f" * 3571),
        ("hex-3572.fhr.fa", "x-junk: 0x" + "f" * 3572),
        ("inf.fhr.fa", "x-junk: .inf"),
        ("nan.fhr.fa", "x-junk: .nan"),
        ("overflow.fhr.fa", "x-junk: 1.0e+400"),
        ("underflow.fhr.fa", "x-junk: 1.0e-400"),
        ("nested-int-key.fhr.fa", "x-junk: {1: x}"),
        ("line-separator.fhr.fa", "x-junk: a\u2028b"),
        ("next-line.fhr.fa", "x-junk: a\x85b"),
        ("invalid-utf8.fhr.fa", None),
        # Review of FAIR-bioHeaders-Tools#280: flow forms YAML 1.2 reads and
        # PyYAML refuses or reads otherwise, key-error order, duplicate keys
        # equal as Python dict keys.
        ("flow-long-key.fhr.fa", "x-junk: {" + "a" * 1025 + ": 1}"),
        ("flow-key-1024.fhr.fa", "x-junk: {" + "a" * 1024 + ": 1}"),
        ("flow-literal.fhr.fa", "x-junk: [1, |.5]"),
        ("flow-folded-value.fhr.fa", "x-junk: {a: >b}"),
        ("flow-question.fhr.fa", "x-junk: [1, 2? ]"),
        ("flow-question-adjacent.fhr.fa", "x-junk: [?x]"),
        ("flow-empty-key.fhr.fa", "x-junk: {: b}"),
        ("flow-empty-key-sequence.fhr.fa", "x-junk: [1, : 2.5]"),
        ("flow-multiline-key.fhr.fa", "x-junk: [1, {a\n: b}]"),
        # Second review: a `:` after a block indicator has no key.
        ("block-empty-key-entry.fhr.fa", "x-junk:\n- : a"),
        ("block-empty-key-entry-bare.fhr.fa", "x-junk:\n- :"),
        ("block-empty-key-nested-entry.fhr.fa", "x-junk:\n- - : a"),
        ("block-empty-key-explicit-value.fhr.fa", "x-junk:\n  ? a\n  : : b"),
        ("block-empty-key-indentless.fhr.fa", "x-junk: \n  k:\n  - : a"),
        ("block-explicit-key-paired.fhr.fa", "x-junk:\n  ? a\n  : b"),
        ("nested-key-then-root-key.fhr.fa", "x-junk: {1: 2}\n1: w"),
        ("duplicate-float-keys.fhr.fa", "x-junk: {0.99999999999999999999: 1, 1: 2}"),
        ("duplicate-nan-keys.fhr.fa", "x-junk: {.nan: 1, .nan: 2}"),
        (
            "distinct-int-float-keys.fhr.fa",
            "x-junk: {9007199254740993: 1, 9007199254740992.0: 2}",
        ),
    ]:
        extra = (
            b";~x-junk: \xff\n"
            if line is None
            else (";~" + line.replace("\n", "\n;~") + "\n").encode()
        )
        out.append((label, extra + match))
    return out


REFERENCES = [
    {"accession": ACCESSION, "seqcol_id": SEQCOL},
    {"accession": ACCESSION, "seqcol_id": OTHER},
    {"accession": "GCF_1.1", "seqcol_id": SEQCOL},
    {"seqcol_id": SEQCOL},
    {"accession": ACCESSION},
    {"accession": 40, "seqcol_id": SEQCOL},
    {"accession": 40.0, "seqcol_id": SEQCOL},
    {"accession": "40", "seqcol_id": SEQCOL},
    {"accession": None, "seqcol_id": SEQCOL},
    {"seqcol_id": 5},
    "text",
    [1],
    5,
    True,
]


def call(reference, parents):
    """One reference call; `parents` is a list of (label, bytes)."""
    with tempfile.TemporaryDirectory() as directory, contextlib.chdir(directory):
        for label, data in parents:
            Path(label).parent.mkdir(parents=True, exist_ok=True)
            Path(label).write_bytes(data)
        try:
            rows = [(label,) + cli._parent(label) for label, _ in parents]
            status, detail, matched = cli.genome_reference_result(reference, rows)
        except Exception as error:  # noqa: BLE001 - the reference's error is the datum
            raises = {"type": type(error).__name__, "message": str(error)}
            if isinstance(error, yaml.YAMLError):
                # The exact PyYAML class, which the Rust lane pins by count.
                raises["yaml_class"] = (
                    f"{type(error).__module__}.{type(error).__qualname__}"
                )
            return {"raises": raises}
    return {"status": status, "detail": detail, "matched": list(matched)}


def read(label, data):
    """`cli._parent(label)` for one file: the reference's `(checksum, header
    type, reason, metadata)` as a list, or the exception it raises."""
    with tempfile.TemporaryDirectory() as directory, contextlib.chdir(directory):
        Path(label).write_bytes(data)
        try:
            computed, found, reason, metadata = cli._parent(label)
        except Exception as error:  # noqa: BLE001 - the reference's error is the datum
            raises = {"type": type(error).__name__, "message": str(error)}
            if isinstance(error, yaml.YAMLError):
                raises["yaml_class"] = (
                    f"{type(error).__module__}.{type(error).__qualname__}"
                )
            return {"raises": raises}
    return {"parent": [computed, found, reason, metadata]}


def main():
    pool = genomes()
    by_label = dict(pool)
    entries = []
    for index, reference in enumerate(REFERENCES):
        entries.append({"reference": index, "parents": [], **call(reference, [])})
        for label, data in pool:
            entry = {"reference": index, "parents": [label]}
            entries.append({**entry, **call(reference, [(label, data)])})
    extra = refused(by_label["match.fhr.fa"])
    for label, data in extra:
        for parents in (
            [(label, data)],
            [(label, data), ("match.fhr.fa", by_label["match.fhr.fa"])],
        ):
            entries.append(
                {
                    "reference": 0,
                    "parents": [label for label, _ in parents],
                    **call(REFERENCES[0], parents),
                }
            )
    rng = random.Random(20261203)
    labels = [label for label, _ in pool]
    for _ in range(400):
        chosen = [rng.choice(labels) for _ in range(rng.randint(2, 4))]
        chosen = list(dict.fromkeys(chosen)) if rng.random() < 0.8 else chosen
        if len(set(chosen)) != len(chosen):
            # Repeats need distinct files: the same bytes under a second label.
            seen, renamed = set(), []
            for label in chosen:
                while label in seen:
                    label = "again/" + label
                seen.add(label)
                renamed.append(label)
            chosen = renamed
        index = rng.randrange(len(REFERENCES))
        parents = [(label, by_label[label.split("/")[-1]]) for label in chosen]
        entries.append(
            {"reference": index, "parents": chosen, **call(REFERENCES[index], parents)}
        )
    files = []
    for token in ("{CORP}/spec-v060", "{CORP}/spec-34bbe21a"):
        for path in sorted((ROOTS[token] / "conformance/valid").glob("*")):
            plain = path.name[:-3] if path.name.endswith(".gz") else path.name
            if Path(plain).suffix.lower() in (".fa", ".fasta", ".fna", ".faa"):
                files.append(path)
    for number, path in enumerate(files):
        data = path.read_bytes()
        label = f"corpus{number}-{path.name}"
        corpus = {"file": relative(path), "sha256": hashlib.sha256(data).hexdigest()}
        for parents in (
            [(label, data)],
            [(label, data), ("match.fhr.fa", by_label["match.fhr.fa"])],
        ):
            entries.append(
                {
                    "reference": 0,
                    "parents": [label for label, _ in parents],
                    "corpus": {label: corpus},
                    **call(REFERENCES[0], parents),
                }
            )

    def commit(root):
        return subprocess.run(
            ["git", "-C", str(root), "rev-parse", "HEAD"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()

    manifest = {
        "reference": {
            "repository": "FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python",
            "commit": commit(options.reference),
            "python": sys.version.split()[0],
            "pyyaml": yaml.__version__,
            "code_path": "bioheaders.cli.genome_reference_result(reference, [(path,) + cli._parent(path) ...])",
            "corpora": {
                "spec-34bbe21a": commit(ROOTS["{CORP}/spec-34bbe21a"]),
                "spec-v060": commit(ROOTS["{CORP}/spec-v060"]),
            },
        },
        "genomes": {
            label: base64.b64encode(data).decode("ascii")
            for label, data in pool + extra
        },
        # Each pooled file as the reference reads it (`_parent`), which
        # `verify-links` lists and the engine's parent rows report.
        "reads": {label: read(label, data) for label, data in pool + extra},
        "references": REFERENCES,
        "count": len(entries),
        "entries": entries,
    }
    Path(options.output).write_text(
        json.dumps(manifest, indent=1, sort_keys=True, ensure_ascii=True) + "\n"
    )
    from collections import Counter

    print(
        f"{len(entries)} entries:",
        dict(Counter(e.get("status") or e["raises"]["type"] for e in entries)),
        file=sys.stderr,
    )


main()
