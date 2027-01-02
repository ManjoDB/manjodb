// Runs the shared searches of spec/corpus/paths and spec/corpus/find through the client.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import type { Client, FindNodesRequest } from '../src/index.ts';
import { catchManjoError } from './support/helpers.ts';
import { readSpecFile } from './support/program.ts';
import { isExpressible } from './support/protocol-values.ts';
import {
  type SharedPathRequest,
  toReachRequest,
  toShortestPathRequest,
} from './support/search-requests.ts';
import { createSharedDatabase } from './support/shared-database.ts';
import { TestServer } from './support/test-server.ts';

interface PathCase {
  name: string;
  fixture: string;
  operation: 'reach' | 'shortest_path';
  request: SharedPathRequest;
  limits?: { examined_edges?: number; counted_edges?: number };
  expect: {
    error?: string;
    results?: unknown[];
    path?: unknown;
    complete?: boolean;
    total?: number;
    total_by_depth?: number[];
  };
}

interface FindCase {
  name: string;
  request: FindNodesRequest;
  expect: { error?: string; candidates?: unknown[]; total?: number; has_more?: boolean };
}

function readCases(file: string) {
  return JSON.parse(readSpecFile(file)).cases;
}

function findEdgeLimit(example: PathCase): number | undefined {
  const isCount = example.request.nearest !== undefined;

  // A count has a limit of its own, but a request has one field for both.
  return isCount ? example.limits?.counted_edges : example.limits?.examined_edges;
}

async function checkReach(client: Client, example: PathCase): Promise<void> {
  const { name, expect } = example;
  const result = await client.reach(toReachRequest(example.request), {
    maxExaminedEdges: findEdgeLimit(example),
  });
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
  const result = await client.shortestPath(toShortestPathRequest(example.request));
  const path = result.path && [result.position, result.path.edges];

  assert.deepEqual(path, expect.path, name);
  if (expect.complete !== undefined) {
    assert.equal(result.complete, expect.complete, name);
  }
}

async function checkWithoutClient(server: TestServer, example: PathCase): Promise<void> {
  const path = example.operation === 'reach' ? '/v1/paths/reach' : '/v1/paths/shortest';
  const { body } = await server.sendRaw(path, example.request);

  assert.equal(body.error.name, example.expect.error, example.name);
}

async function checkPathCase(server: TestServer, example: PathCase): Promise<void> {
  const check = example.operation === 'reach' ? checkReach : checkShortestPath;

  if (!isExpressible(() => toReachRequest(example.request))) {
    await checkWithoutClient(server, example);
    return;
  }

  if (example.expect.error) {
    const error = await catchManjoError(check(server.client, example));
    assert.equal(error.reason, example.expect.error, example.name);
    return;
  }

  await check(server.client, example);
}

test('every shared path search finds what the specification says', async () => {
  const cases: PathCase[] = readCases('corpus/paths/cases.json');

  for (const fixture of ['paths', 'reference', 'conditions']) {
    await using server = await TestServer.start(await createSharedDatabase(`corpus/${fixture}`));
    const casesOfFixture = cases.filter((example) => example.fixture === fixture);
    assert.ok(casesOfFixture.length > 0);

    for (const example of casesOfFixture) {
      await checkPathCase(server, example);
    }
  }
});

test('every shared name search finds what the specification says', async () => {
  await using server = await TestServer.start(await createSharedDatabase('corpus/find'));
  const cases: FindCase[] = readCases('corpus/find/cases.json');

  for (const { name, request, expect } of cases) {
    const search = server.client.findNodes(request);

    if (expect.error) {
      const error = await catchManjoError(search);
      assert.equal(error.reason, expect.error, name);
      continue;
    }

    const result = await search;
    const candidates = result.candidates.map((found) => [
      found.node,
      found.match,
      found.property,
      found.text,
    ]);
    assert.deepEqual(candidates, expect.candidates, name);
    assert.equal(result.total, expect.total, name);
    assert.equal(result.hasMore, expect.has_more ?? false, name);
  }
});
