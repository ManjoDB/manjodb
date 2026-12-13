import assert from 'node:assert/strict';
import { test } from 'node:test';
import { name } from './index.ts';

test('the package names itself', () => {
  assert.equal(name, '@manjodb/embedded');
});
