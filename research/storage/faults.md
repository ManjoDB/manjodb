# What redb and LMDB do when things go wrong

Results of M3 tasks T4, T6, and T7, December 2026. redb 5.0.1 and LMDB 0.9.70, through ManjoDB's own adapters. The tests are in `crates/manjo-faults`.

**Neither library lost a committed write to a kill, a power cut, or a failing disk.** Neither notices damaged bytes during ordinary reads, so ManjoDB has to.

## The table of RFC-0004 §9

| Fault | redb | LMDB |
| --- | --- | --- |
| Process killed | Nothing lost: 1,500 kills on Windows, 1,500 on Linux | The same |
| Power cut | Nothing lost: 1,000 cuts on LazyFS, 5,400 simulated | Nothing lost: 1,000 cuts on LazyFS |
| Failed flush | The commit is uncertain, or refused if it came earlier. No more writes until reopened. Reads show the last commit, or fail | The commit is uncertain. No more reads or writes until reopened |
| Disk full before the commit | The write is refused and reads go on, but **no more writes until reopened** | Cannot happen: LMDB writes only while committing. Its own size limit is refused cleanly, and writes go on |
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
| The library panics or the program dies | 19 | 0 | 0 | 4 |
| **The last commit is gone**, the rest is whole | 0 | 0 | 130 | 0 |

- "Nobody notices" is damage to what cannot be worked out again from other data, such as receipts and the details of log entries.
- After a crash, redb takes damage in its newest commit for an unfinished one, and goes back to the commit before. It does not say so. LMDB was not tested after a crash.
- The share of harmless flips depends on how much old data a file still holds. It says nothing about quality.

## Answer to the open question of RFC-0001

**Records need a checksum of their own.** RFC-0004 promises that damage is never decoded as data, and neither library keeps that promise. A checksum of the key and the value, checked at every read, would catch a changed record. It would not catch a record that has vanished, nor stop LMDB from crashing on a damaged page.

Its cost in speed and space is to be measured in T11, before the layout is frozen.

## Problems found and fixed in the adapters

- redb refused for ever a file whose creation was interrupted. LMDB did the same when the disk was full during its first write. Both now make a new file under another name, and rename it when it is complete.
- LMDB never flushed its folder, so a power cut could have lost the name of a new file. redb skipped it if it was killed at the wrong moment. Both now do so at every opening.

## Limits

- LazyFS drops what was not flushed, and does not reorder it. Only redb also had the harsher simulation, so the two were not tested equally hard.
- Whether a new file's name survives was not tested, only that the calls are made.
- Power cuts and failing calls were tested in WSL, on ext4.
