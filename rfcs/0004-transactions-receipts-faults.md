# RFC-0004: Transactions, receipts, and the fault model

**Date:** 2026-12-13. **Status:** accepted 2026-12-13; §9 amended 2026-12-30 (M4, T1); §4 and §5.2 made exact the same day (T7, T8); §4, §6, and §7 made exact 2026-12-31 (T14). **Milestone:** M0 (M0.4 in [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md)).
**Builds on:** plan §10.2, §11, §13.5, §13.6, and §22 ([`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md)), [RFC-0001](0001-model-ids-values-encodings.md), [RFC-0002](0002-mql-v0-1.md), and [RFC-0003](0003-schema-document-and-catalog.md).

## 1. Motivation and scope

A client must always be able to find out whether its write happened, and retrying must never apply it twice. This RFC fixes the commit point, what is stored with a commit, and what holds after a fault.

**Non-goals:** interactive network transactions; group commit and multiple writers (v0.2 or later); backup and restore; replication.

## 2. Model

As plan §11.1 and §11.2: **one writer, snapshot readers, serializable.** Write documents, migrations, import chunks, fences, and pruning all pass through one FIFO writer queue. A read binds and runs against one committed snapshot.

The substrate must provide, and S1 and M3 must show: atomic durable commit across the whole keyspace; snapshots; ordered iteration; and a commit that reports a failed flush and never exposes it to readers.

## 3. Request IDs

A write's request ID is a **UUIDv7**: a 48-bit millisecond timestamp and random bits. SDKs and the CLI generate it. The timestamp dates the request, which is what makes retention safe (§7).

Before anything else the server rejects:

| ID | Error |
| --- | --- |
| Not a UUIDv7, or dated more than 5 minutes ahead of the server clock | `invalid_request_id` |
| Dated more than the retention window before now, or at or before `receipt_floor` | `request_expired` |

A `request_expired` write is **never executed**. The client reconciles against its data and, if the change is still wanted, sends it with a new ID. Reads need no particular ID form.

## 4. The write path

1. Check the request ID (§3), authentication, and role.
2. If the ID is in flight with the same fingerprint, wait for that outcome, up to this request's deadline, and then answer from its receipt. If it left none, this one runs. If the deadline passes first, `writer_busy`. With a different fingerprint, `idempotency_conflict` at once.
3. Join the writer queue. Waiting too long fails with `writer_busy`.
4. Open a substrate write transaction.
5. Compare the ID with `receipt_floor`, and look up the receipt. This check, inside the transaction, is the authoritative one (§6). A receipt that is found before step 3 is final too, and saves the wait.
6. Bind against the current catalog, execute the steps, run the deferred checks (RFC-0002 §6).
7. In the same transaction, write the changes, the ID counters, the commit log entry, `commit_seq`, and the receipt.
8. **Commit. A successful durable commit is the commit point.**
9. Respond.

Any failure before step 8 aborts the transaction and leaves **no receipt**, so the same ID may be sent again and may then succeed. At most one commit ever happens per ID.

**A write that changes nothing** (only `require` and `show`, or clearing what is missing) still commits its receipt. It does not advance `commit_seq` and appends no log entry; the receipt carries the current `commit_seq`. "Changes nothing" means every node, edge, and catalog object ends with the bytes it began with.

**Cancellation and deadlines** can stop a write until the commit call starts. After that the write finishes, and a client that missed the response asks for it (§6).

**Embedded Rust API.** MQL writes behave as above, with the principal `local`. An ID that the database makes itself is dated after `receipt_floor`, even if its clock was set back further. Otherwise such a clock would stop all writes. A closure transaction (`db.write(|tx| …)`) has no fingerprint and therefore no receipt; it gets a generated request ID for its log entry. That ID is a UUID of **version 8**, so nobody takes it for a request, and a checker knows that no receipt is missing.

## 5. Receipts

### 5.1 Fingerprint

SHA-256 over, in order:

1. the byte `01` (scheme);
2. the profile name;
3. the number of tokens, then each token of the document as written, without comments;
4. the number of parameters, then each as name, value tag, and payload (RFC-0001 §4), ordered by name bytes.

Counts are `u32` and every string has a `u32` length. Parameters are fingerprinted as decoded values, so `5` and `{"$int": "5"}` are the same request. `timeout_ms` is not included. For a migration, items 2 to 4 are replaced by its checksum (RFC-0003 §4.1).

### 5.2 Body

The body of a committed receipt (RFC-0001 §6.3), so that a replayed response is the original one even after a rename:

| Part | Encoding |
| --- | --- |
| Catalog epoch | `u64` |
| Counts per type | `u16` count, then `u8` node or edge, type name, `u32` created, `u32` updated, `u32` removed |
| Created objects | `u32` count, then alias name, `u8` node or edge, `u64` ID, in step order |
| `show` row | `u8` present; if so `u16` count, then key name, `u8` present, value tag and payload |

"Node or edge" is `00` for a node and `01` for an edge. A name is a `u16` length and UTF-8 (RFC-0001 §5). Types are ordered by name, nodes first. An ID in the row is a string, as on the wire. The body of a migration is empty.

An example, in epoch 3: one `T` created, two `R` updated and five removed, `x` with ID 9, and a row where `x_n` is missing:

```text
00 00 00 00 00 00 00 03
00 02
00 00 01 54 00 00 00 01 00 00 00 00 00 00 00 00           node type T
01 00 01 52 00 00 00 00 00 00 00 02 00 00 00 05           relationship type R
00 00 00 01 00 01 78 00 00 00 00 00 00 00 00 09           x, a node, ID 9
01 00 02
00 04 78 5f 69 64 01 04 00 00 00 01 39                    x_id = "9"
00 03 78 5f 6e 00                                         x_n is missing
```

`created`, `updated`, and `removed` compare the state before and after the document. An object created and removed within it is counted nowhere. Updated means its stored record differs; gaining or losing an edge does not update a node.

## 6. Retrying and asking

| Situation | Result |
| --- | --- |
| Same ID, same fingerprint, committed | The stored receipt, after checking that the principal is the same and may still write. Nothing runs again |
| Same ID, different fingerprint or principal | `idempotency_conflict`. The receipt is not shown |
| Same ID, fenced | `idempotency_conflict`, reason `fenced` |

`GET /v1/writes/{request_id}` returns:

| State | When |
| --- | --- |
| `committed` + receipt | A receipt exists for this principal |
| `not_committed` | None exists, the ID is within the window, and the server **has committed a fence** for it, or one is already there |
| `pending` | The write is still queued or running when the lookup's deadline passes |
| `unknown` | The ID is expired or invalid, belongs to another principal, or the server cannot commit a fence |

A fence makes `not_committed` final: a delayed copy of the request is rejected, also after a restart. The client that still wants the change uses a new ID.

A lookup waits first for the request itself, if it is in flight, and then for its own turn to write. If other writes keep it from that turn, and the request is not in flight, the state is `unknown`: no fence was written.

## 7. Retention

- **Receipts** are kept for a configurable window, proposed 24 hours, measured from the ID's timestamp.
- **Pruning** removes the oldest receipts, fences included, in batches of at most 1,000 and, in the same transaction, raises `receipt_floor` to the cutoff. The floor only rises, and only when something is removed. IDs sort by time, so pruning is a scan from the start. What a batch leaves below the floor is refused already, and goes with the next one.
- **When:** after a write, one batch at most, and only once the oldest receipt has been past the window for a 24th of it. Otherwise nearly every write would be followed by a second commit that removes one receipt. So a receipt is kept for up to 25 hours, and in a busy database about one write in 1,000 is followed by such a commit. It took about 5 ms on Windows, where a write takes 1.2 ms.
- **The cutoff** is the window subtracted from the earlier of the server clock and the newest receipt's timestamp. A fence is a receipt here. A server clock jumping forward therefore cannot raise the floor past real requests, and a clock jumping back cannot revive pruned IDs.
- **The commit log** keeps entries for its own window, proposed 24 hours until S3 measures the cost, and records `log_floor`, the oldest entry that is there. A consumer older than the floor must take a new copy. The cutoff is that of receipts, with the times of commits: the window before the earlier of the clock and the last commit. Commits are numbered in their true order, whatever a clock said. So if an entry is past the cutoff, all before it are, even one that is dated in the future. A batch looks at no more than 1,000 entries, or 16 MiB, and the last entry always stays.
- **After pruning, `check`** knows that a receipt below the floor is gone on purpose. It can no longer make the data again from a log that does not begin at the first commit, and says that this was not checked.
- **Imports** of plan §16.2 (an export needs none of this, [RFC-0008](0008-backup-and-export.md) §7) derive chunk IDs from the import ID, the chunk number, and the import's start time. After the window, a resume skips chunks the manifest records as committed and gives the rest new IDs; only the one chunk left uncertain must be checked by hand.

## 8. Dry runs

A dry run executes steps 3 to 6 and then aborts. It reads and writes no receipt, ignores the request ID, fences nothing, and advances no counter.

Its response is a receipt marked `dry_run: true`, `commit_outcome: not_committed`, with no `commit_seq`, and **`ids_provisional: true`**: IDs in it, the `show` row included, were never allocated and may later belong to other objects.

## 9. Fault model

| Fault | Guarantee | Outcome reported | Test |
| --- | --- | --- | --- |
| Process crash at any instruction | Committed writes survive; others are absent; invariants I1–I8 hold | None; the client asks (§6) | `crash-random`: kill at random points, restart, check |
| OS crash or power loss | The same, if the device honors flushes and the filesystem is supported | None; as above | `power-loss`: drop un-fsynced data, check |
| Flush error | **Fail-stop:** writes refused until restart. A failed flush is never retried. Reads serve only snapshots known committed, and are refused if the substrate cannot ensure that | `storage`, `commit_outcome: unknown` | `fsync-fault`: inject at each flush |
| Disk full, and the substrate wrote no commit | The write aborts; reads continue; writes continue once there is space, without a restart. An older snapshot may hold them up | `storage_full`, `not_committed`; `writer_busy` while a snapshot holds writes up | `enospc`: inject at each write |
| Any other error from the commit call, disk full included | Treated as a flush error, unless it is certain that the substrate wrote nothing | `storage`, `unknown` | `commit-error`: inject per substrate |
| Media corruption | Detected where checksums exist; never decoded as data. A panic of the substrate does not end the program: it is reported as damage, and writes are refused until restart | `corrupt`; `storage`, `unknown` if it fell into the commit | `bit-flip`: on copies, then `check` |

**"Until restart" means until the program opens the database again.** It need not end.

**A full disk must show itself before the commit.** Linux lets a file grow without having space for it, and then fails in the middle of a commit, where nobody can say whether the write happened. So the engine reserves the space whenever the file grows. Where a file system cannot do that, a full disk may still be reported as `storage`, `unknown`.

Each test verifies that every acknowledged request ID is committed with the receipt the client saw. M3.4 builds the harness and first shows that it catches a deliberately broken commit.

Supported operating systems and filesystems, and the flush call used on each, are published per release. Network filesystems are unsupported (plan §11.3).

**On restart** there is nothing to replay beyond the substrate's own recovery. The server checks `format` and that each counter exceeds what it has allocated, and starts with nothing in flight.

## 10. Errors

| Name | Category | `retryable` | `commit_outcome` |
| --- | --- | --- | --- |
| `invalid_request_id` | `binding` | `no` | `not_committed` |
| `request_expired` | `idempotency_conflict` | `no` | `unknown` |
| `idempotency_conflict` | `idempotency_conflict` | `no` | `not_committed` |
| `writer_busy` | `writer_busy` | `after_backoff` | `not_committed` |
| `cancelled` | `cancelled` | `no` | `not_committed` |
| `storage_full` | `storage` | `no` | `not_committed` |
| `storage_failed` | `storage` | `no` | `unknown` |
| `corrupt` | `storage` | `no` | `not_applicable` |

`commit_outcome` describes this request's own attempt. RFC-0005 assigns codes.

## 11. Compatibility

The fingerprint scheme byte and the record version bytes allow change. Receipts from an older scheme are compared with that scheme until they expire.

## 12. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| UUIDv7 request IDs | Random IDs | A retry after pruning would run twice, and an unknown ID could not be dated |
| | Random ID plus a separate `issued_at` field | Two values that must travel together, also through `GET` |
| | Keep receipts forever | Storage grows with every write ever made |
| No receipt for a failed write | Store failures too | `writer_busy` and `require` could then never be retried with the same ID |
| Unchanged writes do not advance `commit_seq` | Always advance | Consumers would see entries with no changes |
| Store names in receipts | Store catalog IDs | A dropped type could no longer be named |

## 13. Test plan

- The §9 tests.
- **Retries** (`crates/manjo-engine/tests/requests.rs`)**:** lost response then retry; same ID with other parameters; concurrent duplicates; `GET` then delayed delivery; restart between each; expiry; a clock set forward and back.
- A fault-injecting proxy for the protocol suite (plan §14.3).
- Dry run leaves no key changed.

## 14. Changes elsewhere (made 2026-12-13)

| Document | Change |
| --- | --- |
| Plan §11.5 | Request IDs are UUIDv7; expired IDs are refused; `GET` can answer `pending` |
| RFC-0001 §6.1 | Add `receipt_floor`, a `u64` millisecond time |
| RFC-0002 §14 | Its `commit_seq` question is answered by §4 |

## 15. Open questions

| Question | Settled by |
| --- | --- |
| After a restore, `commit_seq` values are used again for different commits. Does a restored database need a timeline number? | Settled in M4 (T2): yes, a random ID ([RFC-0001](0001-model-ids-values-encodings.md) §6.1). What a restore does with it follows in RFC-0008 |
| Does the substrate's commit error tell "nothing written" apart from "unknown"? | Settled in M4 (T1): redb's does not. The adapter watches the file instead: before the header is written, nothing is committed |
| Are 24 hours right for both windows? | S3, pilots |
