# Reference tasks for gate P1

**Status: frozen 2026-12-24**, accepted by the owner before anyone wrote a query for it in any language. A task is not added, dropped, or reworded.

Gate P1 ([RFC-0006](../../rfcs/0006-gate-thresholds.md) §2) passes when at least 90% of these tasks can be written in v0.1 MQL plus the path API, with no client-side traversal loop. With 27 tasks, that is 25: **two may fail.**

The schemas are [`d1-dependency-impact.json`](../../spec/corpus/schemas/d1-dependency-impact.json) and [`d2-data-lineage.json`](../../spec/corpus/schemas/d2-data-lineage.json). Each task says what a person needs to know, not how to get it.

## D1. Dependency impact

"Depends on" means a recorded dependency. "Indirectly" means through a chain of up to 6 of them.

| ID | Question | Answer |
| --- | --- | --- |
| D1-01 | What is the service with this key? | Name, tier |
| D1-02 | Which services depend directly on it? | Each service once |
| D1-03 | What evidence is there for each direct dependency on it? | Consumer, environment, source, time observed; one row for each record |
| D1-04 | Who owns the services that depend directly on it? | Consumer, team; one row for each owner |
| D1-05 | Which services that depend directly on it have no owner? | Each service once |
| D1-06 | Which services depend on it, directly or indirectly? | Each service once, with the smallest number of steps |
| D1-07 | Why is each of those services affected? | For each, one chain of dependency records from it to the failing service |
| D1-08 | Which teams must be told? | Each team that owns the failing service or any service in D1-06, once |
| D1-09 | How many services are affected? | One number |
| D1-10 | Which services depend on it, directly or indirectly, counting only `prod` records? | Each service once |
| D1-11 | What does this service itself depend on, directly or indirectly? | Each service once, with the smallest number of steps |
| D1-12 | Does service A depend on service B at all? | One shortest chain, or that there is none within 6 steps |
| D1-13 | Is this service part of a dependency cycle? | One chain from it back to itself, or that there is none within 6 steps |
| D1-14 | Which dependency records were last observed before a given time? | Consumer, dependency, source, time |
| D1-15 | Which services owned by other teams depend directly on a service this team owns? | Consumer, dependency, the consumer's team |

## D2. Data lineage

"Downstream" follows data from a dataset to a job that reads it, to a dataset that job writes, and so on, up to 10 datasets. A dashboard is downstream of the datasets it uses.

| ID | Question | Answer |
| --- | --- | --- |
| D2-01 | Which jobs read this dataset, and which dashboards use it? | Two lists |
| D2-02 | What is two stages downstream of it? | First job, first dataset, second job, second dataset |
| D2-03 | Which jobs, datasets, and dashboards are downstream of it, at any distance? | Each once, with the smallest number of stages |
| D2-04 | How did a change in this dataset reach this dashboard? | One shortest chain of records |
| D2-05 | Which datasets does this dashboard depend on, at any distance upstream? | Each once |
| D2-06 | Which runs of the jobs that write this dataset failed since a given time? | Job, run, start time |
| D2-07 | What was the most recent run of each job that writes this dataset? | Job, run, status, start time |
| D2-08 | A run failed. Which dashboards may show wrong data? | Each dashboard downstream of what its job writes, once |
| D2-09 | Which datasets are written by more than one job? | Dataset, jobs |
| D2-10 | Which datasets does no job write? | Each once |
| D2-11 | Which datasets are neither read by a job nor used by a dashboard? | Each once |
| D2-12 | Which jobs both read and write the same dataset? | Job, dataset |

## Counting a task

A task counts as expressible when:

1. every answer is right on the [adversarial and small datasets](../../bench/datasets/README.md), compared with the PostgreSQL version. The medium ones are too large for the in-memory evaluator, so they are checked on the engine (M4);
2. the number of requests is fixed: it does not depend on the data or on the distance. Fetching one result page by page counts as one request;
3. no request is built from the rows of an earlier one, except to pass one ID or key.

Combining fixed results in the application (subtracting one list from another, counting rows, taking the largest) is allowed, but recorded as **expressible with client work** and reported beside the total. Fetching a whole type to do so is recorded too.

## Decided on 2026-12-24

- Client work is allowed under the rule above, and reported separately. This is recorded in RFC-0006 §5. Plan hypothesis H1 is stricter; the RFC applies where they differ.
- The role-sequence traversal that lineage needs moves into v0.1 (plan §9.7).

- Right answers at medium scale are checked on the engine, not in M2.
- Paging is one request. This was written down when the list was frozen, because a query returns at most 1,000 rows at a time.

## Still worth doing

Show the list to the teams interviewed in M2.5: are these the questions they would ask? The list was frozen without that. If they would not ask them, record it with the result.

**Bias.** The author of this list had read the MQL specification and knows some of what it lacks. The questions were taken from plan Appendix D and from what each application needs in its described workflow, and tasks were kept where MQL was expected to struggle. No reader who does not know MQL reviewed it before it was frozen.
