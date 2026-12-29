# RFC-0000: Repository layout and the Nx scaffold

**Date:** 2026-12-13. **Status:** accepted 2026-12-13. **Milestone:** M0 (plan §25.2).
**Builds on:** plan §5.4 and [`research/monorepo-structure.md`](../research/monorepo-structure.md).
**Implementation plan:** [`0000-implementation-plan.md`](0000-implementation-plan.md).

## 1. Intent

Engine work is about to start. It needs a repository where Rust and TypeScript build, test, and lint through one command, where CI runs only what a change affects, and where the seams that might later become separate repositories are enforced before there is code to violate them.

## 2. Goals, non-goals, anti-goals

**Goals**

- `pnpm check` runs every lint, test, and build, on Windows and Linux.
- A forbidden dependency between seams fails CI, for Rust and for TypeScript.
- Adding a crate needs a `Cargo.toml` and nothing else in Nx.
- The M0 exit evidence in plan §25.2 is met: placeholder crates and packages build, and the boundary checks fail on a deliberately forbidden dependency.

**Non-goals**

- Engine code. That starts at M1.
- Content for the folders that are only placeholders (§5.1). The first version of this RFC left them out until they had content; they were added on 2026-12-13 at the owner's request.
- Publishing anything. Every crate is `publish = false` and every package is `private`.
- Nx Cloud.

**Anti-goals** (it works, but it has failed if this happens)

- A Rust task that can only be run through Nx. `cargo test` must keep working on its own.
- A cache hit that replays a stale result.
- A hand-kept list of which crate depends on which.

## 3. Constraints

| Constraint | Value |
| --- | --- |
| Nx | 24.1.1, pinned exactly |
| pnpm | 12.23.0, through `packageManager` |
| Node.js | 26 |
| Rust | 1.100.1 in `rust-toolchain.toml`; edition 2024; resolver 3 |
| TypeScript | 7.0.2 compiles and type-checks; 6.0 stays installed for tools that need the compiler API (§5.7) |
| Platforms | Development on Windows; CI on Linux and Windows |
| License | Apache-2.0 |

## 4. Approaches considered

`research/monorepo-structure.md` planned on the community plugin `@monodon/rust`. Its latest release (3.0.0, 2026-06-01) depends on Nx 22 packages, and Nx is now at 24.

| Approach | Gain | Cost |
| --- | --- | --- |
| **A. Nx 24 with a small local plugin** | Current Nx. Dependencies are read from `cargo metadata` | We own the plugin; no crate generators |
| B. Nx 23 with `@monodon/rust` | Ready-made generators and executors | Starts one major version behind; waits on one principal maintainer |
| C. Nx 24 with hand-written dependencies | Least code | A forgotten entry makes CI silently skip tests |

**Chosen: A** (2026-12-13). The deciding point is that B and C each put CI correctness outside this repository's control. A second reference supports A: a larger Nx repository with much Rust (`smoothbricks/codebase`, read 2026-12-13) runs Nx 24.1.1 with its own plugin. No code from it is used.

## 5. Design

### 5.1 Layout

```text
nx.json  package.json  pnpm-workspace.yaml  tsconfig.base.json  eslint.config.mjs
Cargo.toml  Cargo.lock  rust-toolchain.toml
crates/     manjo-core  manjo-mql  manjo-ref  manjo      seam:engine
            manjo-graph  manjo-engine  manjo-server
            manjo-node (experiment)  xtask  manjo-lsp
            manjo-client (proposal)                      seam:rust-client
packages/   client  schema  embedded (experiment)        seam:typescript
spec/       mql/ protocol/ schema-document/ corpus/
            conformance/ and the registries              seam:spec
editors/    vscode  jetbrains  zed  neovim  tree-sitter-mql  seam:editors
skills/                                                  seam:skills
docs/                                                    seam:docs
examples/   dependency-impact/  data-lineage/            scope:examples
bench/                                                   scope:bench
tools/      nx-cargo/ (plugin), boundaries               seam:tools
```

