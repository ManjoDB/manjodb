# Datasets

Data for the two reference applications: dependency impact (`d1`) and data lineage (`d2`). Nothing here is real, and the data is not committed: a seed gives the same bytes on every machine, and `checksums.json` holds their SHA-256.

```sh
node bench/datasets/generate.mjs d1 small
```

This writes `target/datasets/d1-small/`, which `manjo run --fixture` takes. `--out` and `--seed` change the folder and the seed. A set that does not match its recorded checksum is an error.

| Scale | Nodes | Edges | Size of `d1` / `d2` | Largest hub, `d1` / `d2` |
| --- | --- | --- | --- | --- |
| `adversarial` | 5,146 / 3,127 | 5,379 / 6,143 | 1.2 MB / 0.6 MB | 5,000 / 3,002 |
| `small` | 10,000 | 100,000 | 15 MB / 7 MB | over 1,000 |
| `medium` | 1,000,000 | 10,000,000 | 1.6 GB / 0.7 GB | 95,620 / 111,381 |
| A multiple of 100 from 1,000 to 1,000,000 | As given | 10 for each node | | |

The two medium sets take about half a minute and 250 MB of memory each to generate.

## Shape of the generated sets

- **`d1`:** 95% services and 5% teams. Services mostly depend on older ones: often on a few popular ones, often on a recent one. One record in 200 may point anywhere, which makes cycles. A third of the records are more evidence for the pair before. 4% of services have no owner, and some have two. No service depends on itself.
- **`d2`:** 30% datasets, 40% jobs, 15% runs, and 15% dashboards. Jobs read older datasets and write newer ones, with the same rare exceptions. 5% of datasets are written by no job, and 2% are out of use. Every run has one job.

The proportions are guesses, not measurements of a real company. To reach the plan's 10 edges for each node, a `d2` job reads about 20 datasets on average, which is probably more than usual.

## The adversarial sets

Built by hand in [`adversarial.mjs`](adversarial.mjs), and found by their keys:

| `d1` | Case |
| --- | --- |
| `chain-00` to `chain-40` | 40 hops, past the depth limit of 32 |
| `self`, `pair-a`, `ring-0`, `ring-entry` | Cycles of 1, 2, and 5, and a way into one |
| `ladder-00a` to `ladder-20b` | About a million paths between 42 services |
| `hub` | 5,000 consumers |
| `parallel-a` | 200 records for one pair |
| `way-start` | A short way that is not `prod`, and a longer one that is |
| `tie-start` | Two shortest paths, for the tie rule of RFC-0007 |
| `owned-by-*`, `alone` | None, one, and three owners; nothing at all |
| `far-0` to `far-7` | Owners at exactly six and seven steps |
| `way-staging` | A consumer with no record from `prod` |
| `tier-*` | 0, −1, and the ends of the integer range |
| Others | Letter case, spaces, an empty key, quotes, line breaks, two spellings of "café", other scripts, and the longest key |

| `d2` | Case |
| --- | --- |
| `chain-00` to `chain-17` | 17 stages, past 10 and past 32 hops |
| `view-both` | A dashboard near and far from one dataset |
| `loop`, `ring-0` | A job that reads what it writes; three jobs in a ring |
| `ladder-0a` to `ladder-6b` | 4,096 ways through 14 datasets |
| `source`, `repeat` | 3,001 readers, one of which reads it twice |
| `twice-in` | Two stages, with the first record made twice |
| `no-writer`, `three-writers`, `unused`, `untouched`, `no-edges`, `empty` | Nothing on one side, or on both |
| Runs `tie-1`, `tie-2` | Two latest runs at the same moment |
| Runs `odd-status`, `before-1970` | An unexpected status; a negative time |
| `shared` | One key on four types |

They include states that an application might want to forbid, such as `self`. They test queries, not the rules on [invalid states](../../research/product-proof/invalid-states.md).

## Known limits

- **The in-memory evaluator cannot run `medium` on an ordinary computer.** Loading `d2` at 30,000 nodes took 113 MB, and `d1` at 10,000 took 107 MB, so the medium sets would need roughly 4 GB and 10 GB (estimated, not tried).
- **Its default budgets refuse some queries before that.** It holds every node of the first type at once, and stops at 10,000.
- The shapes for storage experiments (uniform, deep chains, and so on; plan §23) are not here. They belong to M3.
