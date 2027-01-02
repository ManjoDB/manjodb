import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { z } from 'zod';
import { InvalidValueError } from './errors.ts';
import { encodeValue, float, valueSchema } from './values.ts';

const SHARED_EXAMPLES = new URL('../../../spec/conformance/values.json', import.meta.url);
// `null` is a missing property, and JavaScript reads the other two as whole numbers.
const ACCEPTED_BY_JAVASCRIPT = ['null', '1.0', '1e3'];

const sharedExamplesSchema = z.object({
  accept: z.array(z.object({ json: z.string(), kind: z.string(), value: z.string() })),
  reject: z.array(z.object({ json: z.string() })),
});

const sharedExamples = sharedExamplesSchema.parse(
  JSON.parse(readFileSync(SHARED_EXAMPLES, 'utf8')),
);

test('a value is sent without losing anything', () => {
  const examples = [
    { value: 'a', sent: 'a' },
    { value: true, sent: true },
    { value: 5, sent: 5 },
    { value: 5n, sent: { $int: '5' } },
    { value: 2n ** 63n - 1n, sent: { $int: '9223372036854775807' } },
    { value: 1.5, sent: { $float: '1.5' } },
    { value: float(1), sent: { $float: '1.0' } },
    { value: float(1e21), sent: { $float: '1e+21' } },
  ];

  for (const { value, sent } of examples) {
    assert.deepEqual(encodeValue(value), sent);
  }
});

test('a value that would be changed is not sent', () => {
  for (const value of [2 ** 53, 1e21, NaN, Infinity, 2n ** 63n, null, undefined, [], {}]) {
    assert.throws(() => encodeValue(value), InvalidValueError, String(value));
  }
});

test('a large Int arrives as a bigint', () => {
  assert.equal(valueSchema.parse({ $int: '9007199254740991' }), 9007199254740991);
  assert.equal(valueSchema.parse({ $int: '9007199254740993' }), 9007199254740993n);
});

test('a value of an unknown form is refused', () => {
  for (const value of [1.5, [], { $date: '2027-01-02' }, { $float: '' }, undefined]) {
    assert.throws(() => valueSchema.parse(value), z.ZodError, JSON.stringify(value));
  }
});

test('the examples that all clients share are accepted', () => {
  for (const { json, kind, value } of sharedExamples.accept) {
    const decoded = valueSchema.parse(JSON.parse(json));

    if (kind === 'float') {
      assert.equal(decoded, Number(value), json);
    } else {
      assert.equal(String(decoded), value, json);
    }
  }
});

test('the wrong examples that all clients share are refused', () => {
  for (const { json } of sharedExamples.reject) {
    if (ACCEPTED_BY_JAVASCRIPT.includes(json)) {
      continue;
    }

    assert.throws(() => valueSchema.parse(JSON.parse(json)), Error, json);
  }
});
