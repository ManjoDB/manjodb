/** The client for ManjoDB (RFC-0012). Use it on the server side: a web page must not have a token. */
export { Client, connect, newRequestId, type ConnectOptions } from './client.ts';
export { ManjoError, type CommitOutcome, type Span } from './errors.ts';
export type * from './types.ts';
export { float, Float, type EdgeId, type NodeId, type Parameter, type Parameters, type Value } from './values.ts';
