# The small agent experiment

What [`research/agent-experiment.md`](../../research/agent-experiment.md) plans: AI agents answer the same questions with ManjoDB (**M**) and with PostgreSQL (**P2**). It is small and free, and it cannot show that one is better.

| File | Content |
| --- | --- |
| [`world.mjs`](world.mjs) | Two invented worlds, `services` and `lineage`, with believable names, old names, and descriptions |
| [`questions.mjs`](questions.mjs) | 24 questions, their answers from plain code, and the grader. [`QUESTIONS.md`](QUESTIONS.md) lists them for people |
| [`guides.mjs`](guides.mjs) | What the owner of the data tells the agent. The facts are the same for both |
| [`postgres/`](postgres/) | The PostgreSQL side: tables, indexes, comments, `reach` and `shortest_path` in SQL, a login that only reads, and the tool server |
| [`hand.mjs`](hand.mjs) | Every question answered by hand through the tools of both setups |
| [`results/`](results/) | What the agents answered in step 2, without their full transcripts |
| [`run.mjs`](run.mjs) | The runner. `step2 --go` **calls a model** and uses the limits of a subscription |

```sh
cargo build --release -p manjo
node bench/agents/postgres/start.mjs   # needs Docker, and listens on this computer only
node bench/agents/hand.mjs             # 48 of 48 right, 0 lookups differ
node bench/agents/run.mjs plan
node bench/agents/postgres/start.mjs stop
```

CI runs the tests, which need no database and no model.

## Differences between the setups

- **Times.** PostgreSQL has a type for them. ManjoDB v0.1 has none, so they are milliseconds there, and the guide says so.
- **Conditions on the way.** In SQL, one recursive query can test each edge. In ManjoDB, an agent has to ask one hop at a time (S10).
- **Counting and sorting.** SQL does it. With MQL the agent does it itself (S11, L11).
- **Paths.** Both have `reach` and `shortest_path`. In PostgreSQL they are functions that a query can join and filter.
- **The name lookup** is the same: `hand.mjs` compares 200 searches.

**Changed since step 2.** The texts of ManjoDB's tools were shortened on 2026-12-31, from 7,634 to 5,417 characters. That should save about 1,000 tokens in each request, which is an estimate from the step 2 numbers. No agent has used the new texts yet, so results of step 2 and of a later run are not comparable.
