// Runs the shared searches of spec/corpus/paths and spec/corpus/find through the client.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { z } from 'zod';
import type { Client } from '../src/index.ts';
import { readSpecJson } from './support/program.ts';
import { catchManjoError } from './support/helpers.ts';
import { createSharedDatabase } from './support/shared-database.ts';
import {
  findNodesExampleSchema,
  reachExampleSchema,
  shortestPathExampleSchema,
} from './support/shared-examples.ts';
import { TestServer } from './support/test-server.ts';

const FIXTURES = ['paths', 'reference', 'conditions'];
const LEAST_SEARCHES_WITH_CLIENT = 85;

const pathCaseSchema = z.object({
  name: z.string(),
  fixture: z.string(),
  operation: z.enum(['reach', 'shortest_path']),
  request: z.record(z.string(), z.unknown()),
  limits: z
    .object({ examined_edges: z.int().optional(), counted_edges: z.int().optional() })
    .default({}),
  expect: z.object({
    error: z.string().optional(),
    results: z.array(z.unknown()).optional(),
    path: z.unknown().optional(),
    complete: z.boolean().optional(),
    total: z.int().optional(),
    total_by_depth: z.array(z.int()).optional(),
  }),
});

const findCaseSchema = z.object({
  name: z.string(),
  request: z.unknown(),
  expect: z.object({
    error: z.string().optional(),
    candidates: z.array(z.unknown()).optional(),
    total: z.int().optional(),
    has_more: z.boolean().default(false),
    properties: z.array(z.unknown()).optional(),
  }),
});

type PathCase = z.output<typeof pathCaseSchema>;
type FindCase = z.output<typeof findCaseSchema>;

const pathCases = z
  .object({ cases: z.array(pathCaseSchema) })
  .parse(readSpecJson('corpus/paths/cases.json')).cases;
const findCases = z
  .object({ cases: z.array(findCaseSchema) })
  .parse(readSpecJson('corpus/find/cases.json')).cases;

function findEdgeLimit(example: PathCase): number | undefined {
  const isCount = example.request.nearest !== undefined;

  // A count has a limit of its own, but a request has one field for both.
  return isCount ? example.limits.counted_edges : example.limits.examined_edges;
}

async function checkReach(client: Client, example: PathCase): Promise<void> {
  const { name, expect } = example;
  const request = reachExampleSchema.parse(example.request);
  const result = await client.reach(request, { maxExaminedEdges: findEdgeLimit(example) });
  const results = result.results.map((found) => [
    found.depth,
    found.node,
    found.position,
    found.path.edges,
  ]);

  assert.deepEqual(results, expect.results, name);
  assert.equal(result.complete, expect.complete, name);
  assert.equal(result.total, expect.total, name);
  assert.deepEqual(result.totalByDepth, expect.total_by_depth, name);
}

async function checkShortestPath(client: Client, example: PathCase): Promise<void> {
  const { name, expect } = example;
  const result = await client.shortestPath(shortestPathExampleSchema.parse(example.request));
  const path = result.path && [result.position, result.path.edges];

  assert.deepEqual(path, expect.path, name);
  if (expect.complete !== undefined) {
    assert.equal(result.complete, expect.complete, name);
  }
}

function canBeSentByClient(example: PathCase): boolean {
  const schema = example.operation === 'reach' ? reachExampleSchema : shortestPathExampleSchema;

  return schema.safeParse(example.request).success;
}

async function checkWithoutClient(server: TestServer, example: PathCase): Promise<void> {
  const path = example.operation === 'reach' ? '/v1/paths/reach' : '/v1/paths/shortest';
  const answer = await server.sendRaw(path, example.request);

  assert.ok(example.expect.error, `the client cannot send a correct request: ${example.name}`);
  assert.equal(answer.error?.name, example.expect.error, example.name);
}

async function checkWithClient(client: Client, example: PathCase): Promise<void> {
  const check = example.operation === 'reach' ? checkReach : checkShortestPath;

  if (example.expect.error) {
    const error = await catchManjoError(check(client, example));
    assert.equal(error.reason, example.expect.error, example.name);
    return;
  }

  await check(client, example);
}

async function checkFindCase(client: Client, { name, request, expect }: FindCase): Promise<void> {
  const result = await client.findNodes(findNodesExampleSchema.parse(request));
  const candidates = result.candidates.map((found) => [
    found.node,
    found.match,
    found.property,
    found.text,
  ]);

  assert.deepEqual(candidates, expect.candidates, name);
  assert.equal(result.total, expect.total, name);
  assert.equal(result.hasMore, expect.has_more, name);

  if (expect.properties) {
    const properties = result.candidates.map((found) => found.properties);
    assert.deepEqual(properties, expect.properties, name);
  }
}

async function checkPathCase(server: TestServer, example: PathCase): Promise<void> {
  if (canBeSentByClient(example)) {
    await checkWithClient(server.client, example);
  } else {
    await checkWithoutClient(server, example);
  }
}

test('every shared path search finds what the specification says', async () => {
  for (const fixture of FIXTURES) {
    await using server = await TestServer.start(await createSharedDatabase(`corpus/${fixture}`));
    const examples = pathCases.filter((example) => example.fixture === fixture);

    for (const example of examples) {
      await checkPathCase(server, example);
    }
  }
});

test('the client can send nearly all of the shared path searches', () => {
  const sendable = pathCases.filter(canBeSentByClient);

  assert.ok(sendable.length >= LEAST_SEARCHES_WITH_CLIENT, `only ${sendable.length}`);
});

test('every shared name search finds what the specification says', async () => {
  await using server = await TestServer.start(await createSharedDatabase('corpus/find'));

  for (const example of findCases) {
    if (example.expect.error) {
      const answer = await server.sendRaw('/v1/nodes/find', example.request);
      assert.equal(answer.error?.name, example.expect.error, example.name);
    } else {
      await checkFindCase(server.client, example);
    }
  }
});
