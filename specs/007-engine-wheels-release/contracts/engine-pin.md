# Contract: Tools-Python engine-mode CI

- Pin: `.github/engine-pin.json` (fields in data-model.md). The only place the
  engine source is named.
- Workflow `.github/workflows/engine.yml`, job `engine-mode`, triggers on PRs
  and pushes to `main`. Steps: verify pin reachability; build wheel from the
  pinned Tools commit with its `rust-toolchain.toml` and `maturin==1.16.0`
  (`--release --locked`); install toolkit (`pip install --no-deps .` after
  `poetry install`) and the wheel; assert installed `__version__`, `ABI_VERSION`
  equal the pin and `bioheaders._engine.REQUIRED_ABI`; run `pytest -rs` with
  `BIOHEADERS_ENGINE=rust`, `FHR_REQUIRE_ENGINE=1`, `BIOHEADERS_ENGINE_TRACE`;
  fail if the trace file is non-empty.
- `FHR_REQUIRE_ENGINE=1` turns the engine-absent skip in
  `tests/engine_backend_test.py` into a failure. Unset, behaviour is unchanged.
