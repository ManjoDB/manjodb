/** Whether a request that failed has changed anything. */
export type CommitOutcome = 'not_applicable' | 'not_committed' | 'unknown';

/** Where in a document something is wrong. Lines and columns begin with 1. */
export interface Span {
  readonly start: { readonly line: number; readonly column: number; readonly offset: number };
  readonly end: { readonly line: number; readonly column: number; readonly offset: number };
}

/** What the server said, or why it could not be asked. Act on `reason`; `message` is for people. */
export class ManjoError extends Error {
  override readonly name = 'ManjoError';
  /** The stable name, such as `unique_violation`. `transient` is a connection that broke. */
  readonly reason: string;
  /** The stable code, such as `Q5001`. Empty for `transient`. */
  readonly code: string;
  /**
   * `unknown` after a write means that nobody here knows whether it happened. Ask with
   * `lookup(requestId)`, and do not write again with another ID before that.
   */
  readonly commitOutcome: CommitOutcome;
  /** The ID of the write. */
  readonly requestId: string | undefined;
  /** The HTTP status, or 0 if there was no answer. */
  readonly status: number;
  readonly spans: readonly Span[];
  /** Where a read goes on that found nothing so far. `pages` does that by itself. */
  readonly cursor: string | undefined;
  /** When the server wants to be asked again, in milliseconds. */
  readonly retryAfterMs: number | undefined;

  constructor(message: string, more: Partial<Omit<ManjoError, 'name' | 'message' | 'stack'>> & { reason: string; cause?: unknown }) {
    super(message, more.cause === undefined ? undefined : { cause: more.cause });
    this.reason = more.reason;
    this.code = more.code ?? '';
    this.commitOutcome = more.commitOutcome ?? 'not_applicable';
    this.requestId = more.requestId;
    this.status = more.status ?? 0;
    this.spans = more.spans ?? [];
    this.cursor = more.cursor;
    this.retryAfterMs = more.retryAfterMs;
  }
}

/** The body of RFC-0005 §4. */
interface ErrorBody {
  error?: {
    code?: string; name?: string; message?: string; commit_outcome?: CommitOutcome;
    request_id?: string | null; spans?: Span[]; details?: { cursor?: string; retry_after_ms?: number };
  };
}

export function errorOf(status: number, body: unknown, requestId: string | undefined): ManjoError {
  const error = (body as ErrorBody | null)?.error;
  if (!error?.name) {
    return new ManjoError(`this is no answer of ManjoDB (status ${status})`, {
      reason: 'invalid_answer', status, requestId, commitOutcome: requestId ? 'unknown' : 'not_applicable',
    });
  }
  return new ManjoError(error.message ?? error.name, {
    reason: error.name, code: error.code, status, commitOutcome: error.commit_outcome,
    requestId: error.request_id ?? requestId, spans: error.spans,
    cursor: error.details?.cursor, retryAfterMs: error.details?.retry_after_ms,
  });
}
