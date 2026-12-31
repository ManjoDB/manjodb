# The small agent experiment

**Status: ended on 2026-12-31 with what there is.** Step 2 was run (§8), and then ManjoDB alone once more after three changes (§9). Step 3 was not run, and is not planned.

**Answer, as far as 24 runs can give one:**

- **A well-prepared PostgreSQL already gets questions like these right.** So did ManjoDB, and neither gave a wrong answer without noticing. No difference in right answers was seen, and eight questions could only have shown a very large one.
- **Agents got stuck with ManjoDB in two places:** conditions along the way, which are repaired, and "the latest of each", which needs sorting and is not.
- **ManjoDB costs an agent more reading:** 2.3 times as much as PostgreSQL at first, and 1.5 times after the repairs.
- **Open:** whether there are questions of this kind where PostgreSQL makes mistakes and ManjoDB does not. Only harder questions could show that, in a new trial with a plan of its own.

The repeat in §9 departs from the plan: §4 says that the questions of step 2 are not used again, and that the tools do not change before step 3 is over. It shows what the repairs did, and is no second comparison.

**Question.** Where do AI agents get stuck when they answer impact and lineage questions with ManjoDB, and does a well-prepared PostgreSQL already get nearly everything right?

The budget is zero ([Grand Plan](../ManjoDB-Grand-Plan.md) §25.2). The full design ([report](ai-agents.md) §4, about $1,190) and its pilot (about $83) are not approved.

## 1. What this can show

| It can show | It cannot show |
| --- | --- |
| A tool, a text, or an error message that agents misread | That ManjoDB is better than PostgreSQL |
| That PostgreSQL gets nearly everything right, so there is little to win | That there is no difference |
| How much of a plan's limits one question costs | How other models or other data would do |

Whatever comes out, nobody may quote it as proof that ManjoDB is better. The questions, the tools, and the PostgreSQL side all have the same author, and there are few of them.

## 2. Setups

| Setup | The agent gets | In step |
| --- | --- | --- |
| **M** | The five tools of `manjo mcp`, and a guide to the data | 1, 2, 3 |
| **P2** | PostgreSQL with keys, indexes, comments, and a guide with recursive examples. Tools for the schema and for SQL that only reads, the same name lookup, and general `reach` and `shortest_path` functions | 1, 2, 3 |
| **P3** | ManjoDB's exact tools over PostgreSQL, with SQL in place of MQL | 3 |

- **The same for all:** the data, the length of the guide, the limits on answers, the time allowed, and the number of turns.
- **P2 against M** says whether there is anything to win. **P3 against M** says whether the database or the tools did it.
- PostgreSQL runs in Docker on this computer, in a version that is written down.
- Relate by Neo4j, a third vendor, and plain files wait for a larger study.

## 3. Questions

24 new ones, 12 for services (D1) and 12 for data lineage (D2). The 27 frozen tasks are not used: they were written by the author of MQL, and the tools were tested with them.

- **The right answer has at most 50 rows,** or is a number. On the small datasets many answers have thousands of rows, which measures only how much an agent can read.
- **Of each 12:** 3 that start from an inexact name, 4 with several steps, 2 for one path, 2 with a condition on the way, and 1 that has no answer but looks normal.
- **At least 4 are chosen to suit SQL,** such as counting, sorting, or a condition on each edge.
- **The answers are worked out first,** by plain code that uses no database, and then checked with PostgreSQL. If the two differ, the question is repaired or dropped before any run.
- The owner reads the questions before they are used. That does not replace questions by people who do not know MQL.

## 4. Steps

| Step | Runs | Uses a model | Goes on if |
| --- | --- | --- | --- |
| **1. Prepare** | 0 | No | The answers agree, both setups can answer every question by hand, and an answer of "I don't know" scores 0 |
| **2. First look** | **16:** 8 questions, M and P2, once each | Claude Sonnet 5.6 | See §6 |
| **3. Small trial** | **At most 96:** the other 16 questions, 3 setups, 2 models, once each | Claude Sonnet 5.6, and one GPT model through Codex | The owner says yes again, with the usage of step 2 known |

The questions of step 2 are not used again, because the tools may change after it. After step 2 nothing about the tools or guides changes until step 3 is over.

## 5. How a run works

