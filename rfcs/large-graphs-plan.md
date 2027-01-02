# Plan: questions on large graphs

**Date:** 2027-01-02. **Status:** accepted and built on 2027-01-02. §6 has the results. **Follows** the [report on the core](../research/core/report.md) §3, where 44 of 155 questions on 10 million edges got no answer.

**In one sentence:** answer what has a short answer, say how large the rest is, and never cut an answer without saying so.

## 1. What the 44 are

Measured on 2027-01-02 with a [script](../research/large-graphs/need.mjs) that searches without limits ([d1](../research/large-graphs/raw/d1.txt), [d2](../research/large-graphs/raw/d2.txt)).

| | Questions | What is in the way |
| --- | --- | --- |
| **The answer is almost everything** | 27 | The search passes 1.9 to 10 million edges. `svc-0000000` affects 948,366 of 950,000 services. (D2-08, 3 of the 27, is not in the script) |
| **The list is long** | 10 | 14,033 to 194,975 results, and `reach` returns at most 10,000 |
| **One path, found the expensive way** | 2 | D2-04: a chain of 3 hops takes 2.9 million edges |
| **A page that finds too little** | 2 | D1-14 and D2-12: a page is refused once it has looked at its limit of edges, even if the next one would match |
| **Not refused by ManjoDB** | 3 | D1-14, D1-15, and D2-11: the test program stopped reading pages after a while. The report counted these wrongly |

**For most of them, refusing the full list is right.** Nobody can use a list of 948,366 services. What is missing is the sentence "948,366 services, and these are the nearest".

**A warning about the data.** That everything reaches everything may come from the made-up data, where a job reads about 20 datasets. How dense real graphs are is not known.

## 2. What to build

### L1. Search for one path from both ends

`shortest_path` searches from the start until it meets the target. Searching from both ends, always on the cheaper side, finds a path of the same length for far less. On 200 pairs of a dataset and a dashboard:

| | Edges, median | Most | Pairs over the usual limit of 100,000 |
| --- | --- | --- | --- |
| From the start, as today | 767,785 | 6,511,863 | **183 of 200** |
| From both ends | 4,824 | 33,450 | **0 of 200** |

All 200 agree on the length. This is the largest gain in the plan, and "how did this reach that?" is a question of real incidents.

- **The same path as today.** RFC-0007 names one of several shortest paths, by its edge IDs. The script compares lengths only, so this part is still to be shown.
- **One small rule is needed.** If there is no path, the search from the target may know it where today's search stopped at `max_depth`. `complete` must then say the same in the engine and in `manjo-ref`.
- A path back to its own start (`min_depth: 1`) stays as it is at first.

**Done when** the random comparison with `manjo-ref` finds no difference, and the 204 pairs of the script are answered with the usual limits.

### L2. How many, and the nearest

`reach` gets one field, `nearest`, from 0 to 10,000. The answer then has the nearest results, `total`, and the number at each depth. With `nearest: 0` it only counts.

- **Only when asked for.** Without the field, too many results stay an error, as now. The error names the field.
- **The count is exact or not given.** If the search runs into its limit of edges, it is refused, and no "at least" is made up.
- **It is cheap.** In T21 a search over 10,000 edges took 3 ms, and 83 ms with the full answer. Most of the time goes into the answer.
- **Counting needs a higher limit of edges than 100,000,** or it does not help with large graphs. See §5.

**Done when** D1-09 is answered for `svc-0005000`, and the tool for AI agents has the field too.

### L3. A page that can go on

A page of an MQL read that reaches its limit of edges returns the rows that it has, with `has_more` and a cursor. Today it fails, and there is no way on.

- **A page without rows stays an error,** which now carries the cursor: "nothing in the first 100,000 edges; go on from here". An empty page would look like "there are none", above all to an AI agent.
- **A hub is no longer refused at once.** A node with 111,381 edges is read over two pages.
- **With `distinct` nothing changes.** It has no second page in v0.1.
- The same for the time limit, if the page has rows.
- This changes RFC-0002 §5.3 and §7, where a page that cannot finish fails.

**Done when** D1-14 and D2-12 are answered with the usual limits, and reading in pages gives the same rows as reading at once, in random tests with tiny limits.

### L4. Measure again

The 155 questions once more, with a test program that reads to the end, and the gates S2 to S5, so that nothing got slower. The report gets the new numbers beside the old.

