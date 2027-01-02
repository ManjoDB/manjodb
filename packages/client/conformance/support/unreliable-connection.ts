import {
  createServer,
  type IncomingMessage,
  request as sendRequest,
  type Server,
  type ServerResponse,
} from 'node:http';
import type { AddressInfo } from 'node:net';
import { Client } from '../../src/index.ts';
import { wait } from './helpers.ts';
import type { TestServer } from './test-server.ts';

/** Everything that can go wrong with a message on its way. */
export const FAULTS = [
  'lose-request',
  'lose-answer',
  'cut-answer',
  'send-twice',
  'arrive-after-giving-up',
  'be-slow',
] as const;

export type Fault = (typeof FAULTS)[number];

const SHARE_OF_FAULTS = 0.6;
const LONGEST_DELAY_MS = 200;

interface Answer {
  status: number;
  body: Buffer;
}

/** A program between client and server, which spoils more than half of all messages. */
export class UnreliableConnection {
  readonly client: Client;
  readonly faultCounts = new Map<Fault, number>();
  private readonly target: TestServer;
  private readonly proxy: Server;
  private messagesOnTheirWay = 0;

  private constructor(target: TestServer, proxy: Server) {
    this.target = target;
    this.proxy = proxy;
    const { port } = proxy.address() as AddressInfo;
    this.client = new Client({ url: `http://127.0.0.1:${port}`, token: target.token });
    proxy.on('request', (request, response) => this.receive(request, response));
  }

  /** Opens an unreliable connection to a server. */
  static async open(target: TestServer): Promise<UnreliableConnection> {
    const proxy = createServer();
    await new Promise<void>((resolve) => proxy.listen(0, '127.0.0.1', resolve));

    return new UnreliableConnection(target, proxy);
  }

  /** Waits for the last copies, which can arrive long after the client has gone on. */
  async waitUntilQuiet(): Promise<void> {
    while (this.messagesOnTheirWay > 0) {
      await wait(20);
    }
  }

  /** Closes the connection at the end of a test, because of `using`. */
  [Symbol.dispose](): void {
    this.proxy.closeAllConnections();
    this.proxy.close();
  }

  private async receive(request: IncomingMessage, response: ServerResponse): Promise<void> {
    this.messagesOnTheirWay++;

    try {
      const body = await readBody(request);
      await this.passOn(request, body, response);
    } catch {
      response.destroy();
    } finally {
      this.messagesOnTheirWay--;
    }
  }

  private async passOn(
    request: IncomingMessage,
    body: Buffer,
    response: ServerResponse,
  ): Promise<void> {
    switch (this.chooseFault()) {
      case 'lose-request':
        response.destroy();
        return;

      case 'lose-answer':
        await this.forward(request, body);
        response.destroy();
        return;

      case 'cut-answer':
        sendHalf(response, await this.forward(request, body));
        return;

      case 'send-twice': {
        const [, secondAnswer] = await Promise.all([
          this.forward(request, body),
          this.forward(request, body),
        ]);
        sendWhole(response, secondAnswer);
        return;
      }

      case 'arrive-after-giving-up':
        response.destroy();
        await wait(Math.random() * LONGEST_DELAY_MS);
        await this.forward(request, body);
        return;

      case 'be-slow':
        await wait(Math.random() * LONGEST_DELAY_MS);
        sendWhole(response, await this.forward(request, body));
        return;

      default:
        sendWhole(response, await this.forward(request, body));
    }
  }

  private chooseFault(): Fault | undefined {
    if (Math.random() > SHARE_OF_FAULTS) {
      return undefined;
    }

    const fault = FAULTS[Math.floor(Math.random() * FAULTS.length)]!;
    this.faultCounts.set(fault, (this.faultCounts.get(fault) ?? 0) + 1);

    return fault;
  }

  private async forward(request: IncomingMessage, body: Buffer): Promise<Answer> {
    const forwarded = sendRequest(this.target.url + request.url, {
      method: request.method,
      headers: { ...request.headers, host: `127.0.0.1:${this.target.port}` },
      agent: false,
    });

    const answer = await new Promise<IncomingMessage>((resolve, reject) => {
      forwarded.on('response', resolve);
      forwarded.on('error', reject);
      forwarded.end(body);
    });

    return { status: answer.statusCode!, body: await readBody(answer) };
  }
}

async function readBody(message: IncomingMessage): Promise<Buffer> {
  const parts: Buffer[] = [];
  for await (const part of message) {
    parts.push(part);
  }

  return Buffer.concat(parts);
}

function sendWhole(response: ServerResponse, answer: Answer): void {
  writeHead(response, answer);
  response.end(answer.body);
}

function sendHalf(response: ServerResponse, answer: Answer): void {
  const half = answer.body.subarray(0, answer.body.length / 2);

  writeHead(response, answer);
  response.write(half, () => response.destroy());
}

function writeHead(response: ServerResponse, answer: Answer): void {
  response.writeHead(answer.status, {
    'content-type': 'application/json',
    'content-length': answer.body.length,
  });
}
