# RFC-0005: Protocol v1, values and errors

**Date:** 2026-12-13. **Status:** accepted 2026-12-13. **Milestone:** M0 (M0.5 in [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md)).
**Builds on:** plan §8.8, §13, and §14.5 ([`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md)) and RFC-0001 to [RFC-0004](0004-transactions-receipts-faults.md). **Registry:** [`spec/errors.json`](../spec/errors.json).

## 1. Motivation and scope

The corpus, the engine, and every client must write values and errors the same way. This RFC fixes both, and the envelopes that carry them.

**Non-goals:** the endpoint list, authentication, and the capability manifest (plan §13, detailed before M5); `reach` requests; the query signature format (M1).

## 2. Values

JSON, in UTF-8. A body with a repeated object key or a lone surrogate is `invalid_request`.

| Value | Written by the server | Accepted in `params` |
| --- | --- | --- |
| Boolean | `true`, `false` | The same |
| String | JSON string | The same |
| Int within ±(2^53 − 1) | Integer | An integer with no `.` or exponent, or `{"$int": "…"}` |
| Int outside it | `{"$int": "9007199254740993"}` | Only the tagged form |
| Float | `{"$float": "1.0"}` | Only the tagged form |
| Node or edge ID | Decimal string | Decimal string |
| Missing | `null` | Never |

- **`$int`** is a string matching `-?(0|[1-9][0-9]*)` inside the signed 64-bit range. **IDs** match `[1-9][0-9]*` inside RFC-0001 §3.1.
- **`$float`** is written as ECMAScript converts a number to a string, with `.0` added when the result has neither `.` nor `e`: `"1.0"`, `"0.1"`, `"1e+21"`. −0.0 is written `"0.0"`. Input may be any decimal or exponent form of a finite number; `NaN` and `Infinity` are rejected. Clients compare values, not spellings.
- An untagged number with a `.` or exponent, an unsafe untagged integer, `null`, an array, or any other object is `invalid_value`. Nothing is rounded silently.
- A tagged object has exactly one key.
- Where RFC-0002 §4 turns an Int into an expected Float, the conversion happens after decoding.

**Column kinds** are `boolean`, `int`, `float`, `string`, `node_id`, `edge_id`, and `unknown`. A client uses the kind to tell an ID from a string. An `unknown` value describes itself, so a client can only see it as Boolean, String, Int, or Float.

## 3. Responses

### 3.1 Read

As plan §8.8: `rows`; `columns`, each `{name, kind, may_be_missing}`; `page` `{limit, has_more, cursor, continuation, stopped_by}`, where `stopped_by` is `take`, `examined_edges`, `time`, or `null` on the last page ([RFC-0011](0011-large-answers.md) §4); `meta` `{snapshot, commit_seq, catalog_epoch, examined_edges}`. Nothing takes a `snapshot` yet, so it is left out for now ([RFC-0012](0012-server.md) §2). Every row holds every column.

`commit_seq` and `catalog_epoch` follow the Int rule. A cursor and a snapshot are opaque strings.

### 3.2 Write receipt

```json
{
  "request_id": "0198c2f4-7b1a-7cc3-9d1e-2f4a5b6c7d8e",
  "commit_outcome": "committed",
  "dry_run": false,
  "ids_provisional": false,
  "commit_seq": 9042,
  "snapshot": "s-81232",
  "catalog_epoch": 14,
  "counts": {"edges": {"DEPENDS_ON": {"created": 1, "updated": 0, "removed": 0}}},
  "created": [{"alias": "link", "kind": "edge", "id": "12"}],
  "row": {"link_id": "12"}
}
```

`counts` omits types with nothing to report. `row` is `null` without a `show`; it carries no column list, because its values describe themselves and their kinds come from the query signature. A dry run omits `commit_seq` and `snapshot` (RFC-0004 §8). A replayed receipt is the same as the first response.

## 4. Errors

```json
{
  "error": {
    "code": "Q2011",
    "name": "endpoint_not_allowed",
    "category": "type",
    "message": "DEPENDS_ON does not allow Team → Service. Allowed: Service → Service.",
    "retryable": "no",
    "commit_outcome": "not_committed",
    "request_id": "0198c2f4-7b1a-7cc3-9d1e-2f4a5b6c7d8e",
    "spans": [{"start": {"line": 3, "column": 3, "offset": 40}, "end": {"line": 3, "column": 48, "offset": 85}}],
    "details": {}
  }
}
```

- **The registry** holds each code's name, category, and `retryable`. A code is never reused or given a new meaning. `Q` is MQL, `C` catalog, `T` transactions, `P` protocol.
- **`message`** is for people and may change. Clients act on the other fields.
- **`commit_outcome`** is `not_applicable` for reads. For a write it is `not_committed`, except `unknown` for `request_expired`, `storage_failed`, and `internal`, and `not_applicable` for `corrupt`.
- **Spans:** lines and columns start at 1, columns count Unicode scalar values, offsets count bytes. The end is exclusive.
- **`details`** is per code and never holds parameter values or data the principal cannot read. `overloaded` and `writer_busy` may give `retry_after_ms`. `budget_exceeded` and `deadline_exceeded` give a `cursor` if a read found nothing yet and can go on.
- **`transient`** is a client's own name for a lost connection. The server never sends it.
- RFC-0001's `value_too_long_for_index` is `value_too_long` (Q5009).

### 4.1 HTTP status

The status helps proxies and logs; the body is authoritative.

| Status | Errors |
| --- | --- |
| 400 | categories `syntax`, `binding`, `type`, `unsupported` |
| 401, 403 | `unauthenticated`, `forbidden` |
| 409 | categories `conflict`, `idempotency_conflict`, `cancelled` |
| 413 | `payload_too_large` |
| 422 | categories `constraint`, `requirement_failed`, `not_found`, `budget` otherwise |
| 429 | `overloaded` |
| 503 | `writer_busy` |
| 507 | `storage_full` |
| 500 | `storage_failed`, `corrupt`, `internal` |

404 is left to mean a wrong URL.

## 5. Compatibility

Within `/v1/`, responses may gain fields, which clients ignore, and requests may not carry unknown fields. A new value tag or a change to commit behaviour needs a new capability, and a client that does not know a tag rejects the response (plan §13.7).

## 6. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| Floats always tagged | Plain JSON numbers | JavaScript cannot tell `1.0` from `1` |
| Ints tagged only when unsafe | Always tagged | Makes ordinary results noisy |
| Unknown request fields rejected | Ignored | A misspelled `dry_run` would write for real |
| 422 for `not_found` in a write | 404 | It would look like a wrong endpoint |

## 7. Test plan

- `spec/validate.mjs` checks the registry's shape and that codes and names are unique.
- Value vectors in [`spec/conformance/values.json`](../spec/conformance/values.json): accepted and rejected forms of §2.
- For M5: every registry code is produced by some conformance test.

## 8. Changes elsewhere (made 2026-12-13)

| Document | Change |
| --- | --- |
| Schema JSON Schema, RFC-0002 §2, RFC-0003 §2 | No schema name may start with `$` either. Plan §13.4 relies on it, and §6.5 names only `_` |
| Plan §6.5 | Say the same |

## 9. Open questions

| Question | Settled by |
| --- | --- |
| Should the TypeScript client give unsafe integers as `bigint`? | M5 client design |
| Is a `columns` list needed on write receipts after all? | M5 |
