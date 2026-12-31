# M4 implementation plan: the durable engine

**Date:** 2026-12-29. **Status:** done on 2026-12-31, when the owner accepted the [report on the core](../research/core/report.md). **Plan:** M4 in [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md), and §9 to §12, §14.6, §16.4, §17, and §22 of the [spec](../ManjoDB-Grand-Plan.md). **Contracts:** RFC-0001 to RFC-0005, and [RFC-0007](0007-paths.md). **Starts when** G-STORAGE is decided. This plan assumes redb.

**Question:** do the invariants of §22.1 survive faults?

**In one sentence:** open a folder from Rust, give it a schema, run MQL on it, pull the plug, and find everything as it was.

Each task is test-first and ends with `pnpm check` passing. A task that finds a gap in a contract amends the RFC in the same change.

**How detailed this is.** The core plan (§10) asks for two plans: waves 4a to 4d when M4 starts, and 4e to 4i once the engine answers its first query. The second was written on 2026-12-30, after T12. It added T22 and T23, which the agent experiment needs.

## 1. What exists

| Piece | State | What M4 does with it |
| --- | --- | --- |
| Storage interface, redb adapter | Tested against kills, power cuts, and disk errors | Keeps it |
| `manjo-graph`: records, blocks, indexes, receipts, log, `check` | A prototype when M4 began. Since T3 the schema is stored, and since T4 it is enforced, and since T6 it can be changed. Before that, required properties, kinds, and undeclared properties were not checked | Finished (T1 to T6) |
| Catalog model, schema documents, diff, migration files | In `manjo-core`. Stored since T3 | Done (T3, T5, T6) |
| MQL front end and IR | Complete for v0.1 | Uses it unchanged |
| `manjo-ref` | Reads, writes, migrations, receipts, fences, and paths, in memory | Is the judge. It may be used by the engine **in tests only** |
| `manjo-faults`, `manjo-lab` | Drive the graph layer | Drive the engine instead |
| `manjo-engine` | Empty when M4 began. Opens, writes, reads, and explains since T12 | Is most of M4 |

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

- [x] **T10. Planner and executor.** *Done 2026-12-30. It goes depth first and keeps only the current record, so a type of any size can be searched. The budget for records held at once therefore has nothing to limit.* The rules of plan §9.4: seek by ID, then by unique or indexed property, else scan the type; filters as early as possible; follows in text order. Results in the order of RFC-0002 §5.1. *Done when* the read cases of the corpus pass, Q1 to Q9 included. A test checks that each access path is the one actually used, because a scan would give the same answer.
- [x] **T11. Paging and budgets.** *Done 2026-12-30. 4,800 random queries give the same pages as `manjo-ref`, with writes between the pages.* `distinct`, `take`, cursors, and every budget of plan §9.8. A follow from a hub that cannot fit its budget is refused before it is read, naming the clause and the number of edges. The snapshot is released before the result is returned. *Done when* reading any result page by page, with writes in between, gives each row that existed throughout exactly once; every budget has a test on both sides of its limit; and changing one byte of a cursor gives `invalid_cursor`.
- [x] **T12. `explain` and `profile`.** *Done 2026-12-30. Not measured, and so absent: estimated fan-out, memory, single property reads, and calls of the store.* As in plan §9.6. Profiling a write is a dry run unless asked otherwise, so this task also builds the dry run (RFC-0004 §8). *Done when* the plan for each corpus query is a stored snapshot, and a dry run leaves every byte of the store as it was.

### Wave 4e: comparison, from then on without end

*The detail from here on was written on 2026-12-30, after T12.*

