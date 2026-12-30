# RFC-0003: Schema document, catalog, and migrations

**Date:** 2026-12-13. **Status:** accepted 2026-12-13. **Milestone:** M0 (M0.3 in [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md)).
**Builds on:** plan §7, §12, and Appendix B3 ([`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md)), [RFC-0001](0001-model-ids-values-encodings.md), and [RFC-0002](0002-mql-v0-1.md). **JSON Schema:** [`spec/schema-document/schema-document.schema.json`](../spec/schema-document/schema-document.schema.json).

## 1. Motivation and scope

The catalog is what the engine enforces. This RFC fixes how a developer describes it, how it changes, and what happens to existing data at each change.

**Non-goals:** the TypeScript DSL, which only emits the document (plan §7.4); the HTTP endpoints (RFC-0005); observed shape (plan §7.7); `parallel: "forbid"`, degree limits, composite keys, and relationship-property indexes (v0.2 or later).

## 2. The schema document

```json
{
  "format": 1,
  "nodeTypes": {
    "Service": {
      "undeclared": "reject",
      "properties": {
        "key":  {"kind": "string", "unique": true},
        "tier": {"kind": "int", "optional": true, "index": true}
      }
    }
  },
  "relationshipTypes": {
    "DEPENDS_ON": {"endpoints": [{"from": "Service", "to": "Service"}]}
  }
}
```

| Field | Default | Rule |
| --- | --- | --- |
| `undeclared` | `"reject"` | Node and relationship types |
| `optional` | `false` | A property is required unless marked |
| `unique`, `index` | `false` | Node properties only. `unique` implies an index |
| `endpoints` | — | At least one pair; no repeats |

**Rules the JSON Schema cannot express**, checked by the server:

- Every `from` and `to` names a node type in the document.
- Names are compared byte for byte.
- A key repeated within one object is refused, not resolved by keeping one (made explicit 2026-12-14).

**Limits:** 1 MiB per document; names of 1 to 256 bytes with no control characters and no leading `_` or `$` (the JSON Schema counts characters, so the server also checks bytes); 1,000 node types and 1,000 relationship types; 256 properties per type; 256 endpoint pairs per relationship type.

**Canonical form**, as written by `schema pull`: names in code-point order, endpoint pairs ordered by `from` then `to`, defaults omitted. Two documents are **equivalent** if their canonical forms are equal.

## 3. The catalog

The objects are those of RFC-0001 §6.2. A type **owns** its properties, its indexes, and, for a relationship type, its endpoint pairs. An endpoint pair **depends on** two node types, and an index on one property.

At the end of every committed change:

- names are unique among node types, among relationship types, and among one type's properties;
- every relationship type has at least one endpoint pair;
- every edge's type and endpoint types match a declared pair;
- all data satisfies the kinds, required properties, unique constraints, and `undeclared` rules;
- every index matches the data.

An empty database has epoch 0 and no migrations. Every committed catalog change advances the epoch by exactly 1.

## 4. Migrations

### 4.1 The file

```json
{
  "format": 1,
  "number": 7,
  "name": "add_service_tier",
  "expected_epoch": 6,
  "steps": [
    {"op": "add_property", "on": {"node": "Service"}, "name": "tier", "kind": "int", "optional": true}
  ],
  "checksum": "sha256:…"
}
```

The checksum is SHA-256 over the file's JSON without `checksum`, in RFC 8785 canonical form, so formatting and line endings do not change it. At most 10,000 steps.

### 4.2 Steps

`on` is `{"node": "T"}` or `{"relationship": "R"}`.

| Step | Fields | Class | Fails when |
| --- | --- | --- | --- |
| `create_node_type` | `type`, `undeclared` | metadata | Name taken |
| `create_relationship_type` | `type`, `endpoints`, `undeclared` | metadata | Name taken; unknown node type |
| `add_endpoint` | `type`, `from`, `to` | metadata | Pair exists |
| `add_property` | `on`, `name`, `kind`, `optional` | metadata if optional and the type rejects undeclared; otherwise validating | Name declared; data violates it |
| `relax_property` | `on`, `name` | metadata | — |
| `require_property` | `on`, `name` | validating | Any object lacks it |
| `set_undeclared` to `allow` | `on`, `value` | metadata | — |
| `set_undeclared` to `reject` | `on`, `value` | validating | Any object holds an undeclared property |
| `create_index` | `on` (node), `name`, `unique` | validating | Property already indexed; duplicates if unique; a value over 480 bytes |
| `drop_index` | `on` (node), `name` | metadata | No such index |
| `rename_node_type`, `rename_relationship_type` | `from`, `to` | metadata | Name taken |
| `rename_property` | `on`, `from`, `to` | metadata, or validating if the type allows undeclared | Name declared, or stored as undeclared on some object |
| `remove_endpoint` | `type`, `from`, `to` | destructive if edges use the pair | — |
| `drop_property` | `on`, `name` | destructive if any object has it | The property is indexed |
| `drop_relationship_type` | `type` | destructive if it has edges | — |
| `drop_node_type` | `type` | destructive if it has nodes | An endpoint pair names it |

A step naming something that does not exist fails.

- **Metadata** steps read no data. **Validating** steps scan it and may fail. **Destructive** steps lose it.
- The server decides the class from the live data. A step that would lose data needs `"accept_data_loss": true`; without it the migration fails. On a step that would lose nothing, the flag is ignored.
- A destructive step removes exactly what it names: `remove_endpoint` the edges of that pair, `drop_relationship_type` its edges, `drop_node_type` its nodes, `drop_property` its stored values. **Nothing cascades.** A node type is dropped only after the pairs naming it are gone, so its nodes have no edges by then.
- Changing a property's kind is not a step. Add a property, backfill, and drop the old one.
- A dropped property is gone, even on a type that allows undeclared ones.
- Declaring a property that exists undeclared rewrites the objects that hold it (RFC-0001 §6). A value of another kind fails the step.

### 4.3 Applying

1. The number is one more than the last applied, or it was already applied with the same checksum (then nothing happens). A different checksum is an error.
2. `expected_epoch` equals the current epoch.
3. The whole migration is **one write transaction** through the single writer. Steps apply in order.
4. Restrictions (dependents, name clashes, `accept_data_loss`) are checked **at the step**. Data constraints are checked **once, against the final catalog**, after the last step. So adding a required property to an empty type succeeds.
5. A migration has two budgets: it examines at most 10,000,000 objects and index entries, and changes at most 1,000,000 objects, unless the caller says otherwise. Exceeding one aborts it. A step on a relationship type examines all edges.
6. On success the catalog, data, migration record, and epoch commit together. On any failure nothing changes.

The new epoch invalidates every page cursor (RFC-0002 §5.3), so a client restarts its paging after a schema change.

`schema push` applies the same steps without a file and records no migration. It advances the epoch, so migration files no longer apply to that database. That is why it is for development databases only.

### 4.4 Diff

The server computes steps from (document, catalog). Equivalent inputs give **an empty list**, and then nothing is written. The same inputs always give the same list, in this order:

1. create node types;
2. create relationship types;
3. add endpoints;
4. add and relax properties; allow undeclared;
5. drop indexes;
6. remove endpoints;
7. drop relationship types;
8. drop properties;
9. drop node types;
10. require properties; create indexes; reject undeclared.

Within a group, by type name, then property name or pair. A dropped type's parts are not listed. A new relationship type's endpoint pairs are in its create step; a new type's properties and indexes are listed as `add_property` and `create_index` steps, because create steps carry neither (made explicit 2026-12-14).

A diff **never infers a rename**. It emits a drop and an add, and `generate` warns when the two have the same kind, so that a person can rewrite them as a rename. A kind change is `unsupported_change`.

## 5. Errors

| Code | Name |
| --- | --- |
| C0001 | `invalid_schema_document` |
| C0002 | `invalid_migration` |
| C0003 | `checksum_mismatch` |
| C0004 | `migration_out_of_order` |
| C0005 | `epoch_conflict` |
| C0006 | `unknown_object` |
| C0007 | `name_taken` |
| C0008 | `dependent_objects` (lists them) |
| C0009 | `data_loss_not_accepted` (with counts) |
| C0010 | `validation_failed` (the step, the count, and up to 10 object IDs) |
| C0011 | `unsupported_change` |
| Q4001 | `budget_exceeded` (objects examined or changed, or the size of the log entry) |

## 6. Lifecycle scenarios (plan Appendix B3)

| Scenario | Outcome | Defined in |
| --- | --- | --- |
| Delete a node with incoming, outgoing, self-loop, and parallel edges | RESTRICT; `with edges` removes exactly those | RFC-0002 §6 |
| Drop a property while data exists | Destructive; needs the flag; other properties untouched | §4.2 |
| Make a property required, or add a unique constraint, on existing data | Publishes only if all data complies; otherwise C0010 | §4.2, §4.3 |
| Drop a type or index something depends on | C0008 with the list | §3, §4.2 |
| Remove an endpoint pair edges use | C0009, or those edges are removed with the flag | §4.2 |
| Rename while prepared plans exist | Plans rebind at the new epoch; old names fail as unknown | Plan §7.6 |
| Concurrent reads during a migration | Entirely old or entirely new catalog and data | §4.3, plan §11 |
| Import chunks, crashes, fsync and ENOSPC, lost responses | — | RFC-0004 |
| Backup, restore, export, import | — | Plan §17; RFC before M5 |

## 7. Compatibility

`format` versions the document and the migration file separately; both are 1. An unknown key or a higher format is rejected, never ignored: ignoring a constraint the author wrote would be worse than failing. New declarations (such as `parallel`) come with a new format number.

## 8. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| Check data once, after the last step | Check after each step | A migration could not pass through a state it repairs |
| No cascade; drops remove only what they name | `drop_node_type` removes pairs and edges too | One line could delete much more than it says |
| Checksum over canonical JSON | Over file bytes | A checksum cannot cover its own bytes, and Git may change line endings |
| Reject unknown keys | Ignore them | A misspelled `unique` would silently not be enforced |

## 9. Test plan

- A throwaway script checked that the JSON Schema accepts the plan's §7.2 example and rejects 13 malformed documents (2026-12-13). The corpus carries these cases from T6.
- For M4: each step's success and failure; diff determinism; applying a diff then diffing again gives nothing; each §6 row; a crash at each point of §4.3.

## 10. Open questions

| Question | Settled by |
| --- | --- |
| What is the default validation budget? | Settled in M4 (T6): 10,000,000 examined and 1,000,000 changed ([measurements](../research/storage/entries.md)) |
| Is 256 properties per type enough? | M1 pilot |
