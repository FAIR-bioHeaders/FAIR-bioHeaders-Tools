# Research: W2 writers

## R1. What the reference's YAML is

`yaml.dump(data, Dumper=_Dumper, sort_keys=False, allow_unicode=True)`; `_Dumper` subclasses PyYAML's pure-Python `SafeDumper` (the C emitter is not used with a Python dumper class). Decision: port PyYAML 6.0.4 `Emitter` (`analyze_scalar`, `choose_scalar_style`, `check_simple_key`, `write_plain`/`write_single_quoted`/`write_double_quoted`, indentation state) for the node shapes a metadata tree produces. Alternatives rejected: serde-yaml/saphyr emitters (different quoting, folding and indentation; byte parity impossible).

Details that matter for bytes, all confirmed by the manifests:

- `check_simple_key` adds the length of the `!!str` tag it prepares (5) even though the tag is never written: keys of 123+ characters become `? key` complex keys.
- Plain style needs `_Dumper.resolve` to give `str`: PyYAML's YAML 1.1 resolver (6.0.4 patterns; timestamps are *not* strings here, unlike the reader's R12 rule) and the YAML 1.2 core patterns, plus `y/Y/n/N`.
- Double-quoted escaping with `allow_unicode`: astral characters are still escaped (`\U0001F600`); U+FEFF, U+0085, U+2028/9 always.
- Folding at width 80 for plain, single- and double-quoted scalars outside simple keys; columns count code points.
- Floats: `repr(float).lower()` with `.0` inserted before a bare exponent; Rust's shortest round-trip digits (`{:e}`) equal CPython's `repr` digits. (Correction, Tools#348: not on exact ties, where `repr` rounds to even and `{:e}` rounds up; the writers use `serialize::shortest_nearest`.)

## R2. Checksum stamping

`combined_header`: placeholder `"A"*43 + "="`, header written, `SequenceScan(lead + header + body).checksum()`, header written again. The engine computes the digest with the same `Verify` stream `verify` uses, so the stamp cannot drift from the verifier.

## R3. Known divergences (W0, not changed here)

- PyYAML rejects a tab after a plain scalar in block context; the engine's YAML reader accepts it.
- The reader's YAML 1.1 float pattern `\.[0-9_]+` is PyYAML 5's; 6.0.4 has `\.[0-9][0-9_]*` (`._5` is a string in the reference and non-portable in the engine).
- UTF-8 error reason text is fixed ("invalid start byte") where CPython names the actual reason.
- Schema-layer first-error choice and wording differ for some vectors.
