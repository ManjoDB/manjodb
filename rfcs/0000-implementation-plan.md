# Nx + Rust Scaffold Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** An Nx monorepo in which four placeholder Rust crates, one TypeScript package, and `spec/` lint, test, and build, with seam rules enforced in CI.

**Architecture:** Cargo is the source of truth. A small local Nx plugin turns `cargo metadata` into Nx projects and edges. One JSON list of seam rules feeds both ESLint and a project-graph check.

**Tech Stack:** Nx 24.1.1, pnpm 12.23.0, Node 26, Rust 1.100.1, TypeScript 7.0.2 (with the 6.0 API for tools), ESLint 10, GitHub Actions.

**Spec:** [`rfcs/0000-repository-layout.md`](0000-repository-layout.md). Read it first.

## Global Constraints

- Exact versions: `nx`, `@nx/devkit`, `@nx/eslint-plugin` `24.1.1`; `typescript-7` = `npm:typescript@7.0.2` (the `tsc` command) and `typescript` = `npm:@typescript/typescript6@6.0.2` (the API the lint tools import; see RFC-0000 §5.7); `eslint` `10.17.0`; `typescript-eslint` `8.75.0`; `@types/node` `26.6.12`; `packageManager` `pnpm@12.23.0`; Rust `1.100.1`.
- Every crate: edition 2024, `license = "Apache-2.0"`, `publish = false`. Every package: `private: true`.
- `cargo test` must work without Nx.
- `<crate>:build` is never cached.
- Files are LF. Commits are conventional with the seam as scope. **Do not push unless the owner asks.**
- Run commands from the repository root. They work in PowerShell and in Git Bash.

## Review Focus

1. A new crate without a `seam:*` tag: graph construction stops and names the file (Task 2 test).
2. A crate whose folder differs from its package name, and Windows path separators: the project is named after the package, the path uses `/` (Task 2 test).
3. A broken `Cargo.toml`: Nx shows Cargo's own parse error, not an empty graph (Task 2, Step 7).
4. A CI checkout without history: `nx affected` picks the wrong base, so CI fetches full history (Task 5).
5. A TypeScript import of another seam with `analyzeSourceFiles` off: the graph check passes wrongly (Task 4, Step 6).

## File Structure

| File | Responsibility | Task |
| --- | --- | --- |
| `Cargo.toml`, `rust-toolchain.toml`, `crates/*` | Rust workspace and placeholders | 1 |
| `.gitattributes`, `.gitignore` | LF endings; ignore `target/`, `dist/`, `.nx/` | 1 |
| `package.json`, `pnpm-workspace.yaml`, `nx.json` | JavaScript workspace and Nx settings | 2 |
| `tools/nx-cargo/graph.mjs` | Pure: Cargo metadata → projects and edges | 2 |
| `tools/nx-cargo/plugin.mjs` | Shell: runs Cargo, hands the result to Nx | 2 |
| `tools/boundaries.json` | The seam rules, once | 3 |
| `tools/boundaries.mjs`, `tools/check-boundaries.mjs` | Graph rule check: pure core, then runner | 3 |
| `packages/client/*`, `spec/*`, `eslint.config.mjs`, `tsconfig.base.json` | TypeScript and spec seams | 4 |
| `.github/workflows/ci.yml`, `.github/CODEOWNERS` | CI and owners | 5 |

---

### Task 1: Cargo workspace

**Files:** Create `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `.gitattributes`, `crates/{manjo-core,manjo-mql,manjo-ref,manjo}/`; modify `.gitignore`.

**Interfaces — Produces:** packages `manjo-core`, `manjo-mql`, `manjo-ref` (each `pub const NAME: &str`), and `manjo` (a binary printing `manjo <version>`); `[package.metadata.nx] tags` in every crate.

- [ ] **Step 1: Write the root files**

`Cargo.toml`:

```toml
[workspace]
resolver = "3"
members = ["crates/*"]

[workspace.package]
version = "0.0.0"
edition = "2024"
license = "Apache-2.0"
repository = "https://github.com/ManjoDB/manjodb"
publish = false

[workspace.dependencies]
manjo-core = { path = "crates/manjo-core" }
manjo-mql = { path = "crates/manjo-mql" }
manjo-ref = { path = "crates/manjo-ref" }

