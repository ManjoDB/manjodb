// Causes every error of spec/conformance/errors.json, with and without the client.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { z } from 'zod';
import { type Client, createRequestId, ManjoError, mql } from '../src/index.ts';
import { readSpecJson } from './support/program.ts';
import { createSharedDatabase } from './support/shared-database.ts';
import {
  findNodesExampleSchema,
  queryExampleSchema,
  reachExampleSchema,
  shortestPathExampleSchema,
  syncExampleSchema,
} from './support/shared-examples.ts';
import { TestServer } from './support/test-server.ts';

const LEAST_ERRORS_WITH_CLIENT = 35;

const ADDRESSES = {
  query: '/v1/query',
  count: '/v1/count',
  write: '/v1/write',
  sync: '/v1/sync',
  validate: '/v1/validate',
  explain: '/v1/explain',
  reach: '/v1/paths/reach',
  shortest_path: '/v1/paths/shortest',
  find_nodes: '/v1/nodes/find',
} as const;

const registeredErrorSchema = z.object({
  code: z.string(),
  name: z.string(),
  category: z.string(),
  retryable: z.string(),
});

const errorCaseSchema = z.object({
  error: z.string(),
  call: z.enum([
    'query',
    'count',
    'write',
    'sync',
    'validate',
    'explain',
    'reach',
    'shortest_path',
    'find_nodes',
  ]),
  body: z.record(z.string(), z.unknown()),
  line: z.int().optional(),
});

type RegisteredError = z.output<typeof registeredErrorSchema>;
type ErrorCase = z.output<typeof errorCaseSchema>;

const { errors: registeredErrors } = z
  .object({ errors: z.array(registeredErrorSchema) })
  .parse(readSpecJson('errors.json'));
const { cases, elsewhere } = z
  .object({ cases: z.array(errorCaseSchema), elsewhere: z.record(z.string(), z.string()) })
  .parse(readSpecJson('conformance/errors.json'));

function findRegisteredError(name: string): RegisteredError {
  const registered = registeredErrors.find((error) => error.name === name);
  assert.ok(registered, `the error ${name} is not registered`);

  return registered;
}

function isWrite({ call }: ErrorCase): boolean {
  return call === 'write' || call === 'sync';
}

function findExpectedOutcome(example: ErrorCase): string {
  return isWrite(example) ? 'not_committed' : 'not_applicable';
}

// If the client has no way to send the example, its schema throws a ZodError.
async function callClient(client: Client, { call, body }: ErrorCase): Promise<unknown> {
  switch (call) {
    case 'query': {
      const { query, maxExaminedEdges } = queryExampleSchema.parse(body);
      return client.query(query, { maxExaminedEdges });
    }
    case 'write': {
      const { query, requestId } = queryExampleSchema.parse(body);
      return client.write(query, { requestId });
    }
    case 'count':
      return client.count(queryExampleSchema.parse(body).query);
    case 'sync':
      return client.sync(syncExampleSchema.parse(body));
    case 'validate':
      return client.validate(queryExampleSchema.parse(body).query);
    case 'explain':
      return client.explain(queryExampleSchema.parse(body).query);
    case 'reach':
      return client.reach(reachExampleSchema.parse(body));
    case 'shortest_path':
      return client.shortestPath(shortestPathExampleSchema.parse(body));
    case 'find_nodes':
      return client.findNodes(findNodesExampleSchema.parse(body));
  }
}

async function checkAnswer(server: TestServer, example: ErrorCase): Promise<void> {
  const body = isWrite(example) ? { request_id: createRequestId(), ...example.body } : example.body;
  const { error } = await server.sendRaw(ADDRESSES[example.call], body);
  const registered = findRegisteredError(example.error);
  const description = JSON.stringify(example);

  assert.equal(error?.name, example.error, description);
  assert.equal(error.code, registered.code, description);
  assert.equal(error.category, registered.category, description);
  assert.equal(error.retryable, registered.retryable, description);
  assert.equal(error.commit_outcome, findExpectedOutcome(example), description);

  if (example.line) {
    assert.equal(error.spans[0].start.line, example.line, description);
  }
}

async function catchClientError(client: Client, example: ErrorCase): Promise<unknown> {
  try {
    await callClient(client, example);
  } catch (error) {
    return error;
  }

  assert.fail(`the request did not fail: ${JSON.stringify(example)}`);
}

function checkClientError(error: unknown, example: ErrorCase): void {
  assert.ok(error instanceof ManjoError, String(error));
  assert.equal(error.reason, example.error);
  assert.equal(error.code, findRegisteredError(example.error).code);
  assert.equal(error.commitOutcome, findExpectedOutcome(example));

  if (example.line) {
    assert.equal(error.spans[0].start.line, example.line);
  }
}

test('no error of ManjoDB is forgotten', () => {
  const errorsWithCase = new Set(cases.map((example) => example.error));
  const coveredErrors = [...errorsWithCase, ...Object.keys(elsewhere)];
  const allErrors = registeredErrors.map((error) => error.name);

  assert.deepEqual(coveredErrors.toSorted(), allErrors.toSorted());
});

test('each error arrives as the specification says', async () => {
  await using server = await TestServer.start(await createSharedDatabase('conformance'));
  const allServices = mql`
    find s: Service
    show s._id
  `;
  const before = await server.client.query(allServices);
  let errorsWithClient = 0;

  for (const example of cases) {
    await checkAnswer(server, example);

    const error = await catchClientError(server.client, example);
    if (!(error instanceof z.ZodError)) {
      checkClientError(error, example);
      errorsWithClient++;
    }
  }

  const after = await server.client.query(allServices);
  assert.ok(errorsWithClient >= LEAST_ERRORS_WITH_CLIENT, `only ${errorsWithClient}`);
  assert.equal(after.commitSequence, before.commitSequence, 'a failed request changed something');
});
