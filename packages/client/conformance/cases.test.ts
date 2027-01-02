// The examples that all parts of ManjoDB share, through the client and a real server.
import assert from 'node:assert/strict';
import { readdirSync } from 'node:fs';
import { join } from 'node:path';
import { test } from 'node:test';
import { type Client, ManjoError, newRequestId, type FindRequest, type Receipt, type ReachRequest, type ShortestPathRequest } from '../src/index.ts';
import { copy, fixture, parameter, parameters, raw, root, serve, spec, type Server } from './harness.ts';

type Json = Record<string, unknown>;
interface Run {
  apply?: string; mql?: string; params?: Json; request?: string; limits?: { examined_edges?: number };
  expect: { error?: string; line?: number; rows?: Json[]; has_more?: boolean; counts?: Record<'nodes' | 'edges', Json>; replayed?: boolean; unchanged?: boolean };
}
interface Case { name: string; fixture: string; operation: string; request: Json; limits?: { examined_edges?: number; counted_edges?: number }; expect: Json }

/** What a client may not even send, because a program cannot say it. */
const cannot = (action: () => unknown): boolean => {
  try {
    action();
    return false;
  } catch {
    return true;
  }
};
const failure = async (action: Promise<unknown>): Promise<ManjoError> => {
  const error = await action.then(() => assert.fail('it was no error'), (error: unknown) => error);
  if (!(error instanceof ManjoError)) throw error;
  return error;
};
const commits = async ({ client }: Server) => (await client.query('find u: User\nshow u._id\ntake 1')).commitSeq;

test('the documents', async () => {
  const at = await fixture('corpus/reference');
  const folder = join(root, 'spec/corpus/reference/cases');
  const names = readdirSync(folder).filter((name) => name.endsWith('.manjoql')).map((name) => name.slice(0, -8));
  let done = 0;
  await using shared = await serve(copy(at));
  for (const name of names) {
    const document = spec(`corpus/reference/cases/${name}.manjoql`);
    const { runs } = JSON.parse(spec(`corpus/reference/cases/${name}.json`)) as { runs: Run[] };
    // Only those that change something need a database of their own.
    const changes = runs.some((run) => run.apply ?? (run.mql ?? document).trimStart().startsWith('write'));
    const own = changes ? await serve(copy(at)) : undefined;
    const server = own ?? shared;
    const { client } = server;
    const labels = new Map<string, { id: string; receipt?: Receipt }>();
    const cursors: (string | null)[] = [];
    for (const [n, run] of runs.entries()) {
      const where = `${name}, run ${n + 1}`;
      if (run.apply) {
        await client.write(run.apply);
        cursors.push(null);
        continue;
      }
      const mql = run.mql ?? document;
      const wire = Object.fromEntries(Object.entries(run.params ?? {}).map(([name, value]) =>
        [name, (value as { $cursor_of_run?: number } | null)?.$cursor_of_run ? cursors[(value as { $cursor_of_run: number }).$cursor_of_run - 1] : value]));
      const { expect } = run;
      const before = await commits(server);
      done++;
      if (cannot(() => parameters(wire))) {
        const { json } = await raw(server, '/v1/query', { mql, params: wire });
        assert.equal(json.error.name, expect.error, where);
        continue;
      }
      if (!mql.trimStart().startsWith('write')) {
        const asked = client.query(mql, parameters(wire), { maxExaminedEdges: run.limits?.examined_edges });
        if (expect.error) {
          const error = await failure(asked);
          assert.equal(error.reason, expect.error, where);
          if (expect.line) assert.equal(error.spans[0]?.start.line, expect.line, where);
          continue;
        }
        const page = await asked;
        assert.deepEqual(page.rows, expect.rows, where);
        assert.equal(page.hasMore, expect.has_more, where);
        cursors[n] = page.cursor;
        continue;
      }
      const label = labels.get(run.request ?? '') ?? { id: newRequestId() };
      if (run.request) labels.set(run.request, label);
      const asked = client.write(mql, parameters(wire), { requestId: label.id });
      if (expect.error) {
        const error = await failure(asked);
        assert.deepEqual([error.reason, error.commitOutcome, error.requestId], [expect.error, 'not_committed', label.id], where);
        if (expect.line) assert.equal(error.spans[0]?.start.line, expect.line, where);
      } else {
        const receipt = await asked;
        if (expect.rows) assert.deepEqual(receipt.row, expect.rows[0] ?? null, where);
        if (expect.counts) assert.deepEqual(receipt.counts, Object.assign({ nodes: {}, edges: {} }, expect.counts), where);
        if (expect.replayed) assert.deepEqual(receipt, label.receipt, where);
        label.receipt = receipt;
      }
      if (expect.unchanged) assert.equal(await commits(server), before, where);
    }
    await own?.stop();
  }
  assert.ok(done >= 40, String(done));
});

/** A request of a program from one of the protocol. What the client does not know stays. */
function request(wire: Json): Json {
  const names: Record<string, string> = { max_depth: 'maxDepth', ends_at: 'endsAt', include_start: 'includeStart', min_depth: 'minDepth', max_nodes: 'maxNodes' };
  const place = (at: unknown) => (at && typeof at === 'object' && 'value' in at ? { ...at, value: parameter(at.value) } : at);
  return Object.fromEntries(Object.entries(wire).map(([name, value]) => [
    names[name] ?? name,
    name === 'params' ? parameters(value as Json) : name === 'start' || name === 'target' ? place(value) : value,
  ]));
}

