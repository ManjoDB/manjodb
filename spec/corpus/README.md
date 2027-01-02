# Query corpus

Queries and migrations, and what each one must do. The oracle (`manjo-ref`) runs them.

| Path | Content |
| --- | --- |
| `reference/schema.json`, `reference/data.jsonl` | The fixture of plan Appendix A3. The first data line sets the ID counters |
| `reference/cases/<name>.manjoql` + `.json` | `q` reads and `w` writes (Appendix A3), `d` diagnostics (Appendix A4) |
| `reference/migrations.json` | Migrations against the fixture (RFC-0003 §4, plan Appendix B3) |
| `paths/` | A second fixture, and what `reach` and `shortest_path` must return (RFC-0007, RFC-0010) |
| `sync/` | A fixture, and what `sync` must do with lists (RFC-0013) |
| `conditions/` | The fixture of the path cases with conditions on edges |
| `tasks/` | The task set for the language studies (plan Appendix C3) |
| `schemas/` | The schemas of the two reference applications (plan Appendix D1, D2) |
| `schema-documents.json` | Schema documents that must be accepted or refused (RFC-0003) |

## Case files

`runs` happen in order, on a fresh copy of the fixture. A run has `params` and `expect`, or `apply` (a write that must succeed, to change the data between runs).

| Field | Meaning |
| --- | --- |
| `mql` | Replaces the case's document for this run |
| `rows`, `has_more` | The exact rows, in order, as wire values (RFC-0005) |
| `error`, `line` | The error's name in `spec/errors.json`, and the line its span starts on |
| `counts` | Created, updated, and removed per type |
| `unchanged` | The data is the same after the run as before it |
| `request` | A label: runs with one label send one request ID. A run without it uses a new ID |
| `replayed` | The stored receipt of the first run with this label is returned |
| `limits` | Budgets to set for this run |
| `{"$cursor_of_run": n}` | As a parameter value: the cursor that run `n` returned |

IDs are allocated in order from the counters, so new IDs are exact.

## Migration cases

Each case starts from the fixture. `before` is a write that changes the data first. `steps` become migration number 1, written against epoch 1; the runner adds the checksum. `expect` gives the `error`, its `step` from 0, and for data errors the `count` and `ids`; without it the migration must succeed. `after` lists queries and writes with their `rows` or `error`. `then` is a second migration, against epoch 2.

## Path cases

`paths/cases.json`. Each case names a `fixture` (`paths`, `reference`, or `conditions`), an `operation`, and a `request`. `expect` holds the `error`, or for `reach` the `results` as `[depth, node, position, [witness edges]]`, or for `shortest_path` the `path` as `[position, [edges]]`, or `null`. `complete` is given with either. With `nearest`, `expect` also holds `total` and `total_by_depth`. `limits` sets budgets.

## Sync cases

`sync/cases.json`. Each case starts from the fixture and has a `request`. `expect` holds the `error`, or the `counts` of the receipt and, in `after`, queries with their `rows`.

## Find cases

`find/cases.json`, for `find_nodes` (RFC-0009). Each case has a `request`. `expect` holds the `error`, or the `candidates` as `[node, match, property, text]`, the `total`, `has_more` if there are more, `words` if there are none, and the `properties` of each candidate if the request has `show`.

`node spec/validate.mjs` checks that the files agree with each other. It does not execute queries.