## 3. What this changes, and what not

| | Now | After |
| --- | --- | --- |
| Questions without an answer | 44 | **About 36** |
| of these, with a count and the nearest instead of a list | 0 | About 10, and more with a higher limit |
| Wrong answers | 0 | 0 |

**The number does not fall much, and that is expected.** Of the 36, 33 ask for a complete list, and 3 for a count that passes 4.5 to 9 million edges. The reference tasks are frozen, so a count does not pass for a list.

**Bias.** L3 helps three tasks that answered nothing in T21. If gate P1 counted a task as passed once it answers one question at this size, it would go from 22 to 25 of 27, and 25 are needed. Whoever decides P1 should know that this plan was written with those tasks in view.

## 4. Order

1. **RFC-0011,** a short one with the rules for L1 to L3, for the owner to accept.
2. **L1,** because it gains the most and changes the least.
3. **L2, then L3.** Each comes to `manjo-ref` first, then the engine, the command line, and the tool for agents.
4. **L4.**

**Left out:** pages for `reach`, because each page would search again from the start; counting and sorting in MQL, which the plan has for v0.2; and "which ones are *not* used", which D2-11 needs to be quick.

## 5. Questions, settled on 2027-01-02

The owner accepted each recommendation.

| Question | Recommendation |
| --- | --- |
| Build all of L1 to L4? | **Yes.** If only one, then L1 |
| How many edges may a search with `nearest` pass? | *Raised to 10 million by the owner on the same day, after counts of 7 to 8 million edges had taken about 4 seconds.* Before: **2 million,** if L4 shows that it stays within 10 seconds. In plain arrays in memory, 2 million took 0.3 seconds; the engine will be slower, and slower still right after a start |
| May a page return fewer rows than asked for, and say so? | **Yes.** It is the only change here to a rule that programs may rely on, and nobody relies on it yet |

## 6. Results

Measured on 2027-01-02 on Windows, with the same 155 questions, on a database that was read from the disk at first. Raw: [d1](../research/large-graphs/raw/tasks-d1.json), [D1-09](../research/large-graphs/raw/tasks-d1-09.json), [d2](../research/large-graphs/raw/tasks-d2.json).

| | T21 | Now |
| --- | --- | --- |
| Wrong answers | 0 | 0 |
| Refused, with the larger limits of the test | 44 (3 of them by the test itself) | **33** |
| Refused, with the usual limits | 45 | **35** |
| Tasks that answered none of their questions | 5 | 2: D2-05 and D2-08 |

- **L1. One path:** all 200 pairs are answered, and have the right length ([raw](../research/large-graphs/raw/ask.txt)). 7.5 ms at the median, 30 ms at p95. The widest search looked at 75,706 edges, and not at 33,450 as the script of §2 had said: the engine also counts the edges of `finish` on the side of the start. The usual limit is 100,000, so a denser graph can still reach it.
- **L2. Counts:** without a condition, each count of 0.3 to 10 million edges took 0.2 to 9 seconds ([d1](../research/large-graphs/raw/count-d1.txt), [d2](../research/large-graphs/raw/count-d2.txt)). The owner then raised the limit from 2 to 10 million edges.
  - **With a condition it is much slower,** because each edge has to be read. Three of four counts of only `prod` records ran into the 10 seconds. They take 12 to 55.
  - **Right after a start it can be too slow too.** Two of eight counts of D1-09 ran out of time at first, and took at most 6 seconds with the data in memory.
- **L3. Pages:** D1-14, D1-15, D2-11, and D2-12 are answered with the usual limits. They read much of the graph: D1-14 took 6 minutes, and the others 3 to 40 seconds.
- **Nothing got slower.** The engine before and after, with the same requests on 1 million edges: lookups 0.05 ms, one hop 0.05 ms, three hops 0.26 and 0.20 ms, `reach` 0.91 and 0.87 ms at the median. At p99, `reach` took 6.8 and 7.2 ms, which is within what repeated runs differ by. One path went from 0.27 to 0.12 ms, and from 2.8 to 0.2 ms at p99. **The gates S2 to S5 were not run again:** they need the large set on the Linux machine.

**D1-09 is asked differently now.** It asks how many, and uses `nearest: 0` instead of counting a list. The other 33 ask for complete lists.

**Found on the way:** the cursor of a query without `take` was refused, although the printed advice said to use it. And no test noticed one kind of wrong path. Both are repaired.
