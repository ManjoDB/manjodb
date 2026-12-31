# What redb and LMDB do when things go wrong

Results of M3 tasks T4, T6, and T7, December 2026. redb 5.0.1 and LMDB 0.9.70, through ManjoDB's own adapters. The tests are in `crates/manjo-faults`.

**Neither library lost a committed write to a kill, a power cut, or a failing disk.** Neither notices damaged bytes during ordinary reads, so ManjoDB has to.

## The table of RFC-0004 §9

| Fault | redb | LMDB |
| --- | --- | --- |
| Process killed | Nothing lost: 1,500 kills on Windows, 1,500 on Linux | The same |
| Power cut | Nothing lost: 1,000 cuts on LazyFS, 5,400 simulated | Nothing lost: 1,000 cuts on LazyFS |
| Failed flush | The commit is uncertain, or refused if it came earlier. No more writes until reopened. Reads show the last commit, or fail | The commit is uncertain. No more reads or writes until reopened |
| Disk full before the commit | The write is refused, but **no more writes until reopened**, and no reads of what is not in memory. Solved since; see [below](#in-a-program-that-goes-on-running) | Cannot happen: LMDB writes only while committing. Its own size limit is refused cleanly, and writes go on |
| Any other error while committing | As a failed flush | As a failed flush |
| Damaged bytes | Mostly **not noticed** by reads. All noticed by a full check, which also runs when opening after a crash | Mostly **not noticed**, and some crash the program |

Every disk call was made to fail, one at a time, in each of six ways: 4,176 failures for redb and 708 for LMDB. LMDB makes fewer, larger calls, so the numbers do not compare the two.

## Damaged bytes

One bit was flipped in each of 2,000 copies of a small graph, always in a byte that was not zero.

| Outcome | redb | redb, full check | redb, after a crash | LMDB |
| --- | --- | --- | --- | --- |
| Nothing in use changed | 267 | 202 | 272 | 829 |
| The library notices | 4 | 1,798 | 1,598 | 4 |
| ManjoDB's decoders notice | 72 | 0 | 0 | 61 |
| Read as good, `check` notices | 739 | 0 | 0 | 498 |
| **Read as good, nobody notices** | 899 | 0 | 0 | 604 |
| The library panics or the program dies (none since M4) | 19 | 0 | 0 | 4 |
| **The last commit is gone**, the rest is whole | 0 | 0 | 130 | 0 |

- "Nobody notices" is damage to what cannot be worked out again from other data, such as receipts and the details of log entries.
- After a crash, redb takes damage in its newest commit for an unfinished one, and goes back to the commit before. It does not say so. LMDB was not tested after a crash.
- The share of harmless flips depends on how much old data a file still holds. It says nothing about quality.

## In a program that goes on running

Added 2026-12-30 (M4, T1). The tests above end by opening the store again. A program cannot stop for that, so the redb adapter now deals with it, and the same tests run through it in one process.

**A disk that is really full.** `crash full` fills a disk of 100 MB, reads, frees the space, and writes again.

| | Full before a commit | Reads while full | Writes once there is space |
| --- | --- | --- | --- |
| With the adapter, but not reserving space, on ext4 | 0 of 3: each commit "may have happened" | Not tested | None until reopened |
| With the adapter, on ext4 | 10 of 10 | 10 of 10 | 10 of 10; in 2 or 3, an old snapshot had to go first |
| With the adapter, on tmpfs | 10 of 10 | 10 of 10 | 10 of 10; in 2 or 3, an old snapshot had to go first |

- **Why it must reserve.** Linux lets a file grow without having space for it. The disk then turns out to be full in the middle of a commit. The adapter reserves the space when the file grows.
- **M3 was wrong about reads.** It reported that reads go on after a full disk. By its source code, redb then refuses every read that needs the disk; the test database was small enough to be all in memory.
- **The price:** redb doubles a small file when it grows, and the disk now really gives that space away. A database can therefore take up to twice the space of its data, as it always did on Windows, and it counts a disk as full earlier.

**Every disk call made to fail** in each of six ways, on Linux: 1,956 failed calls, and the store did nothing wrong. When space could not be reserved, or the file could not grow, the same process went on afterwards. If the disk fails at a write that had its space, the result is uncertain, as before.

**One bit flipped** in each of 2,000 copies: **no program ended.** What used to be a panic is now reported as damage, and writes stop.

**Not tested:** a full disk on Windows and macOS with a real disk. On Windows the same path is tested with simulated storage. macOS reserves nothing, so there a full disk can still stop writes until the program opens the store again. xfs and btrfs were not at hand.

**How long reopening takes** when the store was not closed, as after a crash, or after a disk that became full during a commit. Measured in WSL, on ext4; the last column is one run after another with the file out of memory.

| Database | File in memory | File not in memory |
| --- | --- | --- |
| 20,000 nodes, 0.42 million edges, 0.14 GB | 0.06 s | Not measured |
| 100,000 nodes, 1.2 million edges, 0.31 GB | 0.2 s | Not measured |
| 1 million nodes, 10 million edges, 2.6 GB | 3.4 to 5.6 s | 36 to 37 s |

A store that was closed properly opens in a few milliseconds. The time grows with the file, because redb reads all of it, and it depends on the disk. Nobody can read or write meanwhile. `manjo-lab reopen <folder>` repeats the measurement in memory.

redb can avoid this with *quick repair*: each commit then also saves what the repair works out. By its documentation, commits are slower and recovery is almost instant. It also no longer reads all data after a crash, which is what notices most damage in the table above. ManjoDB does not use it: it makes a small write about three times slower ([measured in M4](../core/report.md)).

## Write documents and their receipts

Added 2026-12-30 (M4, T9). The tests above write through the graph layer. These send MQL to the engine, like a client that remembers every answer. Some requests are refused, some change nothing, and some change hundreds of objects. After each kill or cut:

- `check` finds nothing wrong;
- every request that was answered has exactly the receipt that the client saw, and every refused one has none;
- the last requests are sent again, and get the same receipts;
- every stored byte is the same as in a database in memory that got the same requests, except the random IDs of the database and the commit that made its schema.

| | Requests | After a commit that was not reported | Failures |
| --- | --- | --- | --- |
| 1,000 kills, on Windows | 10,928 | 462 | 0 |
| 300 power cuts, on LazyFS | 3,099 | 2 | 0 |

A client that is answered before the commit, and a disk that is never flushed, were both noticed at once.

```sh
cargo run --release -p manjo-faults --bin crash -- kill --work mql --kills 1000
```

## Answer to the open question of RFC-0001

**Records need a checksum of their own.** RFC-0004 promises that damage is never decoded as data, and neither library keeps that promise. A checksum of the key and the value, checked at every read, would catch a changed record. It would not catch a record that has vanished, nor stop LMDB from crashing on a damaged page.

They now have one. What it costs and catches is in [`layouts.md`](layouts.md).

## Problems found and fixed in the adapters

- redb refused for ever a file whose creation was interrupted. LMDB did the same when the disk was full during its first write. Both now make a new file under another name, and rename it when it is complete.
- LMDB never flushed its folder, so a power cut could have lost the name of a new file. redb skipped it if it was killed at the wrong moment. Both now do so at every opening.

## Limits

- LazyFS drops what was not flushed, and does not reorder it. Only redb also had the harsher simulation, so the two were not tested equally hard.
- Whether a new file's name survives was not tested, only that the calls are made.
- Power cuts and failing calls were tested in WSL, on ext4.
