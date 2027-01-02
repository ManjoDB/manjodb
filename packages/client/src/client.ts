import {
  ManjoError,
  MissingTokenError,
  NoNextPageError,
  UnsupportedProtocolError,
} from './errors.ts';
import { createNextPageQuery, CURSOR_PARAMETER } from './next-page.ts';
import { createReachBody, createShortestPathBody } from './request-bodies.ts';
import { createRequestId } from './request-id.ts';
import { RequestSender } from './request-sender.ts';
import * as responses from './responses.ts';
import type {
  Capabilities,
  DatabaseSchema,
  FindNodesRequest,
  FindNodesResult,
  LookupOptions,
  Page,
  ReachRequest,
  ReachResult,
  ReadOptions,
  Receipt,
  RequestOptions,
  ShortestPathRequest,
  ShortestPathResult,
  WriteOptions,
  WriteStatus,
} from './types.ts';
import { encodeParameters, type Parameters } from './values.ts';

const DEFAULT_URL = 'http://127.0.0.1:7421';
const DEFAULT_TIMEOUT_MS = 10_000;
const SUPPORTED_PROTOCOL = 'v1';

export interface ClientOptions {
  url?: string;
  /** Keep it on your server: a web page must never have it. */
  token: string;
  /** For requests that do not have a `timeoutMs` of their own. */
  timeoutMs?: number;
}

/** What `pages` knows after one request: a page, or only where to continue. */
interface PageAttempt {
  page?: Page;
  cursor: string | null;
}

/** Connects to a server, and checks that this client can talk to it. */
export async function connect(options: ClientOptions): Promise<Client> {
  const client = new Client(options);
  const { protocol } = await client.capabilities();

  if (protocol !== SUPPORTED_PROTOCOL) {
    throw new UnsupportedProtocolError(protocol);
  }

  return client;
}

function removeTrailingSlash(url: string): string {
  return url.endsWith('/') ? url.slice(0, -1) : url;
}

/** Talks to one ManjoDB server. It keeps nothing open, so there is nothing to close. */
export class Client {
  private readonly sender: RequestSender;

  constructor(options: ClientOptions) {
    const token = options.token?.trim();
    if (!token) {
      throw new MissingTokenError();
    }

    this.sender = new RequestSender({
      url: removeTrailingSlash(options.url ?? DEFAULT_URL),
      token,
      defaultTimeoutMs: options.timeoutMs ?? DEFAULT_TIMEOUT_MS,
    });
  }

  /** Reads the first page of a query. Put values into the parameters, never into the query text. */
  async query(
    query: string,
    parameters: Parameters = {},
    options: ReadOptions = {},
  ): Promise<Page> {
    const body = {
      mql: query,
      params: encodeParameters(parameters),
      max_examined_edges: options.maxExaminedEdges,
    };
    const answer = await this.sender.send(
      {
        method: 'POST',
        path: '/v1/query',
        body,
      },
      options,
    );

    return responses.readPage(answer);
  }

  /** Reads all pages of a query. A later page can already show what was written in the meantime. */
  async *pages(
    query: string,
    parameters: Parameters = {},
    options: ReadOptions = {},
  ): AsyncGenerator<Page> {
    const nextPageQuery = createNextPageQuery(query);
    let attempt = await this.tryToReadPage(query, parameters, options);

    while (true) {
      if (attempt.page) {
        yield attempt.page;
      }

      if (attempt.page && !attempt.page.hasMore) {
        return;
      }

      if (attempt.cursor === null) {
        throw new NoNextPageError();
      }

      const nextParameters = {
        ...parameters,
        [CURSOR_PARAMETER]: attempt.cursor,
      };
      attempt = await this.tryToReadPage(nextPageQuery, nextParameters, options);
    }
  }

  // If the server reaches a limit before it finds a row, its error says where to continue.
  private async tryToReadPage(
    query: string,
    parameters: Parameters,
    options: ReadOptions,
  ): Promise<PageAttempt> {
    try {
      const page = await this.query(query, parameters, options);
      return { page, cursor: page.cursor };
    } catch (error) {
      if (error instanceof ManjoError && error.cursor !== undefined) {
        return { cursor: error.cursor };
      }

      throw error;
    }
  }

