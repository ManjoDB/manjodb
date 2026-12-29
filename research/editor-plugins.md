# Research note: editor and IDE plugins

**Date:** 2026-12-14. **Feeds:** plan §14.7 ([`ManjoDB-Grand-Plan.md`](../ManjoDB-Grand-Plan.md)).

Questions: which editors can ManjoDB support, what does each require, and what will collide with it? Facts below were read from the linked pages or their public APIs on the date above, and checked again the same day. Install counts change daily.

## 1. What comparable databases ship

- **Neo4j for VS Code** is official and open source. Its language support is one library behind a language server, bundled into the extension [T1]. The Marketplace listing shows highlighting, linting, completion, hover, formatting, connections, and query results, with about 50,000 installs [T2].
- **MongoDB for VS Code** has about 3.3 million installs [T3]. A database extension can be a main way people meet a database.
- On JetBrains, the graph-database plugins found by search are third-party, the largest with about 36,000 downloads [T4].

**Reading:** a graph database is compared on its editor support. One language server shared by several editors is the established shape.

## 2. The name clash

| Finding | Source |
| --- | --- |
| 10 VS Code extensions claim the `.mql` file extension, `jf17.mql-lang` (language ID `mql`, about 4,300 installs) among them. An earlier version of this note said two: it had read only the top results of a text search | [T3], searched by file extension |
| Searching "MQL" mostly returns MetaTrader tools, which use `.mq4`, `.mq5`, and `.mqh`, not `.mql` | [T3] |
| GitHub's Linguist has `MQL4` and `MQL5` but nothing for `.mql` | [T5] |

A shared **language ID** merges two languages' settings and grammars, so ManjoDB must not use `mql`. A shared **file extension** makes the editor pick one, so users with another of those extensions could get the wrong highlighting. No extension claimed `.manjoql` or `.mjql`, and Linguist lists neither. MongoDB also calls its query language MQL.

## 3. VS Code and its forks

- A database extension can register an MCP server with the editor through `registerMcpServerDefinitionProvider` [T6].
- Secrets belong in `SecretStorage`; workspace and global state are plain text [T7].
- An extension can declare `limited` support for untrusted workspaces and list settings whose workspace values are ignored until trust is granted [T8].
- **Publishing:** global Azure DevOps access tokens were retired on December 1, 2026. Microsoft's page now gives GitHub Actions trusted publishing (`vsce publish --oidc`) or Entra ID [T9]. Microsoft's issue for trusted publishing was still open, with users reporting in October 2026 that the service did not yet accept it and maintainers then aiming to release it that month [T22]. The first release must test it.
- Platform-specific packages (`--target`) let one extension carry a native binary per platform [T9].
- A publisher is created on the Marketplace management page. Its ID is unique and cannot be changed, and its display name must be unique too [T9]. A JetBrains vendor ID cannot be edited later either [T23].
- **Open VSX** serves VS Code forks and needs an Eclipse publisher agreement and a namespace [T10]. The `manjodb` namespace did not exist on the date above.

## 4. JetBrains

- **The edition limit is being lifted.** JetBrains announced on June 26, 2026 that it is open-sourcing the platform's LSP client, for 2026.2 and the 2026.1.4 build, and that it is working with Google on Android Studio [T19]. The client's code is in the open-source `intellij-community` repository [T20]. The platform documentation (dated November 30, 2026) still says plugins using it are not available in open-source builds or Android Studio [T11]. The sources disagree, so test on those editions before promising them. No Android Studio release with support was found.
- **LSP4IJ**, a third-party LSP client from Red Hat, is widely installed (about 1.8 million downloads) [T12] and is a fallback where the platform client is missing. It was not evaluated.

## 5. Zed, Neovim, Helix

- **Zed:** every language needs a Tree-sitter grammar from a public repository, pinned to a revision [T13]. The grammar may sit in a subfolder of that repository: Zed's manifest has an optional `path` field [T21], which the documentation does not mention. Extensions must not bundle the language server. The extension ID may not contain "zed" or "extension", and the repository needs an accepted licence; Apache-2.0 is one [T14].
- **Neovim:** `nvim-lspconfig` asks for about 100 stars or other evidence of use before it takes a server [T15]. `nvim-treesitter` documents custom parsers, so users can configure both by hand before then [T16].
- **Helix:** a language is added by a pull request with a `languages.toml` entry and highlight queries [T17].
- **GitHub highlighting:** Linguist asks for about 2,000 indexed files before adding a new extension, and does not take very new languages [T18]. It is out of reach for now.

