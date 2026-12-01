#!/usr/bin/env python3
# This Source Code Form is subject to the terms of the Mozilla Public
# License, v. 2.0. If a copy of the MPL was not distributed with this
# file, You can obtain one at https://mozilla.org/MPL/2.0/.
"""Generate the entity-parity differential corpus for the microdata lane.

Every vector pairs a raw input with ``html.unescape``'s output under the
reference interpreter — the oracle the Rust port must match. Deterministic:
random sections use fixed seeds, so a reviewer can regenerate the file and
diff it. The expected outputs are the reference interpreter's `html.unescape`
results, i.e. values from CPython's PSF-2.0 tables (see
crates/fair-bioheaders-tools/licenses/CPYTHON-3.13.16-LICENSE.txt); the
corpus is test data distributing those upstream values with attribution,
not a relicenseable project work.

REGENERATION PROVENANCE: after running this script, print the line count
and SHA-256 of the output (the script reports both on stderr) and update
the pinned CORPUS_SHA256 / CORPUS_VECTORS constants in
crates/fair-bioheaders-tools/tests/microdata_fixes_lane.rs IN THE SAME
COMMIT. The acceptance test enforces the exact count and digest; a
lower bound is deliberately not accepted (PR #255 review, finding 2).

Scope notes (encoded again in the Rust test):

* inputs exclude '<' and NUL (they are tokenizer structure, not decode);
* vectors whose input has leading/trailing whitespace or whose expected
  output contains tab/LF/FF are skipped: the reader's text handling, not
  the decoder, defines those cases and they are covered by hand-written
  assertions instead.

Usage:
    python3 crates/fair-bioheaders-tools/tools/gen_entity_corpus.py > \
        crates/fair-bioheaders-tools/tests/corpus/entity_parity.jsonl
"""

import hashlib
import html
import json
import random
import sys
from html.entities import html5

random.seed(0xF412)

vectors = []


def add(text: str) -> None:
    if "<" in text or "\x00" in text:
        return
    out = html.unescape(text)
    if text != text.strip():
        return
    if any(c in out for c in "\t\n\x0c"):
        return
    vectors.append((text, out))


# 1) the complete named table: as written, plus a glued tail, plus bare.
for key in sorted(html5):
    add("&" + key)  # key already carries ';' for most entries
    add("&" + key + "z")  # longest-prefix continuation
    stripped = key.rstrip(";")
    if stripped != key:
        add("&" + stripped)  # legacy no-semicolon form
        add("&" + stripped + ";")  # canonical

# 2) numeric space: interesting codepoints, decimal and hex, with and
#    without the semicolon, plus leading zeros and saturation cases.
for n in (
    list(range(0, 0x30))
    + list(range(0x7F, 0xA0))
    + [
        0xA0,
        0x221,
        0x222,
        0x225,
        0x226,
        0x227,
        0x2C7,
        0x2D8,
        0x2DB,
        0x2DC,
        0x2DD,
        0x3DD,
        0x80,
        0x81,
        0x85,
        0x8E,
        0x99,
        0x9F,
        0x1FF,
        0x2FF,
        0x370,
        0xFFF,
        0x1000,
        0x7FFF,
        0x8000,
        0xD7FF,
        0xD800,
        0xDBFF,
        0xDC00,
        0xDFFF,
        0xE000,
        0xFFFD,
        0xFFFE,
        0xFFFF,
        0x10000,
        0x10FFFF,
        0x110000,
        0x1FFFFF,
        0x100000000,
        2**64,
        10**40,
    ]
):
    add(f"&#{n};")
    add(f"&#{n}")
    add(f"&#{n:013d};")  # leading zeros still parse to n
    add(f"&#x{n:x};")
    add(f"&#X{n:X}")
    add(f"&#0*{n}x")  # malformed-ish: must not match numeric, falls to named
    add(f"&#{n}&&#{n};")

for digits in ["9" * 33, "9" * 40, "8" * 50]:  # beyond u64/u128 thresholds
    add(f"&#{digits};")
    add(f"&#{digits}")
for hexdigits in ["f" * 17, "f" * 40]:
    add(f"&#x{hexdigits};")
    add(f"&#x{hexdigits}")

# 3) capture-grammar boundaries: 31/32/33 character names, terminator set.
alphabet = "abcABCxyz0123456789#&;"  # deliberately no '<' and no space-class
for length in (1, 2, 31, 32, 33):
    add("&" + "n" * length)
    add("&" + "n" * length + ";")
    add("&not" + "y" * max(0, length - 3))
for term in [" ", "#", "&", ";"]:
    add("&not" + term + "ab")
add("&amp&#38;")
add("&&amp;;")
add("&#;&#x;")
add("&#xZZ;")
add("&#-1;")
add("&#+1;")

# 4) seeded random mixes over an adversarial alphabet.
for _ in range(2500):
    n = random.randint(1, 14)
    add("".join(random.choice("ionbsfampqglrct&#xX;0123456789=\\-_") for _ in range(n)))
for _ in range(2500):
    n = random.randint(1, 8)
    pieces = []
    for _ in range(n):
        pick = random.random()
        if pick < 0.45:
            pieces.append("&" + random.choice(sorted(html5)))
        elif pick < 0.7:
            pieces.append(f"&#{random.randint(-5, 0x140000)};")
        elif pick < 0.85:
            pieces.append(
                f"&#{random.randint(0, 0x2000):x}".replace("&#", "&#x", 1) + ";"
            )
        else:
            pieces.append(random.choice("x;&&#139;"))
    add("".join(pieces))

seen = set()
lines = []
for text, out in vectors:
    if text in seen:
        continue
    seen.add(text)
    lines.append(json.dumps({"i": text, "o": out}, ensure_ascii=False))

body = "\n".join(lines) + "\n"
digest = hashlib.sha256(body.encode("utf-8")).hexdigest()
sys.stderr.write("corpus vectors: %d\nsha256: %s\n" % (len(lines), digest))
sys.stdout.write(body)
