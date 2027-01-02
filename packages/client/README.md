# @manjodb/client

The TypeScript client for a ManjoDB server ([RFC-0012](../../rfcs/0012-server.md)).

**Status:** an experiment, like the rest of ManjoDB. It is not on npm.

```ts
import { connect, ManjoError, mql } from '@manjodb/client';

const database = await connect({ token: 'manjo_...' });

const tier = 1;
const services = await database.query(mql`
  find s: Service
  where s.tier = ${tier}
  show s.name
`);
console.log(services.rows); // [{ s_name: 'Billing' }]

const dependents = await database.reach({
  start: { type: 'Service', key: 'key', value: 'billing' },
  steps: [{ direction: 'in', types: ['DEPENDS_ON'] }],
  maxDepth: 32,
  nearest: 20,
});
console.log(dependents.total);

const service = { key: 'mail', name: 'Mail' };
try {
  await database.write(mql`
    write
      add s: Service
      set s.key = ${service.key}, s.name = ${service.name}
    end
  `);
} catch (error) {
  if (error instanceof ManjoError && error.reason === 'unique_violation') {
    console.log('this service exists already');
  } else {
    throw error;
  }
}
```

- **Values go into `${...}`.** They are sent apart from the query, so a value can never change what the query does. Names of types and properties, and the number after `take`, are part of the query and cannot be a `${...}`. A query from a file works too, as `{ text, parameters }`.
- **Use it on your server.** A web page must not have a token, and ManjoDB refuses requests of web pages.
- **A write happens at most once.** The client gives it an ID. If the connection breaks or the server is busy, it sends the same write again with the same ID, until `timeoutMs` is over. If an error has `commitOutcome: 'unknown'`, `lookup(error.requestId)` says what became of the write. A busy server can answer `unknown` to that too. Then ask again, or give it time with `waitMs`.
- **Numbers keep their value.** An Int that is too large for a `number` arrives as a `bigint`. `1` is sent as an Int, and `float(1)` as 1.0.
- **`pages()`** goes through all rows of a query.

## Where to find what

| File | What it does |
| --- | --- |
| [`client.ts`](src/client.ts) | Everything that a program can call |
| [`mql.ts`](src/mql.ts) | Turns a query with `${...}` into text and parameters |
| [`request-sender.ts`](src/request-sender.ts) | Sends a request, and tries again if that can help |
| [`values.ts`](src/values.ts) | Turns values into the form of the protocol, and back |
| [`requests.ts`](src/requests.ts), [`request-bodies.ts`](src/request-bodies.ts) | What a program can ask for, and how it is sent |
| [`responses.ts`](src/responses.ts) | What the server answers. Zod checks each answer and gives it its type |
| [`errors.ts`](src/errors.ts) | What can go wrong |
| [`conformance/`](conformance) | Tests with a real server, also over a connection that loses, repeats, cuts, and delays messages |

Build the server before you run the tests: `cargo build -p manjo`. Run `pnpm format` after a change.