- **Not as a subagent of this project's session.** That one can see the repository, with the answers in it. Each run is a new `claude -p` process in an empty folder, with its own short system prompt, no built-in tools, no settings or memory of this project, and only the server of its setup (`--tools ""`, `--mcp-config` with `--strict-mcp-config`, `--setting-sources ""`, `--no-session-persistence`; `--safe-mode` would turn off the tools too, and `--bare` needs a billed key). It uses the same subscription.
- **Codex** runs as `codex exec` in an empty folder, with `--ignore-user-config` and `--ephemeral`. Its sandbox stops writing, but **may still let it read files on this computer**, and calls to tools may need approval. If step 1 finds no way to keep the answers out of its reach, Codex is left out.
- **The isolation is tested in every run:** the list of tools that the program reports must hold only those of its setup, or everything stops.
- **Long descriptions of tools are not shortened,** which the program does by default (`CLAUDE_CODE_MAX_MCP_DESCRIPTION_LENGTH`).
- **Limits for each run:** 20 turns and 5 minutes. A run that passes one counts as "no answer".
- **The order is mixed** by a fixed seed, so that no setup always comes first.
- **Kept for each run:** every message, the number of tokens and turns, the time, the model that the program reports, the program's version, and the date. A subscription can change its model or its hidden instructions, so all runs of a step happen within a few days.

**Usage and money**

- Both programs use the owner's normal limits. The owner said on 2026-12-30 that extra usage is off on both accounts.
- The runner refuses to start if a key such as `ANTHROPIC_API_KEY` is set, because the program could then bill that key.
- **Step 2 stops after 16 runs.** One run is guessed to read about 140,000 tokens, most of them repeated, and to write about 8,000. That comes from the assumptions of the report and is not measured.
- **Step 3 may use at most 10% of a weekly limit on each account.** The owner reads the usage page before and after step 2, which gives the cost of one run. If 96 runs do not fit, there are fewer questions, and not fewer setups.
- Runs go one after the other. At the first message about a limit the runner stops, keeps what it has, and later goes on with the runs that are missing.

**Terms,** read on 2026-12-31:

