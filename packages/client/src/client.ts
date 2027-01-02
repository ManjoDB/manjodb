import {
  ManjoError,
  MissingTokenError,
  NoNextPageError,
  UnsupportedProtocolError,
} from './errors.ts';
import type { MqlQuery } from './mql.ts';
import { createNextPageText, CURSOR_PARAMETER } from './next-page.ts';
import {
  createQueryBody,
  createReachBody,
  createShortestPathBody,
  createSyncBody,
} from './request-bodies.ts';
import { createRequestId } from './request-id.ts';
import { RequestSender } from './request-sender.ts';
import type {
  FindNodesRequest,
  LookupOptions,
  ReachRequest,
  ReadOptions,
  RequestOptions,
  ShortestPathRequest,
  SyncRequest,
  WriteOptions,
} from './requests.ts';
import {
  type Capabilities,
  capabilitiesSchema,
  countSchema,
  type DatabaseSchema,
  databaseSchemaSchema,
  type FindNodesResult,
  findNodesResultSchema,
  type Page,
  pageSchema,
  type ReachResult,
  reachResultSchema,
  type Receipt,
  receiptSchema,
  type ShortestPathResult,
  shortestPathResultSchema,
  validationSchema,
  type WriteStatus,
  writeStatusSchema,
} from './responses.ts';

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

  /** Reads the first page of a query. */
  async query(query: MqlQuery, options: ReadOptions = {}): Promise<Page> {
    const body = { ...createQueryBody(query), max_examined_edges: options.maxExaminedEdges };
    const answer = await this.sender.send({ method: 'POST', path: '/v1/query', body }, options);

    return pageSchema.parse(answer);
  }

  /** Reads all pages of a query. A later page can already show what was written in the meantime. */
  async *pages(query: MqlQuery, options: ReadOptions = {}): AsyncGenerator<Page> {
    const nextPageText = createNextPageText(query.text);
    let attempt = await this.tryToReadPage(query, options);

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

      const parameters = { ...query.parameters, [CURSOR_PARAMETER]: attempt.cursor };
      attempt = await this.tryToReadPage({ text: nextPageText, parameters }, options);
    }
  }

  // If the server reaches a limit before it finds a row, its error says where to continue.
  private async tryToReadPage(query: MqlQuery, options: ReadOptions): Promise<PageAttempt> {
    try {
      const page = await this.query(query, options);
      return { page, cursor: page.cursor };
    } catch (error) {
      if (error instanceof ManjoError && error.cursor !== undefined) {
        return { cursor: error.cursor };
      }

      throw error;
    }
  }

  /** Counts the rows that all pages of a query have together. */
  async count(query: MqlQuery, options: ReadOptions = {}): Promise<number> {
    const body = { ...createQueryBody(query), max_examined_edges: options.maxExaminedEdges };
    const answer = await this.sender.send({ method: 'POST', path: '/v1/count', body }, options);

    return countSchema.parse(answer).count;
  }

  /** Changes the database, and never does it twice, even if the connection breaks. */
  async write(query: MqlQuery, options: WriteOptions = {}): Promise<Receipt> {
    return this.sendWrite('/v1/write', createQueryBody(query), options);
  }

  /** Makes the database equal to lists, completely or not at all. */
  async sync(request: SyncRequest, options: WriteOptions = {}): Promise<Receipt> {
    return this.sendWrite('/v1/sync', createSyncBody(request), options);
  }

  private async sendWrite(
    path: string,
    change: Record<string, unknown>,
    options: WriteOptions,
  ): Promise<Receipt> {
    // A dry run writes nothing, so it needs no ID.
    const requestId = options.dryRun ? undefined : (options.requestId ?? createRequestId());
    const body = { ...change, request_id: requestId, dry_run: options.dryRun };
    const answer = await this.sender.send({ method: 'POST', path, body, requestId }, options);

    return receiptSchema.parse(answer);
  }

  /** Finds out what became of a write, for example after its answer was lost. */
  async lookup(requestId: string, options: LookupOptions = {}): Promise<WriteStatus> {
    const waitMs = options.waitMs ?? 0;
    const path = `/v1/writes/${encodeURIComponent(requestId)}?wait_ms=${waitMs}`;
    const answer = await this.sender.send({ method: 'GET', path }, options);

    return writeStatusSchema.parse(answer);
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

    return reachResultSchema.parse(answer);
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

    return shortestPathResultSchema.parse(answer);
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

    return findNodesResultSchema.parse(answer);
  }

  /** Reads the schema of the database. */
  async schema(options: RequestOptions = {}): Promise<DatabaseSchema> {
    const answer = await this.sender.send({ method: 'GET', path: '/v1/schema' }, options);

    return databaseSchemaSchema.parse(answer);
  }

  /** Checks a query without running it, and describes its parameters and columns. */
  async validate(query: MqlQuery, options: RequestOptions = {}): Promise<unknown> {
    const answer = await this.sender.send(
      {
        method: 'POST',
        path: '/v1/validate',
        body: { mql: query.text },
      },
      options,
    );

    return validationSchema.parse(answer).signature;
  }

  /** Shows how a query would run. This is for people, so its form can change. */
  async explain(query: MqlQuery, options: RequestOptions = {}): Promise<unknown> {
    return this.sender.send(
      {
        method: 'POST',
        path: '/v1/explain',
        body: { mql: query.text },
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

    return capabilitiesSchema.parse(answer);
  }
}
