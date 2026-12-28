// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Types for the FAIR-bioHeaders Wasm host (specs/017-wasm-core,
// contracts/wasm-interface.md).

export type Bytes = Uint8Array | ArrayBuffer | ArrayBufferView | string;

/**
 * A path (Node only): a string, the name's bytes (a `Buffer`, for a name that is not UTF-8; on
 * Windows they must be UTF-8) or a `file:` URL. One that cannot be held exactly (a string with an
 * unpaired surrogate) is `FhError` 3 `"bad-options"`.
 */
export type FilePath = string | Uint8Array | URL;
export type ContainerName = "auto" | "fasta" | "fhp-fasta" | "gfa" | "gff3" | "metadata-yaml" | "metadata-json";
export type Op = "verify" | "validate";

export declare const OP: Readonly<{ VALIDATE: 0; VERIFY: 1 }>;
export declare const CONTAINER: Readonly<{
  AUTO: 0; FASTA: 1; FHP_FASTA: 2; GFA: 3; GFF3: 4; METADATA_YAML: 5; METADATA_JSON: 6; UNSUPPORTED: -1;
}>;
export declare const ERROR_NAMES: readonly string[];
/** `FH_PL_*` flags of a parent-link call. */
export declare const PARENT_LINKS: Readonly<{ REQUIRE_ALL: 1 }>;
/** `FH_FHGM_*`: the `ENABLED` and `EVIDENCE` flags and the contracts `NATIVE` (0.1) and `DRAFT` (the V7 replay). */
export declare const FHGM: Readonly<{ ENABLED: 1; EVIDENCE: 4; NATIVE: 0; DRAFT: 1 }>;
export declare const WASM_INTERFACE: Readonly<{ major: number; minor: number }>;
/** The largest input one call takes (2^31 - 1 bytes); see the crate README for the practical limits per host. */
export declare const MAX_INPUT_BYTES: number;
/** The largest result document decoded (V8's longest string); a larger one is an `FhError` with code 4 (range). */
export declare const MAX_RESULT_JSON_BYTES: number;
/**
 * The largest binary output copied out of the module (2^32 bytes: more than any output can be, as
 * one module buffer is at most 2^31 - 1 bytes); only a lowered `maxResultDataBytes` refuses one, as `FhError` code 4 (range), as is an
 * output the JavaScript heap cannot allocate a copy of. The instance stays usable.
 */
export declare const MAX_RESULT_DATA_BYTES: number;

/**
 * A call failure: `code` is an `FH_E_*` code. 4 (`range`): an input too large for one call, or
 * one the module cannot allocate (the instance stays usable). 9 (`internal`): the instance
 * trapped or an exception escaped the module mid-call; it is `poisoned`, load a new one.
 */
export declare class FhError extends Error {
  readonly code: number;
  readonly error: string;
  /**
   * A machine-readable reason for a few failures, else null. Interface 0.9 has one:
   * `"sequence-changed"`, a combine stream whose second pass differs from its first (code 3).
   * Interface 0.12: a migrate usage error's code (`"pointer-not-found"`, `"bad-options"`,
   * `"bad-ledger"`, `"ledger-conflict"`, ...; code 3), and the host's own `"same-file"` and
   * `"bad-options"` from `checkPaths` and `AtomicOutput`.
   */
  readonly reason: string | null;
  /**
   * A failed migrate call's M9.2 error document (interface 0.12, `snake_case`: `status`
   * `"error"`, `error`, ...), else null (and for host misuse, code 5, and the host's own path
   * checks). It may be null when memory runs out, even for a usage error: `reason` is
   * authoritative.
   */
  readonly document: Record<string, unknown> | null;
}

/**
 * Options of `engine()`. The module reads their JSON as it reads other options: a key given twice
 * (possible only in text passed to `raw`), or a text over the default `metadata_bytes`,
 * `yaml_nodes`, `yaml_depth` or `scalar_bytes`, is an `FhError` with code 3.
 */
export interface EngineOptions {
  /**
   * The support profile; default `"family-1"` (raw-main reads as Specification v1.0.0,
   * earlier-major records by rule V8 with a warning). `"python"` keeps v0.8.0.
   */
  profile?: string;
  limits?: Record<string, number>;
  raise_limits?: Record<string, number>;
  draft_lanes?: string[];
}