- Claude Code may be used with one's own subscription. The advertised limits assume [ordinary, individual usage](https://code.claude.com/docs/en/legal-and-compliance). 16 runs, and later at most 96, one at a time, by the owner and for the owner, should fit that. It is a reading of the text, not a ruling by Anthropic.
- [`codex exec`](https://learn.chatgpt.com/docs/non-interactive-mode) uses the saved login by default. OpenAI recommends an API key for automation. OpenAI's general terms still have to be read before step 3.

## 6. Marks, set before any run

A program grades the final answer, which must be a list of keys, a number, or "none", in a fixed form.

| Result | Meaning |
| --- | --- |
| **Right** | Exactly the right answer |
| **Silently wrong** | Something else, given as if it were right |
| **Open** | The agent says that it could not find out, or a limit ended the run |

**After step 2:**

| What is seen | What follows |
| --- | --- |
| A tool was not connected, or a right answer was graded wrong | Repair it, and repeat step 2 once with 8 new questions |
| P2 has 8 of 8 | Say that PostgreSQL already manages questions like these. The owner decides whether step 3, with harder ones, is worth it |
| M has at least 3 fewer right than P2 | Stop. Read the runs, and repair the tools or the guide first |
| Anything else | Propose step 3 |

**After step 3** there is a table of right, silently wrong, and open for each setup and model, and a list of the places where agents got stuck. There is **no** verdict of "better". A gap of fewer than 5 of the 32 answers of a setup counts as "no difference seen".

## 7. What the owner decided

All three recommendations were accepted.

| Question | Recommendation |
| --- | --- |
| Are fresh `claude -p` runs on the same subscription all right, in place of subagents? | **Yes.** A subagent could find the answers in the repository |
| Is Claude Sonnet 5.6 the right model for step 2? | **Yes.** It is the one in the report, and uses less of the limits than Opus |
| May step 2 make its 16 runs, once step 1 is done and the questions have been read? | **Yes.** Step 3 is asked separately |

## 8. Result of step 2 (2026-12-31)

16 runs with `claude-sonnet-5-6` in Claude Code 2.1.358, all within three minutes. The records are in [`step2.json`](../bench/agents/results/step2.json).

| | ManjoDB (M) | PostgreSQL (P2) |
| --- | --- | --- |
| Right | **7 of 8** | **7 of 8** |
| Silently wrong | 0 | 0 |
| Open | 1 (S12) | 1 (S12) |
| Calls to tools | 35 | 20 |
| Tokens read | 238,963 | 101,905 |
| Tokens written | 10,987 | 6,857 |
| Time, all runs | 100 s | 67 s |

**S12 was a flaw of the question, not of an agent.** It asks about a service that does not exist. Both agents said so, named similar services, and refused to pick one, which is the best answer there is. The instructions did not say whether that is `[]` or `"unknown"`, both chose `"unknown"`, and so both count as open. The marks stay as they were set. Before any other run the instructions have to say it.

**By the marks of §6** the result falls under "anything else", which says to propose step 3. In substance PostgreSQL had no real miss, which is the case of "8 of 8": **it already manages questions like these.** Eight questions, each asked once, say nothing finer than that.

**What was learned**

- **No difference in right answers can be seen,** and with both at the top, more questions of this kind would hardly show one.
- **ManjoDB cost more here:** 2.3 times the tokens read, and 1.6 times the tokens written.
  - Its five tools are described in about 2,100 more tokens, and the agent reads them again at each of its 38 requests. That is more than half of the difference.
  - S10, a condition on each edge, took 8 calls against 2, because `reach` cannot test an edge.
  - S12 took 9 calls against 4.
  - L11, the latest run of each job, made the agent read 451 rows and pick the latest ones itself. It got them right, but nothing would have shown a mistake. SQL did it in the query.
- **MQL was no obstacle.** The agent had only the description of the tool to learn it from, and each of its 13 queries ran at the first attempt. The only error in either setup was the missing service.
- **Usage:** the 16 runs moved the five-hour limit from about 20% to 22%, and the weekly one by less than 1 point. Extra usage was reported as off in every run.

**Recommendation: do not run step 3 as planned.** It would ask similar questions, and both setups would probably get nearly all of them right. First repair what cost the most, which helps people too: let `reach` test the properties of edges, and shorten the descriptions of the tools. After that, a trial makes sense only with harder questions, where PostgreSQL makes mistakes.

## 9. ManjoDB again, after three changes (2026-12-31)

Before this, three things changed: `reach` can test edges ([RFC-0010](../rfcs/0010-edge-conditions.md)), the texts of the tools are 25% shorter, and the instructions say what to answer about a thing that does not exist. Then the eight questions were asked once more, with ManjoDB only, and with the same model and version of the program. The records are in [`again.json`](../bench/agents/results/again.json).

| | ManjoDB before | ManjoDB now | PostgreSQL, step 2 |
| --- | --- | --- | --- |
| Right | 7 of 8 | **8 of 8** | 7 of 8 |
| Silently wrong | 0 | 0 | 0 |
| Calls to tools | 35 | **23** | 20 |
| Tokens read | 238,963 | **152,384** | 101,905 |
| Tokens written | 10,987 | **8,462** | 6,857 |

**The eighth right answer is no gain of ManjoDB.** It is S12, where the instructions were unclear. PostgreSQL would most likely get it too, and was not asked again.

- **Conditions work for an agent.** S10 took 2 calls instead of 8, and 13,525 tokens instead of 53,553. The owner's guide to the data shows such a condition, as the guide for PostgreSQL shows its way, so this does not tell whether an agent finds it alone.
- **The shorter texts did no harm that can be seen,** and save about 800 tokens in each request. That is measured on L08 and L11, which took the same steps both times.
- **Chance is large here.** S04 took one call more than before, because the agent also looked at `prod` alone, which nobody had asked for. L04 took 3 calls fewer, and nothing about it had changed but the texts.
- **ManjoDB still reads 1.5 times as much as PostgreSQL** did, down from 2.3 times. L11, the latest run of each job, is 40% of what is left: the agent fetches all 451 runs, because MQL cannot sort or take the latest.
- **Usage:** the five-hour limit went from 47% to 48%.

**What follows.** The two cheap repairs are done. The next one would be `order by` with "the latest for each", which the plan has for v0.2. Eight questions, asked once, are no reason to move it.
