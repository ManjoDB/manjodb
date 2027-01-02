import type { NodeReference, ReachRequest, ShortestPathRequest } from '../../src/index.ts';
import { toParameter, toParameters } from './protocol-values.ts';

/** A request for `reach` or `shortestPath`, as the shared examples write it. */
export interface SharedPathRequest {
  start: unknown;
  target?: unknown;
  params?: Record<string, unknown>;
  ends_at?: unknown;
  max_depth?: unknown;
  min_depth?: unknown;
  max_nodes?: unknown;
  include_start?: unknown;
  nearest?: unknown;
}

/** Turns a shared example into a request for `reach`. */
export function toReachRequest(example: SharedPathRequest): ReachRequest {
  return toPathRequest(example) as unknown as ReachRequest;
}

/** Turns a shared example into a request for `shortestPath`. */
export function toShortestPathRequest(example: SharedPathRequest): ShortestPathRequest {
  return toPathRequest(example) as unknown as ShortestPathRequest;
}

// Unknown fields stay, because some examples are about them.
function toPathRequest(example: SharedPathRequest): Record<string, unknown> {
  const {
    start,
    target,
    params,
    ends_at,
    max_depth,
    min_depth,
    max_nodes,
    include_start,
    ...otherFields
  } = example;
  const request: Record<string, unknown> = {
    ...otherFields,
    start: toNodeReference(start),
    endsAt: ends_at,
    maxDepth: max_depth,
    minDepth: min_depth,
    maxNodes: max_nodes,
    includeStart: include_start,
    parameters: params && toParameters(params),
  };

  if (target !== undefined) {
    request.target = toNodeReference(target);
  }

  return request;
}

function toNodeReference(reference: unknown): NodeReference {
  const fields = Object(reference);
  if (!('value' in fields)) {
    return reference as NodeReference;
  }

  return { ...fields, value: toParameter(fields.value) };
}
