# Core done? The finished engine, measured

**Date:** 2026-12-31. **Status:** accepted by the owner on 2026-12-31 (task T21 of the [M4 plan](../../rfcs/m4-implementation-plan.md)). The raw results are in [`raw/`](raw/).

**The core keeps its twelve promises in every test, never gave a wrong answer to a reference task, and is fast enough with the data in memory.** Three things are not good. Questions that spread through much of a large graph are refused. Small writes miss their limit, as in M3. And the first reads after a restart are slow.

| Question | Answer |
| --- | --- |
| Are I1 to I12 tested? | Yes, each by name (§1) |
| Did crashes, power cuts, or random histories show a fault in the final code? | No. 2,000 kills, 4,000 power cuts, and 2 million random steps, without a failure (§2) |
| Are the reference tasks right with 10 million edges? | **No answer was wrong.** But 44 of 155 questions got none, because they would look at or return too much (§3) |
| Gates S2 to S5, through MQL | Pass, by 5 times or more |
| Gate S8, a small write | **Fails:** 3.05 and 3.23 times a flush, and 3 is allowed |

It is still an experiment. There is no server, no login, and no second machine, and nobody but its authors has used it.

## 1. The twelve invariants

From plan §22.1. Each has more tests than are named here; these are the ones that would fail first.

| | What must hold | The test |
| --- | --- | --- |
| **I1** | Edges join nodes that exist, of types that the schema joins | `edges_need_ends_that_exist_and_fit`, `check_notices_every_kind_of_damage` ([`graph.rs`](../../crates/manjo-graph/tests/graph.rs)) |
| **I2** | The lists of edges are those of the edges | `random_damage_is_noticed_and_what_is_derived_can_be_made_again` ([`check.rs`](../../crates/manjo-graph/tests/check.rs)), `long_lists_are_kept_in_blocks` |
| **I3** | So are indexes and lists of nodes | The same, and `random_histories_agree_with_a_plain_model` |
| **I4** | Unique, required, and kinds | `random_histories_agree_with_a_model_on_which_error_comes_back` ([`constraints.rs`](../../crates/manjo-graph/tests/constraints.rs)), `random_migrations_agree_with_the_reference` |
| **I5** | The catalog refers to what is there | `check_notices_every_kind_of_damage` removes each kind of object once |
| **I6** | No ID is used twice | `a_failed_write_leaves_no_trace_and_uses_no_id`, `a_restore_begins_a_new_history` ([`backup.rs`](../../crates/manjo-engine/tests/backup.rs)), `an_import_continues_where_the_first_one_stopped` |
| **I7** | A commit happens whole, and stays | The suites of `manjo-faults` for kills, power cuts, and failing disks (§2) |
| **I8** | One request, one commit, one receipt | `an_answer_survives_a_restart_between_any_two_steps` ([`requests.rs`](../../crates/manjo-engine/tests/requests.rs)), `a_request_sent_many_times_at_once_runs_once` |
| **I9** | A read keeps the schema it began with | `a_reader_from_before_sees_nothing_of_a_migration` ([`migrate.rs`](../../crates/manjo-graph/tests/migrate.rs)), `a_snapshot_keeps_the_schema_it_had` |
| **I10** | A restored backup is the same database | `a_restored_copy_gives_the_same_answers`, `a_restored_copy_can_be_written_like_the_first` ([`backup.rs`](../../crates/manjo-engine/tests/backup.rs)) |
| **I11** | The engine answers like the reference | `the_engine_and_the_reference_agree` ([`compare.rs`](../../crates/manjo-faults/tests/compare.rs)), and every night with new seeds |
| **I12** | Nothing else changes data | `every_public_function_is_on_the_list`, `what_only_reads_changes_nothing` ([`ways_in.rs`](../../crates/manjo-engine/tests/ways_in.rs)), `only_the_listed_commands_change_a_database` ([`commands.rs`](../../crates/manjo/tests/commands.rs)) |

**The ways in, for I12.** In Rust: `write`, `write_once`, `write_tx`, `profile_and_commit`, `push`, and `migrate` change data or the schema. `lookup` leaves a note that a request will never happen, and `rebuild` makes derived entries again. `restore` and `import` only make new databases. As commands: `run`, `profile --commit`, `schema push`, `migrate apply`, `load`, and `check --rebuild-derived`. The tools for AI agents have none. The tests read these lists from the source and from `--help`, so a new way in fails them until somebody puts it on one side.

**I9 has a gap that is not one yet:** plans are not kept between requests, so there is no plan with an old epoch to bind again.

## 2. Faults, with the final code

