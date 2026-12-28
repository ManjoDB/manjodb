# How fast redb and LMDB are

Results of M3 task T10, 2026-12-28. redb 5.0.1 and LMDB 0.9.70, through the same graph layer (`manjo-graph`). The raw results are in [`raw/`](raw/), and `manjo-lab` made them.

**redb passed every gate measured here, so the provisional choice stands.** LMDB is faster at traversals, and slower at small writes. Nothing here decides a gate: that needs the reference machine (T13).

## The medium graph

1 million nodes and 10 million edges: the dependency-impact dataset. Each figure is p99, from two runs of three rounds.

| Gate | redb | LMDB | Limit |
| --- | --- | --- | --- |
| S2, look up one node by key | 4.8 and 4.9 µs | 5.3 and 4.1 µs | 5 ms |
| S3, one hop, up to 100 results | 41 and 48 µs | 42 and 41 µs | 10 ms |
| S4, 10,000 edges examined | 3.0 and 3.2 ms | 1.7 and 1.9 ms | 100 ms |
| S5, 100,000 edges examined | 28 and 30 ms | 20 and 18 ms | 1 s |
| S8, small write against one flush | 2.5 and 2.9 times | **3.8 and 3.6 times** | 3 times |
| S10, import, one run | 21.0 min | 19.6 min | 30 min |

- The median small write took 0.83 and 0.93 ms with redb, and 1.28 and 1.20 ms with LMDB. LMDB flushes twice for each commit.
- After the import, redb took 4.3 GB on the disk and LMDB 4.0 GB. That includes the commit log, which holds each record a second time.
- Both write far more than they keep. When redb had read 91% of the data, it had written 80 GB. LMDB had written 41 GB at 54%. T12 measures this properly.

## Hubs and mixed nodes

100,000 nodes and 1.2 million edges, with two runs of five rounds.

| Gate | redb | LMDB | Limit |
| --- | --- | --- | --- |
| S6, time per edge at 100,000 edges, against 100 | 1.04 and 1.01 times | 0.99 and 0.99 times | 2 times |
| S7, a filtered hop among 100,000 other edges, against 100 | 1.04 and 1.02 times | 0.96 and 1.01 times | 1.5 times |

A redb scan takes about 0.11 µs for each edge, and an LMDB scan about 0.04 µs. On this smaller graph S8 was too close to call: 2.6 and 3.2 times for redb, 3.3 and 3.3 for LMDB.

## How far to trust this

- **The machine is not the reference one.** It is WSL2 on Windows, with 7.6 GB of memory for Linux and a virtual disk. The gate asks for Linux with 16 GB and a local NVMe disk.
- Two runs of one store differ by up to 1.2 times for redb and 1.5 times for LMDB on the medium graph. A smaller difference between the stores says nothing.
- The cache was warm. Results with a cold cache are still to be reported.
- The operations call the graph layer directly. MQL adds its own cost.
