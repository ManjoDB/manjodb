import assert from 'node:assert/strict';
import { test } from 'node:test';
import { mql } from './mql.ts';

test('a value becomes a parameter', () => {
  const query = mql`find s: Service where s.tier = ${1} and s.name = ${'Billing'} show s._id`;

  assert.equal(
    query.text,
    'find s: Service where s.tier = $value1 and s.name = $value2 show s._id',
  );
  assert.deepEqual(query.parameters, { value1: 1, value2: 'Billing' });
});

test('a value cannot change the query', () => {
  const dangerousText = '"\nremove node s';

  const query = mql`where s.name = ${dangerousText}`;

  assert.equal(query.text, 'where s.name = $value1');
  assert.deepEqual(query.parameters, { value1: dangerousText });
});

test('a query without values stays as it is', () => {
  assert.deepEqual(mql`find s: Service`, { text: 'find s: Service', parameters: {} });
});

test('backslashes belong to MQL, and backticks can be written', () => {
  const query = mql`where s.\`full name\` = "a\nb"`;

  assert.equal(query.text, 'where s.`full name` = "a\\nb"');
});
