import { errorOf, ManjoError } from './errors.ts';
import type {
  Capabilities, Column, FindRequest, Found, Lookup, Objects, Page, Place, Reached, ReachRequest, ReadOptions,
  Receipt, RequestOptions, Row, ShortestPath, ShortestPathRequest, WriteOptions,
} from './types.ts';
import { decode, encode, type Parameters } from './values.ts';

export interface ConnectOptions {
  /** Where the server is. `http://127.0.0.1:7421` if left out. */
  readonly url?: string;
  /** `manjo token create` makes one. Keep it on the server side of an application. */
  readonly token: string;
  /** How long a request may take, if it does not say. 10 seconds if left out. */
  readonly timeoutMs?: number;
  /** Another `fetch`, for tests. */
  readonly fetch?: typeof fetch;
}

type Body = Record<string, unknown>;
/** A request with its place, and the ID if it writes. */
interface Call { method: 'GET' | 'POST'; path: string; body?: Body; requestId?: string }

/** What the client knows itself how to put right: it waits a little, and sends the same again. */
const AGAIN = new Set(['transient', 'overloaded', 'writer_busy']);
/** The most that one wait between two attempts can take. */
const LONGEST_WAIT = 2000;
/** The server needs a moment to say that the time is over. */
const GRACE = 1000;
const CURSOR = 'manjo_cursor';

/** A UUID of version 7. It begins with the time, by which the server forgets old ones. */
export function newRequestId(now: number = Date.now()): string {
  const bytes = crypto.getRandomValues(new Uint8Array(16));
  for (let n = 0; n < 6; n++) bytes[n] = Math.floor(now / 2 ** (40 - 8 * n)) % 256;
  bytes[6] = 0x70 | (bytes[6]! & 0x0f);
  bytes[8] = 0x80 | (bytes[8]! & 0x3f);
  const hex = Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
  return `${hex.slice(0, 8)}-${hex.slice(8, 12)}-${hex.slice(12, 16)}-${hex.slice(16, 20)}-${hex.slice(20)}`;
}

/** The document that asks for the next page. Only `take` can begin a line like that. */
export function after(mql: string): string {
  const lines = mql.split('\n');
  const at = lines.findLastIndex((line) => /^\s*take\b/.test(line));
  if (at < 0) return `${mql.trimEnd()}\ntake 100 after $${CURSOR}`;
  if (/^\s*take\s+\d+\s+after\b/.test(lines[at]!)) throw new TypeError('leave out `after`: `pages` goes on by itself');
  lines[at] = lines[at]!.replace(/^\s*take\s+\d+/, `$& after $${CURSOR}`);
  return lines.join('\n');
}

const sleep = (ms: number, signal: AbortSignal | undefined) =>
  new Promise<void>((done, stopped) => {
    const stop = () => (clearTimeout(timer), stopped(signal!.reason));
    const timer = setTimeout(() => (signal?.removeEventListener('abort', stop), done()), ms);
    signal?.addEventListener('abort', stop, { once: true });
  });

const values = (given: Readonly<Record<string, unknown>> = {}) =>
  Object.fromEntries(Object.entries(given).map(([name, value]) => {
    try {
      return [name, encode(value)];
    } catch (error) {
      throw new TypeError(`the parameter \`${name}\`: ${(error as Error).message}`, { cause: error });
    }
  }));

const row = (json: unknown): Row =>
  Object.fromEntries(Object.entries(json as object).map(([name, value]) => [name, decode(value)]));

const objects = (json: Objects): Objects => {
  const shown = (all: Objects['nodes']) =>
    Object.fromEntries(Object.entries(all).map(([id, { type, properties }]) => [id, { type, properties: row(properties) }]));
  return { nodes: shown(json.nodes), edges: shown(json.edges) };
};

const place = (at: Place) => ('value' in Object(at) ? { ...at, value: encode((at as { value: unknown }).value) } : at);
/** Without what was left out. The server refuses a field that says nothing. */
const given = (body: Body): Body => Object.fromEntries(Object.entries(body).filter(([, value]) => value !== undefined));

/** A server, and the login with which it is asked. Nothing stays open, so there is nothing to close. */
export class Client {
  readonly #url: string;
  readonly #token: string;
  readonly #timeoutMs: number;
  readonly #fetch: typeof fetch;

  constructor({ url = 'http://127.0.0.1:7421', token, timeoutMs = 10_000, fetch: own = globalThis.fetch }: ConnectOptions) {
    if (typeof token !== 'string' || token.trim() === '') throw new TypeError('a token is needed');
    this.#url = url.replace(/\/+$/, '');
    this.#token = token.trim();
    this.#timeoutMs = timeoutMs;
    this.#fetch = own;
  }