[workspace.lints.rust]
unsafe_code = "forbid"
```

`rust-toolchain.toml`:

```toml
[toolchain]
channel = "1.100.1"
components = ["clippy", "rustfmt"]
profile = "minimal"
```

`.gitattributes`: one line, `* text=auto eol=lf`, then `*.png binary`.

Append to `.gitignore`: `target/`, `dist/`, `.nx/` (`node_modules/` is already there).

- [ ] **Step 2: Write each crate's manifest**

Each `crates/<name>/Cargo.toml` inherits `version`, `edition`, `license`, `repository`, `publish` with `.workspace = true`, sets `[lints] workspace = true`, and adds:

| Crate | `[dependencies]` (all `.workspace = true`) | `[package.metadata.nx] tags` |
| --- | --- | --- |
| `manjo-core` | none | `["seam:engine", "type:crate"]` |
| `manjo-mql` | `manjo-core` | `["seam:engine", "type:crate"]` |
| `manjo-ref` | `manjo-core`, `manjo-mql` | `["seam:engine", "type:crate"]` |
| `manjo` | `manjo-mql`, `manjo-ref` | `["seam:engine", "type:app"]` |

- [ ] **Step 3: Write the failing tests**

In each library's `src/lib.rs`:

```rust
#[cfg(test)]
mod tests {
    #[test]
    fn crate_has_its_name() {
        assert_eq!(super::NAME, env!("CARGO_PKG_NAME"));
    }
}
```

In `crates/manjo/src/main.rs`, with an empty `fn main() {}`:

```rust
#[cfg(test)]
mod tests {
    #[test]
    fn version_line_names_the_binary() {
        assert!(super::version_line().starts_with("manjo "));
    }
}
```

- [ ] **Step 4: Run them.** `cargo test` — expected: compile errors, `NAME` and `version_line` not found.
- [ ] **Step 5: Implement.** `pub const NAME: &str` in each library, with a `//!` crate comment; `fn version_line() -> String` returning `manjo <CARGO_PKG_VERSION>`, printed by `main`.
- [ ] **Step 6: Verify.** `cargo test --locked` (4 tests pass), `cargo fmt --all --check` (no output), `cargo clippy --locked --workspace --all-targets -- -D warnings` (no warnings).
- [ ] **Step 7: Commit** `.gitattributes .gitignore Cargo.toml Cargo.lock rust-toolchain.toml crates` — `build(engine): add the Cargo workspace with placeholder crates`

---

### Task 2: Nx and the Cargo plugin

**Files:** Create `package.json`, `pnpm-workspace.yaml`, `pnpm-lock.yaml`, `nx.json`, `tools/nx-cargo/{graph.mjs,graph.test.mjs,plugin.mjs}`.

**Interfaces**
- Consumes: the crates and tags from Task 1.
- Produces: `readCrates(metadata) -> {name, dir, tags, inputs, deps}[]`, `crateProject(crate)`, `lintProject(crates)`, `crateEdges(crates) -> {source, target, sourceFile}[]`; Nx projects `manjo-core`, `manjo-mql`, `manjo-ref`, `manjo`, `cargo-workspace`.

- [ ] **Step 1: Write the workspace files**

`package.json`:

```json
{
  "name": "manjodb-workspace",
  "private": true,
  "type": "module",
  "license": "Apache-2.0",
  "packageManager": "pnpm@12.23.0",
  "engines": { "node": ">=26" },
  "scripts": {
    "boundaries": "node tools/check-boundaries.mjs",
    "check": "nx run-many -t lint test build && node tools/check-boundaries.mjs"
  },
  "devDependencies": {
    "@nx/devkit": "24.1.1",
    "@nx/eslint-plugin": "24.1.1",
    "@types/node": "26.6.12",
    "eslint": "10.17.0",
    "nx": "24.1.1",
    "typescript": "npm:@typescript/typescript6@6.0.2",
    "typescript-7": "npm:typescript@7.0.2",
    "typescript-eslint": "8.75.0"
  }
}
```

`pnpm-workspace.yaml` — without `allowBuilds`, pnpm 12 fails the install on Nx's install script:

```yaml
packages:
  - packages/*
allowBuilds:
  nx: true
```

`nx.json`:

```json
{
  "$schema": "./node_modules/nx/schemas/nx-schema.json",
  "plugins": ["./tools/nx-cargo/plugin.mjs"],
  "defaultBase": "main",
  "namedInputs": {
    "rust": [
      "{projectRoot}/**/*",
      "{workspaceRoot}/Cargo.toml",
      "{workspaceRoot}/Cargo.lock",
      "{workspaceRoot}/rust-toolchain.toml",
      { "runtime": "rustc -vV" }
    ]
  }
}
```

