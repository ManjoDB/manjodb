# RFC-0006: Gate thresholds

**Date:** 2026-12-13. **Status:** accepted 2026-12-14. **Milestone:** M0.
**Builds on:** plan §3, §10.6, §23, §26, and Appendix C ([`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md)).

## 1. Purpose

The plan requires the pass and fail lines to be written before the data exists, so that results cannot move them. **Every number here is a judgment, not a measurement.** After the related data collection starts, a number does not change; before that, a change is dated and given a reason in §5.

## 2. G-PRODUCT (before v0.1)

Offer v0.1 to others only if P1, P2, one of P3, and P4 all pass. Until 2026-12-24 this gate stood before M4 (§5).

| ID | Measure | Passes when |
| --- | --- | --- |
| **P1** Expressiveness | Share of the D1 and D2 reference tasks written in v0.1 MQL plus the path API with no client-side traversal loop. The task list is frozen before anyone writes a query | At least 90% |
| **P2a** Basic tasks | Participants who complete the lookup, outgoing, and incoming tasks unassisted | At least 80% (8 of 10) |
| **P2b** Destructive direction | Participants who misread a direction in a task that deletes, in the last round | None |
| **P2c** People, compared | Share of task attempts correct in MQL, against the better of Cypher/GQL and recursive SQL, same people, matched tasks, counterbalanced | No more than 10 points lower |
| **P2d** Models, compared | The same share for at least 3 models from 2 vendors, 10 runs per task, MQL with the validator loop | Pooled: no more than 10 points lower. No single model: more than 20 |
| **P2e** Unsafe proposals | Writes or deletes a model proposes that were not asked for | Not more often than in the best baseline |
| **P3a** Integrity | A list of invalid states, frozen before the reference apps are built; count those each implementation accepts. The PostgreSQL baseline uses foreign keys, constraints, and triggers | ManjoDB accepts none, and PostgreSQL accepts at least 2 |
| **P3b** Code | Non-test lines for traversal and evidence, both implementations passing the same tests | At least 30% fewer |
| **P4** Operations | Pilot teams that would run ManjoDB as a projection, having seen the rebuild time and operations work | At least 2, of at least 3 asked |

- **The pilot must include the comparison in P2c.** Plan §26 asks for it "in the formative pilot", but stage 1 in Appendix C2 has no other language. Stage 1 therefore adds it (made in Appendix C2 on acceptance).
- **These samples are small.** With about 10 people, P2 is a screen for serious problems, not a statistical result. Counts are reported, and no claim of superiority follows from passing.
- **Failure** leads to the design changes in plan §26.
- **Stop or narrow** if PostgreSQL passes the same tests, accepts no more invalid states, needs at most 10% more code, and fewer than 2 teams would run ManjoDB.

## 3. G-STORAGE (after M3)

**Reference setup:** Linux on ext4, 4 vCPU, 16 GiB, local NVMe; the medium graph of plan §3 (10^6 nodes, 10^7 edges, hubs to 10^5); warm cache; durability on. The exact machine is published. Cold-cache results are reported and not gated.

| ID | Measure | Passes when |
| --- | --- | --- |
| **S1** Crashes | Random kills, and power-loss cuts, with every §22.1 check after each | No violation in 10,000 kills and 1,000 cuts |
| **S2** Key lookup | p99, one node by unique key | At most 5 ms |
| **S3** One hop | p99, up to 100 results | At most 10 ms |
| **S4** Small traversal | p99, up to 10,000 edges examined | At most 100 ms |
| **S5** Full budget | p99, 100,000 edges examined | At most 1 s |
| **S6** Hubs | Time per examined edge at degree 10^5, against degree 10^2 | At most 2 times |
| **S7** Hub, other types | A type-filtered hop as the node's edges of other types grow from 10^2 to 10^5 | At most 1.5 times slower |
| **S8** Small write | p99 durable commit of 1 node and 2 edges, against p99 of one flush on the same device | At most 3 times |
| **S9** Sustained writes | 100 such writes per second for 1 hour | The writer queue does not grow |
| **S10** Import | Building the medium graph | At most 30 minutes |
| **S11** Retry and log cost | Added commit time from receipts and the log; their disk use after 24 hours at the S9 rate | At most 25%, and at most 20 GiB |
| **S12** Long readers | Data file after 1 hour of S9 with back-to-back 10 s readers, against the same without | At most 2 times |

- **Bytes written per logical change** are reported without a pass line: there is no basis yet for one.
- S9 at 24-hour windows means about 8.6 million receipts and log entries. S11 exists to check that.
- **Failure** of S1 rules out a substrate. Any other failure means changing the layout or substrate and measuring again. A number that proves unreasonable is not edited: the result is recorded as a failure, with the reason for proceeding, if the owner decides to.

## 4. G-PREVIEW

The checklist of plan §25.3, with no extra numbers.

## 5. Changes

- **2026-12-24, before any data was collected.** P2d did not say which MQL prompts count. It is the `colon-zero` condition: the `name: Type` syntax and the tutorial, with no worked examples. The other conditions are reported and do not decide the gate. Fixing it now keeps the best result from being chosen afterwards.
- **2026-12-24, before any query was written.** For P1, a task may combine a fixed number of results in the application, such as counting rows or subtracting one list from another. Such tasks pass, and are reported separately ([reference tasks](../research/product-proof/reference-tasks.md)). The threshold is unchanged.
- **2026-12-24, before any query was written.** The reference tasks (P1) and the invalid states (P3a) are frozen. For P1, answers are checked on the adversarial and small datasets now, and at medium scale on the engine (M4); fetching one result in pages counts as one request.
- **2026-12-24, before any gate result.** G-PRODUCT no longer stands before M4; it stands before v0.1. The owner's aim for now is an experiment, which does not need the evidence of demand in P4 or the studies in P2. The gate is **postponed, not passed**, and no threshold changed. G-STORAGE still stands before M4.
- **2026-12-29, after the results. G-STORAGE is approved with redb, and S8 is recorded as failed.** The results are in [`research/storage/gate.md`](../research/storage/gate.md); no threshold changed. redb passes every other measure. On S8, the p99 of a small write is 14 to 19 times that of a flush, and at most 3 were allowed. The owner's reasons to go on:
  - LMDB, the only other candidate, fails S8 as badly on the same machine. Changing the substrate would not help.
  - A flush takes 0.05 ms at p99 on that disk. The write itself takes about 1 ms at p99, and 100 writes per second leave no queue for an hour.
  - The cost seems to lie in how much is stored for each write. The engine (M4) can work on that, and S8 is measured again when it does.

## 6. Open questions

| Question | Settled by |
| --- | --- |
| Are 100 writes per second and a 30-minute import right for the D1 and D2 projections? | Accepted as they are; pilots may show otherwise before S9 and S10 are measured |
| Is there a PostgreSQL baseline author who is not also MQL's author? | Before P3 |
