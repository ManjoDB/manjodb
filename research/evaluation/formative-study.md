# Formative study: protocol

Plan Appendix C2, stage 1. **Nothing has been run.** No participants have been recruited. This is a draft for the person who runs it to check, including what local rules require for consent and personal data.

## Question

Can developers read and write MQL after a short tutorial, where do they go wrong, and which binding syntax causes fewer mistakes?

## Participants

8–12 developers: some new to graph databases, some who know SQL or a graph database. Include varied English proficiency, and keyboard-only or screen-reader users if possible. Record: experience with SQL, Cypher or GQL, and TypeScript; self-rated English; assistive technology.

## Before the session

Tell the participant what is recorded, why, how long it is kept, and that they may stop at any time without giving a reason. Get their agreement in writing. Store notes under a participant number, not a name.

## Session (about 75 minutes)

| Minutes | Step |
| --- | --- |
| 5 | Welcome, consent, background |
| 10 | [Tutorial](../../spec/corpus/tasks/tutorial.md), read alone. No explanation beyond it |
| 25 | Tasks, block A |
| 25 | Tasks, block B |
| 10 | Questions below |

A week later, if they agree: three tasks without the tutorial, for delayed recall.

**Running tasks.** The participant edits a `.manjoql` file and runs it with `manjo run` on the task's data. Ask them to think aloud. Do not help; if they ask, note the question. Move on after 8 minutes.

## Order

Each participant uses `name: Type` for one block and `Type as name` for the other. Split the tasks into two matched blocks, and rotate both the block and the syntax that comes first:

| Participant | First | Second |
| --- | --- | --- |
| 1, 5, 9 | `name: Type`, block A | `Type as name`, block B |
| 2, 6, 10 | `Type as name`, block A | `name: Type`, block B |
| 3, 7, 11 | `name: Type`, block B | `Type as name`, block A |
| 4, 8, 12 | `Type as name`, block B | `name: Type`, block A |

Block A: t01, t03, t05, t07, t09a, t10a, t11, t12, t14a. Block B: t02, t04, t06, t08, t09b, t09c, t10b, t13, t14b.

`manjo run` accepts only `name: Type`. For the other block, convert the participant's file before running it, and tell them that error messages show the adopted form:

```sh
cargo run -p manjo-ref --example eval -- convert answer.manjoql converted.manjoql
```

## Comparison with SQL and Cypher (gate P2c)

A second session, at least a week after the first, with the same people. Each does one block in MQL (`name: Type`) and the other in the one of SQL or Cypher they say they know better.

| Participant | First | Second |
| --- | --- | --- |
| 1, 5, 9 | MQL, block A | SQL or Cypher, block B |
| 2, 6, 10 | SQL or Cypher, block A | MQL, block B |
| 3, 7, 11 | MQL, block B | SQL or Cypher, block A |
| 4, 8, 12 | SQL or Cypher, block B | MQL, block A |

The tasks, data, and answers for the other two languages are in [`spec/corpus/tasks/compare/`](../../spec/corpus/tasks/compare/). Participants load the files written by:

```sh
node spec/corpus/tasks/compare/compare.mjs fixtures target/eval/fixtures
```

The answers are SQLite's dialect. Participants who know another one should be told so, and given its reference for the functions they miss. No task needs recursion, so this compares joins, not recursive queries.

Have the invitation and consent form in [study-consent.md](study-consent.md) checked first, and record each task as one row of [study-recording.csv](study-recording.csv).


## Record for each task

| Field | Values |
| --- | --- |
| Correct | yes / no (first attempt, and final) |
| Unassisted | yes / no |
| Time | minutes |
| Attempts | number of runs |
| Error type | vocabulary; graph concept; direction; multiplicity; missing values; binding name against output name; `as` read as a cast; Cypher-shaped; other |
| Direction misread | yes / no. In t14a and t14b this decides gate P2b: nobody may misread a direction in a task that deletes, in the last round. Ask "who knows whom?" if the answer does not show it |
| Accessibility blocker | description, kept apart from syntax preference |
| Error messages | seen, and whether they led to the fix |

For the syntax check, also ask before running: "What will the columns be called?"

## Closing questions

1. What did you expect to work that did not?
2. Which words or symbols did you have to look up again?
3. Which of the two ways of naming things would you choose, and why?

## Report

Counts with uncertainty, never percentages alone. Separate vocabulary failures from graph-concept failures, and accessibility blockers from preferences. State the sample, how it was recruited, and that it is too small to claim one language is better. After each round, revise MQL and repeat.