| | On the final code | Failures |
| --- | --- | --- |
| Kills of a running program, on Windows: graph writes, migrations, documents, and documents while old receipts go | 500 of each | 0 |
| Power cuts, simulated: the same four | 1,000 of each | 0 |
| Random steps against `manjo-ref`, with 56,144 finished writes in which the power failed, 9,334 restores, and 5,361 moves by export | 2,036,080 | 0 |
| Kills of a backup, a restore, and an import | 300 of each | 0 |
| Power cuts of the same, on LazyFS | 180, 180, and 60 | 0 |
| Faults put into the code on purpose | 36 | All 36 found |

The kills of copies and the planted faults ran on the code of T19. Since then, the engine has got the usual cache for imports, a switch for quick repair that is off, and a way to print a profile as JSON. The failing disk calls and the changed bytes of a database file are in the ordinary tests, and in [`faults.md`](../storage/faults.md).

## 3. The reference tasks with 10 million edges

[RFC-0006 §5](../../rfcs/0006-gate-thresholds.md) asked for this once there is an engine. The inputs are the places of the small set, times a hundred, and were fixed before the first run. The right answers come from [`expected.mjs`](../../bench/tasks/expected.mjs), which uses no query language and no database.

**155 questions for the 27 tasks. None of the answers was wrong.** 110 were answered with the usual budgets, and 111 with larger ones: 2 million edges instead of 100,000, and 20 seconds instead of 10. The other 44 were refused, with the reason.

| | Tasks |
| --- | --- |
| Every question answered | 10: D1-01, D1-03, D1-04, D1-12, D1-13, D2-02, D2-06, D2-07, D2-09, D2-10 |
| Some answered | 12: D1-02, D1-05, D1-06, D1-07, D1-08, D1-09, D1-10, D1-11, D1-15, D2-01, D2-03, D2-04 |
| **None answered** | **5: D1-14, D2-05, D2-08, D2-11, D2-12** |

**Three things stand behind the refusals:**

- **The answer is too large.** `reach` returns at most 10,000 nodes. The most used service has 61,245 direct consumers, and 194,975 services depend on another one within six steps. Nobody reads such a list. But D1-09 only asks *how many* there are, and today that needs the whole list.
- **The way there is too long.** Lineage up to 10 datasets away passes 2 million edges from almost every start (D2-03, D2-05, D2-08). The made-up data is dense, with about 20 inputs for each job. Real lineage may be thinner; that is not known.
- **A search through a whole type finds little** (D1-14, D2-11, D2-12). The budget counts for each page, so a page that has to pass 100,000 edges before it finds a match is refused, and nothing says how to go on from there.

Some of the wide searches ran out of time before they ran out of edges. The disk was busy with other work, and little of the file was in memory. The same search from the same start, run a little later for D1-07, was refused for its edges. For D1-10 that was not shown.

