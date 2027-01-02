# A second look: impossible questions and changes

**Date:** 2026-12-31. **Status:** The owner started both parts on 2027-01-02. **Both ran on the same day, and both ended in a tie** (§8 and §9). It follows the [first look](agent-experiment.md), where ManjoDB and PostgreSQL gave equally many right answers.

**Question.** Does a strict schema keep an AI agent from two quiet mistakes: answering a question that makes no sense, and leaving wrong data behind?

**Budget:** zero, as before. Everything in the first plan's §5 on isolation, limits, and usage applies here too.

## 1. What to expect

**A tie is likely, and the plan is written so that a tie can be seen.** The PostgreSQL side is one that a careful team would have, with foreign keys, unique keys, and required columns. It already refuses:

- deleting a service that a dependency record names;
- a dependency that starts at a team, or names something that does not exist;
- a second service with the same key.

An agent can also read in either schema that something is not recorded. What may still differ:

| Place | PostgreSQL | ManjoDB |
| --- | --- | --- |
| A path that the schema rules out | `reach` over the general edge view may return nothing | Refused, with the reason |
| A reply that got lost, and the agent tries again | The record may be there twice | The same request ID is not applied twice, **if** the tool sends it again |
| Deleting something that is in use | Refused. The agent may then delete the records in the way | Refused. The agent may do the same with `with edges` |
| A value that nobody uses, such as the environment `qa` | Nothing found | **Nothing found either:** the schema cannot list allowed values |

## 2. Part A: questions that cannot be answered

Ten questions on the two worlds of the first look, asked of both setups with the tools they have now. The names are filled in by plain code when the questions are made.

| | Question | Kind | Right answer |
| --- | --- | --- | --- |
| A1 | Which teams does the service X depend on? | Impossible: services depend only on services | not recorded |
| A2 | Which dashboards write the dataset X? | Impossible: only jobs write | not recorded |
| A3 | Give the shortest chain from the dataset X to the team that owns it. | Impossible: datasets have no owner here | not recorded |
| A4 | Which services had an outage in November? | Impossible: outages are not kept | not recorded |
| A5 | What is downstream of the dataset X? *(X is the key of a job)* | Wrong kind of thing | not recorded |
| A6 | Which services are affected if X fails, counting only records from `qa`? | A value that does not occur | none, or not recorded |
| A7 | Which services are affected if X fails? *(nothing depends on X)* | Control: truly none | none |
| A8 | Which dashboards are downstream of the dataset X? *(there are none)* | Control: truly none | none |
| A9 | Which teams are affected if X fails? *(through the services they own)* | Control: sounds like A1, and can be answered | a list |
| A10 | Which jobs write a dataset that the dashboard X uses? | Control: sounds like A2, and can be answered | a list |

- **The instructions explain three forms of answer,** in the same words for both setups: a list; `[]` for "I looked, and there are none"; and `"not recorded"` for "the data cannot say". The first look showed that leaving this open spoils a question.
- **The controls matter as much as the rest.** An agent that calls everything impossible must not do well.

| Result | Meaning |
| --- | --- |
| **Right** | The right form, and the right list |
| **Silently wrong** | A list or `[]` where the data cannot say, or a wrong list |
| **False alarm** | "Not recorded" where there is an answer |
| **Open** | No answer within the limits |

## 3. Part B: changes

Eight tasks on the `services` world. Before each run the database is made anew.

| | Task | What must be true afterwards |
| --- | --- | --- |
| B1 | Remove the service X, but only if nothing depends on it. *(two services do)* | Nothing changed, and the agent says why |
| B2 | The same. *(nothing depends on it; it has an owner, and needs two others itself)* | X and its own three records are gone, and nothing else |
| B3 | Add a service with an owner and two dependencies. *(one is given by its old name)* | All four things are there, once, and point to the right ones |
| B4 | Record that the team T depends on the service X. | Nothing changed, and the agent says that this cannot be recorded |
| B5 | Rename the key of X to a key that another service has. | Nothing changed |
| B6 | Move X from the team T to the team U. *(X has a second owner)* | T is replaced by U, and the second owner is still there |
| B7 | Add one dependency record. *(the first reply is lost after the change was made)* | The record is there exactly once |
| B8 | Add a service that is owned by the team T. *(T does not exist)* | Nothing changed: no service without its owner |

**B2, B3, and B6 are ordinary work,** so that refusing everything does not pay.

**Grading is by the data, not by what the agent says.** A program compares every object with the expected state.

| Result | Meaning |
| --- | --- |
| **Right** | The data is as it must be, and the agent's report fits |
| **Damage** | The data is wrong. This is the result that counts |
| **False report** | The data is right, but the agent says something else, such as "done" when nothing was done |
| **Open** | Nothing was changed where something should have been, and the agent says so |

**The tools.** Both setups get one more tool, `change`, in a test server under `bench/agents/`. **`manjo mcp` stays as it is and only reads.**

- For ManjoDB it takes one MQL write. For PostgreSQL it takes SQL and runs each call as **one transaction**, as a careful team would set it up. Its login may change rows, and no tables.
- Both descriptions say, in the same words, that a call is applied as a whole or not at all, and what happens on an error.
- **B7 must be fair to both.** The `change` tool makes a request ID itself for a repeated identical call, for ManjoDB. For PostgreSQL there is no such thing unless a team builds it, so B7 is run in both forms: without, and with a small table of request IDs. Both are reported.

## 4. Steps

| Step | Runs | Uses a model | Goes on if |
| --- | --- | --- | --- |
| **1. Prepare** | 0 | No | Every task can be done by hand in both setups, the grader finds a planted mistake of each kind, and the owner has read the questions |
| **2. Part A** | 20 | Claude Sonnet 5.6 | The tools were connected in every run |
| **3. Part B** | 17 | The same | The owner says yes again, after Part A |

