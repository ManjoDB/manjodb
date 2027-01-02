# Conformance

What every client must do with a real server.

| File | Content |
| --- | --- |
| [`values.json`](values.json) | The accepted and refused value forms of [RFC-0005](../../rfcs/0005-protocol-v1-values-errors.md) §2 |
| [`errors.json`](errors.json) | One or more requests for each error that a request can bring about, and where the others are tested |
| `schema.json`, `data.jsonl` | The database for `errors.json`, in the form of the [corpus](../corpus/README.md) |

A client also runs the corpus: the documents of `reference`, and the cases of `paths` and `find`. The TypeScript client does all of that in [`packages/client/conformance`](../../packages/client/conformance), with the scenarios that no file describes, such as an answer that is lost.
