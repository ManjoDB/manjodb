import type { MqlQuery } from './mql.ts';
import type {
  EdgeList,
  NodeList,
  NodeReference,
  PathRequest,
  PropertyRow,
  ReachRequest,
  ShortestPathRequest,
  SyncRequest,
} from './requests.ts';
import { encodeParameters, encodeValue } from './values.ts';

type Body = Record<string, unknown>;

/** Writes a query with the names of the protocol. */
export function createQueryBody(query: MqlQuery): Body {
  return { mql: query.text, params: encodeParameters(query.parameters) };
}

/** Writes a request for `reach` with the names of the protocol. */
export function createReachBody(request: ReachRequest): Body {
  const { includeStart, maxNodes, ...pathRequest } = request;

  return {
    ...createPathBody(pathRequest),
    include_start: includeStart,
    max_nodes: maxNodes,
  };
}

/** Writes a request for `shortestPath` with the names of the protocol. */
export function createShortestPathBody(request: ShortestPathRequest): Body {
  const { target, minDepth, ...pathRequest } = request;

  return {
    ...createPathBody(pathRequest),
    target: encodeNodeReference(target),
    min_depth: minDepth,
  };
}

// Unknown fields are sent too, so that the server can report a typing mistake.
function createPathBody(request: PathRequest): Body {
  const { start, endsAt, maxDepth, parameters, ...otherFields } = request;

  return {
    ...otherFields,
    start: encodeNodeReference(start),
    ends_at: endsAt,
    max_depth: maxDepth,
    params: parameters && encodeParameters(parameters),
  };
}

function encodeNodeReference(reference: NodeReference): unknown {
  if ('id' in reference) {
    return reference;
  }

  return { ...reference, value: encodeValue(reference.value) };
}

/** Writes a request for `sync` with the names of the protocol. */
export function createSyncBody(request: SyncRequest): Body {
  const nodes: Body = {};
  for (const [type, list] of Object.entries(request.nodes ?? {})) {
    nodes[type] = encodeNodeList(list);
  }

  const edges: Body = {};
  for (const [type, list] of Object.entries(request.edges ?? {})) {
    edges[type] = encodeEdgeList(list);
  }

  return { nodes, edges, remove_others: request.removeOthers };
}

function encodeNodeList(list: NodeList): Body {
  return { key: list.key, rows: list.rows.map(encodePropertyRow) };
}

function encodeEdgeList(list: EdgeList): Body {
  const rows = list.rows.map((row) => ({
    from: encodeValue(row.from),
    to: encodeValue(row.to),
    properties: row.properties && encodePropertyRow(row.properties),
  }));

  return { from: list.from, to: list.to, rows };
}

function encodePropertyRow(row: PropertyRow): Body {
  const encoded: Body = {};
  for (const [name, value] of Object.entries(row)) {
    encoded[name] = value === null ? null : encodeValue(value);
  }

  return encoded;
}
