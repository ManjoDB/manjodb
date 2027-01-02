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

The first three are closed since the same day ([RFC-0013](../../rfcs/0013-sync-count-show.md)), and this application uses what came of it.

1. ~~**A large import is many writes.**~~ One query takes at most 256 parameters, so 570 packages and 1,287 dependencies needed about 20 writes. They were not one change, so a visitor could see a half-finished import. Now it is one `sync`.
2. ~~**`findNodes` cannot show other properties.**~~ The search needed one more query for each result. Now it has `show`.
3. ~~**MQL cannot count.**~~ The program read all keys to get one number. Now there is `count`.
4. **`reach` cannot filter its results.** "Only the packages of this project" means asking for all of them and filtering in the program.
5. **`from` and `to` cannot be names of columns,** because they are words of MQL. The error said so, and where.
6. **Each clause needs a line of its own.** A query on one line is an error.
7. **`take` does not accept a parameter,** and `mql` queries cannot be put together from parts.

What went well: the impact with its reasons is one call of `reach`, and nothing about it had to be written or tuned. Errors named the exact place.