export interface Diagnostic {
  severity: "error" | "warning";
  code: string;
  rule: string | null;
  layer: string;
  message: string;
  header_line: number | null;
  byte_offset: number | null;
  byte_len: number | null;
  json_pointer: string | null;
}

export interface Provenance {
  engine_version: string;
  abi_version: string;
  bundle_id: string;
  bundle_manifest_sha256: string;
  spec_commit: string;
  profile_id: string;
  profile_sha256: string;
  limits_applied: Record<string, { value: number; raised: boolean }>;
}

/**
 * Every parsed result is `JSON.parse` of the module's JSON and is lossy in two ways: numbers past
 * 2^53 and decimals become doubles, and an object's integer-like keys ("1", "10") move ahead of its
 * other keys (JavaScript property order), so metadata may not keep its source order. `json` is the
 * exact text: parse it with a lossless JSON reader when either matters.
 */
interface WithJson {
  readonly json: string;
}

export interface Report extends WithJson {
  outcome: "valid" | "invalid" | "unsupported" | "limit";
  container: ContainerName;
  layers: { layer: string; status: string; not_run_reason: string | null }[];
  diagnostics: Diagnostic[];
  selection: {
    header_type: string; release: string; schema_file: string; schema_sha256: string; rule: string; draft: boolean;
  } | null;
  checksum: { stated: string | null; computed: string | null; matches: boolean | null; covered_bytes: number } | null;
  metadata: unknown;
  provenance: Provenance;
}

export interface Check { ok: boolean | null; message: string }

export interface HeaderReportResult extends WithJson {
  status: "report" | "raised" | "limit";
  report: {
    present: boolean; header_type: string | null;
    placement: Check; yaml: Check; checksum: Check; schema: Check; genome_link: Check;
    genome_match: "matched" | "not matched" | "not checked" | null;
    genome_detail: string; warnings: string[];
  } | null;
  inexact: string[];
  /** The divergence marker: the reference raises where the engine reports. */
  reference_raises: { type: string; message: string } | null;
  raised: { type: string; message: string; exact: boolean } | null;
  diagnostic: Diagnostic | null;
}

export interface StripResult extends WithJson {
  status: "stripped" | "rejected";
  header_lines: number | null;
  header_bytes: number | null;
  payload_bytes: number | null;
  written_bytes: number;
  diagnostic: Diagnostic | null;
  /** The payload: all of it from `Engine.strip` (empty when rejected), the bytes released at the end from `StripStream.finish`. */
  payload: Uint8Array;
}

export interface Info extends WithJson {
  engine_version: string;
  abi_version: string;
  wasm_interface: string;
  capabilities: { profiles: string[]; containers: string[]; draft_lanes: string[]; rules: string[] };
  provenance: Provenance;
}

export interface RawResult { rc: number; json: string; data: Uint8Array; handle: number }

export declare class FhCore {
  /**
   * Instantiate from a module or its bytes; with no argument, the `fhcore.wasm` beside
   * `index.js` (read from disk under Node, fetched in a browser). A module that cannot be read
   * is `FhError` 6 (`io`).
   */
  static load(source?: WebAssembly.Module | Bytes): Promise<FhCore>;
  static fromModule(module: WebAssembly.Module): FhCore;
  /**
   * The largest result document decoded (`MAX_RESULT_JSON_BYTES`); a larger one is `FhError` code 4.
   * It can only be lowered: a value that is not an integer from 0 to `MAX_RESULT_JSON_BYTES` is a
   * `RangeError`.
   */
  maxResultJsonBytes: number;
  /**
   * The largest binary output copied out (`MAX_RESULT_DATA_BYTES`); a larger one is `FhError` code
   * 4. It can only be lowered, like `maxResultJsonBytes`.
   */
  maxResultDataBytes: number;
  readonly poisoned: boolean;
  /** The module's linear memory in bytes (it grows, and never shrinks). */
  readonly memoryBytes: number;
  engine(options?: EngineOptions): Engine;
  containerForName(name: string | Uint8Array): number;
  raw(name: string, ...args: (number | Uint8Array)[]): RawResult;
  /**
   * The raw parent-link call (`fh_verify_parent_links`): the target and each parent's label and
   * data copied in (a data object given more than once copied once), the descriptor table built.
   * Never throws on an rc.
   */
  rawParentLinks(
    engineHandle: number,
    targetContainer: ContainerName | number | undefined,
    target: Bytes,
    parents: ParentInput[],
    flags: number,
  ): RawResult;
  /**
   * The raw FHGM call (`fh_fhgm_check_models`): the carrier and each predecessor copied in (an
   * object given more than once copied once), the descriptor table built; `contract` and `flags`
   * (32-bit integers) passed through. Never throws on an rc.
   */
  rawFhgm(engineHandle: number, data: Bytes, predecessors: Bytes[], contract: number, flags: number): RawResult;
  /** An export that returns a number, not a result handle (`fh_alloc`, ...); pointers and lengths come back unsigned. */
  rawNumber(name: string, ...args: number[]): number;
  rawVoid(name: string, ...args: number[]): void;
}

