import { type CommitOutcome, ManjoError, NotAManjoServerError, type Span } from './errors.ts';
import type {
  Capabilities,
  Column,
  CreatedObject,
  DatabaseSchema,
  FindNodesResult,
  FoundNode,
  Page,
  ReachResult,
  Receipt,
  ShortestPathResult,
  ShownObject,
  ShownObjects,
  WriteStatus,
} from './types.ts';
import { decodeRow, decodeValue } from './values.ts';

// The server writes names with underscores. These types describe its answers as they arrive.

interface ErrorAnswer {
  error?: {
    code: string;
    name: string;
    message: string;
    commit_outcome: CommitOutcome;
    request_id: string | null;
    spans: Span[];
    details: { cursor?: string; retry_after_ms?: number };
  };
}

interface PageAnswer {
  rows: Record<string, unknown>[];
  columns: { name: string; kind: Column['kind']; may_be_missing: boolean }[];
  page: { has_more: boolean; cursor: string | null; stopped_by: Page['stoppedBy'] };
  meta: { commit_seq: unknown; examined_edges: unknown };
}

interface ReceiptAnswer {
  request_id?: string;
  commit_outcome: Receipt['commitOutcome'];
  dry_run: boolean;
  commit_seq?: unknown;
  counts: Partial<Receipt['counts']>;
  created: CreatedObject[];
  row: Record<string, unknown> | null;
}

/** Turns the answer to a failed request into an error that a program can act on. */
export function readError(
  status: number,
  answer: unknown,
  requestId: string | undefined,
): ManjoError {
  const error = (answer as ErrorAnswer | null)?.error;
  if (!error) {
    return new NotAManjoServerError(status, requestId);
  }

  return new ManjoError({
    reason: error.name,
    message: error.message,
    code: error.code,
    status,
    commitOutcome: error.commit_outcome,
    requestId: error.request_id ?? requestId,
    spans: error.spans,
    cursor: error.details.cursor,
    retryAfterMs: error.details.retry_after_ms,
  });
}

/** Reads one page of a query. */
export function readPage(answer: unknown): Page {
  const { rows, columns, page, meta } = answer as PageAnswer;

  return {
    rows: rows.map(decodeRow),
    columns: columns.map((column) => ({
      name: column.name,
      kind: column.kind,
      mayBeMissing: column.may_be_missing,
    })),
    hasMore: page.has_more,
    stoppedBy: page.stopped_by,
    cursor: page.cursor,
    commitSequence: decodeValue(meta.commit_seq),
    examinedEdges: decodeValue(meta.examined_edges),
  };
}

/** Reads what a write has done. */
export function readReceipt(answer: unknown): Receipt {
  const receipt = answer as ReceiptAnswer;

  return {
    requestId: receipt.request_id,
    commitOutcome: receipt.commit_outcome,
    dryRun: receipt.dry_run,
    // A dry run has no place in the order of all writes.
    commitSequence: decodeValue(receipt.commit_seq ?? null),
    counts: {
      nodes: receipt.counts.nodes ?? {},
      edges: receipt.counts.edges ?? {},
    },
    created: receipt.created,
    row: receipt.row && decodeRow(receipt.row),
  };
}

/** Reads what became of a write. */
export function readWriteStatus(answer: unknown): WriteStatus {
  const { state, receipt } = answer as { state: WriteStatus['state']; receipt: unknown };

  return { state, receipt: receipt ? readReceipt(receipt) : null };
}

/** Reads all nodes that a search has reached. */
export function readReachResult(answer: unknown): ReachResult {
  const result = answer as ReachResult & { total_by_depth?: number[] };

  return {
    results: result.results,
    complete: result.complete,
    total: result.total,
    totalByDepth: result.total_by_depth,
    objects: readShownObjects(result.objects),
  };
}

/** Reads one shortest path, which may not exist. */
export function readShortestPathResult(answer: unknown): ShortestPathResult {
  const result = answer as ShortestPathResult;

  return {
    path: result.path,
    position: result.position,
    complete: result.complete,
    objects: readShownObjects(result.objects),
  };
}

function readShownObjects(objects: ShownObjects): ShownObjects {
  return {
    nodes: decodeProperties(objects.nodes),
    edges: decodeProperties(objects.edges),
  };
}

function decodeProperties(objects: Record<string, ShownObject>): Record<string, ShownObject> {
  const decoded: Record<string, ShownObject> = {};

  for (const [id, object] of Object.entries(objects)) {
    decoded[id] = { type: object.type, properties: decodeRow(object.properties) };
  }

  return decoded;
}

/** Reads the nodes that match a text. */
export function readFindNodesResult(answer: unknown): FindNodesResult {
  const result = answer as { candidates: FoundNode[]; total: number; has_more: boolean };

  return {
    candidates: result.candidates.map((candidate) => ({
      ...candidate,
      keys: decodeRow(candidate.keys),
    })),
    total: result.total,
    hasMore: result.has_more,
  };
}

/** Reads the schema of the database. */
export function readSchema(answer: unknown): DatabaseSchema {
  const { catalog_epoch, schema } = answer as { catalog_epoch: number; schema: unknown };

  return { epoch: catalog_epoch, document: schema };
}

/** Reads what the server can do. */
export function readCapabilities(answer: unknown): Capabilities {
  const { server_version, protocol, capabilities, limits } = answer as Capabilities & {
    server_version: string;
  };

  return { serverVersion: server_version, protocol, capabilities, limits };
}
