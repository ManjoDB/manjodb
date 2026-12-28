# bench

The datasets, the benchmark harness, and the PostgreSQL baselines (plan §23).

| Path | Status |
| --- | --- |
| [`datasets/`](datasets/) | Generators for the two reference applications |
| [`tasks/`](tasks/) | The reference tasks in MQL, and a checker with independent answers |
| [`crates/manjo-lab`](../crates/manjo-lab/) | Loads a dataset or a graph of special shapes into a store, and measures it against the gates of RFC-0006 |
| PostgreSQL baselines | Not started |
