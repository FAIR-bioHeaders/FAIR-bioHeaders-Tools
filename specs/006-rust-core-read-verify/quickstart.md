# Quickstart: Phase 1 Rust core (development branch `p14-rust-core`)

Prerequisites: Rust ≥ 1.85 (`rustup`), a C compiler, Python ≥ 3.9 with `uv`
or `pip`, and two specification checkouts for the corpora.

```bash
# corpora (exact commits; the tests verify the manifest SHA-256 before running)
git clone --filter=blob:none https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification spec
git -C spec worktree add ../spec-v0.6.0   0ae18b00ee4bd71ab2dc28bae706b0f9d195076b
git -C spec worktree add ../spec-34bbe21a 34bbe21ac68a99c6e9324cbe7b6a66cd449fbe3b
export FH_SPEC_V060=$PWD/spec-v0.6.0 FH_SPEC_34BBE21A=$PWD/spec-34bbe21a FH_REQUIRE_CORPUS=1

# Rust core: unit, L1 conformance (writes receipts to target/receipts/), C-ABI harness
cargo test --workspace --locked
cat target/receipts/C-FROZEN.json      # expect 228 run: 198 passed, 30 supersededByCrosswalk, 0 failed, 63 NOT_RUN
cat target/receipts/C-SOURCE.json      # expect 254 run, 254 passed, 0 failed, 65 NOT_RUN
cargo deny check                        # advisories, licences, bans, sources

# Python binding: build the wheel, install outside the checkout, run native acceptance
uv venv /tmp/fhvenv && . /tmp/fhvenv/bin/activate
uv pip install maturin pytest
maturin build --release -m crates/fair-bioheaders-tools-python/Cargo.toml -o /tmp/wheels
uv pip install /tmp/wheels/fair_bioheaders_tools-*.whl
(cd /tmp && pytest -rs $OLDPWD/crates/fair-bioheaders-tools-python/tests)

# Toolkit in both modes (G1 item 3): the toolkit is FAIR-bioHeaders-Tools-Python
# since 0.14.0 (Tools#206), not the pre-relocation copy in this checkout, and the
# installed-wheel gate requires the tests to import the installed package.
TOOLKIT_COMMIT=$(awk '/TOOLKIT_COMMIT:/ {print $2}' .github/workflows/engine-python.yml)
git clone https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python /tmp/toolkit
git -C /tmp/toolkit checkout "$TOOLKIT_COMMIT"
# Test dependencies: the [jsonld] extra supplies pyld; dcmi_test.py imports
# rdflib unconditionally and jats_xsd_test.py imports xmlschema. pytest >=9.0.3
# is the toolkit's own dev pin (CVE-2025-71176).
uv pip install '/tmp/toolkit[jsonld]' 'pytest>=9.0.3' 'rdflib>=7.1,<8' 'xmlschema>=4.0'
# The toolkit's specification-comparison tests read FHR_SPECIFICATION; use the
# release the pinned toolkit bundles, from the Specification checkout above.
TOOLKIT_RELEASE=$(python -c "import json; print(json.load(open('/tmp/toolkit/bioheaders/schemas/bundled.json'))['current']['release'])")
git -C spec fetch --tags --quiet
git -C spec worktree add "../spec-$TOOLKIT_RELEASE" "$TOOLKIT_RELEASE"
export FHR_SPECIFICATION=$PWD/spec-$TOOLKIT_RELEASE
(cd /tmp && python -c 'import bioheaders; print(bioheaders.__file__)')  # installed, not /tmp/toolkit
(cd /tmp && FHR_REQUIRE_ENGINE=1 FHR_REQUIRE_SPECIFICATION=1 pytest -q /tmp/toolkit/tests)  # default: pure Python
(cd /tmp && BIOHEADERS_ENGINE=rust FHR_REQUIRE_ENGINE=1 FHR_REQUIRE_SPECIFICATION=1 pytest -q /tmp/toolkit/tests)  # opt-in engine
```

Using the library from Python:

```python
import fair_bioheaders_tools as fht
engine = fht.Engine()                     # family-1 profile, specification limits
report = engine.verify("genome.fhr.fasta.gz")
print(report.outcome, report.checksum.computed)
for d in report.diagnostics:
    print(d.severity, d.code, d.rule, d.header_line, d.message)
```

Using it from Rust (pinned tag once a human creates one):

```toml
[dependencies]
fair-bioheaders-tools = { git = "https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools", tag = "core-v0.1.0" }
```

Clean build outputs regularly (`cargo clean`) when disk space is tight.