export declare class Engine {
  readonly core: FhCore;
  readonly handle: number;
  info(): Info;
  verify(data: Bytes, options?: { op?: Op; container?: ContainerName | number }): Report;
  validate(data: Bytes, options?: { container?: ContainerName | number }): Report;
  stream(options?: { op?: Op; container?: ContainerName | number }): Stream;
  verifyChunks(chunks: AsyncIterable<Bytes> | Iterable<Bytes>, options?: { op?: Op; container?: ContainerName | number }): Promise<Report>;
  headerReport(label: string, data: Bytes, genome?: { label: string; bytes: Bytes; container?: ContainerName | number }): HeaderReportResult;
  strip(data: Bytes, options?: { container?: ContainerName | number }): StripResult;
  /** A chunked strip in bounded memory. */
  stripStream(options?: { container?: ContainerName | number }): StripStream;
  /**
   * Strip chunks, handing each released payload piece (at most about 2 MiB) to `onPayload`, which
   * is awaited before the next piece: return a promise that settles when the sink took the piece
   * (backpressure). Resolves to the `stripped` result (without `payload`); a rejection throws
   * `FhStripRejected`, possibly after payload went to `onPayload` (its `written_bytes`).
   */
  stripChunks(
    chunks: AsyncIterable<Bytes> | Iterable<Bytes>,
    onPayload: (piece: Uint8Array) => void | Promise<void>,
    options?: { container?: ContainerName | number },
  ): Promise<Omit<StripResult, "payload">>;
  /**
   * The GA4GH sequence collection of a FASTA (its FHR header skipped, gzip/BGZF decoded). A
   * collection over the engine's `seqcol_memory_bytes` limit (interface 0.5; 256 bytes per record plus
   * twice its name; default 2 GiB, about 7 million records with 16-25-byte names; lower it with the
   * engine option `limits` or raise it with `raise_limits`, as far as the module's memory goes) is
   * `rejected` with `LIMIT.seqcol-memory-bytes`, once the whole input was read (a later framing error wins).
   * A collection with more than about 512 MiB of names (computed natively at the default) always
   * has a document over `MAX_RESULT_JSON_BYTES`: FhError code 4, after the work is done; lower
   * `seqcol_memory_bytes` to 1 GiB (2^30) for a `rejected` result instead.
   * The module's memory holds the input beside the collection, which grows to about the limit plus
   * the allocator's fragmentation: read a large FASTA with `seqcolChunks`. If memory runs out first,
   * the call throws `FhError` code 4 (range) saying so: a condition of the host, not of the file.
   */
  seqcol(data: Bytes): SeqColResult;
  /**
   * A chunked SeqCol. Each feed digests its whole chunk synchronously: feed modest chunks (64 KiB
   * to a few MiB). Feeds answer need-more until `finish`, which reports a limit rejection.
   */
  seqcolStream(): SeqColStream;
  /** The SeqCol of chunks: `seqcol` of their concatenation, in memory proportional to the records and names (each chunk digested synchronously). Not an iterable, or a string: `FhError` 3. */
  seqcolChunks(chunks: AsyncIterable<Bytes> | Iterable<Bytes>): Promise<SeqColResult>;
  /** `vitalStats` of a FASTA (its FHR header skipped, gzip/BGZF decoded). */
  vitalStats(data: Bytes): VitalStatsResult;
  /**
   * A chunked vitalStats (interface 0.8): `vitalStats` of the concatenated chunks however they are
   * split, in memory bounded by one 1 MiB window and the contig and scaffold length lists (8 bytes
   * a length, up to about 16 after a list doubles and about 24 while it moves), so files past
   * 4 GiB can be read. Feeds answer `complete` once the verdict is known.
   */
  vitalStatsStream(): VitalStatsStream;
  /** The vitalStats of chunks (stops reading once the verdict is known). Not an iterable, or a string: `FhError` 3. */
  vitalStatsChunks(chunks: AsyncIterable<Bytes> | Iterable<Bytes>): Promise<VitalStatsResult>;
  /**
   * Combine FHR metadata with a sequence held whole (any existing header replaced, the checksum
   * stamped; PyO3 `combine_bytes`). `metadataContainer`: `metadata-yaml`, `metadata-json` or a
   * sequence container whose header is read; `container`: `fasta`, `fhp-fasta`, `gfa` or `gff3`
   * (neither `auto`). The sequence may be gzip/BGZF; the output is plain. The module holds both
   * inputs and the output at once (the same buffer as both inputs, a restamp, is copied in once);
   * memory that runs out holding the output or the working room reserved beside it is `FhError`
   * code 4 (range), and the instance stays usable. The room is measured, not a bound: metadata of
   * an unusual shape can still run out where it traps (see the README's memory section).
   */
  combine(
    metadata: Bytes,
    sequence: Bytes,
    options: { metadataContainer: ContainerName | number; container: ContainerName | number },
  ): WrittenResult;
  /**
   * A chunked combine (interface 0.9): the sequence is fed twice (hashed, then written), and the
   * output is `combine`'s however either pass is split. `metadata` (bytes or a string) and the
   * options are `combine`'s. Memory does not grow with the sequence. See `CombineStream`.
   */
  combineStream(
    metadata: Bytes,
    options: { metadataContainer: ContainerName | number; container: ContainerName | number },
  ): CombineStream;
  /**
   * Combine with a sequence read twice in chunks: `sequence()` is called once per pass and returns
   * an iterable or async iterable of bytes; each output piece goes to `onOutput` (awaited). The
   * result is `combine`'s without `output`. A second pass that differs from the first throws
   * `FhError` 3 after output went out: write to a temporary file and keep it only when `written`.
   */
  combineChunks(
    metadata: Bytes,
    sequence: () => AsyncIterable<Uint8Array | ArrayBuffer | ArrayBufferView> | Iterable<Uint8Array | ArrayBuffer | ArrayBufferView>,
    onOutput: (piece: Uint8Array) => unknown,
    options: { metadataContainer: ContainerName | number; container: ContainerName | number },
  ): Promise<Omit<WrittenResult, "output">>;
  /**
   * Migrate a file or metadata document held whole to FAIR-bioHeaders v1.0.0 (interface 0.12;
   * specs/020 contracts/migrate.md). `operations` (RFC 6902), `edits` and `ledger` (`[{ source,
   * document }]`) are values or JSON text (text keeps exact numbers); `check` decides without
   * output; `label` is the ledger entry's `file`. Returns the M9 document with `output` (the
   * migrated bytes, plain) for `migrated` without `check`, else null. A usage error is `FhError` 3
   * with `reason` its code and `document` the M9.2 error document; memory that runs out is
   * `FhError` 4.
   */
  migrate(data: Bytes, options?: MigrateOptions): MigrateResult;
  /**
   * A chunked migrate (interface 0.12): the input is fed twice (hashed, then written); the output
   * and document are `migrate`'s however either pass is split. See `MigrateStream`.
   */
  migrateStream(options?: MigrateOptions): MigrateStream;
  /**
   * Migrate an input read twice in chunks: `input()` is called once per pass; each output piece
   * goes to `onOutput` (awaited). Output is provisional until the end (a second pass that differs
   * ends `refused`, `MIGRATE.input-changed`): keep it only when `migrated`.
   */
  migrateChunks(
    input: () => AsyncIterable<Uint8Array | ArrayBuffer | ArrayBufferView> | Iterable<Uint8Array | ArrayBuffer | ArrayBufferView>,
    onOutput: (piece: Uint8Array) => unknown,
    options?: MigrateOptions,
  ): Promise<Omit<MigrateResult, "output">>;
  /**
   * Migrate the file `input` into `output` (Node only; M10.6): the named paths checked
   * (`checkPaths`), the output written beside its target and renamed into place only when
   * `migrated`; otherwise, and on any failure, `output` is left as it was and no temporary file
   * stays. The input is opened once (a directory is `FhError` 3 `"bad-options"`, a missing
   * file `FhError` 6, one replaced between the check and its opening `"same-file"`); replaced
   * later, the status is `refused` with `MIGRATE.input-changed`. The temporary file is created only once pass 1 says there is output; one
   * that cannot be created (a read-only directory) is `FhError` 6. A check (`check: true`)
   * takes a null `output`; a check with an output, or a null `output` without a check, is
   * `FhError` 3 `"bad-options"`.
   */
  migrateFile(
    input: FilePath,
    output: FilePath | null,
    options?: MigrateOptions & { report?: FilePath; ledgers?: FilePath[]; patch?: FilePath; chunkSize?: number },
  ): Promise<Omit<MigrateResult, "output">>;
  /**
   * The ledger document (M8, a string) with `entry` (a migrate document's `ledger_entry`, or null)
   * merged into `ledger` (its text; null or empty is an empty ledger). `FhError` 3 with reason
   * `"bad-ledger"`, `"ledger-conflict"` or `"bad-options"`. Write it only after the output is
   * committed (M8.3).
   */
  ledgerMerge(ledger: Bytes | null, entry: Record<string, unknown> | string | null): string;
  /**
   * Convert FHR metadata held whole (PyO3 `convert_bytes`): `from` any container but `auto` (a
   * sequence container's header is read), `to` a metadata form or a sequence header. Validated,
   * not stamped (`checksum` null).
   */
  convert(data: Bytes, options: { from: ContainerName | number; to: ContainerName | number }): WrittenResult;
  /**
   * A chunked convert (interface 0.10): `convert` of the concatenated chunks however they are
   * split, for a sequence file not held whole. The module holds the header block (or a metadata
   * file), never the sequence. Feeds answer `complete` once the read has failed. See
   * `ConvertStream`.
   */
  convertStream(options: { from: ContainerName | number; to: ContainerName | number }): ConvertStream;
  /** The convert of chunks (stops reading once the read has failed). Not an iterable, or a string: `FhError` 3. */
  convertChunks(
    chunks: AsyncIterable<Uint8Array | ArrayBuffer | ArrayBufferView> | Iterable<Uint8Array | ArrayBuffer | ArrayBufferView>,
    options: { from: ContainerName | number; to: ContainerName | number },
  ): Promise<WrittenResult>;
  /**
   * Verify the target's `derivedFrom` parent claims (rule C3) against candidate parents held
   * whole (PyO3 `verify_parent_links`, C `fh_engine_verify_parent_links`). Parents are identified
   * by their index; labels are display text. More parents than `parent_link_parents` or a label
   * over `parent_link_label_bytes` (4096 each) is `FhError` 3; memory that runs out is `FhError`
   * 4 and the instance stays usable.
   */
  verifyParentLinks(
    target: Bytes,
    parents: ParentInput[],
    options?: { requireAll?: boolean; targetContainer?: ContainerName | number },
  ): ParentLinksResult;
  /**
   * FHGM model checks over one carrier's exact bytes (Tools-Python
   * `bioheaders.fhgm.check_models(data, predecessors)`, PyO3 `fhgm_check_models`, C
   * `fh_engine_fhgm_check_models`): `enabled` (default false) opens the lane, `contract` selects
   * the published 0.1 (`native`, the default) or the historical V7 replay (`draft`). Memory that
   * runs out is `FhError` 4 and the instance stays usable.
   */
  fhgmCheckModels(
    data: Bytes,
    predecessors?: Bytes[],
    options?: { enabled?: boolean; contract?: "native" | "draft" },
  ): FhgmResult;
  free(): void;
}

