# ManjoDB core: the grand implementation plan

**Status:** proposed, 2026-12-13. **Spec:** [`ManjoDB-Grand-Plan.md`](ManjoDB-Grand-Plan.md) (revision 4.18); section numbers below (§) refer to it. **Informed by:** every note in [`research/`](research/).

This plan says in what order the core gets built, what proves each step, and where it can change course. It does not restate the semantics: the spec owns them. It is not a task list either: each stage gets its own task-level plan when it starts (see [Plans to write](#10-plans-to-write)).

It carries no dates or durations. Nothing has been built yet to estimate from.

## 1. What "core" means here

The core is everything needed to **open a database directory from Rust, define a schema, run MQL reads and writes, survive crashes, and back up and restore it**.

| In the core | After the core (§25 M5–M6) |
| --- | --- |
| Data model, values, IDs, encodings | HTTP protocol v1, server, auth |
| MQL front end, IR, diagnostics, signatures | TypeScript client and schema DSL |
| Reference evaluator (permanent oracle) | Full CLI and shell, MCP, skills |
| Graph layer, catalog, constraints, indexes | Reference applications, docs site |
| Planner, executor, transactions, receipts, paths, budgets | Studio, other SDKs, embedded Node.js binding |
| Embedded Rust API, `check`, backup, restore, export, import | Replication and everything in §28 |

M1 and M4 still ship a thin `manjo` command (`validate`, `run`, `check`, `backup`), because the core has to be usable to be tested.

## 2. Rules that hold in every stage

1. **Correctness before speed.** Speed is not part of the bet (§1.2). The competitive note also shows that pointer-style adjacency is not new, so it is no differentiator by itself.
2. **The oracle comes first.** A feature exists in `manjo-ref` before it exists in the engine.
3. **One mutation pipeline** (§5.2). No importer, restore, or test helper writes around it.
4. **No custom page store, WAL, or consensus code** (§10.7, scaling note §5).
5. **The IR does not know the syntax** (§8.12). MQL may still lose its study.
6. **A test fails before the code that passes it.**
7. **Never claim what was not measured**, and never say "scales horizontally".

## 3. Architecture of the core

```mermaid
flowchart TD
  bin["manjo (thin CLI)"] --> engine
  engine["manjo-engine: planner, executor, transactions, receipts, paths, backup"] --> graph["manjo-graph: records, adjacency, indexes, catalog storage, constraints, check"]
  engine --> mql["manjo-mql: lexer, parser, binder, IR, diagnostics, signatures"]
  graph --> kv["KV trait + substrate adapters"]
  graph --> core
  mql --> core["manjo-core: IDs, values, encodings, comparisons, catalog model"]
  ref["manjo-ref: in-memory oracle"] --> mql
  ref --> core
```

| Crate | Exists today | Built in | Must not |
| --- | --- | --- | --- |
| `manjo-core` | placeholder | M0–M1 | Do I/O |
| `manjo-mql` | placeholder | M1 | Read data, or depend on storage |
| `manjo-ref` | placeholder | M1–M2 | Depend on `manjo-graph` or `manjo-engine` |
| `manjo-graph` | placeholder | M3 prototype, M4 | Know MQL syntax |
| `manjo-engine` | placeholder | M4 | Bypass the graph layer. It may use `manjo-ref` in tests only |
| `manjo` | prints its version | M1 onward | Hold logic that the library crates should own |

**Decisions this plan adds** (each goes into the named RFC):

- **The catalog model lives in `manjo-core`**, its storage in `manjo-graph`. The binder then binds against the same types for the oracle and the engine. (RFC-0003)
- **The oracle and the engine share only values, comparisons, the catalog model, and the front end.** A differential test cannot catch a bug in shared code, so those parts get hand-computed corpus rows and property tests of their own. Expansion, filtering flow, ordering, `distinct`, paging, and writes are implemented twice on purpose. (RFC-0002)
- **`manjo-core`, `manjo-mql`, and `manjo-ref` stay free of threads and filesystem access.** That keeps the in-browser playground (adoption note §8) possible as a later WebAssembly build.
- **Binding syntax is isolated in the parser.** If `name: Type` fails its study, the fallback `Type as name` (§8.15) changes the parser and its diagnostics, not the IR.

## 4. The stages

```mermaid
flowchart LR
  M0["M0 Contracts"] --> M1["M1 Language + oracle"]
  M0 --> M3["M3 Storage experiments"]
  M1 --> M2["M2 Product proof"]
  M3 --> GS{"G-STORAGE"}
  GS --> M4["M4 Durable engine"]
  M4 -->|"after paths (4g)"| AX["Agent experiment"]
  AX --> CD{"Core done: the rest of M4"}
  M2 --> AX
  AX --> GP{"G-PRODUCT, before v0.1"}
```

M1 and M3 run side by side: they share only the value encodings. M4 waits for G-STORAGE only. Since 2026-12-24 it no longer waits for G-PRODUCT: the project is for now an experiment, and evidence of demand is postponed (spec §25.2, §26).

**The agent experiment runs inside M4** (decided 2026-12-29). It only reads, so it needs waves 4a to 4e, paths (4g), and a small read-only connection. Waves 4f and 4h, and the rest of 4i, follow its result ([M4 plan](rfcs/m4-implementation-plan.md) §7).

### M0 — Contracts

**Question:** can the semantics be stated without ambiguity? The repository scaffold (RFC-0000) is in review as pull request #1.

| Work package | Delivers | Done when |
| --- | --- | --- |
| **M0.1** RFC-0001: model, IDs, values, encodings | Key families, big-endian IDs, format-version bytes, partition bits, log entry shape | The encodings are specified byte by byte |
| **M0.2** RFC-0002: MQL v0.1 | `spec/mql/mql.ebnf`, semantics, size limits, cursor contents | Every Appendix A case has one defined outcome |
| **M0.3** RFC-0003: schema document and catalog | `spec/schema-document.schema.json`, catalog model, migration step kinds | Every Appendix B3 scenario has a defined outcome |
| **M0.4** RFC-0004: transactions and fault model | Commit point, receipts, fence records, dry run | Every row of §11.3 names its test |
| **M0.5** RFC-0005: protocol v1 | Value tags and error shape (needed early by the corpus) | Shapes agreed; no server code |
| **M0.6** Corpus seed | A3 fixture as JSONL, Q1–Q9 and W1–W3 with expected rows computed by hand, `spec/errors.json` | The `spec` project's test, which today checks only the version file and that JSON parses, validates them in CI |

**Settle these in the RFCs.** They are gaps or traps found while planning:

| Issue | Why it matters | Proposed answer |
| --- | --- | --- |
| Revision 4.8 puts the node ID in the unique-index key, so that a document can swap two keys | The encoding and the error for an ambiguous `by` still need names | RFC-0001 and RFC-0002 |
| `reach` visits edges in ascending `EdgeId` order, but adjacency keys group by relationship type first | With several types, a plain scan gives the wrong witness path | Merge the per-type scans by `EdgeId` |
| `follow` checks the neighbor's type, and the adjacency value holds only its ID | One extra record read per edge | S2 measures storing the neighbor's type in the value |
| A dry run returns IDs that were never committed; a later write may give them to other objects | A caller could store an ID that means something else | Mark dry-run IDs as provisional in the receipt |

### M1 — Language and reference evaluator

**Question:** does MQL express the workloads, and can people and models learn it? No persistence, indexes, or performance work.

| Work package | Delivers | Done when |
| --- | --- | --- |
| **M1.1** Values and comparisons | The four value kinds and missing properties (§6.4), three-valued logic, numeric comparison (§8.5) | Property tests pass; the §8.5 truth table is a test |
| **M1.2** Catalog model and schema loading | Schema document → typed catalog | The D1, D2, and A3 schemas load; bad ones give typed errors |
| **M1.3** Lexer and parser | AST with byte spans; limits | Fuzzing finds no panic or unbounded recursion |
| **M1.4** Binder and IR | Name and type checks, endpoint pairs, output keys, query signatures | Every A4 diagnostic is reproduced with its span |
| **M1.5** Read evaluator | Scans, `follow`, filters, `distinct`, default order, keyset paging, budgets | Q1–Q9 pass |
| **M1.6** Write evaluator | All §8.9 steps, deferred checks, all-or-nothing, in-memory receipts | W1–W3 and the B3 cases that need no disk pass |
| **M1.7** Tooling | JSONL fixture loader, `manjo validate`, `manjo run --fixture` | A new user runs a query on sample data with one command (experiment A2) |
| **M1.8** Evaluation | Formative study (§C2), including `name: Type` against `Type as name`; LLM evaluation (§18.7) | Both reports published, with their limits |

### M2 — Product proof

**Question:** is there a product, against PostgreSQL and against building nothing?

| Work package | Delivers |
| --- | --- |
| **M2.1** Paths | `reach` and `shortest_path` on the oracle (§9.7), as [RFC-0007](rfcs/0007-paths.md) defines them |
| **M2.2** Workload data | Seeded generators and D1/D2 datasets at small and medium scale |
| **M2.3** Baselines | Tuned PostgreSQL (§23). Apache AGE and a Cypher/GQL engine for the language comparison; ArcadeDB as a second graph baseline (competitive note §6) |
| **M2.4** The alternative | The "MQL compiled to recursive SQL" spike (§1.5) |
| **M2.5** People | Interviews and pilots with 3–5 teams that own such data: license trust, running one more process, high availability, embedded use (experiment A3) |

M2.5 is the one part that code cannot do. It was postponed on 2026-12-24, and G-PRODUCT cannot pass without it.

### M3 — Storage experiments

**Done 2026-12-29:** redb, with adjacency in blocks and a checksum in each value ([results](research/storage/gate.md)). The table below is what was planned.

**Question:** which substrate and key layout, at what cost?

| Work package | Delivers | Done when |
| --- | --- | --- |
| **M3.1** KV trait | Ordered get, put, delete, range scan, read snapshot, write transaction | An in-memory implementation passes its contract tests |
| **M3.2** Two adapters | redb and LMDB first; RocksDB only if both fail | Both pass the same contract tests |
| **M3.3** Prototype graph layer | Records, adjacency, type membership | It loads the generated graphs |
| **M3.4** Fault harness | Kill at random points; drop un-fsynced writes; inject fsync and disk-full errors | It catches a deliberately broken commit |
| **M3.5** Experiments S1–S4 | Data for substrate, adjacency layout, write amplification, long readers (§10.6). S3 includes the commit log and receipts | Written up with raw results |

Two practical limits:

- The LMDB bindings open a database with an `unsafe` call, and the workspace forbids `unsafe`. The LMDB adapter therefore needs its own crate with its own lint settings.
- The power-loss simulator named in §11.3 (LazyFS) is a Linux filesystem. Those runs need Linux CI or a virtual machine, not the Windows development machine.

### M4 — Durable single-node engine

**Question:** do the invariants (§22.1) survive faults? Built in this order, each wave green before the next:

| Wave | Delivers | Proves |
| --- | --- | --- |
| **4a** Records | `manjo-graph` v1: nodes, edges, both adjacency directions, ID counters, format versions | I2, I6 |
| **4b** Catalog | Stored catalog, epochs, constraints, indexes, migrations with RESTRICT | I3–I5 |
| **4c** Writes | Single writer, write IR, deferred checks, **commit log**, `commit_seq` | I1, I7, I12 |
| **4d** Reads | Snapshot binding, planner (§9.4), pull executor, budgets, `explain` | I9, I11 |
| **4e** Differential testing | Random schema, graph, and query generator against the oracle, in CI and on a schedule | I11 |
| **4f** Retry safety | Receipts, fence records, retention, dry run | I8 |
| **4g** Paths | `reach`, `shortest_path`, hub refusal | Same results as the oracle |
| **4h** Operations | `check` (quick and full), online backup, restore, verify, logical export and import | I10 |
| **4i** API and CLI | `Database::open`, `query`, `write`, `read`, `write_tx` (§14.6); matching `manjo` commands | The D1 workflow runs end to end |

4e starts as soon as 4d answers its first query, and then never stops.

## 5. Keeping later stages open

The scaling note asks for cheap choices now that are costly to add later. Where each lands:

| Choice | Lands in |
| --- | --- |
| Logical changeset log `L/{commit_seq}` | RFC-0001; measured in S3; written from wave 4c |
| `commit_seq` in every result and receipt | RFC-0004; wave 4c |
| Top 12 ID bits reserved, zero | RFC-0001. Cannot be added later without renumbering |
| No clock or random functions in writes | RFC-0002 |
| Narrow KV trait | M3.1 |
| "Single writer" never visible in the API as an assumption | Waves 4c and 4i |

Not built in the core: replicas, consensus, sharding, or the distributed-substrate experiment (S5).

## 6. How it is tested

| Layer | Starts | Runs |
| --- | --- | --- |
| Unit and property tests (encodings, comparisons) | M1 | Every change |
| Corpus (`spec/corpus/`) | M0 | Every change |
| Fuzzing: parser, decoders, import | M1, M3 | Scheduled |
| Differential against the oracle | 4e | Small run on every change; long run scheduled |
| Randomized histories (writes, migrations, crashes, restores) | 4c | Scheduled |
| Process-crash and power-loss suites | M3 | Scheduled; release gate |
| Lifecycle regressions (Appendix B3) | M1, completed in M4 | Release gate |
| Benchmarks, LDBC datasets included | M2 | On demand, with published method |

Every randomized failure saves its seed and data directory, then becomes a fixed test.

## 7. Gates

The full thresholds are in §26. They are proposals to fix in M0, **before** any data is collected.

| Gate | Proceed if | If not |
| --- | --- | --- |
| **G-PRODUCT** (before v0.1; no longer blocks M4) | The reference tasks are expressible; people and models are not materially worse with MQL than with the alternatives; fewer invalid states or less code than PostgreSQL; two pilot teams would run it | MQL fails → redesign or adopt a GQL subset. Extra process refused → embedded first. PostgreSQL matches and nobody will run it → **stop or narrow** |
| **G-STORAGE** (after M3) | Crash and power-loss suites pass; latency and write cost acceptable; hubs cost in proportion to edges read | Switch substrate or layout |
| **Core done** (after M4) | I1–I12 tested; crash, power-loss, and lifecycle suites green; backup → restore → equivalence green; every supported platform in CI | No server work until green, except the read-only connection of the agent experiment |

One product question belongs to G-PRODUCT: the adoption note proposes the **embedded** graph for TypeScript and Rust apps as a second beachhead. If pilots want it, the Node.js binding moves ahead of the server in the post-core order.

## 8. Risks

| Risk | Sign | Response |
| --- | --- | --- |
| **No sustainable owner** (the biggest, per both market notes) | One person, no funding decision | Decide a model at G-PRODUCT; keep the scope small; never gate backup or correctness |
| MQL loses the study | Direction or multiplicity errors | The IR survives; swap the front end |
| M4 grows without end | A wave adds features | Each wave ships only what §25.3 lists |
| Oracle and engine share a wrong assumption | Differential tests always pass, users disagree | Hand-computed corpus; review of shared code |
| Substrate loses data under faults | M3 harness | That is what M3 is for; switch |
| Specialist gaps (recovery, fault testing) | Unexplained failures in the harness | Lean on the substrate; get outside review before 1.0 |
| Legal commitments unsettled | Outside contributors arrive | Legal review, DCO, and trademark policy before accepting contributions (experiment A5) |

## 9. What to do first

1. Merge pull request #1.
2. Write RFC-0001 and RFC-0002, including the four issues in M0. Everything else waits on these two.
3. Turn the A3 fixture and its hand-computed results into `spec/corpus/`.
4. Plan M1 task by task, and start on values and comparisons.
5. Look for pilot teams when the project is meant for others (postponed 2026-12-24). Their lead time is longer than any code here.

## 10. Plans to write

One task-level plan per row, written when the stage starts, so it can use what the previous one taught.

| Plan | Covers | Written when |
| --- | --- | --- |
| P1 | M0 RFCs and corpus | Now |
| P2 | M1.1–M1.4 front end | RFC-0001 to 0003 accepted |
| P3 | M1.5–M1.8 oracle and evaluation | P2 done |
| P4 | M3 storage experiments: [plan](rfcs/m3-implementation-plan.md) | RFC-0001 and 0004 accepted |
| P5 | M2 product proof | M1 oracle passes the corpus |
| P6 | M4 waves 4a–4d: [plan](rfcs/m4-implementation-plan.md) | G-STORAGE passed |
| P7 | M4 waves 4e–4i | 4d answers its first query |
| P8 | The agent experiment, with its pass mark | The engine answers paths (4g), before the first run |
