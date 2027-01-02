# RFC-0012: The server

**Date:** 2027-01-02. **Status:** accepted 2027-01-02. **Milestone:** M5, part A (T1 in the [plan](m5-implementation-plan.md)).
**Builds on:** §13 and §19 of the [spec](../ManjoDB-Grand-Plan.md), [RFC-0004](0004-transactions-receipts-faults.md) (writes that are sent twice), [RFC-0005](0005-protocol-v1-values-errors.md) (values and errors), and the requests of RFC-0007, 0009, 0010, and 0011.

## 1. Motivation and scope

Until now one program at a time can use a database, and it has to be written in Rust. `manjo serve` lets several programs on one computer use it over HTTP.

**Non-goals, all for part B or later:** other computers, TLS, web pages that call the server themselves, changing the schema, backups, and logins through the server, cancelling by address, metrics, an audit log, and a configuration file.

## 2. Addresses

All begin with `/v1/`. Bodies are JSON, as in RFC-0005 §2. A field that is not known is an error.

| Address | Role | Request | Response |
| --- | --- | --- | --- |
| `GET /v1/health` | none | | `{"status": "ok"}`, and nothing else |
| `GET /v1/capabilities` | reader | | §7 |
| `GET /v1/schema` | reader | | `{"catalog_epoch", "schema"}` |
| `POST /v1/query` | reader | `mql`, `params`, limits (§5) | RFC-0005 §3.1 |
| `POST /v1/validate` | reader | `mql` | `{"signature"}`, or the error with its place |
| `POST /v1/explain` | reader | `mql` | The plan |
| `POST /v1/paths/reach` | reader | RFC-0007 §2, limits | RFC-0007 §6 |
| `POST /v1/paths/shortest` | reader | RFC-0007 §2, limits | RFC-0007 §6 |
| `POST /v1/nodes/find` | reader | RFC-0009 §2, limits | RFC-0009 §4 |
| `POST /v1/write` | writer | `request_id`, `mql`, `params`, `dry_run`, `timeout_ms` | The receipt, RFC-0005 §3.2 |
| `GET /v1/writes/{request_id}` | writer | `?wait_ms=` | `{"state", "receipt"}`, RFC-0004 §6 |

- **`request_id` is required for a write,** except for a dry run. If the server made one up, a client that lost the answer could not ask what became of it.
- `meta.snapshot` of RFC-0005 §3.1 is left out. Nothing takes it yet.
- An address that does not exist is 404, and a wrong method 405. Both have an error body, `invalid_request`.
- HTTP/1.1 only, on `127.0.0.1:7421`. `--port` changes the port. **There is no option for another address.**

## 3. Who may ask

**Every request except `health` needs a token,** also on this computer: `Authorization: Bearer manjo_…`. Any website that is open in a browser can send requests to this computer, and any program that runs on it too.

- **A token** is `manjo_` and 32 random bytes in base64url. It is shown once, when it is made.
- **A login** is a label, a role, and the SHA-256 of its token. A slow hash or a salt would add nothing: nobody can guess 32 random bytes.
- **Labels** have 1 to 64 letters, digits, `-`, `_`, or `.`. **A label is never used twice,** even after its token is revoked, because receipts and the log name it. `local` is taken: it stands for writes without a server.
- **Roles:** a reader may ask, and a writer may also write. An admin may do what a writer may; what else, comes with part B.

| Error | When |
| --- | --- |
| `unauthenticated`, 401 | No token, a wrong one, or a revoked one. The message does not say which |
| `forbidden`, 403 | The role is not enough, or the request comes from a web page (§4) |

### Where logins are kept

In `tokens.json` beside the data. So a backup and an export hold no logins, and the stored bytes of a database do not change. **After a restore, logins have to be made again.**

- `manjo token create <label> --role <role>`, `list`, and `revoke <label>` change the file. They work while the server runs, which looks at the file again within a second.
- `manjo init` makes the login `admin`, and writes its token to `admin.token` in the same folder.
- **On Linux only the owner can read both files.** On Windows they have the permissions of their folder. Inside a user's own folder that is the user, the system, and administrators. Elsewhere, `init` warns.

## 4. Web pages

**A request with an `Origin` header is refused,** and so is one whose `Host` is not `127.0.0.1`, `localhost`, or `[::1]` with the right port. Browsers send `Origin` with each request that a page makes to another place, and the check of `Host` stops a website that gives its own name the address of this computer. There are no CORS headers. A body must be `application/json`.

So a web application has a server side that talks to ManjoDB. The token then never reaches the browser.

## 5. Time and limits

A request may ask for **less** than the server allows, and never for more.

