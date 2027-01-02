import type { MqlQuery } from './mql.ts';
import type { NodeReference, PathRequest, ReachRequest, ShortestPathRequest } from './requests.ts';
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