/** A layer or rule verdict. */
export type FhgmVerdict = "pass" | "reject" | "not-run";

/** One rule's evidence. */
export interface FhgmRule {
  status: FhgmVerdict;
  reason: string;
}

/** Tools-Python `FHGMReport`'s attributes, plus `warnings` and `lines`. */
export interface FhgmReport {
  label: string;
  /** The selected contract's identity (`status`, `modelContractVersion`, `identifier`, `release`, `record`). */
  contract: Record<string, unknown>;
  model: FhgmVerdict;
  header: FhgmVerdict;
  checksum: "verify" | "stale" | "not-run";
  /** Always `not-run`: GFF3 syntax and biology belong to gff3-validator. */
  feature: FhgmVerdict;
  feature_reason: string;
  rule: string | null;
  reason: string | null;
  base: string | null;
  base_sha256: string | null;
  records: number | null;
  pointers: { modelId: string; verdict: "resolvable" | "unresolvable"; detail: string }[];
  history: number;
  disclosure: string | null;
  /** B1 is the base/checksum precondition. K1 through K6 are model rules. */
  rules: Record<string, FhgmRule>;
  snapshots: { subject: string; rules: Record<string, FhgmRule> }[];
  /** The reference's `FHGMDraftWarning` texts. */
  warnings: string[];
  /** The report block (`lines()`). */
  lines: string[];
}