**Corrected on 2027-01-02:** three of the 44 were not refused by ManjoDB. For one question each of D1-14, D1-15, and D2-11, the test program stopped after many pages, with the larger budgets. So 41 were refused, and nobody has read those three to the end. What the searches would need is now [measured](../large-graphs/), and there is a [plan](../../rfcs/large-graphs-plan.md). Since it was built, on the same day, 33 are refused, and two tasks answer none of their questions ([results](../../rfcs/large-graphs-plan.md#6-results)).

**What this means for gate P1.** It asks whether the tasks can be *written*, and all 27 can. RFC-0006 also wants the answers checked at this size, and does not say what a refusal counts. If a task had to answer at least one question here, 22 of 27 would pass, and 25 are needed. **So P1 is not decided by this,** and whoever decides it should know.

**What could be done:** a count without the list, an answer that may be cut and says so, and a way to go on after a page without matches. All three are changes to RFC-0002 and RFC-0007, and none is planned.

## 4. The gates through MQL

M3 measured the graph layer. These are whole requests: text in, rows out. 1 million nodes and 10 million edges (the D1 set, 3.5 GB), two runs of five rounds, the middle round. A laptop with an i5-1335U and WSL, and **not the reference machine** of the gate.

| | In MQL | p50 | p99 | Limit for p99 | |
| --- | --- | --- | --- | --- | --- |
| **S2** | One node by its key | 0.01 ms | 0.03 ms | 5 ms | Pass |
| **S3** | One hop, up to 100 rows | 0.03 to 0.04 ms | 0.22 to 0.29 ms | 10 ms | Pass |
| **S4** | Three hops, 5,000 to 10,000 edges examined | 7 to 9 ms | 12 to 17 ms | 100 ms | Pass |
| **S5** | Three hops, 50,000 to 100,000 edges examined | 58 to 72 ms | 109 to 146 ms | 1,000 ms | Pass |
| **S8** | A document that adds a node and two edges | 1.6 to 1.7 ms | 3.1 to 3.9 ms | 3 times a flush | **Fail:** 3.05 and 3.23 times |

- **S8 has not improved since M3.** It is close to its limit only because a flush is slow here, 1.0 to 1.2 ms at p99. In M3 this laptop gave about 2.8 times, and the reference machine 14 to 19, because a flush takes 0.05 ms there. Nothing in M4 made a write smaller, so it would fail there as clearly as before. Two earlier runs of this measurement gave 2.55 and 5.13.
- **A document is slower than the graph layer below it.** On this laptop, M3 traversed 10,000 edges in 0.4 ms, and the query here takes 7 to 9 ms for about 8,000. The two do not do the same: the query reads the record behind every edge, for its last condition, and visits a node once for each way to it. How much is MQL itself was not measured. The limits leave room for it.

**Path requests are not part of a gate, and one number stands out.**

| Up to 10,000 edges examined | p50 | p99 |
| --- | --- | --- |
| `shortest_path` that finds nothing | 2.4 to 2.8 ms | 4.8 to 7.6 ms |
| `reach`, which returns each node that it found | 69 to 83 ms | 123 to 150 ms |

The search is quick. The answer is not: thousands of nodes, each with its path and its properties, are put together as JSON. If S4 counted `reach`, it would fail. A person or an agent rarely wants thousands of results, but a program might.

**With nothing in memory,** as right after a start. RFC-0006 asks to report this and sets no limit. Few samples, one run after another:

| | p50 | Highest |
| --- | --- | --- |
| One node by its key | 0.4 to 0.6 ms | About 2 ms |
| One hop, up to 100 rows | 1.3 to 1.7 ms | About 18 ms |
| Three hops, up to 10,000 edges | 0.3 to 0.4 s | 0.5 to 0.7 s |
| `reach`, up to 10,000 edges | 1.1 s | 1.7 to 2.6 s |

Each node is read from another place of the file. While the starts for this test were being chosen, one read passed its deadline of 10 seconds.

## 5. Restarts, and whether to use quick repair

After a crash, redb reads the whole file before anybody can use it. With *quick repair*, each commit saves what that would work out. Measured on the same 3.5 GB, twice, in turn:

| | Off, as now | On |
| --- | --- | --- |
| A small write, mean | 2.2 and 2.9 ms | 7.1 and 7.8 ms |
| A small write, p99 | 6.8 and 14.4 ms | 20.9 and 23.0 ms |
| Opening after a crash, file in memory | 5.6 to 8.0 s | 0.01 s |
| Opening after a crash, file not in memory | 51 s (one sample) | Not measured |
| Opening after a proper stop | 0.01 to 0.05 s | 0.01 s |

**It stays off,** by the owner's decision of 2026-12-31. It makes every small write about three times slower, to save up to a minute after a crash. It also skips the reading of all data after a crash, which is what notices most damage ([`faults.md`](../storage/faults.md)). It is worth another look when a server has to be back within seconds.

## 6. Copies of a large database

The D1 set: 1 million nodes, 10 million edges, a database of 3.5 GB. On Linux in WSL, one run each.

| | Time | Memory at most | Size |
| --- | --- | --- | --- |
| `load`, beside other work | 22.7 min | 1.1 GB | 3.5 GB |
| `backup create` | 61 s | 1.7 GB | 1.4 GB |
| `backup verify --quick` | 7 s | 0.01 GB | |
| `backup restore`, with a full check | 60 s | 0.3 GB | 2.2 GB |
| `export` | 81 s | 1.1 GB | 1.5 GB |
| `import`, with the comparison at its end | 16.4 min | 1.2 GB | 3.5 GB |
| `check --full` | 12 s | 1.1 GB | |

- **Most of the memory is the cache,** 1 GiB by default. It does not grow with the data.
- **A restored database is smaller,** because its entries are written in order.
- An import took 33 minutes on another graph of this size, with a cache of 256 MB and beside other work. It uses the usual cache now.

## 7. What is not shown

- **The reference machine.** S2 to S5 pass by so much that another machine would hardly change it. S8 would fail there.
- **Many readers at once,** and long use. Sixteen threads write at once in a test, and nobody has run it for days.
- **Windows and speed.** All speeds are from Linux in WSL.
- **Real data.** Both applications are made up, and their proportions are guesses.
- **People.** Gate P2 to P4 of RFC-0006 are postponed, not passed.

## 8. To run it again

```sh
node bench/tasks/check.mjs medium --engine --release --only d1
manjo load target/datasets/d1-medium --data-dir <folder>
cargo run --release -p manjo-lab -- mql <folder> --plan plan.json --out results.json
cargo run --release -p manjo-lab -- mql <folder> --plan plan.json --cold yes
cargo run --release -p manjo-lab -- repair <folder> [--quick yes]
cargo run --release -p manjo-faults --bin crash -- kill --work mql --kills 1000
```
