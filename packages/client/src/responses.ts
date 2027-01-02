import { z } from 'zod';
import { ManjoError, NotAManjoServerError } from './errors.ts';
import { rowSchema, valueSchema } from './values.ts';

// Each schema checks an answer of the server, and gives its fields the names that this client uses.

const positionSchema = z.object({ line: z.int(), column: z.int(), offset: z.int() });

const errorAnswerSchema = z.object({
  error: z.object({
    code: z.string(),
    name: z.string(),
    message: z.string(),
    commit_outcome: z.enum(['not_applicable', 'not_committed', 'unknown']),
    request_id: z.string().nullable(),
    spans: z.array(z.object({ start: positionSchema, end: positionSchema })),
    details: z.object({
      cursor: z.string().optional(),
      retry_after_ms: z.number().optional(),
    }),
  }),
});

/** Turns the answer to a failed request into an error that a program can act on. */
export function readError(
  status: number,
  answer: unknown,
  requestId: string | undefined,
): ManjoError {
  const result = errorAnswerSchema.safeParse(answer);
  if (!result.success) {
    return new NotAManjoServerError(status, requestId);
  }

  const { error } = result.data;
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

const columnSchema = z
  .object({
    name: z.string(),
    kind: z.enum(['boolean', 'int', 'float', 'string', 'node_id', 'edge_id', 'unknown']),
    may_be_missing: z.boolean(),
  })
  .transform((column) => ({
    name: column.name,
    kind: column.kind,
    mayBeMissing: column.may_be_missing,
  }));

/** One part of the result of a query. */
export const pageSchema = z
  .object({
    rows: z.array(rowSchema),
    columns: z.array(columnSchema),
    page: z.object({
      has_more: z.boolean(),
      cursor: z.string().nullable(),
      stopped_by: z.enum(['take', 'examined_edges', 'time']).nullable(),
    }),
    meta: z.object({ commit_seq: valueSchema, examined_edges: valueSchema }),
  })
  .transform(({ rows, columns, page, meta }) => ({
    rows,
    columns,
    hasMore: page.has_more,
    /** Why the page ended before the last row. */
    stoppedBy: page.stopped_by,
    cursor: page.cursor,
    commitSequence: meta.commit_seq,
    examinedEdges: meta.examined_edges,
  }));

export type Page = z.output<typeof pageSchema>;

/** How many rows a query has. */
export const countSchema = z.object({ count: z.int() });

const changeCountsSchema = z.record(
  z.string(),
  z.object({ created: z.int(), updated: z.int(), removed: z.int() }),
);

/** What a write has done. */
export const receiptSchema = z
  .object({
    request_id: z.string().optional(),
    commit_outcome: z.enum(['committed', 'not_committed']),
    dry_run: z.boolean(),
    commit_seq: valueSchema.default(null),
    counts: z.object({
      nodes: changeCountsSchema.default({}),
      edges: changeCountsSchema.default({}),
    }),
    created: z.array(
      z.object({ alias: z.string(), kind: z.enum(['node', 'edge']), id: z.string() }),
    ),
    row: rowSchema.nullable(),
  })
  .transform((receipt) => ({
    /** A dry run has no ID. */
    requestId: receipt.request_id,
    commitOutcome: receipt.commit_outcome,
    dryRun: receipt.dry_run,
    /** `null` for a dry run, which has no place in the order of all writes. */
    commitSequence: receipt.commit_seq,
    /** How many objects of each type have changed. */
    counts: receipt.counts,
    created: receipt.created,
    /** The result of `show`, if the write has one. */
    row: receipt.row,
  }));

export type Receipt = z.output<typeof receiptSchema>;

/**
 * What became of a write.
 * After `not_committed` it can never happen any more.
 * `unknown` can mean that the server was too busy to find out, so it is worth asking again.
 */
export const writeStatusSchema = z.object({
  state: z.enum(['committed', 'not_committed', 'pending', 'unknown']),
  receipt: receiptSchema.nullable(),
});

export type WriteStatus = z.output<typeof writeStatusSchema>;

/** The IDs along a path, from the start to the end. */
const pathSchema = z.object({ nodes: z.array(z.string()), edges: z.array(z.string()) });

/** The number of a step, starting at 1, or the extra last step. */
const stepPositionSchema = z.union([z.int(), z.literal('finish')]);

const shownObjectsSchema = z.record(
  z.string(),
  z.object({ type: z.string(), properties: rowSchema }),
);

/** The nodes and edges of an answer, by their ID. */
const objectsSchema = z.object({ nodes: shownObjectsSchema, edges: shownObjectsSchema });

/** All nodes that a search has reached. */
export const reachResultSchema = z
  .object({
    results: z.array(
      z.object({
        node: z.string(),
        depth: z.int(),
        position: stepPositionSchema,
        path: pathSchema,
      }),
    ),
    complete: z.boolean(),
    total: z.int().optional(),
    total_by_depth: z.array(z.int()).optional(),
    objects: objectsSchema,
  })
  .transform((result) => ({
    results: result.results,
    /** False if there may be more nodes beyond `maxDepth`. */
    complete: result.complete,
    /** How many nodes there are in total. Only known if the request has `nearest`. */
    total: result.total,
    totalByDepth: result.total_by_depth,
    objects: result.objects,
  }));

export type ReachResult = z.output<typeof reachResultSchema>;

/** One shortest path. It is `null` if there is none within `maxDepth`. */
export const shortestPathResultSchema = z.object({
  path: pathSchema.nullable(),
  position: stepPositionSchema.nullable(),
  /** True if there is no path of any length. */
  complete: z.boolean().optional(),
  objects: objectsSchema,
});

export type ShortestPathResult = z.output<typeof shortestPathResultSchema>;

/** The nodes that match a text, best first. */
export const findNodesResultSchema = z
  .object({
    candidates: z.array(
      z.object({
        node: z.string(),
        type: z.string(),
        match: z.enum(['exact', 'same_words', 'start', 'words', 'part']),
        property: z.string(),
        text: z.string(),
        /** The unique properties of the node. */
        keys: rowSchema,
        /** Only if the request has `show`. */
        properties: rowSchema.optional(),
      }),
    ),
    total: z.int(),
    has_more: z.boolean(),
  })
  .transform((result) => ({
    candidates: result.candidates,
    total: result.total,
    hasMore: result.has_more,
  }));

export type FindNodesResult = z.output<typeof findNodesResultSchema>;

/** The schema of the database. */
export const databaseSchemaSchema = z
  .object({ catalog_epoch: z.int(), schema: z.unknown() })
  .transform((answer) => ({
    /** It grows with every change of the schema. */
    epoch: answer.catalog_epoch,
    document: answer.schema,
  }));

export type DatabaseSchema = z.output<typeof databaseSchemaSchema>;

/** The parameters and columns of a query. */
export const validationSchema = z.object({ signature: z.unknown() });

/** What the server can do. */
export const capabilitiesSchema = z
  .object({
    server_version: z.string(),
    protocol: z.string(),
    capabilities: z.array(z.string()),
    limits: z.record(z.string(), z.number()),
  })
  .transform((answer) => ({
    serverVersion: answer.server_version,
    protocol: answer.protocol,
    capabilities: answer.capabilities,
    limits: answer.limits,
  }));

export type Capabilities = z.output<typeof capabilitiesSchema>;
