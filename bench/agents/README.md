# The small agent experiment

What [`research/agent-experiment.md`](../../research/agent-experiment.md) plans: AI agents answer the same questions with ManjoDB (**M**) and with PostgreSQL (**P2**). It is small and free, and it cannot show that one is better.

| File | Content |
| --- | --- |
| [`world.mjs`](world.mjs) | Two invented worlds, `services` and `lineage`, with believable names, old names, and descriptions |
| [`questions.mjs`](questions.mjs) | 24 questions, their answers from plain code, and the grader. [`QUESTIONS.md`](QUESTIONS.md) lists them for people |
| [`impossible.mjs`](impossible.mjs) | The ten questions of [the second look](../../research/agent-experiment-2.md), some of which the data cannot answer. [`IMPOSSIBLE.md`](IMPOSSIBLE.md) lists them |
| [`changes.mjs`](changes.mjs) | Its eight tasks in which agents change data, what must be true afterwards, and the grader. [`CHANGES.md`](CHANGES.md) lists them |
| [`change/`](change/) | The tool `change` for both setups, for tests only, and a new database for each run |
| [`hand-changes.mjs`](hand-changes.mjs) | Every one of these tasks done by hand, and nine mistakes on purpose |
| [`guides.mjs`](guides.mjs) | What the owner of the data tells the agent. The facts are the same for both |
| [`postgres/`](postgres/) | The PostgreSQL side: tables, indexes, comments, `reach` and `shortest_path` in SQL, a login that only reads, and the tool server |
| [`hand.mjs`](hand.mjs) | Every question answered by hand through the tools of both setups |
| [`results/`](results/) | What the agents answered in step 2, in the repeat, and to the impossible questions, and what they did in the tasks with changes, without their full transcripts |
| [`run.mjs`](run.mjs) | The runner. `step2 --go` **calls a model** and uses the limits of a subscription |

```sh
cargo build --release -p manjo
cargo build --release -p manjo-engine --example change
node bench/agents/postgres/start.mjs   # needs Docker, and listens on this computer only
node bench/agents/hand.mjs             # 68 of 68 right, 0 lookups differ
node bench/agents/hand-changes.mjs     # 17 of 17 right by hand, 9 of 9 mistakes noticed
node bench/agents/run.mjs plan
node bench/agents/postgres/start.mjs stop
```

CI runs the tests, which need no database and no model.

## Differences between the setups

- **Times.** PostgreSQL has a type for them. ManjoDB v0.1 has none, so they are milliseconds there, and the guide says so.
- **Conditions on the way.** Both can test each edge on the way (S10). In step 2 ManjoDB could not, and an agent had to ask one hop at a time. `reach` in PostgreSQL then needed a recursive query of one's own, and now takes values that each edge must have.
- **Counting and sorting.** SQL does it. With MQL the agent does it itself (S11, L11).
- **Paths.** Both have `reach` and `shortest_path`. In PostgreSQL they are functions that a query can join and filter.
- **The name lookup** is the same: `hand.mjs` compares 200 searches.

**Changed since step 2,** on 2026-12-31:

- The texts of ManjoDB's tools went from 7,634 to 5,707 characters, although they now explain conditions too. That saves about 800 tokens in each request.
- Both setups can test edges on the way.
- The instructions say that the answer about a thing that does not exist is an empty list.

ManjoDB alone was then asked the first eight questions again ([`again.json`](results/again.json)).
