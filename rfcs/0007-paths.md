# RFC-0007: Paths

**Date:** 2026-12-24. **Status:** accepted 2026-12-24. **Milestone:** M2 (M2.1 in [`ManjoDB-Core-Plan.md`](../ManjoDB-Core-Plan.md)).
**Builds on:** plan §9.7 and §9.8 ([`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md)), RFC-0001, [RFC-0002](0002-mql-v0-1.md), and [RFC-0005](0005-protocol-v1-values-errors.md).

## 1. Motivation and scope

A query in `mql.v0_1` follows a fixed number of edges. Some questions have no fixed number: what is affected, directly or indirectly, and by what chain of records? Two operations answer them:

- **`reach`** finds everything that can be reached from a node, with one example path to each result.
- **`shortest_path`** finds one shortest path from a node to another.

Plan §9.7 fixes the simple case, where every hop follows the same edges. This RFC adds **repeating patterns**, such as "from a material to a process that consumes it, then to a material that process produces, and again", and settles what the plan left open.

**Non-goals:** MQL syntax for paths; weighted paths; listing all paths; either-direction hops; general path expressions; conditions on the nodes along a path. Conditions on the edges came later, with [RFC-0010](0010-edge-conditions.md).

No query for the [reference tasks](../research/product-proof/reference-tasks.md) is written here, because that list is not frozen. The example is a different application.

## 2. The request

```json
{
  "start": {"type": "Material", "key": "name", "value": "ore"},
  "steps": [
    {"direction": "in", "types": ["CONSUMES"]},
    {"direction": "out", "types": ["PRODUCES"]}
  ],
  "finish": {"direction": "in", "types": ["NEEDS"]},
  "max_depth": 16,
  "show": {"nodes": {"Material": ["name"], "Process": ["name"]}}
}
```

| Field | Meaning | Default |
| --- | --- | --- |
| `start` | `{"id": "1"}`, or a type and a property declared unique on it | Required |
| `target` | The same form. `shortest_path` only | Required there |
| `steps` | 1 to 8 steps, repeated in order. Each is a direction, `in` or `out`, and 1 to 16 relationship types | Required |
| `finish` | One more step, which may end a path after any number of whole rounds, including none | None |
| `ends_at` | Which positions (§3) count as results: step numbers from 1, and `"finish"` | All |
| `max_depth` | The most hops, 1 to 32. `finish` counts as a hop | Required |
| `max_nodes` | The most results, 1 to 10,000. `reach` only | 10,000 |
| `nearest` | Show at most this many, 0 to 10,000, and count all ([RFC-0011](0011-large-answers.md) §3). Not with `max_nodes`. `reach` only | None |
| `include_start` | Also return the start, at depth 0. `reach` only | `false` |
| `min_depth` | 0 or 1. `shortest_path` only (§5) | 0 |
| `show` | Property names to return: `nodes` by node type, `edges` by relationship type (§6). The two were split on 2026-12-24, after acceptance, because a node type and a relationship type may share a name | None |

One step gives the simple case: `[{"direction": "in", "types": ["DEPENDS_ON"]}]` follows incoming `DEPENDS_ON` edges at every hop.

`out` goes the way the edge points, like `to` in MQL. `in` goes against it, like `from`.

## 3. Meaning

**Position.** After a hop by step *n*, the path is at position *n*. After the last step the pattern starts again. A hop by `finish` ends the path at position `finish`.

**What is reached.** A node is reached at a position if some path of at most `max_depth` hops leads there. A path may use a node or an edge more than once, as in MQL, where two names may stand for one object.

**Results.** `reach` returns each node **once for each position** at which it is reached, with:

- its **depth**, the smallest number of hops to it at that position;
- a **witness**, one path of that length. Of several, it is the one whose list of edge IDs comes first, comparing the first edge, then the second, and so on, by number.

With one step there is one position, so each node appears once, as plan §9.7 says. The same holds when the relationship types lead to different node types at each position. It does not hold in general: if Ann mentors Ben and Cy, and Cy reports to Ben, then with the steps "mentors, reports to" Ben is at position 1 (someone Ann mentors) and at position 2 (someone they report to). Returning only the nearer would hide the second answer.

**The start** is searched through but not returned, however it is reached again. `include_start` returns it once, at depth 0 and position 0, whatever `ends_at` says.

**Order.** Results are ordered by depth, then node ID, then position, with `finish` last.

**Cycles** end the search, because each node is expanded at most once for each position.

**Completeness.** `complete` is `false` when a path that could go on was stopped by `max_depth`. There may then be more results. When it is `true`, there are none at any depth.

### Example

Processes 4 (smelt) and 5 (melt) each consume ore (1) and produce steel (2). Process 6 (draw) consumes steel and produces wire (3). Process 7 (recycle) consumes wire and produces steel. Order 8 needs wire, and order 9 needs ore.

| Edge | | Edge | |
| --- | --- | --- | --- |
| 1 | 4 `CONSUMES` 1 | 6 | 6 `PRODUCES` 3 |
| 2 | 5 `CONSUMES` 1 | 7 | 7 `CONSUMES` 3 |
| 3 | 5 `PRODUCES` 2 | 8 | 7 `PRODUCES` 2 |
| 4 | 4 `PRODUCES` 2 | 9 | 8 `NEEDS` 3 |
| 5 | 6 `CONSUMES` 2 | 10 | 9 `NEEDS` 1 |

The request in §2 returns:

| Depth | Node | Position | Witness edges |
| --- | --- | --- | --- |
| 1 | 4, smelt | 1 | 1 |
| 1 | 5, melt | 1 | 2 |
| 1 | 9, order | finish | 10 |
| 2 | 2, steel | 2 | 1, 4 |
| 3 | 6, draw | 1 | 1, 4, 5 |
| 4 | 3, wire | 2 | 1, 4, 5, 6 |
| 5 | 7, recycle | 1 | 1, 4, 5, 6, 7 |
| 5 | 8, order | finish | 1, 4, 5, 6, 9 |

- Order 9 is found after no rounds at all, because it needs ore itself.
- Steel is reached by edges 1, 4 and by 2, 3. The first list comes first.
- Recycling leads back to steel, which is already found, so the search ends. `complete` is `true`.

## 4. Checks before running

- A type that is not in the schema is `unknown_type`. A start property that is not unique is `property_not_unique`.
- **A step that can never match is `endpoint_not_allowed`.** From the start's type, the server works out which node types can occur at each position over any number of rounds. Each relationship type in a step, and in `finish`, must be able to leave at least one of them in the step's direction. This catches a direction written the wrong way round, which would otherwise return nothing and look like "nothing is affected".
- A start or target that does not exist is `not_found`, and the message says which. It is not an empty result: "no such service" and "nothing depends on it" are different answers during an incident.
- A start or target value uses the errors of MQL: `invalid_value` if it is not a wire value, `parameter_kind` if it is of the wrong kind, and `invalid_id` for a malformed ID.
- Any other malformed request, including a repeated type in a step or a position in `ends_at` that the request does not have, is `invalid_request`.

## 5. `shortest_path`

- It returns the witness of §3 for the target. If the target is reached at several positions, the smallest depth wins; at equal depth, a step comes before `finish`.
- `ends_at` limits which positions count. Without it, a path that ends in the middle of a round is an answer.
- If the target is the start, the result is a path of no hops. With `min_depth: 1`, it is the shortest path that leaves the start and comes back, which answers "is this in a cycle?".
- If there is none, `path` is `null` and `outcome` is `no_path_within_depth`. `complete: true` then promises that there is none of any length. `false` promises nothing, since 2027-01-02 ([RFC-0011](0011-large-answers.md) §2).

## 6. The response

```json
{
  "results": [
    {"node": "2", "depth": 2, "position": 2, "path": {"nodes": ["1", "4", "2"], "edges": ["1", "4"]}}
  ],
  "complete": true,
  "objects": {
    "nodes": {"2": {"type": "Material", "properties": {"name": "steel"}}},
    "edges": {"4": {"type": "PRODUCES", "properties": {}}}
  },
  "meta": {"snapshot": "s-81232", "commit_seq": 9042, "catalog_epoch": 14, "examined_edges": 12}
}
```

(Shortened to one result and two objects.)

- `shortest_path` returns `outcome` (`found` or `no_path_within_depth`), `position`, and `path` instead of `results`. `complete` is given only when there is no path.
- **`objects`** holds each node and edge named in the response once, however many paths share it, with its type and the properties asked for in `show`. Without this, an application would fetch the name of every result one at a time.
- A property missing on an object is `null`. A name in `show` that the type does not declare is `unknown_property`, unless the type allows undeclared properties.
- Values are written as in RFC-0005 §2.

## 7. Budgets

| Budget | Value |
| --- | --- |
| Edges examined, deadline, output size | As for a read (plan §9.8). A `shortest_path` may search from both ends, and counts the edges of both ([RFC-0011](0011-large-answers.md)) |
| `max_depth` | At most 32 |
| Results | `max_nodes` |

- Exceeding a budget is an error, never a shorter list or a false "no path". As with reads, implementations may differ in whether a request exceeds the edge budget (RFC-0002 §7).
- Paths have no paging in v0.1. A request that is too large is narrowed by depth, types, or `ends_at`, or asks for the `nearest` only. That may look at 10 million edges, since it shows little.
- **The depth limit rises from the plan's 16 to 32.** Each stage of a two-step pattern takes two hops, so 16 allows only 8 stages, and the reference applications define 10. Depth is not what makes a search expensive: the number of edges is, and it has its own budget.

## 8. Command line

```sh
manjo reach --fixture <folder> --start Material.name=ore \
  --step in:CONSUMES --step out:PRODUCES --finish in:NEEDS --max-depth 16 --show Material.name
```

The plan's shorter form, `--direction in --types DEPENDS_ON`, stays for one step. `manjo shortest-path` adds `--target`. Results print as a table or, with `--format json`, as in §6. A table ends with a note when `complete` is `false`.

## 9. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| One result for each position | One for each node | Hides answers when a node is reached in two ways (§3) |
| Witness defined by its edge list | "Whichever the search finds first" | Ties the answer to one algorithm. A SQL version could not be compared with it. The search in plan §9.7 finds the same path |
| A repeating list and one `finish` | General path expressions | Much more to specify and learn. The list covers the two reference applications' patterns |
| `finish` as a field | Two requests | The number of second requests would depend on the data |
| Error for an impossible step | An empty result | A reversed direction would look like a real answer |
| `max_depth` required | A default | A default would silently decide how far "indirectly" goes |

## 10. Test plan

- The example in §3 as corpus cases, with others for: a cycle, a self-loop, parallel edges, a node at two positions, `finish` after no rounds, a tie between witnesses, `complete` at the exact depth, an impossible step, and each error.
- A property test against brute force: list every path on small random graphs and compare results, depths, and witnesses.
- The PostgreSQL version (M2.3) and the engine (M4) give the same results, depths, positions, and witnesses.

**Checked while drafting:** a throwaway script compared a breadth-first search with brute force on 6,000 random graphs of up to 5 nodes and 7 edges. Results, depths, witnesses, and shortest cycles agreed in all of them, and searching further never found more when `complete` was `true`. A node was reached at two positions in 1,486. The §3 table is that script's output.

## 11. Questions, settled on acceptance

The owner accepted each recommendation.

| Question | Recommendation |
| --- | --- |
| Should a step be able to test a property of the edge, such as `environment = "prod"`? | **Not in v0.1.** It brings part of MQL's conditions into a second place. But filtering results afterwards gives wrong answers, so an application that needs it cannot use `reach`. Ask in the interviews (M2.5), and add it if teams need it. *Added on 2026-12-31 by [RFC-0010](0010-edge-conditions.md)* |
| Is a node once per position right, or is once per node easier to use? | **Once per position.** It is the same for simple paths, and loses nothing for the others |
| Is `min_depth: 1`, for finding cycles, worth having? | **Yes.** It is a small rule, and a cycle cannot otherwise be found without one request for each neighbor |
| Should `show` return properties? | **Yes**, for the reason in §6 |

**Bias.** `min_depth`, `finish`, `show`, and the depth of 32 each also make a draft reference task expressible. They are justified above by the applications, but whoever judges gate P1 should know it.

## 12. Changes elsewhere (made 2026-12-24)

| Document | Change |
| --- | --- |
| Plan §9.7 | Point here; each node once *for each position*; `finish`, `show`, `complete` |
| Plan §9.8 | Maximum depth 32 |
| `spec/` | [`paths.schema.json`](../spec/paths.schema.json) for requests and responses; [`corpus/paths/`](../spec/corpus/paths/) |

No new error code is needed.
