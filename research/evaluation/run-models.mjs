// Sends the prompts to models and saves their replies, with up to two rounds of
// feedback for wrong ones. It costs money, so it sends nothing without --yes.
//
//   node research/evaluation/run-models.mjs --set mql --model anthropic:<id> --model openai:<id> --model google:<id>
//
// See llm-evaluation.md. Keys come from the environment and are never written.
// Each reply must come from the model named, so no fallback model is configured.
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { fileURLToPath, pathToFileURL } from 'node:url';

import { scoreResponses, writePrompts } from '../../spec/corpus/tasks/compare/compare.mjs';

const ATTEMPTS = 3;
const MAX_TOKENS = 16000;
/** Gate P2d (RFC-0006) asks for 10 runs of each task. */
export const DEFAULT_RUNS = 10;
const root = fileURLToPath(new URL('../..', import.meta.url));

const feedbackMessage = (feedback) =>
  `Running your answer gave this error:\n\n${feedback}\n\nAnswer again in the same form.`;

async function post(url, headers, body, send) {
  for (let attempt = 0; ; attempt++) {
    const response = await send(url, {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...headers },
      body: JSON.stringify(body),
    });
    if (response.ok) return response.json();
    // Too many requests, or the service is overloaded.
    if (![429, 500, 502, 503, 529].includes(response.status) || attempt === 5) {
      throw new Error(`HTTP ${response.status}: ${await response.text()}`);
    }
    await new Promise((done) => setTimeout(done, 2 ** attempt * 1000));
  }
}

const key = (env, name) => {
  if (!env[name]) throw new Error(`set ${name}`);
  return env[name];
};

export const providers = {
  // The SDK retries rate limits and overloads itself, and finds its own credentials.
  async anthropic(model, messages) {
    const { default: Anthropic } = await import('@anthropic-ai/sdk');
    const client = new Anthropic({ maxRetries: 5 });
    const reply = await client.messages.stream({ model, max_tokens: MAX_TOKENS, messages }).finalMessage();
    return {
      text: reply.content.filter((block) => block.type === 'text').map((block) => block.text).join(''),
      model: reply.model,
      stop: reply.stop_reason,
      usage: { input: reply.usage.input_tokens, output: reply.usage.output_tokens },
    };
  },

  async openai(model, messages, { env = process.env, fetch: send = fetch } = {}) {
    const headers = { authorization: `Bearer ${key(env, 'OPENAI_API_KEY')}` };
    const body = { model, input: messages, max_output_tokens: MAX_TOKENS, store: false };
    const reply = await post('https://api.openai.com/v1/responses', headers, body, send);
    const parts = reply.output.filter((item) => item.type === 'message').flatMap((item) => item.content);
    return {
      text: parts.filter((part) => part.type === 'output_text').map((part) => part.text).join(''),
      model: reply.model,
      stop: reply.incomplete_details?.reason ?? reply.status,
      usage: { input: reply.usage?.input_tokens, output: reply.usage?.output_tokens },
    };
  },

  async google(model, messages, { env = process.env, fetch: send = fetch } = {}) {
    const headers = { 'x-goog-api-key': key(env, 'GEMINI_API_KEY') };
    const contents = messages.map((message) => ({
      role: message.role === 'assistant' ? 'model' : 'user',
      parts: [{ text: message.content }],
    }));
    const url = `https://generativelanguage.googleapis.com/v1beta/models/${encodeURIComponent(model)}:generateContent`;
    const body = { contents, generationConfig: { maxOutputTokens: MAX_TOKENS } };
    const reply = await post(url, headers, body, send);
    const candidate = reply.candidates?.[0];
    return {
      text: (candidate?.content?.parts ?? []).filter((part) => !part.thought).map((part) => part.text ?? '').join(''),
      model: reply.modelVersion,
      stop: candidate?.finishReason ?? reply.promptFeedback?.blockReason ?? 'none',
      usage: { input: reply.usageMetadata?.promptTokenCount, output: reply.usageMetadata?.candidatesTokenCount },
    };
  },
};

