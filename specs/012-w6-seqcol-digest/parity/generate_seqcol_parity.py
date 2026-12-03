"""Generate the SeqCol parity manifest from the reference chain.

Not run in CI. The reference is the chain the 2026-11-27 maintainer ruling
pins (FAIR-bioHeaders-Specification#296, comment 7219639426):
`refget.utils.seqcol_digest(refget.utils.fasta_to_seqcol_dict(path))` with
refget 0.14.0 and gtars 0.12.0. Run it in an environment holding exactly
those two (the script checks), for example:

    uv venv seqcol-ref && VIRTUAL_ENV=seqcol-ref uv pip install \
        refget==0.14.0 gtars==0.12.0
    seqcol-ref/bin/python -I generate_seqcol_parity.py TOOLS_CHECKOUT \
        SPEC_34BBE21A SPEC_V060 NCBI_DIR OUTPUT_JSON

Reproducing the committed manifest byte for byte: use Python 3.12 (the
manifest's `reference.python`), as above. The gzip headers are fixed here,
but the DEFLATE bytes of the gzip and BGZF inputs come from the Python
build's zlib and can differ on another build; the reference's results do not
depend on them, and the Rust lane reads the bytes the manifest holds.

NCBI_DIR holds, for each ruling accession (see `RULING`), the file
`<assembly>_genomic.fna.gz` and NCBI's checksum list saved as
`<accession>.md5checksums.txt`, both from
`https://ftp.ncbi.nlm.nih.gov/genomes/all/<GCA|GCF>/<nnn>/<nnn>/<nnn>/<assembly>/`
(for example `.../GCF/001/277/935/GCF_001277935.1_ASM127793v1/`); the script
refuses a file whose md5 is not NCBI's.

When the specification corpora or the toolkit's FASTA files change, the
Rust lane fails with "input bytes drift from the manifest": rerun this
script and update the pinned counts and divergent entries in
`crates/fair-bioheaders-tools/tests/seqcol_parity.rs`.

Each entry is the reference's level-0 digest, its level-1 digests of
`names`, `lengths` and `sequences`, and the record count, or the exception
it raises. The named synthetic cases (`handmade`) also carry the three
level-2 arrays. Inputs:
every FASTA (by suffix, gzip included) in both specification corpora and
the toolkit's tests/ and examples/, and deterministic synthetic FASTA
(case, IUPAC codes, gaps and other bytes, CR/CRLF/CR-only lines, blank and
`;` lines, empty records, repeated names, descriptions, whitespace and
non-ASCII names, characters JSON escapes, FHR headers including late and
byte-order-mark ones, invalid UTF-8, gzip, BGZF and bad gzip) embedded as
base64 (four large ones as a repeat recipe, see `REPEATS`). Where the
reference's result on the FHR payload (gzip decoded, the header's `;~` lines
removed, as the engine's strip stage gives it) differs from its result on
the file, the entry also carries that as `payload`: the engine must equal it
where it diverges from the reference on the file. `ruling` holds the four parity vectors of the ruling, computed from
the NCBI files in NCBI_DIR, each checked against NCBI's md5checksums.txt.
"""

import argparse
import base64
import gzip
import hashlib
import importlib.metadata
import json
import random
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

from refget.utils import fasta_to_seqcol_dict, seqcol_dict_to_level1_dict, seqcol_digest

PINS = {"refget": "0.14.0", "gtars": "0.12.0"}
for package, version in PINS.items():
    found = importlib.metadata.version(package)
    if found != version:
        sys.exit(f"{package} {found} is installed; the reference is {version}")

parser = argparse.ArgumentParser()
for name in ("tools", "spec_34bbe21a", "spec_v060", "ncbi", "output"):
    parser.add_argument(name)
options = parser.parse_args()

ROOTS = {
    "{REPO}": Path(options.tools),
    "{CORP}/spec-34bbe21a": Path(options.spec_34bbe21a),
    "{CORP}/spec-v060": Path(options.spec_v060),
}
FASTA = (".fa", ".fasta", ".fas", ".fna", ".faa")

