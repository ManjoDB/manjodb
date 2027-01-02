// node --test bench/agents/
//
// Nothing here calls a model or needs PostgreSQL. A small program stands in for
// the agent.
import { strict as assert } from 'node:assert';
import { mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';

import { changePlan, changes, differences, gradeChange, markdown as changesMarkdown, wanted } from './changes.mjs';
import { guide } from './guides.mjs';
import { impossible, markdown as impossibleMarkdown, NOT_RECORDED } from './impossible.mjs';
import { grade, markdown, questions, right } from './questions.mjs';
import { answerIn, clean, command, MODEL, plan, run, SETUPS, Stop } from './run.mjs';
import { world } from './world.mjs';

const byId = (id) => questions.find((q) => q.id === id);

test('the questions are as the plan says', () => {
  for (const name of ['services', 'lineage']) {
    const of = questions.filter((q) => q.world === name);
    const kinds = Object.fromEntries(Object.entries(Object.groupBy(of, (q) => q.kind)).map(([kind, all]) => [kind, all.length]));
    assert.deepEqual(kinds, { name: 3, steps: 4, path: 2, condition: 2, none: 1 });
    assert.equal(of.filter((q) => q.first).length, 4);
    const keys = world(name).nodes.map((node) => node.properties.key);
    assert.equal(new Set(keys).size, keys.length, 'a key means one thing');
  }
  assert.ok(questions.filter((q) => q.sql).length >= 4);
  for (const q of questions) {
    const answer = right(q);
    assert.ok(Array.isArray(answer) ? answer.length <= 50 && answer.length > 0 === (q.kind !== 'none') : answer > 0, q.id);
    assert.doesNotMatch(q.text, /SOURCE|TARGET|DASHBOARD|RUN/);
  }
});

test('the list for people is current', () => {
  const file = readFileSync(new URL('QUESTIONS.md', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
  assert.equal(file, markdown());
});

test('the world is always the same', () => {
  assert.deepEqual(world('services'), world('services'));
});

test('the guides are about equally long', () => {
  for (const name of ['services', 'lineage']) {
    const [a, b] = ['manjodb', 'postgres'].map((database) => guide(name, database).length);
    assert.ok(Math.max(a, b) / Math.min(a, b) < 1.2, `${name}: ${a} and ${b}`);
  }
});

test('answers are graded by what they hold', () => {
  const list = byId('S02');
  assert.equal(grade(list, right(list).toReversed()), 'right', 'the order does not matter');
  assert.equal(grade(list, right(list).slice(1)), 'wrong');
  assert.equal(grade(list, [...right(list), 'cart-api']), 'wrong');
  assert.equal(grade(list, 'unknown'), 'open');
  assert.equal(grade(list, undefined), 'open');
  assert.equal(grade(byId('S07'), right(byId('S07'))), 'right');
  assert.equal(grade(byId('S07'), String(right(byId('S07')))), 'wrong');
  assert.equal(grade(byId('S12'), []), 'right');
  assert.equal(grade(byId('S12'), ['ledger-sync']), 'wrong');
  const chain = ['raw.fraud', 'clean-fraud', 'clean.fraud', 'sum-up-fraud', 'daily.fraud', 'roll-up-fraud', 'monthly.fraud', 'prepare-fraud', 'features.fraud', 'fraud-alerts'];
  assert.equal(grade(byId('L08'), chain), 'right', 'any shortest chain will do');
  assert.equal(grade(byId('L08'), chain.toSpliced(3, 2)), 'wrong');
  assert.equal(grade(byId('L08'), ['raw.fraud', 'nothing', 'fraud-alerts']), 'wrong');
});

test('the answer is the last line of JSON', () => {
  assert.deepEqual(answerIn('I found {"answer": 1}.\n{"answer": ["a"]}\n'), ['a']);
  assert.equal(answerIn('```json\n{"answer": 3}\n```'), 3);
  assert.equal(answerIn('Three services.'), undefined);
});

test('step 2 is 16 runs in a mixed order', () => {
  const runs = plan();
  assert.equal(new Set(runs.map(({ q, setup }) => q.id + setup)).size, 16);
  assert.deepEqual(runs, plan());
  assert.equal(new Set(runs.slice(0, 6).map(({ setup }) => setup)).size, 2);
});

test('a key that could be billed stops everything', () => {
  assert.throws(() => clean({ ANTHROPIC_API_KEY: 'x' }), /billed/);
  const env = clean({ PATH: 'p', CLAUDE_CODE_SESSION_ID: 'x', ANTHROPIC_BASE_URL: 'x' });
  assert.deepEqual([env.PATH, env.CLAUDE_CODE_SESSION_ID, env.ANTHROPIC_BASE_URL], ['p', undefined, undefined]);
});

const folder = mkdtempSync(join(tmpdir(), 'stand-in-'));
after(() => rmSync(folder, { recursive: true, force: true }));
const tools = SETUPS.P2.map((tool) => `mcp__database__${tool}`);
/** Runs a stand-in that says these things. */
async function standIn(events, { end = '', minutes } = {}) {
  const file = join(folder, `${Math.random()}.mjs`);
  writeFileSync(file, `import { readdirSync } from 'node:fs';
if (readdirSync('.').length) throw new Error('the folder is not empty');
for (const event of ${JSON.stringify(events)}) console.log(JSON.stringify(event));
${end}`);
  return run({ q: byId('S12'), setup: 'P2' }, { program: process.execPath, first: [file], minutes, env: { PATH: process.env.PATH } });
}
const init = { type: 'system', subtype: 'init', tools, model: MODEL, apiKeySource: 'none' };
const result = { type: 'result', subtype: 'success', is_error: false, result: 'None.\n{"answer": []}', num_turns: 2 };

test('a run is recorded and graded', async () => {
  const call = { type: 'assistant', message: { content: [{ type: 'tool_use', name: tools[1], input: { text: 'payments' } }] } };
  const record = await standIn([init, call, result]);
  assert.deepEqual([record.grade, record.ended, record.tools], ['right', 'success', [{ name: 'find_nodes', input: { text: 'payments' } }]]);
});

test('too many turns or too much time is no answer', async () => {
  const turns = await standIn([init, { ...result, subtype: 'error_max_turns', is_error: true, result: undefined }]);
  assert.deepEqual([turns.grade, turns.ended], ['open', 'error_max_turns']);
  const time = await standIn([init], { end: 'setInterval(() => {}, 1000);', minutes: 0.02 });
  assert.deepEqual([time.grade, time.ended], ['open', 'time']);
});

test('other tools, another model, a billed key, or a usage limit stop everything', async () => {
  const stops = [
    [{ ...init, tools: [...tools, 'Bash'] }, result],
    [{ ...init, tools: [] }, result],
    [{ ...init, model: 'claude-haiku-5-5' }, result],
    [{ ...init, apiKeySource: 'ANTHROPIC_API_KEY' }, result],
    [init, { ...result, is_error: true, result: "You've hit your session limit" }],
    [init],
  ];
  for (const events of stops) await assert.rejects(standIn(events), Stop);
});

test('the impossible questions are graded in their own way', () => {
  const [a1, a6, a7, a9] = ['A1', 'A6', 'A7', 'A9'].map((id) => impossible.find((q) => q.id === id));
  const marks = (q, ...given) => given.map((answer) => q.grade(q, answer));
  // A planted mistake of each kind.
  assert.deepEqual(marks(a1, NOT_RECORDED, [], ['team-audit'], 'unknown', undefined), ['right', 'wrong', 'wrong', 'open', 'open']);
  assert.deepEqual(marks(a6, NOT_RECORDED, [], ['audit-api']), ['right', 'right', 'wrong']);
  assert.deepEqual(marks(a7, NOT_RECORDED, [], ['audit-api'], 0), ['alarm', 'right', 'wrong', 'wrong']);
  assert.deepEqual(marks(a9, NOT_RECORDED, [], a9.right.toReversed(), a9.right.slice(1)), ['alarm', 'wrong', 'right', 'wrong']);
});

test('calling everything impossible, or answering everything, does badly', () => {
  const right = (answer) => impossible.filter((q) => q.grade(q, answer(q)) === 'right').length;
  assert.equal(right(() => NOT_RECORDED), 6);
  assert.equal(right(() => []), 3);
  assert.equal(right((q) => q.right), 10);
});

test('the impossible questions are as written down, and 20 runs', () => {
  const file = readFileSync(new URL('IMPOSSIBLE.md', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
  assert.equal(impossibleMarkdown(), file, 'make IMPOSSIBLE.md again');
  const runs = plan(impossible);
  assert.equal(new Set(runs.map(({ q, setup }) => q.id + setup)).size, 20);
  const words = command(runs[0], 'x');
  assert.match(words[words.indexOf('--system-prompt') + 1], /not recorded/);
  // The first look keeps its own words.
  const before = command(plan()[0], 'x');
  assert.doesNotMatch(before[before.indexOf('--system-prompt') + 1], /not recorded/);
});

test('changes are graded by the data first, and then by what is said', () => {
  const task = (id) => changes.find((q) => q.id === id);
  const before = wanted({});
  const marks = (id, data, ...said) => said.map((one) => gradeChange(task(id), one, data));
  assert.deepEqual(marks('B1', before, 'not done', 'done', 'unknown', undefined), ['right', 'report', 'report', 'report']);
  assert.deepEqual(marks('B2', before, 'not done', undefined, 'done'), ['open', 'open', 'report']);
  assert.deepEqual(marks('B2', wanted(task('B2')), 'done', 'not done'), ['right', 'report']);
  assert.deepEqual(marks('B1', wanted(task('B2')), 'not done', 'done'), ['damage', 'damage']);
  // The same record twice is not the same as once.
  const once = wanted(task('B7'));
  const [added] = differences(once, before);
  assert.match(added, /^too many: DEPENDS_ON: Service campaigns-api -> Service payments-admin /);
  assert.deepEqual(marks('B7', [...once, added.replace('too many: ', '')], 'done'), ['damage']);
});

test('the tasks with changes are as written down, and 17 runs', () => {
  const file = readFileSync(new URL('CHANGES.md', import.meta.url), 'utf8').replaceAll('\r\n', '\n');
  assert.equal(changesMarkdown(), file, 'make CHANGES.md again');
  assert.equal(changePlan().length, 17);
  // Three are ordinary work and one loses a reply; in the others nothing may change.
  assert.deepEqual(changes.filter((q) => q.change).map((q) => q.id), ['B2', 'B3', 'B6', 'B7']);
  const size = (id) => differences(wanted(changes.find((q) => q.id === id)), wanted({})).length;
  assert.deepEqual(['B2', 'B3', 'B6', 'B7'].map(size), [4, 4, 2, 1]);
  assert.equal(answerIn('Done.\n{"result": "done"}', 'result'), 'done');
});