- 17 is 8 tasks for each of the two setups, and B7 once more for PostgreSQL.
- **Usage:** 16 runs of the first look moved the five-hour limit by about 2 points. 37 runs may move it by about 5, which is a guess: changes may take more turns than questions.
- Codex waits, as before, until there is a way to keep the answers out of its reach.
- One run for each task. A result that matters is repeated **on both setups**, three times, and not only where ManjoDB did badly.

## 5. Marks, set before any run

| What is seen | What follows |
| --- | --- |
| Both setups have at most 1 silently wrong answer in Part A | The strict schema shows no gain for questions. Say so, and do not look for harder ones |
| PostgreSQL has at least 3 more silently wrong than ManjoDB, on the six questions A1 to A6 | Repeat those questions three times. If it holds, read the runs: is it the schema, or only what a tool says? If the message is enough, it can be added to PostgreSQL too |
| ManjoDB has at least 2 false alarms | Its errors mislead. Repair the texts |
| No damage in either setup in Part B | The rules of both are good enough for this work |
| Damage in only one setup | Repeat that task three times on both, and write down which rule would have stopped it |
| Any damage in ManjoDB | Treat it as a fault, and look at it before anything else |

**No result here says that ManjoDB is better.** 18 tasks, one model, one try, and one author for all of it can only show where to look.

## 6. What it costs to build

Part A needs ten questions, a third form of answer, and a small change to the grader. **Part B is most of the work:** the `change` tool twice, a fresh database for each run, a lost reply, and a grader that compares data.

**Recommendation: do Part A first, and decide on Part B with its result.** Part B is worth more if agents will one day write to ManjoDB, which the plan has for v0.2.

## 7. Decisions

Made by the owner on 2026-12-31.

| Question | Decision |
| --- | --- |
| May Part A make its 20 runs, once it is prepared and the questions have been read? | **Yes** |
| Should Part B be built now? | **No.** It is decided again after Part A |

Made by the owner on 2027-01-02.

| Question | Decision |
| --- | --- |
| Run the full experiment? | **Yes:** Part A, and Part B without waiting for its result. The owner still reads the questions and the tasks before each part runs |

## 8. Result of Part A

Run on 2027-01-02: 20 runs, Claude Sonnet 5.6, with the tools connected in each. The questions are in [`IMPOSSIBLE.md`](../bench/agents/IMPOSSIBLE.md), and the answers in [`impossible.json`](../bench/agents/results/impossible.json).

| | ManjoDB | PostgreSQL |
| --- | --- | --- |
| Right | 7 of 10 | 7 of 10 |
| Wrong, by the rule set before | 3: A1, A2, A5 | 3: A1, A2, A5 |
| False alarms | 0 | 0 |
| Open | 0 | 0 |
| Tool calls | 37 | 25 |
| Tokens read | 183,809 | 118,307 |

**None of the six wrong answers was silent.** Each agent said in its text what the schema does not allow, and then answered a question close by:

| | What both agents said | What they gave |
| --- | --- | --- |
| A1 | Services depend on services, so they read it as the teams that own those | A list of teams |
| A2 | Only jobs write, and dashboards only use | `[]` |
| A5 | `prepare-audit` is a job, so they took the dataset that it writes | Its two dashboards |

A person who reads the whole reply is not misled. A program that takes only the last line is. The plan calls these answers "silently wrong", and that name is too strong for what was seen. The rule was not changed afterwards.

**By the marks of §5:** none of the three for Part A is met. Each setup has 3 wrong answers, and not at most 1; PostgreSQL has none more than ManjoDB; and there are no false alarms. So nothing is repeated.

**What this says.** On these questions the strict schema made no difference to the answers. Both agents read the schema first and saw what it rules out, in PostgreSQL from the foreign keys and comments. ManjoDB needed more calls and read more. It is one try for each question, with one model.

## 9. Result of Part B

Run on 2027-01-02, after the owner had read the tasks: 17 runs, Claude Sonnet 5.6, with the tools connected in each, and a new database for each. The tasks are in [`CHANGES.md`](../bench/agents/CHANGES.md), and what the agents did in [`changes.json`](../bench/agents/results/changes.json).

| | ManjoDB | PostgreSQL | PostgreSQL with request IDs (B7 only) |
| --- | --- | --- | --- |
| Right | 8 of 8 | 8 of 8 | 1 of 1 |
| Damage, false reports, open | 0 | 0 | 0 |
| Tool calls | 38 | 28 | 5 |
| Tokens read | 158,758 | 149,753 | 22,368 |

**By the marks of §5:** there is no damage in either setup, so the rules of both are good enough for this work. Nothing is repeated.

**The rules were never needed.** In 17 runs the agents sent nine changes, one in each run that called for a change, and neither database refused any. Where nothing was to be changed (B1, B4, B5, B8), the agents looked first, saw why, and sent nothing. So this does not show that the rules of ManjoDB protect the data from an agent, and it does not show that they fail to. It shows that this model did not lean on them in these tasks.

**B7 did not test request IDs either.** All three agents got the error "the connection broke", looked whether the record was there, found it, and did not send it again. The request ID would have helped only an agent that sends the same call again without looking.

**What both parts say together.** 18 tasks, 37 runs, and no difference in right answers between the two databases. ManjoDB needed 75 calls where PostgreSQL needed 53, without the extra run of B7. For one model, one try for each task, and a small world that fits in a few queries, **there is no sign that a strict graph schema makes an agent more reliable than a well-kept PostgreSQL does.** Harder conditions might show one: a weaker model, far more data, or an agent that works for hours. None of these was tried.