# The ruling's vectors: accession, NCBI file, sequences, level-0 digest.
RULING = [
    (
        "GCF_001277935.1",
        "GCF_001277935.1_ASM127793v1_genomic.fna.gz",
        6,
        "xbRRdgZ5pbSmZ_l1QFtR7nXSQD4CXTbo",
    ),
    (
        "GCA_001277935.1",
        "GCA_001277935.1_ASM127793v1_genomic.fna.gz",
        6,
        "LX2hYGpo9-GsgJTGPzBdwPbS2VECZ5JS",
    ),
    (
        "GCA_000005115.1",
        "GCA_000005115.1_dana_caf1_genomic.fna.gz",
        13749,
        "JpZUOWCdrUxBuclH0rbvPszL9b8HpHZj",
    ),
    (
        "GCA_047716325.1",
        "GCA_047716325.1_idCulSono.KS.ABADRU.1.0.female_genomic.fna.gz",
        10,
        "MFlSSCVb1NsqfKB9Xzk-qiqMxb-a17Um",
    ),
]
# Ruling vectors small enough to carry their level-2 arrays.
ARRAYS_UP_TO = 100


def relative(path):
    path = Path(path).resolve()
    for token, root in ROOTS.items():
        try:
            return f"{token}/{path.relative_to(root.resolve()).as_posix()}"
        except ValueError:
            continue
    raise ValueError(path)


def compute(path, arrays):
    try:
        collection = fasta_to_seqcol_dict(str(path))
    except Exception as error:  # noqa: BLE001 - the reference's error is the datum
        return {"error": f"{type(error).__name__}: {error}"}
    level1 = seqcol_dict_to_level1_dict(collection)
    result = {
        "count": len(collection["names"]),
        "digest": seqcol_digest(collection),
        "level1": {k: level1[k] for k in ("names", "lengths", "sequences")},
    }
    if arrays:
        result["arrays"] = {k: collection[k] for k in ("names", "lengths", "sequences")}
    return result


def payload(data):
    """The FHR payload as the engine's strip stage gives it: gzip decoded,
    the leading block's `;~` lines removed (lines split as
    `bytes.splitlines` splits them, the block ending at the first record).
    None when the data does not decode."""
    if data[:2] == b"\x1f\x8b":
        try:
            data = gzip.decompress(data)
        except Exception:  # noqa: BLE001 - not decodable: no payload
            return None
    out = []
    in_block = True
    for line in data.splitlines(keepends=True):
        if in_block and line.startswith(b">"):
            in_block = False
        if not (in_block and line.startswith(b";~")):
            out.append(line)
    return b"".join(out)


def with_payload(entry, data):
    """Add the reference's result on the FHR payload, where it differs."""
    stripped = payload(data)
    if stripped is None or stripped == data:
        return entry
    result = compute_bytes(stripped, "arrays" in entry)
    main = {k: v for k, v in entry.items() if k in result}
    if result != main:
        entry["payload"] = result
    return entry


def compute_bytes(data, arrays):
    with tempfile.TemporaryDirectory() as directory:
        path = Path(directory) / "input.fa"
        path.write_bytes(data)
        return compute(path, arrays)


def bgzf(data, block=4096):
    """BGZF: gzip members with the BC extra field, then the EOF block."""
    out = bytearray()
    pieces = [data[i : i + block] for i in range(0, len(data), block)] or [b""]
    for piece in pieces + [b""]:
        compressor = zlib.compressobj(6, zlib.DEFLATED, -15)
        body = compressor.compress(piece) + compressor.flush()
        size = 12 + 6 + len(body) + 8
        out += b"\x1f\x8b\x08\x04\x00\x00\x00\x00\x00\xff\x06\x00BC\x02\x00"
        out += struct.pack("<H", size - 1) + body
        out += struct.pack("<II", zlib.crc32(piece), len(piece))
    return bytes(out)


def plain_gzip(data):
    """gzip with a fixed header: mtime 0 and OS byte 3 (Unix), which
    `gzip.compress` writes on Python 3.12 but not on every version."""
    packed = gzip.compress(data, mtime=0)
    return packed[:9] + b"\x03" + packed[10:]


NAMES = [
    b"chr1",
    b"chr1 description here",
    b"  lead",
    b"tab\tafter",
    b"",
    b" ",
    "café".encode(),
    "nb sp".encode(),
    "ls x".encode(),
    "em space".encode(),
    b'q"uote',
    b"back\\slash",
    b"ctl\x01x",
    b"del\x7fx",
    b"fs\x1cx",
    b"vt\x0bx",
    "\U0001f600".encode(),
    b"r" * 300,
    b"dup",
    b"dup",
    b"NC_000001.11 Homo sapiens chromosome 1",
]
PIECES = [
    b"A",
    b"C",
    b"G",
    b"T",
    b"U",
    b"N",
    b"a",
    b"c",
    b"g",
    b"t",
    b"n",
    b"R",
    b"y",
    b"S",
    b"w",
    b"K",
    b"m",
    b"B",
    b"d",
    b"H",
    b"v",
    b"-",
    b"*",
    b".",
    b"0",
    b"x",
    b"X",
]