- [x] **T13. Differential testing.** *Done 2026-12-30. The first run of the nightly job, ten minutes long and started by hand, made 6 million steps without a difference. The short run makes 24,000 steps in 28 s, and longer runs 1 million without a difference. `tools/plant-faults.mjs` puts 22 faults in, one at a time: each is found. 15 shrink to at most 5 steps, and the longest to 12: that is 68%, and this plan asked for 75%. One fault was missed at first, and the generator was improved for it.* The engine and `manjo-ref` must agree on every row, order, page, receipt, and error (I11). T8, T10, and T11 left generators for writes and reads, on one fixed schema and an empty start. This task makes one tool of them, a library in `manjo-faults` with a command `crash compare`, because a history that crashes needs the harness.
  - **Schemas are random too:** 1 to 4 node types and 0 to 4 relationship types, every kind, optional, unique, and indexed properties, undeclared ones allowed or not, and names that need quotes.
  - **A history** is a list of steps: write, read page by page, migrate, push, dry run, send an old request again, close and open, kill. It is data that can be written to a file and run again, and not only a seed. After each step both sides hold the same objects; at the end, and after each kill, `check` finds nothing.
  - **Shrinking** takes steps away, then lines of documents, then parts of the schema, for as long as the failure stays the same. It writes the history to a folder, as JSON to run again and as text to read.
  - **Shared code is not tested by this** (§1): the front end, values, and the catalog. For them the corpus stands.
  - **Two runs:** in CI on every change, for at most a minute; and every night on GitHub's free machines, for at most an hour, with a new seed. A nightly failure opens no issue by itself. It keeps the shrunk history as an artifact.
  - *Done when* each of at least 10 faults put into the engine on purpose is found by the short run, three in four of them shrink to at most 5 steps, and the first nightly run has passed. The 9 faults used on T10 to T12 are part of the list. Any later task that adds a feature adds it to this generator.

### Wave 4g: paths

- [x] **T15. `reach` and `shortest_path`** *Done 2026-12-30.* (RFC-0007), as `Database::reach` and `Database::shortest_path`. They take the request of RFC-0007 §2 as JSON, as `manjo-ref` does, so the same cases run on both.
  - **The search** goes breadth first over pairs of node and position. At one node it merges the edges of a step's types by edge ID, because the path returned to a result depends on that order (RFC-0007 §3). The lists are sorted already, so nothing is sorted again.
  - **What it holds** is bounded: each pair once, with the edge it was reached by. It needs no limit of its own: a pair costs at least one examined edge, so the budget for edges bounds the pairs too. The budget for records held at once (T10) is therefore not needed for paths either. `max_nodes` limits the results.
  - **A hub is refused, not cut short,** with the count of T11, and the message names the node and the step.
  - **The checks before running** (RFC-0007 §4) are written again in the engine, `endpoint_not_allowed` included.
  - *Done when* the 49 cases of the path corpus pass; 5,000 random requests on random graphs, with cycles and parallel edges, give the same results, depths, positions, and paths as `manjo-ref`; both sides of each budget are tested; and paths are in the generator of T13.

### Wave 4j: what the agent experiment needs

These two come right after T15. The experiment itself has its own plan (plan §25.2), and needs the owner's approval of its budget.

- [x] **T22. RFC-0009 and `find_nodes`.** *Done 2026-12-30. Measured on a million short names, not on D1 medium.* The lookup by name (plan §18.4). [RFC-0009](0009-find-nodes.md) was accepted on 2026-12-30. It settles:
  - what is searched: every text, unless the request names types or properties. This plan first recommended a mark in the schema; the RFC needs none;
  - where old names live, what matches and in which order, what comes back, and when it refuses.
  - *Done when* `manjo-ref` and the engine agree on the RFC's cases and on random texts, and a search of D1 medium (950,000 services) takes less than a second or the RFC says what to do about it.
