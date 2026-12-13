# M1 implementation plan: language and reference evaluator

**Date:** 2026-12-14. **Plan:** M1 in [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md). **Contracts:** RFC-0001 to 0003, RFC-0005, and `spec/`.

Each task is test-first and ends with `pnpm check` passing. A task that finds a gap in a contract amends the RFC in the same change.

- [x] **T1. Values and comparisons** (M1.1) in `manjo-core`: IDs, the four value kinds, three-valued logic, the plan §8.5 comparisons, and the value encodings of RFC-0001 §4 and §7. Done when the §8.5 truth table is a test and the ordering, round-trip, and arbitrary-bytes property tests pass. Record encodings (RFC-0001 §6) wait for `manjo-graph`.
- [x] **T2. Catalog model and schema loading** (M1.2). Done when the D1, D2, and A3 schemas load, and every entry in `spec/corpus/schema-documents.json` is accepted or refused as it says.
- [x] **T3. Lexer and parser** (M1.3) in `manjo-mql`: AST with byte spans, the RFC-0002 §7 limits. Done when arbitrary input causes no panic or unbounded recursion.
- [x] **T4. Binder and IR** (M1.4). Done when every diagnostic case in the corpus is reproduced with its span.
- [x] **T5. Read evaluator** (M1.5) in `manjo-ref`. Done when the corpus reads pass.
- [x] **T6. Write evaluator** (M1.6). Done when the corpus writes, and the migration cases that need no disk, pass.
- [x] **T7. Tooling** (M1.7): fixture loader, `manjo validate`, `manjo run --fixture`. Done when one command runs a query on sample data.
- [ ] **T8. Evaluation** (M1.8): the formative study and the LLM evaluation. Needs participants, so only the owner can finish it. The task set, study protocol, and model-evaluation tool are ready (`research/evaluation/`, `spec/corpus/tasks/`). Neither study has been run. SQL comparison tasks are checked on SQLite and Cypher ones on Neo4j Community, except task 10b.
