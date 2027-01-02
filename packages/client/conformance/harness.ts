// A real server on a database of its own, and a program in between that misbehaves.
import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { createServer, request as send, type IncomingMessage, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { fileURLToPath } from 'node:url';
import { Client, float, type Parameter, type Parameters } from '../src/index.ts';

export const root = fileURLToPath(new URL('../../../', import.meta.url));
export const spec = (file: string): string => readFileSync(join(root, 'spec', file), 'utf8');
const built = join(root, 'target/debug', process.platform === 'win32' ? 'manjo.exe' : 'manjo');
if (!existsSync(built)) throw new Error('build the program first: cargo build -p manjo');

const folder = mkdtempSync(join(tmpdir(), 'manjo-client-'));
const running = new Set<ChildProcess>();
// Also after a test that failed, which has stopped nothing.
process.on('exit', () => {
  for (const child of running) child.kill('SIGKILL');
  try {
    rmSync(folder, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 });
  } catch {
    // Windows holds on to a program for a moment after its end. It is a folder for such things.
  }
});
// A copy, because Windows cannot replace a program that runs, and others may build meanwhile.
const program = join(folder, process.platform === 'win32' ? 'manjo.exe' : 'manjo');
cpSync(built, program);

export const manjo = (...args: string[]): string => execFileSync(program, args, { cwd: folder, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
let places = 0;
/** A new folder name. Nothing is there yet. */
export const place = (): string => join(folder, `place-${++places}`);

export interface Server {
  readonly folder: string;
  readonly port: number;
  readonly token: string;
  readonly client: Client;
  /** Ends it as a crash does, or on Linux with a signal that it can answer. */
  stop(signal?: NodeJS.Signals): Promise<void>;
  [Symbol.asyncDispose](): Promise<void>;
}

/** Serves a database, which is made from a schema if it is not there. Without a token it uses that of `admin`. */
export async function serve(at = place(), schema?: string, login?: string): Promise<Server> {
  if (!existsSync(at)) {
    manjo('init', '--data-dir', at);
    if (schema) manjo('schema', 'push', join(root, 'spec', schema), '--data-dir', at);
  }
  const child: ChildProcess = spawn(program, ['serve', '--data-dir', at, '--port', '0'], { stdio: ['ignore', 'ignore', 'pipe'] });
  running.add(child);
  const ended = new Promise<void>((done) => child.once('exit', () => (running.delete(child), done())));
  const lines = createInterface({ input: child.stderr! });
  const first = await new Promise<string>((line) => lines.once('line', line));
  const port = Number(first.split(':').pop());
  if (!port) throw new Error(`the server did not start: ${first}`);
  lines.on('line', () => {});
  const token = login ?? readFileSync(join(at, 'admin.token'), 'utf8').trim();
  const stop = async (signal: NodeJS.Signals = 'SIGKILL') => {
    child.kill(signal);
    await ended;
  };
  return { folder: at, port, token, client: new Client({ url: `http://127.0.0.1:${port}`, token }), stop, [Symbol.asyncDispose]: () => stop() };
}

type Line = { node?: string; edge?: string; type: string; from: string; to: string; properties?: Record<string, unknown> };

/** A value of the protocol as a program would give it. It throws if no program can. */
export function parameter(json: unknown): Parameter {
  if (typeof json === 'object' && json !== null) {
    const { $int, $float, ...rest } = json as { $int?: string; $float?: string };
    if (typeof $int === 'string' && /^-?\d+$/.test($int)) return BigInt($int);
    if (typeof $float === 'string' && Object.keys(rest).length === 0) return float(Number($float));
  }
  if (typeof json === 'string' || typeof json === 'boolean' || Number.isSafeInteger(json)) return json as Parameter;
  throw new TypeError('no such value');
}
export const parameters = (json: Record<string, unknown> = {}): Parameters => {
  if (Array.isArray(json)) throw new TypeError('no such parameters');
  return Object.fromEntries(Object.entries(json).map(([name, value]) => [name, parameter(value)]));
};

/** A database with the objects of a folder in `spec`, under the IDs that they have there. */
export async function fixture(name: string): Promise<string> {
  const at = place();
  await using server = await serve(at, `${name}/schema.json`);
  const { client } = server;
  const [counters, ...lines] = spec(`${name}/data.jsonl`).trim().split('\n').map((line) => JSON.parse(line) as Line);
  const next = counters as unknown as { next_edge_id: number };
  const set = (alias: string, properties: Record<string, unknown> = {}) => {
    const names = Object.keys(properties);
    const text = names.length ? `\n  set ${names.map((name, n) => `${alias}.\`${name}\` = $p${n}`).join(', ')}` : '';
    return { text, params: Object.fromEntries(names.map((name, n) => [`p${n}`, parameter(properties[name])])) };
  };
  let edges = 0;
  for (const line of lines) {
    const { text, params } = set('x', line.properties);
    if (line.node) {
      const made = await client.write(`write\n  add x: ${line.type}${text}\nend`, params);
      if (made.created[0]!.id !== line.node) throw new Error(`the node ${line.node} became ${made.created[0]!.id}`);
      continue;
    }
    const ends = lines.filter(({ node }) => node);
    const type = (id: string) => ends.find(({ node }) => node === id)!.type;
    const bind = `write\n  node a: ${type(line.from)} by _id = $from\n  node b: ${type(line.to)} by _id = $to\n  connect a through x: ${line.type} to b${text}`;
    // The fixture leaves out some IDs. They are used up by edges that go again.
    for (;;) {
      const made = await client.write(`${bind}\nend`, { ...params, from: line.from, to: line.to });
      edges = Number(made.created[0]!.id);
      if (edges === Number(line.edge)) break;
      if (edges > Number(line.edge)) throw new Error(`the edge ${line.edge} became ${edges}`);
      await client.write(`write\n  edge x: ${line.type} by _id = $id\n  remove edge x\nend`, { id: String(edges) });
    }
  }
  if (edges + 1 !== Math.max(next.next_edge_id, 1)) throw new Error(`the next edge of ${name} is ${edges + 1}`);
  return at;
}

/** A copy of a database that nobody serves. */
export function copy(at: string): string {
  const to = place();
  cpSync(at, to, { recursive: true });
  return to;
}

/** A request as it is, without the client. */
export async function raw(server: Server, path: string, body?: unknown, headers: Record<string, string> = {}): Promise<{ status: number; json: any }> { // eslint-disable-line @typescript-eslint/no-explicit-any
  const response = await fetch(`http://127.0.0.1:${server.port}${path}`, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { authorization: `Bearer ${server.token}`, ...(body !== undefined && { 'content-type': 'application/json' }), ...headers },
    ...(body !== undefined && { body: typeof body === 'string' ? body : JSON.stringify(body) }),
  });
  return { status: response.status, json: await response.json() };
}