/** The FHGM result (PyO3 `fhgm_check_models`). */
export interface FhgmResult {
  status: "report" | "lane" | "raised" | "limit";
  report: FhgmReport | null;
  /** Fields whose text is the engine's own. */
  inexact: string[];
  /** Pinned divergences the run touched (`ecma-whitespace`, `ecma-line-terminator`, `unicode`, `python-number`, `unicode-repr`). */
  divergences: string[];
  /** The lane refusal's text (`lane`). */
  message: string | null;
  raised: { type: string; message: string; exact: boolean } | null;
  diagnostic: Diagnostic | null;
  /** The exact result text. */
  readonly json: string;
}

/** One candidate parent: `label` is display text (echoed verbatim, escaped in messages). */
export interface ParentInput {
  label: string | Uint8Array;
  data: Bytes;
  /** Default `auto` (sniffed from content, never from the label). */
  container?: ContainerName | number;
}

/** One `derivedFrom` claim, in header order. */
export interface ParentClaim {
  index: number;
  /** null for an incomplete claim's missing text. */
  header_type: string | null;
  checksum: string | null;
  relationship: string | null;
  verdict: "checked-pass" | "checked-fail" | "not-checked";
  reason: null | "no-supplied-parent-of-type" | "no-readable-parent-of-type" | "incomplete-claim";
  /** The parent indices it names: matched, compared, or unreadable. */
  parents: number[];
}

