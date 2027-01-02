// A small MCP client over standard input and output, and how each setup starts.
import { execFileSync, spawn } from 'node:child_process';
import { existsSync, mkdirSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';

import { guide } from './guides.mjs';
import { write } from './world.mjs';

const root = fileURLToPath(new URL('../..', import.meta.url));
/** Where the databases and guides are kept. */
export const FOLDER = join(root, 'target', 'agents');
const exe = process.platform === 'win32' ? '.exe' : '';
export const manjo = join(root, 'target', 'release', `manjo${exe}`);
/** Applies one write under a request ID: an example of `manjo-engine`. */
export const changer = join(root, 'target', 'release', 'examples', `change${exe}`);

/** Makes the ManjoDB databases and the guides again. Build `manjo` in release mode first. */
export function prepare() {
  if (!existsSync(manjo)) throw new Error('first run `cargo build --release -p manjo`');
  for (const world of ['services', 'lineage']) {
    const folder = join(FOLDER, world);
    rmSync(folder, { recursive: true, force: true });
    mkdirSync(folder, { recursive: true });
    write(world, folder);
    execFileSync(manjo, ['load', folder, '--data-dir', join(folder, 'database')]);
    writeFileSync(join(folder, 'guide.md'), guide(world, 'manjodb'));
  }
}

/** The program and arguments of the tool server of a setup, perhaps on another database. */
export const server = (setup, world, database) =>
  setup === 'M'
    ? { command: manjo, args: ['mcp', '--data-dir', database ?? join(FOLDER, world, 'database'), '--guide', join(FOLDER, world, 'guide.md')] }
    : { command: process.execPath, args: [join(root, 'bench', 'agents', 'postgres', 'server.mjs'), world, ...(database ? [database] : [])] };

/** Connects to a setup. `call` gives what a tool returns, and throws its error. */
export async function connect(setup, world, { command, args } = server(setup, world)) {
  const child = spawn(command, args, { stdio: ['pipe', 'pipe', 'inherit'] });
  const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]();
  let last = 0;
  const send = (message) => child.stdin.write(JSON.stringify({ jsonrpc: '2.0', ...message }) + '\n');
  const ask = async (method, params) => {
    send({ id: ++last, method, params });
    const { value, done } = await lines.next();
    if (done) throw new Error('the server stopped');
    const { result, error } = JSON.parse(value);
    if (error) throw new Error(error.message);
    return result;
  };
  await ask('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'hand', version: '1' } });
  send({ method: 'notifications/initialized' });
  return {
    tools: async () => (await ask('tools/list', {})).tools,
    async call(name, given = {}) {
      const result = await ask('tools/call', { name, arguments: given });
      const body = JSON.parse(result.content[0].text);
      if (result.isError) throw Object.assign(new Error(body.error.message), body.error);
      return body;
    },
    close: () => (child.stdin.end(), new Promise((resolve) => child.once('exit', resolve))),
  };
}
