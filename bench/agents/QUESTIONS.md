# Questions of the agent experiment

Made by `node bench/agents/questions.mjs > bench/agents/QUESTIONS.md`. S is the world of services, and L the world of data pipelines. Everything in them is invented.

## Step 2: the first look

| | Question | Kind | Right answer |
| --- | --- | --- | --- |
| S01 | Some people still call one of our services "Cobalt Gateway". Which services are affected, directly or indirectly, if it fails? | inexact name | 8: chat-events, checkout-worker, contracts-gateway, … |
| S04 | Which services are affected, directly or indirectly, if `ledger-sync` fails? | several steps | 18: billing-sync, cart-worker, chat-store, … |
| S10 | Which services are affected, directly or indirectly, if `orders-worker` fails, when only dependency records from the environment `prod` count? | a condition | 27: billing-sync, campaigns-api, checkout-store, … |
| S12 | Which services are affected, directly or indirectly, if `payments-ledger` fails? | no answer | **Nothing:** it does not exist |
| L01 | Wrong values were found in the dataset that used to be called "Basalt table". Which dashboards may show wrong data because of it, at any distance downstream? | inexact name | 19: campaigns-board-report, campaigns-weekly-report, cart-alerts, … |
| L04 | Which datasets does the dashboard `campaigns-board-report` depend on, at any distance upstream, including those that it uses itself? | several steps | 28: clean.catalog, clean.consent, clean.identity, … |
| L08 | How did a change in the dataset `raw.fraud` reach the dashboard `fraud-alerts`? Give one shortest chain, from the dataset to the dashboard, with every job and dataset on the way. | a chain | A chain of 9 hops |
| L11 | For which jobs did the most recent run fail? Leave out jobs that never ran. | a condition, suits SQL | 22: clean-fraud, clean-identity-backfill, clean-orders, … |

## Step 3: kept for later

| | Question | Kind | Right answer |
| --- | --- | --- | --- |
| S02 | An incident note says "Pangolin is down". Which services depend directly on that service? | inexact name | 2: chat-events, pricing-api |
| S03 | One service decides what is allowed for stored consent. Which services does it need, directly or indirectly? | inexact name | 6: campaigns-worker, ledger-worker, search-admin, … |
| S05 | Which teams must be told if `gifts-events` fails? A team must be told if it owns that service or any service that is affected, directly or indirectly. | several steps | 13: team-checkout, team-gifts, team-maps, … |
| S06 | Of the services that are affected, directly or indirectly, if `support-sync` fails, which ones have no owner? | several steps | 4: chat-store, exports-rules, fraud-store, … |
| S07 | How many different services does `exports-rules` need, directly or indirectly? | several steps, suits SQL | 36 |
| S08 | Why does `translation-events` need `consent-worker`? Give one shortest chain of services, from the first to the last, both included. | a chain | A chain of 8 hops |
| S09 | Why is `wishlist-admin` affected if `consent-worker` fails? Give one shortest chain of services, starting with `wishlist-admin` and ending with `consent-worker`. | a chain | A chain of 7 hops |
| S11 | Which services have at least four different services that depend directly on them, counting only dependency records from `prod` or `staging`? | a condition, suits SQL | 8: campaigns-worker, ledger-worker, orders-worker, … |
| L02 | The job that older documents call "Quokka job" wrote wrong values. Which datasets may be wrong now, at any distance downstream, including those that it writes itself? | inexact name | 4: daily.billing, features.billing, features.suppliers, … |
| L03 | Which dashboards depend, at any distance, on the raw data about goods that buyers send back? | inexact name | 2: returns-alerts, returns-weekly-report |
| L05 | Which jobs are downstream of the dataset `raw.campaigns`, at any distance? | several steps | 8: clean-campaigns, clean-chat, prepare-catalog, … |
| L06 | The run `run-0087` was given wrong settings. Which dashboards may show wrong data because of what its job writes, at any distance downstream? | several steps | 7: audit-weekly-report, catalog-alerts, identity-weekly-report, … |
| L07 | How many different dashboards are downstream of the dataset `raw.translation`, at any distance? | several steps, suits SQL | 31 |
| L09 | How did a change in the dataset `raw.media` reach the dashboard `campaigns-weekly-report`? Give one shortest chain, from the dataset to the dashboard, with every job and dataset on the way. | a chain | A chain of 9 hops |
| L10 | Which jobs had at least one failed run that started on or after 20 November 2026 (UTC) and write a dataset that a dashboard uses directly? | a condition | 16: prepare-audit, prepare-gifts, prepare-hiring, … |
| L12 | Which dashboards may show wrong data, at any distance downstream, if the dataset `daily.vouchers` is wrong? | no answer | **Nothing:** it does not exist |