def synthetic():
    rng = random.Random(20261202)
    for _ in range(300):
        ending = rng.choice([b"\n", b"\r\n", b"\r", b"\n", b"\n"])
        records = []
        for _ in range(rng.randint(0, 6)):
            lines = [b">" + rng.choice(NAMES)]
            for _ in range(rng.randint(0, 5)):
                roll = rng.random()
                if roll < 0.05:
                    lines.append(b";comment")
                elif roll < 0.1:
                    lines.append(rng.choice([b"", b"  ", b"\t"]))
                else:
                    line = b"".join(
                        rng.choice(PIECES) for _ in range(rng.randint(0, 70))
                    )
                    if rng.random() < 0.08:
                        line = rng.choice([b" ", b"\t", b"\x0c"]) + line
                    if rng.random() < 0.08:
                        line = line[: len(line) // 2] + b" " + line[len(line) // 2 :]
                    if rng.random() < 0.08:
                        line += rng.choice([b" ", b" \t", " ".encode(), "　".encode()])
                    lines.append(line)
            records.append(ending.join(lines))
        data = ending.join(records) + (ending if rng.random() < 0.8 else b"")
        roll = rng.random()
        if roll < 0.15:
            data = b";~schema: https://example.org/fhr.json" + ending + data
        elif roll < 0.2:
            data = b"; an ordinary comment" + ending + data
        elif roll < 0.24:
            data = b"ACGT" + ending + data
        roll = rng.random()
        if roll < 0.1:
            data = plain_gzip(data)
        elif roll < 0.2:
            data = bgzf(data, block=rng.choice([7, 64, 4096]))
        yield data


def handmade():
    """Named cases for the rules the module documents."""
    yield b""
    yield b"\n\n"
    yield b"ACGT\n"
    yield b">a"
    yield b">a\n"
    yield b">a\nACGT"
    yield b">a\nacgtn\n>b\nACGTN\n"
    yield b">a\r\nAC\r\nGT\r\n"
    yield b">a\rAC\rGT\r"
    yield b">a\nAC\rGT\n"
    yield b">a\n AC GT \n"
    yield b">a\n\n\nAC\n\n"
    yield b">a\nAC\n;comment\nGT\n"
    yield b">a\nAC\n>a\nAC\n"
    yield b">\n>\n"
    yield b"> \n>\t\n"
    yield b">a b c\nA\n"
    yield b">a\n>b\n>c\nA\n"
    yield ">a\nAC GT \n".encode()
    yield "> a b\nA\n".encode()
    yield ">a\nAC\u0085\n".encode()
    yield ">a\néè\n".encode()
    yield b">a\nAC\x00GT\n"
    yield b">a\x00b\nA\n"
    yield b">a\nAC\xffGT\n"
    yield b">a\xff\nA\n"
    yield b";x \xff\n>a\nA\n"
    yield b">a\nAC\xc3"
    yield b">a\nAC\xed\xa0\x80\n"
    yield b">a\nAC\xc0\xaf\n"
    yield b">a\nAC\xf4\x90\x80\x80\n"
    yield b";~schema: x\n;~checksum: y\n>a\nACGT\n"
    yield b";~schema: x\n;ordinary\n>a\nACGT\n"
    yield b";~ \xff\n>a\nACGT\n"
    yield b">a\nAC\n;~late: 1\nGT\n"
    yield b">a\nACGT\n;~late: 1\n"
    yield b"\xef\xbb\xbf>a\nACGT\n"
    yield b"\xef\xbb\xbf;~schema: x\n>a\nACGT\n"
    yield b"\x1f\x8b\x08\x00garbage"
    yield plain_gzip(b">a\nACGT\n")[:-4]
    yield plain_gzip(b">a\nACGT\n") + b"\x00\x00"
    yield plain_gzip(b">a\nACGT\n") + b"junk"
    yield plain_gzip(b">a\nAC\n") + plain_gzip(b"GT\n>b\nT\n")
    yield bgzf(b";~schema: x\n>a\nACGT\n>b\nNNNN\n", block=5)


# Large inputs, as (head, unit, times, tail, compression): stored as that
# recipe, not as bytes. They cross the strip stage's 64 KiB reads.
REPEATS = [
    (b">a\n", b"ACGTacgt", 50000, b"\n", None),
    (b">a\n", b"ACGTACGTAC" * 6 + b"\n", 2000, b">b x\nN\n", None),
    (b";~schema: x\n>a\n", b"ACGTN", 20000, b"\n", "bgzf"),
    (b">a\n", b"AC GT\t\r\n", 30000, b"", "gzip"),
]


def expand(head, unit, times, tail, compression):
    data = head + unit * times + tail
    if compression == "bgzf":
        return bgzf(data, block=65280)
    if compression == "gzip":
        return plain_gzip(data)
    return data


def ruling():
    out = []
    for accession, name, count, level0 in RULING:
        path = Path(options.ncbi) / name
        md5 = hashlib.md5(path.read_bytes()).hexdigest()
        published = {}
        sums = Path(options.ncbi) / f"{accession}.md5checksums.txt"
        for line in sums.read_text().splitlines():
            digest, _, file = line.partition("  ")
            published[file.removeprefix("./")] = digest
        if published.get(name) != md5:
            sys.exit(f"{name}: md5 {md5} is not NCBI's {published.get(name)}")
        result = compute(path, arrays=count <= ARRAYS_UP_TO)
        if result.get("digest") != level0 or result.get("count") != count:
            sys.exit(f"{accession}: the reference gives {result}")
        out.append(
            {
                "accession": accession,
                "file": name,
                "md5": md5,
                "sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                **result,
            }
        )
    return out


def main():
    files = []
    for root in (
        ROOTS["{CORP}/spec-v060"],
        ROOTS["{CORP}/spec-34bbe21a"],
        ROOTS["{REPO}"] / "tests",
        ROOTS["{REPO}"] / "examples",
    ):
        for path in sorted(root.rglob("*")):
            plain = path.name[:-3] if path.name.endswith(".gz") else path.name
            if (
                path.is_file()
                and Path(plain).suffix.lower() in FASTA
                and ".git" not in path.parts
            ):
                files.append(relative(path))
    entries = []
    for rel in dict.fromkeys(files):
        token = next(t for t in ROOTS if rel.startswith(t + "/"))
        path = ROOTS[token] / rel[len(token) + 1 :]
        data = path.read_bytes()
        entry = {"file": rel, "sha256": hashlib.sha256(data).hexdigest()}
        entry.update(compute(path, arrays=False))
        entries.append(with_payload(entry, data))
    for arrays, cases in ((True, handmade()), (False, synthetic())):
        for data in cases:
            entry = {"input_base64": base64.b64encode(data).decode("ascii")}
            entry.update(compute_bytes(data, arrays))
            entries.append(with_payload(entry, data))
    for head, unit, times, tail, compression in REPEATS:
        entry = {
            "input_repeat": {
                "head": base64.b64encode(head).decode("ascii"),
                "unit": base64.b64encode(unit).decode("ascii"),
                "times": times,
                "tail": base64.b64encode(tail).decode("ascii"),
                "compression": compression,
            }
        }
        data = expand(head, unit, times, tail, compression)
        entry.update(compute_bytes(data, arrays=False))
        entries.append(with_payload(entry, data))

    def commit(root):
        return subprocess.run(
            ["git", "-C", str(root), "rev-parse", "HEAD"],
            capture_output=True,
            text=True,
            check=True,
        ).stdout.strip()

    manifest = {
        "reference": {
            "packages": PINS,
            "python": sys.version.split()[0],
            "code_path": "refget.utils.seqcol_digest(refget.utils.fasta_to_seqcol_dict(path)); level1 from refget.utils.seqcol_dict_to_level1_dict",
            "ruling": "FAIR-bioHeaders/FAIR-bioHeaders-Specification#296 comment 7219639426",
            "corpora": {
                "spec-34bbe21a": commit(ROOTS["{CORP}/spec-34bbe21a"]),
                "spec-v060": commit(ROOTS["{CORP}/spec-v060"]),
                "tools": commit(ROOTS["{REPO}"]),
            },
        },
        "ruling": ruling(),
        "count": len(entries),
        "entries": entries,
    }
    Path(options.output).write_text(
        json.dumps(manifest, indent=1, sort_keys=True, ensure_ascii=True) + "\n"
    )
    ok = sum("error" not in e for e in entries)
    print(
        f"{len(entries)} entries: {ok} results, {len(entries) - ok} errors",
        file=sys.stderr,
    )


main()
