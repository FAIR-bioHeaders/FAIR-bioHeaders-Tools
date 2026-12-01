"""Generate the serializer stress manifest from the Python reference.

Not run in CI. Builds deterministic adversarial metadata records (quoting,
R12 type look-alikes, folding at width 80, escapes, Unicode, long and
multi-line keys, numbers) and records the SHA-256 of the reference's
`fhr.output_yaml`, `output_fasta`, `output_gfa` and `output_json` for each, plus the input as
JSON text (ASCII, `json.dumps` escapes). The Rust lane reads the JSON with the
engine reader and compares its serializers' bytes.

usage: python generate_serializer_parity.py REFERENCE_CHECKOUT OUTPUT_JSON
"""

import hashlib
import json
import math
import random
import struct
import subprocess
import sys

sys.path.insert(0, sys.argv[1])

import yaml  # noqa: E402

from bioheaders import fhr  # noqa: E402

TOKENS = [
    "a",
    "word",
    "Homo",
    "sapiens",
    " ",
    "  ",
    "   ",
    "\n",
    "\n\n",
    "\t",
    "'",
    '"',
    "\\",
    ":",
    ": ",
    "#",
    " #",
    "- ",
    "-",
    "?",
    "? ",
    ",",
    "[",
    "]",
    "{",
    "}",
    "&",
    "*",
    "!",
    "|",
    ">",
    "@",
    "%",
    "`",
    "\x85",
    " ",
    " ",
    "\xa0",
    "﻿",
    "é",
    "中文",
    "\U0001f600",
    "\x00",
    "\x07",
    "\x1b",
    "\x7f",
    "\x9f",
    "\r",
    "0",
    "12",
    "3.5",
    "true",
    "null",
    "~",
    "yes",
    "y",
    "2024-01-01",
    "1e5",
    "0x1F",
    "0o7",
    "07",
    "1_000",
    ".5",
    "._5",
    "1:30",
    "=",
    "<<",
    "---",
    "...",
    ".inf",
    "￿",
    "\U0010ffff",
    "",
    "http://x.org/a?b=c#d",
]
SCALARS = [
    "",
    " ",
    "a",
    "y",
    "Y",
    "n",
    "N",
    "yes",
    "No",
    "on",
    "OFF",
    "true",
    "True",
    "FALSE",
    "null",
    "Null",
    "~",
    "0",
    "-0",
    "+1",
    "007",
    "0x1F",
    "0o17",
    "0b101",
    "1_000",
    "1e5",
    "1E5",
    "1.0",
    "1.",
    ".5",
    "._5",
    "-.inf",
    ".NaN",
    "1:20",
    "190:20:30.15",
    "2024-01-01",
    "2001-12-14t21:59:43.10-05:00",
    "2024-1-1 1:02:03",
    "=",
    "<<",
    "!",
    "&",
    "*",
    "|",
    ">",
    "@",
    "%",
    "`",
    "#x",
    "a #b",
    "a#b",
    "a:",
    "a: b",
    "a:b",
    "-",
    "- a",
    "-a",
    "?",
    "? a",
    "?a",
    ":",
    ": a",
    ":a",
    "---",
    "--- a",
    "...",
    "a ",
    " a",
    "a\n",
    "\na",
    "a\nb",
    "a \nb",
    "a\n b",
    "a\n\nb",
    "'",
    "''",
    '"',
    "\\",
    "\t",
    "a\tb",
    "\r",
    "\x85",
    "a b",
    " ",
    "\xa0",
    "a\xa0b",
    "﻿",
    "\U0001f600",
    "\U0010ffff",
    "\x00",
    "\x1f",
    "\x7f",
    "\x80",
    "\x9f",
    "퟿",
    "",
    "�",
    "￾",
    "a>b",
    "a@b",
    ">",
    "@x",
    "[a]",
    "{a}",
    "a,b",
    "a, b",
    "x" * 79,
    "x" * 80,
    "x" * 81,
    "y " * 50,
    "word " * 30 + "end",
    ("lorem ipsum " * 12).strip(),
    "a" + " " * 90 + "b",
    "é " * 60,
    "中文 " * 40,
]
FLOATS = [
    "0.0",
    "-0.0",
    "1.0",
    "1.5",
    "0.1",
    "1e16",
    "1E16",
    "1e15",
    "1e-5",
    "0.0001",
    "1.5e-7",
    "123456789012345678.0",
    "1.7976931348623157e308",
    "5e-324",
    "-2.5e100",
    "3.14159265358979323846",
    "1e-400",
    "-1e-400",
    "2.5000",
    "100.0",
    "1e22",
    "1e21",
    "9007199254740993.0",
]
INTS = [
    "0",
    "-0",
    "1",
    "-1",
    "42",
    "9007199254740993",
    "-9223372036854775809",
    "1" + "0" * 40,
]


def number(lexeme):
    return json.loads(lexeme)


