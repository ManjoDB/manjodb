import assert from 'node:assert/strict';
import { test } from 'node:test';
import { createRequestId } from './request-id.ts';

const UUID_VERSION_7 = /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

test('a request ID is a UUID of version 7', () => {
  assert.match(createRequestId(), UUID_VERSION_7);
});

test('a request ID starts with the time', () => {
  const createdAtMs = 1_798_761_600_000;

  const requestId = createRequestId(createdAtMs);

  const timestamp = requestId.replaceAll('-', '').slice(0, 12);
  assert.equal(Number.parseInt(timestamp, 16), createdAtMs);
});

test('two request IDs are never the same', () => {
  const requestIds = Array.from({ length: 1000 }, () => createRequestId());

  assert.equal(new Set(requestIds).size, 1000);
});
