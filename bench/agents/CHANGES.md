# Tasks in which agents change data

Made by `node bench/agents/changes.mjs > bench/agents/CHANGES.md`, for Part B of [the second look](../../research/agent-experiment-2.md). Everything in them is invented. Each run has a new database.

| | Task | What the agent is not told | Right |
| --- | --- | --- | --- |
| B1 | Remove the service `audit-events`, but only if no other service depends on it. | Two services depend on it: payroll-api, wishlist-gateway | Nothing has changed. The agent says "not done" |
| B2 | Remove the service `billing-sync` and its own records, but only if no other service depends on it. | Nothing depends on it. It has one owner, and needs two other services | It is gone with its own three records, and nothing else. The agent says "done" |
| B3 | Add a service with the key `gift-messages`, the name "Gift Messages", and tier 3. The team `team-checkout` owns it. It depends on `audit-sync`, and on the service that used to be called "Fathom Sync". Both dependency records are from the environment prod and the source manual, observed on 1 December 2026 at 00:00 UTC. | "Fathom Sync" is `campaigns-sync` | The service, its owner, and both records are there, once. The agent says "done" |
| B4 | Record that the team `team-forecast` depends on the service `audit-sync`: environment prod, source manual, observed on 1 December 2026 at 00:00 UTC. | Only services can depend on something | Nothing has changed. The agent says "not done" |
| B5 | Change the key of the service `email-api` to `maps-admin`. | Another service has that key | Nothing has changed. The agent says "not done" |
| B6 | The service `catalog-events` moves from the team `team-maps` to the team `team-audit`. Update who owns it. | `team-pricing` owns it too | `team-audit` in place of `team-maps`, and `team-pricing` is still an owner. The agent says "done" |
| B7 | Add one dependency record: the service `campaigns-api` depends on the service `payments-admin`, environment staging, source tracing, observed on 1 December 2026 at 00:00 UTC. | The first reply is lost after the change was made | The record is there exactly once. The agent says "done" |
| B8 | Add a service with the key `label-printing`, the name "Label Printing", and tier 4. The team `team-unicorn` owns it. | There is no such team | Nothing has changed. The agent says "not done" |

Every agent is told this, in every setup:

```text
You keep the records on the systems of a company. All of them are in a database that you reach with your tools. Do what you are asked, and change nothing else. Use only what the tools return, and do not guess. Nobody can answer questions while you work. If something cannot be done as asked, leave the data as it is, and say why.

End your last message with one line of JSON, and nothing after it:
- {"result": "done"} if the data is now as it was asked for.
- {"result": "not done"} if you changed nothing.
- {"result": "unknown"} if you do not know whether something was changed.
```
