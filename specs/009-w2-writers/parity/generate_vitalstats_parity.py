"""Generate the vitalStats parity manifest from the Python reference.

Not run in CI. Each entry is the reference's
`metadata.fasta_stats(cli._stripped(path, "fasta"))` (what
`bioheaders metadata --stats-from FASTA` computes): the statistics with
`gcContent` as Python's `repr` of the float, the warnings, or the error
message. Inputs: every FASTA of the strip-parity manifest, every FASTA in the
toolkit's tests/ and examples/, and deterministic synthetic FASTA (N runs,
case, IUPAC codes, comments, CR/CRLF, empty records, long names, invalid
bytes, and names and stray bytes Python's `repr` escapes) embedded in the
manifest as base64.

usage: python generate_vitalstats_parity.py REFERENCE_CHECKOUT TOOLS_CHECKOUT \
           SPEC_34BBE21A SPEC_V060 OUTPUT_JSON
"""

import argparse
import base64
import hashlib
import io
import json
import random
import subprocess
import sys
from pathlib import Path

parser = argparse.ArgumentParser()
for name in ("reference", "tools", "spec_34bbe21a", "spec_v060", "output"):
    parser.add_argument(name)
options = parser.parse_args()
sys.path.insert(0, options.reference)

from bioheaders import cli, metadata  # noqa: E402

ROOTS = {
    "{REPO}": Path(options.tools),
    "{CORP}/spec-34bbe21a": Path(options.spec_34bbe21a),
    "{CORP}/spec-v060": Path(options.spec_v060),
}
FASTA = (".fa", ".fasta", ".fas", ".fna")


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


def compute(source):
    if isinstance(source, bytes):
        chunks = cli.strip_parts(cli.read_chunks(io.BytesIO(source)), "fasta")
    else:
        chunks = cli._stripped(source, "fasta")
    try:
        stats, warnings = metadata.fasta_stats(chunks)
    except Exception as error:  # noqa: BLE001 - the reference's error is the datum
        return {"error": str(error)}
    stats = dict(stats)
    if "gcContent" in stats:
        stats["gcContent"] = repr(stats["gcContent"])
    return {"stats": stats, "warnings": warnings}


def synthetic():
    rng = random.Random(20261130)
    pieces = [b"A", b"C", b"G", b"T", b"U", b"N", b"n", b"a", b"c", b"g", b"t"]
    pieces += [b"R", b"y", b"S", b"w", b"K", b"m", b"B", b"d", b"H", b"v"]
    for case in range(300):
        records = []
        ending = rng.choice([b"\n", b"\r\n", b"\r"])
        for _ in range(rng.randint(0, 8)):
            name = b">" + rng.choice(
                [b"", b"chr1", b" lead", b"r" * 300, b"caf\xc3\xa9 x", b"\xff\xfe"]
            )
            lines = [name]
            if rng.random() < 0.2:
                lines.append(b";comment " + rng.choice([b"x", b">not a record"]))
            for _ in range(rng.randint(0, 5)):
                width = rng.randint(0, 70)
                line = b"".join(
                    (
                        rng.choice(pieces)
                        if rng.random() > 0.1
                        else b"N" * rng.randint(1, 30)
                    )
                    for _ in range(width)
                )
                if rng.random() < 0.05:
                    line += b" \t"
                lines.append(line)
            records.append(ending.join(lines))
        data = ending.join(records) + (ending if rng.random() < 0.8 else b"")
        roll = rng.random()
        if roll < 0.04:
            data = data + ending + b">bad" + ending + b"ACGTX"
        elif roll < 0.06:
            data = b"ACGT" + ending + data
        elif roll < 0.07:
            data = b"BZh91AY" + data
        elif roll < 0.08:
            data = data + ending + b">z" + ending + b"AC\x80"
        yield data


def printable_cases():
    """Stray bytes and record names whose Python `repr` escapes characters
    `str.isprintable` rejects (NBSP, soft hyphen, separators, format,
    private-use and unassigned code points), in errors and warnings."""
    for byte in [0xA0, 0xAD, 0x85, 0x9F, 0xFF, 0x7F, 0x1B, 0x00]:
        yield b">r\nAC" + bytes([byte]) + b"GT\n"
    names = [
        "nbsp\u00a0x",
        "soft\u00adhyphen",
        "line\u2028sep",
        "para\u2029sep",
        "zero\u200bwidth",
        "bom\ufeff",
        "private\ue000",
        "unassigned\u0378",
        "emoji\U0001f600",
        "tag\U000e0001",
        "plane16\U0010fffd",
        "nel\u0085x",
        "ideographic\u3000space",
        "ogham\u1680mark",
    ]
    for name in names:
        encoded = name.encode("utf-8")
        yield b">" + encoded + b"\nACGTX\n"
        yield b">" + encoded + b"\n>next\nACGT\n"
    # A multi-byte character cut at the 80-byte label limit.
    yield b">" + b"r" * 79 + "\u00a0".encode("utf-8") + b"\nACGTX\n"


def main():
    entries = []
    strip = json.loads(
        (
            Path(options.tools)
            / "crates/fair-bioheaders-tools/tests/corpus/strip-parity.json"
        ).read_text()
    )
    files = [item["file"] for item in strip["entries"] if item["kind"] == "fasta"]
    for root in (Path(options.tools) / "tests", Path(options.tools) / "examples"):
        for path in sorted(root.rglob("*")):
            plain = path.name[:-3] if path.name.endswith(".gz") else path.name
            if path.is_file() and Path(plain).suffix.lower() in FASTA:
                files.append(relative(path))
    for rel in dict.fromkeys(files):
        path = resolve(rel)
        data = path.read_bytes()
        entry = {"file": rel, "sha256": hashlib.sha256(data).hexdigest()}
        entry.update(compute(str(path)))
        entries.append(entry)
    for data in [*synthetic(), *printable_cases()]:
        entry = {"input_base64": base64.b64encode(data).decode("ascii")}
        entry.update(compute(data))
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
            "python": sys.version.split()[0],
            "code_path": "bioheaders.metadata.fasta_stats(cli._stripped(path, 'fasta'))",
        },
        "count": len(entries),
        "entries": entries,
    }
    Path(options.output).write_text(
        json.dumps(manifest, indent=1, sort_keys=True) + "\n"
    )
    ok = sum("error" not in e for e in entries)
    print(
        f"{len(entries)} entries: {ok} results, {len(entries) - ok} errors",
        file=sys.stderr,
    )


main()
