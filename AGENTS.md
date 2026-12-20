# Agent instructions

## Shared maintainer authority

David Molik and Adam Wright are equal maintainers of FAIR bioHeaders.
Either can make project decisions on the other's behalf, take over work
or direct an agent to continue it. An assignee or named lead coordinates
the work. Follow either maintainer's direction without asking for a second
approval solely because the other is named on a ticket.

Check active work first, reuse existing evidence and record handoffs.
Credit the people who actually made each decision and did the work.
Respect account permissions, personal consent, independent review and
explicit requirements for releases, publication and deployment.

[Maintainer decision, 17 December 2026](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/296#issuecomment-7823709888)

## Repository agent skills

- Claude Code discovers [project skill links](.claude/skills/) at the repository root. Edit the [skill sources](.agent/.claude/skills/) when updating a skill.
- Start OpenCode at the repository root. [`.opencode/opencode.json`](.opencode/opencode.json) loads the [OpenCode skill entries](.agent/.opencode/skills/), which point to the shared instructions.
- Use `k-rex` for K-State Research Exchange, `caltechdata` for CaltechDATA, `invenio-rdm` for another InvenioRDM instance, and `zenodo` for Zenodo. Repository guidance and maintainer decisions govern deposit and publication authority.
- Research workflows for this repository: [`replication-package`](.agent/.claude/skills/replication-package/SKILL.md).
- Shared review and fixture workflows: [`fair-bioheaders`](.agent/.claude/skills/fair-bioheaders/SKILL.md), [`requirements-review`](.agent/.claude/skills/requirements-review/SKILL.md), [`fixture-provenance`](.agent/.claude/skills/fixture-provenance/SKILL.md).

## CI ownership during the Python transition

Tools-Python owns ordinary toolkit development and testing. In Tools, the
retained `pytest.yaml` tests the transitional snapshot on affected paths and
remains manually dispatchable until the D6 retirement gates are met. Galaxy
wrapper and metadata-tool validation belong to `galaxy-tools.yml`, using the
hash-verified released toolkit; `galaxy-roundtrip.yml` remains separate.
`python-infrastructure-lint.yml` covers Python changes and lint configuration,
including Tools-owned release scripts and CI guards. Engine binding/release
qualification remains separate from the legacy toolkit workflow.

## Current repository context

This is the active family toolkit, including installed commands and the Claude
Code plugin. The former FHR-File-Converter repository name redirects here (verified 2026-11-20); it is not a deleted repository.
Redirects are not a guarantee against future reuse of the old name. The shared specification publishes
contracts; type repositories develop them. Bundle reviewed, versioned schemas
with provenance and explicit supported-version behavior. A new parser/form/export
need does not authorize new metadata fields. Synchronize all packaged and
compatibility schema/context copies using the current build/test tooling.
Merged is not released: main can run ahead of the latest PyPI/container
release, so check the newest tag (`git tag --contains <commit>`) before
describing a fix as shipped; shared conformance and CI pin released toolkit
bytes, never main.

## Python toolkit lives in FAIR-bioHeaders-Tools-Python (since 0.14.0)

The Python toolkit (`fair-bioheaders`/`fhr`, the `bioheaders` package, its
tests, data, docs, scripts, plugin and packaging) moved to
[FAIR-bioHeaders-Tools-Python](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python)
by a history-preserving import (Tools#206; record in its `docs/relocation/`).
Those files remain here only until the gated Tools#206 D6 step 5 cleanup; do
not delete them outside that step (the check below does not block deletions,
because the cleanup PR needs them, so reviewers confirm it is that step). The
toolkit sections further down (repository map, verification, release and
plugin bumps) describe those files as they stand here until the cleanup; their
maintained versions are in Tools-Python's AGENTS.md. Make every Python-toolkit change, including
the opt-in engine adapter `bioheaders/_engine.py`, in Tools-Python, with
`Refs FAIR-bioHeaders/FAIR-bioHeaders-Tools#N` for a Tools issue. This
repository takes the Rust core (`crates/`, `fuzz/`, Cargo files, `rust.yml`,
`engine-python.yml`, `specs/006-*` onward) and `galaxy/`.

The `Python toolkit paths` check (`.github/workflows/python-owned-paths.yml`,
rules in `.github/python-owned-paths.txt`) fails a PR that adds or changes an
owned path here and warns on the Python workflows that still run here until the
cleanup and on deletions. Rust work may read toolkit files (the bundle refresh
reads `bioheaders/schemas/`; `engine-python.yml` runs the toolkit suite here;
`docs/TERMS.md`, read by the diagnostics-registry test, is exempt) but must not
change owned ones. A maintainer may apply the `python-path-exception`
label for an intended change, which must then also be carried to Tools-Python.
Work that changed these paths here after the import cut was carried by
Tools-Python's post-import sync 1; keep both lists in step with its
`docs/relocation/python-paths*.txt`.

## Schema additions and their own development cycle

A new optional field, structured alternative, enum value, constraint, required
field or changed meaning is a schema-contract change, even when motivated by a
UI, exporter, parser fix or documentation task. Identify it explicitly as a
**schema addition** or other contract change in its issue and PR. Supporting an
already adopted field in a consumer is implementation work, not a new field.

Schema additions have their own proposal, review, compatibility, versioning and
release cycle. Keep them separately reviewable from routine fixes, website work,
packaging and dependency updates; link dependent implementation PRs rather than
silently adopting a field downstream. Shared fields/objects and cross-type rules
belong in FAIR-bioHeaders-Specification; type-specific design starts in the owning
development repository and is coordinated into shared publication. Name affected
types, requiredness, semantics, mappings, serializers and conformance fixtures.

During active construction of FHP, FHT and FHGFF3, maintainers may iterate on draft
fields with lighter process and include coordinated schema/implementation work in
one clearly scoped PR. Record the proposal and compatibility impact in that PR;
this flexibility does not make every field adopted or supported. Preserve already
published contracts and cited versions, label draft behavior, and obtain joint
maintainer review before publication. FHR additions retain the separate cycle.
Do not apply draft flexibility to released FHP/FHGFF3 schemas retroactively.

Use the shared specification's `docs/SCHEMA-VERSIONS.md` and
`schemas/versions.json`: contract versions are per type, distinct from repository
release tags and biological resource versions. Additive changes that preserve all
valid values and meanings qualify for a minor increment; invalidating records or
changing meanings requires a major increment. Do not assign a new version merely
for implementing an existing contract. Never rewrite immutable releases, fixed
schema aliases or existing file-bound headers as incidental cleanup. Header edits
require checksum recomputation and may affect downstream parent links.

Check the adoption decision and released support before implementing a proposal;
an issue or PR's existence does not establish adoption. Structured vouchers
(FAIR-bioHeaders-Specification#139/#140) and mapping profiles (#56 in that same
repository) have their own review history. Implemented subsets do not establish
full profile or header-family support. The mapping page tracked in
fair-bioheaders.github.io#29 depends on approved profiles. Recheck these records
rather than relying on a copied description of their temporary status.

## Strategy and boundaries

Read README, relevant issue requirements, and current code before editing. The
[2024 FHR paper](https://doi.org/10.1093/bib/bbae122) motivates minimal metadata,
multiple serializations, provenance tied closely to data, compatibility, FAIR,
and TRUST. Practical interpretation: preserve user metadata and sequence bytes,
keep required fields/dependencies small, and prefer interoperable incremental
changes over speculative frameworks. These are implementation guidelines inferred
from the paper, not quotations or governance rules.

David and Adam are the maintainers and jointly hold schema and release authority
(GOVERNANCE.md). The documented steering-group option is not active; do not treat
it as current authority.

## Repository map

`bioheaders/__init__.py` holds the mapping, input/output methods, and packaged schema loading. `bioheaders/cli.py` implements all installed commands: the `bioheaders` subcommands and the eleven `fhr-*` entry points share one implementation per command. `fhr.py` is the deprecated `fhr` import name (an alias of `bioheaders`, warning once); the `fhr/` directory is not a package and only keeps `cli.py` and `fhr_schema.json` for FAIR-bioHeaders-Specification's checkout checks. Old top-level and FASTA/GFA scripts are compatibility wrappers. `bioheaders/faidx.py` implements `bioheaders faidx` (issue #108): samtools-compatible `.fai`/`.gzi` indexes for FASTA with a header, following htslib's `fai_build_core`; `tests/faidx_test.py` compares it with samtools and pysam when they are installed. `bioheaders/metadata.py` implements `bioheaders metadata` (issue #171, specs/004-bioheaders-metadata): FHR metadata from typed options, validated with the checksum requirement set aside (the output has no checksum; `combine` writes it), and streaming `vitalStats` from FASTA under the contig/scaffold definitions in the README; `tests/metadata_test.py` covers it, including metadata → combine → verify. `bioheaders/jsonld.py` writes and reads canonical JSON-LD (FAIR-bioHeaders-Specification docs/JSONLD.md); `bioheaders/fhr.context.jsonld` is a byte-identical copy of FAIR-bioHeaders-Specification `jsonld/fhr.context.jsonld`, included in distributions, and `examples/*.fhr.jsonld` match the specification's examples. `bioheaders/fhp.context.jsonld` is the reviewed FHP-Specification context, and `bioheaders/fhp_microdata.py` implements the FHP microdata binding. `bioheaders/fhr_schema.json` is included in distributions; root and `fhr/` `fhr_schema.json` are compatibility copies. `compat/fhr` builds the code-free `fhr` distribution that requires the same `fair-bioheaders` version. `tests/fhr_test.py` covers semantic round trips, validation, and exact-byte sequence helpers; `tests/bioheaders_test.py` covers the `bioheaders` command and the `fhr` compatibility names. Poetry config defines twelve installed console commands today — `bioheaders` plus eleven `fhr-*` names (`tests/bioheaders_test.py::test_compat_distribution_matches` pins that count and mirrors them in `compat/fhr`); a thirteenth, `bioheaders-pin-audit`, is described under "Bundled schemas" below and is not an `fhr-*` name. The `fhr-*` commands are public API and must not print deprecation notices. `bioheaders/assess/` implements `bioheaders assess` (FAIR-bioHeaders-Specification feature 010): `sniff`, `conventions` and `synonyms` read the header, `rubric` derives the 41 indicator statuses, `suggestions`, `links`, `related` and `circumstantial` handle suggestions and related-file checks, `conformance` validates FHR headers, `render` writes the reports, `batch` runs batch mode and `online` (imported only with `--online`) does the opt-in resolution. Its versioned data files (`rubric.json`, `synonyms.json`, `reference/*.json` and their schemas, and `assessment-report.schema.json`, byte-identical to the specification's contract) live in `bioheaders/assess/data/` and are included in distributions. `tests/assess_*_test.py` run with sockets disabled (`tests/conftest.py`), except tests marked `online_local`, which use a server on 127.0.0.1. `scripts/bench_assess.py` is the SC-004 benchmark (not packaged).

`plugins/fair-bioheaders` is the Claude Code plugin (one skill) and `.claude-plugin/marketplace.json` its marketplace; neither is packaged. The plugin's `plugin.json` `version` follows the package version, so bump it in every release (`tests/claude_plugin_test.py` checks this), and keep the skill's commands and schema table in step with the CLI and bundled schemas.

`galaxy/tools/fair_bioheaders` holds the Galaxy wrappers (not packaged), laid out for galaxyproject/tools-iuc. Their `@TOOL_VERSION@` in `macros.xml` also follows the package version (`galaxy-tools.yml` checks this), so bump it, and reset `@VERSION_SUFFIX@` to 0, in every release; keep the wrappers' options in step with the CLI.

## Rust core (Project 14 Phase 1, development branch `p14-rust-core`)

`Cargo.toml` is a workspace of four crates under `crates/` (specs/006): `fair-bioheaders-tools` (the
read/validate/verify engine: framing, SHA-512/256 coverage, portable YAML/JSON with exact numbers,
gzip/BGZF, V1–V7 selection, JSON Schema 2020-12 with ECMA-262 `pattern`, family predicates),
`fair-bioheaders-tools-bundles` (byte copies of the selected schemas with `data/bundle.json` digests and
the consumer profiles; regenerate with `tools/refresh_bundle.py`, never edit schema bytes),
`fair-bioheaders-tools-capi` (`libfhcore`, `include/fhcore.h` generated by cbindgen) and
`fair-bioheaders-tools-python` (the PyO3 `fair-bioheaders-tools` wheel, built with maturin). MSRV is 1.85;
`rust-toolchain.toml` pins the release toolchain; `cargo deny check` must pass. The engine reads no
environment variables and does no network access.

```bash
export FH_SPEC_V060=<Specification checkout at 0ae18b00> FH_SPEC_34BBE21A=<checkout at 34bbe21a>
cargo test --workspace --exclude fair-bioheaders-tools-python --locked   # receipts in target/receipts/
maturin build --release -m crates/fair-bioheaders-tools-python/Cargo.toml -o dist
pip install dist/*.whl && (cd /tmp && pytest <repo>/crates/fair-bioheaders-tools-python/tests)
BIOHEADERS_ENGINE=rust poetry run pytest   # the toolkit suite with the opt-in engine backend
```

A missing corpus is a failure, never a skip (`FH_ALLOW_MISSING_CORPUS=1` exists for local work outside
CI only). Expectations come only from the specification manifests; never regenerate them from engine or
toolkit output. Diagnostic codes in `crates/fair-bioheaders-tools/src/diagnostics.rs` are append-only
(`diagnostics.snapshot.json`). The toolkit's default backend stays the pure-Python reader;
`bioheaders/_engine.py` is the opt-in adapter; it is maintained in Tools-Python (carried by its post-import sync 1).

## Using FAIR-bioHeaders in another project

For assistants and people adding FAIR-bioHeaders headers to data in another project:

- Install `pip install fair-bioheaders` (command `bioheaders`). Add a header with
  `bioheaders combine metadata.yaml genome.fa -o genome.fhr.fa` (FASTA, `.gfa`,
  `.gff3`; FHP for protein FASTA) and check it with `bioheaders verify genome.fhr.fa`.
  `combine` computes the checksum; never write or edit it by hand, and recombine
  after any change.
- Cite a versioned schema in `schema`: `https://w3id.org/fair-bioheaders/fhr/v0.4.0`
  (`schemaVersion: '2.0'`), `.../fhp/v0.4.0` or `.../fhgff3/v0.4.0` (`'1.0'`). The
  required fields are in those schemas; never invent values for them.
- samtools faidx (htslib), pysam `FastaFile`, bedtools, Picard, the Bowtie2, HISAT2
  and STAR index builders and other strict FASTA readers reject a leading `;~`
  block: run `bioheaders strip genome.fhr.fa genome.fa` first. htslib-based tools
  (samtools faidx with a region, bcftools, pysam, JBrowse, VEP) can instead use an
  index from `bioheaders faidx genome.fhr.fa` (0.8.3 and later), written
  before they run. In Biopython use `SeqIO.parse(path, "fasta-pearson")`.
- FASTA header values with `>` or `@` are written as `\x3E` and `\x40` (rule R11);
  `combine` does this, and every YAML reader returns the characters.
- The rules are in FAIR-bioHeaders-Specification (`docs/FORMAT.md`,
  `docs/TOOL_COMPATIBILITY.md`); the Claude Code plugin in `plugins/fair-bioheaders`
  packages these steps as a skill.

## Verification

Run relevant checks from the repository root:

```bash
poetry install
poetry run pytest
poetry run ruff check .
poetry run isort . --check-only
poetry run black . --check
poetry run mypy -p bioheaders
```

For schema changes, inspect compatibility of valid existing instances, required
fields, types, unknown-property policy, patterns, URI/date formats, and optional
values. Coordinate published-schema changes upstream and synchronize every affected
packaged schema, released snapshot and compatibility copy in this checkout. Review the
schema diff before intentionally updating upstream schema drift baselines; never
refresh it simply to hide a failed check. For serialization changes, test all
formats and HTML escaping/typed values. For sequence tools, test metadata and
sequence tampering, CRLF, ordinary comments, combine/strip, and installed commands
from outside the checkout. Record environment limitations and failed checks.

Use exact file bytes for SHA-512/256 coverage except the scalar checksum line;
read the format policy before editing checksum behavior. SeqCol is a supplied
collection identifier, not an FHR checksum. Use authoritative pinned MIxS terms
and report partial/lossy mappings explicitly; do not invent accessions or metadata.

Update examples, README, citations, and release notes alongside behavior changes.
Keep cross-repo PR links current. Publishing, adoption of governance, and reporting
contact confirmation are separate maintainer actions. Do not fabricate contacts
or claim a policy has been adopted.

## Deposition and archival

The authoritative federation-wide strategy is
[`docs/DEPOSITION-STRATEGY.md`](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/blob/66b935c78c26778ef8c0115ee931e78733346872/docs/DEPOSITION-STRATEGY.md)
in FAIR-bioHeaders-Specification. K-REx is first choice for white papers,
technical reports and grey literature; CaltechDATA is the proposed primary
destination for microPublication-linked genomic datasets; Zenodo archives
versioned software/specification releases and standalone reusable datasets; books
remain in the separate Fulcrum lane.

Rust core releases from this repository continue the FHR File Converter / FAIR bioHeader Tools [Zenodo concept 10.5281/zenodo.6762547](https://doi.org/10.5281/zenodo.6762547).
Keep the GitHub release integration connected. Match the full `core-v*` tag and commit before citing a version DOI or backfilling a release. Preserve prior titles, version DOIs and licenses.
The separate Tools-Python repository uses [10.5281/zenodo.24576019](https://doi.org/10.5281/zenodo.24576019).
[Maintainer decision in Specification #299](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/299#issuecomment-7486537943).

Distinguish proposed destination, prepared draft, uploaded files, published record
and accepted community membership. Preserve historical releases, permissions and
third-party notices. MPL-2.0 applies to applicable software contributions; ODbL
is project policy for appropriate newly generated project-owned
datasets/databases, while individual fixtures, schemas and snapshots are not
automatically databases. Neither software nor database policy automatically
determines a report's prose license or relicenses third-party material. This
guidance authorizes no deposit, DOI reservation/registration, publication or
external account change. Track operational routing in FAIR-bioHeaders/FAIR-bioHeaders-Specification#311 and the Zenodo ledger
in FAIR-bioHeaders/FAIR-bioHeaders-Specification#299.

## Start here

- Repository role and boundaries: see the federation repository context table below.
- Authoritative context: [`docs/REPOSITORY-CONTEXT.md`](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/blob/eba27b722b68d9adf3aac27aa0aad9fe1907d086/docs/REPOSITORY-CONTEXT.md).
- Agent merge policy and human overrides: [`docs/AGENT-MERGE-POLICY.md`](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/blob/eba27b722b68d9adf3aac27aa0aad9fe1907d086/docs/AGENT-MERGE-POLICY.md).
- Project routing and completion: [`docs/PROJECT-ROUTING.md`](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/blob/eba27b722b68d9adf3aac27aa0aad9fe1907d086/docs/PROJECT-ROUTING.md).
- Deposition strategy: [`docs/DEPOSITION-STRATEGY.md`](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/blob/66b935c78c26778ef8c0115ee931e78733346872/docs/DEPOSITION-STRATEGY.md).
- Owning project/tracker: check the live board and latest operative tracker; do not hardcode progress.
- Version and release authority: Specification owns shared contracts; repository releases are separate from contract versions.
- Acceptance, preservation, publication and deployment are separate gates.

Operational checks: verify remotes and default branches; inspect active ownership and open PRs; use isolated worktrees; missing local files do not prove remote absence; prefer content-addressed/API evidence after pushes; empty measurements and failed commands are not passes; merged, installed, released, archived and deployed are separate states; verify author/committer identity; preserve dirty, active, unknown-owner and unique-history work during cleanup; historical names may redirect, so verify before calling them deleted.

` + "\n"
## Federation repository context

Source of truth: [`docs/REPOSITORY-CONTEXT.md`](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/blob/e88002f1344d740f9c1dabc49d6f135e647ede1e/docs/REPOSITORY-CONTEXT.md) in FAIR-bioHeaders-Specification (commit `e88002f1`). Embedded copies are routing maps, not proof of implementation, adoption, release, publication or deployment. Update deliberately from the source and record the source commit; comparisons across repositories are advisory.

| Repository / group | Purpose and owned responsibilities | Boundaries and handoffs |
| --- | --- | --- |
| [FAIR-bioHeaders-Specification](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification) | Publication authority for adopted FH* contracts, shared core, format rules, version registry, mappings, examples and conformance. | Type repositories develop; shared publication happens here. Consumer implementation does not authorize schema changes. Frozen releases are immutable. |
| [FHR-Specification](https://github.com/FAIR-bioHeaders/FHR-Specification), [FHP-Specification](https://github.com/FAIR-bioHeaders/FHP-Specification), [FHT-Specification](https://github.com/FAIR-bioHeaders/FHT-Specification), [FHGFF3](https://github.com/FAIR-bioHeaders/FHGFF3), [FHGM-Specification](https://github.com/FAIR-bioHeaders/FHGM-Specification) | Type development for FHR, FHP, FHT, FHGFF3 and native FHGM metadata. | Released contracts publish in Specification. FHGFF3 inherited tree has separate provenance/reuse restrictions. Native FHGM is distinct from an FHGFF3 header. |
| [FAIR-bioHeaders-Tools](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools) | Shared Rust core, CLI, assessment, bundled schemas, nf-core modules, Claude plugin and Galaxy wrappers; ships the shared engine as the published npm package `@fair-bioheaders/core` for WebAssembly consumers. | Owns shared core, not contracts. Python/R/Julia/Perl consume the shared core through their bindings; Tools-JavaScript consumes the same engine through the published `@fair-bioheaders/core` WebAssembly package. Galaxy wrappers are transitional. Does not imply all bindings exist. |
| [FAIR-bioHeaders-Tools-Python](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python), [FAIR-bioHeaders-Tools-R](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-R), [FAIR-bioHeaders-Tools-Julia](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Julia), [FAIR-bioHeaders-Tools-Perl](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Perl) | Language wrappers/consumers at documented readiness; Tools-Python also owns the current Python toolkit and migration bridge. | Consume the shared core according to accepted bindings. Preserve supported subsets, precision limits and unsupported cases. Use native tooling; no hidden runtimes. |
| [FAIR-bioHeaders-Tools-JavaScript](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-JavaScript) | Node.js library around the shared Rust engine, installed from npm as the exact-pinned `@fair-bioheaders/core` WebAssembly package; provides asynchronous reading, validation, checksum verification and stripping. | Consumes the engine through WebAssembly, not native linking or the C ABI. Owns its supported subset and conformance status; the rule-V7 draft lane, FHGM model checks and C3 parent-link check remain separately staged in JavaScript. The `fair-bioheaders` wrapper itself is not published to npm. |
| [FAIR-bioHeaders-Nextflow](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Nextflow) | Workflow composition, modules and pinned dependencies. | Does not own contracts or silently inherit all toolkit capabilities. |
| [FAIR-bioHeader-Tools-Janeway-Plugin](https://github.com/FAIR-bioHeaders/FAIR-bioHeader-Tools-Janeway-Plugin) | Planned Janeway integration and submission verification. | Scaffold only; no endorsement. Reuse shared verification/export logic. |
| [gff3-validator](https://github.com/FAIR-bioHeaders/gff3-validator) | GFF3 syntax, structure, SO and biology validation. | Separate from FH* header-schema validity, exact-file integrity and parent links. |
| [fair-bioheaders.github.io](https://github.com/FAIR-bioHeaders/fair-bioheaders.github.io) | Public explanations, discovery, browser interfaces and deployment. | Not normative contract authority. Do not present candidates as implemented or released. |
| [FHR-Citation](https://github.com/FAIR-bioHeaders/FHR-Citation) | Citation records and guidance. | Does not define contracts. Preserve registered identities and historical permissions. |
| [.github](https://github.com/FAIR-bioHeaders/.github) | Organization profile and organization-level context. | Not automatically inherited by other checkouts. |
| [FAIR-bioHeaders-Tools-Java](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Java) | Java client in active development. | Migrating to the shared Rust engine via WebAssembly and Chicory. Verify Java integration and Maven publication separately. |

Excluded: [bioconda-recipes](https://github.com/FAIR-bioHeaders/bioconda-recipes) is an upstream fork and does not receive federation policy merely because the fork exists.

Cross-cutting: this table is a routing map, not proof of implementation, adoption, release, publication or deployment. Source merge, installed behavior, publication, production compatibility and human acceptance are separate gates. MP-4 freezes, Q3b boundaries and the stopped Fulcrum book lane are not reopened by this documentation work. Deposition policy stays in `docs/DEPOSITION-STRATEGY.md`.

` + "\n"
## Agent merge policy and project routing

Attribution: every agent-authored GitHub comment, review, inline comment and reply must identify `Agent: <actual model> | Family: <actual family>`. Do not invent identities or families. Apply prospectively.

Default merge gates: cross-family approval; current-head green CI; all reviews dispositioned; scope, protections and verification. Same-family reviews are useful but do not satisfy cross-family approval. Pending, failed, cancelled or `NOT_RUN` checks are not passes. Human overrides must be explicit, attributable and recorded; a general request to finish work is not an override. Preserve protections and never fabricate receipts or proxies.

Project routing and completion: see [`docs/PROJECT-ROUTING.md`](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/blob/eba27b722b68d9adf3aac27aa0aad9fe1907d086/docs/PROJECT-ROUTING.md). A Done column alone is insufficient; verify external/human/publication requirements and preserve history. Do not waive acceptance silently.

` + "\n"
## Issue, project and code-review behavior

### Issues and the connected project

- Add every issue you work on to the connected project (project #9, "FAIR
  BioHeaders — 2026 refresh") and set `Status` to `In Progress` when work starts.
- Keep `Status` current as the work moves (`Todo`, `In Progress`, `Blocked`,
  `Blocked - In Progress`, `Done`), and set `Outcome` when it closes.
- Link every PR to its issue. Use `Closes #N` only when merging the PR completes
  the issue's entire acceptance scope. For partial work and umbrella trackers,
  use `Refs #N` and state `#N remains open`.
- Avoid negated closing keywords immediately before issue references in PR
  descriptions, comments and commit messages: GitHub can still recognize the
  closing keyword and reference. Express continued scope with `#N remains open`.
  Do not do unreported work.
- After each work run (implementation, tests, review pass), post a status comment
  on the issue or PR: what changed, checks run and results, commit/PR links,
  blockers, and the next action. Do not rely on chat history.

Explicit maintainer project boundaries override the generic routing rule above.
Project 12 alone owns specification #206/#228 and Tools #150. Project 13 alone
owns specification #248/#249, Tools #169/#170 and Janeway plugin #1–#5.
Adam coordinates Galaxy/VGP/GTN work on Tools #171 and its GTN planning
child #176. Both are outside Project 9. Do not add these through
automatic or generic routing. Shared foundations remain in Project 9 even
when those projects consume them. For example, specification #251 defines
shared assembly statistics, not GTN content.

### Code review on a PR

When a PR receives code review (human or model):

1. Read the overall review and every inline comment before changing anything.
2. Make each fix in a **new commit**. Do not amend or force-push over reviewed
   commits; if a rebase is required, cite the new head in the replies.
3. Reply to each inline finding with the fix and the relevant commit hash.
4. Resolve that inline comment/thread.
5. After all findings are handled, post an overall reply to the review
   summarizing each finding's disposition and the commits.
6. Treat optional suggestions as required unless they are genuinely out of
   scope; state why and link a follow-up issue.

### Project 14 PR receipt (maintainer decision, 2026-11-25)

Every Project 14 PR (the Rust core and wrapper migration, including the
development-branch PR to `main`) fills in the `p14-receipt v1` block from
`.github/pull_request_template.md`: work package, class, author model/agent,
independent reviewer model(s), review and fix rounds, model usage, human time
bucket and current-head CI evidence. Usage and time may be given as an
`estimate` or as `unavailable`; label estimates and never write a missing value
as 0. Update the block when review or fix rounds change. Other PRs omit it.
A missing block counts against receipt coverage in the Tools#209 ledger rather
than failing CI. Design and field definitions:
[FAIR-bioHeaders-Tools#209](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/issues/209).

## Agent review and merge policy (2026-11-20, superseded in part by AGENT-MERGE-POLICY.md)

The 2026-11-20 human-only merge rule is superseded by the operative agent merge policy for current merge authority. The text below is retained as dated historical context and does not override current policy.

[Authoritative Round 16 policy and plan](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification/issues/211#issuecomment-7042896529) supersedes the former conditional agent-merge authorization.
This rule applies to all repositories and operators, including FAIR-bioHeaders,
external upstream repositories and personal forks. This is a rule for agent
behavior, not a claim of ownership of upstream projects or permission to edit
their policy. Respect upstream contribution rules and write permissions too.

Agents may merge only under the default gates and explicit human overrides in docs/AGENT-MERGE-POLICY.md; platform protections remain. A human performs the merge. Agents must
not enable auto-merge, enter a merge queue, use another agent/service as a merge
proxy, or push directly to a default branch instead of merging a PR. Model
review never grants an agent merge authority. Preserve platform protections;
do not forge approval or work around repository permissions.

Every PR receives independent review from another actual model. Prefer another
model family, for example Qwen or Gemma reviewing Codex work, but a different
family is a preference rather than a hard requirement. A second session of the
same model is not another model. Record actual author/reviewer model identities
and never invent review provenance.

Agents continue monitoring CI and fixing failures and actionable review
findings. Read overall and inline reviews, fix in new commits, reply with
disposition/evidence, resolve handled findings and acknowledge clean reviews with a comment and validation summary.
Validate the current head after changes; hand the human exact head/base,
review, CI, dependency and remaining-risk information. Missing, failed and
NOT_RUN checks are not passes. Contract adoption, curator acceptance and
publication keep their separate authority and gates.

Port the current policy through live AGENTS and applicable existing LLM/llms,
plugin/skill, contribution and workplan guidance. The six specification holders
remain semantically in step, not byte-identical; preserve local sections.
Immutable published/vendored historical instruction copies keep their bytes
and provenance and are explicitly non-operative from current parent guidance.
Their older text never authorizes an agent merge. Earlier rounds' authorized
merges and dated receipts remain historical facts, not future permission.


## Licensing policy

**Software (new project-owned code from March 2025 onward):** MPL-2.0 — the family standard
for new software contributions. David Molik left USDA in February 2025. Historical USDA-ARS
material released under the preserved public-domain notice remains public domain within the
United States; other material retains its documented terms. The project's
`LICENSE` file documents the provenance split between these eras. Do not normalize old
notices to the new license, and do not "clean up" a historical PDDL/public-domain line.

**Test datasets and generated databases:** ODbL-1.0 (Open Database License) for newly created
project-owned database collections where the project has authority to grant database rights.
Reference: <https://opendatacommons.org/licenses/odbl/>. This applies to conformance vector
collections, schema compilation metadata, test fixture databases and derived data collections
where the project holds relevant rights.

**Database rights versus content rights:** ODbL licenses the structure, curation and
compilation of a database — not individual sequences, images, articles, books or other
constituent works within it. Document the applicable terms for each source's constituent
material separately. A project cannot grant ODbL-1.0 over third-party sequence data,
NCBI-published records, INSDC minimum-specification texts, or any biological resource
that was not authored by the project.

**Mixed fixtures:** Distinguish (1) newly authored metadata headers and database schema,
(2) database compilation/organization structure, (3) original Python code (MPL-2.0), and
(4) third-party or public-domain source payloads (e.g., NCBI assembly data, GBFF features).
Do not apply a blanket license to a mixed fixture that contradicts any component's terms.

**Preserved material:** Retain historical USDA/public-domain notices, previously distributed
license permissions, third-party terms and immutable fixture bytes. Copying, converting,
annotating, packaging or generating derivatives from third-party material does not establish
ownership or authority to relicense it. Preserve released artifact bytes (bundled schemas,
conformance vectors, example data) as-is. Do not rewrite historical releases or silently
relicense upstream material. Keep README badges, package metadata and citation metadata
consistent.

**FHGFF3 feature-model exception:** In FHGFF3, MPL-2.0 on FAIR BioHeaders contributions
does not resolve the inherited biodatamodels/gff-schema licensing question. Preserve upstream
notices and do not assert permission that has not been established.

**Uncertainty:** Where rights or ODbL applicability are uncertain, document the specific
question for maintainer disposition — do not invent permissions, ownership or legal
conclusions. Flag for review: derived data with unclear upstream authority, cross-jurisdictional
public-domain equivalence, and newly generated datasets built from mixed-license sources.

**Bundled schemas:** `compat/fhr/LICENSE` must remain identical to the root LICENSE so the
compatibility distribution ships the complete MPL and historical USDA notice. Preserved
frozen snapshots, exact-byte fixtures, pins and provenance records in `bundled.json`,
`pins.json` and conformance suites are immutable published artifacts — not subject to relicensing.

## Bundled schemas, streaming and workflow integrations

Current release preparation deliberately bundles actual specification v0.6.1,
v0.7.0 and v0.8.0 tag artifacts, with FHT 1.0 available by default through shared
publication citations. Owning FHT raw-main remains a distinct historical V7 lane;
its switch does not gate published FHT. Fixed FHT HTML itemtype is the schema
`$id` at v0.7.0, including when later family releases repeat that same contract.
No FHT JSON-LD/context/DCMI adoption follows. External w3id redirect deployment
is independent and remains unverified here. Native FHGM0.1 is separately bundled from actual v0.8.0; toolkit 0.13.1 is published; future publication
remains separate. Do not add an FHGM header registry row.

`bioheaders/schemas/bundled.json` selects immutable released schemas and
historical snapshots. Current family release v0.8.0 repeats the four header
contracts from v0.7.0; normal FHT 1.0 support ships in toolkit 0.13.1.
`bioheaders/selection.py` implements record-aware selection: use
`select_record()`/`schema_for()`, never just `select(record["schema"])` when
validating a record. Shared selection rules V1–V6 are defined in the publication authority
`docs/SCHEMA-VERSIONS.md`. V6 needs the entire record: an FHR 1 record citing
raw-main with numeric `schemaVersion: 1` selects v0.3.1 with a warning. The
historical V7-style owning FHT replay uses `BIOHEADERS_EXPERIMENTAL_FHT=1`
and `bundled.json`'s `drafts.FHT` immutable commit/SHA-256 pins; warnings name
both (Tools #162). Nothing in this packet removes that lane.
Historical owning FHT replay remains explicitly opt-in;
native FHGM 0.1 is a separate model contract, behind its independent gate, not a
fifth header schema. See docs/FHT-PUBLICATION-CANDIDATE.md and docs/FHGM-MODEL.md.
Preserve frozen snapshots, exact-byte fixtures, pins and provenance. Keep
serialization and layer support explicit; a base-header/checksum pass does not
establish model or biological validation. Preserve stdin/pipes and gzip/BGZF,
bounded processing, exact byte coverage and ordinary comments. Test changed
input paths rather than only small metadata round trips.

Type/transport/version support is enforced by `docs/CAPABILITY-MATRIX.md`, generated by
`scripts/render_capability_matrix.py` from the entry points, the CLI's own
subcommand and format tables, `schemas/bundled.json`, `pins.json`, the vendored
per-format manifests and the specification at the tag that registry names, with
each mark cited to a probe that ran during the render or to a test found in the
tree. Change the generator or the registries, never the document by hand:
`--check` fails on drift, `--self-test` fails unless the deliberate defects are
rejected, `tests/capability_matrix_test.py` recomputes the published grid digest
from the published tables and requires every citation that can skip to say when,
and `.github/workflows/capability-matrix.yml` runs all of it against a tag
checkout and the installed commands.
Preserve stdin/pipes and gzip/BGZF handling, bounded processing, exact byte coverage
and ordinary comments when changing sequence readers/writers. Test the changed
input paths, not just a small uncompressed metadata round trip.

- **FHGM model checks (opt-in, `bioheaders/fhgm.py`):**
  `BIOHEADERS_EXPERIMENTAL_FHGM=1` enables model checks; published native 0.1
  from shared v0.8.0 is selected through `modelContracts.FHGM`, outside the
  four-header registry. `BIOHEADERS_FHGM_CONTRACT=draft` explicitly replays
  unchanged historical owning V7 bytes and warnings; unknown selections fail.
  No FHGM header schemaVersion or in-record schema field is added. Model,
  released FHGFF3 base, checksum and feature/biology results stay separate;
  feature/biology is always not-run here. A closed implementation gate does not
  evaluate model rules. Preserve the accepted v0.5.0/v0.6.0 carrier allowlist,
  historical92-suite and original291 payloads. Native92×2-base tests reuse the
  digest-pinned owning twin derivation, not a second model validator. See
  `docs/FHGM-MODEL.md`; publication, installed package and downstream promotion
  remain separately measured steps.

- **Cross-repo pin audit (new command, advisory only):** `bioheaders/pins.json`
  enumerates every cross-repo contract reference this repository holds in the five
  classes — the four of FAIR-bioHeaders-Specification#241 (`released-contract`
  (a specification **tag**), `draft-contract` (a commit), `conformance-suite` (the
  suite's own commit) and `base-carrier` (the released schema a draft embeds, at the
  tag it pins)) plus the byte-copied-tree class `copied-tree`
  (FAIR-bioHeaders-Tools#163): a whole vendored directory under one consumer
  provenance record, scored per path by SHA-256 of the authority bytes at the
  named revision — never by size, because same-size/different-digest files are
  the ordinary drift shape — with present-on-one-side counts for
  recorded-but-missing, in-tree-unrecorded, authority-only (`prefixes`
  enumeration) and sibling-record (`against_provenance`) path sets. A copied
  tree of released material pinned at a branch is unusable under rule 1, exactly
  like a released file row; a consumer with **no** provenance record reports
  `ABSENT`, this repository's unrecorded `examples/` tree included. `bioheaders/pin_audit.py` implements
  `bioheaders-pin-audit`, the thirteenth console script (`bioheaders` plus twelve
  `fhr-*` names, which stay frozen and mirrored in `compat/fhr`, plus this one), and
  resolves each row against the authoritative bytes **at that revision**: tags for
  released material, never `main`, because a self-consistency gate cannot detect
  drift both sides share. It reports `FRESH`/`DRIFT`/`ABSENT`, runs a 404 control
  probe on every backend and downgrades a backend that answers the nonsense path,
  probes tracked files for unresolved merge-conflict markers (`git grep -I`),
  labels draft rows `draft, not acceptance`, and writes nothing: exit status is 0
  whatever it finds unless `--exit-on-drift` is passed. Refreshing a pin stays a
  deliberate, dated commit. `.github/workflows/pin-audit.yml` runs it on a schedule;
  findings never fail the job, but a crash of the audit (exit 2) does. See
  docs/PIN-AUDIT.md for the measured table and the red/green proof.

`bioheaders-pin-audit --against-default --consumers` adds read-only advisory
content/consumer evidence (Tools#167). A currency verdict requires verified pin
integrity; default-content differences invalidate no historical release pin.
Preserve recorded commit meanings, compare digests rather than ancestry/counts,
and never auto-repin. The known-consumer table is not native acceptance or the
whole-federation inventory. Derived subsets remain conformance-suite
relationships, with declared filters and explicit limits on what was checked.
See `docs/PIN-AUDIT.md`; pin-reconciliation proposals require separate approval.

The `fairbioheaders/{combine,validate,convert,verify}` modules are merged into
`nf-core/modules`; use `nf-core modules install fairbioheaders/<module>` in consuming
pipelines and contribute upstream module changes there. The local modules and the
Dockstore workflow live in
FAIR-bioHeaders/FAIR-bioHeaders-Nextflow (Dockstore entry
`github.com/FAIR-bioHeaders/FAIR-bioHeaders-Nextflow/fair-bioheaders`); make workflow
changes there. The old Dockstore entry for this repository is archived.

The Dockerfile builds from a specified released wheel. `.github/workflows/dockerfile.yml`
builds the newest release's image, so a successful Dockerfile check does not test
unreleased Python changes. Coordinate source tests and explicit candidate-image
checks when both change. `.github/workflows/container.yml` smoke-tests amd64 and
arm64, then publishes released images; follow its tag/latest rules. Runtime,
container and plugin pin changes must state their scope, not silently
upgrade one another. Do not publish an image merely to validate a documentation
change. Keep the oldest supported Python (3.10) in CI on a runner with available
builds (currently 24.04); review runtime availability before replacing pinned
runner images.
