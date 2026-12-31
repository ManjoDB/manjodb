# RFC-0008: Backup, restore, export, and import

**Date:** 2026-12-31. **Status:** accepted 2026-12-31. **Milestone:** M4 (T16 in the [plan](m4-implementation-plan.md); T18 and T19 build it).
**Builds on:** plan §16.4 and §17 ([`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md)), [RFC-0001](0001-model-ids-values-encodings.md), [RFC-0003](0003-schema-document-and-catalog.md), and [RFC-0004](0004-transactions-receipts-faults.md).

## 1. Motivation and scope

Two copies of a database, for two purposes:

| | Backup | Export |
| --- | --- | --- |
| For | Getting this database back after a loss | Moving to another version or program, and reading by people |
| Holds | Every stored entry but the log | The schema, the migrations, and the objects |
| Keeps | IDs, receipts, floors, epoch | IDs, epoch, migrations |
| Works across storage formats | No | **Yes** |

**Non-goals:** backing up only what changed; going back to any moment between two backups; encryption; schedules and rotation; importing CSV or data without IDs (plan §16.2); copying the folder while a program uses it, which stays unsupported.

## 2. What both have in common

- **From one snapshot.** Writers go on meanwhile. The store keeps the pages of that snapshot, so the database file can grow while a backup runs.
- **Into a new folder:** one that is not there, is empty, or holds only what an interrupted attempt of the same kind left.
- **`manifest.json` is written last.** It gets its name only after every other file was flushed. **A folder without it is not a copy.**
- **Nothing is written to the database.** If the disk with the copy fills up, the copy fails, and the database is as it was.
- **A folder holds all data in the clear.** On Linux it gets the access rights of the database's folder. A hash shows damage, and not who made the copy.

### The manifest

```json
{
  "kind": "backup",
  "format": 1,
  "storage_format": 1,
  "database_id": "0198c2f4-7b1a-4cc3-9d1e-5a7b3c9e2f10",
  "timeline_id": "6f1c0a52-3d7e-4b18-8c2a-90b4e7d1f633",
  "commit_seq": 9042,
  "catalog_epoch": 14,
  "taken_at_ms": 1790000000000,
  "engine": "0.1.0",
  "counts": {"nodes": {"Service": 950000}, "edges": {"DEPENDS_ON": 9100000}},
  "files": {"entries.bin": {"bytes": 1006632960, "sha256": "…"}},
  "checksum": "sha256:…"
}
```

`checksum` is made as for a migration file (RFC-0003 §4.1). The file has exactly one form, and any other bytes are refused, so a change of a single byte shows.

## 3. Backup

**`entries.bin`** begins with the 8 bytes `MANJOBAK` and a `u32` format, 1. Then come the entries of the snapshot in key order: `u16` key length, key, `u32` value length, value. The value is as stored, with its own checksum.

- **Every value is read and its checksum compared** while the backup is made. If one is wrong, there is no backup, and the error is `corrupt`. Otherwise a good old backup might be thrown away for a bad new one.
- **The commit log is left out,** and `log_floor` becomes `commit_seq + 1`. It tells consumers what changed on a timeline, and a restored database is on another one (RFC-0001 §6.1).
- **Receipts are in it,** so that a client that sends an old write again after a restore still gets its receipt.
- Adjacency, type membership, and index entries are in it too. A backup is a copy, and repairs nothing.

**Measured** on 1 million nodes and 10 million edges, in WSL with the file in memory: 959 MB in 11 seconds. With the log it was 1,416 MB in 16 seconds, right after loading, when the log is at its largest. The database file has 2.6 GB.

## 4. Restore

1. Read the manifest, and refuse a kind, format, or storage format that this version does not know.
2. Write the entries into a new database file named `restoring.redb`, and compare the size and the hash of what was read.
3. Give it a **new timeline ID**, and move both ID counters ahead (below).
4. Run the full check (T17), and compare the counts, the epoch, and `commit_seq` with the manifest.
5. Rename the file to `data.redb`. **Only now can the folder be opened as a database.**

An interrupted restore leaves a folder that no program opens. Restoring into it again starts over.

**What was committed after the backup is gone,** although clients were told that it had happened. Three things follow:

| What a client still has | After the restore |
| --- | --- |
| **A request ID** of a lost write | It may run again, which is right: its effect is gone. `lookup` says `not_committed` |
| **A cursor** | `invalid_cursor`. The timeline becomes part of what a cursor must match (RFC-0002 §5.3), so nobody mixes pages of two histories |
| **The ID of a lost object** | `not_found`, and never another object: both counters move ahead by 2^32. Without that, the next new object would get the ID of a lost one, and whoever wrote that ID down would silently mean another thing |

IDs have 52 bits, so there is room for a million restores. Their size in the file does not depend on their value.

A restored database has the same database ID. Two copies in use at the same time drift apart, and nothing in ManjoDB brings them together.

## 5. Verify

`verify` restores into a temporary folder, does all of §4, and removes it. It needs as much space as a restore. `--quick` only compares the hashes and the checksums of the values, which shows damage of the copy but not a mistake in the data.

**A backup that was never verified is a hope.** The command that makes one says so, and can do both with `--verify`.

## 6. Export

| File | Content |
| --- | --- |
| `schema.json` | The schema document (RFC-0003 §3) |
| `migrations.json` | The epoch, and the number, checksum, and epoch of each applied migration |
| `data.jsonl` | A line with both ID counters, then each node by ID, then each edge by ID |
| `manifest.json` | §2, with `"kind": "export"` |

`data.jsonl` is what `manjo-ref` reads already, so `manjo run --fixture <export>` can query an export without a database. Values are wire values (RFC-0005 §2).

**The same data always gives the same bytes** in the first three files: object keys in a fixed order, properties by name, no spaces, `\n` at each end of a line. The manifest differs, because it holds the time.

**Not in it:** receipts, the log, and the timeline. Stop the programs that write before moving a database this way. A write that is sent again after the move would run twice.

## 7. Import of an export

- **Into a new folder only.** While it runs, the file is named `importing.redb`, as in §4.
- **Through the normal write path,** in chunks of 5,000 objects in the order of the file, each a commit with all checks. The IDs are those of the file, and must rise.
- **It can go on after an interruption.** What is in the database is then always the beginning of the file, so the counters say where to go on. The folder also holds the hash of the manifest, and another export is refused there. This replaces the chunk IDs of RFC-0004 §7 for this kind of import; those stay for plan §16.2.
- **At the end** the counters, the epoch, and the migration records are set as in the export, so that the next migration file still fits. The log of the import is removed, because it is not the history of the data. Then the new database is exported once more, to nowhere, and must give the same hashes and counts. Only then the file gets its name.
- **A wrong line** stops it with the number of the line.
- It keeps the database ID and gets a new timeline. The counters do not move ahead: an import continues a database that was stopped, and does not go back in time.

## 8. Commands

```sh
manjo backup create <new-folder> --data-dir <folder> [--verify]
manjo backup verify <backup> [--quick]
manjo backup restore <backup> --to <new-folder>
manjo export <new-folder> --data-dir <folder>
manjo import --from-export <export> --data-dir <new-folder>
```

One program at a time can open a database, and there is no server yet. So the commands work while no other program has it open. A Rust program that has it open calls `Database::backup` and goes on writing.

## 9. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| Our own file of entries | A copy of redb's file | Quicker. But it needs that version of redb, carries damage along that nothing has read, and copies free pages: 2.6 GB instead of 1 |
| Leave the log out | Keep it | Up to half as much again, for consumers that have to start over anyway |
| Leave derived entries in | Make them again on restore | Half the size. But a mistake in making them would hide in every restore, and the full check compares them now |
| Refuse to back up damage | Back up what can be read | Somebody finds out on the day the backup is needed |
| Move the counters ahead | Go on where the backup ends | IDs that others wrote down would come to mean other objects |
| Cursors end with a restore | They go on | Pages of two histories in one list, without a sign |
| A file gets its name last | A folder gets its name last | Renaming a folder fails on Windows while any program looks into it |
| No compression | zstd | One more dependency, and any tool can compress the file afterwards |

## 10. Test plan

- **Equivalence (I10):** back up, restore, full check, and the whole corpus gives equal answers. The same after export and import.
- **Export, import, export:** the same bytes, on random data with every kind of value and name.
- **While writes go on:** a backup holds exactly one state, with sixteen threads writing.
- **300 kills during a backup, 300 during a restore, 300 during an import.** Nothing incomplete passes for complete, and an import that goes on ends in the same database.
- **2,000 changed bytes,** in every file of a backup and of an export: each is noticed.
- **A full disk** during a backup leaves the database as it was.
- **After a restore:** an old cursor is refused, an old receipt is given again, and no new object has an ID that was used after the backup.
- Backup, restore, and time go into the random comparison (T13).

## 11. Questions, settled on acceptance

The owner accepted each recommendation.

| Question | Recommendation |
| --- | --- |
| Our own format, or a copy of redb's file? | **Our own** (§9) |
| May the change log be missing after a restore? | **Yes** |
| May IDs jump ahead after a restore, so that lost ones never mean something else? The first new node might then be number 4,295,967,297 | **Yes.** It looks odd and prevents a silent mistake |
| Must cursors from before a restore be refused? | **Yes** |
| Does a full verification have to need the space of a restore? | **Yes, for now.** Checking the data inside the backup file would need a second way to read it |

## 12. Changes elsewhere (made 2026-12-31)

| Document | Change |
| --- | --- |
| Plan §16.4, §17 | Point here. A backup is not a database file |
| RFC-0002 §5.3 | A cursor also matches the timeline |
| RFC-0004 §7 | The chunk IDs are for imports of plan §16.2 |
| RFC-0001 §6.1 | What a restore does with `log_floor` and the counters |

## 13. Changes

- **2026-12-31, while building it (T19).** The end of an import compares the new database with the export, and not only the file that was read. That also finds a mistake of the import itself, and bytes that changed between two attempts.
