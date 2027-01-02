# M5 implementation plan: server and client

**Date:** 2027-01-02. **Status:** accepted 2027-01-02, with all recommendations of §8. The server runs since the same day; the client is next. **Plan:** M5 in §25.2, and §13, §14, §19, and §20 of the [spec](../ManjoDB-Grand-Plan.md). **Contracts:** RFC-0002 to [RFC-0005](0005-protocol-v1-values-errors.md), [RFC-0007](0007-paths.md), and [RFC-0009](0009-find-nodes.md) to [RFC-0011](0011-large-answers.md).

**Question:** is the contract usable from applications?

**In one sentence:** start a server on this computer, connect from TypeScript, build one small real application on it, and then decide whether the rest is worth building.

Each task is test-first and ends with `pnpm check` passing. A task that finds a gap in a contract amends the RFC in the same change.

## 1. Why in two parts

M5 in the spec is large: a server, logins, a client, a schema language in TypeScript, conformance tests, online administration, metrics, and more. Two things speak against building all of it now:

- **Nobody has asked for it yet.** The gate for that stands before v0.1, and not before M5.
- **The agent tests showed no advantage over PostgreSQL** ([results](../research/agent-experiment-2.md)). A server does not change that.

So **part A** builds what one application needs, and ends with a real one. **Part B** is the rest, and is only listed here. It gets a plan of its own if the owner wants it after part A.

## 2. What exists

| Piece | State | What M5 does with it |
| --- | --- | --- |
| Engine | Reads, writes, paths, name lookup, schema, backup while running. Many threads can use one database | Puts a server in front |
| Requests that are sent twice | `write_once` and `lookup` with a request ID | Gives them to clients |
| Values, errors, and their HTTP status | RFC-0005, `spec/errors.json` | Follows them |
| Who made a write | Receipts and the log store a name. It is always `local` today | Stores the name of the login |
| `manjo mcp` | Opens the folder itself, for one person | Part B moves it behind the server |
| `manjo-server`, `@manjodb/client`, `@manjodb/schema` | Empty | The first two become real in part A |

## 3. Gaps to settle first

These go into **RFC-0012**, which the owner accepts before any code.

| Gap | Recommendation |
| --- | --- |
| The list of addresses is a sketch (§13.3), and misses `find_nodes` and `profile` | Part A has: capabilities, query, write, receipt lookup, validate, explain, both paths, name lookup, schema, and health. `profile` is for part B |
| **Each request needs its own deadline and limits.** The engine has one set for the whole database | A request may ask for less than the server allows, never for more |
| **Nothing can be cancelled.** A read goes on after its client has gone | The engine looks at a flag where it already looks at the clock. A write can be cancelled until it commits |
| **Large counts take memory,** up to about 1 GB each (RFC-0011) | One budget for all requests together. Who finds it used up gets `overloaded`, and can try again |
| Where logins are kept. §19.1 says in the database, and the stored bytes are frozen without a place for them | **In a file beside the data,** hashed. Then a backup holds no logins, and the layout stays as it is |
| How schema changes get in, without addresses for it | In part A with `manjo migrate apply`, while the server is stopped |
| Which library | `axum` with `tokio`, which the connection for agents already brings in. The engine's work runs on threads of its own, because it blocks |

## 4. Part A

### Wave 5a: the rules

- [x] **T1. RFC-0012: the server.** Addresses, requests and responses, logins and roles, deadlines, limits, and the list of capabilities, with an OpenAPI description in `spec/protocol/`. *Done when* the owner has accepted it. **Accepted 2027-01-02.** The [description](../spec/protocol/openapi.json) is held against a real server by a test.

### Wave 5b: the server

- [x] **T2. Deadlines, limits, and cancelling in the engine.** *Done when* a cancelled read stops within 100 ms on 1 million edges, and a write that is cancelled at any moment is either whole with its receipt, or not there, in random tests with kills.
- [x] **T3. Logins.** `manjo init` makes an admin token in a file that only its owner can read. `manjo token create`, `list`, and `revoke`, with the roles reader, writer, and admin. *Done when* no token is ever in a log, an error, or the database, and a test looks for that.
- [x] **T4. `manjo serve`, reading.** Every address of part A except `write`. It listens **on this computer only, and has no switch to change that.** A token is needed here too, because any website open in a browser can send requests to this computer. `Host` and `Origin` are checked. *Done when* each answer is the same JSON as that of the engine, in the random comparison through the server, and a request from a foreign website is refused.
  - **Done 2027-01-02.** 120 random histories gave no difference, and 30 run with every change.
- [x] **T5. Writing.** With a request ID from the client, and the login's name in receipt and log. *Done when* the connection is cut at random moments, the client sends again, and each write is there exactly once.
- [x] **T6. Many at once, and stopping.** Limits on reads at a time, on the queue of writers, and on memory. On stop it takes no new requests, and ends the running ones. *Done when* 100 clients at once get answers or `overloaded`, never anything else, and a kill at any moment leaves a database that passes `check`.
  - **Done 2027-01-02.** Measured with [`load.mjs`](../bench/server/load.mjs) on 1 million edges, on Windows, beside other programs. With 200 counts of 900,000 edges at once, the server had at most 140 MB, and answered small lookups beside them in 1.1 ms at the median and 2 ms at p99. Of the counts, 28 were answered, 165 were told at once to come back, and 7 ran out of time.
  - **This needed a change.** At first, 16 large counts took all places for reads, and a small lookup waited for seconds. They have places of their own now (RFC-0012 §5).
  - **What the server costs:** a lookup takes 0.6 ms through it, and 0.2 ms without it. 12 clients get about 3,700 lookups a second.