- [x] **T23. A read-only connection for agents.** *Done 2026-12-31.* `manjo mcp --data-dir <folder>`: five tools over standard input and output (plan §18.4).
  - **It opens the folder itself.** The plan has it talk to a server with a token of its own, and there is no server in M4. So this is a tool for one person on one machine, for the experiment, and it is labeled so. It opens no writing path: a type that has only the reading methods is handed to the tools. *This differs from the plan; the owner agreed on 2026-12-30 (§7).*
  - **The tools:** `describe_schema`, `find_nodes`, `run_read_query`, `reach`, `shortest_path`. Each has an output schema. Results have smaller limits than the engine's, and say when they were cut. A failed query returns its diagnostics.
  - **An empty result explains itself** where that is cheap: rows in the other direction, a value of another kind, a start that is not there.
  - **The same descriptions for PostgreSQL.** The experiment also puts these tools on top of PostgreSQL, so their texts and schemas live in one place that both use.
  - **Which revision of the MCP specification:** 2026-07-28, and older clients that still say `initialize` are served too. The library is the official one, `rmcp` 3.17.1. The descriptions are in [`spec/mcp/`](../spec/mcp/README.md).
  - **Commands it needs from T20:** `manjo init`, `schema push`, and `run` on a data folder, and a way to load a dataset. They are built here, and T20 completes them. The dataset loader is `manjo load`.
  - *Done when* the 27 frozen task questions can be answered by hand through the tools on D1 and D2 small; no sequence of 10,000 random calls changes a byte of the store or ends the program; and one agent host lists and calls all five.
  - **Measured with `check.mjs --tools`,** which sends each question through the real program. No answer was wrong.
    - On the adversarial sets every question is answered. In a few, one input is refused: a hub with more than 1,000 neighbors.
    - On the small sets the answers have up to 9,485 rows, and a tool for agents shows about 700 at most, with exact totals. So D2-05, D2-08, and D2-09 to D2-12 have no input there that is answered in full. The first condition asked for all of them. The owner decided on 2026-12-31 that cutting such answers is fine, as long as the tools say so.
  - **Random calls:** 10,000, and not one stored byte changed.
  - **An agent host:** Claude Code listed and called all five tools in the first runs of the [agent experiment](../research/agent-experiment.md) §8. Two test clients do the same, one with the current protocol and one with an older one.
- [x] **T24. RFC-0010: conditions on the edges of a path.** *Done 2026-12-31.* Added after the first look of the experiment. [RFC-0010](0010-edge-conditions.md) was accepted the same day.
  - *Done when* the cases of the RFC pass in `manjo-ref` and in the engine; conditions are in the random comparison (T13), and a fault planted in them is found; D1-10 is right with `reach`; and S10 takes one call.
  - **All of that holds.** There are 41 new cases, and two planted faults. With them, `tools/plant-faults.mjs` has 26 faults and finds each; 19 shrink to at most 5 steps, and the longest to 16.
  - **Three faults were missed on the way,** two of them old ones that had been found partly by luck. The generator now aims at their cases: steps with all types that fit, declaring a property that objects have already, and a property that all types of a step share.
  - **The texts of the tools** were shortened at the same time (T23), because agents read them with every request.

### Wave 4f: retry safety

- [x] **T14. Requests over time** (RFC-0004 §3, §6, §7). *Done 2026-12-31.*
  - **Dates:** an ID more than 5 minutes ahead is `invalid_request_id`. One older than the window, or not after `receipt_floor`, is `request_expired`, and never runs.
  - **`Database::lookup`** gives `committed` with the receipt, `not_committed` after it has committed a fence, `pending` when its own deadline passes first, or `unknown`. A fence is a receipt record of another state, which the layout already has.
  - **Duplicates at the same moment** are served by the queue already: the second finds the receipt (T9). What is added: it waits for that outcome up to its own deadline, and not for a turn of 5 seconds.
  - **Pruning** takes the oldest receipts in batches of at most 1,000 and raises `receipt_floor` in the same commit; the same for the log and `log_floor`. It runs after a write when there is something to prune, and never holds the writer for more than one batch. `check` then knows that what is under a floor is gone on purpose, and stops making the records again from a log that no longer starts at the beginning: it says so.
  - **A clock that jumps** moves no floor past the newest receipt, and a clock set back revives nothing.
  - *Done when* the retry tests of RFC-0004 §13 pass with a restart between any two steps; 500 kills and 300 power cuts during pruning lose nothing that is still inside the window; and time is a step in the generator of T13, against the `time.rs` rules of `manjo-ref`.
  - **Results:** the retries pass with a restart before each step, before all, and before none. 500 kills and 2,000 power cuts of the final code lost nothing, with a clean-up after every second or third write. The engine and `manjo-ref` agreed on 1.9 million random steps in which clocks jump, clients ask what became of a request, and the power fails in 52,372 writes. `tools/plant-faults.mjs` has five new faults, and finds all 31; 26 shrink to at most 5 steps, which is 84%.
  - **Pruning waits until an hour's worth has piled up** (a 24th of the window). The plan did not say so. Otherwise nearly every write would have been followed by a second commit.
  - **Found on the way:** a clock value too large for a request ID sent the search for the newest receipt round in circles, and `check` no longer missed a receipt in a database where nothing had been removed. The second was caught by a test of M3.
  - **The random comparison was too thin in places.** Each change of the mix made it miss another old fault. It now makes five times as many paths and aims at searches by a whole number in a float index. For a while its power cuts tested nothing, because their requests had expired; the short run now counts the cuts that end well.
  - **A run of more than 1,000 commits dated in the future** stays in the log until its date has passed. That needs a clock that was wrong for a long time.

