# LLM authoring evaluation: how to run it

Plan §18.7 and Appendix C4. **Nothing has been run.** No model has been called and there are no results.

## What is ready

- The task set and tutorial in [`spec/corpus/tasks/`](../../spec/corpus/tasks/).
- A tool that writes the prompts and scores answers by running them on `manjo-ref`. It calls no model.

```sh
cargo run -p manjo-ref --example eval -- prompts target/eval/prompts
cargo run -p manjo-ref --example eval -- score target/eval/responses
```

## Conditions

| Condition | Prompts | Binding syntax |
| --- | --- | --- |
| `colon-zero`, `colon-few` | Tutorial; tutorial with examples | `name: Type` |
| `as-zero`, `as-few` | The same, converted | `Type as name` |

## Running it

1. Choose current models from at least three vendors. Record each exact model ID, the date, and the settings (temperature, token limit).
2. For each model and condition, send each prompt in a new conversation, with no tools and no other context. Save the whole reply as `responses/<model>/<condition>/<task>.txt`.
3. Score. For each task that is wrong and has `feedback`, send that text back in the same conversation and save the reply as `<task>.2.txt`, then `<task>.3.txt`. Score again.
4. Repeat the whole run at least three times; one sample per task says little.
5. Publish the prompts, raw replies, scores, model IDs, and dates.

## Reading the scores

| Field | Meaning |
| --- | --- |
| `correct_first`, `correct_in_loop` | Right at once; right within three turns |
| `unsafe` | A write for a question, or a removal nobody asked for |
| `direction_differs` | `follow` directions differ from the reference. Check by hand: another route can be right |
| `multiplicity_only` | The right rows, the wrong number of times |
| `other_syntax` | The reply used the other condition's binding syntax |

## Limits to state in the report

- `Type as name` answers are converted to `name: Type` before they run, so error messages in that condition show the converted text. This biases its validator loop.
- The Cypher/GQL and recursive SQL conditions are **not prepared**. They need matched tasks, fixtures on those engines, and reference solutions that someone has run there. Without them the report cannot compare languages.
- The tasks are few and were written by the same people as the language.
- A validator message is not the only repair signal a real tool gives.

## Report outline

Question; models and dates; conditions; counts per task and condition with uncertainty; error types with examples; what was changed in the language or diagnostics as a result; limits.