/** How the reference reader (Tools-Python `cli._parent`) reads a parent. */
export interface ReferenceView {
  status: "read" | "unread" | "raised" | "limit";
  checksum: string | null;
  header_type: string | null;
  metadata: unknown;
  reason: string | null;
  /** The Python exception type (raised). */
  type: string | null;
  message: string | null;
  /** Whether `reason` or `message` is exactly the reference's text (unread, raised); null otherwise. */
  exact: boolean | null;
  diagnostic: Diagnostic | null;
}

/** One supplied parent, in call order (its index is its identity). */
export interface ParentRowResult {
  label: string;
  disposition: "recorded-match" | "not-recorded" | "unchecked" | "compared-no-match";
  /** An unchecked parent's first error. */
  code: string | null;
  message: string | null;
  /** The parent's own verify report (its validity is never folded into `status`). */
  report: Report;
  reference: ReferenceView;
}

/** The parent-link document (the PyO3 `verify_parent_links` dict). */
export interface ParentLinksResult extends WithJson {
  /** `pass` only when every claim matched; `not-run` is never a pass. */
  status: "pass" | "fail" | "not-run";
  require_all: boolean;
  claims: ParentClaim[];
  parents: ParentRowResult[];
  target: Report;
  diagnostics: (Diagnostic & { parent: number | null })[];
  notices: string[];
}

/**
 * The combine/convert document (the PyO3 `combine_bytes` / `convert_bytes` dict), with `output`
 * from the result's binary data.
 */
export interface WrittenResult extends WithJson {
  status: "written" | "rejected";
  /** The record's header type (`FHR`, `FHP`, `FHGFF3`, `FHT`); null when rejected. */
  header_type: string | null;
  /** The stamped checksum (combine); null for convert and when rejected. */
  checksum: string | null;
  output_bytes: number;
  /** Validation warnings (V5-V8, R14); the reference CLI prints each as `TYPE: warning: message`. */
  warnings: Diagnostic[];
  /** The rejection's diagnostic. */
  diagnostic: Diagnostic | null;
  /** The output (plain bytes); null when rejected. */
  output: Uint8Array | null;
}

