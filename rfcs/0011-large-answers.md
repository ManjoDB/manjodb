# RFC-0011: Answers on large graphs

**Date:** 2027-01-02. **Status:** accepted 2027-01-02. **Plan:** [`large-graphs-plan.md`](large-graphs-plan.md), L1 to L3.
**Builds on:** [RFC-0002](0002-mql-v0-1.md) (reads and pages), [RFC-0005](0005-protocol-v1-values-errors.md) (responses and errors), [RFC-0007](0007-paths.md) (paths), and [RFC-0010](0010-edge-conditions.md) (conditions).

## 1. Motivation and scope

With 10 million edges, 41 of 155 questions were refused. Three changes give an answer where there is a useful one:

- **`shortest_path`** may search from both ends. Its answer stays the same, apart from one field when there is no path.
- **`reach`** can say how many results there are, and show only the nearest.
- **A page of a read** can end early, and go on from there.

One principle holds for all three: **an answer that is not whole says so, in a field that a program can test.**

**Non-goals:** pages for `reach`; a second page with `distinct`; counting or sorting in MQL; estimates; a count that stops at a limit.

## 2. `shortest_path` without a path

Which path is returned does not change: the one of RFC-0007 §3 and §5, whichever way it is found.

If there is none, `complete` now means:

| `complete` | Meaning |
| --- | --- |
| `true` | There is no path of any length |
| `false` | There is none within `max_depth`, and a longer one **may** exist |

`true` is a promise, and `false` is not. **Implementations may differ in whether they can give the promise,** because a search from the target can run dry where one from the start does not, and the other way round. Until now, `complete` was tied to the search from the start.

`reach` is not affected. There, `complete` keeps its exact meaning.

## 3. `reach` with `nearest`

```json
{
  "start": {"type": "Service", "key": "key", "value": "identity"},
  "steps": [{"direction": "in", "types": ["DEPENDS_ON"]}],
  "max_depth": 6,
  "nearest": 50
}
```

| Field | Meaning | Default |
| --- | --- | --- |
| `nearest` | Show at most this many results, 0 to 10,000, and count them all | Show all, or fail |

The response has two more fields, and only if `nearest` was given:

```json
{"results": ["… 50 of them …"], "total": 194975, "total_by_depth": [0, 37, 4210, 190728], "complete": true}
```

- **`results`** are the first ones in the order of RFC-0007 §3: by depth, then by node ID, then by position. With 0 there are none.
- **`total`** is how many results the same request has without `nearest`. It is exact. If it is larger than the number of `results`, some are not shown.
- **`total_by_depth`** has one number for each depth, from 0 to the deepest result. They add up to `total`. Depth 0 has the start, if `include_start` asks for it.
- A node that is reached at two positions counts twice, as it is listed twice.
- `objects` holds what the shown results name, and nothing else.
- `nearest` together with `max_nodes` is `invalid_request`. They say opposite things about too many results.

**Without `nearest` nothing changes.** Too many results are still `budget_exceeded`, and the message now names `nearest`.

**The limit of edges is 10 million with `nearest`,** and stays 100,000 without. A count does not read the nodes, and most of the time of a `reach` goes into the answer. A search that passes the limit is refused, because its count would be wrong. The time limit of 10 seconds holds as always.

*Raised from 2 million on 2027-01-02, by the owner, after counts of 7 to 8 million edges had taken about 4 seconds ([measured](../research/large-graphs/raw/count-d2.txt)).* **The price is memory:** about 100 bytes for each result, so up to about 1 GB for 10 million, while the request runs. A server that answers many at once (M5) has to limit how many of these run together.

## 4. A page that ends early

A page of a read may stop before it has `take` rows, if it has looked at its limit of edges or has run out of time.

| When it stops | Result |
| --- | --- |
| **It has rows** | The page, with `has_more: true` and a cursor |
| **It has none** | The error, `budget_exceeded` or `deadline_exceeded` as before, with `details: {"cursor": "…"}` |
| The read has `distinct` | The error without a cursor, as before |

`page` has a new field, `stopped_by`: `"take"`, `"examined_edges"`, `"time"`, or `null` on the last page.

