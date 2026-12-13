# Query corpus

Queries, and what each one must return. Nothing runs them yet: the oracle (M1) is the first to.

| Path | Content |
| --- | --- |
| `reference/schema.json`, `reference/data.jsonl` | The fixture of plan Appendix A3. The first data line sets the ID counters |
| `reference/cases/<name>.manjoql` + `.json` | `q` reads and `w` writes (Appendix A3), `d` diagnostics (Appendix A4) |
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

`node spec/validate.mjs` checks that the files agree with each other. It does not execute queries.
