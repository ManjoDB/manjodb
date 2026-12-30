# What a large migration costs

Results of M4 task T2, 2026-12-30. They answer the open question of [RFC-0001](../../rfcs/0001-model-ids-values-encodings.md) §13: what does a large changeset cost as a single value?

**A migration of a million small objects works, in about 6 seconds. The limit has to be on bytes, because memory follows the size of the log entry and not the number of objects.**

A migration is one transaction, and everything it changes goes into one log entry, which is one value in the store. The test sets a new property on every node, as filling a new property does, once with the log and once without.

| Objects | Average text | Log entry | Time | Time without the log | Memory | Memory without the log | Reading the entry |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 10,000 | 50 B | 1.3 MB | 0.13 s | 0.05 s | 5 MB | 4 MB | under 0.01 s |
| 100,000 | 50 B | 13 MB | 0.53 s | 0.48 s | 73 MB | 53 MB | 0.01 s |
| 300,000 | 50 B | 39 MB | 2.0 s | 1.3 s | 226 MB | 161 MB | 0.07 s |
| 1,000,000 | 50 B | 130 MB | 6.4 s | 4.2 s | 669 MB | 537 MB | 0.17 s |
| 2,000,000 | 50 B | 259 MB | 15 s | 11 s | 958 MB | 1,076 MB | 0.22 s |
| 10,000 | 5 KB | 51 MB | 0.9 s | 0.4 s | 253 MB | 132 MB | 0.01 s |
| 50,000 | 5 KB | 254 MB | 12 s | 4.1 s | 898 MB | 607 MB | 0.09 s |
| 200,000 | 5 KB | about 1 GB | Did not finish within a minute, making the nodes included | | | | |

- **Nothing breaks at some size.** Time and memory grow with the bytes. redb itself takes values of up to 3 GiB.
- **Most of the memory is not the log's.** The transaction also remembers how each object was before, to know what changed.
- **All other writers wait** until a migration is done.

## What follows from it

- **A log entry holds at most 256 MiB** (268,435,456 bytes). At that size, a migration needs about 1 GB of memory.
- **A migration changes at most 1,000,000 objects by default.** The steps below confirm it.
- **A larger change takes several steps:** declare the property optional, fill it with ordinary writes, a few thousand objects at a time, and then make it required.

## What each kind of step costs

Added with task T6, the same day. A type with 1,000,000 nodes, without edges:

| Step | Time | Memory |
| --- | --- | --- |
| Check a value that is required | 1.2 s | Hardly any |
| Build a unique index | 3.2 s | 101 MB |
| Drop the index | 2.0 s | Hardly any |
| Drop a property from every node | 7.0 s | 622 MB |
| Drop the type with its nodes | 5.5 s | 109 MB |

With 100,000 nodes, each step takes under 0.7 s.

- **A migration examines at most 10,000,000 objects by default.** Going by these numbers, that is 10 to 30 seconds. It reads them a thousand at a time, so memory does not grow with them.
- **A step on a relationship type reads all edges,** because there is no list of the edges of a type.
- There is no time limit unless the caller sets one.

## Limits of the test

One run of each size, in WSL on one laptop with 8 GB for Linux. Memory is the most the process used beyond what it had before the transaction, redb's cache included. The nodes had no index and no edges.

To repeat it: `manjo-lab entries redb --objects 1000000 --text 100`, and `manjo-lab steps redb --objects 1000000`. Memory is shown on Linux only.
