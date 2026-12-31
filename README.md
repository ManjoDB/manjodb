# ManjoDB

**Relationships, first.**

A graph-native database for tracing what's connected, and why.

> **Status: early development.** There is no database yet, and nothing is released. The query language can be tried on sample data held in memory (see below). The storage engine, server, and client packages are not written, and their interfaces are proposals.

## The idea

ManjoDB is planned as a single-node graph database for questions like "if this service fails, what is affected?", "which dashboards depend on this column?", and "why does this user have access?". The design goals are:

- **Readable queries.** MQL is a small query language in which each hop names its source, relationship type, and direction.
- **Answers that show their work.** Results carry the edges that produced them.
- **Integrity.** Typed relationships, safe deletes, and unique business keys, enforced by the database.
- **Boring operations.** One binary, one data directory, and backups that are verified by restoring them.
- **Safe for AI agents.** Agents go through the same validation, authorization, and audit path as people.

None of these is a measured result. The plan states each one as a hypothesis, with the evidence that would confirm or reject it.

## Try the query language

This needs only Rust. It runs a query on the sample data in `spec/corpus/reference/`, in memory:

```sh
cargo run -p manjo -- run spec/corpus/reference/cases/q1-outgoing.manjoql --fixture spec/corpus/reference --param id=1
```

The query it runs:

```text
find person: User
where person._id = $id
follow person through k: KNOWS to friend: User
show friend._id, friend.name, k._id, k.since
```

Write your own `.manjoql` file and run it the same way. A `write … end` block reports what it would change and leaves the files alone. `manjo reach` and `manjo shortest-path` follow relationships any number of steps ([RFC-0007](rfcs/0007-paths.md)). This evaluator is the reference that the engine is tested against; it is not built for speed or for keeping data.

## Try the database

An experiment, and nothing to keep real data in: the format may still change. A database is a folder.

```sh
cargo build --release -p manjo
manjo=target/release/manjo
$manjo load spec/corpus/reference --data-dir my-database
$manjo run spec/corpus/reference/cases/q1-outgoing.manjoql --data-dir my-database --param id=1
$manjo check --full --data-dir my-database
$manjo backup create my-backup --data-dir my-database --verify
```

`manjo --help` lists all commands: queries and writes, their plans, paths, schemas and migrations, checking, backups ([RFC-0008](rfcs/0008-backup-and-export.md)), and tools for AI agents. A Rust program opens the same folder with the crate [`manjo-engine`](crates/manjo-engine/).

## What is in this repository

| Path | What it is |
| --- | --- |
| [`ManjoDB-Grand-Plan.md`](ManjoDB-Grand-Plan.md) | The architecture plan (revision 4.18) |
| [`research/`](research/) | Research notes: MQL syntax, repository structure, the competitive landscape, the scaling path, and adoption strategy |
| [`crates/`](crates/) | Rust crates: the query language, the in-memory reference evaluator, the storage interface with redb behind it, the graph layer on that, the engine, and the commands; the server and the client crates are placeholders |
| [`editors/`](editors/) | VS Code, JetBrains, Zed, and Neovim plugins (placeholders) |
| [`skills/`](skills/), [`docs/`](docs/), [`examples/`](examples/) | Agent skills, documentation, and reference applications (placeholders) |
| [`bench/`](bench/) | Dataset generators for the reference applications; the benchmarks come later |
| [`packages/`](packages/), [`spec/`](spec/) | TypeScript packages and language-neutral contracts |
| [`tools/`](tools/) | The local Nx plugin for Cargo and the seam-rule check |
| [`rfcs/`](rfcs/) | Design proposals, starting with the repository layout |
| [`brand/`](brand/) | The Commit Lanes logo files |
| [`PRODUCT.md`](PRODUCT.md), [`DESIGN.md`](DESIGN.md) | Product context and the design system for the brand |

## Planned stack

A Rust engine and `manjo` CLI, TypeScript client and schema packages, and an Nx monorepo. See §5 of the plan.

## Building

You need Node.js 26, pnpm 12, and Rust through `rustup` (the version is pinned in `rust-toolchain.toml`). On Windows you also need the Visual Studio C++ build tools.

```sh
pnpm install
pnpm check
```

`pnpm check` runs every project's lint, test, and build targets, then checks the seam rules (`tools/` and `spec/` have no linter yet). `cargo test` works on its own.

## License

Apache License 2.0. See [LICENSE](LICENSE) and [NOTICE](NOTICE).

The license does not grant any right to use the names ManjoDB, Manjo, or MQL, or the logo, as trademarks (Apache-2.0 §6). A trademark policy is planned.

## Community

- [CONTRIBUTING.md](CONTRIBUTING.md): what helps most at the design stage, and how to propose a change.
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md): the Contributor Covenant 2.1.
- [SECURITY.md](SECURITY.md): how to report a vulnerability privately. Please do not open a public issue for one.