### Wave 4h: operations

- [x] **T16. RFC-0008: backup, restore, export, and import.** *Done 2026-12-31.* It has to answer:
  - **what a backup is.** Recommendation: our own file of all entries in key order with a checksum for each part, written from one snapshot. A copy of redb's file is quicker, but it ties a backup to one version of redb, and carries over damage that nothing has read;
  - what the manifest says: format, database ID, timeline, `commit_seq`, epoch, counts, and a hash of every file;
  - what a restored database keeps (its ID, receipts, and floors) and what is new (the timeline), and why a cursor from before stays valid or does not;
  - how an interrupted backup or restore is told from a complete one: the manifest is written last, and a folder gets its name last;
  - which bytes the export has, so that the same data always gives the same file, and what an import does with IDs, receipts, and the log.
  - *Done when* the owner accepts it. **[RFC-0008](0008-backup-and-export.md) was accepted on 2026-12-31, with every recommendation.**
- [x] **T17. `check`.** *Done 2026-12-31.* What existed was the full check of T4 to T9, which makes the data again in memory.
  - **Quick:** counters, the catalog, and a sample. **Full:** everything, in memory that does not grow with the data: it reads the families side by side in key order. Before, a database larger than memory could not be checked.
  - Its report is data and not text: each finding has a kind, the objects, and whether it can be made again. It ends with what was **not** checked, such as receipts, whose content nothing else can confirm.
  - **Rebuilding** indexes, type entries, and adjacency from the records, offline only, into a new file that takes the place of the old one when it is complete.
  - *Done when* each kind of damage that M3 planted is found, rebuilding repairs exactly the derived kinds and refuses the others, and D1 medium is checked in less than 1 GB.
  - **How it works.** What is derived must be the same set as what the records call for. One pass adds up a fingerprint of each entry on both sides, 128 bits with random keys. Only if the sums differ is each entry looked up. So a sound database is read once from beginning to end, and a damaged one gets exact answers.
  - **The log is compared without making the data again:** the last change of each object must be what is stored, and new objects less removed ones must be as many as there are. This also works for the part of a log that is left after pruning.
  - **Measured** on 1 million nodes and 10 million edges, in WSL: 28 s with the file in memory, and about 90 s from the disk. It takes 84 MB with a cache of 64 MB, so the check itself needs about 20 MB. With the default cache of redb, 1 GiB, it was 1.4 GB. The cache can be set now (`Options::cache_bytes`). The default stays at 1 GiB, with which everything in T21 was measured. A quick check took 2.7 s from the disk.
  - **Rebuilding:** `Database::rebuild(folder)` writes a new file and checks it before it takes the place of the old one, which stays under another name. It took 18.5 minutes for the same database, because the edges come by ID and their lists are all over the file, and at most 960 MB. That is slow, and accepted for a repair that is rare and needs no backup.
  - **Tests:** 30,000 random damages of random databases. Each was noticed and said to be of the right kind, and what is derived was made again. In 2,000 flipped bytes of a file, none stayed unnoticed.
  - The command `manjo check` comes with T20.
- [x] **T18. Backup, verify, restore,** as RFC-0008 says. Taken from a snapshot while writes go on; restored only into a new folder. *Done when* a restored copy passes the full check and gives equal answers to the whole corpus (I10); 300 kills during a backup and 300 during a restore never leave something that passes for a good one; every one of 2,000 changed bytes is noticed by verify; and a full disk during a backup leaves the database as it was.
  - **Done 2026-12-31.** `Database::backup`, `restore`, and `verify`.
  - **Interrupted:** 300 kills each of a backup (another thread writing meanwhile) and of a restore, and 120 more with the power of the disk cut. What was not complete never passed for complete, and the next attempt always succeeded. Three mistakes put in on purpose were noticed: no flush, the manifest first, and a restore under the last name.
  - **Changed bytes:** over 2,000 in the two files of a backup, one at a time, each noticed. A full disk left the database as it was, and nothing of the copy.
  - **The same answers:** 170 questions of the corpus, and its writes, on the first database and on the restored one.
  - **In the random comparison:** both sides go back to backups, and clients keep cursors and request IDs from the history that is gone. `tools/plant-faults.mjs` has five new faults, and finds all 36; 32 shrink to at most 5 steps, which is 89%.
  - A cursor also holds the timeline now (RFC-0002 §5.3).
