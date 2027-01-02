import { setTimeout as sleep } from 'node:timers/promises';
import { ConnectionLostError, ManjoError } from './errors.ts';
import { readError } from './responses.ts';
import type { RequestOptions } from './requests.ts';

const REASONS_TO_TRY_AGAIN = ['transient', 'overloaded', 'writer_busy'];
const FIRST_PAUSE_MS = 50;
const LONGEST_PAUSE_MS = 2000;
// The server needs a moment to answer that the time is over.
const EXTRA_TIME_FOR_ANSWER_MS = 1000;

/** One request to the server. */
export interface ServerRequest {
  method: 'GET' | 'POST';
  path: string;
  body?: Record<string, unknown>;
  /** Only a write has one. */
  requestId?: string;
}

/** Where the server is, and who asks. */
export interface Connection {
  url: string;
  token: string;
  defaultTimeoutMs: number;
}

/** Until when a request can be tried, and who can stop it. */
interface AttemptLimits {
  deadline: number;
  signal?: AbortSignal;
}

/** How one attempt has ended: with an answer, or with an error. */
interface AttemptResult {
  answer?: unknown;
  error?: ManjoError;
}

/** Sends requests, so that the client does not have to care about broken connections. */
export class RequestSender {
  private readonly connection: Connection;

  constructor(connection: Connection) {
    this.connection = connection;
  }

  /** Sends a request until there is an answer, because the same write never happens twice. */
  async send(request: ServerRequest, options: RequestOptions = {}): Promise<unknown> {
    options.signal?.throwIfAborted();

    const limits = this.createLimits(options);
    let mayAlreadyBeWritten = false;

    for (let failedAttempts = 0; ; failedAttempts++) {
      const { answer, error } = await this.sendOnce(request, limits);
      if (!error) {
        return answer;
      }

      if (isWrite(request) && error instanceof ConnectionLostError) {
        mayAlreadyBeWritten = true;
      }

      // The server speaks only about the last attempt. An earlier one may still have been written.
      if (mayAlreadyBeWritten) {
        error.commitOutcome = 'unknown';
      }

      await pauseOrGiveUp(error, failedAttempts, limits);
    }
  }

  private createLimits(options: RequestOptions): AttemptLimits {
    const timeoutMs = options.timeoutMs ?? this.connection.defaultTimeoutMs;

    return { deadline: performance.now() + timeoutMs, signal: options.signal };
  }

  private async sendOnce(request: ServerRequest, limits: AttemptLimits): Promise<AttemptResult> {
    try {
      const url = this.connection.url + request.path;
      const response = await fetch(url, this.createFetchOptions(request, limits));
      const body: unknown = await response.json();

      return response.ok
        ? { answer: body }
        : { error: readError(response.status, body, request.requestId) };
    } catch (cause) {
      // If the program stopped the request itself, it gets its own reason back.
      limits.signal?.throwIfAborted();
      return { error: new ConnectionLostError(request.requestId, cause) };
    }
  }

  private createFetchOptions(request: ServerRequest, limits: AttemptLimits): RequestInit {
    const timeLeftMs = Math.max(1, Math.round(limits.deadline - performance.now()));
    const signals = [AbortSignal.timeout(timeLeftMs + EXTRA_TIME_FOR_ANSWER_MS)];
    if (limits.signal) {
      signals.push(limits.signal);
    }

    const options: RequestInit = {
      method: request.method,
      headers: {
        authorization: `Bearer ${this.connection.token}`,
        'content-type': 'application/json',
      },
      signal: AbortSignal.any(signals),
      // Another server must never see the token.
      redirect: 'error',
    };

    if (request.body) {
      options.body = JSON.stringify({ ...request.body, timeout_ms: timeLeftMs });
    }

    return options;
  }
}

function isWrite(request: ServerRequest): boolean {
  return request.requestId !== undefined;
}

// Gives up by throwing the error.
async function pauseOrGiveUp(
  error: ManjoError,
  failedAttempts: number,
  limits: AttemptLimits,
): Promise<void> {
  const pauseMs = choosePause(error, failedAttempts);
  const hasTimeLeft = performance.now() + pauseMs < limits.deadline;

  if (!canTryAgain(error) || !hasTimeLeft) {
    throw error;
  }

  await pause(pauseMs, limits.signal);
}

function canTryAgain(error: ManjoError): boolean {
  return REASONS_TO_TRY_AGAIN.includes(error.reason);
}

function choosePause(error: ManjoError, failedAttempts: number): number {
  const growingPause = Math.min(LONGEST_PAUSE_MS, FIRST_PAUSE_MS * 2 ** failedAttempts);
  const wantedPause = Math.max(growingPause, error.retryAfterMs ?? 0);
  // If all clients waited equally long, they would all come back at the same moment.
  const randomPart = 0.5 + Math.random() / 2;

  return wantedPause * randomPart;
}

async function pause(milliseconds: number, signal: AbortSignal | undefined): Promise<void> {
  try {
    await sleep(milliseconds, undefined, { signal });
  } catch (error) {
    signal?.throwIfAborted();
    throw error;
  }
}
