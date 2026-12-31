# RFC-0001: Data model, IDs, values, and encodings

**Date:** 2026-12-13. **Status:** accepted 2026-12-13; §6.2 amended the same day, adding the undeclared flag to relationship types ([RFC-0003](0003-schema-document-and-catalog.md) needs it). Amended 2026-12-28 after experiment S2 (§14): checksums (§5) and adjacency blocks (§6.5). Amended 2026-12-30 (§14): the timeline (§6.1), index IDs (§6.2), and the size of a log entry (§6.4). **Milestone:** M0 (M0.1 in [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md)).
**Builds on:** plan §6, §10.2, §10.3, §12, and §28 ([`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md)).

## 1. Motivation and scope

Every crate from `manjo-core` to `manjo-graph` needs to agree on what an ID, a value, and a stored record look like. This RFC fixes them to the byte, so that the storage experiments (M3) measure one well-defined layout.

The layout was a candidate until G-STORAGE, and experiment S2 changed it. **It is frozen for v0.1 since 2026-12-29,** with the additions named in §14.

**Non-goals:** choosing the substrate; MQL semantics (RFC-0002); the schema document (RFC-0003); commit, receipts, and retention behaviour (RFC-0004); wire values (RFC-0005).

## 2. Model

As plan §6: a directed property multigraph. A node has one node type, fixed at creation. An edge has one relationship type, a source, and a target. A property is present with a value, or missing. There is no stored null.

## 3. Identifiers

### 3.1 Node and edge IDs

`NodeId` and `EdgeId` are distinct 64-bit unsigned types.

| Bits | Field | Value |
| --- | --- | --- |
| 63–52 | partition | 0. A nonzero partition is a decode error until sharding exists |
| 51–0 | counter | 1 to 2^52 − 1. 0 is never allocated |

- Nodes and edges have separate counters. IDs are never reused, including IDs of objects created and removed in one document.
- An exhausted counter fails the write. It never wraps.
- A write that does not commit, a dry run included, does not advance the stored counter.

### 3.2 Catalog IDs

A `CatalogId` is a 32-bit unsigned integer from **one counter shared by every kind of catalog object**, starting at 1. A node type ID therefore can never be mistaken for a property ID that happens to match. Catalog IDs are never reused.

### 3.3 Commit sequence

`commit_seq` is a 64-bit unsigned integer, starting at 1. It advances once per committed transaction that appends a log entry (write documents and catalog migrations). Dry runs, receipt fences, and pruning do not advance it.

## 4. Values

| Kind | Tag | Stored payload |
| --- | --- | --- |
| Boolean | `01` | 1 byte, `00` or `01` |
| Int | `02` | 8 bytes, two's complement, big-endian |
| Float | `03` | 8 bytes, IEEE 754 binary64, big-endian |
| String | `04` | `u32` byte length, then UTF-8 |

- Floats are finite. −0.0 is written as +0.0.
- Strings are stored byte-exact, at most 65,536 bytes (configurable, plan §6.4).
- Tag `00` and tags above `04` are unused. Later kinds (timestamps, bytes, lists, vectors) take new tags.

## 5. Encoding rules

- All integers are **big-endian**, so byte order equals numeric order.
- Every stored value (the right-hand side of a key) starts with a **record version byte**, `01`. An unknown version is an error, never a guess. Keys carry no version byte; the key layout is versioned once, by `format` (§6.1).
- Every stored value ends with a **checksum**: the CRC-32C of its key followed by the value, as a big-endian `u32`. Every read checks it, and a wrong one is a `corrupt` error. The key is part of it, so a value under the wrong key is refused too. The one exception is the metadata value `format`, which any version must be able to read. The sections below leave the checksum out.
- A **name** is a `u16` byte length followed by UTF-8.
- **Decoders are strict.** A truncated field, trailing bytes, an unknown tag or version, a Boolean other than `00`/`01`, a non-finite Float, −0.0, invalid UTF-8, or unsorted or repeated properties is a `corrupt` error. A decoder checks each length against the remaining bytes before it allocates.
- Native Rust struct layout is never written.

## 6. Keyspace

One ordered keyspace. The first key byte selects the family.

| Byte | Family | Key after the first byte | Value after the version byte |
| --- | --- | --- | --- |
| `01` | Metadata | name, as raw ASCII | §6.1 |
| `02` | Catalog | `u8` kind, `u32` catalog ID | §6.2 |
| `03` | Node | `u64` node ID | `u32` node type, property block |
| `04` | Edge | `u64` edge ID | `u32` relationship type, `u64` source, `u64` target, property block |
| `05` | Adjacency block | `u64` node, `u8` direction, `u32` relationship type, `u64` last edge | §6.5 |
| `06` | Type membership | `u32` node type, `u64` node | empty |
| `07` | Index | `u32` index ID, ordered value (§7), `u64` node | empty |
| `08` | Degree counter | reserved; S2 found no need for it (§14) | |
| `09` | Receipt | 16-byte request ID | §6.3 |
| `0A` | Commit log | `u64` commit sequence | §6.4 |
| `0B` | Statistics | reserved until S2 | |

**Adjacency.** Direction is `00` (out) or `01` (in). Every edge has two ends, each in a block, written in the same transaction as its record. A self-loop has both, on the same node. A prefix of (node, direction, type) yields edges in `EdgeId` order, which is MQL's default order. A traversal over **several** relationship types must merge the per-type scans by edge ID; reading them one after another gives the wrong witness path (plan §9.7).

**Property block.** A `u16` count, then entries:

| Entry | Bytes | Order |
| --- | --- | --- |
| Declared property | `00`, `u32` property ID, value tag, payload | First, by property ID |
| Undeclared property (types with `undeclared: "allow"`) | `01`, name, value tag, payload | After all declared, by name bytes |

The count has 16 bits, so an object has at most 65,535 properties. A write that would exceed it fails. A property that the type declares is never stored as an undeclared one.

Declared properties are stored by ID, so renaming one changes only the catalog. Declaring a property that already exists undeclared is a validating migration that rewrites the records that hold it.

### 6.1 Metadata

| Name | Content |
| --- | --- |
| `format` | `u32`. 1. A store with 0 is a prototype, and is refused |
| `database_uuid` | 16 bytes. A restore keeps it |
| `timeline_id` | 16 random bytes. Made with the database, and **made anew by every restore** |
| `next_node_id`, `next_edge_id` | `u64`, the next unallocated ID |
| `next_catalog_id` | `u32` |
| `catalog_epoch` | `u64` |
| `commit_seq` | `u64`, the latest committed; 0 in an empty database |
| `log_floor` | `u64`, the oldest log entry still kept |
| `receipt_floor` | `u64`, the millisecond time at or before which request IDs are refused (added with [RFC-0004](0004-transactions-receipts-faults.md)) |

**The timeline.** After a restore, the database gives out `commit_seq` values again that other commits had before. So a commit is named by its timeline **and** its `commit_seq`. A program that follows the log and finds another timeline than the one it knows starts over from a full copy. A restore makes a new one, moves both ID counters ahead by 2^32, and begins the log after the last commit ([RFC-0008](0008-backup-and-export.md) §4).

### 6.2 Catalog objects

| Kind | Object | Fields |
| --- | --- | --- |
| `01` | Node type | name, `u8` allows undeclared |
| `02` | Relationship type | name, `u8` allows undeclared, `u8` parallel rule (0 = allowed) |
| `03` | Property | `u32` owner type, name, value tag, `u8` optional |
| `04` | Endpoint pair | `u32` relationship type, `u32` from type, `u32` to type |
| `05` | Index | `u32` property, `u8` unique |
| `06` | Migration record | `u32` number, 32-byte checksum, `u64` epoch it produced |

**An index has an ID of its own,** from the shared counter, and index entries (family `07`) carry that ID, not the property's. An index that is dropped and made again gets a new ID, so it never meets old entries. The same holds for an index that becomes unique, or stops being unique: no step changes an index, so it is dropped and made again ([RFC-0003](0003-schema-document-and-catalog.md) §4.2).

### 6.3 Receipts

`u8` state (1 committed, 2 fence), 32-byte request fingerprint, principal (name), `u64` commit sequence, `i64` commit time in UTC milliseconds, `u32` body length, body. A fence has a zero fingerprint, sequence, and body length. RFC-0004 defines the fingerprint and the body.

### 6.4 Commit log

`16`-byte request ID, principal (name), `i64` commit time, `u64` catalog epoch, `u32` change count, then changes. Each change is a `u8` operation, then:

| Operation | Followed by |
| --- | --- |
| `01` put node, `03` put edge, `05` put catalog object | the object's full key and value, each with a `u32` length |
| `02` delete node, `04` delete edge, `06` delete catalog object | the object's key, with a `u32` length |

- Values in the log are without their own checksum; the log entry has one.
- The entry records **final state, not statements**, so a consumer never re-plans a query.
- Each object appears at most once, ordered by key. An object created and removed in one document does not appear.
- **A log entry is at most 256 MiB** (268,435,456 bytes, without its key and checksum). A transaction that would need more fails with `budget_exceeded`, and changes nothing. In practice this concerns migrations: a write document changes at most 10,000 objects.
- The entry of a migration carries the epoch that the migration produced.
- A consumer applies one entry as one transaction. Adjacency, type membership, and index entries are derived, so they are not logged.

### 6.5 Adjacency blocks

The edges of one (node, direction, type) are a list in `EdgeId` order, cut into blocks. A block's value is 1 to **250** entries of `u64` edge and `u64` neighbor.

- **The open block** has `ff ff ff ff ff ff ff ff` in place of the last edge, so its key comes last. A new edge has the highest ID, so its end goes there. No edge has that ID (§3.1).
- **At 250 entries** the block is written under the ID of its last edge, and the open block is removed.
- **An edge is found** in the first block whose key is at or after its ID.
- **Removing an edge** rewrites its block. Its key stays, even if its last edge is gone. An empty block is removed. A nearly empty one stays, and is not joined with the next.
- 250 entries, with the version byte and the checksum, take 4,005 bytes: under one 4 KiB page.

## 7. Ordered values in index keys

Index keys need byte order to equal value order. An index covers one declared kind, so no tag is stored.

| Kind | Ordered encoding |
| --- | --- |
| Boolean | `00` or `01` |
| Int | 8 bytes big-endian with the sign bit inverted |
| Float | The IEEE bits; if negative invert all bits, otherwise set the sign bit |
| String | UTF-8 with each `00` byte written as `00 FF`, ended by `00 00` |

The string form is self-delimiting and keeps code-point order, including strings containing NUL and strings that prefix one another.

**Unique indexes use the same key as equality indexes**, with the node ID in it (plan §12). Constraints are checked at the end of the document, so two nodes may briefly hold one value. At that check, a unique index must hold at most one node per value. Before it, a `by` step that matches two nodes fails (plan §8.9).

**Size limit.** An indexed or unique value must encode to **at most 480 bytes**; a longer one fails the write with `value_too_long_for_index`. Some substrates limit keys to 511 bytes, and the longest key here has 493. Unindexed strings keep the 64 KiB limit.

## 8. Examples

Node 1 of the Appendix A3 fixture (George, age 30), with node type ID 1 and property IDs 3 (`name`) and 4 (`age`):

```text
key    03 00 00 00 00 00 00 00 01
value  01                                   version
       00 00 00 01                          node type 1
       00 02                                two properties
       00 00 00 00 03 04 00 00 00 06 47 65 6f 72 67 65     name = "George"
       00 00 00 00 04 02 00 00 00 00 00 00 00 1e           age = 30
```

Edge 7, George → Alice, type ID 2, `since` (property ID 5) = 2025:

```text
record key    04 00 00 00 00 00 00 00 07
record value  01 00 00 00 02 00 00 00 00 00 00 00 01 00 00 00 00 00 00 00 02
              00 01 00 00 00 00 05 02 00 00 00 00 00 00 07 e9
out block     05 00 00 00 00 00 00 00 01 00 00 00 00 02 ff ff ff ff ff ff ff ff  →  01 00 00 00 00 00 00 00 07 00 00 00 00 00 00 00 02
in block      05 00 00 00 00 00 00 00 02 01 00 00 00 02 ff ff ff ff ff ff ff ff  →  01 00 00 00 00 00 00 00 07 00 00 00 00 00 00 00 01
```

A timeline, with its checksum:

```text
key    01 74 69 6d 65 6c 69 6e 65 5f 69 64                      timeline_id
value  01 3f 9a 0c 5d e1 7b 42 68 8d 01 c2 f4 a6 57 3b e9       version, 16 random bytes
       30 12 ad dd                                              checksum
```

Index 6, on property 3 (`name`), unique:

```text
key    02 05 00 00 00 06
value  01 00 00 00 03 01                                        version, property 3, unique
       d4 b7 04 d8                                              checksum
```

The same index as a change in the log, 21 bytes:

```text
05                                                              put catalog object
00 00 00 06 02 05 00 00 00 06                                   its key
00 00 00 06 01 00 00 00 03 01                                   its value, without the checksum
```

Ordered values: Int −1 is `7f ff ff ff ff ff ff ff`; Float −1.5 is `40 07 ff ff ff ff ff ff`; the string `a` followed by NUL is `61 00 ff 00 00`. In index 6, `"George"` on node 1 is `07 00 00 00 06 47 65 6f 72 67 65 00 00 00 00 00 00 00 00 00 01`.

## 9. Failure modes

| Failure | Result |
| --- | --- |
| Malformed or unknown bytes | `corrupt`; the decoder never panics or over-allocates |
| Counter exhausted | The write fails; nothing is stored |
| Indexed value over 480 bytes | The write fails with `value_too_long_for_index` |
| A log entry over 256 MiB | The write fails with `budget_exceeded`; nothing is stored |
| An object with over 65,535 properties | The same |
| `format` unknown to the binary | The database is not opened |

## 10. Compatibility

Before 1.0, a layout change bumps `format` and is crossed by export and import (plan §17.5). New value kinds and catalog kinds take unused tags; an older binary rejects them as `corrupt`, so adding one also bumps `format`.

## 11. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| One keyspace with a family byte | A substrate table per family | Table features differ between substrates. An adapter may still map families to tables |
| Undeclared names stored inline | Intern every name as a catalog object | A data write would then change the catalog |
| One shared catalog ID counter | A counter per kind | A wrong-kind ID could match a real object |
| Changeset log | Statement log | A replica could re-plan and reach a different result (scaling note §4) |
| Adjacency blocks | One entry per edge | Scans were 70 to 80 times slower, files 40% larger, and writes no cheaper (§14) |
| Escaped, terminated strings in keys | Length-prefixed strings | A length prefix sorts by length first |

## 12. Test plan

For `manjo-core` (M1.1) and `manjo-graph` (M3.3):

- Round-trip property tests for every record and value.
- Ordering property tests: for random pairs, byte order of the ordered encoding equals value order. A throwaway script checked this for Int, Float, and String on 200,000 random pairs each on 2026-12-13.
- The §8 examples as exact-byte tests.
- Fuzzing of every decoder.

## 13. Open questions

| Question | Settled by |
| --- | --- |
| Is 480 bytes enough for business keys? The alternative is hashing long values and re-checking the record | This review |
| Do records need their own checksum, or does the substrate's cover it (plan §11.3)? | Settled: they do ([faults](../research/storage/faults.md)) |
| Should adjacency values also hold the neighbor's type, saving a record read per edge? | Settled: not now. For a relationship type with one endpoint pair, the schema already says it |
| Should long strings move out of the record? | S2 |
| What does a large changeset cost as a single value? | Settled: memory of 3.5 to 6 times its size, so it is limited ([entries](../research/storage/entries.md)) |

## 14. Changes

- **2026-12-28, after experiment S2** ([layouts](../research/storage/layouts.md)). Values have a checksum. Adjacency is stored in blocks rather than one entry per edge. There are no degree counters: counting 100,000 edges in blocks takes about 0.05 ms. `format` stays 0, because the layout is not frozen before G-STORAGE.
- **2026-12-29, G-STORAGE.** The key layout and the value formats are frozen for v0.1, on redb. `format` becomes 1 with the first engine that stores the catalog (§6.2), because a store without one cannot be read by itself. A store with `format` 0 is a prototype and is not carried over.
- **2026-12-29, what may still be added.** The owner allows the additions of task T2 in the [M4 plan](m4-implementation-plan.md) before `format` becomes 1: a timeline ID for a restored database, an ID for each index in the catalog, and a limit on the size of a migration's log entry. How nodes, edges, properties, and values are stored does not change.
- **2026-12-30, the additions of task T2** (accepted by the owner the same day). A timeline ID (§6.1), a clear rule for index IDs (§6.2), and a limit of 256 MiB on a log entry (§6.4), after measuring [what large migrations cost](../research/storage/entries.md). With these, the list of what may still be added is done. From `format` 1 on, any change to the bytes needs a new `format`.
- **2026-12-30, `format` is 1** (M4, T3): the schema is stored. The rule for index IDs in §6.2 is corrected. It had said that an index keeps its ID when it becomes unique, but RFC-0003 has no step that changes an index.
- **2026-12-30, two consequences written down** (M4, T4), with no change to the bytes: how many properties an object can have (§6), and that a declared property is never stored as undeclared.
