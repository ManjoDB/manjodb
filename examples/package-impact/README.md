# What breaks?

A small web application on ManjoDB: search for a package that this project uses, and see everything that can break if it has a problem, and why. The data is real. It comes from `Cargo.lock` and `pnpm-lock.yaml` of this repository.

## Start it

```
cargo build --release -p manjo
pnpm --filter example-package-impact start
```

Then open <http://localhost:7422>. The database is in `target/package-impact`.

## Where to find what

| File | What it does |
| --- | --- |
| [`start.ts`](src/start.ts) | Starts ManjoDB and the web page |
| [`cargo-lock.ts`](src/cargo-lock.ts), [`pnpm-lock.ts`](src/pnpm-lock.ts) | Read the lists of packages |
| [`package-store.ts`](src/package-store.ts) | What the application needs from a database |
| [`manjo-store.ts`](src/manjo-store.ts) | How ManjoDB does that |
| [`web-server.ts`](src/web-server.ts), [`pages.ts`](src/pages.ts) | The web page |

## The same on PostgreSQL

[`postgres-store.ts`](src/postgres-store.ts) does the same with PostgreSQL. [`compare.ts`](src/compare.ts) asks both the same questions, and says at its start how to run it. The result is in [a report](../../research/m5-part-a.md).

## What got in the way

Written down while building, on 2027-01-02, for the report of the [M5 plan](../../rfcs/m5-implementation-plan.md) §5.

1. **A large import is many writes.** One query takes at most 256 parameters, so 570 packages and 1,287 dependencies need about 20 writes. They are not one change: a visitor can see a half-finished import, and an import that stops in the middle stays like that until the next one. It also needs a class of its own, [`write-batch.ts`](src/write-batch.ts).
2. **`findNodes` cannot show other properties.** The search needs one more query for each result, up to 30.
3. **`reach` cannot filter its results.** "Only the packages of this project" means asking for all of them and filtering in the program.
4. **MQL cannot count.** To show the number of packages, the program reads all of their keys.
5. **`from` and `to` cannot be names of columns,** because they are words of MQL. The error said so, and where.
6. **`take` does not accept a parameter,** and `mql` queries cannot be put together from parts.

What went well: the impact with its reasons is one call of `reach`, and nothing about it had to be written or tuned. Errors named the exact place.
