# @manjodb/client

The TypeScript client for a ManjoDB server ([RFC-0012](../../rfcs/0012-server.md)).

**Status:** an experiment, like the rest of ManjoDB. It is not on npm.

```ts
import { connect, ManjoError } from '@manjodb/client';

const database = await connect({ token: process.env.MANJO_TOKEN! });

const services = await database.query(
  'find s: Service\nwhere s.tier = $tier\nshow s.name',
  { tier: 1 },
);
console.log(services.rows); // [{ s_name: 'Billing' }]

const dependents = await database.reach({
  start: { type: 'Service', key: 'key', value: 'billing' },
  steps: [{ direction: 'in', types: ['DEPENDS_ON'] }],
  maxDepth: 32,
  nearest: 20,
});
console.log(dependents.total);

try {
  await database.write(
    'write\n  add s: Service\n  set s.key = $key, s.name = $name\nend',
    { key: 'mail', name: 'Mail' },
  );
} catch (error) {
  if (error instanceof ManjoError && error.reason === 'unique_violation') {
    console.log('this service exists already');
  } else {
    throw error;
  }
}
```

- **Use it on your server.** A web page must not have a token, and ManjoDB refuses requests of web pages.
- **A write happens at most once.** The client gives it an ID. If the connection breaks or the server is busy, it sends the same write again with the same ID, until `timeoutMs` is over. If an error has `commitOutcome: 'unknown'`, `lookup(error.requestId)` says what became of the write.
- **Numbers keep their value.** An Int that is too large for a `number` arrives as a `bigint`. `1` is sent as an Int, and `float(1)` as 1.0.
- **`pages()`** goes through all rows of a query.

## Where to find what

| File | What it does |
| --- | --- |
| [`client.ts`](src/client.ts) | Everything that a program can call |
| [`request-sender.ts`](src/request-sender.ts) | Sends a request, and tries again if that can help |
| [`values.ts`](src/values.ts) | Turns values into the form of the protocol, and back |
| [`request-bodies.ts`](src/request-bodies.ts), [`responses.ts`](src/responses.ts) | The same for whole requests and answers |
| [`errors.ts`](src/errors.ts), [`types.ts`](src/types.ts) | What can go wrong, and what everything looks like |
| [`conformance/`](conformance) | Tests with a real server, also over a connection that loses, repeats, cuts, and delays messages |

Build the server before you run the tests: `cargo build -p manjo`. Run `pnpm format` after a change.
