# M4 implementation plan: the durable engine

**Date:** 2026-12-29. **Status:** proposed; the decisions of §7 were made on 2026-12-29. **Plan:** M4 in [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md), and §9 to §12, §14.6, §16.4, §17, and §22 of the [spec](../ManjoDB-Grand-Plan.md). **Contracts:** RFC-0001 to RFC-0005, and [RFC-0007](0007-paths.md). **Starts when** G-STORAGE is decided. This plan assumes redb.

**Question:** do the invariants of §22.1 survive faults?

**In one sentence:** open a folder from Rust, give it a schema, run MQL on it, pull the plug, and find everything as it was.

Each task is test-first and ends with `pnpm check` passing. A task that finds a gap in a contract amends the RFC in the same change.

**How detailed this is.** The core plan (§10) asks for two plans: waves 4a to 4d when M4 starts, and 4e to 4i once the engine answers its first query. So T1 to T12 are full tasks. T13 to T21 say what each must deliver, and get their detail after T11.

## 1. What exists

| Piece | State | What M4 does with it |
| --- | --- | --- |
| Storage interface, redb adapter | Tested against kills, power cuts, and disk errors | Keeps it |
| `manjo-graph`: records, blocks, indexes, receipts, log, `check` | A prototype when M4 began. Since T3 the schema is stored, and since T4 it is enforced, and since T6 it can be changed. Before that, required properties, kinds, and undeclared properties were not checked | Finished (T1 to T6) |
| Catalog model, schema documents, diff, migration files | In `manjo-core`. Stored since T3 | Done (T3, T5, T6) |
| MQL front end and IR | Complete for v0.1 | Uses it unchanged |
| `manjo-ref` | Reads, writes, migrations, receipts, fences, and paths, in memory | Is the judge. It may be used by the engine **in tests only** |
| `manjo-faults`, `manjo-lab` | Drive the graph layer | Drive the engine instead |
| `manjo-engine` | Empty | Is most of M4 |

**Written twice on purpose.** The engine and `manjo-ref` share values, comparisons, the catalog model, and the front end. Everything else is written again, because a test cannot find a mistake that both sides share. Results are compared as the JSON of RFC-0005, so the engine has its own result types.

## 2. Gaps to settle first

Found while preparing this plan. T2 settles those that touch the stored bytes.

| Gap | Recommendation | Settled in |
| --- | --- | --- |
| RFC-0001 §6.2 gives an index an ID of its own, and an endpoint pair too. The catalog in `manjo-core` does not | *Done.* Dropping and making an index again never meets old entries | T2, T3 |
| After a restore, `commit_seq` values are used again for other commits (RFC-0004 §15) | *Decided (§7).* Store a random 16-byte **timeline** ID, new after each restore, beside the database UUID. Cheap now, and a layout change later | T2 |
| A migration can rewrite millions of objects, and its log entry is one value (RFC-0001 §13) | *Done.* An entry holds at most 256 MiB, and a migration changes at most 1,000,000 objects by default. Splitting an entry would break "one entry, one transaction" | T2 |
| After a full disk, redb refuses every write until the file is reopened, and every read of what it does not hold in memory. RFC-0004 §9 promises that reads go on | *Done.* The adapter reserves space when the file grows, and gives the write up before redb meets an error. Only if the space runs out while redb commits does the store reopen the file by itself, once older snapshots are gone | T1 |
| redb panics on some damaged pages (16 to 19 in 2,000 flips) | *Done.* Caught where redb is called: the answer is `corrupt`, and writes stop | T1 |
| Plan §10.5 lists stored statistics. Experiment S2 found counting blocks quick enough | Store none in M4. Early refusal of a hub counts its blocks. `explain` shows what it does not know as absent, never as zero | T11, T12 |
| RFC-0004 §4 calls the closure transaction `db.write(\|tx\| …)`; plan §14.6 calls it `write_tx` | `write_tx`: `write` already takes MQL | T7 |
| `manjo` exits with 2 for a usage error and 1 for a failed query. Plan §14.4 says 1 and 2 | Follow the plan | T20 |
| No RFC covers backup, restore, export, and import (RFC-0003 §6 asks for one before M5) | Write RFC-0008 before wave 4h | T16 |

## 3. Tasks

### Wave 4a: records