/** The prompts under `directory`, as { condition, task, text }. */
function read(directory) {
  return readdirSync(directory, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .flatMap(({ name: condition }) =>
      readdirSync(join(directory, condition))
        .filter((file) => file.endsWith('.md'))
        .sort()
        .map((file) => ({ condition, task: file.slice(0, -3), text: readFileSync(join(directory, condition, file), 'utf8') })),
    );
}

const file = (task, attempt) => (attempt === 1 ? `${task}.txt` : `${task}.${attempt}.txt`);
const folderName = (model) => model.replace(/[^a-z0-9._-]/gi, '_');

export async function run({ models, prompts, out, runs, yes }, { complete, score }) {
  const all = read(prompts);
  const count = all.length * models.length * runs;
  // Four characters to a token is only a rough guide.
  const tokens = Math.round(all.reduce((sum, p) => sum + p.text.length, 0) / 4) * models.length * runs;
  const plan = `${all.length} prompts × ${models.length} models × ${runs} runs = ${count} requests, up to ${count * ATTEMPTS} with feedback; about ${tokens} input tokens before feedback.`;
  if (!yes) return `${plan}\nNothing was sent. Check your vendors' prices, then add --yes.`;

  for (let index = 1; index <= runs; index++) {
    const responses = join(out, `run-${index}`);
    let verdicts = [];
    for (let attempt = 1; attempt <= ATTEMPTS; attempt++) {
      for (const spec of models) {
        const [provider, ...rest] = spec.split(':');
        const model = rest.join(':');
        for (const prompt of all) {
          const directory = join(responses, folderName(spec), prompt.condition);
          const target = join(directory, file(prompt.task, attempt));
          if (existsSync(target)) continue;
          const messages = [{ role: 'user', content: prompt.text }];
          if (attempt > 1) {
            const verdict = verdicts.find((v) => v.model === folderName(spec) && v.condition === prompt.condition);
            const result = verdict?.results[prompt.task];
            if (!result || result.correct || !result.feedback) continue;
            // Replay the conversation as it was saved.
            for (let turn = 1; turn < attempt; turn++) {
              const reply = readFileSync(join(directory, file(prompt.task, turn)), 'utf8');
              messages.push({ role: 'assistant', content: reply });
              if (turn < attempt - 1) {
                const meta = JSON.parse(readFileSync(join(directory, file(prompt.task, turn + 1).replace(/txt$/, 'meta.json')), 'utf8'));
                messages.push({ role: 'user', content: meta.asked });
              }
            }
            messages.push({ role: 'user', content: feedbackMessage(result.feedback) });
          }
          const reply = await complete(provider, model, messages);
          mkdirSync(directory, { recursive: true });
          const meta = {
            requested: spec,
            model: reply.model,
            stop: reply.stop,
            usage: reply.usage,
            date: new Date().toISOString(),
            max_tokens: MAX_TOKENS,
            asked: messages.at(-1).content,
          };
          writeFileSync(target.replace(/txt$/, 'meta.json'), JSON.stringify(meta, null, 2) + '\n');
          // The reply last: a saved reply is what marks the request as done.
          writeFileSync(target, reply.text);
        }
      }
      verdicts = await score(responses);
    }
    writeFileSync(join(responses, 'scores.json'), JSON.stringify(verdicts, null, 2) + '\n');
  }
  return `${plan}\nReplies and scores are in ${out}.`;
}

const mql = (...args) =>
  execFileSync('cargo', ['run', '-q', '-p', 'manjo-ref', '--example', 'eval', '--', ...args], {
    cwd: root,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });

async function main(argv) {
  const options = { models: [], set: 'mql', runs: DEFAULT_RUNS, yes: false, out: join(root, 'target/eval') };
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '--yes') options.yes = true;
    else if (argv[i] === '--model') options.models.push(argv[++i]);
    else if (argv[i] === '--set') options.set = argv[++i];
    else if (argv[i] === '--runs') options.runs = Number(argv[++i]);
    else if (argv[i] === '--out') options.out = argv[++i];
    else throw new Error(`unknown argument ${argv[i]}`);
  }
  const unknown = options.models.find((spec) => !providers[spec.split(':')[0]] || !spec.split(':')[1]);
  if (!options.models.length || unknown || !['mql', 'compare'].includes(options.set) || !(options.runs >= 1)) {
    throw new Error('usage: run-models.mjs --set mql|compare --model anthropic|openai|google:<id> [--runs 10] [--out dir] [--yes]');
  }
  const out = resolve(options.out, options.set);
  const prompts = join(out, 'prompts');
  if (options.set === 'mql') mql('prompts', prompts);
  else await writePrompts(prompts);
  const score = options.set === 'mql' ? async (responses) => JSON.parse(mql('score', responses)) : scoreResponses;
  const complete = (provider, model, messages) => providers[provider](model, messages);
  console.log(await run({ ...options, prompts, out: join(out, 'responses') }, { complete, score }));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  await main(process.argv.slice(2)).catch((error) => {
    console.error(error.message);
    process.exit(1);
  });
}
