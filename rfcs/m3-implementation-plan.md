# M3 implementation plan: storage experiments

**Date:** 2026-12-24. **Status:** proposed. **Plan:** M3 in [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md), and §10, §11.3, and §22.3 of the [spec](../ManjoDB-Grand-Plan.md). **Contracts:** RFC-0001 (key layout), RFC-0004 §9 (faults), [RFC-0006](0006-gate-thresholds.md) §3 (pass marks).

**Question:** which storage library, and which key layout, at what cost?

**Two candidates:** redb 5.0.1 and LMDB (through heed 0.23.1). RocksDB is tried only if both fail. The first test is whether each survives faults. Speed is measured only for a candidate that does.

Each task is test-first and ends with `pnpm check` passing. A task that finds a gap in a contract amends the RFC in the same change.

**Two sets of names.** The spec calls its experiments S1 to S4, and RFC-0006 calls its measures S1 to S12. Here they are *experiment 1–4* and *gate S1–S12*.

## 1. What can run where

| | Windows (this laptop) | Ubuntu in WSL (same laptop) | CI | A rented Linux machine |
| --- | --- | --- | --- | --- |
| Contract tests, both adapters | Yes | Yes | Yes | |
| Random kills | Yes | Yes | A short run | Gate S1 may use it |
| Power cuts and disk errors | redb only, simulated | **Yes** | redb simulated; LazyFS as a separate job | |
| Speed, for choosing and tuning | | **Yes**, provisional | No: too noisy | |
| Speed, for the gate | No | No | No | **Yes** |

- The gate's reference machine is Linux on ext4 with 4 processors, 16 GiB, and a local NVMe disk. WSL here has 7 GiB and a virtual disk, so **its numbers cannot decide the gate**. They can show that a layout is clearly better, and catch problems before paying for a machine.
- GitHub's free Linux machines match the processors and memory (4 and 16 GB), but have a 14 GB disk of unstated kind and share hardware. They are the fallback if no machine is rented, and RFC-0006 would need a dated change to accept them.
- WSL still needs `cmake`, `libfuse3-dev`, and a Rust toolchain with `cargo`, and `user_allow_other` in `/etc/fuse.conf`.
- The laptop has under 50 GB free. Databases are built one at a time and deleted.

## 2. What is already known

From the libraries' documentation, and to be tested rather than trusted:

| | redb | LMDB |
| --- | --- | --- |
| Faults can be injected | From inside: the storage layer can be replaced, so a power cut can be simulated exactly, on any system | From outside only |
| After a failed flush | Refuses everything until reopened (`PreviousIo`), which is the fail-stop that RFC-0004 asks for. Tested in T2 | Carries on, by its source code. The adapter stops it instead. T7 has to test that with a real failure |
| Damaged pages | Each page has a checksum, but normal reads do not check it. They may give wrong answers, panic, or loop forever | No page checksums (0.9.70 has none in its source). The file is mapped into memory, so damage can harm the whole process |
| Longest key | No limit that matters here | 511 bytes. The longest key of RFC-0001 is 493 |
| Database size | Grows | Has a fixed maximum. Raising it needs a moment with no reader and no writer, which a running server would have to arrange |
| Building | Rust only | Needs a C compiler |
| `unsafe` code | None in the adapter | Opening a database is `unsafe`, because another process could change the file under it |

RFC-0004 promises that damaged data is **never decoded as data**. Neither library does that alone during a read, so T7 has to settle whether each ManjoDB record needs its own checksum (an open question of RFC-0001).

redb 5 is a major version, about three weeks old at the time of writing. If a fault looks like a new bug, repeat it on 4.x before judging.

## 3. Tasks

