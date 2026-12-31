# FAIR-bioHeaders Tools

[![Rust core tests](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/actions/workflows/rust.yml/badge.svg?branch=main)](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/actions/workflows/rust.yml)
[![Specification DOI](https://img.shields.io/badge/Specification_DOI-10.5281%2Fzenodo.6762549-blue)](https://doi.org/10.5281/zenodo.6762549)
[![Tools concept DOI](https://img.shields.io/badge/Tools_concept_DOI-10.5281%2Fzenodo.6762547-blue)](https://doi.org/10.5281/zenodo.6762547)

The shared Rust engine of [FAIR-bioHeaders](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Specification):
it reads, validates, verifies, combines, strips, converts and migrates metadata
headers in FASTA, GFA and GFF3 files and in YAML and JSON, and checks that a
sequence still matches the checksum in its header. This repository also holds
the engine's C, Python and WebAssembly bindings and the Galaxy tools.

## Which package do I need?

| You want | Install |
| --- | --- |
| The `bioheaders` command, or the Python library | `pip install fair-bioheaders`, from [FAIR-bioHeaders-Tools-Python](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python) |
| The engine from Python | `pip install fair-bioheaders-tools` ([guide](crates/fair-bioheaders-tools-python/README.md)) |
| The engine from JavaScript | `npm install @fair-bioheaders/core` ([guide](crates/fair-bioheaders-tools-wasm/README.md)) |
| The engine from Java | `io.github.fair-bioheaders:fair-bioheaders-core-wasm` on Maven Central ([guide](crates/fair-bioheaders-tools-wasm/README.md)) |
| The engine from C, or from a language that calls C | `libfhcore` and `fhcore.h`, built from [`crates/fair-bioheaders-tools-capi`](crates/fair-bioheaders-tools-capi/README.md) |

The Rust crates are not on crates.io yet.

The Python toolkit used to live here. Its commands, Python API, container image
and Claude Code plugin, with their documentation, are now in
[FAIR-bioHeaders-Tools-Python](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools-Python#readme).

## Repository layout

- `crates/fair-bioheaders-tools`: the engine.
- `crates/fair-bioheaders-tools-bundles`: the schemas of every supported
  Specification release, with their digests.
- `crates/fair-bioheaders-tools-capi`, `-python` and `-wasm`: the bindings.
- `galaxy/`: the Galaxy tools.
- `examples/` and `tests/`: sample files the engine's tests read.
- `bioheaders/assess/data/`: three assessment schemas, kept because their
  addresses here are published.
- `specs/`: the design of each feature.

[CHANGELOG](crates/CHANGELOG.md) lists what each engine release changed and
[STABILITY](STABILITY.md) says what may change between releases.

## Build and test

```bash
cargo build --release -p fair-bioheaders-tools-capi
cargo test --workspace --exclude fair-bioheaders-tools-python --locked
```

The conformance tests need checkouts of the Specification; see
[AGENTS](AGENTS.md#rust-core-project-14).

## Nextflow modules and Dockstore workflow

The `fairbioheaders/combine`, `fairbioheaders/validate`, `fairbioheaders/convert`
and `fairbioheaders/verify` modules are now available in
[nf-core/modules](https://github.com/nf-core/modules/tree/master/modules/nf-core/fairbioheaders).
The final module, `verify`, was merged on November 13, 2026 in
[nf-core/modules#13635](https://github.com/nf-core/modules/pull/13635).
Install the modules you need from your pipeline directory with the nf-core tools:

```bash
nf-core modules install fairbioheaders/combine
nf-core modules install fairbioheaders/validate
nf-core modules install fairbioheaders/convert
nf-core modules install fairbioheaders/verify
```

Keep the installed module revisions recorded in your pipeline's `modules.json`;
upstream module availability is separate from the toolkit's Python releases.

The Nextflow workflow and its local modules are maintained in
[FAIR-bioHeaders/FAIR-bioHeaders-Nextflow](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Nextflow),
which registers the workflow on [Dockstore](https://dockstore.org) as
[`github.com/FAIR-bioHeaders/FAIR-bioHeaders-Nextflow/fair-bioheaders`](https://dockstore.org/workflows/github.com/FAIR-bioHeaders/FAIR-bioHeaders-Nextflow/fair-bioheaders).
The earlier Dockstore entry for this repository is archived. The toolkit is also listed
on bio.tools as [`fair-bioheaders`](https://bio.tools/fair-bioheaders).

## Galaxy tools

[`galaxy/tools/fair_bioheaders`](galaxy/tools/fair_bioheaders) holds Galaxy wrappers for
`combine`, `verify` (with `validate`), `strip` and `convert`, for plain and gzip FASTA,
GFA and GFF3 datasets, and for `metadata`, which writes FHR metadata (for `combine`) from
entered values. They are in [galaxyproject/tools-iuc](https://github.com/galaxyproject/tools-iuc/tree/main/tools/fair_bioheaders) (the canonical copy) and on the main Galaxy Tool Shed as [`suite_fair_bioheaders`](https://toolshed.g2.bx.psu.edu/view/iuc/suite_fair_bioheaders) (owner `iuc`). They require `fair-bioheaders` from Bioconda. [`galaxy-tools.yml`](.github/workflows/galaxy-tools.yml) lints them with planemo
and runs their tests against the released toolkit; see [`galaxy/README.md`](galaxy/README.md).

See [CONTRIBUTING](CONTRIBUTING.md), [CODE_OF_CONDUCT](CODE_OF_CONDUCT.md),
[SECURITY](SECURITY.md), and [AGENTS](AGENTS.md) for project guidance.

## Citing FHR

Chicago bibliography entries are used below. Cite the published paper for a
general description of FHR; cite the specification or converter when using that
resource directly. The software and specification links are concept DOIs; for a
specific release, use the corresponding version DOI from Zenodo. Authors and
years follow the records resolved by the concept DOIs at the v0.3 documentation
update, and can change as later records are published.

### Published paper

Wright, Adam, Mark D. Wilkinson, Christopher Mungall, Scott Cain, Stephen Richards, Paul Sternberg, Ellen Provin, Jonathan L. Jacobs, Scott Geib, Daniela Raciti, Karen Yook, Lincoln Stein, and David C. Molik. “FAIR Header Reference Genome: A TRUSTworthy Standard.” *Briefings in Bioinformatics* 25, no. 3 (2024): bbae122. https://doi.org/10.1093/bib/bbae122.

### Specification

Molik, David. *FHR Specification*. Data set. 2022. https://doi.org/10.5281/zenodo.6762549.

### Converter

FAIR-bioHeaders Tools continues the [same toolkit DOI series](https://doi.org/10.5281/zenodo.6762547)
as the FHR File Converter. Preserve the title registered for each archived
release. Match the full tag when citing software. For example, the historical
[toolkit v0.10.0](https://doi.org/10.5281/zenodo.24167067) and Rust
`core-v0.10.0` have distinct version DOIs.
Releases from the separate Tools-Python repository have their
[own concept DOI](https://doi.org/10.5281/zenodo.24576019).

| GitHub release | Zenodo version DOI |
| --- | --- |
| [core-v0.11.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.11.0) | [10.5281/zenodo.25812495](https://doi.org/10.5281/zenodo.25812495) |
| [core-v0.10.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.10.0) | [10.5281/zenodo.25440759](https://doi.org/10.5281/zenodo.25440759) |
| [core-v0.9.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.9.0) | [10.5281/zenodo.25218383](https://doi.org/10.5281/zenodo.25218383) |
| [core-v0.8.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.8.0) | [10.5281/zenodo.25133668](https://doi.org/10.5281/zenodo.25133668) |
| [core-v0.7.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.7.0) | [10.5281/zenodo.25064996](https://doi.org/10.5281/zenodo.25064996) |
| [core-v0.6.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.6.0) | [10.5281/zenodo.24943486](https://doi.org/10.5281/zenodo.24943486) |
| [core-v0.5.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.5.0) | [10.5281/zenodo.24943472](https://doi.org/10.5281/zenodo.24943472) |
| [core-v0.4.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.4.0) | [10.5281/zenodo.24943451](https://doi.org/10.5281/zenodo.24943451) |
| [core-v0.3.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.3.0) | [10.5281/zenodo.24943433](https://doi.org/10.5281/zenodo.24943433) |
| [core-v0.2.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.2.0) | [10.5281/zenodo.24943366](https://doi.org/10.5281/zenodo.24943366) |
| [core-v0.1.0](https://github.com/FAIR-bioHeaders/FAIR-bioHeaders-Tools/releases/tag/core-v0.1.0) | [10.5281/zenodo.24943126](https://doi.org/10.5281/zenodo.24943126) |

**Historical converter citation**

Molik, David, and Adam Wright. *FHR File Converter*. Computer software. 2024. https://doi.org/10.5281/zenodo.6762547.

Machine-readable entries are maintained in
[FHR-Citation](https://github.com/FAIR-bioHeaders/FHR-Citation/blob/main/citation.bib).

## Licensing

[![License: MPL-2.0](https://img.shields.io/badge/License-MPL--2.0-blue.svg)](LICENSE)

New project contributions from March 2025 onward use [MPL-2.0](LICENSE). David Molik left USDA in February 2025. Historical USDA public-domain material remains public domain within the United States; its original notice is preserved in LICENSE. Previously granted permissions and third-party terms remain intact. The project includes both historical material and subsequent MPL-2.0 contributions; file notices and history identify provenance.
