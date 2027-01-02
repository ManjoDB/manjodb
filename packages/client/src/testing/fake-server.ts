import { createServer, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';
import { Client } from '../client.ts';

/** How the fake server reacts to one request. */
export type Reaction = (response: ServerResponse) => void;

export interface ReceivedRequest {
  path: string;
  token?: string;
  body: Record<string, unknown>;
}

/** Answers exactly as a test wants, which a real server would not do. */
export class FakeServer {
  readonly requests: ReceivedRequest[] = [];
  private readonly server: Server;
  private readonly reactions: Reaction[];

  private constructor(reactions: Reaction[]) {
    this.reactions = reactions;
    this.server = createServer((request, response) => this.receive(request, response));
  }

  /** Starts a server with one reaction for each request. The last one is used again and again. */
  static async start(...reactions: Reaction[]): Promise<FakeServer> {
    const fake = new FakeServer(reactions);
    await new Promise<void>((resolve) => fake.server.listen(0, '127.0.0.1', resolve));

    return fake;
  }

  get url(): string {
    const { port } = this.server.address() as AddressInfo;
    return `http://127.0.0.1:${port}`;
  }

  /** Creates a client that talks to this server. */
  createClient(): Client {
    return new Client({ url: this.url, token: 'manjo_test' });
  }

  /** Stops the server at the end of a test, because of `using`. */
  [Symbol.dispose](): void {
    this.server.closeAllConnections();
    this.server.close();
  }

  private async receive(request: IncomingMessage, response: ServerResponse): Promise<void> {
    const text = await readText(request);
    const reaction = this.reactions[this.requests.length] ?? this.reactions.at(-1);

    this.requests.push({
      path: request.url ?? '',
      token: request.headers.authorization,
      body: text === '' ? {} : JSON.parse(text),
    });
    reaction?.(response);
  }
}

async function readText(request: IncomingMessage): Promise<string> {
  let text = '';
  for await (const part of request) {
    text += part;
  }

  return text;
}

/** Answers with JSON. */
export function answerWith(body: unknown, status = 200): Reaction {
  return (response) => {
    response.writeHead(status, { 'content-type': 'application/json' });
    response.end(JSON.stringify(body));
  };
}

/** Answers with an error, in the form of the protocol. */
export function failWith(name: string, details: Record<string, unknown> = {}): Reaction {
  const error = {
    code: 'X0000',
    name,
    message: name,
    commit_outcome: 'not_committed',
    request_id: null,
    spans: [],
    details,
  };

  return answerWith({ error }, 422);
}

/** Breaks the connection without an answer. */
export function breakConnection(): Reaction {
  return (response) => response.destroy();
}

/** Never answers. */
export function staySilent(): Reaction {
  return () => {};
}

/** Answers with one page of a query. */
export function answerWithPage(rows: unknown[], cursor: string | null): Reaction {
  const hasMore = cursor !== null;

  return answerWith({
    rows,
    columns: [],
    page: { has_more: hasMore, cursor, stopped_by: hasMore ? 'take' : null },
    meta: { commit_seq: 1, examined_edges: 0 },
  });
}

/** Answers that a write was done. */
export function answerWithReceipt(): Reaction {
  return answerWith({
    request_id: 'any',
    commit_outcome: 'committed',
    dry_run: false,
    commit_seq: 7,
    counts: {},
    created: [],
    row: null,
  });
}
