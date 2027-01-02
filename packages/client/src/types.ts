import type { Parameter, Parameters, Row, Value } from './values.ts';

/** How long a request may take, and how to stop it. */
export interface RequestOptions {
  /** The time for all attempts together, including the pauses between them. */
  timeoutMs?: number;
  signal?: AbortSignal;
}

export interface ReadOptions extends RequestOptions {
  /** How many edges the server may look at. The server also has a limit of its own. */
  maxExaminedEdges?: number;
}

export interface WriteOptions extends RequestOptions {
  /** Give your own ID to send the same write again after your program was restarted. */
  requestId?: string;
  /** Shows what the write would do, without changing anything. */
  dryRun?: boolean;
}

export interface LookupOptions extends RequestOptions {
  /** How long to wait for a write that is still running. */
  waitMs?: number;
}

export interface Column {
  name: string;
  kind: 'boolean' | 'int' | 'float' | 'string' | 'node_id' | 'edge_id' | 'unknown';
  mayBeMissing: boolean;
}

/** One part of a result. */
export interface Page {
  rows: Row[];
  columns: Column[];
  hasMore: boolean;
  /** Why the page ended before the last row. */
  stoppedBy: 'take' | 'examined_edges' | 'time' | null;
  cursor: string | null;
  commitSequence: Value;
  examinedEdges: Value;
}

export interface ChangeCount {
  created: number;
  updated: number;
  removed: number;
}

export interface CreatedObject {
  alias: string;
  kind: 'node' | 'edge';
  id: string;
}

/** What a write has done. */
export interface Receipt {
  /** A dry run has no ID. */
  requestId?: string;
  commitOutcome: 'committed' | 'not_committed';
  dryRun: boolean;
  commitSequence: Value;
  /** How many objects of each type have changed. */
  counts: {
    nodes: Record<string, ChangeCount>;
    edges: Record<string, ChangeCount>;
  };
  created: CreatedObject[];
  /** The result of `show`, if the write has one. */
  row: Row | null;
}

/** What became of a write. After `not_committed` it can never happen any more. */
export interface WriteStatus {
  state: 'committed' | 'not_committed' | 'pending' | 'unknown';
  receipt: Receipt | null;
}

/** A node, found by its ID. */
export interface NodeById {
  id: string;
}

/** A node, found by a property that is unique. */
export interface NodeByKey {
  type: string;
  key: string;
  value: Parameter;
}

export type NodeReference = NodeById | NodeByKey;

export interface Step {
  /** `out` follows an edge in its direction, and `in` goes against it. */
  direction: 'in' | 'out';
  types: string[];
  /** A condition on the edge, which is called `e`, such as `e.since > 2020`. */
  where?: string;
}

/** The number of a step, starting at 1, or the extra last step. */
export type StepPosition = number | 'finish';

/** Which way a search goes through the graph. */
export interface PathRequest {
  start: NodeReference;
  /** They repeat in this order. */
  steps: Step[];
  /** One extra step at the end of a path. */
  finish?: Step;
  endsAt?: StepPosition[];
  maxDepth: number;
  /** The properties to show, for each type. */
  show?: {
    nodes?: Record<string, string[]>;
    edges?: Record<string, string[]>;
  };
  parameters?: Parameters;
}

export interface ReachRequest extends PathRequest {
  includeStart?: boolean;
  /** Shows only this many results, but counts all of them. */
  nearest?: number;
  maxNodes?: number;
}

export interface ShortestPathRequest extends PathRequest {
  target: NodeReference;
  /** Use 1 to find a way from a node back to itself. */
  minDepth?: 0 | 1;
}

/** The IDs along a path, from the start to the end. */
export interface Path {
  nodes: string[];
  edges: string[];
}

export interface ShownObject {
  type: string;
  properties: Row;
}

/** The nodes and edges of an answer, by their ID. */
export interface ShownObjects {
  nodes: Record<string, ShownObject>;
  edges: Record<string, ShownObject>;
}

export interface ReachedNode {
  node: string;
  depth: number;
  position: StepPosition;
  path: Path;
}

export interface ReachResult {
  results: ReachedNode[];
  /** False if there may be more nodes beyond `maxDepth`. */
  complete: boolean;
  /** How many nodes there are in total. Only known if the request has `nearest`. */
  total?: number;
  totalByDepth?: number[];
  objects: ShownObjects;
}

export interface ShortestPathResult {
  /** `null` if there is no path within `maxDepth`. */
  path: Path | null;
  position: StepPosition | null;
  /** True if there is no path of any length. */
  complete?: boolean;
  objects: ShownObjects;
}

export interface FindNodesRequest {
  text: string;
  /** Which properties to search, for each type. */
  in?: Record<string, string[]>;
  limit?: number;
}

export interface FoundNode {
  node: string;
  type: string;
  match: 'exact' | 'same_words' | 'start' | 'words' | 'part';
  property: string;
  text: string;
  /** The unique properties of the node. */
  keys: Row;
}

export interface FindNodesResult {
  candidates: FoundNode[];
  total: number;
  hasMore: boolean;
}

export interface DatabaseSchema {
  /** It grows with every change of the schema. */
  epoch: number;
  document: unknown;
}

export interface Capabilities {
  serverVersion: string;
  protocol: string;
  capabilities: string[];
  limits: Record<string, number>;
}
