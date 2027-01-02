// The shared examples are written for clients of any language. These schemas turn them into what a
// TypeScript program would give to this client. A wrong example, which the client has no way to
// send, does not fit its schema.
import { z } from 'zod';
import { float } from '../../src/index.ts';

const intSchema = z
  .strictObject({ $int: z.string().regex(/^-?\d+$/) })
  .transform((value) => BigInt(value.$int))
  .pipe(z.int64());

const floatSchema = z
  .strictObject({ $float: z.string().min(1) })
  .transform((value) => Number(value.$float))
  .pipe(z.number())
  .transform(float);

const parameterSchema = z.union([z.string(), z.boolean(), z.int(), intSchema, floatSchema]);

export const parametersSchema = z.record(z.string(), parameterSchema);

/** A query without limits of its own. */
export const queryExampleSchema = z
  .strictObject({
    mql: z.string(),
    params: parametersSchema.default({}),
    max_examined_edges: z.int().optional(),
    request_id: z.string().optional(),
  })
  .transform((example) => ({
    query: { text: example.mql, parameters: example.params },
    maxExaminedEdges: example.max_examined_edges,
    requestId: example.request_id,
  }));

const nodeReferenceSchema = z.union([
  z.strictObject({ id: z.string() }),
  z.strictObject({ type: z.string(), key: z.string(), value: parameterSchema }),
]);

const stepSchema = z.strictObject({
  direction: z.enum(['in', 'out']),
  types: z.array(z.string()),
  where: z.string().optional(),
});

const shownPropertiesSchema = z.record(z.string(), z.array(z.string()));

const pathFields = {
  start: nodeReferenceSchema,
  steps: z.array(stepSchema),
  finish: stepSchema.optional(),
  ends_at: z.array(z.union([z.int(), z.literal('finish')])).optional(),
  max_depth: z.int(),
  show: z
    .strictObject({
      nodes: shownPropertiesSchema.optional(),
      edges: shownPropertiesSchema.optional(),
    })
    .optional(),
  params: parametersSchema.optional(),
};

export const reachExampleSchema = z
  .strictObject({
    ...pathFields,
    include_start: z.boolean().optional(),
    nearest: z.int().optional(),
    max_nodes: z.int().optional(),
  })
  .transform((example) => ({
    start: example.start,
    steps: example.steps,
    finish: example.finish,
    endsAt: example.ends_at,
    maxDepth: example.max_depth,
    show: example.show,
    parameters: example.params,
    includeStart: example.include_start,
    nearest: example.nearest,
    maxNodes: example.max_nodes,
  }));

export const shortestPathExampleSchema = z
  .strictObject({
    ...pathFields,
    target: nodeReferenceSchema,
    min_depth: z.union([z.literal(0), z.literal(1)]).optional(),
  })
  .transform((example) => ({
    start: example.start,
    target: example.target,
    steps: example.steps,
    finish: example.finish,
    endsAt: example.ends_at,
    maxDepth: example.max_depth,
    minDepth: example.min_depth,
    show: example.show,
    parameters: example.params,
  }));

export const findNodesExampleSchema = z.strictObject({
  text: z.string(),
  in: shownPropertiesSchema.optional(),
  show: shownPropertiesSchema.optional(),
  limit: z.int().optional(),
});

const propertyRowSchema = z.record(z.string(), parameterSchema.nullable());
const edgeEndSchema = z.strictObject({ type: z.string(), key: z.string() });

const nodeListSchema = z.strictObject({ key: z.string(), rows: z.array(propertyRowSchema) });

const edgeListSchema = z.strictObject({
  from: edgeEndSchema,
  to: edgeEndSchema,
  rows: z.array(
    z.strictObject({
      from: parameterSchema,
      to: parameterSchema,
      properties: propertyRowSchema.optional(),
    }),
  ),
});

export const syncExampleSchema = z
  .strictObject({
    nodes: z.record(z.string(), nodeListSchema).optional(),
    edges: z.record(z.string(), edgeListSchema).optional(),
    remove_others: z.boolean().optional(),
  })
  .transform((example) => ({
    nodes: example.nodes,
    edges: example.edges,
    removeOthers: example.remove_others,
  }));