  /** Changes the database, and never does it twice, even if the connection breaks. */
  async write(
    query: string,
    parameters: Parameters = {},
    options: WriteOptions = {},
  ): Promise<Receipt> {
    if (options.dryRun) {
      return this.tryOutWrite(query, parameters, options);
    }

    const requestId = options.requestId ?? createRequestId();
    const body = {
      mql: query,
      params: encodeParameters(parameters),
      request_id: requestId,
    };
    const answer = await this.sender.send(
      {
        method: 'POST',
        path: '/v1/write',
        body,
        requestId,
      },
      options,
    );

    return responses.readReceipt(answer);
  }

  private async tryOutWrite(
    query: string,
    parameters: Parameters,
    options: RequestOptions,
  ): Promise<Receipt> {
    const body = {
      mql: query,
      params: encodeParameters(parameters),
      dry_run: true,
    };
    const answer = await this.sender.send(
      {
        method: 'POST',
        path: '/v1/write',
        body,
      },
      options,
    );

    return responses.readReceipt(answer);
  }

  /** Finds out what became of a write, for example after its answer was lost. */
  async lookup(requestId: string, options: LookupOptions = {}): Promise<WriteStatus> {
    const waitMs = options.waitMs ?? 0;
    const path = `/v1/writes/${encodeURIComponent(requestId)}?wait_ms=${waitMs}`;
    const answer = await this.sender.send({ method: 'GET', path }, options);

    return responses.readWriteStatus(answer);
  }

  /** Finds every node that can be reached from a start, nearest first. */
  async reach(request: ReachRequest, options: ReadOptions = {}): Promise<ReachResult> {
    const body = {
      ...createReachBody(request),
      max_examined_edges: options.maxExaminedEdges,
    };
    const answer = await this.sender.send(
      {
        method: 'POST',
        path: '/v1/paths/reach',
        body,
      },
      options,
    );

    return responses.readReachResult(answer);
  }

  /** Finds one shortest path between two nodes. If there is none, that is not an error. */
  async shortestPath(
    request: ShortestPathRequest,
    options: ReadOptions = {},
  ): Promise<ShortestPathResult> {
    const body = {
      ...createShortestPathBody(request),
      max_examined_edges: options.maxExaminedEdges,
    };
    const answer = await this.sender.send(
      {
        method: 'POST',
        path: '/v1/paths/shortest',
        body,
      },
      options,
    );

    return responses.readShortestPathResult(answer);
  }

  /** Finds nodes by a part of their name, for example for a search box. */
  async findNodes(
    request: FindNodesRequest,
    options: RequestOptions = {},
  ): Promise<FindNodesResult> {
    const answer = await this.sender.send(
      {
        method: 'POST',
        path: '/v1/nodes/find',
        body: { ...request },
      },
      options,
    );

    return responses.readFindNodesResult(answer);
  }

  /** Reads the schema of the database. */
  async schema(options: RequestOptions = {}): Promise<DatabaseSchema> {
    const answer = await this.sender.send({ method: 'GET', path: '/v1/schema' }, options);

    return responses.readSchema(answer);
  }

  /** Checks a query without running it, and describes its parameters and columns. */
  async validate(query: string, options: RequestOptions = {}): Promise<unknown> {
    const answer = await this.sender.send(
      {
        method: 'POST',
        path: '/v1/validate',
        body: { mql: query },
      },
      options,
    );

    return (answer as { signature: unknown }).signature;
  }

  /** Shows how a query would run. This is for people, so its form can change. */
  async explain(query: string, options: RequestOptions = {}): Promise<unknown> {
    return this.sender.send(
      {
        method: 'POST',
        path: '/v1/explain',
        body: { mql: query },
      },
      options,
    );
  }

  /** Asks what the server can do, so that a program does not have to guess from its version. */
  async capabilities(options: RequestOptions = {}): Promise<Capabilities> {
    const answer = await this.sender.send(
      {
        method: 'GET',
        path: '/v1/capabilities',
      },
      options,
    );

    return responses.readCapabilities(answer);
  }
}
