"""Generate the convert byte-parity manifest from the Python reference.

Not run in CI. Each entry is one reference `bioheaders convert INPUT OUTPUT`
run (`cli._convert`, in-process) from a metadata file or a sequence file's
header to YAML, JSON, FASTA, GFA or GFF3: the output's SHA-256 and length, or
the reference's message (`validation_message` for a schema error, as the CLI
prints it). Inputs: every file of the strip-parity manifest and every YAML/JSON
metadata file the combine generator uses. An input the reference cannot read
gets one entry (the failure does not depend on the output form).

usage: python generate_convert_parity.py REFERENCE_CHECKOUT TOOLS_CHECKOUT \
           SPEC_34BBE21A SPEC_V060 OUTPUT_JSON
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
sys.path.insert(0, str(Path(__file__).parent))
os.environ.pop("BIOHEADERS_ENGINE", None)

import yaml  # noqa: E402
from jsonschema import ValidationError  # noqa: E402

from bioheaders import cli  # noqa: E402

ROOTS = {
    "{REPO}": Path(options.tools),
    "{CORP}/spec-34bbe21a": Path(options.spec_34bbe21a),
    "{CORP}/spec-v060": Path(options.spec_v060),
}
FORMS = {
    "yaml": ".yaml",
    "json": ".json",
    "fasta": ".fasta",
    "gfa": ".gfa",
    "gff3": ".gff3",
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
    def __init__(self, source, output):
        self.input, self.output = source, output
        self.input_format = self.output_format = None
        self.export_context = None
        self.jsonld_profile = "canonical"
        self.ignore_unknown_terms = False


def message(error):
    if isinstance(error, ValidationError):
        return cli.validation_message(error)
    return str(error)


def run(rel, form):
    source = resolve(rel)
    with tempfile.TemporaryDirectory() as directory:
        output = os.path.join(directory, "out" + FORMS[form])
        stderr = io.StringIO()
        try:
            with contextlib.redirect_stderr(stderr):
                cli._convert(Args(str(source), output))
        except Exception as error:  # noqa: BLE001 - the reference's error is the datum
            return {"error": message(error), "error_type": type(error).__name__}
        data = Path(output).read_bytes()
    entry = {"output_sha256": sha256(data), "output_bytes": len(data)}
    # The CLI's warning lines (`TYPE: warning: message`), in order.
    warnings = [line for line in stderr.getvalue().splitlines() if line]
    if warnings:
        entry["warnings"] = warnings
    return entry


def inputs():
    strip = json.loads(
        (
            Path(options.tools)
            / "crates/fair-bioheaders-tools/tests/corpus/strip-parity.json"
        ).read_text()
    )
    seen = set()
    for item in strip["entries"]:
        yield item["file"]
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


def main():
    entries = []
    for rel in inputs():
        source = resolve(rel)
        try:
            source_format = cli.file_format(str(source))
        except ValueError:
            continue
        if source_format not in FORMS:
            continue  # JSON-LD and HTML are W4.
        base = {
            "input": rel,
            "input_sha256": sha256(source.read_bytes()),
            "input_format": source_format,
        }
        try:
            cli.read_metadata(str(source))
            readable = True
        except Exception:  # noqa: BLE001
            readable = False
        for form in FORMS if readable else ["yaml"]:
            entry = dict(base, output_format=form)
            entry.update(run(rel, form))
            entries.append(entry)
    commit = subprocess.run(
        ["git", "-C", options.reference, "rev-parse", "HEAD"],
        capture_output=True,
        text=True,
        check=True,
    ).stdout.strip()
    manifest = {
        "reference": {
            "repository": "FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python",
            "commit": commit,
            "pyyaml": yaml.__version__,
            "python": sys.version.split()[0],
            "code_path": "bioheaders.cli._convert (bioheaders convert INPUT OUTPUT)",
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