| Field | Default | At most |
| --- | --- | --- |
| `timeout_ms` | 10,000 | 60,000 |
| `max_examined_edges` | That of the operation: 100,000, or 10 million with `nearest` | The same |

- Time begins when the request has arrived, so waiting counts.
- For a write, the time is for waiting and running. A commit that has begun is finished.
- A body has at most 8 MiB, or it is `payload_too_large`.

**For all requests together:**

| | Default | Beyond it |
| --- | --- | --- |
| Reads that run | 16 | They wait |
| Reads that wait | 64 | `overloaded`, 429 |
| Counts with `nearest` that run, beside the reads | 4 | They wait |
| Counts that wait | 32 | `overloaded`, 429 |
| Writes that wait | 64 | `overloaded`, 429 |
| Memory of searches (RFC-0011 §3) | 1 GiB | The search that needs more is `overloaded` |

`overloaded` and `writer_busy` say in `retry_after_ms` when to try again.

A `count` ([RFC-0013](0013-sync-count-show.md)) takes one of the places for counts too.

*The places for counts were added on 2027-01-02, after a measurement: 16 large counts took all places, and a small read beside them waited for seconds.*

## 6. When the connection breaks

- **A read stops,** because nobody waits for it.
- **A write that has not begun to commit stops, and nothing is changed.** One that has begun is finished.
- **The client cannot know which.** It sends the same request with the same ID again, and gets the first receipt, or the write runs now. Or it asks `GET /v1/writes/{id}`, whose `not_committed` is final (RFC-0004 §6).

**When the server stops** (Ctrl+C, or the system asks), it takes no new requests, finishes the write that runs, gives reads 5 seconds, and closes the database. A kill at any moment is a crash like others (RFC-0004 §9).

## 7. Capabilities

```json
{
  "server_version": "0.0.0", "protocol": "v1", "profiles": ["mql.v0_1"],
  "capabilities": ["query.v1", "write.receipts.v1", "paths.reach.v1", "paths.reach.nearest.v1", "paths.shortest.v1", "nodes.find.v1"],
  "limits": {"timeout_ms": 60000, "max_examined_edges": 100000, "max_counted_edges": 10000000, "body_bytes": 8388608}
}
```

A client asks for these, and does not guess from the version. The names are kept in `spec/capabilities.json`.

## 8. What the server writes down

One line for each request, to standard error: time, address, label, status, duration, and the code of an error. **Never** a token, a query, a parameter, or a value. A commit, and the answer to it, are two lines, so that a lost answer can be seen later.

## 9. Alternatives

| Choice made | Alternative | Why not |
| --- | --- | --- |
| Logins in a file | In the database, as spec §19.1 says | Each backup would hold them, and the stored bytes are frozen without a place for them |
| A token on this computer too | Trust whatever runs here | Websites and other users' programs run here as well |
| Refuse all web pages | A list of allowed ones | Then the token is in the browser. Nothing in part A needs it |
| The client makes the request ID | The server makes it | See §2 |
| No option to listen elsewhere | Allow it with a warning | Without TLS the token could be read on the way. People overlook warnings |
| HTTP and JSON | A binary protocol | Harder to look at. Measure first (spec §13.2) |

## 10. Test plan

- Each answer is the same JSON as that of the engine, in the random comparison of `manjo-faults`, through a real server.
- Each row of §3, §4, and §5, on both sides of its limit. A page from another origin, a wrong `Host`, a form as body.
- **No secret gets out:** tests with tokens and values that are easy to recognize look for them in all output, errors, logs, and the database file.
- Writes with connections cut at random moments, on both ways, and with kills. Each write is there exactly once, or the client has been told that it is not.
- 100 clients at once, with large counts among them: answers or `overloaded`, and memory stays within the limit.
- An OpenAPI description in `spec/protocol/`, and a test that compares it with what the server takes and gives.

## 11. Questions, settled on acceptance

The owner accepted each recommendation.

| Question | Recommendation |
| --- | --- |
| Does a write stop if its client is gone before the commit? | **Yes.** The client has to send it again in any case, and then it runs once |
| Refuse every request that a web page makes? | **Yes, in part A.** The application of T9 gets a small server side |
| Are the files on Windows safe enough with the permissions of their folder? | **Yes, inside your own user folder,** and with the warning elsewhere |
| Do logins have to be made again after a restore? | **Yes.** It is the price for backups without logins |

## 12. Changes elsewhere, when this is accepted

| Document | Change |
| --- | --- |
| Spec §13.2, §13.3, §13.5, §19.1 | Point here: one address to listen on, the list above, logins in a file |
| RFC-0005 §3.1 | `meta.snapshot` is left out for now |
| `spec/` | `capabilities.json`; `protocol/openapi.json` |
