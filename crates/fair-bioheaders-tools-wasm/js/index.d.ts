// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

// Types for the FAIR-bioHeaders Wasm host (specs/017-wasm-core,
// contracts/wasm-interface.md).

export type Bytes = Uint8Array | ArrayBuffer | ArrayBufferView | string;
export type ContainerName = "auto" | "fasta" | "fhp-fasta" | "gfa" | "gff3" | "metadata-yaml" | "metadata-json";
export type Op = "verify" | "validate";

export declare const OP: Readonly<{ VALIDATE: 0; VERIFY: 1 }>;
export declare const CONTAINER: Readonly<{
  AUTO: 0; FASTA: 1; FHP_FASTA: 2; GFA: 3; GFF3: 4; METADATA_YAML: 5; METADATA_JSON: 6; UNSUPPORTED: -1;
}>;
export declare const ERROR_NAMES: readonly string[];
export declare const WASM_INTERFACE: Readonly<{ major: number; minor: number }>;
/** The largest input one call takes (2^31 - 1 bytes); see the crate README for the practical limits per host. */
export declare const MAX_INPUT_BYTES: number;
/** The largest result document decoded (V8's longest string); a larger one is an `FhError` with code 4 (range). */
export declare const MAX_RESULT_JSON_BYTES: number;

/**
 * A call failure: `code` is an `FH_E_*` code. 4 (`range`): an input too large for one call, or
 * one the module cannot allocate (the instance stays usable). 9 (`internal`): the instance
 * trapped or an exception escaped the module mid-call; it is `poisoned`, load a new one.
 */
export declare class FhError extends Error {
  readonly code: number;
  readonly error: string;
}

export interface EngineOptions {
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
  readonly poisoned: boolean;
  /** The module's linear memory in bytes (it grows, and never shrinks). */
  readonly memoryBytes: number;
  engine(options?: EngineOptions): Engine;
  containerForName(name: string | Uint8Array): number;
  raw(name: string, ...args: (number | Uint8Array)[]): RawResult;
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
   * collection over the engine's `in_memory_decompressed_bytes` (256 bytes per record plus twice
   * its name; default 1 GiB, about 4.16 million short-named records; raise it with the engine
   * option `raise_limits`, as far as the module's memory goes) is `rejected` with
   * `LIMIT.in-memory-decompressed-bytes`, once the whole input was read (a later framing error wins).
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
  /** The SeqCol of chunks: `seqcol` of their concatenation, in memory proportional to the records and names (each chunk digested synchronously). */
  seqcolChunks(chunks: AsyncIterable<Bytes> | Iterable<Bytes>): Promise<SeqColResult>;
  /** `vitalStats` of a FASTA (its FHR header skipped, gzip/BGZF decoded). */
  vitalStats(data: Bytes): VitalStatsResult;
  free(): void;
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
 * framing error; a collection over the in-memory limit keeps answering `need-more` and is
 * rejected by `finish`, so that a later framing error wins.
 */
export declare class SeqColStream {
  readonly handle: number;
  feed(chunk: Bytes): "need-more" | "rejected";
  finish(): SeqColResult;
  free(): void;
}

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
