# Contract: `release/engine_release.py`

Python ≥3.11, stdlib only. Exit 0 on success, 1 on a failed check (message on
stderr naming the problem), 2 on usage error.

| Command | Inputs | Success output |
| --- | --- | --- |
| `preflight --tag TAG [--notes PATH]` | repo root files `Cargo.toml`, `crates/CHANGELOG.md` | prints `version=X.Y.Z` (suitable for `$GITHUB_OUTPUT`); writes the changelog entry to `--notes` |
| `version` | `Cargo.toml` | prints the workspace version mapped to PEP 440 (e.g. `0.1.0`, `0.1.0.dev0`) |
| `check-dist DIR --version V` | directory of files | prints the eight accepted names |
| `sums DIR [--verify]` | directory | writes `DIR/SHA256SUMS`, or verifies every listed file and that no unlisted release file exists |

Failure cases that MUST be rejected: tag not `core-vMAJOR.MINOR.PATCH`;
pre-release/dev version; tag ≠ workspace version; bundles dependency version
≠ workspace version; missing changelog entry; any extra, missing or renamed
file in `check-dist`; wheel `METADATA` name/version mismatch; checksum
mismatch.
