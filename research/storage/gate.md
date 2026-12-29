# The storage gate: results

G-STORAGE of [RFC-0006 §3](../../rfcs/0006-gate-thresholds.md), measured on 2026-12-28 and 29 (M3 tasks T12 and T13). redb 5.0.1 and LMDB 0.9.70, with the layout of [`layouts.md`](layouts.md). The raw results are in [`raw/gate/`](raw/gate/).

**redb passes 11 of the 12 measures and fails S8, the speed of small writes. LMDB fails S8 as badly.** The owner decides whether to go on: a failed measure is recorded, not edited.

| ID | Measure | redb | Passes when | |
| --- | --- | --- | --- | --- |
| **S1** | Kills and power cuts, `check` after each | 10,000 kills and 1,000 cuts, twice: nothing lost | No violation | Pass |
| **S2** | Look up one node, p99 | 5.3 and 5.2 µs | 5 ms | Pass |
| **S3** | One hop, p99 | 47 and 45 µs | 10 ms | Pass |
| **S4** | 10,000 edges examined, p99 | 1.8 and 1.7 ms | 100 ms | Pass |
| **S5** | 100,000 edges examined, p99 | 19 and 15 ms | 1 s | Pass |
| **S6** | Time per edge at degree 100,000, against 100 | 0.56 and 0.56 times | 2 times | Pass |
| **S7** | A filtered hop among 100,000 other edges, against 100 | 1.01 and 1.00 times | 1.5 times | Pass |
| **S8** | Small write, p99, against p99 of one flush | **18.7 and 14.0 times** | 3 times | **Fail** |
| **S9** | 100 writes per second for an hour | The queue emptied in every minute, and never held more than 1 | It does not grow | Pass |
| **S10** | Import of the medium graph, one run | 9.5 min | 30 min | Pass |
| **S11** | Receipts and log: added commit time, and disk use in a day | 21 and 18% of the mean; 3.9 GiB | 25%; 20 GiB | Pass |
| **S12** | File after an hour with a long reader, against without | 713 MB against 593 MB: 1.2 times | 2 times | Pass |

## The machine

GitHub's hosted Linux runners, by [`storage-gate.yml`](../../.github/workflows/storage-gate.yml): 4 processors (Intel Xeon 6975P-C), 15.7 GB of memory, ext4, and an "Amazon EC2 NVMe Instance Storage" disk. GitHub hands out several kinds of machine, and a job stops at once on one without a local disk.

- **Write barriers were turned on.** GitHub turns them off, and a flush may then return before the disk has the data.
- The root file system lies on a device-mapper snapshot, a layer that the reference setup does not have.
- S1 ran there and in WSL. On the runner, stores open so fast that only 58 of the 11,000 interruptions came while one was opening. In WSL, 1,406 did.
- S2 to S8, S10, and S11 come from one machine, S9 and S12 from two more of the same kind.

## S8

Both stores on one machine, taking turns, with the medium graph. Two runs of five rounds.

| | redb | LMDB |
| --- | --- | --- |
| Small write, median | 0.29 and 0.28 ms | 0.27 and 0.25 ms |
| Small write, p99 | 0.98 and 1.03 ms | 0.89 and 0.89 ms |
| p99, against p99 of a flush | 20.7 and 13.3 times | 18.0 and 18.2 times |
| Import, one run | 9.5 min | 9.2 min |
| Traverse 100,000 edges, p99 | 17 and 15 ms | 13 and 13 ms |

- **Why it passed in WSL:** a flush there takes 0.8 ms at p99, and here 0.05 ms. The slower the flush, the less the rest of the commit shows.
- **What the rest is:** one node and two edges touch about ten places in the store: records, blocks, the type entry, the receipt, the log, and counters. Both libraries write whole pages for each, about 100 KB in all.
- Two different libraries come out alike. That suggests the cost lies in what is stored, and not in the library. It was not measured separately.
- **What it means in use:** 99% of small writes take about a millisecond or less, and at 100 a second the queue emptied in every minute of an hour.

## The provisional choice

The plan named redb on 2026-12-28, unless it failed a gate that LMDB passes. **It did not.** LMDB takes 4 to 34% less time to read, by the medians: a lookup takes 2.2 µs against 3.3. With the first layout, it took about 45% less for long traversals, and now 4 or 5%.

## Not measured

- **A cold cache.** RFC-0006 asks for those results to be reported, though they are not gated.
- S9, S11, and S12 with LMDB on this machine. In WSL, receipts and the log added 6% to its mean commit.
- Power cuts on a real disk. [`faults.md`](faults.md) says what the simulations leave out.