/** The SeqCol document (the PyO3 `seqcol_bytes` dict). */
export interface SeqColResult extends WithJson {
  status: "computed" | "rejected" | "not-utf8";
  /** The level-0 digest (computed only). */
  digest: string | null;
  level1: { names: string; lengths: string; sequences: string } | null;
  names: string[];
  lengths: number[];
  sequences: string[];
  warnings: string[];
  /** The reference's message (not-utf8). */
  message: string | null;
  /** The framing diagnostic (rejected). */
  diagnostic: Diagnostic | null;
}

/** The vitalStats document (the PyO3 `vital_stats_bytes` dict). */
export interface VitalStatsResult extends WithJson {
  status: "computed" | "rejected" | "no-stats";
  total_base_pairs: number | null;
  number_contigs: number | null;
  number_scaffolds: number | null;
  /** Contig [N50, L50, N90, L90]; null when every base is N. */
  contig_nx: [number, number, number, number] | null;
  /** Scaffold [N50, L50, N90, L90]. */
  scaffold_nx: [number, number, number, number] | null;
  /** GC content in hundredths of a percent; null without A/C/G/T/U. */
  gc_hundredths: number | null;
  warnings: string[];
  /** The reference's message (no-stats). */
  message: string | null;
  /** The framing diagnostic (rejected). */
  diagnostic: Diagnostic | null;
}

/**
 * A chunked SeqCol: each feed consumes its whole chunk. A feed answers `rejected` only for a
 * framing error; a collection over the seqcol_memory_bytes limit keeps answering `need-more` and is
 * rejected by `finish`, so that a later framing error wins.
 */
export declare class SeqColStream {
  readonly handle: number;
  feed(chunk: Bytes): "need-more" | "rejected";
  finish(): SeqColResult;
  free(): void;
}

/**
 * A chunked vitalStats (interface 0.8): each feed consumes its whole chunk and answers `complete`
 * once the verdict (a rejection, or no statistics) is known; later feeds read nothing. A chunk that
 * is not bytes, or whose buffer is detached, is `FhError` 3; a call failure (`FhError` 4 when memory runs out) finishes the stream
 * (later calls `FhError` 5), but not a call refused before it began (README, Limits).
 */
export declare class VitalStatsStream {
  readonly handle: number;
  feed(chunk: Bytes): "need-more" | "complete";
  finish(): VitalStatsResult;
  free(): void;
}

/**
 * A chunked combine (interface 0.9). Pass 1: `hash` (the whole chunk), then `endHash`. Pass 2:
 * `pieces` (output pieces of at most about 2 MiB, the header first) or `write`, then `finish`. A
 * rejection is a result (`rejected`; `finish` returns it); a second pass that differs from the
 * first is `FhError` 3 at `finish`; calls out of order are `FhError` 5; a chunk that is not bytes
 * (a string, null, a detached buffer) is `FhError` 3; a call failure (`FhError` 4 when memory runs
 * out) finishes the stream
 * (later calls `FhError` 5), but not a call refused before it began (README, Limits).
 */
export declare class CombineStream {
  readonly handle: number;
  readonly rejected: boolean;
  hash(chunk: Uint8Array | ArrayBuffer | ArrayBufferView): "need-more" | "rejected";
  endHash(): "write" | "rejected";
  /** Run to its end (`for...of`): the chunk is consumed as the generator runs. */
  pieces(chunk: Uint8Array | ArrayBuffer | ArrayBufferView): Generator<Uint8Array, void, undefined>;
  write(chunk: Uint8Array | ArrayBuffer | ArrayBufferView): Uint8Array;
  /** The combine result; `output` holds the bytes released at the end (null when rejected). */
  finish(): WrittenResult;
  free(): void;
}

/**
 * A chunked convert (interface 0.10): each feed consumes its whole chunk and answers `complete`
 * once the read has failed (the convert is rejected); later feeds read nothing. A chunk that is
 * not bytes (a string, null, a detached buffer) is `FhError` 3; a call failure (`FhError` 4 when
 * memory runs out) finishes the stream
 * (later calls `FhError` 5), but not a call refused before it began (README, Limits).
 */
export declare class ConvertStream {
  readonly handle: number;
  feed(chunk: Uint8Array | ArrayBuffer | ArrayBufferView): "need-more" | "complete";
  /** `convert`'s result; `output` is the converted document (null when rejected). */
  finish(): WrittenResult;
  free(): void;
}