  /** One attempt. `left` is the time that it has. */
  async #once({ method, path, body, requestId }: Call, left: number, signal: AbortSignal | undefined): Promise<unknown> {
    const late = AbortSignal.timeout(Math.ceil(Math.max(0, left)) + GRACE);
    let response: Response;
    let answer: unknown;
    try {
      response = await this.#fetch(`${this.#url}${path}`, {
        method,
        headers: { authorization: `Bearer ${this.#token}`, ...(body && { 'content-type': 'application/json' }) },
        ...(body && { body: JSON.stringify({ ...body, timeout_ms: Math.max(1, Math.round(left)) }) }),
        signal: signal ? AbortSignal.any([signal, late]) : late,
        // A token must not go to another place than the one it is for.
        redirect: 'error',
      });
      answer = await response.json();
    } catch (error) {
      if (signal?.aborted) throw signal.reason;
      throw new ManjoError('the connection broke before there was an answer', {
        reason: 'transient', cause: error, requestId, commitOutcome: requestId ? 'unknown' : 'not_applicable',
      });
    }
    if (response.ok) return answer;
    throw errorOf(response.status, answer, requestId);
  }

  /** Attempts until there is an answer that waiting would not change. */
  async #ask(call: Call, { timeoutMs = this.#timeoutMs, signal }: RequestOptions = {}): Promise<unknown> {
    signal?.throwIfAborted();
    const until = performance.now() + timeoutMs;
    // An answer is about its own attempt. Once an earlier one may have written, or may still
    // be on its way, a refusal does not say that nothing was or will be written.
    let unsure = false;
    for (let attempt = 0; ; attempt++) {
      try {
        return await this.#once(call, until - performance.now(), signal);
      } catch (error) {
        if (!(error instanceof ManjoError)) throw error;
        unsure ||= error.reason === 'transient' && call.requestId !== undefined;
        // Everybody waits for another time, or all would come back together.
        const wait = Math.max(error.retryAfterMs ?? 0, Math.min(LONGEST_WAIT, 50 * 2 ** attempt)) * (0.5 + Math.random() / 2);
        if (AGAIN.has(error.reason) && performance.now() + wait < until) {
          await sleep(wait, signal);
          continue;
        }
        if (unsure && error.commitOutcome !== 'unknown') {
          throw new ManjoError(error.message, { ...error, reason: error.reason, commitOutcome: 'unknown', cause: error });
        }
        throw error;
      }
    }
  }

  /** Runs a read, and gives its first page. Values belong into `params`, never into the text. */
  async query<R = Row>(mql: string, params: Parameters = {}, { maxExaminedEdges, ...options }: ReadOptions = {}): Promise<Page<R>> {
    const body = given({ mql, params: values(params), max_examined_edges: maxExaminedEdges });
    const json = (await this.#ask({ method: 'POST', path: '/v1/query', body }, options)) as {
      rows: unknown[]; columns: { name: string; kind: Column['kind']; may_be_missing: boolean }[];
      page: { has_more: boolean; cursor: string | null; stopped_by: Page['stoppedBy'] }; meta: Record<string, unknown>;
    };
    return {
      rows: json.rows.map(row) as R[],
      columns: json.columns.map(({ name, kind, may_be_missing }) => ({ name, kind, mayBeMissing: may_be_missing })),
      hasMore: json.page.has_more,
      stoppedBy: json.page.stopped_by,
      cursor: json.page.cursor,
      commitSeq: decode(json.meta.commit_seq),
      examinedEdges: decode(json.meta.examined_edges),
    };
  }

  /**
   * All pages, one after the other. Each has the time and the limits of the options for
   * itself. They do not see one state: what is written meanwhile may be in later ones.
   */
  async *pages<R = Row>(mql: string, params: Parameters = {}, options: ReadOptions = {}): AsyncGenerator<Page<R>, void, undefined> {
    const next = after(mql);
    for (let cursor: string | null = null; ; ) {
      try {
        const page: Page<R> = cursor === null
          ? await this.query<R>(mql, params, options)
          : await this.query<R>(next, { ...params, [CURSOR]: cursor }, options);
        yield page;
        if (!page.hasMore) return;
        if (page.cursor === null) throw new TypeError('`show distinct` has no second page. Use a larger `take`');
        cursor = page.cursor;
      } catch (error) {
        // It found nothing so far, which is no reason to stop.
        if (!(error instanceof ManjoError) || error.cursor === undefined) throw error;
        cursor = error.cursor;
      }
    }
  }

  /**
   * Runs a write, at most once. If the connection breaks, it is sent again with the same ID.
   * An error with `commitOutcome: 'unknown'` has the ID to ask about.
   */
  async write<R = Row>(mql: string, params: Parameters = {}, { requestId, dryRun = false, ...options }: WriteOptions = {}): Promise<Receipt<R>> {
    const id = dryRun ? undefined : (requestId ?? newRequestId());
    const body = given({ mql, params: values(params), request_id: id, dry_run: dryRun || undefined });
    return receipt(await this.#ask({ method: 'POST', path: '/v1/write', body, requestId: id }, options));
  }

  /** What became of a write. After `not_committed` it can never happen any more. */
  async lookup(requestId: string, { waitMs = 0, ...options }: RequestOptions & { readonly waitMs?: number } = {}): Promise<Lookup> {
    const path = `/v1/writes/${encodeURIComponent(requestId)}?wait_ms=${Math.round(waitMs)}`;
    const json = (await this.#ask({ method: 'GET', path }, options)) as { state: Lookup['state']; receipt: unknown };
    return { state: json.state, receipt: json.receipt === null ? null : receipt(json.receipt) };
  }

  /** Everything that can be reached from a node, nearest first. */
  async reach(request: ReachRequest, { maxExaminedEdges, ...options }: ReadOptions = {}): Promise<Reached> {
    const { includeStart, maxNodes, ...path } = request;
    const body = given({ ...pathBody(path), include_start: includeStart, max_nodes: maxNodes, max_examined_edges: maxExaminedEdges });
    const json = (await this.#ask({ method: 'POST', path: '/v1/paths/reach', body }, options)) as Reached & { total_by_depth?: number[] };
    return { results: json.results, complete: json.complete, total: json.total, totalByDepth: json.total_by_depth, objects: objects(json.objects) };
  }

  /** One shortest path between two nodes. That there is none is no error. */
  async shortestPath(request: ShortestPathRequest, { maxExaminedEdges, ...options }: ReadOptions = {}): Promise<ShortestPath> {
    const { target, minDepth, ...path } = request;
    const body = given({ ...pathBody(path), target: place(target), min_depth: minDepth, max_examined_edges: maxExaminedEdges });
    const json = (await this.#ask({ method: 'POST', path: '/v1/paths/shortest', body }, options)) as ShortestPath;
    return { path: json.path, position: json.position, complete: json.complete, objects: objects(json.objects) };
  }

  /** Nodes by a part of a name or a word of a description, best first. */
  async findNodes(request: FindRequest, options: RequestOptions = {}): Promise<Found> {
    const body = given({ ...request });
    const json = (await this.#ask({ method: 'POST', path: '/v1/nodes/find', body }, options)) as Found & { has_more: boolean };
    const candidates = json.candidates.map((one) => ({ ...one, keys: row(one.keys) }));
    return { candidates, total: json.total, hasMore: json.has_more };
  }

  /** The schema document of the database, and its epoch. */
  async schema(options: RequestOptions = {}): Promise<{ epoch: number; schema: unknown }> {
    const json = (await this.#ask({ method: 'GET', path: '/v1/schema' }, options)) as { catalog_epoch: number; schema: unknown };
    return { epoch: json.catalog_epoch, schema: json.schema };
  }

  /** Checks a document against the schema, and gives its parameters and columns. */
  async validate(mql: string, options: RequestOptions = {}): Promise<unknown> {
    return ((await this.#ask({ method: 'POST', path: '/v1/validate', body: { mql } }, options)) as { signature: unknown }).signature;
  }

  /** How a document would run, for people. Its fields can change. */
  explain(mql: string, options: RequestOptions = {}): Promise<unknown> {
    return this.#ask({ method: 'POST', path: '/v1/explain', body: { mql } }, options);
  }

  /** What the server can do. Ask for this, and do not guess from its version. */
  async capabilities(options: RequestOptions = {}): Promise<Capabilities> {
    const json = (await this.#ask({ method: 'GET', path: '/v1/capabilities' }, options)) as Capabilities & { server_version: string };
    return { serverVersion: json.server_version, protocol: json.protocol, capabilities: json.capabilities, limits: json.limits };
  }
}

/** A field that the client does not know goes along, so that the server can name the mistake. */
function pathBody({ start, endsAt, maxDepth, params, ...rest }: Omit<ShortestPathRequest, 'target'>): Body {
  return { ...rest, start: place(start), ends_at: endsAt, max_depth: maxDepth, params: params && values(params) };
}

function receipt<R>(json: unknown): Receipt<R> {
  const from = json as {
    request_id?: string; commit_outcome: Receipt['commitOutcome']; dry_run: boolean; commit_seq?: unknown;
    counts: Receipt['counts']; created: Receipt['created']; row: unknown;
  };
  return {
    requestId: from.request_id, commitOutcome: from.commit_outcome, dryRun: from.dry_run,
    commitSeq: from.commit_seq === undefined ? null : decode(from.commit_seq),
    counts: { nodes: from.counts.nodes ?? {}, edges: from.counts.edges ?? {} },
    created: from.created, row: from.row === null ? null : (row(from.row) as R),
  };
}

/** Connects, and makes sure that there is a ManjoDB server that this client can talk to. */
export async function connect(options: ConnectOptions): Promise<Client> {
  const client = new Client(options);
  const { protocol } = await client.capabilities();
  if (protocol !== 'v1') throw new ManjoError(`the server speaks ${protocol}, and this client only v1`, { reason: 'unsupported_profile' });
  return client;
}