Run `pnpm install`, then `pnpm exec nx --version` (expected `v24.1.1`), `pnpm exec tsc --version` (expected `Version 7.0.2`), and `pnpm peers check` (expected no issues).

- [ ] **Step 2: Write the failing tests** in `tools/nx-cargo/graph.test.mjs`

```js
import assert from 'node:assert/strict';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { crateEdges, crateProject, lintProject, readCrates } from './graph.mjs';

const root = resolve('/repo');
const engine = { nx: { tags: ['seam:engine'] } };

function metadata(...crates) {
  return {
    workspace_root: root,
    workspace_members: crates.map((c) => c.name),
    packages: crates.map((c) => ({
      id: c.name,
      name: c.name,
      manifest_path: join(root, 'crates', c.folder ?? c.name, 'Cargo.toml'),
      metadata: c.metadata ?? engine,
      dependencies: c.dependencies ?? [],
    })),
  };
}

const local = (name, kind = null) => ({ name, kind, path: join(root, 'crates', name) });

test('names a project after the package and uses forward slashes', () => {
  const [crate] = readCrates(metadata({ name: 'a', folder: 'other' }));
  assert.deepEqual(crate, { name: 'a', dir: 'crates/other', tags: ['seam:engine'], inputs: [], deps: [] });
});

test('keeps path dependencies of every kind, once, and ignores registry ones', () => {
  const dependencies = [local('a'), local('a', 'dev'), { name: 'serde', kind: null }];
  const crates = readCrates(metadata({ name: 'a' }, { name: 'b', dependencies }));
  assert.deepEqual(crates[1].deps, ['a']);
});

test('refuses a crate without a seam tag', () => {
  // `{}`, not `null`: the helper's `??` would replace null with a valid tag.
  assert.throws(() => readCrates(metadata({ name: 'a', metadata: {} })), /crates\/a\/Cargo\.toml.*seam:/);
});

test('edges come from crate dependencies', () => {
  const crates = readCrates(metadata({ name: 'a' }, { name: 'b', dependencies: [local('a')] }));
  assert.deepEqual(crateEdges(crates), [{ source: 'b', target: 'a', sourceFile: 'crates/b/Cargo.toml' }]);
});

test('lint depends on every crate, extra inputs pass through, build is uncached', () => {
  const extra = '{workspaceRoot}/spec/corpus/**/*';
  const crates = readCrates(metadata({ name: 'a', metadata: { nx: { tags: ['seam:engine'], inputs: [extra] } } }));
  assert.deepEqual(lintProject(crates).implicitDependencies, ['a']);
  assert.ok(crateProject(crates[0]).targets.test.inputs.includes(extra));
  assert.equal(crateProject(crates[0]).targets.build.cache, false);
});
```

- [ ] **Step 3: Run them.** `node --test "tools/**/*.test.mjs"` — expected: FAIL, `graph.mjs` not found.

- [ ] **Step 4: Write `tools/nx-cargo/graph.mjs`**

