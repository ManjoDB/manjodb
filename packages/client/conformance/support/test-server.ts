import { type ChildProcess, spawn } from 'node:child_process';
import { once } from 'node:events';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { z } from 'zod';
import { Client } from '../../src/index.ts';
import { programPath } from './program.ts';

/** An answer of the server, without the help of the client. */
const rawAnswerSchema = z.object({
  error: z
    .object({
      code: z.string(),
      name: z.string(),
      category: z.string(),
      retryable: z.string(),
      commit_outcome: z.string(),
      spans: z.array(z.object({ start: z.object({ line: z.int() }) })),
    })
    .optional(),
});

export type RawAnswer = z.output<typeof rawAnswerSchema>;

const runningServers = new Set<ChildProcess>();
process.on('exit', stopRemainingServers);

// A test that failed has not stopped its server.
function stopRemainingServers(): void {
  for (const server of runningServers) {
    server.kill('SIGKILL');
  }
}

/** A real server on a database of its own. */
export class TestServer {
  readonly url: string;
  readonly port: number;
  readonly token: string;
  readonly client: Client;
  private readonly process: ChildProcess;

  private constructor(process: ChildProcess, port: number, token: string) {
    this.process = process;
    this.port = port;
    this.token = token;
    this.url = `http://127.0.0.1:${port}`;
    this.client = new Client({ url: this.url, token });
  }

  /** Starts a server. Without a token, it uses the one that `manjo init` has made. */
  static async start(
    databaseFolder: string,
    token = readAdminToken(databaseFolder),
  ): Promise<TestServer> {
    const server = spawn(programPath, ['serve', '--data-dir', databaseFolder, '--port', '0'], {
      stdio: ['ignore', 'ignore', 'pipe'],
    });
    runningServers.add(server);

    const log = createInterface({ input: server.stderr });
    const firstLine = await new Promise<string>((resolve) => log.once('line', resolve));
    const port = Number(firstLine.split(':').at(-1));
    if (!port) {
      throw new Error(`the server did not start: ${firstLine}`);
    }

    return new TestServer(server, port, token);
  }

  /** Stops the server at once, as a crash does. */
  async kill(): Promise<void> {
    await this.end('SIGKILL');
  }

  /** Asks the server to finish its work and stop. */
  async askToStop(): Promise<void> {
    await this.end('SIGTERM');
  }

  private async end(signal: NodeJS.Signals): Promise<void> {
    if (!runningServers.has(this.process)) {
      return;
    }

    const ended = once(this.process, 'exit');
    this.process.kill(signal);
    await ended;
    runningServers.delete(this.process);
  }

  /** Stops the server at the end of a test, because of `await using`. */
  async [Symbol.asyncDispose](): Promise<void> {
    await this.kill();
  }

  /** Sends a request that the client would not send. */
  async sendRaw(
    path: string,
    body: unknown,
    headers: Record<string, string> = {},
  ): Promise<RawAnswer> {
    const response = await fetch(this.url + path, {
      method: 'POST',
      headers: {
        authorization: `Bearer ${this.token}`,
        'content-type': 'application/json',
        ...headers,
      },
      body: JSON.stringify(body),
    });

    return rawAnswerSchema.parse(await response.json());
  }
}

function readAdminToken(databaseFolder: string): string {
  return readFileSync(join(databaseFolder, 'admin.token'), 'utf8').trim();
}
