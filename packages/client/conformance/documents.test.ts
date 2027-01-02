// Runs the shared queries of spec/corpus/reference through the client.
import assert from 'node:assert/strict';
import { readdirSync } from 'node:fs';
import { test } from 'node:test';
import { createRequestId, type Receipt, type Row } from '../src/index.ts';
import { catchManjoError } from './support/helpers.ts';
import { copyDatabase, findSpecFile, readSpecFile } from './support/program.ts';
import { isExpressible, toParameters } from './support/protocol-values.ts';
import { createSharedDatabase } from './support/shared-database.ts';
import { TestServer } from './support/test-server.ts';

const CASES_FOLDER = 'corpus/reference/cases';
const EXPECTED_RUNS = 40;

interface Expectation {
  error?: string;
  line?: number;
  rows?: Row[];
  has_more?: boolean;
  counts?: Partial<Receipt['counts']>;
  replayed?: boolean;
  unchanged?: boolean;
}

interface Run {
  /** A write that only prepares the next run. */
  apply?: string;
  mql?: string;
  params?: Record<string, unknown>;
  /** Runs with the same label send the same request ID. */
  request?: string;
  limits?: { examined_edges?: number };
  expect: Expectation;
}

interface SentWrite {
  requestId: string;
  receipt?: Receipt;
}

/** Plays the runs of one shared case, one after the other. */
class CasePlayer {
  private readonly server: TestServer;
  private readonly name: string;
  private readonly sentWrites = new Map<string, SentWrite>();
  private readonly cursors: (string | null)[] = [];

  constructor(server: TestServer, name: string) {
    this.server = server;
    this.name = name;
  }

  async play(run: Run, defaultQuery: string): Promise<void> {
    if (run.apply) {
      await this.server.client.write(run.apply);
      this.cursors.push(null);
      return;
    }

    const query = run.mql ?? defaultQuery;
    const values = this.fillInCursors(run.params ?? {});

    if (!isExpressible(() => toParameters(values))) {
      await this.playWithoutClient(run, query, values);
    } else if (isWrite(query)) {
      await this.playWrite(run, query, values);
    } else {
      await this.playRead(run, query, values);
    }
  }

  // A run can ask for the cursor of an earlier run, whose number starts at 1.
  private fillInCursors(values: Record<string, unknown>): Record<string, unknown> {
    const filled: Record<string, unknown> = {};
    for (const [name, value] of Object.entries(values)) {
      const runNumber = Object(value).$cursor_of_run;
      filled[name] = runNumber ? this.cursors[runNumber - 1] : value;
    }

    return filled;
  }

  private async playWithoutClient(
    run: Run,
    query: string,
    values: Record<string, unknown>,
  ): Promise<void> {
    const { body } = await this.server.sendRaw('/v1/query', { mql: query, params: values });

    assert.equal(body.error.name, run.expect.error, this.name);
    this.cursors.push(null);
  }

  private async playRead(run: Run, query: string, values: Record<string, unknown>): Promise<void> {
    const options = { maxExaminedEdges: run.limits?.examined_edges };
    const request = this.server.client.query(query, toParameters(values), options);

    if (run.expect.error) {
      await this.expectError(request, run.expect);
      this.cursors.push(null);
      return;
    }

    const page = await request;
    assert.deepEqual(page.rows, run.expect.rows, this.name);
    assert.equal(page.hasMore, run.expect.has_more, this.name);
    this.cursors.push(page.cursor);
  }

  private async playWrite(run: Run, query: string, values: Record<string, unknown>): Promise<void> {
    const commitsBefore = await this.countCommits();
    const sentWrite = this.findSentWrite(run.request);
    const request = this.server.client.write(query, toParameters(values), {
      requestId: sentWrite.requestId,
    });

    if (run.expect.error) {
      const error = await this.expectError(request, run.expect);
      assert.equal(error.commitOutcome, 'not_committed', this.name);
    } else {
      this.checkReceipt(await request, sentWrite, run.expect);
    }

    if (run.expect.unchanged) {
      assert.equal(await this.countCommits(), commitsBefore, this.name);
    }

    this.cursors.push(null);
  }

  private findSentWrite(label: string | undefined): SentWrite {
    const earlierWrite = label && this.sentWrites.get(label);
    if (earlierWrite) {
      return earlierWrite;
    }

    const newWrite: SentWrite = { requestId: createRequestId() };
    if (label) {
      this.sentWrites.set(label, newWrite);
    }

    return newWrite;
  }

  private checkReceipt(receipt: Receipt, sentWrite: SentWrite, expected: Expectation): void {
    if (expected.rows) {
      assert.deepEqual(receipt.row, expected.rows[0] ?? null, this.name);
    }

    if (expected.counts) {
      assert.deepEqual(receipt.counts, { nodes: {}, edges: {}, ...expected.counts }, this.name);
    }

    if (expected.replayed) {
      assert.deepEqual(receipt, sentWrite.receipt, this.name);
    }

    sentWrite.receipt = receipt;
  }

  private async expectError(request: Promise<unknown>, expected: Expectation) {
    const error = await catchManjoError(request);
    assert.equal(error.reason, expected.error, this.name);

    if (expected.line) {
      assert.equal(error.spans[0]?.start.line, expected.line, this.name);
    }

    return error;
  }

  private async countCommits() {
    const page = await this.server.client.query('find u: User\nshow u._id\ntake 1');

    return page.commitSequence;
  }
}

function isWrite(query: string): boolean {
  return query.trimStart().startsWith('write');
}

function findCaseNames(): string[] {
  return readdirSync(findSpecFile(CASES_FOLDER))
    .filter((fileName) => fileName.endsWith('.manjoql'))
    .map((fileName) => fileName.replace('.manjoql', ''));
}

test('every shared query does what the specification says', async () => {
  const databaseFolder = await createSharedDatabase('corpus/reference');
  let playedRuns = 0;

  for (const name of findCaseNames()) {
    const query = readSpecFile(`${CASES_FOLDER}/${name}.manjoql`);
    const { runs } = JSON.parse(readSpecFile(`${CASES_FOLDER}/${name}.json`)) as { runs: Run[] };
    await using server = await TestServer.start(copyDatabase(databaseFolder));
    const player = new CasePlayer(server, name);

    for (const run of runs) {
      await player.play(run, query);
      playedRuns++;
    }
  }

  assert.ok(playedRuns >= EXPECTED_RUNS, `only ${playedRuns} runs`);
});
