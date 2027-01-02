# @manjodb/schema

Describes the data of a ManjoDB database in TypeScript. The same description gives you the document that ManjoDB reads, a check for what comes back, and the types.

**Status:** an experiment, like the rest of ManjoDB. It is not on npm.

```ts
import { z } from 'zod';
import { choice, defineSchema, int, node, optional, relationship, string } from '@manjodb/schema';

export const Service = node('Service', {
  key: string({ unique: true }),
  name: string(),
  level: choice(['low', 'high']),
  tier: optional(int()),
});

export const DependsOn = relationship(
  'DEPENDS_ON',
  { from: Service, to: Service },
  { since: optional(int()) },
);

export default defineSchema({ nodes: [Service], relationships: [DependsOn] });

export type ServiceRow = z.output<typeof Service.rowSchema>;
// { key: string; name: string; level: 'low' | 'high'; tier: number | null }
```

Write the document, and give it to ManjoDB:

```
node packages/schema/src/write-document.ts my-schema.ts my-schema.json
manjo schema push my-schema.json --data-dir my-database
```

Use it with the client:

```ts
const found = await database.findNodes({
  text: 'billing',
  show: { [Service.name]: Service.propertyNames },
});
const services = found.candidates.map((one) => Service.rowSchema.parse(one.properties));
services[0].level; // 'low' | 'high'
```

## Good to know

- **A property is a Zod schema.** That is why `rowSchema` can check a row, and why TypeScript knows its type without anybody claiming it.
- **A property is required** unless you say `optional(...)`. One that is missing is `null`.
- **`int()` gives a `number`,** and refuses one that JavaScript cannot hold exactly. `largeInt()` always gives a `bigint`.
- **`choice([...])` is checked by your program only.** ManjoDB stores any text there.
- **Types for the columns of an `mql` query are not here.** A query can show any mix of properties under any name.

## Where to find what

| File | What it does |
| --- | --- |
| [`properties.ts`](src/properties.ts) | `string()`, `int()`, and the others |
| [`definitions.ts`](src/definitions.ts) | `node()` and `relationship()` |
| [`schema-document.ts`](src/schema-document.ts) | `defineSchema()`, which finds mistakes and makes the document |
| [`write-document.ts`](src/write-document.ts) | Writes the document to a file |