- **Why an error for a page without rows.** `"rows": []` would look like "there are none", to a hurried person and to an AI agent. An error cannot be read that way. Its message says "nothing found in the first 100,000 edges; go on with the cursor".
- **`has_more: true` after an early stop means "perhaps".** The next page may be the last, and have no rows. Then it says `has_more: false`, and that is a real end. With `"take"` it means what it did: there is at least one more row.
- **Every page gets on.** It looks at one new edge or more, whatever the limit. Edges that are read again to find the place of the cursor do not count.
- **All pages together** give each row that one large page would give, in the same order and once. This holds if nothing is written in between, as for cursors now.
- **A node with many edges is no longer refused before it is read,** except with `distinct`. Plan §9.8 wanted an early refusal there.
- **Where a page stops is not part of the contract.** It depends on the implementation, and with the time limit on the machine. `manjo-ref` works through whole clauses, so it never ends a page early, and fails as before.
- The limit for the size of a page stays an error. A smaller `take` avoids it.
- **A query without `take`** could not use its cursor until now: a cursor can only be sent after a `take`, and adding one made it another query. Such a query now counts as one with `take 100`, which it means (RFC-0002 §5.3). *Found while building this, and added on 2027-01-02.*

This replaces the last sentence of the first rule of RFC-0002 §5.3, "if that cannot be done within budget, the request fails", and "none returns a partial result" of §7, for reads without `distinct`.

## 5. Command line and tools

- `manjo reach --nearest 50`. The table ends with "194975 results, the nearest 50 are shown", and the number at each depth.
- `manjo run` prints the rows, and then that the page ended early, with the command for the next one. **It never goes on by itself.**
- **For AI agents,** the tool `reach` uses `nearest` for its `limit`. So `total` works for large answers too. `total_by_type` needs each node to be read, so it is given up to 10,000 results, and `total_by_depth` above that.
- The tool `run_read_query` gives a hint when a page ends early: "These are not all rows. The search stopped after 100,000 edges. Go on with the cursor."

## 6. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| `complete: false` promises nothing | Define it by the search from the start, as before | The engine would have to finish that search only to fill in this field. That is the cost that searching from both ends avoids |
| `nearest` | A `count: true` beside `max_nodes` | Two fields for what one says. 0 is the count |
| An exact count or an error | "At least 200,000" | It looks like a number, and would be used as one |
| `total_by_depth` | A count for each type | It needs each node to be read: up to a million reads for one number |
| A page that ends early by itself | A field to ask for it | Everyone would have to know it before the first refusal. Nobody relies on the old rule yet |
| An error for a page without rows | An empty page with `has_more: true` | See §4 |

## 7. Test plan

- **Both ends against one:** the random comparison of the engine with `manjo-ref`, which keeps the search from the start. Paths must be equal. If the engine says `complete: true`, `manjo-ref` must find no path at any depth.
- **`nearest` against all:** on random graphs, results with `nearest: n` are the first `n` without it, and `total` is their number.
- **Pages against one:** random reads with limits of 1 to 20 edges, page after page, give the rows of one read with no limit.
- Cases in the corpus for each row of §4, a node with more edges than the limit, and each new error.
- One planted mistake for each part.

**Checked while drafting:** a throwaway script compared the search from both ends with the one from the start on 22 million random graphs of up to 7 nodes and 13 edges, with patterns of 1 to 3 steps, `finish`, and `ends_at`. The side to go on from was drawn at random. In the 6.7 million cases with a path, both named the same edges and the same position. Of 15.3 million without one, only the search from both ends could promise "none at all" in 363 thousand, and only the other in 628 thousand. It never made that promise wrongly. Conditions on edges were not part of it.

## 8. Questions, settled on acceptance

The owner accepted each recommendation.

| Question | Recommendation |
| --- | --- |
| May `complete` on a missing path differ between implementations (§2)? | **Yes.** `true` stays a promise |
| Is a page without rows an error with a cursor, and not an empty page (§4)? | **Yes.** It is less handy for programs, and safer for everyone who reads the answer |
| Should `manjo run` go on by itself? | **No.** It could run for minutes without being asked |

**Bias.** As the plan says: these rules were written after seeing which tasks failed.

## 9. Changes elsewhere, when this is accepted

| Document | Change |
| --- | --- |
| RFC-0002 §5.3, §7; RFC-0005 §3.1; RFC-0007 §2, §5, §6, §7 | Point here |
| Plan §9.7, §9.8 | `nearest` and its limit; no early refusal of a node with many edges |
| `spec/` | `paths.schema.json`, the protocol's `page`, the corpus, and the texts of the tools |