def random_text(rng):
    if rng.random() < 0.4:
        return rng.choice(SCALARS)
    return "".join(
        rng.choice(TOKENS) for _ in range(rng.randint(1, rng.choice([4, 12, 40])))
    )


def random_key(rng):
    roll = rng.random()
    if roll < 0.15:
        return rng.choice(SCALARS)
    if roll < 0.2:
        return "k" * rng.choice([121, 122, 123, 124, 127, 128, 130])
    if roll < 0.3:
        return random_text(rng)
    return rng.choice(
        [
            "schema",
            "version",
            "taxon",
            "name",
            "uri",
            "note",
            "x-note",
            "vitalStats",
            "items",
        ]
    )


def random_value(rng, depth):
    roll = rng.random()
    if depth < 3 and roll < 0.15:
        return {
            random_key(rng): random_value(rng, depth + 1)
            for _ in range(rng.randint(0, 4))
        }
    if depth < 3 and roll < 0.3:
        return [random_value(rng, depth + 1) for _ in range(rng.randint(0, 4))]
    if roll < 0.38:
        return number(rng.choice(FLOATS))
    if roll < 0.45:
        return number(rng.choice(INTS))
    if roll < 0.5:
        return rng.choice([True, False, None])
    return random_text(rng)


def float_lexemes(rng):
    """Decimal lexemes where Python's `repr` must pick among several shortest
    round-tripping strings (the nearest one wins): 15-30-digit lexemes,
    exact binade ties (k + .25 and the like where the ulp is 1/8 to 1/2),
    and random bit patterns written with 17 and 25 significant digits."""

    def digits(count):
        return "".join(rng.choice("0123456789") for _ in range(count))

    def signed(text):
        return ("-" if rng.random() < 0.5 else "") + text

    out = [
        "863349599694349.27",
        "-96393217654163.62467",
        "95591888807833.123852",
        "2005422031217405.2619062812",
        "91360131761621.1309",
        "905595688918708.245351206314583",
    ]
    for _ in range(800):
        body = str(rng.randint(1, 9)) + digits(rng.randint(14, 29))
        point = rng.randint(1, len(body) - 1)
        out.append(signed(body[:point] + "." + body[point:]))
    for _ in range(800):
        binade = rng.randint(46, 53)
        whole = rng.randint(2**binade, 2 ** (binade + 1) - 1)
        out.append(signed(f"{whole}.{rng.choice(['25', '75', '125', '375', '5'])}"))
    for _ in range(800):
        value = struct.unpack("<d", struct.pack("<Q", rng.getrandbits(64)))[0]
        if math.isfinite(value):
            out.append(f"{value:.{rng.choice([17, 25])}e}")
    return out


def records():
    rng = random.Random(20261201)
    lexemes = float_lexemes(rng)
    for start in range(0, len(lexemes), 8):
        chunk = lexemes[start : start + 8]
        # Source text keeps each lexeme as written, so the engine reads it.
        yield '{"f": [' + ", ".join(chunk) + '], "g": ' + chunk[0] + "}"
    for value in SCALARS:
        yield {"s": value}
        yield {value: "v"}
    for lexeme in FLOATS + INTS:
        yield {"n": number(lexeme), "list": [number(lexeme)]}
    yield {}
    yield {
        "a": [],
        "b": {},
        "c": [[]],
        "d": [{}],
        "e": [[1, [2, {"x": []}]], {"y": {"z": [None]}}],
    }
    rng = random.Random(20261130)
    for _ in range(600):
        yield {random_key(rng): random_value(rng, 0) for _ in range(rng.randint(1, 6))}


def sha256(text):
    return hashlib.sha256(text.encode("utf-8")).hexdigest()


def main():
    entries = []
    seen = set()
    for record in records():
        if isinstance(record, str):
            source, record = record, json.loads(record)
        else:
            source = json.dumps(record, ensure_ascii=True)
        data = fhr()
        try:
            data._input(record)
        except ValueError:
            continue  # Not a record the reference holds (a non-finite value).
        if source in seen:
            continue
        seen.add(source)
        entries.append(
            {
                "input": source,
                "yaml_sha256": sha256(data.output_yaml()),
                "fasta_sha256": sha256(data.output_fasta()),
                "gfa_sha256": sha256(data.output_gfa()),
                "json_sha256": sha256(data.output_json()),
            }
        )
    commit = subprocess.run(
        ["git", "-C", sys.argv[1], "rev-parse", "HEAD"],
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
            "code_path": "bioheaders.fhr._input then output_yaml / output_fasta / output_gfa / output_json",
        },
        "count": len(entries),
        "entries": entries,
    }
    with open(sys.argv[2], "w", encoding="utf-8") as handle:
        handle.write(json.dumps(manifest, indent=1) + "\n")
    print(f"{len(entries)} records", file=sys.stderr)


main()
