# Invalid states for gate P3a

**Status: draft, 2026-12-24. Not frozen.** It is frozen when the owner accepts it, before either reference application is built.

Gate P3a ([RFC-0006](../../rfcs/0006-gate-thresholds.md) §2) passes when ManjoDB accepts **none** of these states and PostgreSQL accepts **at least 2**. P3 as a whole also passes on P3b, at least 30% less code.

## How a state is tried

- Someone tries to commit each state through the application's normal write path: MQL writes and imports for ManjoDB, SQL as the application's database role for PostgreSQL. Turning off constraints or editing files does not count.
- **Accepted** means it was committed and a later read shows it.
- The PostgreSQL version uses foreign keys, constraints, unique indexes, and triggers, written by someone trying to make it win. Record the lines each protection took.
- States marked † need concurrent writers. The in-memory evaluator runs one request at a time, so they are measured on the engine (M4) and reported as **not measured** until then.

## The states

| ID | State | Application |
| --- | --- | --- |
| I-01 | A dependency on a service that does not exist | D1 |
| I-02 | A dependency that starts at a team | D1 |
| I-03 | An ownership record pointing from a service to a team | D1 |
| I-04 | Two services with the same key | D1 |
| I-05 | A service with no key or no name | D1 |
| I-06 | A tier stored as text | D1 |
| I-07 | A dependency record with no environment, source, or time | D1 |
| I-08 | A misspelled property, such as `teir`, stored without an error | D1 |
| I-09 | A service deleted while dependency records still name it | D1 |
| I-10 | Half of a change: a new service without the ownership record sent with it | D1 |
| I-11 | The same evidence recorded twice, because a client sent its request again after losing the reply | D1 |
| I-12 | † A dependency added to a service while another request deletes that service | D1 |
| I-13 | † Two services with the same key, added at the same moment | D1 |
| I-14 | A tier outside the allowed range | D1 |
| I-15 | A service that depends on itself | D1 |
| I-16 | A dashboard that uses a job instead of a dataset | D2 |
| I-17 | A second definition of a job, created by a repeated run event | D2 |
| I-18 | An older event overwriting a newer value | D2 |
| I-19 | † Two updates from the same old value, where one is silently lost | D2 |
| I-20 | A run that belongs to no job | D2 |
| I-21 | A run that belongs to two jobs | D2 |
| I-22 | A run with a status outside the agreed set | D2 |
| I-23 | A schema change that leaves existing records breaking the new rules | Both |

## Decision for the owner

**Do I-14, I-15, and I-20 to I-22 stay?** They are ordinary application rules: allowed values, no self-reference, and "exactly one". The v0.1 schema document ([RFC-0003](../../rfcs/0003-schema-document-and-catalog.md) §2) has no way to state them, while PostgreSQL does it with a `CHECK` or a `NOT NULL` foreign key. **With any of them on the list, ManjoDB v0.1 cannot pass P3a.**

They are kept in this draft because an application would need them, and a list that left them out would only measure what ManjoDB already does. The choices are:

1. **Keep them** and accept that v0.1 has to pass P3 on P3b, less code.
2. **Keep them and extend the schema** (allowed values, and at most or exactly one edge of a type) before the gate, which is new design work.
3. **Leave them out**, and publish that they were left out and why.

**Bias.** The author of this draft had read ManjoDB's rules. Someone who knows PostgreSQL well should add states to it before it is frozen.
