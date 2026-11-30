# Quickstart: build and check the engine distribution locally (specs/007)

Linux x86_64, from the repository root. Uses the pinned toolchain from
`rust-toolchain.toml`. Clean `target/` afterwards; a release build needs about
1–2 GB.

```bash
python3 -m venv /tmp/fht-build && /tmp/fht-build/bin/pip install 'maturin==1.16.0'

# sdist and a host wheel
/tmp/fht-build/bin/maturin sdist -m crates/fair-bioheaders-tools-python/Cargo.toml -o dist
/tmp/fht-build/bin/maturin build --release --locked \
  -m crates/fair-bioheaders-tools-python/Cargo.toml -o dist

# the installed suite, outside the checkout (corpora pinned in conftest.py)
FH_SPEC_V060=/path/to/spec-v0.6.0 FH_SPEC_34BBE21A=/path/to/spec-34bbe21a \
  release/installed-suite.sh dist python3

# release checks
python3 release/engine_release.py version
python3 release/engine_release.py check-dist dist --version "$(python3 release/engine_release.py version)"   # host wheel only: expected to fail listing the six missing targets
python3 -m pytest release/engine_release_test.py

# third-party notices are current (one chain, so generated.json always
# matches the current Cargo.lock; see release/ENGINE-RELEASE.md)
cargo install --locked cargo-bundle-licenses@5.0.0
(cd crates/fair-bioheaders-tools-python && cargo bundle-licenses --format yaml \
  --output /tmp/notices.yaml --previous THIRD-PARTY-LICENSES-SUPPLEMENT.json \
  && cmp THIRD-PARTY-LICENSES.yaml /tmp/notices.yaml \
  && cargo bundle-licenses --format json --output /tmp/generated.json \
  && python3 ../../release/engine_release.py notices --generated /tmp/generated.json)

cargo clean
```

Full platform evidence (seven targets, glibc 2.28, Alpine, Windows, macOS
Intel, MSRV sdist) comes from the `Engine (Python)` workflow on the PR.

Human release steps: [release/ENGINE-RELEASE.md](../../release/ENGINE-RELEASE.md).

Tools-Python engine mode: on a Tools-Python PR, the `Engine mode` workflow
builds the engine from `.github/engine-pin.json` and runs the toolkit suite
with `BIOHEADERS_ENGINE=rust FHR_REQUIRE_ENGINE=1`. To reproduce locally,
build the wheel from the pinned Tools commit as above and `pip install` it into
the toolkit's environment.
