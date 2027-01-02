// Causes every error of spec/conformance/errors.json, with and without the client.
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { type Client, createRequestId } from '../src/index.ts';
import { catchManjoError } from './support/helpers.ts';
import { readSpecFile } from './support/program.ts';
import { isExpressible, toParameters } from './support/protocol-values.ts';
import { toReachRequest, toShortestPathRequest } from './support/search-requests.ts';
import { createSharedDatabase } from './support/shared-database.ts';
import { TestServer } from './support/test-server.ts';

interface RegisteredError {
  code: string;
  name: string;
  category: string;
  retryable: string;
}

interface ErrorCase {
  error: string;
  call: string;
  // eslint-disable-next-line @typescript-eslint/no-explicit-any -- each call has another body
  body: any;
  line?: number;
}

const ADDRESSES: Record<string, string> = {
  query: '/v1/query',
  write: '/v1/write',
  validate: '/v1/validate',
  explain: '/v1/explain',
  reach: '/v1/paths/reach',
  shortest_path: '/v1/paths/shortest',
  find_nodes: '/v1/nodes/find',
};

const registeredErrors: RegisteredError[] = JSON.parse(readSpecFile('errors.json')).errors;
const { cases, elsewhere }: { cases: ErrorCase[]; elsewhere: Record<string, string> } = JSON.parse(
  readSpecFile('conformance/errors.json'),
);

async function callClient(client: Client, { call, body }: ErrorCase): Promise<unknown> {
  switch (call) {
    case 'query':
      return client.query(body.mql, toParameters(body.params), {
        maxExaminedEdges: body.max_examined_edges,
      });
    case 'write':
      return client.write(body.mql, toParameters(body.params), { requestId: body.request_id });
    case 'validate':
      return client.validate(body.mql);
    case 'explain':
      return client.explain(body.mql);
    case 'reach':
      return client.reach(toReachRequest(body));
    case 'shortest_path':
      return client.shortestPath(toShortestPathRequest(body));
    case 'find_nodes':
      return client.findNodes(body);
    default:
      throw new Error(`no such call: ${call}`);
  }
}

function canBeSentByClient({ body }: ErrorCase): boolean {
  // `query` of the client has no place for a field that does not exist.
  const hasUnknownField = 'surprise' in body;

  return !hasUnknownField && isExpressible(() => toParameters(body.params));
}

async function checkAnswer(server: TestServer, example: ErrorCase): Promise<void> {
  const isWrite = example.call === 'write';
  const body = isWrite ? { request_id: createRequestId(), ...example.body } : example.body;
  const answer = await server.sendRaw(ADDRESSES[example.call]!, body);
  const registered = registeredErrors.find((error) => error.name === example.error)!;
  const error = answer.body.error;
  const description = JSON.stringify(example);

  assert.equal(error?.name, example.error, description);
  assert.equal(error.code, registered.code, description);
  assert.equal(error.category, registered.category, description);
  assert.equal(error.retryable, registered.retryable, description);
  assert.equal(error.commit_outcome, isWrite ? 'not_committed' : 'not_applicable', description);

  if (example.line) {
    assert.equal(error.spans[0].start.line, example.line, description);
  }
}

async function checkClient(client: Client, example: ErrorCase): Promise<void> {
  const error = await catchManjoError(callClient(client, example));
  const registered = registeredErrors.find((candidate) => candidate.name === example.error)!;
  const isWrite = example.call === 'write';

  assert.equal(error.reason, example.error);
  assert.equal(error.code, registered.code);
  assert.equal(error.commitOutcome, isWrite ? 'not_committed' : 'not_applicable');

  if (example.line) {
    assert.equal(error.spans[0]!.start.line, example.line);
  }
}

test('no error of ManjoDB is forgotten', () => {
  const errorsWithCase = new Set(cases.map((example) => example.error));
  const coveredErrors = [...errorsWithCase, ...Object.keys(elsewhere)];

  assert.deepEqual(
    coveredErrors.toSorted(),
    registeredErrors.map((error) => error.name).toSorted(),
  );
});

test('each error arrives as the specification says', async () => {
  await using server = await TestServer.start(await createSharedDatabase('conformance'));
  const firstPage = 'find s: Service\nshow s._id\ntake 1';
  const before = await server.client.query(firstPage);

  for (const example of cases) {
    await checkAnswer(server, example);

    if (canBeSentByClient(example)) {
      await checkClient(server.client, example);
    }
  }

  const after = await server.client.query(firstPage);
  assert.equal(
    after.commitSequence,
    before.commitSequence,
    'a failed request has changed something',
  );
});
