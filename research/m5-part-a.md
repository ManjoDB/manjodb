# M5 part A: one small application, on ManjoDB and on PostgreSQL

2027-01-02. It answers the questions of the [M5 plan](../rfcs/m5-implementation-plan.md) §5, which were written before anything was built.

## Result

**By the rule of the plan, part B does not start.** The rule says: stop if the application needs more code than with PostgreSQL. It needs 59% more.

**For the one task that ManjoDB is made for, it is the other way round.** Finding everything that can break, with the reason, takes 47% fewer lines.

## The application

[What breaks?](../examples/package-impact/README.md) shows what can break if a package of this project has a problem, and why. Its data is real: 570 packages and 1,287 dependencies from `Cargo.lock` and `pnpm-lock.yaml`. Everything but the database part is shared. [`package-store.ts`](../examples/package-impact/src/package-store.ts) says what a database has to do, and both pass [the same tests](../examples/package-impact/src/package-store.test.ts).

## How much code is it?

Lines without comments and empty lines. Types and imports count only in the sum.

| Task | ManjoDB | PostgreSQL | Why |
| --- | ---: | ---: | --- |
| What can break, and why | **29** | 55 | One call of `reach`. PostgreSQL needs a recursive query in three steps, and code that puts the reasons together |
| Import a new list | 131 | **48** | PostgreSQL takes whole lists in one transaction and finds the differences itself. With ManjoDB the program compares, and sends about 20 writes |
| Search by name | 30 | **10** | `findNodes` does not show the other properties, so each result needs one more query |
| Schema | 16 | **12** | |
| Count the packages | 4 | 5 | But ManjoDB reads all keys for it |
| **Whole database part** | 234 | **147** | |

- **Gate P3b** ([RFC-0006](../rfcs/0006-gate-thresholds.md)) asks for 30% fewer lines for the traversal and its evidence. Here it is 47%. One small application does not pass the gate, but it points that way.
- **The import is also worse in what it does.** With PostgreSQL it happens completely or not at all. With ManjoDB, a visitor can see a half-finished one.

## Is it fast enough?

Both on one Windows computer, PostgreSQL 18 in Docker. Each impact is asked for once after a round to warm up. The ranges are over three runs.

| | ManjoDB | PostgreSQL |
| --- | --- | --- |
| Impact of each of the 570 packages | median **0.9 ms**, slowest 9 to 10 ms | median 2.2 to 2.9 ms, slowest 18 to 22 ms |
| Search | median 3.9 to 6.0 ms, slowest 18 to 29 ms | median **1.2 to 1.7 ms**, slowest 2 to 4 ms |
| First import | 133 to 140 ms | **80 ms**, and 240 ms right after PostgreSQL started |

An empty question takes PostgreSQL 0.5 to 1.3 ms, part of which is the way into Docker. At this size both are fast enough, so speed decides nothing. The answers were the same for all packages.

**What the server costs:** a small read takes 0.6 ms through it and 0.2 ms without it.

## Is real data as dense as the made-up data?

**No, by far not.** In the made-up data, one question reached nearly the whole graph. Here, a problem in a package that is not our own reaches 7 packages in the median, 24 at p90, and 112 at most. The limits that made questions on the made-up data fail would never have mattered here.

## Is it pleasant to build with?

- **Good:** the impact with its reasons worked at once. Errors name the exact place. `mql` queries read well.
- **In the way:** six things, listed in the [README](../examples/package-impact/README.md). Three of them cause nearly all of the extra code: no import of whole lists in one change, `findNodes` without other properties, and no counting. How much time each one cost was not written down, although the plan asked for it.

## After the three gaps were closed

The same day, on the owner's request. [RFC-0013](../rfcs/0013-sync-count-show.md) adds `sync` for whole lists, `count`, and `show` in a name search.

| | Before | After | PostgreSQL |
| --- | ---: | ---: | ---: |
| Lines of the whole database part | 234 | **95** | 147 |
| First import | 133 to 140 ms, in about 20 writes | **29 to 31 ms, in one** | 81 to 100 ms |
| Impact, median | 0.9 ms | **0.5 ms** | 1.8 to 2.1 ms |
| Search, median | 3.9 to 6.0 ms | 1.0 to 1.6 ms | **0.9 to 1.2 ms** |

That is 35% fewer lines than with PostgreSQL. The import happens completely or not at all now.

**This does not undo the result above.** The functions were made after seeing what this application lacks, and then counted with the same application. It is like practising with the questions of the exam. It shows that the gaps were the cause, and not the idea of the database. Whether another application does as well takes another application, whose needs nobody has built for.

## What this does not show

- The same author wrote both versions, and ManjoDB.
- It is one application of one kind, and a small graph.
- Nobody else has used it. The owner's impression is still missing.
- PostgreSQL is not tested in CI. Its tests run only where `POSTGRES_URL` is set.

## What could come next

1. **Ask two or three people who have such data** whether they have this problem, and what they use today. No amount of building answers that.
2. **Close the three gaps.** *Done, see above.* A fair count now needs another application.
3. **Pause.** What is there is tested, and can wait.