- [x] **T1. The storage interface** (M3.1) in `manjo-graph`: `get`, `put`, `delete`, ordered range scans, read snapshots, and one write transaction with a durable `commit`. Errors tell apart disk full, failed flush, damaged data, and "reopen first". An in-memory version comes with it. *Done when* a contract test suite, written against the interface, passes on it. The suite covers order, snapshots that do not see later commits, aborts that leave nothing, reading one's own writes, and random histories against a plain map.
- [x] **T2. redb adapter** (M3.2) in its own crate. *Done when* it passes the same suite, and again after closing and reopening, on Windows and Linux. It is `crates/manjo-store-redb`.
- [x] **T3. LMDB adapter** (M3.2) in its own crate, the only one that may use `unsafe`, with a stated reason at each use. `crates/manjo-store-lmdb` passes on Windows and Linux. It uses LMDB 0.9.70. *Done when* it passes the same suite, reaches its size limit without damage, and can then be made larger.
- [x] **T4. Kill harness** (M3.4). A child process writes and reports each commit. The parent kills it at a random moment, reopens the database, and checks that every reported commit is there and nothing half-done is. *Done when* it **catches two adapters broken on purpose**: one that reports before it commits, and one that splits a commit in two. Then 500 kills of each candidate pass.
  - *Done on Windows* with `crates/manjo-faults`: 1,500 kills of each, no committed data lost.
  - *Linux too*, in WSL: another 1,500 of each. LMDB opens so fast there that only 8 of its kills came while it was opening.
  - *Found:* redb refuses a file whose creation was interrupted. The adapter now makes a new file under another name and renames it when it is complete.
  - *Not shown:* that a commit is flushed. After a kill, the operating system still writes what the process gave it, so only T6 can show that.
- [x] **T5. Prototype graph layer** (M3.3): node and edge records, adjacency in both directions, type membership, one unique index, ID counters, receipts, and the commit log, in the bytes of RFC-0001. It includes `check`, which verifies invariants I1 to I3 and I6 to I8. *Done when* the examples of RFC-0001 §8 match byte for byte, decoders survive arbitrary bytes, it loads the adversarial and small datasets, and neighbors match `manjo-ref`.
  - *Done* in `manjo-graph`, with `manjo-lab` to load datasets. CI loads the adversarial sets into both stores; the small ones were loaded by hand on Windows.
  - *Left for M4:* storing the schema, enforcing required properties and kinds, and fences. RFC-0001 §6.2 gives an index an ID of its own, but the catalog in `manjo-core` does not, so the property's ID stands for it.
- [x] **T6. Power cuts** (M3.4). LazyFS drops unflushed writes and tears single ones, for both candidates. For redb there is also an exact simulation that keeps any subset of unflushed writes, which LazyFS cannot do. *Done when* the broken adapters of T4 are caught here too, and 100 cuts of each candidate have been checked with `check`.
  - *Done for redb, simulated:* `crash power` kept every committed write through 5,400 cuts, with any mix of unflushed 512-byte pieces surviving. It notices a disk that ignores every flush, or every second one. CI runs 300 cuts.
  - *Done for both on LazyFS 0.3.1,* in WSL: 1,000 cuts of each, half of them on a real graph checked with `check` and against the same commits in memory. No committed data was lost. The adapters of T4 are caught, and so is a redb that never flushes, which 300 kills did not show.
  - *LazyFS itself was tested first.* It loses what was not flushed, keeps what was, honors `O_DSYNC`, which LMDB relies on, and memory maps work on it.
  - *Not shown by any test:* that a new file's name survives, because LazyFS passes names on at once. Both adapters now flush the folder at every opening, which was confirmed by watching the calls.
  - These tests need LazyFS, so CI does not run them. `crates/manjo-faults/tests/lazyfs.rs` says how to.
- [x] **T7. Disk errors and damage** (M3.4). Fail a flush, a write, and a file growth, each at every point of a commit, and fill the disk. Flip bits in copies. *Done when* the table of RFC-0004 §9 is filled in for both candidates from tests, and the question of record checksums is answered.
  - *Done.* The table and the numbers are in [`research/storage/faults.md`](../research/storage/faults.md). CI fails every ninth call.
  - *Answer:* records need a checksum of their own. Its cost is measured in T11.
- [x] **T8. Decision point.** A candidate that lost a reported commit, or kept half of one, is **out**, whatever its speed. If both are out, stop and plan RocksDB.
  - *Neither is out.* Both go on to the measurements.
  - *Provisional choice, by the owner on 2026-12-28: redb.* It is fast enough by a wide margin, it can find damage in its file, and it needs no unsafe code here. LMDB reads 1.4 to 2.6 times faster.
  - *What would change it,* written down before T10 and T12 have results: redb fails a gate that LMDB passes, for speed on the medium graph (S2 to S5), import (S10), steady writes (S9), or file growth with long readers (S12). S8 is too close to call in WSL, so it is decided in T13.
