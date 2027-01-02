// Runs the shared queries of spec/corpus/reference through the client.
import assert from 'node:assert/strict';
import { readdirSync } from 'node:fs';
import { test } from 'node:test';
import { z } from 'zod';
import {
  createRequestId,
  type ManjoError,
  mql,
  type MqlQuery,
  type Receipt,
  type Value,
} from '../src/index.ts';
import { catchManjoError } from './support/helpers.ts';
import { copyDatabase, findSpecFile, readSpecFile, readSpecJson } from './support/program.ts';
import { createSharedDatabase } from './support/shared-database.ts';
import { parametersSchema } from './support/shared-examples.ts';
import { TestServer } from './support/test-server.ts';

const CASES_FOLDER = 'corpus/reference/cases';
const EXPECTED_RUNS = 40;

const expectationSchema = z.strictObject({
  error: z.string().optional(),
  line: z.int().optional(),
  rows: z.array(z.unknown()).optional(),
  has_more: z.boolean().optional(),
  counts: z.looseObject({}).optional(),
  replayed: z.boolean().optional(),
  unchanged: z.boolean().optional(),
});

const runSchema = z.strictObject({
  /** A write that only prepares the next run. */
  apply: z.string().optional(),
  mql: z.string().optional(),
  params: z.record(z.string(), z.unknown()).default({}),
  /** Runs with the same label send the same request ID. */
  request: z.string().optional(),
  limits: z.object({ examined_edges: z.int() }).optional(),
  expect: expectationSchema.default({}),
});

const caseSchema = z.object({ runs: z.array(runSchema) });
const cursorReferenceSchema = z.object({ $cursor_of_run: z.int() });

type Expectation = z.output<typeof expectationSchema>;
type Run = z.output<typeof runSchema>;

interface SentWrite {
  requestId: string;
  receipt?: Receipt;
}

/** Plays the runs of one shared case, one after the other. */
class CasePlayer {
  private readonly server: TestServer;
  private readonly name: string;
  private readonly sentWrites = new Map<string, SentWrite>();
  private readonly cursorOfRun = new Map<number, string | null>();

  constructor(server: TestServer, name: string) {
    this.server = server;
    this.name = name;
  }

  async play(run: Run, runNumber: number, defaultText: string): Promise<void> {
    if (run.apply) {
      await this.server.client.write({ text: run.apply, parameters: {} });
      return;
    }

    const text = run.mql ?? defaultText;
    const values = this.fillInCursors(run.params);
    const parameters = parametersSchema.safeParse(values);

    if (!parameters.success) {
      await this.playWithoutClient(run, text, values);
      return;
    }

    const query = { text, parameters: parameters.data };
    if (isWrite(text)) {
      await this.playWrite(run, query);
    } else {
      await this.playRead(run, runNumber, query);
    }
  }

  private fillInCursors(values: Record<string, unknown>): Record<string, unknown> {
    const filled: Record<string, unknown> = {};
    for (const [name, value] of Object.entries(values)) {
      const reference = cursorReferenceSchema.safeParse(value);
      filled[name] = reference.success
        ? this.cursorOfRun.get(reference.data.$cursor_of_run)
        : value;
    }

    return filled;
  }

  private async playWithoutClient(run: Run, text: string, values: unknown): Promise<void> {
    const answer = await this.server.sendRaw('/v1/query', { mql: text, params: values });

    assert.equal(answer.error?.name, run.expect.error, this.name);
  }

  private async playRead(run: Run, runNumber: number, query: MqlQuery): Promise<void> {
    const options = { maxExaminedEdges: run.limits?.examined_edges };
    const request = this.server.client.query(query, options);

    if (run.expect.error) {
      this.checkError(await catchManjoError(request), run.expect);
      return;
    }

    const page = await request;
    assert.deepEqual(page.rows, run.expect.rows, this.name);
    assert.equal(page.hasMore, run.expect.has_more, this.name);
    this.cursorOfRun.set(runNumber, page.cursor);
  }

  private async playWrite(run: Run, query: MqlQuery): Promise<void> {
    const commitsBefore = await this.countCommits();
    const sentWrite = this.findSentWrite(run.request);
    const request = this.server.client.write(query, { requestId: sentWrite.requestId });

    if (run.expect.error) {
      const error = await catchManjoError(request);
      this.checkError(error, run.expect);
      assert.equal(error.commitOutcome, 'not_committed', this.name);
    } else {
      this.checkReceipt(await request, sentWrite, run.expect);
    }

    if (run.expect.unchanged) {
      assert.equal(await this.countCommits(), commitsBefore, this.name);
    }
  }

  // A run without a label is always a new write.
  private findSentWrite(label = createRequestId()): SentWrite {
    const earlierWrite = this.sentWrites.get(label);
    if (earlierWrite) {
      return earlierWrite;
    }

    const newWrite: SentWrite = { requestId: createRequestId() };
    this.sentWrites.set(label, newWrite);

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

  private checkError(error: ManjoError, expected: Expectation): void {
    assert.equal(error.reason, expected.error, this.name);

    if (expected.line) {
      assert.equal(error.spans[0].start.line, expected.line, this.name);
    }
  }

  private async countCommits(): Promise<Value> {
    const page = await this.server.client.query(mql`find u: User
      show u._id`);

    return page.commitSequence;
  }
}

function isWrite(text: string): boolean {
  return text.trimStart().startsWith('write');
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
    const text = readSpecFile(`${CASES_FOLDER}/${name}.manjoql`);
    const { runs } = caseSchema.parse(readSpecJson(`${CASES_FOLDER}/${name}.json`));
    await using server = await TestServer.start(copyDatabase(databaseFolder));
    const player = new CasePlayer(server, name);

    for (const [index, run] of runs.entries()) {
      await player.play(run, index + 1, text);
      playedRuns++;
    }
  }

  assert.ok(playedRuns >= EXPECTED_RUNS, `only ${playedRuns} runs`);
});