Every folder beyond the first four crates, `packages/client`, `spec/`, and `tools/` holds a placeholder and a README that says when its content arrives. Nothing is in `skills/`, `docs/`, `examples/`, or `bench/` to build or test, so each is a tagged Nx project with no targets.

Crate dependencies from the start: `manjo-mql` → `manjo-core`; `manjo-ref` → `manjo-core`, `manjo-mql`; `manjo` → `manjo-mql`, `manjo-ref`; `manjo-graph` → `manjo-core`; `manjo-engine` → `manjo-graph`, `manjo-mql`; `manjo-server` and `manjo-node` → `manjo-engine`; `manjo-lsp` → `manjo-core`, `manjo-mql`; `manjo` → `manjo-lsp`.

### 5.2 The Cargo plugin (`tools/nx-cargo`)

- Runs `cargo metadata --no-deps` and makes one Nx project per workspace member, named after the crate.
- Takes each crate's Nx tags from `[package.metadata.nx]` in its `Cargo.toml`. A crate without exactly one `seam:*` tag stops graph construction with an error.
- Turns path dependencies of every kind (normal, dev, build) into graph edges.
- Creates one more project, `cargo-workspace`, whose `lint` runs `cargo fmt` and `cargo clippy` once for all crates. It depends on every crate, so any crate change affects it. It is rooted at `tools/nx-cargo`, because a project that owns no files makes Nx's hasher fail.

This replaces the `project.json` beside each crate that the research note described.

### 5.3 Targets and caching

| Target | Command | Cached |
| --- | --- | --- |
| `<crate>:test` | `cargo test -p <crate>` | yes |
| `<crate>:build` | `cargo build -p <crate>` | **no** |
| `cargo-workspace:lint` | `cargo fmt --check`, then `cargo clippy` with `-D warnings` | yes |

- **Nx caches verdicts; Cargo caches compilation.** `build` is not cached because its binaries live in `target/`, which Nx does not restore. A cache hit would report a build that left no binary.
- **One `target/` for build and test, one `target/clippy` for Clippy.** This replaces the research note's one directory per target.
- **Cache inputs:** the crate's files, its dependencies' files, the root `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.cargo/`, the Clippy and rustfmt configuration files, `RUSTFLAGS`, and the output of `rustc -vV` (which also keeps Linux and Windows results apart). The plugin sets these per project, so a dependency's extra inputs are part of its dependents' keys.
- **Files read from outside a crate** (for example `include_str!` or test fixtures in `spec/`) must be listed in the crate's `[package.metadata.nx] inputs`. Nothing detects an omission, so review has to.

### 5.4 Boundaries

`tools/boundaries.json` is the single list of seam rules, read by two checks:

| Check | Sees |
| --- | --- |
| ESLint `@nx/enforce-module-boundaries` | TypeScript imports, at the line |
| `tools/check-boundaries.mjs` | Every source edge in the Nx graph, Rust included; also that `analyzeSourceFiles` is on |

| Seam | May depend on |
| --- | --- |
| `seam:engine` | engine, spec |
| `seam:typescript` | typescript, spec |
| `seam:rust-client` | rust-client, spec |
| `seam:docs` | docs, typescript, spec |
| `seam:editors` | editors, typescript, spec |
| `seam:skills` | skills, spec |
| `seam:spec` | spec |
| `seam:tools` | tools |
| `scope:examples`, `scope:bench` | anything: they are integration tests of the engine |

An **implicit** dependency (`implicitDependencies`) may cross seams. It declares a dependency on a built artifact, for example the TypeScript conformance tests needing the `manjo` binary.

**`analyzeSourceFiles` must stay on** in `nx.json`. Without it Nx 24 does not read TypeScript imports into the graph, and both `nx affected` and the graph check silently miss them.

### 5.5 CI

One workflow on pushes to `main` and on pull requests: install, `nx affected -t lint test build`, then the boundary check, on `ubuntu-latest` and `windows-latest`. A final `all-green` job is the one check to require in branch protection. A newer commit cancels a pull request's running job, and each job has a time limit. No Nx cache is shared between runs at first; only Cargo's build output is cached.

