# Reference tasks

The 27 frozen [reference tasks](../../research/product-proof/reference-tasks.md), for gate P1.

| File | Content |
| --- | --- |
| [`mql.mjs`](mql.mjs) | Each task in MQL and the path API, as an application would write it |
| [`expected.mjs`](expected.mjs) | The right answers, worked out from the data without any query language, and the inputs |
| [`check.mjs`](check.mjs) | Runs one against the other on the in-memory evaluator |
| [`tools.mjs`](tools.mjs) | The same questions through the tools for AI agents (`manjo mcp`), with `check.mjs --tools` |
| [`commands.mjs`](commands.mjs) | The same through the commands. [`commands.test.mjs`](commands.test.mjs) makes a database, migrates it, fills it, asks, and asks its backup and its export again |

```sh
node bench/tasks/check.mjs adversarial
node bench/tasks/check.mjs small --release
```

CI runs the adversarial set. The PostgreSQL version is not written.

## Result so far (2026-12-24, D1-10 updated 2026-12-31)

**Provisional: gate P1 is not decided.** It also needs the PostgreSQL version to agree.

| | Tasks right on both sets |
| --- | --- |
| With larger budgets | **27 of 27** (needs 25) |
| With the evaluator's default budgets | **23 of 27** |

- **D1-10 failed until 2026-12-31**, and the result was 26 and 22 of 27. `reach` could not test a property of an edge, so the task asked for chains of 1, 2, … 6 `prod` records, and on the small set the number of chains exploded. [RFC-0010](../../rfcs/0010-edge-conditions.md) added such conditions, partly because of this failure. Whoever judges gate P1 should know that.
- **D1-14, D1-15, and D2-11 are refused by default** because they pass 10,000 intermediate records. The in-memory evaluator holds every record before it filters. An engine that filters as it reads might not hit this limit; that is not shown.
- **D2-12 is refused by default** because it examines more than 100,000 edges, which any engine would have to do with this query.
- **At medium scale, expect more refusals.** Tasks over a whole type (D1-14, D2-09 to D2-12) and searches from a hub would pass 100,000 edges there. The frozen rules do not say which budgets apply.

**11 of the 27 need client work:** removing duplicates (D1-04, D1-15, D2-02, D2-09, D2-12), subtracting (D1-05, D2-10, D2-11), counting (D1-09), picking the latest (D2-07), grouping (D2-09), and filtering by type (D2-08). Three fetch a whole type (D2-09 to D2-11). `show distinct` would remove most duplicates, but it has no further pages after 1,000 rows.

## How the questions were read

Every implementation follows these. They were written with the expected answers, before the queries.

- **A service is not listed as depending on itself**, except where the question is about records (D1-03) or cycles (D1-13). So a loop does not make a service its own consumer.
- **Each row appears once**, except in D1-03 and D1-14, which give one row for each record.
- **"Before"** is strictly before. **"Since"** includes the moment itself.
- **D1-08:** the failing service's own teams count.
- **D1-15:** a consumer owned by this team and another is listed with the other.
- **D2-03:** a stage is one job and what it writes. A dataset's own dashboards are at stage 0, and the job that reads it is at stage 1.
- **D2-03 to D2-05, and D2-08:** a path passes through up to 10 datasets after the first. A job or dashboard on the tenth still counts.
- **D2-07:** if two runs tie for the latest, both are given. A job that never ran is left out.

## How it is checked

- `expected.mjs` shares no code with the queries. Both have the same author, so a misreading would be in both. The PostgreSQL version is a third check.
- Where the answer is a chain, any correct chain of the shortest length passes.
- Faults put into the queries on purpose are caught, among them a reversed direction, a wrong depth, `<` against `<=`, a missing `prod` test, and missing duplicate removal. Three that got through at first led to new cases in the adversarial sets.
