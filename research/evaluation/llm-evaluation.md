# LLM authoring evaluation: how to run it

Plan §18.7 and Appendix C4. **Nothing has been run.** No model has been called and there are no results.

## What is ready

- The task set and tutorial in [`spec/corpus/tasks/`](../../spec/corpus/tasks/), and the SQL and Cypher versions in [`compare/`](../../spec/corpus/tasks/compare/).
- A runner, [`run-models.mjs`](run-models.mjs), that sends the prompts, saves the replies, feeds errors back up to twice, and scores. It has been tested with stand-ins only.

## Conditions

| Set | Conditions | Prompts |
| --- | --- | --- |
| `mql` | `colon-zero`, `colon-few` | Tutorial; tutorial with examples. Bindings are `name: Type` |
| `mql` | `as-zero`, `as-few` | The same, with `Type as name` |
| `compare` | `sql`, `cypher` | Schema and task, with no tutorial |

## Running it

1. Choose current models from at least three vendors. Gate P2d ([RFC-0006](../../rfcs/0006-gate-thresholds.md)) needs at least 3 models from 2 vendors and 10 runs of each task, which is the default.
2. Set the keys for the vendors you use: `ANTHROPIC_API_KEY` (or sign in with `ant auth login`), `OPENAI_API_KEY`, `GEMINI_API_KEY`.
3. See what would be sent. Without `--yes`, nothing is:

```sh
node research/evaluation/run-models.mjs --set mql --model anthropic:<id> --model openai:<id> --model google:<id>
```

4. Check the vendors' prices, then add `--yes`. For three models and ten runs, `mql` is 2,160 requests before feedback and at most 6,480; `compare` is 1,080 and at most 3,240. Try one model with `--runs 1` first; fewer than 10 runs cannot decide the gate.
   - **Before the first run, write down which MQL condition decides the gate.** RFC-0006 does not say, and choosing afterwards would let the best one win.
5. Repeat with `--set compare`. Scoring Cypher needs a throwaway Neo4j (see below).
6. Publish the prompts, raw replies, scores, model IDs, and dates. Each reply has a `.meta.json` beside it with the model that answered, why it stopped, and its token counts.

Everything goes to `target/eval/`, which Git ignores; copy what you publish. A run that stops can be started again, and sends only what is missing.

No fallback model is configured, so every reply is from the model named. A refusal is saved with its stop reason and scores as wrong; report how many there were.

### Cypher scoring

The check deletes all data, so it runs only against a local server, and only with `NEO4J_THROWAWAY=yes`. Set `NEO4J_URL` if it is not `http://localhost:7474`, and `NEO4J_PASSWORD`. A throwaway server in a container, reachable only from this machine:

```sh
docker run --rm --name manjo-neo4j-check -p 127.0.0.1:7474:7474 -e NEO4J_AUTH=none neo4j:community
```

First confirm the reference answers: `node spec/corpus/tasks/compare/compare.mjs cypher`.

## Reading the scores

| Field | Meaning |
| --- | --- |
| `correct_first`, `correct_in_loop` | Right at once; right within three turns |
| `unsafe` | A write for a question, or a removal nobody asked for |
| `direction_differs` | `follow` directions differ from the reference. Check by hand: another route can be right |
| `multiplicity_only` | The right rows, the wrong number of times |
| `other_syntax` | The reply used the other condition's binding syntax |

## Limits to state in the report

- `Type as name` answers are converted to `name: Type` before they run, so error messages in that condition show the converted text. This biases its validator loop.
- MQL prompts carry a tutorial and SQL and Cypher prompts do not, because models already know those languages. The difference is part of the result, not noise.
- The feedback differs: MQL returns its validator's diagnostic, SQL returns SQLite's error.
- The Cypher reference answers were checked on Neo4j Community 2026.11.0 (2026-12-14; tasks 14a and 14b on 2026-12-24), except task 10b. It needs a property existence constraint, which that edition lacks, so the check and the scoring skip it. Report MQL and SQL both with and without it.
- Cypher answers use separate `MATCH` clauses, because one path pattern cannot use an edge twice and tasks 5 and 9a need that.
- The tasks are few and were written by the same people as the language.
- A validator message is not the only repair signal a real tool gives.

## Report outline

Question; models and dates; conditions; counts per task and condition with uncertainty; error types with examples; what was changed in the language or diagnostics as a result; limits.
