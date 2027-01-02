// Runs the agent experiment (research/agent-experiment.md), one run after the other.
//
//   node bench/agents/run.mjs plan           what step 2 would run, without running it
//   node bench/agents/run.mjs step2 --go     THIS CALLS A MODEL and uses the plan's limits
//   node bench/agents/run.mjs again --go     the 8 runs of ManjoDB once more; also calls a model
//   node bench/agents/run.mjs impossible --go   20 runs of agent-experiment-2.md, Part A; also calls a model
//   node bench/agents/run.mjs report [step]
//
// Each run is a new `claude -p` in an empty folder, with the tools of its setup and
// nothing else. Finished runs are kept, so that a second start goes on where the
// first one stopped. Before the first run: `cargo build --release -p manjo`,
// `node bench/agents/postgres/start.mjs`, and `node bench/agents/hand.mjs`.
import { spawn } from 'node:child_process';
import { existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { pathToFileURL } from 'node:url';

import { generator } from '../datasets/generate.mjs';
import { FOLDER, server } from './client.mjs';
import { impossible } from './impossible.mjs';
import { grade, questions, right } from './questions.mjs';

export const MODEL = 'claude-sonnet-5-6';
const TURNS = 20;
const MINUTES = 5;
export const SETUPS = {
  M: ['describe_schema', 'find_nodes', 'run_read_query', 'reach', 'shortest_path'],
  P2: ['describe_schema', 'find_nodes', 'run_read_query'],
};

const SYSTEM = `You answer questions about the systems of a company. All facts are in a database that you reach with your tools. Use only what the tools return, and do not guess.

End your last message with one line of JSON that holds the answer, and nothing after it:
- {"answer": ["key-one", "key-two"]} for things, by their keys, each once. For a chain, in order.
- {"answer": []} if there is nothing to list, also if the thing that the question is about does not exist.
- {"answer": 12} if the question asks how many.
- {"answer": "unknown"} if you could not find it out.`;

/** The runs of step 2, or of other questions, in a mixed order that is always the same. */
export function plan(list = questions.filter((q) => q.first)) {
  const runs = list.flatMap((q) => Object.keys(SETUPS).map((setup) => ({ q, setup })));
  const random = generator(2);
  for (let i = runs.length - 1; i > 0; i--) {
    const j = Math.floor(random() * (i + 1));
    [runs[i], runs[j]] = [runs[j], runs[i]];
  }
  return runs;
}

/** The steps, by name, each with its runs. */
const STEPS = {
  step2: () => plan(),
  again: () => plan().filter(({ setup }) => setup === 'M'),
  impossible: () => plan(impossible),
};

/** The answer in the last line that is JSON with an `answer`, or `undefined`. */
export function answerIn(text = '') {
  for (const line of text.trim().split('\n').reverse()) {
    try {
      const found = JSON.parse(line.replace(/^[`\s]+|[`\s]+$/g, ''));
      if (found && typeof found === 'object' && 'answer' in found) return found.answer;
    } catch {
      // Not this line.
    }
  }
  return undefined;
}

/** This environment without anything from the session that started the runner. */
export function clean(env) {
  const billed = ['ANTHROPIC_API_KEY', 'ANTHROPIC_AUTH_TOKEN'].find((name) => env[name]);
  if (billed) throw new Error(`${billed} is set, so runs could be billed. Unset it first.`);
  const kept = Object.entries(env).filter(([name]) => !/^(CLAUDE|ANTHROPIC)/.test(name));
  return {
    ...Object.fromEntries(kept),
    CLAUDE_CODE_DISABLE_CLAUDE_MDS: '1',
    CLAUDE_CODE_DISABLE_AUTO_MEMORY: '1',
    // The default shortens long descriptions, and then the setups would not get theirs in full.
    CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH: '20000',
  };
}

export function command({ q, setup }, config) {
  return [
    '-p', q.text, '--model', MODEL, '--system-prompt', q.system ?? SYSTEM,
    '--tools', '', '--mcp-config', config, '--strict-mcp-config', '--allowedTools', 'mcp__database',
    '--setting-sources', '', '--disable-slash-commands', '--no-session-persistence',
    '--max-turns', String(TURNS), '--output-format', 'stream-json', '--verbose',
  ];
}

/** Stops everything: the runs that are left would not be fair, or not be possible. */
export class Stop extends Error {}

/** What the program says first must show the tools of the setup, and no others. */
function inspect(event, setup) {
  const wanted = SETUPS[setup].map((tool) => `mcp__database__${tool}`).sort();
  const got = [...(event.tools ?? [])].sort();
  if (JSON.stringify(got) !== JSON.stringify(wanted)) throw new Stop(`the agent has other tools than its setup: ${got.join(', ') || 'none'}`);
  if (!event.model?.startsWith(MODEL)) throw new Stop(`the model is ${event.model}`);
  if (event.apiKeySource && event.apiKeySource !== 'none') throw new Stop(`the program uses an API key (${event.apiKeySource}), which could be billed`);
}

/** One run. Gives a record, or throws `Stop`. */
export async function run(one, { program = 'claude', first = [], minutes = MINUTES, env = process.env } = {}) {
  const { q, setup } = one;
  const folder = mkdtempSync(join(tmpdir(), 'agent-run-'));
  const config = join(folder, 'tools.json');
  writeFileSync(config, JSON.stringify({ mcpServers: { database: server(setup, q.world) } }));
  // The configuration names paths in this project, so it is not where the agent works.
  const empty = join(folder, 'empty');
  mkdirSync(empty);
  const began = Date.now();
  const child = spawn(program, [...first, ...command(one, config)], { cwd: empty, env: clean(env), stdio: ['ignore', 'pipe', 'pipe'] });
  let errors = '';
  child.stderr.on('data', (data) => (errors += data));
  const closed = new Promise((resolve, reject) => child.on('error', reject).on('close', resolve));
  let late = false;
  const timer = setTimeout(() => ((late = true), child.kill()), minutes * 60_000);
  const events = [];
  try {
    for await (const line of createInterface({ input: child.stdout })) {
      if (!line.trim()) continue;
      const event = JSON.parse(line);
      events.push(event);
      if (event.type === 'system' && event.subtype === 'init') inspect(event, setup);
    }
    await closed;
  } finally {
    clearTimeout(timer);
    child.kill();
    rmSync(folder, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
  }
  const init = events.find((event) => event.subtype === 'init');
  const result = events.findLast((event) => event.type === 'result');
  const said = `${result?.result ?? ''} ${errors}`;
  const ended = late ? 'time' : (result?.subtype ?? 'broken');
  if (!late && (!init || !result || (result.is_error && ended !== 'error_max_turns'))) {
    // A usage limit, no network, no login: this run says nothing about the agent.
    throw new Stop(`${q.id} ${setup} did not finish: ${said.trim().slice(0, 500) || ended}`);
  }
  const answer = ended === 'success' ? answerIn(result.result) : undefined;
  const calls = events.flatMap((event) => (event.type === 'assistant' ? event.message.content : [])).filter((part) => part.type === 'tool_use');
  return {
    question: q.id, setup, grade: (q.grade ?? grade)(q, answer), answer, right: q.right ?? right(q), ended,
    tools: calls.map(({ name, input }) => ({ name: name.replace('mcp__database__', ''), input })),
    turns: result?.num_turns, usage: result?.usage, seconds: (Date.now() - began) / 1000,
    model: init?.model, version: init?.claude_code_version, date: new Date(began).toISOString(), events,
  };
}

const folderOf = (step) => join(FOLDER, 'runs', step);

/** Does what is missing, and keeps each record at once. */
export async function all(step, options = {}) {
  const folder = folderOf(step);
  const fileOf = ({ q, setup }) => join(folder, `${q.id}-${setup}.json`);
  mkdirSync(folder, { recursive: true });
  for (const one of STEPS[step]()) {
    if (existsSync(fileOf(one))) continue;
    const record = await run(one, options);
    writeFileSync(fileOf(one), JSON.stringify(record, null, 1));
    console.log(`${record.question} ${record.setup}: ${record.grade}, ${record.tools.length} calls, ${Math.round(record.seconds)} s`);
  }
}

function report(step) {
  const folder = folderOf(step);
  const records = readdirSync(folder).filter((name) => name.endsWith('.json')).map((name) => JSON.parse(readFileSync(join(folder, name), 'utf8')));
  console.table(records.map(({ question, setup, grade: mark, ended, tools, seconds, usage = {} }) => ({
    question, setup, grade: mark, ended, calls: tools.length, seconds: Math.round(seconds),
    read: (usage.input_tokens ?? 0) + (usage.cache_read_input_tokens ?? 0) + (usage.cache_creation_input_tokens ?? 0), written: usage.output_tokens,
  })));
  for (const setup of Object.keys(SETUPS)) {
    if (!records.some((r) => r.setup === setup)) continue;
    const of = (mark) => records.filter((r) => r.setup === setup && r.grade === mark).length;
    console.log(`${setup}: ${of('right')} right, ${of('wrong')} silently wrong, ${of('alarm')} false alarms, ${of('open')} open`);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [what, go] = process.argv.slice(2);
  if (what === 'plan') {
    STEPS[go ?? 'step2']().forEach(({ q, setup }, i) => console.log(`${String(i + 1).padStart(2)}. ${q.id} ${setup.padEnd(2)} ${q.text}`));
  } else if (what === 'report') {
    report(go ?? 'step2');
  } else if (Object.hasOwn(STEPS, what ?? '') && go === '--go') {
    try {
      await all(what);
      report(what);
    } catch (error) {
      if (!(error instanceof Stop)) throw error;
      console.error(`stopped: ${error.message}\nWhat is finished is kept. Start again to go on.`);
      process.exitCode = 1;
    }
  } else {
    console.error('usage: node bench/agents/run.mjs plan [step] | <step> --go | report [step], with the steps step2, again, and impossible');
    process.exitCode = 2;
  }
}
