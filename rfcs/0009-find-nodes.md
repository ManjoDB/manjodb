# RFC-0009: Finding nodes by name

**Date:** 2026-12-30. **Status:** accepted 2026-12-30. **Milestone:** M4 (T22 in the [plan](m4-implementation-plan.md)).
**Builds on:** plan §18.4 ([`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md)), RFC-0001, [RFC-0005](0005-protocol-v1-values-errors.md), and the shape of [RFC-0007](0007-paths.md).

## 1. Motivation and scope

Every query and every path starts from a node. MQL finds it by ID or by an exact value. A person or an AI agent often knows only part of a name, an old name, or a word from a description. `find_nodes` takes such a text and returns **candidates**, best first, each with what matched.

It never picks one silently. A perfect path from the wrong node is a convincing wrong answer.

**Non-goals:** spelling mistakes, synonyms, and meaning; a score; an index; searching edges; an MQL form. [Research](../research/ai-agents.md) (§3) says when to reconsider the first.

## 2. The request

```json
{"text": "billing api", "in": {"Service": ["name", "old_names"]}, "limit": 10}
```

| Field | Meaning | Default |
| --- | --- | --- |
| `text` | What to look for. 1 to 256 bytes, with at least one letter or digit | Required |
| `in` | Node types to search, each with the properties to search. An empty list means all of its texts. At least one type, and at most 64 properties of each | Every type, all texts |
| `limit` | The most candidates, 1 to 50 | 10 |

**All texts are searched unless the request says otherwise,** undeclared ones included. Nothing in the schema has to be marked, so it works on any database, and the answer says which property matched.

**Old names** live in an ordinary property, one name on each line, because v0.1 has no lists. Each line of a text is compared on its own.

*Since 2027-01-02, `show` asks for properties of the candidates ([RFC-0013](0013-sync-count-show.md) §4).*

## 3. What matches

A line and the text are put in lower case, and then cut into **words**: runs of letters and digits. Everything else only separates, so `billing-api`, `Billing API`, and `billing.api` have the same words.

| `match` | When | `billing api` finds |
| --- | --- | --- |
| `exact` | The line is the text, letter for letter | `billing api` |
| `same_words` | It has the same words in the same order | `Billing-API` |
| `start` | Its first words are those of the text. The last one may go on | `Billing API v2`, `billing-apis` |
| `words` | It has every word of the text, in any order | `API of the old billing` |
| `part` | Every word of the text is somewhere in it | `prebilling-apigateway` |

- Lower case is that of Unicode. Accents count: `cafe` does not find `Café`. Two ways to store the same accent are different texts, as everywhere in ManjoDB.
- A node is a candidate once, with its best line. Of equal ones, that is the first by the name of its property, and then by its place in the text.
- **Order:** by `match`, in the order of the table; then the line with fewer characters; then the node ID. No number is given for how good a match is, because nobody could explain it.

## 4. The response

```json
{
  "candidates": [
    {"node": "12", "type": "Service", "match": "same_words", "property": "name", "text": "Billing-API",
     "keys": {"key": "billing-api"}}
  ],
  "total": 1,
  "has_more": false,
  "words": null,
  "meta": {"commit_seq": 9042, "catalog_epoch": 14, "examined_nodes": 4100}
}
```

- **`keys`** holds the node's unique properties, so that the answer can be the `start` of a path or the value in a query.
- **`total`** counts all candidates, also those past `limit`. The whole search has run, so the number is exact.
- **`text`** is the line that matched, or its first 200 characters.
- **`words`** is given only when there is no candidate: for each word of the text, how many nodes have it as a part of some line. `{"billing": 3, "service": 0}` tells the caller which word to drop. Without this, an empty answer says nothing.

## 5. Limits and errors

- It reads every node of the types searched. A million nodes take about half a second (§7). The deadline of a read holds, and running past it is `deadline_exceeded`, never a part of the answer.
- A type or a property that is not in the schema is `unknown_type` or `unknown_property`, unless the type allows undeclared properties. A property of another kind is `type_mismatch`. Any other malformed request is `invalid_request`.

## 6. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| Search all texts by default | Mark properties in the schema | A new part of the schema document and of the stored bytes, for something a request can say. It can be added later without changing answers that name their properties |
| Five named kinds of match | A score, such as BM25 | It depends on all other data, so an answer would change when unrelated nodes do. Agents take numbers for certainty |
| Every word must match | Return nodes with some of the words | Long lists of weak candidates. `words` tells the caller how to ask again |
| A scan | A word index | More to store and keep right with each write. A scan is quick enough for the sizes of v0.1 |
| No spelling correction | Allow one wrong letter | `prod-eu` and `prod-us` are two letters apart and not the same thing |

## 7. Measured

On a database of 1,000,000 nodes, each with one text of about 11 characters, a search takes **0.3 to 0.7 s**, whether it finds nothing or every node. The first one after opening took 0.6 and 1.2 s. (2026-12-30, the finished `Database::find_nodes`, in WSL, with the file in the memory of the system. The draft of this RFC gave 0.42 to 0.58 s for reading and comparing alone.) Longer texts take longer. It reads all nodes, also those of types that are left out.

## 8. Test plan

- Cases in `spec/corpus/find/`, with the answers worked out by hand: each kind of match, ties, old names on several lines, quotes and other scripts, no match with `words`, and each error.
- `manjo-ref` and the engine agree on random names and texts, in the comparison of T13.

## 9. Questions, settled on acceptance

The owner accepted both recommendations.

| Question | Recommendation |
| --- | --- |
| Is it right to search all texts by default? | **Yes.** It works without setting anything up. Whoever wants less says so in the request |
| Should it forgive spelling mistakes? | **Not in v0.1.** Agents rarely misspell, and a near match in infrastructure names is often another thing. The experiment will show whether it is missed |