### Wave 5c: the client

- [x] **T7. `@manjodb/client`.** `connect`, `query`, `write`, `reach`, `shortestPath`, `findNodes`, and pages one after the other. It sends a write again by itself, with the same ID. Large whole numbers become `bigint`, and never a wrong number. *Done when* it passes T8 on Linux and Windows.
  - **Done 2027-01-02.**
- [x] **T8. Conformance.** The corpus and the cases of §14.3 that part A covers, against a real server, also through a program that loses, repeats, and delays messages. *Done when* each error that the server of part A can send has a case.
  - **Done 2027-01-02.** The whole corpus, [requests for each error](../spec/conformance/errors.json), and 12 programs that write over a connection which spoils more than half of the messages. Each write is there once or not at all, as the client says.
  - **It found three mistakes.** A failed `validate` said `not_committed`, and a write that was refused at the door said `not_applicable`. And the client passed on `not_committed` when an earlier attempt of the same write may have gone through.
  - **Not in it:** errors that need a broken disk, which the tests of the engine have, and the queries of D1 and D2, which the engine answers with 1 million edges and the client does not.

### Wave 5d: one small real application

- [ ] **T9. What breaks if this package has a problem?** A small web page over **real data that is already here:** the packages that this project itself depends on, from `Cargo.lock` and `pnpm-lock.yaml`. Search a package, see what depends on it directly and indirectly, and why; import a new version of the lists. Written only with the client. *Done when* the owner has used it, and the questions of §5 are answered in a report.
  - **So far, 2027-01-02:** [the application](../examples/package-impact/README.md) runs on ManjoDB, with a list of what got in the way.
  - **The [report](../research/m5-part-a.md) says: part B does not start.** The same application needs 234 lines with ManjoDB and 147 with PostgreSQL. For the impact alone it is 29 against 55. The owner has not used the application yet.
  - **Three gaps caused the difference, and are closed** ([RFC-0013](0013-sync-count-show.md)). The application now needs 95 lines. That was measured with the application that the functions were made for, so it is no second answer to §5.
  - **Real data is much less dense than the made-up data.** Of 570 packages, a problem in one that is not our own reaches 7 in the median, 24 at p90, and 112 at most. The longest chain has 10 steps. Through the server, such a question takes 2.4 ms in the median and 14 ms at most.

## 5. What part A has to answer

Written down before building, so that the answer is not fitted afterwards.

| Question | How it is answered |
| --- | --- |
| Is it pleasant to build with? | A list of everything that got in the way, with the time it cost |
| How much code is it, against PostgreSQL? | The same application on PostgreSQL. Gate P3b asks for 30% fewer lines for the traversal |
| Is real data as dense as the made-up data? | How much of the graph a question reaches. In the made-up data it was nearly all ([plan for large graphs](large-graphs-plan.md) §1) |
| What does the server cost? | Time for a small read through the server, against the engine alone |

| If | Then |
| --- | --- |
| The application needs at least 30% fewer lines, and little got in the way | Plan part B |
| It is about even | Stop, or look for a use where graphs matter more, before part B |
| It is worse | Stop. Write down why |

**One application by the author of the database cannot show that others want it.** Talking to two or three teams that have such data would say more, and can happen at any time.

## 6. Part B

**The rule of §5 said to stop here, and the owner decided on 2027-01-02 to go on.** ManjoDB is an experiment that the owner wants to finish, and not a product that has to win the comparison. The rule and its result stay as they are.

- [x] **T10. `@manjodb/schema`.** The schema in TypeScript, with the document, a check for rows, and types. *Done when* the real ManjoDB accepts what it writes, and the application uses it.
  - **Done 2027-01-02.** A property is a Zod schema, so the options are `string({ unique: true })` and `optional(int())`, and not the chains of plan §7.4. TypeScript then knows every type without an assertion. There is no command of its own: `write-document.ts` writes the file.
- [ ] **T11. Changing the schema through the server.** Seeing what would change, and changing it, while programs use the database. Only for the role `admin`, and never with a loss of data that nobody has confirmed.
- [ ] **T12. Commands and agents through a running server.** `manjo run` and the others, and `manjo mcp` with a token that only reads.

**Left out for now:** the embedded package, which the plan decides after interviews (plan §14.6); backups and logins through the server; cancelling by address; metrics, logs for operators, and the audit log; a configuration file; other computers, with TLS; containers; releases.

## 7. Risks

| Risk | What is done |
| --- | --- |
| The first code that listens to a network | This computer only; a token always; no address that changes logins or the schema. A review of security before anything else is allowed |
| A slow or large request stops the others | Limits for each request and for all together (T2, T6) |
| The two sides of a write disagree about what happened | The tests of T5 and T8 cut the connection on purpose |
| The comparison with PostgreSQL favors ManjoDB, because the same author writes both | PostgreSQL gets its own functions for paths, as in the agent test, and the report says who wrote both |

## 8. Questions, settled on 2027-01-02

The owner accepted each recommendation.

| Question | Recommendation |
| --- | --- |
| Part A first, and part B only after its report? | **Yes** |
| Logins in a file beside the data, and not in the database? | **Yes.** A backup then holds no logins |
| Is the application of T9 the right one? | **Yes, unless you have one of your own.** An application that you would really use tells more |
| No other computers in part A, not even with a switch? | **Yes** |
