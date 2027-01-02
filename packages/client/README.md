# @manjodb/client

The TypeScript client for a ManjoDB server ([RFC-0012](../../rfcs/0012-server.md)).

**Status:** an experiment, like the rest of ManjoDB. It is not on npm.

```ts
import { connect, ManjoError } from '@manjodb/client';

const db = await connect({ token: process.env.MANJO_TOKEN! }); // http://127.0.0.1:7421

const { rows } = await db.query<{ s_name: string }>(
  'find s: Service\nwhere s.tier = $tier\nshow s.name', { tier: 1 });

const users = await db.reach({
  start: { type: 'Service', key: 'key', value: 'billing' },
  steps: [{ direction: 'in', types: ['DEPENDS_ON'] }],
  maxDepth: 32, nearest: 20, show: { nodes: { Service: ['name'] } },
});

try {
  await db.write('write\n  add s: Service\n  set s.key = $key, s.name = $name\nend', { key: 'mail', name: 'Mail' });
} catch (error) {
  if (error instanceof ManjoError && error.reason === 'unique_violation') { /* it is there already */ }
  else throw error;
}
```

- **Use it on the server side of an application.** A web page must not have a token, and the server refuses requests of web pages.
- **A write happens at most once.** The client gives it an ID, and sends it again with the same ID if the connection breaks or the server is busy, until `timeoutMs` is over. If an error then has `commitOutcome: 'unknown'`, `lookup(error.requestId)` says what became of it.
- **Numbers keep their value.** An Int that a `number` cannot hold exactly comes as a `bigint`. `float(1)` sends 1.0, and `1` sends an Int. What would lose digits is an error.
- **`pages()`** goes through all rows of a query, also when a limit ends a page early.

`src` has tests against small fake servers. [`conformance`](conformance) runs the cases of [`spec`](../../spec) and the scenarios of plan §14.3 on a real one, also through a program in between that loses, repeats, cuts, and delays messages. Build it first with `cargo build -p manjo`.