- [x] **T19. Export and import.** The logical format of plan §16.4, with IDs kept and counters set past the highest. Import goes through the normal write path in chunks, whose request IDs follow from the import (RFC-0004 §7), so it can be resumed. *Done when* export, import, and export again gives the same bytes; a killed import resumes to the same result; and a file with a wrong line is refused with the number of that line.

### Wave 4i: ways in, and the end
  - **Done 2026-12-31.** `Database::export` and `import`.
  - **Export, import, export** gives the same bytes, for the corpus and at random: in the comparison the engine moves by export, and what it writes must be, byte for byte, what `manjo-ref` writes.
  - **One check more than RFC-0008 asks for:** an import ends by exporting the new database once more, to nowhere, and comparing the hashes. So a mistake in any part of it shows, and also bytes of the export that changed between two attempts.
  - **The log of an import goes at its end,** because it is not the history of the data.
  - **Interrupted:** 300 kills and 60 power cuts. 174 of the killed imports had written data, and each went on from there. A wrong line is refused with its number, and 2,500 changed bytes were each noticed.
- [x] **T20. Rust API and commands.** `Database::open`, `query`, `write`, `read`, `write_tx`, documented, with a runnable example for each. `manjo` works on a data folder with `--data-dir`: `init`, `run`, `explain`, `profile`, `reach`, `shortest-path`, `schema push`, `migrate`, `check`, `backup`, `export`, `import --from-export`.
  - **Exit codes** of plan §14.4. Today a failed query ends with 1 and a usage error with 2; the plan has them the other way round.
  - `--format json` is the body of RFC-0005, and `run` on a fixture keeps working through `manjo-ref`.
  - `profile` of a write needs `--commit` to keep what it does.
  - *Done when* one script makes a database, migrates it, loads the D1 data, answers its tasks, backs up, restores, and gets the same answers, on Windows and Linux in CI; and every exit code has a test.
  - **Done 2026-12-31.** Also `schema pull` and `run --dry-run`, which cost a few lines. The commands for a running server are part of M5.
  - `--format json` replaces `--json`, and gives errors as in RFC-0005 §4. The exit codes come from the categories in `spec/errors.json`, so a new error cannot be left without one. Codes 4, 6, and 10 cannot come up in a command yet, and are tested by themselves.
  - The script is [`bench/tasks/commands.test.mjs`](../bench/tasks/commands.test.mjs). It asks a sixth of the inputs of D1, 65 commands for each of three databases; the other tests ask all.
- [x] **T21. Core done.** *Done 2026-12-31.* I1 to I12 each named with the test that checks it (I12: a list of every way in that can change data). The crash, power-cut, and lifecycle suites on the finished engine. The frozen reference tasks at medium scale, as RFC-0006 §5 asks. Gate S2 to S5 measured again **through MQL**, and quick repair measured, so that the owner can decide about slow restarts (§6). *Done when* a report with raw results is in `research/`, and the owner has accepted it.
  - **Accepted by the owner on 2026-12-31.** The [report](../research/core/report.md) and its raw results are there. No fault in the final code, no wrong answer with 10 million edges, and S2 to S5 pass. S8 fails as in M3, and 44 of 155 questions at that size are refused.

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
  T23 -.->|the experiment| T14
  T23 -.->|the experiment| T16
  T2 --> T16 --> T18 --> T19
  T6 --> T17 --> T18
  T12 --> T20
  T13 --> T21
  T14 --> T21
  T15 --> T22 --> T23 --> T24
  T15 --> T20
  T19 --> T20 --> T21
