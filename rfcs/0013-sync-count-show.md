# RFC-0013: Whole lists, counting, and more in a name search

**Date:** 2027-01-02. **Status:** built on a branch, and accepted when the owner merges it. **Milestone:** M5 part A, after its [report](../research/m5-part-a.md).
**Builds on:** [RFC-0002](0002-mql-v0-1.md), [RFC-0004](0004-transactions-receipts-faults.md), [RFC-0005](0005-protocol-v1-values-errors.md), [RFC-0009](0009-find-nodes.md), and [RFC-0012](0012-server.md).

## 1. Motivation and scope

The first application needed more code with ManjoDB than with PostgreSQL. Three missing things caused nearly all of it. None of them is special to that application:

1. A list of 1,800 objects could not be stored in one change. The program had to compare, and to send about 20 writes.
2. A search by name did not show other properties, so each result needed another query.
3. Nothing counted. The program read all rows to get one number.

**MQL does not change.** A document with lists or with `count` would be a larger step, and needs the evidence that new syntax needs (plan §8.9).

**Non-goals:** aggregates other than a count; grouping; an import of files through the server; more than 10,000 changes at once.

## 2. `sync`: make the database equal to lists

```json
{
  "nodes": {"Package": {"key": "key", "rows": [
    {"key": "npm:zod@4.6.7", "name": "zod"},
    {"key": "npm:sdk@1.20.0", "name": "sdk"}]}},
  "edges": {"DEPENDS_ON": {
    "from": {"type": "Package", "key": "key"}, "to": {"type": "Package", "key": "key"},
    "rows": [{"from": "npm:sdk@1.20.0", "to": "npm:zod@4.6.7", "properties": {}}]}},
  "remove_others": true
}
```

| Field | Meaning | Default |
| --- | --- | --- |
| `nodes` | By node type: `key`, a unique property by which a row finds its node, and the `rows` | `{}` |
| `edges` | By relationship type: the node types at both ends, with a unique property of each, and the `rows` | `{}` |
| `remove_others` | Whether to remove the nodes of these types, and the edges of these types between these node types, that no row names | `false` |

One of `nodes` and `edges` names at least one type. A list can be empty, which with `remove_others` removes everything of its type.

It happens **completely or not at all,** like every write. It has a request ID, a receipt, and a dry run, with the rules of RFC-0004. Sent twice, it changes nothing the second time, even under another ID.

### 2.1 What a row means

- **A node row is the whole node.** If the node is there, its properties become those of the row, and others are removed. A property that is `null` is missing. The key has to be there, and no two rows have the same.
- **An edge row is one edge.** It is there already if an edge of this type has the same ends and the same properties. Two equal rows are two edges. An edge with other properties is another edge, so a changed property gives a new edge with a new ID.
- Of several equal edges, those with the lowest IDs stay.
- Nothing else is touched. Objects that are equal already are not written, and are not in the counts.

### 2.2 The order

It decides which error is reported, and which IDs new objects get.

1. The whole request is checked against the schema: node types by name, then relationship types by name, and in each the rows in order with their properties by name.
2. With `remove_others`: nodes that no row names, by type and ID. First go their edges of the types and ends that the request lists. If a node has other edges, that is `has_incident_edges`, because those may belong to somebody else.
3. Node rows, in order: new nodes are added, and others are changed.
4. Edge rows, in order: their ends are looked up, and may be new nodes. New edges are added.
5. With `remove_others`: edges that no row names, by type and ID.
6. Required and unique properties are checked, as at the end of every write.

### 2.3 The answer and the limits

The receipt of RFC-0005 §3.2. `created` is always empty: with thousands of objects it would be long, and whoever wants an ID can ask by key. `row` is null.

At most 10,000 objects change in one request, as in a document, and the body has at most 8 MiB. A longer list goes in parts without `remove_others`.

### 2.4 Errors

Those of a write, without a place in a document. The message names the row, as in `nodes.Package.rows[3]`, and never a value.

| When | Error |
| --- | --- |
| Another form, a row without its key, a key twice | `invalid_request` |
| A type or a property that the schema does not have | `unknown_type`, `unknown_property` |
| `key` is not unique | `property_not_unique` |
| A value of another kind, or none of ManjoDB | `parameter_kind`, `invalid_value` |
| The schema has no such edge between these types | `endpoint_not_allowed` |
| An end that is not there | `not_found` |

## 3. `count`: how many rows a query has

`{"mql": …, "params": …}` gives `{"count": 570, "meta": {…}}`: the number of rows of all pages together. `take` is ignored, and `show` only matters with `distinct`. A document with `after` is refused as `unsupported_capability`.

It is the whole number or an error, never a part: `budget_exceeded` or `deadline_exceeded`, without a cursor. Since it keeps no rows, it may look at 10 million edges, like a `reach` that counts (RFC-0011 §3). With `distinct` it has to remember each row, for which there are 10 MiB.

## 4. `show` in a name search

`find_nodes` takes `"show": {"Package": ["name", "version"]}`, with the meaning that it has for paths (RFC-0007 §4). Each candidate then has `properties`: those that were asked for its type, with `null` for one that the node lacks, and `{}` for other types. Without `show`, the answer is as before.

## 5. Over HTTP

| Address | Role | Takes | Gives |
| --- | --- | --- | --- |
| `POST /v1/sync` | writer | `request_id`, `dry_run`, `timeout_ms`, and §2 | The receipt |
| `POST /v1/count` | reader | `mql`, `params`, `timeout_ms`, `max_examined_edges` | §3 |

The capabilities are `write.sync.v1`, `query.count.v1`, and `nodes.find.show.v1`.

## 6. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| One request that says how it should be | List parameters in MQL, with a step for each row | New syntax, and the program would still have to find out what to remove |
| `remove_others` is off unless asked for | On by default | Forgetting a field must not delete data |
| A node with foreign edges is an error | Remove these edges too | It would delete what the request does not name |
| A changed edge is a new one | Say which properties identify an edge | One more rule in every request. It can be added later |
| Count a query | Count a type | It answers more, with nothing new to learn |

## 7. Test plan

- Cases in `spec/corpus/sync/`, worked out by hand, for the reference, the engine, and the client.
- `sync` in the random histories that compare the engine with `manjo-ref`, also over HTTP and with a power cut in the middle. Counts and `show` are compared there too.
- Each new error that a request can bring about is in `spec/conformance/errors.json`.