```js
// Pure functions: turn `cargo metadata` output into Nx projects and edges.
import { relative } from 'node:path';

export function readCrates(metadata) {
  const members = new Set(metadata.workspace_members);
  const packages = metadata.packages.filter((p) => members.has(p.id));
  const names = new Set(packages.map((p) => p.name));

  return packages.map((p) => {
    const dir = relative(metadata.workspace_root, p.manifest_path).replaceAll('\\', '/').replace(/\/Cargo\.toml$/, '');
    const nx = p.metadata?.nx ?? {};
    if (!nx.tags?.some((tag) => tag.startsWith('seam:'))) {
      throw new Error(`${dir}/Cargo.toml: add [package.metadata.nx] tags with one "seam:*" tag`);
    }
    const local = p.dependencies.filter((d) => d.path && names.has(d.name) && d.name !== p.name);
    return { name: p.name, dir, tags: nx.tags, inputs: nx.inputs ?? [], deps: [...new Set(local.map((d) => d.name))].sort() };
  });
}

function cached(command, inputs) {
  return { executor: 'nx:run-commands', cache: true, inputs: ['rust', '^rust', ...inputs], options: { command, cwd: '{workspaceRoot}' } };
}

export function crateProject(crate) {
  return {
    name: crate.name,
    root: crate.dir,
    tags: crate.tags,
    targets: {
      test: cached(`cargo test --locked -p ${crate.name}`, crate.inputs),
      // Not cached: the binaries live in Cargo's target/, which Nx does not restore.
      build: { executor: 'nx:run-commands', cache: false, options: { command: `cargo build --locked -p ${crate.name}`, cwd: '{workspaceRoot}' } },
    },
  };
}

// Format and Clippy run once for the whole workspace, so they get one project of their own.
export const LINT_PROJECT = 'cargo-workspace';

export function lintProject(crates) {
  return {
    name: LINT_PROJECT,
    // Must be a folder with files of its own: rooted at crates/, Nx's hasher reports "project not found".
    root: 'tools/nx-cargo',
    tags: ['seam:engine', 'type:workspace'],
    implicitDependencies: crates.map((c) => c.name),
    targets: {
      lint: {
        executor: 'nx:run-commands',
        cache: true,
        inputs: ['rust', '^rust', ...crates.flatMap((c) => c.inputs)],
        options: {
          commands: [
            'cargo fmt --all --check',
            'cargo clippy --locked --workspace --all-targets --target-dir target/clippy -- -D warnings',
          ],
          cwd: '{workspaceRoot}',
          parallel: false,
        },
      },
    },
  };
}

export function crateEdges(crates) {
  return crates.flatMap((crate) =>
    crate.deps.map((dep) => ({ source: crate.name, target: dep, sourceFile: `${crate.dir}/Cargo.toml` })),
  );
}
```

- [ ] **Step 5: Write `tools/nx-cargo/plugin.mjs`**

```js
// Local Nx plugin: every Cargo workspace member becomes an Nx project.
import { execFileSync } from 'node:child_process';
import { DependencyType } from '@nx/devkit';
import { crateEdges, crateProject, lintProject, readCrates } from './graph.mjs';

function crates(workspaceRoot) {
  const json = execFileSync('cargo', ['metadata', '--format-version', '1', '--no-deps'], {
    cwd: workspaceRoot,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
  });
  return readCrates(JSON.parse(json));
}

export const createNodesV2 = [
  'Cargo.toml',
  (_files, _options, context) => {
    const all = crates(context.workspaceRoot);
    const projects = {};
    for (const crate of all) projects[crate.dir] = crateProject(crate);
    projects['tools/nx-cargo'] = lintProject(all);
    return [['Cargo.toml', { projects }]];
  },
];

export const createDependencies = (_options, context) =>
  crateEdges(crates(context.workspaceRoot)).map((edge) => ({ ...edge, type: DependencyType.static }));
```

- [ ] **Step 6: Verify**

| Command | Expected |
| --- | --- |
| `node --test "tools/**/*.test.mjs"` | 5 pass |
| `pnpm exec nx show projects` | the four crates and `cargo-workspace` |
| `pnpm exec nx run-many -t lint test build` | 9 tasks succeed |
| the same again | 9 succeed, 5 cached |

Then add a comment line to `crates/manjo-core/src/lib.rs` and run `pnpm exec nx show projects --affected --base=HEAD` — expected all five projects. Revert the line and add it to `crates/manjo/src/main.rs` — expected only `manjo` and `cargo-workspace`. Revert.

