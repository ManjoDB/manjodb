import { QueryHasCursorError } from './errors.ts';

/** The parameter in which `pages` sends the cursor. */
export const CURSOR_PARAMETER = 'manjo_cursor';

const DEFAULT_PAGE_SIZE = 100;
const TAKE_LINE = /^\s*take\s+\d+/;
const TAKE_LINE_WITH_CURSOR = /^\s*take\s+\d+\s+after\b/;

/** Adds the cursor to a query, so that it continues where the last page ended. */
export function createNextPageQuery(query: string): string {
  const lines = query.split('\n');
  const takeLineNumber = lines.findLastIndex((line) => TAKE_LINE.test(line));

  if (takeLineNumber === -1) {
    return `${query.trimEnd()}\ntake ${DEFAULT_PAGE_SIZE} after $${CURSOR_PARAMETER}`;
  }

  const takeLine = lines[takeLineNumber]!;
  if (TAKE_LINE_WITH_CURSOR.test(takeLine)) {
    throw new QueryHasCursorError();
  }

  lines[takeLineNumber] = takeLine.replace(
    TAKE_LINE,
    (take) => `${take} after $${CURSOR_PARAMETER}`,
  );
  return lines.join('\n');
}
