import type { Parameter, Parameters } from './values.ts';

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

export interface FindNodesRequest {
  text: string;
  /** Which properties to search, for each type. */
  in?: Record<string, string[]>;
  /** Which properties to return, for each type. */
  show?: Record<string, string[]>;
  limit?: number;
}

/** The properties of one node or edge. One that is `null` is missing. */
export type PropertyRow = Record<string, Parameter | null>;

/** All nodes of one type, as they should be. */
export interface NodeList {
  /** The unique property by which a row finds its node. */
  key: string;
  /** Each row has all properties of one node. */
  rows: PropertyRow[];
}

/** How the rows of edges name the nodes at one end. */
export interface EdgeEnd {
  type: string;
  /** A unique property of this type. */
  key: string;
}

export interface EdgeRow {
  from: Parameter;
  to: Parameter;
  properties?: PropertyRow;
}

/** All edges of one type, as they should be. */
export interface EdgeList {
  from: EdgeEnd;
  to: EdgeEnd;
  rows: EdgeRow[];
}

/** What the database should contain. */
export interface SyncRequest {
  /** For each node type. */
  nodes?: Record<string, NodeList>;
  /** For each relationship type. */
  edges?: Record<string, EdgeList>;
  /** Removes the nodes and edges of these types that are in no list. */
  removeOthers?: boolean;
}
