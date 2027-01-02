import assert from 'node:assert/strict';
import { test } from 'node:test';
import { type Client, type CommitOutcome, createRequestId, ManjoError, mql } from '../src/index.ts';
import { collectRows, runAtTheSameTime } from './support/helpers.ts';
import {
  ADD_REGION,
  addService,
  ALL_REGIONS,
  ALL_SERVICES,
  createServiceDatabase,
  INITIAL_REGIONS,
  INITIAL_SERVICES,
} from './support/service-database.ts';
import { TestServer } from './support/test-server.ts';
import { FAULTS, UnreliableConnection } from './support/unreliable-connection.ts';

const PROGRAMS = 12;
const WRITES_OF_EACH_PROGRAM = 40;
const SERVICES_OF_EACH_PROGRAM = 8;
const ENOUGH_TIME = { timeoutMs: 30_000 };
// So short that a write often gives up in the middle.
const LITTLE_TIME = { timeoutMs: 30 };
const MOST_QUESTIONS = 30;
const LEAST_FAULTS_OF_EACH_KIND = 15;

type KnownOutcome = 'committed' | 'not_committed';

/** Writes once, and does not stop before it knows whether that has happened. */
async function writeAndFindOutcome(
  client: Client,
  requestId: string,
  timeoutMs: number,
): Promise<KnownOutcome> {
  const outcome = await tryToWrite(client, requestId, timeoutMs);
  if (outcome === 'committed' || outcome === 'not_committed') {
    return outcome;
  }

  return lookUpOutcome(client, requestId);
}

/** Asks until there is an answer, because a busy server can say that it does not know yet. */
async function lookUpOutcome(client: Client, requestId: string): Promise<KnownOutcome> {
  for (let question = 0; question < MOST_QUESTIONS; question++) {
    const { state } = await client.lookup(requestId, { waitMs: 1000, ...ENOUGH_TIME });
    if (state === 'committed' || state === 'not_committed') {
      return state;
    }
  }

  assert.fail(`nobody knows what became of ${requestId}`);
}

async function tryToWrite(
  client: Client,
  requestId: string,
  timeoutMs: number,
): Promise<CommitOutcome | 'committed'> {
  try {
    await client.write(ADD_REGION, { requestId, timeoutMs });
    return 'committed';
  } catch (error) {
    assert.ok(error instanceof ManjoError, String(error));
    assert.equal(error.requestId, requestId);
    return error.commitOutcome;
  }
}

test('over an unreliable connection, each write happens once or not at all', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  using connection = await UnreliableConnection.open(server);
  const outcomes = new Map<string, KnownOutcome>();

  await runAtTheSameTime(PROGRAMS, async () => {
    for (let number = 0; number < WRITES_OF_EACH_PROGRAM; number++) {
      const requestId = createRequestId();
      const { timeoutMs } = number % 4 === 0 ? LITTLE_TIME : ENOUGH_TIME;
      outcomes.set(requestId, await writeAndFindOutcome(connection.client, requestId, timeoutMs));
    }
  });
  // A copy that arrives late must not change anything.
  await connection.waitUntilQuiet();

  for (const [requestId, outcome] of outcomes) {
    const { state } = await server.client.lookup(requestId);
    assert.equal(state, outcome);
  }

  const committedWrites = [...outcomes.values()].filter(
    (outcome) => outcome === 'committed',
  ).length;
  const regions = await collectRows(server.client.pages(ALL_REGIONS));
  assert.equal(regions.length, INITIAL_REGIONS + committedWrites);
  for (const fault of FAULTS) {
    assert.ok(connection.countFaults(fault) > LEAST_FAULTS_OF_EACH_KIND, fault);
  }
});

test('over an unreliable connection, a program sees what it has written', async () => {
  await using server = await TestServer.start(createServiceDatabase());
  using connection = await UnreliableConnection.open(server);

  await runAtTheSameTime(PROGRAMS, async (program) => {
    for (let number = 0; number < SERVICES_OF_EACH_PROGRAM; number++) {
      const key = `program-${program}-service-${number}`;
      await addService(connection.client, key, ENOUGH_TIME);

      const query = mql`find s: Service
        where s.key = ${key}
        show s.key`;
      const page = await connection.client.query(query, ENOUGH_TIME);
      assert.deepEqual(page.rows, [{ s_key: key }]);
    }
  });
  await connection.waitUntilQuiet();

  const services = await collectRows(server.client.pages(ALL_SERVICES));
  assert.equal(services.length, INITIAL_SERVICES + PROGRAMS * SERVICES_OF_EACH_PROGRAM);
});
