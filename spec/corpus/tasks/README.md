# Task set

The 14 tasks of plan Appendix C3, for people and for models. Tasks 9, 10, and 14 have parts, so `tasks.json` holds 18 entries.

| File | Content |
| --- | --- |
| `tasks.json` | The tasks, each with a reference solution and the rows it gives |
| `tutorial.md`, `examples.md` | What every participant reads. `examples.md` is added in the few-shot condition |
| `d1.data.jsonl`, `d2.data.jsonl` | Data for the two reference applications (schemas in `../schemas/`) |
| `compare/` | The same tasks in SQL and Cypher, with a checker |

Prompts describe what is wanted without using MQL words, so the same text serves the other languages in the comparison. Ask for columns in a fixed order: answers are compared as lists of values, and row order is ignored.

Task 14 serves gate P2b, which counts misread directions in a task that deletes. MQL v0.1 deletes only by ID, so the direction matters when finding the ID (14a) and when saying what is left (14b).

Task 12 asks only for direct consumers. The path operation `reach` is not in `mql.v0_1`.

`cargo test -p manjo-ref --example eval` checks that every reference solution gives its recorded rows.

`node spec/validate.mjs` checks the SQL versions on SQLite. The Cypher versions are not checked there: see [`llm-evaluation.md`](../../../research/evaluation/llm-evaluation.md).
