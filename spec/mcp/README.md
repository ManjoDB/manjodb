# Read tools for AI agents

[`read-tools.json`](read-tools.json) holds the name, the description, and the schemas of the five tools of plan §18.4. A server gives an agent these texts word for word, with the shared `$defs` added to each input schema that needs them.

They are in one file because the agent experiment (plan §25.2) puts the same tools on top of ManjoDB and of PostgreSQL. Only the text about MQL differs there. If one server had better descriptions, the experiment would measure those.

An error is a tool result with `isError`, and its text is `{"error": {"name", "message", "line", "column", "text"}}`. The last three are given when the error is in a query.