- [x] **T1. A store that a long-running program can rely on.** *Done 2026-12-30; [results](../research/storage/faults.md#in-a-program-that-goes-on-running).* Until now each fault test ended by reopening the store; a running program cannot stop for that. In `manjo-store-redb`, because each of these is a habit of redb:
  - after a full disk, the write is refused with `storage_full`, reads go on, and so do writes once there is space. If the file must be reopened for that, the store does it. While an old snapshot prevents that, the write is refused as `writer_busy`;
  - after a failed flush or an uncertain commit, writes are refused until the database is opened again, as RFC-0004 §9 says;
  - a panic inside redb becomes `corrupt`, and stops writes.

  *Done when* the disk-error and bit-flip suites of `manjo-faults` pass through this layer without restarting the process. The full-disk test frees some space and then writes. No flip ends the program.
- [x] **T2. Settle the stored bytes.** *Done 2026-12-30; [results](../research/storage/entries.md). The owner accepted the amendment.* Amend RFC-0001 with the first three rows of §2, each with byte examples. RFC-0001 §14 froze the layout at G-STORAGE, and these are the last additions before `format` 1, which no database has yet. After T3, any change to the bytes needs a new `format`. *Done when* the amendment is accepted by the owner, and the cost of a large log entry is recorded in `research/storage/`.

### Wave 4b: catalog

- [x] **T3. The stored catalog.** *Done 2026-12-30. A change of the schema is a commit with a log entry, and does not look at the data yet: that is T5 and T6.* Family `02`, `next_catalog_id`, `catalog_epoch`, and migration records. A graph opens **without being given a schema**, and an empty database has epoch 0. `format` becomes 1, as RFC-0001 §14 says; a prototype store with `format` 0 is refused. Index IDs in `manjo-core`. A snapshot reads the catalog of its own epoch; catalogs are kept in memory by epoch, so a read normally decodes none. *Done when* every schema in the corpus is stored, reopened, and equal; decoders survive arbitrary bytes; and `check` finds a missing, extra, or dangling catalog object (I5).
- [x] **T4. Constraints.** *Done 2026-12-30. The graph layer is told where one step ends and the next begins, because the order of the errors depends on it.* Kinds, required properties, undeclared properties, and the 64 KiB limit are enforced in the graph layer, so nothing above it can store data that breaks them. Kinds and sizes are checked at once; required and unique at the end of the transaction. When several fail, the one reported follows RFC-0002 §6. *Done when* the random histories of `manjo-graph` include violations and agree with the model on **which** error comes back, and `check` verifies I4.
- [x] **T5. Migrations: rules and metadata steps.** *Done 2026-12-30.* The file, number, checksum, and epoch rules of RFC-0003 §4.3; every step that reads no data; `schema push`. One migration is one write transaction, with its catalog changes in the commit log (operations `05` and `06`). *Done when* the migration cases of the corpus that need no data pass, each error C0001 to C0008 and C0011 has a test, and applying a diff and then diffing again gives nothing.
- [x] **T6. Migrations: steps that touch data.** *Done 2026-12-30; [costs](../research/storage/entries.md#what-each-kind-of-step-costs).* Validating steps, checked once against the final catalog. Destructive steps, which remove exactly what they name and need `accept_data_loss`. Declaring a property that exists undeclared rewrites the records. Budgets for objects examined and changed; the defaults come from a measurement, which answers the open question of RFC-0003 §10. *Done when*
  - every row of RFC-0003 §4.2 has a success and a failure test, and agrees with `manjo-ref`;
  - 500 kills and 300 simulated power cuts during migrations leave the old state or the new one, whole;
  - a reader that started before a migration sees the old catalog and the old data to its end (I9).

### Wave 4c: writes

- [x] **T7. `Database`.** *Done 2026-12-30.* In `manjo-engine`: open a folder or make one, keep other processes out, and open in memory for tests. One writer queue, first come first served, that gives up with `writer_busy` after 5 seconds; redb's own lock promises no order and has no time limit. A clock that tests can set. Errors carry the names and codes of `spec/errors.json`, with their `commit_outcome`. `write_tx` and `read` closures. *Done when* 16 threads writing at once are served in order, a slow closure makes the next writer give up on time, and every storage error of T1 maps to a registered code.
- [x] **T8. MQL writes.** *Done 2026-12-30.* Every step of RFC-0002 §6, on the graph layer: steps see earlier ones, anything that fails leaves nothing, and the change budget and the 5-second limit hold. The receipt has the body of RFC-0004 §5.2. *Done when* the write cases of the corpus pass, W1 to W3 included, and 10,000 random write documents give the same receipt or the same error as `manjo-ref`, with the same data after each.
- [x] **T9. The commit point.** *Done 2026-12-30; [results](../research/storage/faults.md#write-documents-and-their-receipts).* `commit_seq`, the log entry, counters, and the receipt commit together; the same request ID and fingerprint returns the first receipt. A write that changes nothing gets a receipt and no log entry. The crash harness now sends **MQL to the engine**. *Done when* 1,000 kills and 300 power cuts on LazyFS pass, with `check` after each and every reported request found with the receipt the client saw (I7, I8). The deliberately broken variants are still caught.

### Wave 4d: reads

- [x] **T10. Planner and executor.** *Done 2026-12-30. It goes depth first and keeps only the current record, so a type of any size can be searched. The budget for records held at once therefore has nothing to limit yet; it returns with paths (T15).* The rules of plan §9.4: seek by ID, then by unique or indexed property, else scan the type; filters as early as possible; follows in text order. Results in the order of RFC-0002 §5.1. *Done when* the read cases of the corpus pass, Q1 to Q9 included. A test checks that each access path is the one actually used, because a scan would give the same answer.
- [x] **T11. Paging and budgets.** *Done 2026-12-30. 4,800 random queries give the same pages as `manjo-ref`, with writes between the pages.* `distinct`, `take`, cursors, and every budget of plan §9.8. A follow from a hub that cannot fit its budget is refused before it is read, naming the clause and the number of edges. The snapshot is released before the result is returned. *Done when* reading any result page by page, with writes in between, gives each row that existed throughout exactly once; every budget has a test on both sides of its limit; and changing one byte of a cursor gives `invalid_cursor`.
- [x] **T12. `explain` and `profile`.** *Done 2026-12-30. Not measured, and so absent: estimated fan-out, memory, single property reads, and calls of the store.* As in plan §9.6. Profiling a write is a dry run unless asked otherwise, so this task also builds the dry run (RFC-0004 §8). *Done when* the plan for each corpus query is a stored snapshot, and a dry run leaves every byte of the store as it was.

**After T11, write the detail of the tasks below.**

### Wave 4e: comparison, from then on without end

- [ ] **T13. Differential testing.** Random schemas, graphs, and documents; the engine and `manjo-ref` must agree on every row, order, page, receipt, and error (I11). Histories mix writes, migrations, crashes, and reopening. A short run in CI on every change, and a long one every night, for at most an hour. *Done when* each of at least 10 faults put into the engine on purpose is found by the short run, and a failure shrinks to a case small enough to read. Any later task that adds a feature adds it to this generator.

### Wave 4f: retry safety

- [ ] **T14. Requests over time** (RFC-0004 §3, §6, §7). Dated request IDs, duplicates while the first is running, fences and the lookup states, pruning of receipts and of the log, and a clock that jumps. *Done when* the retry tests of RFC-0004 §13 pass with a restart between any two steps, and crashes during pruning lose nothing that is still inside the window.

### Wave 4g: paths

- [ ] **T15. `reach` and `shortest_path`** (RFC-0007), with a breadth-first search that merges relationship types by edge ID. *Done when* the path corpus passes, random graphs give the same results, depths, positions, and witnesses as `manjo-ref`, and a hub is refused rather than cut short.

### Wave 4h: operations

- [ ] **T16. RFC-0008: backup, restore, export, and import.** The files, the manifest, what a restored database keeps and what is new (T2's timeline), and what happens on an interrupted restore. *Done when* the owner accepts it.
- [ ] **T17. `check`.** Quick and full, saying what was checked **and what was not**; rebuilding indexes, type entries, and adjacency from the records, offline only. *Done when* each kind of damage M3 planted is found, and rebuilding repairs exactly the derived kinds.
- [ ] **T18. Backup, verify, restore.** Taken from a snapshot while writes go on; restored only into a new folder. *Done when* a restored copy passes the full check and gives equal answers to the whole corpus (I10), a kill at any point of a backup or restore never leaves something that passes for a good one, and a changed byte in any file is noticed.
- [ ] **T19. Export and import.** The logical format of plan §16.4, with IDs kept and counters set past the highest. Import goes through the normal write path in chunks and can be resumed. *Done when* export, import, and export again gives the same bytes, and a killed import resumes to the same result.

### Wave 4i: ways in, and the end

- [ ] **T20. Rust API and commands.** `Database::open`, `query`, `write`, `read`, `write_tx`, documented. `manjo` works on a data folder: `init`, `run`, `explain`, `profile`, `reach`, `shortest-path`, `schema push`, `migrate`, `check`, `backup`, `export`, `import --from-export`, with the exit codes of plan §14.4. *Done when* one script makes a database, migrates it, loads the D1 data, answers its tasks, backs up, restores, and gets the same answers, on Windows and Linux in CI.
- [ ] **T21. Core done.** I1 to I12 each named with the test that checks it (I12: a list of every way in that can change data). The crash, power-cut, and lifecycle suites on the finished engine. The frozen reference tasks at medium scale, as RFC-0006 §5 asks. Gate S2 to S5 measured again **through MQL**. *Done when* a report with raw results is in `research/`, and the owner has accepted it.

## 4. Order

```mermaid
flowchart LR
  T1 --> T3
  T2 --> T3 --> T4 --> T5 --> T6
  T4 --> T7 --> T8 --> T9
  T7 --> T10 --> T11 --> T12
  T11 --> T13
  T9 --> T14
  T10 --> T15
  T2 --> T16 --> T18 --> T19
  T6 --> T17 --> T18
  T12 --> T20
  T13 --> T21
  T14 --> T21
  T15 --> T20
  T19 --> T20 --> T21
```

- T1 to T4 come first and in order. After T7, reads (T10) do not wait for writes (T8): tests can fill a database through `write_tx`.
- **The agent experiment comes after T15** (§7), and after the read-only connection with its lookup by name. That lookup is not in any task yet: it needs a short RFC and gets its own task when the detail after T11 is written. T14 and T16 to T21 come after the experiment.
- Each wave is merged as one or more pull requests, green before the next starts.

## 5. What keeps it from growing

- **Not in M4:** a server, tokens and roles, MCP, the TypeScript client, `manjo shell`, `schema observe`, and importing CSV or JSONL by business key (plan §16.2). Import here restores an export.
- **Not in v0.1 at all:** what plan §25.3 lists, such as ordering, counting, and upserts. A task query that needs one stays failed.
- **Speed is watched, not improved.** `manjo-lab` runs after waves 4c, 4d, and 4i. Only a result beyond a gate's limit is worked on. S8 is not one of the gates measured again: it failed in M3, and the reason is recorded in [`gate.md`](../research/storage/gate.md).
- Everyday tests stay short: long runs go to a nightly job, and every failure keeps its seed and a copy of the database.

## 6. Risks

| Risk | Sign | Response |
| --- | --- | --- |
| The engine and `manjo-ref` share a wrong idea | The comparison always passes, and a person disagrees | The corpus, whose answers were worked out by hand. A change to shared code needs a new corpus case |
| Damage right after a crash makes redb go back one commit without saying so (152 of 2,000 flips) | Only a client that remembers its receipt could tell | State it in the fault model. The request lookup of T14 lets a client find out |
| Reopening after a full disk reads the whole file, and everyone waits | Long waits in a large database, right after a full disk | Rare since T1: only if the space ran out during a commit. [Measured in T7](../research/storage/faults.md#in-a-program-that-goes-on-running): 2.6 GB take 3 to 6 s if the file is in memory, and about 36 s if not. The same holds for the first start after a crash. redb's quick repair would avoid it, but makes commits slower and skips the check of all data after a crash. **Not decided;** measure what it costs a commit first |
| Write amplification: about 100 KB for a small write | Disk use or wear in practice | Known since M3. Batching several writes into one flush is a later experiment (plan §11.1) |
| Migrations of large databases hold the only writer | Long waits for `writer_busy` | The budgets of T6. No background migration in v0.1 |

## 7. Decisions

Made by the owner on 2026-12-29.

| Question | Decision |
| --- | --- |
| Must all of M4 be finished before the agent experiment? The experiment only reads: it needs waves 4a to 4e, paths (T15), a small part of T20, and data loaded through `write_tx` | **No.** After T15 comes the read-only connection, and then the experiment. T14 and T16 to T21 follow it. Whether they are built depends on whether ManjoDB will hold data that matters, and not on how agents do: recovery decided how bad real incidents were, and people need it too ([report](../research/ai-agents.md), question 7). Plan §25.2 and the core plan §4 have this order since revision 4.17. "Core done" stands before the full server, no longer before the experiment |
| May a restore give the database a new timeline ID (§2)? | **Yes.** It is 16 bytes now, or a new format later |
| May the nightly job use GitHub's free machines? | **Yes,** for at most an hour |
| What must the agent experiment contain? | PostgreSQL made as strong as possible, ManjoDB's tools on top of PostgreSQL, Relate in the pilot, 81 new tasks, marks for undecided, and a budget the owner approves (plan §25.2) |
| What does the read-only connection offer? | Five tools: describe the schema, find nodes by name, run a query, `reach`, and `shortest_path` (plan §18.4) |
