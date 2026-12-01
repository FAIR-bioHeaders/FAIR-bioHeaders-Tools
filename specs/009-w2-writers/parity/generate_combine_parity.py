"""Generate the combine byte-parity manifest from the Python reference.

Not run in CI. Run once against a Tools-Python checkout (the reference) and the
two pinned specification corpora, then commit the JSON it writes. The Rust lane
(`crates/fair-bioheaders-tools/tests/combine_parity.rs`) only reads the manifest
and the corpus bytes it digests.

usage: python generate_combine_parity.py REFERENCE_CHECKOUT TOOLS_CHECKOUT \
           SPEC_34BBE21A SPEC_V060 OUTPUT_JSON

Each entry is one reference `bioheaders combine METADATA SEQUENCE -o OUT` run
(`cli._combine`, the installed CLI's code path, in-process): the output's
SHA-256, its length and the stamped checksum, or the reference's error message.
Two families of entries:

* restamp: every file of the strip-parity manifest is combined with itself as
  the metadata (its own header is read, the file is stripped and restamped);
* metadata: every YAML/JSON metadata file of the corpora and the toolkit's test
  data and examples is combined with fixed base sequences of each kind.
"""

import argparse
import contextlib
import hashlib
import io
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

parser = argparse.ArgumentParser()
for name in ("reference", "tools", "spec_34bbe21a", "spec_v060", "output"):
    parser.add_argument(name)
options = parser.parse_args()
sys.path.insert(0, options.reference)
os.environ.pop("BIOHEADERS_ENGINE", None)

import yaml  # noqa: E402
from jsonschema import ValidationError  # noqa: E402

from bioheaders import cli  # noqa: E402

ROOTS = {
    "{REPO}": Path(options.tools),
    "{CORP}/spec-34bbe21a": Path(options.spec_34bbe21a),
    "{CORP}/spec-v060": Path(options.spec_v060),
}


def resolve(rel):
    for token, root in ROOTS.items():
        if rel.startswith(token + "/"):
            return root / rel[len(token) + 1 :]
    raise ValueError(rel)


def relative(path):
    path = Path(path).resolve()
    for token, root in ROOTS.items():
        try:
            return f"{token}/{path.relative_to(root.resolve()).as_posix()}"
        except ValueError:
            continue
    raise ValueError(path)


def sha256(data):
    return hashlib.sha256(data).hexdigest()


class Args:
    def __init__(self, metadata, sequence, output):
        self.metadata, self.sequence, self.output = metadata, sequence, output


def run(metadata_rel, sequence_rel, kind):
    metadata, sequence = resolve(metadata_rel), resolve(sequence_rel)
    entry = {
        "metadata": metadata_rel,
        "metadata_sha256": sha256(metadata.read_bytes()),
        "sequence": sequence_rel,
        "sequence_sha256": sha256(sequence.read_bytes()),
        "kind": kind,
    }
    try:
        entry["metadata_format"] = cli.file_format(str(metadata))
    except ValueError:
        return None
    if entry["metadata_format"] not in ("yaml", "json", "fasta", "gfa", "gff3"):
        return None  # JSON-LD and HTML metadata are W4.
    with tempfile.TemporaryDirectory() as directory:
        output = os.path.join(directory, "out")
        stderr = io.StringIO()
        try:
            with (
                contextlib.redirect_stderr(stderr),
                contextlib.redirect_stdout(io.StringIO()),
            ):
                cli._combine(Args(str(metadata), str(sequence), output), kind)
        except Exception as error:  # noqa: BLE001 - the reference's error is the datum
            # The message the CLI prints (cli._run): a schema error through
            # validation_message, anything else as str(error).
            if isinstance(error, ValidationError):
                entry["error"] = cli.validation_message(error)
                entry["error_path"] = error.json_path
            else:
                entry["error"] = str(error)
            entry["error_type"] = type(error).__name__
            return entry
        data = Path(output).read_bytes()
    entry["output_sha256"] = sha256(data)
    entry["output_bytes"] = len(data)
    marker = (b";~" if kind == "fasta" else b"#~") + b"checksum: "
    for line in data.splitlines():
        if line.startswith(marker):
            entry["checksum"] = line[len(marker) :].decode("ascii")
            break
    # The CLI's warning lines (`TYPE: warning: message`), in order.
    warnings = [line for line in stderr.getvalue().splitlines() if line]
    if warnings:
        entry["warnings"] = warnings
    return entry


def metadata_candidates():
    roots = [
        Path(options.spec_34bbe21a) / "conformance",
        Path(options.spec_34bbe21a) / "examples",
        Path(options.spec_34bbe21a) / "tests" / "fixtures",
        Path(options.spec_34bbe21a) / "drafts",
        Path(options.spec_v060) / "conformance",
        Path(options.spec_v060) / "examples",
        Path(options.spec_v060) / "tests" / "fixtures",
        Path(options.tools) / "tests",
        Path(options.tools) / "examples",
    ]
    seen = set()
    for root in roots:
        for path in sorted(root.rglob("*")):
            if not path.is_file() or path.suffix.lower() not in (
                ".json",
                ".yaml",
                ".yml",
            ):
                continue
            data = path.read_bytes()
            if len(data) > 1 << 20 or sha256(data) in seen:
                continue
            # Metadata records only: an object with a schema or schemaVersion
            # key, or any file under a conformance directory (error vectors).
            keep = "conformance" in path.parts
            if not keep:
                try:
                    loaded = (json.loads if path.suffix == ".json" else yaml.safe_load)(
                        data
                    )
                except Exception:  # noqa: BLE001
                    continue
                keep = isinstance(loaded, dict) and (
                    "schema" in loaded or "schemaVersion" in loaded
                )
            if keep:
                seen.add(sha256(data))
                yield relative(path)


BASES = {
    "fasta": [
        "{CORP}/spec-34bbe21a/conformance/valid/fasta-lf.fhr.fasta",
        "{CORP}/spec-34bbe21a/conformance/valid/fasta-crlf.fhr.fasta",
    ],
    "gfa": ["{CORP}/spec-34bbe21a/conformance/valid/gfa-crlf.fhr.gfa"],
    "gff3": [
        "{CORP}/spec-34bbe21a/conformance/valid/fhgff3-minimal-reference-link.fhgff3.gff3"
    ],
}


def main():
    strip = json.loads(
        (
            Path(options.tools)
            / "crates/fair-bioheaders-tools/tests/corpus/strip-parity.json"
        ).read_text()
    )
    entries = []
    for item in strip["entries"]:
        entry = run(item["file"], item["file"], item["kind"])
        if entry is not None:
            entry["family"] = "restamp"
            entries.append(entry)
    for metadata in metadata_candidates():
        for kind, bases in BASES.items():
            for base in bases:
                entry = run(metadata, base, kind)
                if entry is not None:
                    entry["family"] = "metadata"
                    entries.append(entry)
    commit = subprocess.run(
        ["git", "-C", options.reference, "rev-parse", "HEAD"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    import yaml as pyyaml

    manifest = {
        "reference": {
            "repository": "FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python",
            "commit": commit,
            "pyyaml": pyyaml.__version__,
            "python": sys.version.split()[0],
            "code_path": "bioheaders.cli._combine (bioheaders combine METADATA SEQUENCE -o OUT)",
        },
        "count": len(entries),
        "entries": entries,
    }
    Path(options.output).write_text(
        json.dumps(manifest, indent=1, sort_keys=True) + "\n"
    )
    ok = sum("error" not in e for e in entries)
    print(
        f"{len(entries)} entries: {ok} outputs, {len(entries) - ok} errors",
        file=sys.stderr,
    )


main()
