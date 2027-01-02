import assert from 'node:assert/strict';
import { test } from 'node:test';
import { QueryHasCursorError } from './errors.ts';
import { createNextPageText } from './next-page.ts';

test('a query without `take` gets one', () => {
  assert.equal(
    createNextPageText('find t: T\nshow t.a'),
    'find t: T\nshow t.a\ntake 100 after $manjo_cursor',
  );
});

test('the cursor is added to the `take` of the query', () => {
  assert.equal(
    createNextPageText('find t: T\nshow t.a\n  take 7 # a few\n'),
    'find t: T\nshow t.a\n  take 7 after $manjo_cursor # a few\n',
  );
});

test('a `take` in a comment does not count', () => {
  assert.equal(
    createNextPageText('show t.a # take 5\n'),
    'show t.a # take 5\ntake 100 after $manjo_cursor',
  );
});

test('a query that has a cursor already is refused', () => {
  assert.throws(() => createNextPageText('show t.a\ntake 7 after $mine'), QueryHasCursorError);
});
