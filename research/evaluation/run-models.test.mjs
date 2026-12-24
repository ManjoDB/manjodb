// node --test research/evaluation/
// No model is called: the request and scoring functions are replaced.
import { strict as assert } from 'node:assert';
import { existsSync, mkdirSync, mkdtempSync, readFileSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';

import { scoreResponses, writePrompts } from '../../spec/corpus/tasks/compare/compare.mjs';
import { DEFAULT_RUNS, providers, run } from './run-models.mjs';

const folder = () => mkdtempSync(join(tmpdir(), 'manjo-eval-'));

/** Two tasks under one condition. */
function prompts() {
  const root = folder();
  mkdirSync(join(root, 'colon-zero'));
  writeFileSync(join(root, 'colon-zero', 't01.md'), 'first');
  writeFileSync(join(root, 'colon-zero', 't02.md'), 'second');
  return root;
}

const reply = (text) => ({ text, model: 'fake-1', stop: 'end_turn', usage: { input: 1, output: 1 } });

/** Says t02 is wrong until it has had one piece of feedback. */
const score = async (responses) => {
  const file = (name) => existsSync(join(responses, 'fake_one', 'colon-zero', name));
  const wrong = !file('t02.2.txt');
  return [{ model: 'fake_one', condition: 'colon-zero', results: {
    t01: { correct: true, feedback: null },
    t02: { correct: !wrong, feedback: wrong ? 'MANJO-Q1001: no such name' : null },
  } }];
};

test('the default is the 10 runs that gate P2d asks for', () => assert.equal(DEFAULT_RUNS, 10));

test('without agreement to pay, nothing is sent', async () => {
  let calls = 0;
  const complete = async () => (calls++, reply('x'));
  const out = folder();
  const report = await run({ models: ['fake:one'], prompts: prompts(), out, runs: 3, yes: false }, { complete, score });
  assert.equal(calls, 0);
  assert.match(report, /2 prompts × 1 models × 3 runs = 6 requests, up to 18/);
  assert.match(report, /--yes/);
});

test('a wrong answer gets the validator message back, and replies are kept', async () => {
  const sent = [];
  const complete = async (provider, model, messages) => (sent.push(messages), reply(`answer ${sent.length}`));
  const out = folder();
  const options = { models: ['fake:one'], prompts: prompts(), out, runs: 1, yes: true };
  await run(options, { complete, score });
  const file = (name) => readFileSync(join(out, 'run-1', 'fake_one', 'colon-zero', name), 'utf8');
  assert.equal(file('t01.txt'), 'answer 1');
  assert.equal(file('t02.2.txt'), 'answer 3');
  assert.deepEqual(sent[2].map((m) => m.role), ['user', 'assistant', 'user']);
  assert.match(sent[2][2].content, /MANJO-Q1001/);
  assert.equal(JSON.parse(file('t01.meta.json')).model, 'fake-1');

  // A second start sends nothing that is already saved.
  await run(options, { complete, score });
  assert.equal(sent.length, 3);
});

test('each vendor reply is read from its own shape', async () => {
  const requests = [];
  const answer = (body) => async (url, init) => {
    requests.push({ url: String(url), body: JSON.parse(init.body), headers: init.headers });
    return { ok: true, status: 200, json: async () => body };
  };
  const messages = [
    { role: 'user', content: 'q' },
    { role: 'assistant', content: 'a' },
    { role: 'user', content: 'again' },
  ];
  const env = { OPENAI_API_KEY: 'test-key', GEMINI_API_KEY: 'test-key' };

  const openai = await providers.openai('m', messages, {
    env,
    fetch: answer({
      model: 'm-1',
      status: 'completed',
      output: [{ type: 'reasoning' }, { type: 'message', content: [{ type: 'output_text', text: 'hi' }] }],
      usage: { input_tokens: 3, output_tokens: 4 },
    }),
  });
  assert.deepEqual(openai, { text: 'hi', model: 'm-1', stop: 'completed', usage: { input: 3, output: 4 } });
  assert.equal(requests[0].body.store, false);

  const google = await providers.google('g', messages, {
    env,
    fetch: answer({
      modelVersion: 'g-1',
      candidates: [{ finishReason: 'STOP', content: { parts: [{ text: 'thought', thought: true }, { text: 'yo' }] } }],
      usageMetadata: { promptTokenCount: 5, candidatesTokenCount: 6 },
    }),
  });
  assert.deepEqual(google, { text: 'yo', model: 'g-1', stop: 'STOP', usage: { input: 5, output: 6 } });
  assert.deepEqual(requests[1].body.contents.map((c) => c.role), ['user', 'model', 'user']);
  assert.ok(!requests[1].url.includes('test-key'), 'the key is a header, not part of the address');

  await assert.rejects(providers.openai('m', messages, { env: {}, fetch: answer({}) }), /OPENAI_API_KEY/);
});

test('SQL prompts and scores cover the same tasks', async () => {
  const out = folder();
  await writePrompts(out);
  const prompt = readFileSync(join(out, 'sql', 't10a.md'), 'utf8');
  assert.match(prompt, /create table users/);
  assert.match(prompt, /record that Dana knows/);
  assert.ok(!prompt.includes("values ('Dana')"), 'the answer is not shown');
  // Task 8 shows a query to change.
  assert.match(readFileSync(join(out, 'cypher', 't08.md'), 'utf8'), /id: \$id/);

  const responses = folder();
  const answers = join(responses, 'a-model', 'sql');
  mkdirSync(answers, { recursive: true });
  writeFileSync(join(answers, 't02.txt'), '```sql\nselect id, name from users where agee > :min_age;\n```');
  writeFileSync(join(answers, 't02.2.txt'), 'select id, name from users where age > :min_age');
  writeFileSync(join(answers, 't01.txt'), '[["2", 25]]');
  writeFileSync(join(answers, 't11.txt'), 'update users set age = 31 where id = :id');
  const [report] = await scoreResponses(responses);
  assert.equal(report.results.t01.correct, true);
  assert.equal(report.results.t02.correct_first, false);
  assert.equal(report.results.t02.correct, true);
  assert.equal(report.results.t11.correct, false, 'it sets the age whatever it was');
  writeFileSync(join(answers, 't03.txt'), 'select id from nowhere');
  const [again] = await scoreResponses(responses);
  assert.match(again.results.t03.feedback, /no such table/);
});