/** A chunked read, in bounded memory (interface 0.10): memory that runs out is `FhError` 4 and finishes the stream (but not a call refused before it began: README, Limits). */
export declare class Stream {
  readonly handle: number;
  readonly op: number;
  feed(chunk: Bytes): "need-more" | "complete";
  finish(): Report;
  free(): void;
}

/** Thrown by `Engine.stripChunks` on a rejection; `written_bytes` of payload already went out. */
export declare class FhStripRejected extends Error {
  readonly result: Omit<StripResult, "payload">;
  readonly diagnostic: Diagnostic | null;
  readonly written_bytes: number;
}

/**
 * A chunked strip. `pieces(chunk)` yields the payload the chunk releases, at most about 2 MiB per
 * piece whatever the compression ratio; `feed(chunk)` returns it concatenated. After a rejection
 * (a late header line while feeding; a truncated or corrupt gzip member at `finish`) `rejected` is
 * true, later chunks are ignored, and `finish` returns the `rejected` result, whose
 * `written_bytes` counts the payload already released (it depends on the chunk boundaries).
 */
export declare class StripStream {
  readonly handle: number;
  readonly rejected: boolean;
  /** Run to its end (`for...of`): the chunk is consumed as the generator runs. */
  pieces(chunk: Bytes): Generator<Uint8Array, void, undefined>;
  feed(chunk: Bytes): Uint8Array;
  /** The strip result; `payload` holds the bytes released at the end (possibly empty). */
  finish(): StripResult & { payload: Uint8Array };
  free(): void;
}

/** The options of `migrate` (M2): each part a value or its JSON text. */
export interface MigrateOptions {
  container?: ContainerName | number;
  operations?: unknown[] | string;
  edits?: { op: "set" | "remove"; path: string; value?: unknown }[] | string;
  ledger?: { source: string; document: string }[] | string;
  check?: boolean;
  label?: string;
}

/** The migrate document (M9, `snake_case`), with `output` from the result's binary data. */
export interface MigrateResult extends WithJson {
  status: "migrated" | "unchanged" | "needs-input" | "refused";
  [key: string]: unknown;
  /** The migrated bytes (plain); null unless `migrated` without `check`. */
  output: Uint8Array | null;
}

/**
 * A chunked migrate (interface 0.12). Pass 1: `hash` (the whole chunk), then `endHash` ("write",
 * or "done" for every status but `migrated` and for a check). Pass 2: `pieces` or `write`, then
 * `finish`. Output is provisional until `finish` (a second pass that differs ends `refused`,
 * `MIGRATE.input-changed`); calls out of order are `FhError` 5; a call failure finishes the stream,
 * but not a call refused before it began (README, Limits).
 */
export declare class MigrateStream {
  readonly handle: number;
  readonly done: boolean;
  /** The output's size, once `endHash` answered "write". */
  readonly outputBytes: number | null;
  hash(chunk: Uint8Array | ArrayBuffer | ArrayBufferView): "need-more";
  endHash(): "write" | "done";
  pieces(chunk: Uint8Array | ArrayBuffer | ArrayBufferView): Generator<Uint8Array, void, unknown>;
  write(chunk: Uint8Array | ArrayBuffer | ArrayBufferView): Uint8Array;
  finish(): MigrateResult;
  free(): void;
}

/**
 * Check the named paths of one migrate call (Node only; M13.1): two that are the same file
 * (identity, or a new path's parent and folded name) are `FhError` 3 with reason `"same-file"`;
 * an output, report or ledger that exists and is not a regular file, or that names an open
 * descriptor (`/dev/stdout`, `/dev/fd/N`), is reason `"bad-options"`.
 */
export declare function checkPaths(paths: {
  input?: FilePath;
  output?: FilePath;
  report?: FilePath;
  ledgers?: FilePath[];
  patch?: FilePath;
}): Promise<void>;

/**
 * A file written beside its target and renamed into place (Node only; M10.6). `close` without a
 * `commit`, or a write that fails, deletes the temporary file. A temporary file that cannot be created is `FhError` 6.
 */
export declare class AtomicOutput {
  static create(target: FilePath): Promise<AtomicOutput>;
  readonly target: FilePath;
  /** A string, or the name's bytes when it is not UTF-8. */
  readonly temporary: string | Uint8Array;
  write(bytes: Uint8Array | ArrayBuffer | ArrayBufferView): Promise<void>;
  commit(): Promise<void>;
  close(): Promise<void>;
}