(Do this after Step 8's commit if `HEAD` has no Nx files yet.)

- [ ] **Step 7: Check the failure message.** Add a line `[[` to `crates/manjo-core/Cargo.toml`, run `pnpm exec nx show projects`. Expected: failure that quotes Cargo's parse error for that file. Revert.
- [ ] **Step 8: Commit** `package.json pnpm-workspace.yaml pnpm-lock.yaml nx.json tools` — `build(tools): add Nx with a local Cargo plugin`

---

### Task 3: Seam rules for the project graph

**Files:** Create `tools/{boundaries.json,boundaries.mjs,boundaries.test.mjs,check-boundaries.mjs,project.json}`.

**Interfaces**
- Consumes: project tags and graph edges from Task 2.
- Produces: `findViolations(graph, constraints) -> string[]`; `tools/boundaries.json`, an array of `{sourceTag, onlyDependOnLibsWithTags}`; Nx project `tools`.

- [ ] **Step 1: Write `tools/boundaries.json`**

```json
[
  { "sourceTag": "seam:engine", "onlyDependOnLibsWithTags": ["seam:engine", "seam:spec"] },
  { "sourceTag": "seam:typescript", "onlyDependOnLibsWithTags": ["seam:typescript", "seam:spec"] },
  { "sourceTag": "seam:spec", "onlyDependOnLibsWithTags": ["seam:spec"] },
  { "sourceTag": "seam:tools", "onlyDependOnLibsWithTags": ["seam:tools"] }
]
```

- [ ] **Step 2: Write the failing tests** in `tools/boundaries.test.mjs`

```js
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { findViolations } from './boundaries.mjs';

const rules = [{ sourceTag: 'seam:engine', onlyDependOnLibsWithTags: ['seam:engine'] }];
const node = (seam) => ({ data: { tags: [seam] } });
const graph = (type, seam = 'seam:typescript') => ({
  nodes: { a: node('seam:engine'), b: node(seam) },
  dependencies: { a: [{ target: 'b', type }] },
});

test('a source edge into another seam is refused', () => {
  assert.deepEqual(findViolations(graph('static'), rules), ['a (seam:engine) must not depend on b']);
});

test('an implicit (artifact) edge may cross seams', () => {
  assert.deepEqual(findViolations(graph('implicit'), rules), []);
});

test('an edge inside a seam is allowed', () => {
  assert.deepEqual(findViolations(graph('static', 'seam:engine'), rules), []);
});

test('a project that matches no rule is refused', () => {
  const orphan = { nodes: { a: node('seam:new') }, dependencies: { a: [] } };
  assert.deepEqual(findViolations(orphan, rules), ['a: no seam rule for its tags [seam:new]']);
});
```

- [ ] **Step 3: Run them.** `node --test "tools/**/*.test.mjs"` — expected: FAIL, `boundaries.mjs` not found.
- [ ] **Step 4: Implement `findViolations` in `tools/boundaries.mjs`.** `graph` is Nx's `{nodes, dependencies}`. Skip sources and targets that are not in `nodes` (npm packages) and edges of type `implicit`. Messages exactly as in the tests.
- [ ] **Step 5: Write `tools/check-boundaries.mjs`.** Run Nx through `createRequire(import.meta.url).resolve('nx/bin/nx.js')` with `process.execPath` (no shell, so it works on Windows): `graph --file=<temp dir>/graph.json`. Read `.graph`, apply the rules, print each violation as `boundary: <message>`, exit 1 if any, otherwise print `boundaries: <n> projects ok`. Delete the temp dir.
- [ ] **Step 6: Write `tools/project.json`**

```json
{
  "name": "tools",
  "tags": ["seam:tools"],
  "targets": {
    "test": {
      "executor": "nx:run-commands",
      "cache": true,
      "inputs": ["{projectRoot}/**/*"],
      "options": { "command": "node --test \"tools/**/*.test.mjs\"", "cwd": "{workspaceRoot}" }
    }
  }
}
```

- [ ] **Step 7: Verify.** `pnpm exec nx run tools:test` — 9 tests pass. `pnpm boundaries` — `boundaries: 6 projects ok`.
- [ ] **Step 8: Prove it fails on Rust.** Temporarily change `manjo-core`'s tag to `seam:typescript`; `pnpm boundaries` — expected exit 1, naming `manjo-mql` and `manjo-ref`. Revert and rerun: ok.
- [ ] **Step 9: Commit** `tools` — `build(tools): check seam rules on the project graph`

---

### Task 4: The TypeScript and spec seams

**Files:** Create `packages/client/{package.json,tsconfig.lib.json,src/index.ts,src/index.test.ts}`, `spec/{VERSION,validate.mjs,project.json}`, `tsconfig.base.json`, `eslint.config.mjs`; modify `nx.json`, `pnpm-lock.yaml`.

**Interfaces**
- Consumes: `tools/boundaries.json`.
- Produces: Nx projects `@manjodb/client` (`lint`, `test`, `build`) and `spec` (`test`).

- [ ] **Step 1: Write the configuration**

`tsconfig.base.json`:

```json
{
  "compilerOptions": {
    "target": "es2024",
    "module": "nodenext",
    "moduleResolution": "nodenext",
    "strict": true,
    "declaration": true,
    "allowImportingTsExtensions": true,
    "rewriteRelativeImportExtensions": true,
    "erasableSyntaxOnly": true,
    "verbatimModuleSyntax": true,
    "skipLibCheck": true,
    "types": ["node"]
  }
}
```

`eslint.config.mjs`:

```js
import nx from '@nx/eslint-plugin';
import { readFileSync } from 'node:fs';
import tseslint from 'typescript-eslint';

// One list of seam rules, shared with tools/check-boundaries.mjs.
const depConstraints = JSON.parse(readFileSync(new URL('./tools/boundaries.json', import.meta.url), 'utf8'));

export default tseslint.config(
  { ignores: ['**/dist/**', '**/node_modules/**', 'target/**'] },
  ...tseslint.configs.recommended,
  {
    files: ['**/*.ts'],
    plugins: { '@nx': nx },
    rules: { '@nx/enforce-module-boundaries': ['error', { depConstraints }] },
  },
);
```

Add to `nx.json`. **Without this, Nx 24 ignores TypeScript imports in `affected` and in the graph check:**

```json
"pluginsConfig": { "@nx/js": { "analyzeSourceFiles": true } }
```

`packages/client/package.json`:

```json
{
  "name": "@manjodb/client",
  "version": "0.0.0",
  "private": true,
  "type": "module",
  "license": "Apache-2.0",
  "exports": { ".": "./src/index.ts" },
  "scripts": {
    "lint": "eslint src",
    "test": "node --test \"src/**/*.test.ts\"",
    "build": "tsc -p tsconfig.lib.json"
  },
  "nx": {
    "tags": ["seam:typescript", "type:lib"],
    "targets": {
      "lint": { "cache": true, "inputs": ["default", "{workspaceRoot}/eslint.config.mjs", "{workspaceRoot}/tools/boundaries.json"] },
      "test": { "cache": true, "inputs": ["default"] },
      "build": { "cache": true, "inputs": ["default", "{workspaceRoot}/tsconfig.base.json"], "outputs": ["{projectRoot}/dist"] }
    }
  }
}
```

`packages/client/tsconfig.lib.json`: extends `../../tsconfig.base.json`, `rootDir` `src`, `outDir` `dist`, `include` `["src"]`.

- [ ] **Step 2: Write the failing test** `packages/client/src/index.test.ts`

```ts
import assert from 'node:assert/strict';
import { test } from 'node:test';
import { name } from './index.ts';

test('the package names itself', () => {
  assert.equal(name, '@manjodb/client');
});
```

Run `pnpm install`, then `pnpm exec nx run @manjodb/client:test` — expected: FAIL, `index.ts` not found.

- [ ] **Step 3: Implement** `export const name = '@manjodb/client';` in `src/index.ts`, with a comment that the package is a placeholder until M5.
- [ ] **Step 4: Add `spec/`.** `VERSION` holds `0.0.0`. `validate.mjs` reads the file beside it, exits 1 with `spec/VERSION is not a MAJOR.MINOR.PATCH version: <value>` unless it matches `^\d+\.\d+\.\d+$`, else prints `spec <version>`. `project.json`: name `spec`, tag `seam:spec`, a cached `test` target running `node spec/validate.mjs` from the workspace root with inputs `{projectRoot}/**/*`.

Verify the refusal: put `x` in `VERSION`, run `pnpm exec nx run spec:test` (fails with that message), restore.

- [ ] **Step 5: Verify everything.** `pnpm check` — 14 tasks succeed, `boundaries: 8 projects ok`.
- [ ] **Step 6: Prove it fails on TypeScript.** Create a temporary `packages/probe` (`package.json` named `@manjodb/probe`, private, tag `seam:engine`, exporting `./src/index.ts`, which exports `probe = 1`) and append `import { probe } from '../../probe/src/index.ts';` plus `export const p = probe;` to the client's `index.ts`. Run `pnpm install`, then:
  - `pnpm exec nx run @manjodb/client:lint` — fails with `@nx/enforce-module-boundaries`.
  - `pnpm boundaries` — fails with `@manjodb/client (seam:typescript) must not depend on @manjodb/probe`.

Delete the probe, restore `index.ts`, run `pnpm install`, rerun `pnpm check`.

- [ ] **Step 7: Commit** `packages spec tsconfig.base.json eslint.config.mjs nx.json pnpm-lock.yaml` — `build(client): add the TypeScript and spec seams`

---

### Task 5: CI and owners

**Files:** Create `.github/workflows/ci.yml`, `.github/CODEOWNERS`.

**Interfaces — Produces:** a check named `all-green`.

- [ ] **Step 1: Write `.github/workflows/ci.yml`**

```yaml
name: ci
on:
  push:
    branches: [main]
  pull_request:
permissions:
  contents: read
  actions: read
jobs:
  check:
    strategy:
      fail-fast: false
      matrix:
        os: [ubuntu-latest, windows-latest]
    runs-on: ${{ matrix.os }}
    steps:
      - uses: actions/checkout@v7
        with:
          fetch-depth: 0
      - uses: pnpm/action-setup@v6
      - uses: actions/setup-node@v7
        with:
          node-version: 26
          cache: pnpm
      - run: rustup toolchain install
      - uses: Swatinem/rust-cache@v2
      - run: pnpm install --frozen-lockfile
      - uses: nrwl/nx-set-shas@v5
      - run: pnpm exec nx affected -t lint test build
      - run: pnpm boundaries
  all-green:
    if: always()
    needs: [check]
    runs-on: ubuntu-latest
    steps:
      - run: test "${{ needs.check.result }}" = "success"
```

- [ ] **Step 2: Write `.github/CODEOWNERS`.** `@GeorgeShani` as the default owner, then one line each for `/crates/`, `/packages/`, `/spec/`, `/tools/`, `/rfcs/`.
- [ ] **Step 3: Commit** `.github` — `ci: run affected tasks and seam checks on Linux and Windows`
- [ ] **Step 4: Ask the owner to push a branch and open a pull request.** This workflow has never run.
- [ ] **Step 5: Verify on GitHub.** Both matrix jobs and `all-green` succeed. Fix failures in this task before going on.
- [ ] **Step 6: Tell the owner** that requiring `all-green` in branch protection is a repository setting for them to change.

---

### Task 6: Bring the documents up to date

**Files:** Modify `README.md`, `CONTRIBUTING.md`, `ManjoDB-Grand-Plan.md`, `research/monorepo-structure.md`.

- [ ] **Step 1:** `README.md`: the status says a build scaffold exists and no database is implemented. Add requirements (Node 26, pnpm 12, Rust through `rustup`, and on Windows the Visual Studio C++ build tools) and the two commands `pnpm install` and `pnpm check`. Add `crates/`, `packages/`, `spec/`, `tools/`, `rfcs/` to the table.
- [ ] **Step 2:** `CONTRIBUTING.md`: replace "There is no code or build system yet" with how to build, test, and check, and how to add a crate (folder, seam tag, `cargo check` to update `Cargo.lock`).
- [ ] **Step 3:** Plan: replace the `@monodon/rust` statements (revision notes, §5.4) with the local plugin, cite RFC-0000, and bump the revision number with a one-line change note.
- [ ] **Step 4:** Research note: add a dated superseded note above §3.3 that points to RFC-0000 for plugin, cache, and `target/` decisions. Keep the rest as the record.
- [ ] **Step 5: Verify.** `git grep -n monodon` — every hit is either history or marked superseded.
- [ ] **Step 6: Commit** `docs: describe the scaffold and record the plugin decision`

---

### Task 7: Spike — releasing a crate (at most one day)

Question from RFC-0000 §8: `nx release` or release-plz. **Nothing is published.** Work on a throwaway branch.

- [ ] **Step 1:** Add a minimal `release` section to `nx.json` for `manjo-core` and run `pnpm exec nx release version 0.0.1 --projects=manjo-core --dry-run`. Record whether Nx updates `Cargo.toml`, or what it would take (check the Nx docs for custom version actions).
- [ ] **Step 2:** `cargo install --locked release-plz`, set `publish = true` on the branch only, run `release-plz update`. Record the files it changes, and how it treats a crate that was never published. Never run `release-plz release` or `cargo publish`.
- [ ] **Step 3:** Delete the branch. Append the result and the choice to RFC-0000 §8. Commit `docs: record the crate release spike`.

### Task 8: Spike — CI time (at most one day)

- [ ] **Step 1:** Locally, after `cargo clean`, time plain Cargo (`cargo clippy` as in the lint target, `cargo test`, `cargo build`) with PowerShell `Measure-Command`; then after `cargo clean` again time `pnpm exec nx run-many -t lint test build --skip-nx-cache`. Repeat both warm.
- [ ] **Step 2:** Record the job durations of the Task 5 runs on both operating systems.
- [ ] **Step 3:** Append a table to RFC-0000 §8. State that placeholder crates measure mostly tool overhead, and that the question is repeated at M1. Commit `docs: record the CI timing spike`.