## 6. Recommendations

1. **One language server, `manjo lsp`**, and thin clients. No editor gets its own parser for diagnostics.
2. **VS Code first**, published to both registries. It reaches the forks too.
3. **Language ID `manjo-mql`, files `.manjoql`** (decided 2026-12-14). Decide before the first publication whether the language keeps the name MQL.
4. Neovim, Helix, and Zed follow from the language server plus one Tree-sitter grammar.
5. **JetBrains last**, on demand, because of its separate build stack and the unsettled edition support.
6. Claim the publisher names early.

## 7. Publisher names

Checked on 2026-12-14, with a known publisher as a control in each registry.

| Registry | `manjodb` | `manjo` |
| --- | --- | --- |
| Visual Studio Marketplace | No public publisher page | No public publisher page |
| JetBrains Marketplace | No public vendor page | No public vendor page |
| Open VSX | Namespace not found | Namespace not found |

No page does not prove that a name can be registered: only creating it does.

**2026-12-29:** the VS Code publisher `manjodb` is claimed for the project. JetBrains and Open VSX still showed no `manjodb`, and it is not claimed there.

## 8. Not checked

Visual Studio, Eclipse, Sublime Text, and Emacs; which VS Code forks support the MCP registration API; whether an Android Studio release can run the platform's LSP client.

## Sources

- **[T1]** Neo4j, *cypher-language-support*. <https://github.com/neo4j/cypher-language-support>
- **[T2]** *Neo4j for VS Code*. <https://marketplace.visualstudio.com/items?itemName=neo4j-extensions.neo4j-for-vscode>
- **[T3]** Visual Studio Marketplace gallery API, searches for `mql` and `cypher`. <https://marketplace.visualstudio.com/vscode>
- **[T4]** JetBrains Marketplace, search for `cypher`. <https://plugins.jetbrains.com/search?search=cypher>
- **[T5]** GitHub Linguist, `languages.yml`. <https://github.com/github-linguist/linguist/blob/main/lib/linguist/languages.yml>
- **[T6]** VS Code, *MCP developer guide*. <https://code.visualstudio.com/api/extension-guides/ai/mcp>
- **[T7]** VS Code, *Remote extensions*, persisting secrets. <https://code.visualstudio.com/api/advanced-topics/remote-extensions>
- **[T8]** VS Code, *Workspace Trust extension guide*. <https://code.visualstudio.com/api/extension-guides/workspace-trust>
- **[T9]** VS Code, *Publishing extensions*. <https://code.visualstudio.com/api/working-with-extensions/publishing-extension>
- **[T10]** Open VSX, *Publishing extensions*. <https://github.com/eclipse/openvsx/wiki/Publishing-Extensions>
- **[T11]** JetBrains, *Language Server Protocol*. <https://plugins.jetbrains.com/docs/intellij/language-server-protocol.html>
- **[T12]** *LSP4IJ*. <https://plugins.jetbrains.com/plugin/23257-lsp4ij>
- **[T13]** Zed, *Language extensions*. <https://zed.dev/docs/extensions/languages>
- **[T14]** Zed, *Publishing prerequisites* and *License requirements*. <https://zed.dev/docs/extensions/publishing/prerequisites>
- **[T15]** nvim-lspconfig, *Contributing*. <https://github.com/neovim/nvim-lspconfig/blob/master/CONTRIBUTING.md>
- **[T16]** nvim-treesitter. <https://github.com/nvim-treesitter/nvim-treesitter>
- **[T17]** Helix, *Adding languages*. <https://github.com/helix-editor/helix/blob/master/book/src/guides/adding_languages.md>
- **[T18]** GitHub Linguist, *Contributing*. <https://github.com/github-linguist/linguist/blob/main/CONTRIBUTING.md>
- **[T19]** JetBrains Platform forum, *Open-sourcing the LSP client API*, June 26, 2026. <https://platform.jetbrains.com/t/open-sourcing-the-lsp-client-api/4556>
- **[T20]** `intellij-community`, `platform/lsp`. <https://github.com/JetBrains/intellij-community/tree/master/platform/lsp>
- **[T21]** Zed source, `GrammarManifestEntry`. <https://github.com/zed-industries/zed/blob/main/crates/extension/src/extension_manifest.rs>
- **[T22]** *Trusted Publishing for extensions*, microsoft/vsmarketplace issue 1422. <https://github.com/microsoft/vsmarketplace/issues/1422>
- **[T23]** JetBrains, *Organizations*. <https://plugins.jetbrains.com/docs/marketplace/organizations.html>