### 5.6 Tests

Rust uses `cargo test`. TypeScript and the tools use Node's built-in test runner, which runs `.ts` files directly on Node 26, so there is no Jest or Vitest.

### 5.7 Two TypeScript versions

TypeScript 7.0 has no programmatic API, and `typescript-eslint` and `@nx/eslint-plugin` need one. Both versions are installed under aliases, following Microsoft's side-by-side setup:

| `package.json` name | Installs | Gives | Used by |
| --- | --- | --- | --- |
| `typescript-7` | `typescript@7.0.2` | the `tsc` command | type-checking and builds |
| `typescript` | `@typescript/typescript6@6.0.2` | the 6.0 API and `tsc6` | ESLint, `@nx/eslint-plugin`, anything that imports `typescript` |

Microsoft's example names the first alias `@typescript/native`. It is not used here: `typescript-eslint` 8.75 looks for that name and wants 7.1 or newer under it, so 7.0.2 there raises a peer warning.

**Remove the 6.0 alias when** `typescript-eslint` and `@nx/eslint-plugin` accept TypeScript 7. TypeScript 7.1 (release candidate on 2026-12-04) adds a new API, different from the old one, so those tools have to adopt it first.

## 6. Calls made while writing, open to change

- `unsafe_code = "forbid"` for the whole Rust workspace. A future Node-API crate would need an exception.
- No macOS in CI yet. The supported platform list is still open.
- `CODEOWNERS` names `@GeorgeShani` for every seam.

## 7. What was verified, and what was not

A throwaway copy of this scaffold was built and run on Windows 11 on 2026-12-13, including from a fresh clone: all tasks passed, a second run reused cached results, a change to `manjo-core` affected every dependent crate, and planted Rust and TypeScript violations failed.

**Not verified:** anything on Linux, the GitHub Actions workflow, CI run time, and releasing crates.

## 8. Open questions (M0 spikes)

1. **Crate releases:** `nx release` or release-plz.
2. **CI time:** Nx against plain Cargo.

Their results are appended to this document.

### 8.1 Result: crate releases (2026-12-13)

**Choice: release-plz for crates; `nx release` for npm packages.** Nothing was published.

| Tried | Observed |
| --- | --- |
| `nx release version 0.0.1 --projects=manjo-core --dry-run` (Nx 24.1.1) | Stops: the project has no `package.json`. Nx would need a custom `VersionActions` class for Cargo, with six members to implement |
| `release-plz update` (release-plz 0.5.0), `publish = true` on a throwaway branch | Works with no configuration. It found none of the four crates on crates.io, kept each at `0.0.0` as the first release, and wrote a `CHANGELOG.md` per crate. No `Cargo.toml` changed |

**Not tested:** how release-plz raises a version after a first release, how it handles the version the crates inherit from `[workspace.package]`, and publishing. Before the first publish, the internal entries in `[workspace.dependencies]` also need a `version` beside `path`, which Cargo requires.

### 8.2 Result: build time, local (2026-12-13)

Windows 11, Rust projects only, median of three runs. "Plain" is format, Clippy, test, and build run one after another. "Nx" is the same work through `nx run-many`. "Cold" starts after `cargo clean`.

| | Plain Cargo | Nx, cache skipped | Nx, cache on |
| --- | --- | --- | --- |
| Cold | 4.5 s | 7.3 s (6.0 to 9.6) | not measured |
| Warm | 1.4 s | 4.0 s | 2.9 s |

Nx adds roughly 2.5 to 3 seconds here. Even with its cache on, `build` still runs Cargo, by design. These crates are placeholders, so the figures measure tool overhead, not engine build time. **Use `cargo` for the inner loop, and repeat this measurement at M1.**

First CI run (2026-12-13, placeholder code): the Linux job took 31 s, of which the Nx tasks took 4 s; the Windows job took 90 s, of which the Nx tasks took 17 s. Plain Cargo was not timed in CI.

