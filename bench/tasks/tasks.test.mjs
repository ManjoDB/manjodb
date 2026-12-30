// node --test bench/tasks/
import { strict as assert } from 'node:assert';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';

import { check } from './check.mjs';
import { expected, inputs, load } from './expected.mjs';
import { tasks } from './mql.mjs';

const list = readFileSync(fileURLToPath(new URL('../../research/product-proof/reference-tasks.md', import.meta.url)), 'utf8');
const frozen = [...list.matchAll(/^\| (D[12]-\d\d) \|/gm)].map(([, id]) => id);

test('every frozen task has an answer, inputs, and a version in MQL', () => {
  assert.equal(frozen.length, 27);
  for (const set of [expected, inputs, tasks]) assert.deepEqual(Object.keys(set).sort(), [...frozen].sort());
});

test('the expected answers hold where they can be read off the data', () => {
  const d1 = load('d1', 'adversarial');
  const give = (g, task, input) => expected[task](g, input).map((row) => row.join(' ')).sort();
  assert.deepEqual(give(d1, 'D1-06', { service: 'chain-00' }), [1, 2, 3, 4, 5, 6].map((n) => `chain-0${n} ${n}`));
  assert.deepEqual(give(d1, 'D1-10', { service: 'way-start' }), ['way-end', 'way-middle', 'way-mixed']);
  assert.ok(give(d1, 'D1-06', { service: 'way-start' }).includes('way-staging 1'));
  assert.deepEqual(give(d1, 'D1-08', { service: 'far-0' }), ['two'], 'the seventh step is too far');
  assert.deepEqual(give(d1, 'D1-05', { service: 'owned-by-none' }), []);
  assert.deepEqual(give(d1, 'D1-08', { service: 'owned-by-none' }), ['one', 'three', 'two']);
  assert.deepEqual(give(d1, 'D1-13', { service: 'ring-0' }), ['5']);
  assert.deepEqual(give(d1, 'D1-13', { service: 'ring-entry' }), []);
  const d2 = load('d2', 'adversarial');
  assert.deepEqual(give(d2, 'D2-04', { dataset: 'chain-00', dashboard: 'view-10' }), ['21'], '10 datasets, and the last hop');
  assert.deepEqual(give(d2, 'D2-04', { dataset: 'chain-00', dashboard: 'view-11' }), []);
  assert.deepEqual(give(d2, 'D2-07', { dataset: 'three-writers' }).length, 4, 'two runs tie');
});

for (const app of ['d1', 'd2']) {
  test(`every MQL answer for ${app} is right on the adversarial set`, { timeout: 240_000 }, async () => {
    const report = await check(app, 'adversarial');
    assert.deepEqual(report.filter((result) => result.wrong.length).map((r) => [r.task, r.wrong[0]]), []);
  });
}

for (const app of ['d1', 'd2']) {
  test(`every ${app} question can be answered through the tools for agents`, { timeout: 240_000 }, async () => {
    const report = await check(app, 'adversarial', { tools: true });
    assert.deepEqual(report.filter((result) => result.wrong.length).map((r) => [r.task, r.wrong[0]]), []);
    // Only a hub has more than a tool shows, and the tool says so.
    for (const { task, refused, inputs } of report) assert.ok(refused <= 1 && refused < inputs, `${task}: ${refused} refused`);
  });
}