```

- T1 to T4 come first and in order. After T7, reads (T10) do not wait for writes (T8): tests can fill a database through `write_tx`.
- **The agent experiment comes after T15** (§7), T22 (the lookup by name), and T23 (the read-only connection). T14 and T16 to T21 come after the experiment.
- Each wave is merged as one or more pull requests, green before the next starts.

## 5. What keeps it from growing

- **Not in M4:** a server, tokens and roles, MCP beyond the five read tools of T23, the TypeScript client, `manjo shell`, `schema observe`, and importing CSV or JSONL by business key (plan §16.2). Import here restores an export.
- **Not in v0.1 at all:** what plan §25.3 lists, such as ordering, counting, and upserts. A task query that needs one stays failed.
- **Speed is watched, not improved.** `manjo-lab` runs after waves 4c, 4d, and 4i. Only a result beyond a gate's limit is worked on. S8 is not one of the gates measured again: it failed in M3, and the reason is recorded in [`gate.md`](../research/storage/gate.md).
- Everyday tests stay short: long runs go to a nightly job, and every failure keeps its seed and a copy of the database.

## 6. Risks

| Risk | Sign | Response |
| --- | --- | --- |
| The engine and `manjo-ref` share a wrong idea | The comparison always passes, and a person disagrees | The corpus, whose answers were worked out by hand. A change to shared code needs a new corpus case |
| Damage right after a crash makes redb go back one commit without saying so (152 of 2,000 flips) | Only a client that remembers its receipt could tell | State it in the fault model. The request lookup of T14 lets a client find out |
| Reopening after a full disk reads the whole file, and everyone waits | Long waits in a large database, right after a full disk | Rare since T1: only if the space ran out during a commit. [Measured in T7](../research/storage/faults.md#in-a-program-that-goes-on-running): 2.6 GB take 3 to 6 s if the file is in memory, and about 36 s if not. The same holds for the first start after a crash. redb's quick repair would avoid it, but makes commits slower and skips the check of all data after a crash. **Decided 2026-12-31: it stays off.** It makes a small write about three times slower ([report](../research/core/report.md) §5) |
| Write amplification: about 100 KB for a small write | Disk use or wear in practice | Known since M3. Batching several writes into one flush is a later experiment (plan §11.1) |
| Migrations of large databases hold the only writer | Long waits for `writer_busy` | The budgets of T6. No background migration in v0.1 |

## 7. Decisions

Made by the owner on 2026-12-31:

| Question | Decision |
| --- | --- |
| Is the core done (T21)? | **Yes.** The report is accepted with what it calls not good: refusals in large graphs, small writes (S8), and slow first reads after a start |
| Should redb's quick repair be used? | **No.** Small writes matter more than a quick start after a crash, for now |
| When does Part A of the [second agent test](../research/agent-experiment-2.md) run? | **Postponed,** without a date |

Made by the owner on 2026-12-30:

| Question | Decision |
| --- | --- |
| May the read-only connection open the data folder itself, without a server and a token (T23)? | **Yes, for the experiment only,** and labeled so. A server first would put most of M5 before the experiment. It is for one person on one machine, and it cannot write |

Made by the owner on 2026-12-29:

| Question | Decision |
| --- | --- |
| Must all of M4 be finished before the agent experiment? The experiment only reads: it needs waves 4a to 4e, paths (T15), a small part of T20, and data loaded through `write_tx` | **No.** After T15 comes the read-only connection, and then the experiment. T14 and T16 to T21 follow it. Whether they are built depends on whether ManjoDB will hold data that matters, and not on how agents do: recovery decided how bad real incidents were, and people need it too ([report](../research/ai-agents.md), question 7). Plan §25.2 and the core plan §4 have this order since revision 4.17. "Core done" stands before the full server, no longer before the experiment |
| May a restore give the database a new timeline ID (§2)? | **Yes.** It is 16 bytes now, or a new format later |
| May the nightly job use GitHub's free machines? | **Yes,** for at most an hour |
| What must the agent experiment contain? | PostgreSQL made as strong as possible, ManjoDB's tools on top of PostgreSQL, Relate in the pilot, 81 new tasks, marks for undecided, and a budget the owner approves (plan §25.2) |
| What does the read-only connection offer? | Five tools: describe the schema, find nodes by name, run a query, `reach`, and `shortest_path` (plan §18.4) |
