import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { decode, encode, float } from './values.ts';

test('a value is sent without a loss', () => {
  const sent: [unknown, unknown][] = [
    ['a', 'a'], [true, true], [0, 0], [-0, 0], [Number.MAX_SAFE_INTEGER, Number.MAX_SAFE_INTEGER],
    [2n ** 63n - 1n, { $int: '9223372036854775807' }], [-(2n ** 63n), { $int: '-9223372036854775808' }], [5n, { $int: '5' }],
    [1.5, { $float: '1.5' }], [float(1), { $float: '1.0' }], [float(1e21), { $float: '1e+21' }], [5e-324, { $float: '5e-324' }],
  ];
  for (const [value, json] of sent) assert.deepEqual(encode(value), json);
  for (const wrong of [2 ** 53, -(2 ** 60), 1e21, NaN, Infinity, 2n ** 63n, null, undefined, [], {}, new Date()]) {
    assert.throws(() => encode(wrong), Error, String(wrong));
  }
});

test('a value is received without a loss', () => {
  const received: [unknown, unknown][] = [
    [null, null], ['1', '1'], [5, 5], [{ $int: '9007199254740991' }, 9007199254740991],
    [{ $int: '9007199254740993' }, 9007199254740993n], [{ $int: '-9223372036854775808' }, -(2n ** 63n)],
    [{ $float: '1.0' }, 1], [{ $float: '1e+21' }, 1e21],
  ];
  for (const [json, value] of received) assert.deepEqual(decode(json), value);
  for (const wrong of [1.5, 2 ** 53, [], {}, { $int: 5 }, { $int: '5', $float: '5.0' }, { $date: 'x' }, { $float: 'NaN' }, undefined]) {
    assert.throws(() => decode(wrong), Error, JSON.stringify(wrong));
  }
});

test('the value forms that all clients share', () => {
  const file = new URL('../../../spec/conformance/values.json', import.meta.url);
  const { accept, reject } = JSON.parse(readFileSync(file, 'utf8')) as Record<'accept' | 'reject', { json: string; kind?: string; value?: string }[]>;
  for (const { json, kind, value } of accept) {
    const got = decode(JSON.parse(json));
    assert.equal(kind === 'float' ? got : String(got), kind === 'float' ? Number(value) : value, json);
  }
  // `null` is a property that is missing. And JavaScript reads 1.0 and 1e3 as whole numbers.
  for (const { json } of reject.filter(({ json }) => !['null', '1.0', '1e3'].includes(json))) {
    let parsed: unknown;
    try {
      parsed = JSON.parse(json);
    } catch {
      continue;
    }
    assert.throws(() => decode(parsed), Error, json);
  }
});
