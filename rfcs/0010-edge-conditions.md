# RFC-0010: Conditions on the edges of a path

**Date:** 2026-12-31. **Status:** accepted 2026-12-31, and built the same day. **Milestone:** M4 (T24 in the [plan](m4-implementation-plan.md)).
**Builds on:** [RFC-0007](0007-paths.md), whose §11 left this open, and the conditions of [RFC-0002](0002-mql-v0-1.md).

## 1. Motivation and scope

"What is affected if this service fails, counting only `prod` records?" could not be asked with `reach`, which followed edges by type only. Two results say that it matters:

- **Reference task D1-10** was the only one of 27 that failed even with larger budgets, and for this reason ([result](../bench/tasks/README.md)).
- **The agent experiment:** question S10 took an agent 8 calls with ManjoDB, and 2 with PostgreSQL ([result](../research/agent-experiment.md), §8).

Filtering the results afterwards is no way out. It loses a node whose shortest path fails the condition while a longer one passes. On random graphs that gave a wrong answer in 179 of 1,285 cases.

RFC-0007 wanted to ask teams first whether they need this. Nobody has been asked, so these two results stand in for that.

**Non-goals:** conditions on nodes; conditions that compare one edge of a path with another, such as rising times; weights; an MQL form of paths; "the most recent" of something, which needs sorting.

## 2. The request

A step, and `finish`, may have a `where`. The request may have `params`.

```json
{
  "start": {"type": "Service", "key": "key", "value": "identity"},
  "steps": [
    {"direction": "in", "types": ["DEPENDS_ON"], "where": "e.environment = $env"}
  ],
  "params": {"env": "prod"},
  "max_depth": 6
}
```

| Field | Meaning | Default |
| --- | --- | --- |
| `where` | A condition as after `where` in MQL. `e` is the edge that the step would take, and the only name there is | Every edge |
| `params` | The values of the parameters in all conditions, as for a query | None |

It is the same language as in a query: the same comparisons, `and`, `or`, `not`, `is missing`, and the same rule for missing values. Everything MQL can read from an edge can be used, `e._id` included.

## 3. Meaning

**A step takes an edge only if its condition is true.** False and unknown both mean no, so an edge without an `environment` does not pass `e.environment = "prod"`, nor `e.environment != "prod"`.

**One rule covers the rest:** the answer is that of RFC-0007 on a database where each step meets only the edges that pass its condition. Depths, witnesses, positions, order, and `complete` follow from it.

- A condition belongs to its step, and not to the path so far. So a node still has to be looked at only once for each position.
- `complete: true` means that nothing more is reached under these conditions.
- **Examined edges** counts those that fail too, as in RFC-0002 §7.

### Example

Each service depends on the next: checkout (3) on identity (1) by edge 1 in `staging`; billing (2) on identity by edge 2 in `prod`; checkout on billing by edge 3 in `prod`; portal (4) on checkout by edge 4, with no environment. The request of §2 returns:

| Depth | Node | Witness edges | Without the condition |
| --- | --- | --- | --- |
| 1 | 2, billing | 2 | The same |
| 2 | 3, checkout | 2, 3 | Depth 1, by edge 1 |
| — | 4, portal | Not reached | Depth 2, by edges 1, 4 |

## 4. Checks before running

- **Each relationship type of the step must have every property that the condition names,** or allow undeclared ones. Otherwise it is `unknown_property`. Without this, all edges of one type would silently drop out.
- The errors are those of MQL: `syntax_error`, `type_mismatch`, `mixed_and_or`, `unbound_name` for a name other than `e`, and so on. The message begins with the step it is about.
- `params` follow RFC-0002 §4. A parameter used in several conditions needs a value that fits all of them. One that no condition uses is `unused_parameter`.
- The limits of a document hold for each condition (RFC-0002 §7).
- `endpoint_not_allowed` goes by the schema alone, as before.

## 5. An empty answer

A misspelled value, such as `"production"` for `"prod"`, gives an empty list that looks like "nothing is affected". The response does not change, but the tool for AI agents does what it does for queries: if nothing is reached and there are conditions, it searches once more without them and says how many nodes that reaches.

## 6. Cost

Without a condition, a search reads only the lists of edges. With one, it also reads each edge that it looks at. Measured on Windows in the finished engine, on 9,000 nodes and 90,000 edges in the cache, which is close to the budget of 100,000: a search that reaches everything took 292 ms (median of 15), 399 ms with one comparison, and 453 ms with three. That is far below the limit of 10 seconds. From a cold disk it is slower, and that is not measured.

## 7. Command line and tools

```sh
manjo reach --fixture <folder> --start Service.key=identity \
  --step in:DEPENDS_ON --where 'e.environment = $env' --param env=prod --max-depth 6
```

`--where` belongs to the `--step` or `--finish` before it. The tools `reach` and `shortest_path` take the fields of §2.

## 8. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| A condition written as in MQL | A list such as `[{"property": "environment", "is": "=", "value": "prod"}]` | A second language for conditions. It would soon need "one of these values", "or", and "missing", and then rules of its own for each. MQL has them, they are tested, and people and agents know them already |
| A `where` on each step | One for the whole request | `finish` and the steps follow different types, with different properties |
| The fixed name `e` | Property names alone, or a name of one's own | The parser would need a second form of names; or one more field, for nothing |
| An error if one type lacks the property | Treat it as missing | Every edge of that type would drop out without a word |
| Parameters | Values in the text only | An application would paste values into text, which is how injection starts |

## 9. Test plan

- The example of §3 in the path corpus, with cases for: a missing value, `finish` with a condition of its own, two steps with different ones, parallel edges of which one passes, `complete` at the exact depth, a parameter in two conditions, and each error of §4.
- **Against brute force:** the test of RFC-0007 that lists every walk on small random graphs gives its edges values and its steps conditions. It works them out without MQL.
- Conditions in the random comparison of the engine with `manjo-ref`, and one planted fault for them.
- D1-10 is written with `reach`, and is right on both sets of data. S10 takes one call by hand.

**Checked while drafting:** a throwaway script compared this search with a list of every path on 6,000 random graphs of up to 5 nodes and 7 edges. Results, depths, and witnesses agreed in all of them, as did the comparison with a copy, and searching further never found more when `complete` was `true`.

## 10. Questions, settled on acceptance

The owner accepted each recommendation.

| Question | Recommendation |
| --- | --- |
| A condition written as in MQL, or a list of comparisons? | **As in MQL** (§8). Its price: programs build a text, with parameters for the values |
| Conditions on the nodes along the way too, such as "only through services of tier 1"? | **Not now.** Nothing has asked for it. A second name beside `e` could add it later without changing anything here |
| Different conditions for two types in one step? | **Not now**, for the same reason |
| In v0.1? The plan has it for v0.2 or later | **Yes.** It is one check in a search that exists |

**Bias.** This makes a frozen reference task pass after its failure was seen. Gate P1 needs 25 of 27, and 26 passed without it, so it does not change that result.

## 11. Changes elsewhere (made 2026-12-31)

| Document | Change |
| --- | --- |
| Plan §9.7, §9.8 | Conditions on edges move from v0.2 to v0.1 |
| RFC-0007 §1, §11 | Point here |
| `spec/` | `where` and `params` in `paths.schema.json`; 41 cases in `corpus/paths/` on the new fixture `corpus/conditions/`; the texts of the tools |
| M4 plan | T24 |
| `bench/tasks`, `bench/agents` | D1-10 and S10. The functions for PostgreSQL got a similar option, `edge_has`, so that a later comparison stays fair |
