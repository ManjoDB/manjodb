/** Whether a request that failed has changed the database. */
export type CommitOutcome = 'not_applicable' | 'not_committed' | 'unknown';

/** One place in a query. Lines and columns start at 1. */
export interface Position {
  line: number;
  column: number;
  offset: number;
}

/** The part of a query that is wrong. */
export interface Span {
  start: Position;
  end: Position;
}

/** Everything that is known about a request that failed. */
export interface ManjoErrorDetails {
  reason: string;
  message: string;
  code?: string;
  status?: number;
  commitOutcome?: CommitOutcome;
  requestId?: string;
  spans?: Span[];
  cursor?: string;
  retryAfterMs?: number;
  cause?: unknown;
}

/** A request failed. Programs should look at `reason`, because `message` is for people and can change. */
export class ManjoError extends Error {
  /** The stable name of the error, such as `unique_violation`. A lost connection is `transient`. */
  readonly reason: string;
  /** The stable code of the error, such as `Q5008`. It is empty if the server did not answer. */
  readonly code: string;
  /** The HTTP status, or 0 if the server did not answer. */
  readonly status: number;
  /** `unknown` means: ask with `lookup(requestId)` before you write the same thing again. */
  commitOutcome: CommitOutcome;
  readonly requestId?: string;
  readonly spans: Span[];
  /** Where a query continues that has found nothing so far. */
  readonly cursor?: string;
  readonly retryAfterMs?: number;

  constructor(details: ManjoErrorDetails) {
    super(details.message, { cause: details.cause });
    this.name = new.target.name;
    this.reason = details.reason;
    this.code = details.code ?? '';
    this.status = details.status ?? 0;
    this.commitOutcome = details.commitOutcome ?? 'not_applicable';
    this.requestId = details.requestId;
    this.spans = details.spans ?? [];
    this.cursor = details.cursor;
    this.retryAfterMs = details.retryAfterMs;
  }
}

/** The connection broke before an answer arrived, so nobody knows whether a write has happened. */
export class ConnectionLostError extends ManjoError {
  constructor(requestId: string | undefined, cause: unknown) {
    super({
      reason: 'transient',
      message: 'the connection broke before there was an answer',
      commitOutcome: requestId ? 'unknown' : 'not_applicable',
      requestId,
      cause,
    });
  }
}

/** Something answered, but it was not a ManjoDB server. */
export class NotAManjoServerError extends ManjoError {
  constructor(status: number, requestId: string | undefined) {
    super({
      reason: 'not_a_manjo_server',
      message: `this is not an answer of ManjoDB (status ${status})`,
      commitOutcome: requestId ? 'unknown' : 'not_applicable',
      status,
      requestId,
    });
  }
}

/** The server speaks a version of the protocol that this client does not know. */
export class UnsupportedProtocolError extends ManjoError {
  constructor(protocol: string) {
    super({
      reason: 'unsupported_protocol',
      message: `the server speaks ${protocol}, and this client only speaks v1`,
    });
  }
}

/** A value cannot be sent or read without changing it. */
export class InvalidValueError extends Error {
  override readonly name = 'InvalidValueError';
}

/** The client was created without a token. */
export class MissingTokenError extends Error {
  override readonly name = 'MissingTokenError';

  constructor() {
    super('a token is needed: `manjo token create` makes one');
  }
}

/** `pages` adds `after` itself, so the query must not have one already. */
export class QueryHasCursorError extends Error {
  override readonly name = 'QueryHasCursorError';

  constructor() {
    super('remove `after` from the query: `pages` continues by itself');
  }
}

/** ManjoDB cannot continue a query with `show distinct`. */
export class NoNextPageError extends Error {
  override readonly name = 'NoNextPageError';

  constructor() {
    super('`show distinct` has no second page: use a larger `take`');
  }
}