/**
 * What can happen to a message on its way.
 * `lose`: it does not arrive. `lose-answer`: it does, and the answer does not.
 * `cut`: half of the answer arrives. `twice`: it arrives two times.
 * `late`: the client hears that the connection broke, and then it arrives after all.
 * `slow`: it takes a while.
 */
export const FAULTS = ['lose', 'lose-answer', 'cut', 'twice', 'late', 'slow'] as const;
export type Fault = (typeof FAULTS)[number] | 'none';

/** A program between client and server. `choose` says what happens to the next message. */
export async function between(server: Server, choose: (path: string) => Fault) {
  const waiting = new Set<Promise<unknown>>();
  const forward = (request: IncomingMessage, body: Buffer) => {
    const done = new Promise<{ status: number; body: Buffer }>((answered, failed) => {
      const headers = { ...request.headers, host: `127.0.0.1:${server.port}` };
      const sent = send({ host: '127.0.0.1', port: server.port, method: request.method, path: request.url, headers, agent: false }, (answer) => {
        const parts: Buffer[] = [];
        answer.on('data', (part: Buffer) => parts.push(part)).on('end', () => answered({ status: answer.statusCode!, body: Buffer.concat(parts) })).on('error', failed);
      });
      sent.on('error', failed).end(body);
    });
    waiting.add(done);
    void done.catch(() => {}).finally(() => waiting.delete(done));
    return done;
  };
  const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));
  const handle = async (request: IncomingMessage, response: ServerResponse) => {
    const parts: Buffer[] = [];
    for await (const part of request) parts.push(part as Buffer);
    const body = Buffer.concat(parts);
    const fault = choose(request.url!);
    if (fault === 'lose') return response.destroy();
    if (fault === 'late') {
      response.destroy();
      const later = wait(30 + Math.random() * 200);
      waiting.add(later);
      await later;
      // It counts as waiting before the other does not any more.
      const sent = forward(request, body);
      waiting.delete(later);
      return sent;
    }
    if (fault === 'slow') await wait(50 + Math.random() * 100);
    const first = forward(request, body);
    const answer = fault === 'twice' ? (await Promise.all([first, forward(request, body)]))[1] : await first;
    if (fault === 'lose-answer') return response.destroy();
    response.writeHead(answer.status, { 'content-type': 'application/json', 'content-length': answer.body.length });
    if (fault !== 'cut') return response.end(answer.body);
    response.write(answer.body.subarray(0, answer.body.length / 2), () => response.destroy());
  };
  const proxy = createServer((request, response) => void handle(request, response).catch(() => response.destroy()));
  await new Promise<void>((ready) => proxy.listen(0, '127.0.0.1', ready));
  const url = `http://127.0.0.1:${(proxy.address() as AddressInfo).port}`;
  return {
    client: new Client({ url, token: server.token }),
    /** Until nothing is on its way any more. */
    async quiet() {
      while (waiting.size > 0) await Promise.allSettled(waiting);
    },
    [Symbol.dispose]: () => (proxy.closeAllConnections(), proxy.close()),
  };
}
