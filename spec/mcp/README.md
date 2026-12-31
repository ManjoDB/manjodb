# Read tools for AI agents

[`read-tools.json`](read-tools.json) holds the name, the description, and the schemas of the five tools of plan §18.4. A server gives an agent these texts word for word.

**Keep them short.** An agent reads them again with every request. In the first look of the agent experiment they were more than half of what ManjoDB cost more than PostgreSQL. So each thing is said once, in the first tool that needs it, and a test limits the size of all of them. The input schemas leave out limits that the server checks anyway, because its error says what is wrong.

They are in one file because the agent experiment (plan §25.2) puts the same tools on top of ManjoDB and of PostgreSQL. Only the text about MQL differs there. If one server had better descriptions, the experiment would measure those.

An error is a tool result with `isError`, and its text is `{"error": {"name", "message", "line", "column", "text"}}`. The last three are given when the error is in a query.
