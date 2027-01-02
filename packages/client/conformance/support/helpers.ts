import assert from 'node:assert/strict';
import { ManjoError, type Page, type Row } from '../../src/index.ts';

/** Waits until a request fails, and returns its error. */
export async function catchManjoError(request: Promise<unknown>): Promise<ManjoError> {
  try {
    await request;
  } catch (error) {
    assert.ok(error instanceof ManjoError, String(error));
    return error;
  }

  assert.fail('the request did not fail');
}

/** Puts the rows of all pages together. */
export async function collectRows(pages: AsyncIterable<Page>): Promise<Row[]> {
  const allRows: Row[] = [];
  for await (const page of pages) {
    allRows.push(...page.rows);
  }

  return allRows;
}

/** Pauses a test. */
export async function wait(milliseconds: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, milliseconds));
}

/** Starts the same work several times at once, and waits for all of it. */
export async function runAtTheSameTime(
  count: number,
  work: (number: number) => Promise<void>,
): Promise<void> {
  const running: Promise<void>[] = [];
  for (let number = 0; number < count; number++) {
    running.push(work(number));
  }

  await Promise.all(running);
}
