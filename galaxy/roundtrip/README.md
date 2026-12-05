# Galaxy author FH\* round trip (native `pearson_fasta`)

Specification #305 slice **G15-2B**: one reproducible local workflow that
turns the merged Galaxy datatype work ([galaxyproject/galaxy#24967],
`pearson_fasta`, registered from Galaxy 27-dev) and the merged wrapper support
([Tools #239]) into the complete author journey executed end to end:

**generate metadata → combine with sequence → verify the headed file →
recover the exact original payload**, with tamper controls and byte-level
forensics on every claim.

## Why this exists

Before #24967/#239, a header-aware tool that declared only `fasta` inputs
could silently receive an **auto-converted, stripped copy** of a headed
dataset (the recorded round-3 hazard: the job input digest equalled the
plain-bytes digest and the report said `No ;~ FHR metadata header found`).
The round trip below *measures* that the original headed bytes — not a
converted copy — are what the verify job consumes, and that stripping back
through the toolkit reproduces the payload byte for byte.

## Run it

Prerequisites: a machine with docker not required — Galaxy runs natively;
Python 3.12+ and `uv` (or any way to build two venvs).

```bash
# 1. driver/planemo/toolkit venv (planemo matches .github/workflows/galaxy-tools.yml)
uv venv --python 3.13 /tmp/fh-rt && \
uv pip install --python /tmp/fh-rt/bin/python planemo==0.75.47 bioblend 'fair-bioheaders[jsonld]==0.14.0'

# 2. Galaxy source at the pinned dev commit that merged #24967 (pearson_fasta)
git clone --filter=blob:none --sparse https://github.com/galaxyproject/galaxy.git /tmp/galaxy-27
git -C /tmp/galaxy-27 fetch --depth 1 origin 9447878dec976bc4b8e60d9c1c8b2ba3a940603b
git -C /tmp/galaxy-27 sparse-checkout set --no-cone '/*' '!/client' '/client/src/utils/navigation/'
git -C /tmp/galaxy-27 checkout 9447878dec976bc4b8e60d9c1c8b2ba3a940603b

# 3. execute the round trip (serves Galaxy, runs every gate, tears down)
RT_VENV=/tmp/fh-rt GX_ROOT=/tmp/galaxy-27 bash galaxy/roundtrip/run_local.sh

# optional: the learner-scale leg reusing the deposited SGD dataset
# (DOI 10.5281/zenodo.24612254, S288C R64.1.1; keep the deposited bytes,
# verify against the recorded SHA-256 before use — see PROVENANCE notes below)
RT_VENV=/tmp/fh-rt GX_ROOT=/tmp/galaxy-27 bash galaxy/roundtrip/run_local.sh \
  --learner /path/to/S288C_reference_sequence_R64-1-1_20110203.fasta
```

The run writes `roundtrip-out/roundtrip-receipt.json` (plus the planemo serve
log) and exits non-zero on the first failed gate.

## What each gate proves (all measured in the same run)

| Gate | Claim |
| --- | --- |
| G1 | a `;~`-headed FASTA **auto-sniffs to `pearson_fasta`** on the native build (datatype registration observed, not forced) |
| G2 | the metadata tool's generated YAML is the **expected pre-combine intermediate**: verify on it completes as a report job with `Result: FAILED` and `'checksum' is a required property` (the tool drafts fields; combine computes the checksum) |
| G3b | `combine` accepts that generated YAML and the resulting header **verifies** (`PASSED`, `Checksum verified.`) — the real metadata-correctness gate |
| G3 | `combine` (fixture YAML + plain FASTA) through Galaxy reproduces the repo's **golden headed bytes exactly** (SHA-256 equality) |
| G4 | `verify` on a `pearson_fasta` dataset consumes **that dataset's id** — a silent pearson→fasta conversion would consume a NEW dataset id with stripped bytes, which is exactly what the round-3 hazard measured — and the original's bytes still digest to the headed SHA-256; report `PASSED` with `Checksum verified.` |
| G5 | tampered headed file: `on_failure=report` → **job state ok** while the report says **`Result: FAILED`** (completed job ≠ integrity pass); `on_failure=fail` → job errors |
| G6/G6b | `strip` of the headed dataset is **byte-identical to the original plain FASTA** and its output is typed `fasta` |
| G7 | the shipped workflow imports, and the exported native workflow preserves metadata/strict-verification state and generated-metadata connections |
| G8 identity / G8 / G9 | (optional) the exact recorded deposited SHA-256 is required before upload; the same journey at learner scale with the deposited R6 file: sniffed as plain `fasta`, combine → verify PASSED → strip recovers the **exact learner bytes** |

Committed receipts: `receipt-20261204.json` (first full execution, at the
original `3a7d127de04` pin) and `receipt-20261204-devtip.json` (re-executed
2026-12-04 at the current `9447878dec` pin with all 11 gates including both
learner legs) — CI additionally regenerates and uploads the receipt on every run.

The verify report also carries `Checked with: fair-bioheaders X.Y.Z` — the
receipt records that measured line, so the executed toolkit version is
evidence, not an assumption.

## Runtime identity model (no floating anything)

| Input | Pin | Recorded where |
| --- | --- | --- |
| Galaxy | commit `9447878dec976bc4b8e60d9c1c8b2ba3a940603b` (dev, merged #24967; same commit as the wrappers' CI native lane) | `run_local.sh` verifies it before serving |
| wrappers | this repository's `galaxy/tools/fair_bioheaders` at the run's checkout | receipt `tools` (id + version `0.13.1+galaxy1`) |
| toolkit executed | the `bioheaders` CLI on PATH under `--no_dependency_resolution` — this setup uses the released **PyPI fair-bioheaders 0.14.0** wheel; the report's `Checked with:` line measures what actually ran | receipt `identity.toolkit_report_line` |
| toolkit declared | wrapper requirement `fair-bioheaders==0.13.1` (Bioconda) — the wrapper pin is unchanged by this demo; see boundary note below | wrapper macros |
| containers (not used here) | `quay.io/biocontainers/fair-bioheaders:0.13.1--pyhdfd78af_0` and `0.14.0--pyhdfd78af_0` are the runtime containers the requirement can resolve to; exact digests recorded in the federation evidence | receipt-adjacent notes |

## Availability ledger (measured ≠ published ≠ deployed)

| Layer | Status at delivery (2026-12-04) |
| --- | --- |
| local execution | this directory: full round trip executed (see the committed receipt and CI artifact) |
| Galaxy source | #24967 merged into dev on 2026-11-24 (`3a7d127de04`); test inputs now pin a strictly newer dev commit `9447878dec97` (2026-12-04) because PyPI **removed** mercurial 7.2.2–7.2.4 and the old pin's `requirements.txt` (`mercurial==7.2.4`) became uninstallable on fresh runners — verified identically fatal in both `planemo serve` and the pre-existing `planemo test` leg on 2026-12-04; the upstream security bump to 7.2.6 (`galaxyproject/galaxy` commit `bcff0da1fc`) is in this pin's ancestry and the pearson converter/registration is byte-checked there. The committed local receipt `receipt-20261204.json` was executed at `3a7d127de04` before the removal took effect; CI regenerates the receipt at the current pin on every run. `pearson_fasta` registers from Galaxy 27-dev builds — **not** on `release_26.1` (its CI leg filters the four native tests because the datatype errors at upload there, per `galaxy-tools.yml`) |
| this repository's wrappers | #239 merged: header-aware inputs include `pearson_fasta`; 26.1 keeps the 60-test baseline unchanged |
| tools-iuc canonical | separate propagation (the 26.1-vs-27 CI split must travel with the wrapper files); not part of this demo |
| Tool Shed / servers | All five `fair_bioheaders_*` repositories exist on the **main Galaxy Tool Shed** under owner `iuc` (name queries answered 2026-12-04; remote URL tools-iuc/main) — but the API returned null change-set fields at probe time, so **whether the pearson-aware source is the published/uploaded revision is unverified**, and no installation anywhere is implied. usegalaxy.eu measured **2026-12-04**: `/api/version` = `26.1.3.dev0` → the native datatype is absent there (27+ only); its deployed wrappers were last read at `+galaxy0` (2026-11-29). Re-probe before any deployment claim. |

## Learner fixture reuse (no new deposits)

The optional `--learner` leg reuses the already-published SGD S288C R64.1.1
dataset ([10.5281/zenodo.24612254](https://doi.org/10.5281/zenodo.24612254));
it uploads only to the disposable local Galaxy and creates no new publication.
The driver requires SHA-256 `dbf065ffc3f5bbaa7554ef53c6861399eecc597fe058df5f81ba557944e3f86b`
before uploading. A wrong file fails the identity gate. The 12,361,395-byte
fixture identity is recorded in the earlier receipt; that historical receipt
does not demonstrate the newly added identity check.

## Boundaries

- `pearson_fasta.gz` is **not** declared anywhere (open decision from #239:
  gzip-headed routing is out of scope; the gz lanes stay on `fasta.gz`).
- This demo runs the toolkit through the wrappers' PATH mode; it is not
  container-execution evidence, and not deployment evidence for any server.
- No image push, tool-shed upload, release or tutorial prose belongs here.

[galaxyproject/galaxy#24967]: https://github.com/galaxyproject/galaxy/pull/24967
[Tools #239]: https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/pull/240

## Review-fix validation

Run `python -m unittest discover -s galaxy/roundtrip -p test_roundtrip.py -v`
with the Planemo environment. These controls cover isolated process-group cleanup,
real history summary records, actual format-2 conversion/state/connections,
missing workflow refusal and pre-upload learner identity. Historical receipts
above predate these repairs and retain their original measured scope; current
CI regenerates the strengthened synthetic receipt. With the learner option,
the new identity gate adds one gate to the previous eleven.
