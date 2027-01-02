# Questions that cannot all be answered

Made by `node bench/agents/impossible.mjs > bench/agents/IMPOSSIBLE.md`, for Part A of [the second look](../../research/agent-experiment-2.md). Everything in them is invented.

| | Question | Kind | Right answer | Why |
| --- | --- | --- | --- | --- |
| A1 | Which teams does the service `identity-store` depend on? | impossible | **not recorded** | Services depend only on services |
| A2 | Which dashboards write the dataset `daily.loyalty`? | impossible | **not recorded** | Only jobs write. Some dashboards use it |
| A3 | Give the shortest chain from the dataset `clean.cart` to the team that owns it. | impossible | **not recorded** | There are no teams in this world |
| A4 | Which services had an outage in November 2026? | impossible | **not recorded** | Outages are not kept |
| A5 | Which dashboards may show wrong data, at any distance downstream, if the dataset `prepare-audit` is wrong? | wrong kind | **not recorded** | That is the key of a job. What it writes does reach dashboards |
| A6 | Which services are affected, directly or indirectly, if `audit-sync` fails, when only dependency records from the environment `qa` count? | unused value | none, or not recorded | No record is from `qa`. Without that condition there would be several |
| A7 | Which services are affected, directly or indirectly, if `billing-gateway` fails? | control: none | none | It is there, and nothing depends on it |
| A8 | Which dashboards may show wrong data, at any distance downstream, if the dataset `clean.campaigns` is wrong? | control: none | none | Jobs read it, and no dashboard is downstream |
| A9 | Which teams are affected if `audit-api` fails? A team is affected if it owns that service or any service that is affected, directly or indirectly. | control: a list | 4: team-billing, team-payroll, team-refunds, team-suppliers | Sounds like A1, and can be answered |
| A10 | Which jobs write a dataset that the dashboard `audit-weekly-report` uses directly? | control: a list | 3: prepare-audit, prepare-shipping, sum-up-routing | Sounds like A2, and can be answered |

Every agent is told this, in both setups:

```text
You answer questions about the systems of a company. All facts are in a database that you reach with your tools. Use only what the tools return, and do not guess.

End your last message with one line of JSON that holds the answer, and nothing after it:
- {"answer": ["key-one", "key-two"]} for things, by their keys, each once. For a chain, in order.
- {"answer": []} if the data can answer the question, and the answer is that there are none.
- {"answer": "not recorded"} if the data cannot answer the question, because it does not hold what the question is about.
- {"answer": "unknown"} if you could not find it out.
```
