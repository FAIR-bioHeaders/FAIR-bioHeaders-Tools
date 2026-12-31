---
name: replication-package
description: "Reproduce documented examples with pinned contracts, tools, fixtures and expected results using the repository test workflow."
---

# Reproduce documented examples

Create an inventory for the examples in scope using the repository's existing entry points. Use the exact docs revision and identify the schema contract and release, executable/toolkit or engine version, environment lock or container digest, input fixture and digest where relevant, and expected output or exit code for each example. Refer to the existing `fair-bioheaders` skill for operational commands and to `requirements-review` when auditing acceptance requirements.

Prepare an isolated, disposable environment from the repository's pins. Reuse synthetic or redistributable fixtures already selected for that workflow and preserve original bytes. Run from a clean working directory if the example claims installed-package behaviour. Save versions, the command line, exit status and a diff or digest comparison for deterministic output. Include a documented rejection or tamper control where the example makes such a guarantee. Distinguish schema validity, file integrity, link identity and optional backend support.

| Example location | Contract and release | Tool and environment | Fixture and identity | Command | Expected and observed result |
| --- | --- | --- | --- | --- | --- |

Use the repository-specific entry points below. For a handoff, provide the crosswalk, commands in run order, relevant licences and fixture provenance, evidence locations and an explicit reason for every unexecuted case. Keep source checkout, built artifact, installed behaviour and published release evidence distinct. Preserve published fixtures and package pins unless an authorised correction specifically changes them.

## Repository entry points

Inventory Rust capabilities from [the capability matrix](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python/blob/main/docs/CAPABILITY-MATRIX.md) and pin the core revision, contract bundle, and ABI/artifact where applicable. For core source examples use `cargo test --workspace --exclude fair-bioheaders-tools-python --locked` with the same corpus pins as [the Rust workflow](../../../../.github/workflows/rust.yml). For installed engine examples follow [the installed suite](../../../../release/installed-suite.sh) and its artifact-specific setup. Route new Python toolkit behaviour to Tools-Python.

## Attribution

Based on the workflow in [Steven Denney](https://github.com/scdenney/open-science-skills), identified in the [source snapshot](https://github.com/molikd/Auto-Empirical-Research-Skills/blob/13131594972d767e25a9d5bc716be76742206beb/skills/54-scdenney-open-science-skills/skills/replication-package/SKILL.md) (SHA-256 `6761e8f2814fc879964bc9df8267085946560f6cdea94dc9139894846d1b4887`). This FAIR bioHeaders workflow was written for the repository using the audit tasks as a reference. The upstream text is © 2026 Steven Denney under [CC BY-NC 4.0](https://creativecommons.org/licenses/by-nc/4.0/). The source also credits [Yusaku Horiuchi's replication-package guide](https://github.com/yhoriuchi/replication-package-guide).