- [x] **T9. Measuring tools:** a loader for the generated datasets, graphs for the shapes the gate needs (hubs of 10² to 10⁶ edges, and nodes with many edges of other types), and a runner that records p50, p95, and p99 with the machine, versions, and seed. *Done when* two runs of one measurement agree within a stated spread.
  - *Done* in `manjo-lab`: `shapes`, `measure`, and `compare`. Two runs of five rounds were compared for each store in WSL, on 100,000 nodes and 1.2 million edges.
  - *Spread:* for reads, the median agrees within 10% and p99 within 1.7 times. For writes, every figure agrees within 1.7 times. A smaller difference between two results says nothing.
- [x] **T10. Experiment 1, substrate:** the surviving candidates on the same graphs, for lookups, hops, traversals, small writes, and import (gate S2 to S5, S8, S10).
  - *Done* in WSL, in [`research/storage/speed.md`](../research/storage/speed.md). redb passed S2 to S8 and S10 on the medium graph and the shapes, except that S8 was too close to call on the shapes. **The provisional choice of redb stands.**
- [x] **T11. Experiment 2, key layout:** one key for each edge against packed blocks; degree counters or none; the neighbor's type in the adjacency entry or not (gate S6, S7); a checksum in each record or none. The simple layout stays unless another is clearly better.
  - *Done,* in [`research/storage/layouts.md`](../research/storage/layouts.md). Blocks of 250 edges are clearly better, so they replace one key for each edge. Every value has a checksum. No degree counters, and no neighbor's type.
- [x] **T12. Experiments 3 and 4:** bytes written for each change, with and without receipts and the commit log; file growth with long readers; the steady rate of 100 writes per second (gate S9, S11, S12).
  - *Done.* A small write puts about 100 KB on the disk, and 17 KB less without receipts and the log. The rest is in [`research/storage/gate.md`](../research/storage/gate.md).
- [x] **T13. The gate.** Run gate S1 (10,000 kills and 1,000 power cuts) and S2 to S12 on the reference machine. *Done when* a report with raw results is in `research/`, RFC-0001 has a frozen key layout, the losing adapter is deleted, and the owner has decided G-STORAGE.
  - *Measured,* on GitHub's Linux machines with a local NVMe disk, so nothing was rented. redb passes all but S8. LMDB fails S8 too. The report is [`research/storage/gate.md`](../research/storage/gate.md).
  - *Decided by the owner on 2026-12-29:* go on with redb, with S8 recorded as failed ([RFC-0006 §5](0006-gate-thresholds.md)). The layout is frozen, and the LMDB adapter is deleted. It is in the git history up to commit `f5aa6ed`.

T1 to T8 need no rented machine. They answer the question that matters most: does it lose data?

## 4. Long runs

These are set by the pass marks, and only the last step needs them in full:

- Gate S9 takes one hour, and S12 two: one with long readers and one without.
- Gate S11 asks for disk use after 24 hours at 100 writes per second. The runner writes the same 8.6 million receipts as fast as it can instead of waiting a day, and the report says so.
- 10,000 kills run in parallel and can be continued after a stop.

Everyday tests stay short: CI runs a few dozen kills with a fixed seed, and any failure saves its seed and a copy of the database.

## 5. Limits to state in the report

- LazyFS drops or tears unflushed writes. It does not reorder them the way a real disk may. Only redb gets the stronger simulation, so **the two are not tested equally hard**. The report must not read that as a difference in quality.
- A simulated power cut says nothing about a disk that lies about flushing.
- Results on Windows and macOS file systems are contract tests and kills only.
- The datasets are made up.

## 6. Decisions for the owner

| Question | Recommendation |
| --- | --- |
| Where do the gate's speed numbers come from? | *Settled:* GitHub's hosted Linux machines, when they have a local NVMe disk. WSL numbers are provisional |
| May the missing packages be installed in WSL? | *Settled:* yes. They are installed |
| Is a 24-hour wait replaced by writing the same amount faster? | *Settled:* yes. The pass mark is about disk use, and the report says how it was done |
