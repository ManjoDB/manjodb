import type { Parameters, Value } from './values.ts';

/** The time and the end of one request. */
export interface RequestOptions {
  /** How long it may take in all, with waiting and trying again. */
  readonly timeoutMs?: number;
  /** Stops it. A write that has begun to commit is finished all the same. */
  readonly signal?: AbortSignal;
}
export interface ReadOptions extends RequestOptions {
  /** How many edges it may look at. The server has a limit of its own. */
  readonly maxExaminedEdges?: number;
}
export interface WriteOptions extends RequestOptions {
  /**
   * The ID under which the write happens at most once. Without one the client makes it. Give
   * your own to send the same write again after a restart of your program.
   */
  readonly requestId?: string;
  /** Run it, say what it would do, and undo it. */
  readonly dryRun?: boolean;
}

export type Row = Readonly<Record<string, Value>>;
export interface Column {
  readonly name: string;
  readonly kind: 'boolean' | 'int' | 'float' | 'string' | 'node_id' | 'edge_id' | 'unknown';
  readonly mayBeMissing: boolean;
}
/** A part of a result. It sees one state of the database, and the next page may see a later one. */
export interface Page<R = Row> {
  readonly rows: readonly R[];
  readonly columns: readonly Column[];
  /** Whether there are more rows. After an early stop, whether there may be. */
  readonly hasMore: boolean;
  /** Why it ends before the last row. */
  readonly stoppedBy: 'take' | 'examined_edges' | 'time' | null;
  readonly cursor: string | null;
  readonly commitSeq: Value;
  readonly examinedEdges: Value;
}

export interface Receipt<R = Row> {
  readonly requestId: string | undefined;
  readonly commitOutcome: 'committed' | 'not_committed';
  readonly dryRun: boolean;
  readonly commitSeq: Value;
  readonly counts: Readonly<Record<'nodes' | 'edges', Readonly<Record<string, { created: number; updated: number; removed: number }>>>>;
  readonly created: readonly { alias: string; kind: 'node' | 'edge'; id: string }[];
  /** What `show` gave. */
  readonly row: R | null;
}
export interface Lookup {
  /** `not_committed` is final: the write will never happen under this ID. */
  readonly state: 'committed' | 'not_committed' | 'pending' | 'unknown';
  readonly receipt: Receipt | null;
}

/** A node by its ID, or by a property that is unique. */
export type Place = { readonly id: string } | { readonly type: string; readonly key: string; readonly value: Parameters[string] };
export interface Step {
  /** `out` goes the way an edge points, and `in` against it. */
  readonly direction: 'in' | 'out';
  readonly types: readonly string[];
  /** A condition as in MQL, in which `e` is the edge. */
  readonly where?: string;
}
interface PathRequest {
  readonly start: Place;
  /** They repeat in order. */
  readonly steps: readonly Step[];
  /** One more step, which can end a path after any number of whole rounds. */
  readonly finish?: Step;
  /** Which steps can be the last: their numbers from 1, and `finish`. */
  readonly endsAt?: readonly (number | 'finish')[];
  readonly maxDepth: number;
  /** The properties to give, by type. */
  readonly show?: { readonly nodes?: Readonly<Record<string, readonly string[]>>; readonly edges?: Readonly<Record<string, readonly string[]>> };
  readonly params?: Parameters;
}
export interface ReachRequest extends PathRequest {
  readonly includeStart?: boolean;
  /** Show at most this many, and count all. Without it, more than `maxNodes` is an error. */
  readonly nearest?: number;
  readonly maxNodes?: number;
}
export interface ShortestPathRequest extends PathRequest {
  readonly target: Place;
  /** 1 to leave the start, and find a way back to it. */
  readonly minDepth?: 0 | 1;
}
export interface Path {
  readonly nodes: readonly string[];
  readonly edges: readonly string[];
}
/** The nodes and edges that an answer names, each once. */
export interface Objects {
  readonly nodes: Readonly<Record<string, { type: string; properties: Row }>>;
  readonly edges: Readonly<Record<string, { type: string; properties: Row }>>;
}
export interface Reached {
  readonly results: readonly { node: string; depth: number; position: number | 'finish'; path: Path }[];
  /** Whether nothing was cut off by `maxDepth`. */
  readonly complete: boolean;
  /** How many there are, shown or not. Only with `nearest`. */
  readonly total: number | undefined;
  readonly totalByDepth: readonly number[] | undefined;
  readonly objects: Objects;
}
export interface ShortestPath {
  /** `null` if there is none within `maxDepth`. */
  readonly path: Path | null;
  readonly position: number | 'finish' | null;
  /** `true` if there is none of any length. Without a path only. */
  readonly complete: boolean | undefined;
  readonly objects: Objects;
}
export interface FindRequest {
  readonly text: string;
  /** The types to search, each with its properties. An empty list means all of its texts. */
  readonly in?: Readonly<Record<string, readonly string[]>>;
  readonly limit?: number;
}
export interface Found {
  readonly candidates: readonly { node: string; type: string; match: 'exact' | 'same_words' | 'start' | 'words' | 'part'; property: string; text: string; keys: Row }[];
  readonly total: number;
  readonly hasMore: boolean;
}
export interface Capabilities {
  readonly serverVersion: string;
  readonly protocol: string;
  readonly capabilities: readonly string[];
  readonly limits: Readonly<Record<string, number>>;
}
