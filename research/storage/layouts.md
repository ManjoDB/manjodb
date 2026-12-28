# How to store the ends of edges

Results of M3 task T11 (experiment S2), 2026-12-28, on redb 5.0.1 in WSL.

**Two changes to RFC-0001: the ends of edges go into blocks of up to 250, and every value has a checksum.** Together they make traversals 3.6 times faster and files 16% smaller than the first layout, which had neither.

## Layouts compared

These ran on bare keys and values, beside the graph layer, with 50,000 nodes and about 720,000 edges. Each figure is a median, from two runs. `manjo-lab layouts` makes them.

| | One entry per edge | Blocks of 32 | Blocks of 250 | Blocks of 500 |
| --- | --- | --- | --- | --- |
| Hub of 100,000, for each edge | 91 and 91 ns | 3.7 and 3.6 ns | 1.1 and 1.2 ns | 0.8 and 0.8 ns |
| A filtered hop of 100 edges | 8.3 and 8.4 µs | 0.8 and 0.7 µs | 0.6 and 0.5 µs | 0.7 and 0.5 µs |
| Count 100,000 edges | 9.0 and 9.1 ms | 0.31 and 0.31 ms | 0.05 and 0.05 ms | 0.03 and 0.03 ms |
| Add 2 edges | 0.71 and 0.77 ms | 0.75 and 0.98 ms | 0.69 and 0.69 ms | 0.59 and 0.85 ms |
| Remove 2 edges of the hub | 0.60 and 0.77 ms | 0.80 and 1.08 ms | 0.83 and 0.67 ms | 0.63 and 0.67 ms |
| Written for each of these commits | 69 to 77 KB | 68 to 75 KB | 63 to 73 KB | 65 to 73 KB |
| File | 159 MB | 116 MB | 112 MB | 112 MB |

- **Why 250:** with its checksum, a block still fits in one 4 KiB page. 500 is only a little faster to read, and would not fit.
- **Writes are no dearer.** redb writes about 70 KB for a small commit in any layout.
- **Degree counters** made loading 70 to 90% slower, and are not needed: counting a block is quick.
- **The neighbor's type** beside each neighbor added 5% to the file. For a relationship type with one endpoint pair, the schema already says it. It can be added later if a measurement asks for it.

## The whole graph layer

The same graph as in [`speed.md`](speed.md): 100,000 nodes and 1.2 million edges. Medians of two runs.

| | First layout | With checksums | With checksums and blocks |
| --- | --- | --- | --- |
| Look up one node | 1.6 and 1.5 µs | 1.6 and 1.7 µs | 1.6 and 1.8 µs |
| Traverse 100,000 edges | 15.6 and 15.7 ms | 18.5 and 18.0 ms | **4.3 and 4.3 ms** |
| Hub of 100,000, for each edge | 0.11 and 0.12 µs | 0.14 and 0.14 µs | **0.01 and 0.01 µs** |
| Small write | 1.19 and 0.83 ms | 1.06 and 1.06 ms | 1.03 and 1.04 ms |
| Load all of it, one run | 62 s | 65 s | **47 s** |
| On the disk | 353 MB | 380 MB | **298 MB** |

A checksum alone makes scans about 20% slower. In blocks, one checksum covers up to 250 edges.

## What the checksums catch

One bit was flipped in each of 2,000 copies of a small redb store, as in [`faults.md`](faults.md), and then everything was read.

| Outcome | redb | LMDB |
| --- | --- | --- |
| Nothing in use changed | 260 | 848 |
| Noticed when the data is read | 1,702 | 1,108 |
| Something is missing or extra; only `check` notices | 21 | 30 |
| The library notices | 1 | 4 |
| The library panics, or the program dies | 16 | 10 |
| **Nobody notices** | **0** | **0** |

A checksum cannot show that an entry has vanished: that is what `check` is for. It also cannot stop LMDB from crashing, or redb from going back one commit when its file is damaged after a crash (152 of 2,000).

The new layout also came through 750 kills and 300 power cuts of each store, on a graph, with nothing lost.

## Limits

- Nearly empty blocks are not joined. A node that loses most of its edges, a few from each block, stays slower to scan than a new one.
- WSL, a warm cache, and one graph. See [`speed.md`](speed.md).