test('paths', async () => {
  const servers: Record<string, Server> = {};
  for (const name of ['paths', 'reference', 'conditions']) servers[name] = await serve(await fixture(`corpus/${name}`));
  const { cases } = JSON.parse(spec('corpus/paths/cases.json')) as { cases: Case[] };
  let [done, without] = [0, 0];
  for (const { name, fixture, operation, request: wire, limits, expect } of cases) {
    const server = servers[fixture]!;
    done++;
    if (cannot(() => request(wire))) {
      without++;
      const { json } = await raw(server, `/v1/paths/${operation === 'reach' ? 'reach' : 'shortest'}`, wire);
      assert.equal(json.error?.name, expect.error, name);
      continue;
    }
    // A count has a limit of its own, and a request names whichever is the one for it.
    const options = { maxExaminedEdges: 'nearest' in wire ? limits?.counted_edges : limits?.examined_edges };
    const { client } = server;
    if (operation === 'reach') {
      const asked = client.reach(request(wire) as unknown as ReachRequest, options);
      if (expect.error) {
        assert.equal((await failure(asked)).reason, expect.error, name);
        continue;
      }
      const reached = await asked;
      assert.deepEqual(reached.results.map(({ depth, node, position, path }) => [depth, node, position, path.edges]), expect.results, name);
      assert.equal(reached.complete, expect.complete, name);
      assert.deepEqual([reached.total, reached.totalByDepth], [expect.total, expect.total_by_depth], name);
    } else {
      const asked = client.shortestPath(request(wire) as unknown as ShortestPathRequest, options);
      if (expect.error) {
        assert.equal((await failure(asked)).reason, expect.error, name);
        continue;
      }
      const { path, position, complete } = await asked;
      assert.deepEqual(path && [position, path.edges], expect.path, name);
      if ('complete' in expect) assert.equal(complete, expect.complete, name);
    }
  }
  for (const server of Object.values(servers)) await server.stop();
  assert.ok(done >= 100 && without < 10, `${done}, ${without}`);
});

test('names', async () => {
  await using server = await serve(await fixture('corpus/find'));
  const { cases } = JSON.parse(spec('corpus/find/cases.json')) as { cases: Case[] };
  for (const { name, request, expect } of cases) {
    const asked = server.client.findNodes(request as unknown as FindRequest);
    if (expect.error) {
      assert.equal((await failure(asked)).reason, expect.error, name);
      continue;
    }
    const found = await asked;
    assert.deepEqual(found.candidates.map(({ node, match, property, text }) => [node, match, property, text]), expect.candidates, name);
    assert.deepEqual([found.total, found.hasMore], [expect.total, expect.has_more ?? false], name);
  }
});

test('each error that one request can bring about', async () => {
  await using server = await serve(await fixture('conformance'));
  const { client } = server;
  const { cases, elsewhere } = JSON.parse(spec('conformance/errors.json')) as
    { cases: { error: string; call: string; body: Json; line?: number }[]; elsewhere: Json };
  const { errors } = JSON.parse(spec('errors.json')) as { errors: { code: string; name: string; category: string; retryable: string }[] };
  // No error of the registry is forgotten.
  const named = [...new Set(cases.map(({ error }) => error)), ...Object.keys(elsewhere)];
  assert.deepEqual(named.toSorted(), errors.map(({ name }) => name).toSorted());

  const calls: Record<string, [string, (client: Client, body: Json) => Promise<unknown>]> = {
    query: ['/v1/query', (client, { mql, params, max_examined_edges }) => client.query(mql as string, parameters(params as Json), { maxExaminedEdges: max_examined_edges as number })],
    write: ['/v1/write', (client, { mql, params, request_id }) => client.write(mql as string, parameters(params as Json), { requestId: request_id as string })],
    validate: ['/v1/validate', (client, { mql }) => client.validate(mql as string)],
    explain: ['/v1/explain', (client, { mql }) => client.explain(mql as string)],
    reach: ['/v1/paths/reach', (client, body) => client.reach(request(body) as unknown as ReachRequest)],
    shortest_path: ['/v1/paths/shortest', (client, body) => client.shortestPath(request(body) as unknown as ShortestPathRequest)],
    find_nodes: ['/v1/nodes/find', (client, body) => client.findNodes(body as unknown as FindRequest)],
  };
  const now = async () => (await client.query('find s: Service\nshow s._id\ntake 1')).commitSeq;
  const before = await now();
  const through = new Set<string>();
  for (const { error: wanted, call, body, line } of cases) {
    const [path, run] = calls[call]!;
    const known = errors.find(({ name }) => name === wanted)!;
    const outcome = call === 'write' ? 'not_committed' : 'not_applicable';
    const { status, json } = await raw(server, path, call === 'write' ? { request_id: newRequestId(), ...body } : body);
    const { error } = json;
    assert.deepEqual(
      [error?.name, error?.code, error?.category, error?.retryable, error?.commit_outcome, error?.spans[0]?.start.line],
      [wanted, known.code, known.category, known.retryable, outcome, line ?? error?.spans[0]?.start.line], JSON.stringify(body));
    assert.ok(status >= 400 && status < 500, `${wanted}: ${status}`);
    // The client has no way to send a field of a query that does not exist.
    if (cannot(() => parameters((body.params ?? {}) as Json)) || 'surprise' in body) continue;
    const thrown = await failure(run(client, body));
    assert.deepEqual([thrown.reason, thrown.code, thrown.status, thrown.commitOutcome, thrown.spans], [wanted, known.code, status, outcome, error.spans], wanted);
    through.add(wanted);
  }
  assert.ok(through.size >= 38, String(through.size));
  assert.equal(await now(), before, 'nothing of it was written');
});
