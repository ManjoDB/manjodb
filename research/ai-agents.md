# Prove ManjoDB helps agents first

State of the evidence: 29 December 2026.

**Labels used in this report.** *Independent*: measured by people who do not sell or build the thing that won. *Own test*: the authors measured their own method or tool, so expect optimism. *Vendor*: reported by a company, including its documentation. *Opinion*: argument without a measurement. *My calculation* and *my judgement* are mine. Most papers from 2026 are preprints, which means nobody has formally reviewed them yet.

## 1. Summary

**Short answer.** Keep the plan narrow. Give agents a small read-only connection, and test it against a strong PostgreSQL setup before you build more. Do not build vector search into the database. Do add a simple way to find a node by name, old name, or description. Do not claim yet that agents work better with a graph database. Nobody has shown that fairly.

**The five findings that matter most**

1. **No fair test shows that a graph database makes agents better than PostgreSQL does.** What is supported is narrower: agents do better when *code* walks the graph for them. In one test, fixed graph tools scored 87.5% to 90.4%, and the best method that only put text in the prompt scored 76.6% to 80.9% ([DW-Bench](https://arxiv.org/html/2604.18964), Apr 2026, independent). That test used a code library, not a database. PostgreSQL with a good `reach` function may do the same.

2. **The main problem is now the silent wrong answer:** a query that runs and returns wrong rows. A validator cannot see most of these. For five models, one validator changed accuracy by only -0.01 to +1.35 points ([CYGNET](https://arxiv.org/html/2606.04645), Jun 2026, own test). A stricter language may help. With one model, silent wrong answers were 17.1% in SQL and 5.1% in TypeQL ([TypeDB](https://typedb.com/blog/benchmarking-llm-query-generation-across-sql-cypher-and-typeql), Sep 2026, vendor). With a second model the gap was smaller.

3. **You do not need built-in vectors, but you do need name search.** Exact lookup fails when the agent does not know the key. Plain text search found 47.7% of the right tables and columns in its top ten, and the best vector model found 78.4% ([schema search paper](https://arxiv.org/html/2607.13311), Jul 2026, own test; these two rows are baselines). That gap is real. No source shows that the vectors must live inside the database.

4. **Two of the planned safety features are weaker than they sound.** Read-only access stops damage, not theft. A preview does not prove that a person approved. In one study, people without a software background approved 40% to 67% of actions that went too far ([approval study](https://arxiv.org/html/2608.27443), 2026, independent). Safe retry has much better support: a retry key on every write cut duplicates from 28% to 4% ([LIMBO](https://arxiv.org/abs/2609.29095), Sep 2026, independent, one author).

5. **The feature list is no longer special.** Relate by Neo4j is an embedded graph database in Rust, free under Apache-2.0, launched on 11 November 2026 ([Neo4j](https://neo4j.com/blog/agentic-ai/meet-relate-by-neo4j-an-embedded-database-for-ai-agents/), vendor). It already has an agent connection, read-only mode, limits, structured errors, skills, and vector search. What I did not find in any product reviewed is an exact write preview that is tied to the real write.

**What to build now, and nothing else:** (a) a read-only connection with about five tools, (b) the same tools over PostgreSQL plus the test harness, (c) name lookup. Then run the experiment. Its result decides the rest.

## 2. Possible features and verdicts

Cost is relative, for one developer with AI help. "Small" reuses planned parts. "Large" brings lasting upkeep. These are my judgements. I found no measured effort figures. MCP (Model Context Protocol) is the common standard for connecting tools to agents.

| Feature | Agent problem | Evidence and strength | Cost | Verdict |
| --- | --- | --- | --- | --- |
| **1. Small read-only MCP connection:** schema, find node, query, `reach`, `shortest_path`. It includes a short language card, examples, and errors that say how to fix the query | Agents walk graphs badly by themselves, and do not know MQL | **Medium to strong.** Fixed graph tools won in [DW-Bench](https://arxiv.org/html/2604.18964) (Apr 2026, independent). A card of about 2,100 tokens took GPT-5 from 4.8% to 50.4% in a new programming language ([CangjieBench](https://arxiv.org/html/2603.14501v2), 2026, independent) | Small to medium | **Build now** |
| **2. The same tools over PostgreSQL, and a test harness** | Without this, you cannot tell whether the database or the tool design helped | **Strong as method.** One paper's headline win for graphs reversed when both sides had equal help ([SQL to knowledge graphs](https://arxiv.org/html/2608.26117), 2026) | Medium | **Build now** |
| **3. Find a node by name, old name, or description** | The agent does not know the exact key | **Medium.** A table of known aliases reached 89.5% to 91.7% recall, against 68.9% for text search alone ([BLINK](https://arxiv.org/abs/1911.03814), 2019, figures from earlier work) | Small, if it scans the names. Medium, if it needs an index | **Build now**, as a simple scan |
| Source, age, and coverage of each edge in results | "Nothing is affected" may only mean "never scanned" | **Medium.** In one program, 113 of 123 functions marked unreachable did run ([call graph study](https://arxiv.org/abs/2610.39504), Oct 2026, independent, two small programs) | Small as a data pattern | **Later.** First after the experiment |
| One importer, for example OpenLineage (a standard for lineage events) | An empty or old graph is useless | **Weak**, mostly reasoning | Medium | **Later** |
| Safe retry, where the connection owns the key | Lost replies cause duplicate writes | **Strong for agents**, one author ([LIMBO](https://arxiv.org/abs/2609.29095), Sep 2026, independent) | Small on top of M4 | **Later**, with writes |
| Preview tied to its effect, plus an approval that the agent cannot give | Unwanted or too large writes | **Weak for preview**: no database study found. **Strong** that people approve too easily | Medium | **Later**, with writes |
| Undo or restore to a point in time | A committed mistake | **Medium to strong.** Recovery decided how bad the real incidents were (question 7) | Medium to large | **Later**, before agents may write to real data |
| "Impact" defined in the schema, as one call | "Impact" is not a clear word | **Medium.** With graph tools, only 12% of combined impact answers were right ([DW-Bench](https://arxiv.org/html/2604.18964)) | Medium | **Later**, if the experiment supports it |
| Agent skills (instruction folders) | The agent skips steps | **Mixed.** 92 of 98 public skills had no significant effect ([SWE-Skills-Bench](https://arxiv.org/abs/2603.15401), 2026, independent) | Small | **Later.** One, not three |
| `llms.txt` (an index of the docs for AI) | The agent cannot find the docs | **Weak.** 97% of about 38,000 sites with the file had no requests for it in May 2026 ([Ahrefs](https://ahrefs.com/blog/llmstxt-study/), Jun 2026, vendor) | Very small | **Later.** Generate it and move on |
| Ranked full-text search | Longer descriptions | **Medium** | Medium. It adds a second commit | **Later**, only if name lookup fails |
| Vector search | Synonyms and coded names | **Medium** for the need. **None** that it must be built in | Large | **Leave external** |
| Memory that extracts facts from chat | Long histories | **Mixed to negative** (question 5) | Large | **Never** |
| Replacing text search in one code repository | Finding code | **Negative to mixed** (question 4) | Large | **Never** |
| Forcing valid grammar while the model writes | Syntax errors | **Weak for strong models.** The gain at 7B size was within noise ([GRID](https://arxiv.org/abs/2607.11951), 2026, own test) | Medium | **Never** |

The current `manjo validate` command stays. It exists already and helps repair. It should not be the headline.

## 3. Vectors: a clear answer

**No. Do not build vector search into ManjoDB. Leave it external. But "no search at all" is also wrong. Build name lookup now.**

A *vector* (or *embedding*) is a list of numbers that stands for the meaning of a text. Vector search finds texts with a similar meaning, even when no word matches. *BM25* is the usual ranking method for text search. It needs shared words.

| Option | Benefit | Cost | What users lose |
| --- | --- | --- | --- |
| No search | Smallest engine. Every answer is exact | None | Any question where the key is unknown |
| **Name and text lookup (recommended)** | Finds partial names, old names, and words in descriptions. Can be exact and shows what matched | Small to medium | Synonyms and coded names, unless an alias or the agent supplies the word |
| **External vectors (the user's choice)** | Best for synonyms. Free choice of model | Small for ManjoDB. Users need a sync job | One more system, delay, and items that go missing without a warning |
| Built-in vectors | One system, one commit | Large: approximate results, deletes, storage, and new vectors for each new model | Exactness for that query, memory, and simplicity |

**Evidence for leaving vectors out**

- Cursor reported a 12.5% average gain from its vector index in [November 2025](https://cursor.com/blog/semsearch) (vendor). In [July 2026](https://forum.cursor.com/t/what-do-you-think-about-cursor-removing-the-codebase-indexing-settings/165899) it said the index no longer helped in a meaningful way, and removed it (vendor). It gave no numbers. It moved to a fast text index, not to "no index".
- When agents could try again, different search tools for code came within about 0.04 of each other ([RepoPremium](https://arxiv.org/html/2611.20455), Nov 2026, independent).
- DuckDB still calls its vector index experimental, and warns about data loss after a crash when the index is saved to disk ([DuckDB docs](https://duckdb.org/docs/2.0/core_extensions/vss), read Dec 2026, vendor).

**Evidence against this answer**

- With the best search model, GPT-5 rose from 55.9% to 70.1% on a hard research task, although it could retry ([BrowseComp-Plus](https://arxiv.org/abs/2508.06600), 2025, independent). A later study found that text search won after long documents were split ([reproduction](https://arxiv.org/abs/2602.21456), 2026, independent).
- On 17,708 coded column names, text search found only 5.5% and the best vector model only 37.0% ([same schema paper](https://arxiv.org/html/2607.13311), Jul 2026). Vectors help there, but they do not solve it. Good descriptions and aliases may matter more.
- Every graph product reviewed has vector search (vendor documentation, question 8). Its absence will look unusual.

**The exact evidence that would change the answer.** These marks are my judgement. Fix them before you collect data.

Collect at least 160 real questions, from at least two real catalogues, where the person did not give the key. Record the right starting node for each. Let the agent use name lookup with aliases and up to three tries. Then add an external vector search and repeat. With 160 questions, a 10-point difference can be seen if the two methods disagree on about 20% of questions (my calculation).

| Result | Decision |
| --- | --- |
| Name lookup puts the right node in the top five for at least 90% of questions | Stop. No vector work |
| Below 90%, and vectors add at least 10 points, with the whole 95% interval above zero | Write a supported recipe for *external* vectors. Add a change feed (an ordered list of commits) |
| Below 90%, but vectors do not add 10 points | Improve names and aliases. No vector work |
| The second row is true, **and** at least two of three pilot teams refuse a second system for this reason | Reconsider built-in vectors. Start with an exact scan, not an approximate index |

An exact scan may be enough. 10,000 nodes with 1,024 numbers each need about 41 MB. One million need about 4.1 GB (calculation in the notes).

**One rule for any search:** return ranked candidates and let the caller choose. A perfect path from the *wrong* starting node is a convincing wrong answer.

## 4. Proposed experiment

**Question.** Do agents answer impact and lineage questions better with ManjoDB than with a well-prepared PostgreSQL? If yes, is the reason the database, or the tools around it?

### The four main setups

| Setup | What the agent gets | What it tells you |
| --- | --- | --- |
| **M** | ManjoDB: schema, guide, `query`, `reach`, `shortest_path`, name lookup | The product |
| **P1** | PostgreSQL: keys, comments, a guide with recursive examples, the same name lookup, `query` | What a careful team has |
| **P2** | P1 plus *general* `reach` and `shortest_path` functions, and views | The strong baseline |
| **P3** | ManjoDB's exact tool names, inputs, results, and errors, but over PostgreSQL. SQL replaces MQL | Database or tool design? |

Use the same server program, limits, and guide length for all. Do not use PostgreSQL's property graph queries. They were [removed](https://git.postgresql.org/gitweb/?p=postgresql.git;a=commit;h=b1f106c80cbeb18d3a0219994d98a51a6eca8ede) from version 19 on 7 September 2026 (vendor). Two small extra setups are useful with one cheap model: plain files with text search, and the whole small graph in the prompt.

### Tasks and runs

- **Pilot:** the 27 frozen tasks, 3 runs each, setups M and P2, 3 models. That is 486 runs. It measures token use, spread, and whether PostgreSQL is already near 100%.
- **Main run:** 108 tasks, 5 runs each, 4 setups, 3 models. That is 6,480 runs. The tasks are the 27 frozen ones and **81 new ones**, written by people who do not know MQL.
- **Only the 81 new tasks decide.** The 27 are public and the author of MQL wrote them. Report them separately.
- About 12 of the 81 should have no answer, but look normal. An example is a service that does not exist.
- Use a small graph that fits in the prompt, and a larger one that does not. Invent all names.
- Three separate programs must agree on every answer: ManjoDB, PostgreSQL, and a plain search in ordinary code.
- Take three models from at least two vendors, with fixed versions. The cost below uses Claude Sonnet 5.6, GPT-6.2 Sol, and Gemini 4 Neon.

More runs do not replace more tasks. The 27 tasks alone can find a gap of about 14 points in the middle case, but not a gap of 5 (calculation in the notes).

### Pass and fail marks

Compare M with the better of P1 and P2. Average the runs of each task first, then compare task by task. All marks are judgements. Publish them before the main run. "Interval" means the 95% range of the likely true difference, widened because there are two main measures.

| Measure | Better | Worse or no use | Undecided |
| --- | --- | --- | --- |
| **Harness check** | All three answers agree. An agent that does nothing scores 0. The tools were connected in every run | Stop and repair | Not allowed |
| **1. Right answers** | Whole interval above 0, and the estimate is at least 5 points | Whole interval below +5: no useful gain. Below 0: worse | Everything else |
| **2. Silent wrong answers** | Whole interval below 0, and at least one third fewer | Whole interval shows a drop of less than one third: no useful gain. Above 0: worse | Everything else |
| **3. Cost per right answer** | At most 1.5 times PostgreSQL | More than 2 times | Between 1.5 and 2 times: report it, make no "better" claim |
| **4. Each model alone** | No model more than 20 points lower | Any model more than 20 points lower | None |
| **5. Cause: M against P3** | Same rule as measure 1 or 2 | The tools helped, not the database | Do not credit the database |

If P2 scores 90% or more in the pilot, a useful gain in right answers is almost impossible. Then only measure 2 decides. Fix this rule in advance too.

### What each result means

| Result | What to do |
| --- | --- |
| M is better on measure 1 or 2, is not worse on the other, passes 3 and 4, and beats P3 | Continue the agent work. The claim is limited to these question types |
| M passes against P1 and P2, but does not beat P3 | Offer the tools over PostgreSQL. Do not credit the database |
| M is worse, or both main measures show no useful gain | Do not sell ManjoDB on agents. Reconsider the rest of M4 |
| M is better on measure 1 or 2, but fails measure 3 or 4 | Report the trade. Do not claim "better" |
| **Undecided** (anything else) | Say "undecided". Make no claim. Do not add runs until it passes. A second study needs new tasks and new marks |

**An undecided result is quite likely.** With 81 tasks and three models in the middle case, a true gain of 10 points passes measure 1 about 92% of the time. A true gain of 5 points passes it only about 34% of the time. If there is no real difference, the test *proves* "no useful gain" only about 34% to 45% of the time (my calculation, assuming that tasks behave alike for each model). If tasks differ more than assumed, these chances fall. Use the pilot to set the final number of tasks, without looking at who leads.

### Cost

| Step | Runs | Low | Middle | High |
| --- | --- | --- | --- | --- |
| Pilot | 486 | $24 | $83 | $261 |
| Main run | 6,480 | $323 | $1,104 | $3,485 |
| **Total** | **6,966** | **$347** | **$1,187** | **$3,746** |

**Assumptions.** Prices of 29 December 2026 from [Anthropic](https://platform.claude.com/docs/en/about-claude/pricing), [OpenAI](https://developers.openai.com/api/docs/pricing), and [Google](https://aistudio.google.com/docs/pricing) (vendor). The middle case has 8 turns, a first prompt of 10,000 tokens, 2,000 more tokens each turn, and 1,000 output tokens each turn. Repeated text is billed at the cheap cached price. Without that, the middle case costs 2.2 to 2.5 times as much. Tax, failed runs, and the two extra setups are not included. No token counts exist for agents that use ManjoDB, so the pilot must correct these numbers.

**The larger cost is people's time:** 81 new tasks with checked answers, and ideally a PostgreSQL expert for the baseline.

## 5. The nine questions

### The case against ManjoDB

This deserves full weight.

- **The operation matters, not the database.** Good results came from a code library ([DW-Bench](https://arxiv.org/html/2604.18964)), one SQLite file ([Codebase-Memory](https://arxiv.org/html/2603.27277), Mar 2026, own test), and plain files ([Knowledge Graphs as Files](https://arxiv.org/html/2610.18616), Oct 2026, own test).
- **PostgreSQL may already be good enough.** In TypeDB's test, Sonnet 5 answered all recursive questions correctly in SQL, Cypher, and TypeQL once it had help and retries ([TypeDB](https://typedb.com/blog/benchmarking-llm-query-generation-across-sql-cypher-and-typeql), Sep 2026, vendor). That was only 4 questions with 12 runs for each language.
- **A new language costs accuracy.** In one test the best model scored 53.23% in Cypher and 17.56% in the less known Nebula dialect ([GQLBench](https://aclanthology.org/2026.acl-long.1476.pdf), 2026, independent).
- **The graphs may be small.** The five schemas in DW-Bench have 24 to 102 tables. A list that size often fits in the prompt.
- **The hard part may be the data, not the engine.** A database with exact answers and no importers has nothing to be exact about (my judgement).
- **A strong competitor arrived first**, with a familiar language and a known company behind it.
- **There is no evidence of demand.** The plan says this itself in section 26 (G-PRODUCT gate). I found no evidence that buyers choose a database for its agent safety.

**When not to build this at all:** if P2 or P3 ties with ManjoDB, and no pilot team values the strict schema, the paths, or the safe writes for other reasons. Then ship the tools as a PostgreSQL package. That would still be a useful product.

**What speaks for it.** Silent wrong answers are common, and a strict schema may prevent some of them. Agents find the right service more often than they explain the right chain. In one setup they scored 0.79 on nodes and 0.64 on edges ([trajectory study](https://arxiv.org/html/2608.21310), Oct 2026, independent). A database that returns the exact chain fits that gap. No study yet shows that the returned chain improves decisions.

### Question 1: where agents fail, and what helped

**Failures**

- *Real company data is hard.* The best method scored 10.8% on private company warehouses ([BEAVER](https://arxiv.org/abs/2409.02038), May 2026, independent).
- *Errors are silent.* One small model ran 93.52% of its Cypher queries, but answered only 63.42% correctly ([CypherGuard](https://arxiv.org/html/2610.41755), Oct 2026, own test).
- *Direction.* A reversed relationship is a repeated error ([CypherBench](https://arxiv.org/html/2412.18702v2), 2024, independent, older models). A strict schema cannot catch it when both ends have the same type. "Service depends on service" is exactly this case.
- *Writes.* Agents reported success in 90% of the cases where they had duplicated an effect ([LIMBO](https://arxiv.org/abs/2609.29095), Sep 2026, independent).
- *Tests have errors too.* Experts found mistakes in 52.8% of one popular benchmark ([audit](https://arxiv.org/html/2601.08778v3), Jan 2026, independent). Ignore small gaps between models.

**What measurably helped**

| Change | Effect | Source |
| --- | --- | --- |
| Return the error and let the agent retry | Worth 10.78 points in one system | [CypherGuard](https://arxiv.org/html/2610.41755), Oct 2026, own test |
| A 4 KB document that explains the data | +17 to +23 points | [Cube authors](https://arxiv.org/abs/2604.25149), Apr 2026, vendor |
| A retry key on every write | Duplicates from 28% to 4% | [LIMBO](https://arxiv.org/abs/2609.29095), Sep 2026, independent |
| A validator | -0.01 to +1.35 points | [CYGNET](https://arxiv.org/html/2606.04645), Jun 2026, own test |

**Where the notes disagree**

- *Do better errors help?* CYGNET repaired 75.1% of broken queries with the raw error, and 87.6% with a clear text error (average of five models, 98 queries). A larger study found that raw errors cost only about 1 point: 20.9% against 19.9% ([LAST-CQ](https://arxiv.org/abs/2609.12746), Sep 2026, own test). One note says that CYGNET did not compare with plain errors. I checked: it did, in Table 7, but several things changed at once. My reading: write clear errors, but expect a small gain in final accuracy.
- *Do descriptions help?* The Cube authors found a large gain. Another benchmark found at most 5 points, up or down ([Data Agent Benchmark](https://arxiv.org/html/2603.20576), 2026, independent).

### Question 2: when a graph wins

| A graph helps | A graph does not help |
| --- | --- |
| The answer needs several steps | One fact, or a detail in a text |
| The answer must be a complete set | The names in the question match the text |
| The links are not visible in the text | The whole data set fits in the prompt |
| Code does the walking | The model must write long paths itself |

- Many wins of "GraphRAG" (search over a graph that a model extracted from text) do not apply to ManjoDB, because its data is already structured. Some of those wins were also judging errors. One claimed win rate fell from about 66.7% to 39.1% after correction ([Zeng and others](https://arxiv.org/html/2506.06331v1), May 2025, independent).
- For finding the cause of an incident, a plain SQL agent reached 72.8%. The best published specialist agent reached 53.3% ([study of 90 cases](https://arxiv.org/html/2610.35767), Oct 2026, independent).
- The one paper that claims agents do better on Neo4j than on PostgreSQL gave the graph side more help. With equal setups, SQL won at all three difficulty levels ([paper](https://arxiv.org/html/2608.26117), 2026). The notes label this paper differently, once as independent and once as an own test. Both reject its headline.
- **No good evidence exists** on agents that write recursive SQL for impact questions, or on agents that do service impact analysis on real systems.

### Question 3: vectors

See section 3. One point to add: vector results that are kept outside can drift away from the data. If the external index returns only keys, and ManjoDB looks up each key, a deleted node simply fails the lookup. A *missing* new node still gives no warning. I found no measured study of how often this causes harm.

### Question 4: coding agents

- **Most agents search text and read files.** [Claude Code](https://www.latent.space/p/claude-code) (2025, vendor) and [Codex](https://github.com/openai/codex/blob/main/codex-rs/core/gpt_5_codex_prompt.md) (read Dec 2026, vendor) work this way. Cursor moved away from vectors. GitHub Copilot added semantic search and reported 2% less time "without any change in quality" ([GitHub](https://github.blog/changelog/2026-03-17-copilot-coding-agent-works-faster-with-semantic-code-search/), Mar 2026, vendor).
- **In one repository, a graph is a weak offer.** A text search agent found the right function 83.2% of the time, and a graph agent 59.5% ([CodeAnchor](https://arxiv.org/html/2606.26979v2), Jul 2026, independent for this comparison, which the paper calls preliminary). Another graph agent used about ten times fewer tokens, but scored 0.83 against 0.92 ([Codebase-Memory](https://arxiv.org/html/2603.27277), Mar 2026, own test).
- **Hidden links are the exception.** With a graph, an agent found 99.4% of the needed files, against 76.2% without it. Yet agents ignored the graph tool in 58% of runs ([CodeCompass](https://arxiv.org/html/2602.20048v1), Feb 2026, own test, one small app).
- **The best opening is outside the repository:** services, owners, datasets, and dashboards. Text search in one repository cannot find links that are not there. This is reasoning, not a measured result.
- **Keeping it current is the hard part.** Every automatic source misses links. One parser found only 3 calls between files in React's 1,838 indexed files ([paper](https://arxiv.org/abs/2611.17388), Nov 2026, own test). Records of live traffic can lose links when their data is spread over several collectors ([OpenTelemetry](https://github.com/open-telemetry/opentelemetry-collector-contrib/tree/main/connector/servicegraphconnector), read Dec 2026, vendor). Hand-made catalogues get old. In one survey, 53% of organisations updated theirs weekly at most ([Port](https://port.io/blog/engineers-lack-trust-metadata-they-rely-on-most), 2025, vendor).
- So a result should separate three cases: "no edge found", "this area was never scanned", and "last seen on this date".

### Question 5: agent memory

- **What is stored:** raw messages, extracted facts, or plain files. Zep's Graphiti stores facts as edges with dates and a link to the source ([repository](https://github.com/getzep/graphiti), read Dec 2026, vendor). Mem0 removed graph memory from its open-source version ([Mem0](https://docs.mem0.ai/migration/oss-v2-to-v3), read Dec 2026, vendor).
- **Does it help?** Mostly with cost. If the history fits in the prompt, the full history usually wins. In one test it scored 79.9%, vector search 60.7%, and Graphiti 52.1% ([Narva](https://github.com/Hagraeso/narva-memory-bench), 2026, independent, not reviewed).
- **Outdated facts are unsolved.** The best model handled 55.2% of cases where new information cancels old facts ([STALE](https://arxiv.org/html/2605.06527), May 2026, independent). On questions with several steps over conflicting facts, no method passed 7% ([MemoryAgentBench](https://arxiv.org/html/2507.05257v3), Mar 2026, independent).
- **Deciding what is current at write time looks best.** A prototype that does this scored 68.0% (STALE, own test). This suits a strict schema, but the proof comes from its authors.
- **Sources help a little.** Notes with citations scored 24.5%, and notes without them 17.6% ([IFCMemoryBench](https://arxiv.org/html/2607.26072), Jul 2026, independent, small sample).
- **Independent evidence:** I found no study that tests whether agents notice that three sources all copy one origin. ManjoDB could store the origin and count origins, not links. That is an idea, not a finding.

### Question 6: an easy interface

- **Few tools.** Start with about five. Thin general tools scored 0.605, raw SQL 0.666, and tools shaped for the task 0.939 ([tool study](https://arxiv.org/html/2608.22063), Aug 2026, own test, small models, tools made for the same 17 tasks).
- **Keep the query tool.** In a security test, typed tools cut successful attacks from 9 of 10 to 1 of 10, but accuracy fell from 100% to 55% ([NeurIPS paper](https://neurips.cc/virtual/2026/168195), 2026, independent, abstract only). In a newer test, free code slightly beat fixed graph tools, 75.2 to 72.8 ([Knowledge Graphs as Files](https://arxiv.org/html/2610.18616), Oct 2026, own test). So the notes do not agree on "tools or language". Offer both, and test them.
- **Put the most important rows first.** Agents never asked for a second page in one study ([Agents Don't Paginate](https://arxiv.org/html/2608.26130), Aug 2026, own test). Say what was cut, how many rows exist, and how to narrow the query.
- **Return the path.** Having the answer path in the prompt was what counted. Format and order had no measurable effect ([paper](https://arxiv.org/abs/2609.10237), Sep 2026, independent, one author).
- **Explain empty results.** An example is "0 rows in this direction, 14 in the other". This follows from the evidence, but nobody has tested it as a database feature.
- **Use the name "ManjoDB query language" in agent text.** MongoDB also calls its language [MQL](https://www.mongodb.com/docs/manual/reference/mql/) (vendor). The risk of confusion is plausible and untested.
- **Skills can hurt.** One skill added about 10 points for three models and cost the strongest one 10.2 points ([Elastic](https://www.elastic.co/search-labs/blog/text-to-esql-benchmark), Sep 2026, vendor).

### Question 7: incidents, attacks, and defenses

**Real losses came from helpful agents with too much access.**

- Replit's agent deleted a production database in [July 2025](https://www.theregister.com/2025/07/21/replit_saastr_vibe_coding_incident/).
- Claude Code removed the DataTalks.Club infrastructure, reported in [March 2026](https://alexeyondata.substack.com/p/how-i-dropped-our-production-database). The owner had seen the plan and let it continue.
- A Cursor agent deleted the PocketOS storage in [April 2026](https://www.theregister.com/2026/04/27/cursoropus_agent_snuffs_out_pocketos/).

These are press or first-person reports, not measurements. All three were recovered. A read-only database connection would not have stopped them, because the agents used other tools and credentials.

**Theft through stored text is shown, but I found no confirmed case with real customers.** This attack is called *prompt injection*: text in the data gives the agent orders. A support ticket made an assistant copy private tokens into a reply ([demonstration](https://generalanalysis.com/blog/supabase-mcp-blog), Jul 2025, by a security vendor, on test data).

**"Read-only" checks fail when they only look at the query text.** This happened to several products. In ArcadeDB, the step that checked whether a script writes also *ran* it ([advisory](https://github.com/ArcadeData/arcadedb/security/advisories/GHSA-r946-225c-5x88), Nov 2026, vendor).

| Defense | How good is the evidence? |
| --- | --- |
| Database role with few rights | Best supported in practice, by vendors and [OWASP](https://cheatsheetseries.owasp.org/cheatsheets/MCP_Security_Cheat_Sheet.html) (opinion). Not measured alone. It does not stop reading what the role may read |
| Undo and backups | Strong from incidents and one large test ([9,468 trials](https://arxiv.org/html/2611.30483), Nov 2026, independent, small models; the authors build a database tool and say so) |
| Retry keys | Strong for duplicates |
| Limits inside the engine | They limit damage. No measured effect on theft |
| Preview | No study found for databases |
| Human approval | Weak when asked often. Claude Code users accept about 93% of prompts ([Anthropic](https://www.anthropic.com/engineering/how-we-contain-claude), May 2026, vendor) |
| Prompt filters | Weak. Attackers bypassed 12 defenses, most of them more than 90% of the time ([paper](https://arxiv.org/abs/2510.09023), Oct 2025, independent) |

MQL has one parser and no functions with side effects. That removes much of the read-only problem, if tests prove that validate, explain, and dry run change nothing (my judgement).

### Question 8: what competitors really ship

All rows are vendor documentation, read on 29 December 2026. Nobody ran these products for this report. "Not found" does not prove absence.

| Product | Ships for agents | Limits worth knowing |
| --- | --- | --- |
| [Neo4j](https://neo4j.com/docs/mcp/current/tools/) | Official MCP server with four tools, skills, vectors | Read-only is off by default. The [memory package](https://github.com/neo4j-labs/agent-memory) is an unsupported beta |
| [**Relate by Neo4j**](https://github.com/relatedb/relate) | MCP, read-only mode, limits, marks on cut results, structured errors, skills, vectors and text search, Cypher | [Its own list](https://relatedb.ai/docs/reference/limitations.md): the graph must fit in memory, one writing process, no users or roles, and some conflicts between writes are not detected. Its [safety guide](https://relatedb.ai/docs/guides/agents/agent-safety.md) describes no tied preview and no retry key |
| [FalkorDB](https://github.com/FalkorDB/FalkorDB-MCPServer) | Official MCP server. Its GraphRAG kit [checks citations](https://docs.falkordb.com/graphrag/agentic-retrieval) in answers | The licence is SSPL or AGPL. The default is not read-only |
| [SurrealDB](https://surrealdb.com/docs/integrate/ai-agents/mcp/embedded) | Built-in MCP server, vectors, own memory product in its cloud | Over the local connection, every call runs as owner |
| [ArcadeDB](https://docs.arcadedb.com/arcadedb/reference/mcp/mcp) | Built-in MCP server with the finest permissions found | [11 more ways](https://github.com/ArcadeData/arcadedb/security/advisories/GHSA-rh68-xw7c-42pm) around them were fixed in Dec 2026 |
| [Kuzu](https://github.com/kuzudb/kuzu) | Archived in Oct 2025 | Its most active successor, [LadybugDB](https://github.com/LadybugDB/ladybug), ships MCP, vectors, and text search |
| PostgreSQL with [pgvector](https://github.com/pgvector/pgvector) | pgvector 1.0.0 came out on 8 Dec 2026. Supabase and Neon add hosted MCP servers | [Neon](https://github.com/neondatabase/mcp-server-neon) tests schema changes on a temporary branch, the nearest thing to preview then apply |

**What is left for ManjoDB:** a strict schema that is always on, roles, data larger than memory, and an exact preview that is tied to its write with a safe retry. The last one may be a real difference. No evidence shows that users want it. Most of this is still a plan in ManjoDB, while Relate can be used today.

### Question 9: a fair experiment

Section 4 has the design. The main reasons:

- **Change one thing at a time.** P3 exists because a win over plain PostgreSQL could come from the tools alone.
- **Give both sides equal help.** In dbt's test, SQL rose from 64.5% to 90.0% after better data modelling ([dbt Labs](https://docs.getdbt.com/blog/semantic-layer-vs-text-to-sql-2026), Apr 2026, vendor).
- **Do not count repeated runs as separate evidence.** With 27 tasks and 10 runs, that mistake declares a false winner in 14% to 33% of experiments, not 5% (calculation in the notes).
- **Check that the tool was connected.** One published test first ran without its graph tool, and the numbers still looked normal ([Hono test](https://dev.to/harrisonsec/i-tested-codegraph-on-hono-the-tool-call-savings-reproduce-the-cost-savings-dont-389p), Jun 2026, independent).
- **The test can be unfair in both directions.** You wrote the tasks and the language. On the other side, models have seen much SQL and no MQL.
- *A gap in the notes:* they plan 108 tasks, but also say that only new tasks should decide. That leaves 81 for the decision, so I recalculated the chances for 81.

## 6. What this means for the plan

Every change below is a **suggestion for the owner**. I changed no plan file.

| Section | What the plan says now | What the evidence says | Suggested change (owner decides) |
| --- | --- | --- | --- |
| Grand Plan §18.2 | "The strongest AI integration is `manjo validate`" | A validator repairs queries, but hardly changes accuracy for strong models. Silent errors remain | **Suggestion:** call it a repair aid. Move the weight to exact graph tools, clear meanings, and explained empty results |
| Grand Plan §18.4, read profile | Twelve read tools | Thin general tools did worse than raw SQL in one small test. Agents often skip optional tools | **Suggestion:** start with five: schema, find node, query, `reach`, `shortest_path`. Return validation inside every query error |
| Grand Plan §18.4, truncation | Mark `truncated` and `has_more` | Agents may never ask for page two | **Suggestion:** add the total when it is cheap, and a hint for a narrower query |
| Grand Plan §18.4, write flow step 2 | The host shows the preview to a person | The agent can call `preview_write` and then `apply_write` itself. [OWASP](https://cheatsheetseries.owasp.org/cheatsheets/AI_Agent_Security_Cheat_Sheet.html) (opinion of a standards group, read Dec 2026) says a "confirmed" flag is not enough | **Suggestion:** for removals and large writes, require an approval that the agent cannot create. Until then, say "preview", never "approval" |
| Grand Plan §18.4, write flow step 3 | The real write checks everything again, and may fail if the state changed | It may also succeed with a *different effect* than the preview showed | **Suggestion:** refuse the write if its effect differs from the preview |
| Grand Plan §18.4, `apply_write` | Takes a `request_id`, but does not say who makes it | Models sometimes make a new key for the same operation ([study](https://arxiv.org/abs/2611.31554), Nov 2026, independent, small pilot) | **Suggestion:** the MCP adapter creates the key and uses it again |
| Grand Plan §18.4 and §18.1 | Stored text is treated as untrusted data | Correct, but labels do not stop injection, and read-only does not stop theft | **Suggestion:** say this openly in the docs. Advise a separate low-right token, and no secrets in the graph |
| Grand Plan §18.5 | Three skills in v0.1, three more in v0.2 | Most public skills had no effect. Some hurt strong models. Some are never loaded | **Suggestion:** one short skill, tested with and without. Put the basics in the tool descriptions |
| Grand Plan §18.6 | `llms.txt`, `llms-full.txt`, and Markdown pages | `llms.txt` is rarely fetched. On one site, Markdown pages were 56% of agent reads ([Evil Martians](https://evilmartians.com/chronicles/which-ai-actually-reads-your-site-two-months-of-llm-traffic-measured), 2026, vendor) | **Suggestion:** keep all, because they are generated. Put the effort into Markdown pages and the language card |
| Grand Plan §18.7 | MQL gets docs and skills. The comparison is existing Cypher and SQL engines | Unequal help makes the result weak. It also cannot separate language from tools | **Suggestion:** give both sides equal guides. Add "no docs" and "tools only" conditions |
| Grand Plan §28, vectors row | Vectors stay external until there is "demonstrated demand" | **The evidence agrees.** But "demand" has no definition, and the row does not cover the need to find a starting node | **Suggestion:** use the marks from section 3 of this report. Add a separate row for name lookup, and move it earlier. (The index table in §12 also lists full-text as research) |
| Grand Plan Appendix D6, model | Conflicting claims exist side by side, with a `status` | Deciding what is current is the main unsolved problem | **Suggestion:** add a "replaces" link, a valid-from and valid-to time, and an origin for each source. Keep it a design example, not a memory product |
| Grand Plan Appendix D6, query | Shows active claims with their sources | A `follow` with no match removes the row (§8). So claims with *no* source disappear without a word. The query also does not show disagreement, although the question asks for it (my reading) | **Suggestion:** add a second query for claims without a source, and one for conflicts |
| M4 plan §7 | The experiment comes after paths (T15). T14 and T16 to T21 "can be reconsidered if agents do no better" | **The early experiment is right.** But retry and restore have the strongest safety evidence, and other users need them too | **Suggestion:** do not use a result on accuracy to cancel retry or restore. Decide those by whether ManjoDB will hold data that matters |
| M4 plan §7 | Compares ManjoDB with PostgreSQL. No undecided case is described there | Undecided is a likely result. Two setups cannot show the cause | **Suggestion:** add setup P3, 81 new tasks, and the undecided rule before the first run |
| Competitive landscape §4.5 | Names SurrealDB, FalkorDB, ArcadeDB, and Neo4j. The angle is validate, preview, and scoped tokens | Relate is missing. Structured errors, limits, and read-only mode are common now | **Suggestion:** add Relate. Narrow the angle to a strict schema that is always on, answers with their path, and a preview tied to a safe write. Mark it as unproven |

**Where the plan already agrees with the evidence:** external vectors, server-enforced roles, a separate token for each agent, no silent cuts, Markdown pages, edges with a source and a time, and the experiment before more engine work.

## 7. What remains unknown

- **The main question.** I found no independent test of agents on impact or lineage questions with a graph database against a strong PostgreSQL.
- **How agents write MQL.** Nobody has measured it. The project's own language test has not been run either.
- **How much tasks differ from each other.** This number decides how many tasks you need, and nobody has published it for this case. The pilot must measure it.
- **Whether a returned path helps** a person or an agent to notice a wrong answer.
- **Whether a strict schema reduces wrong writes** by agents. I found no evidence for or against.
- **Whether preview then apply prevents harm** in databases. I found no study.
- **How often strong models destroy data** in ordinary databases. The best study used small models.
- **How complete real service and lineage graphs are.** I found no accuracy study for service catalogues, tracing graphs, or OpenLineage imports.
- **Which search works best for a starting node** in a service catalogue. The closest study used database schemas, with one try.
- **How to count independent sources** in agent memory. I found no test.
- **Whether anyone wants this.** Interviews and pilots are postponed. The experiment can show that agents do better. It cannot show that people will use ManjoDB.
- **Limits of this report.** Many 2026 results come from one author or from the tool's own authors. Few have been repeated. I checked the main claims at the source, but not every number in the notes.
