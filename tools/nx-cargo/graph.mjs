// Pure functions: turn `cargo metadata` output into Nx projects and edges.
import { relative } from 'node:path';

// Nx builds a graph in two passes, nodes then edges. One Cargo run serves both,
// so a broken manifest is reported once. The node pass always reads afresh,
// because the Nx daemon keeps this process alive across edits.
export function cargoReader(read) {
  let last;
  return {
    forNodes(workspaceRoot) {
      last = [];
      last = read(workspaceRoot);
      return last;
    },
    forEdges(workspaceRoot) {
      return last ?? read(workspaceRoot);
    },
  };
}

export function readCrates(metadata) {
  const members = new Set(metadata.workspace_members);
  const packages = metadata.packages.filter((p) => members.has(p.id));
  const names = new Set(packages.map((p) => p.name));

  return packages.map((p) => {
    const dir = relative(metadata.workspace_root, p.manifest_path).replaceAll('\\', '/').replace(/\/Cargo\.toml$/, '');
    const nx = p.metadata?.nx ?? {};
    if (nx.tags?.filter((tag) => tag.startsWith('seam:')).length !== 1) {
      throw new Error(`${dir}/Cargo.toml: [package.metadata.nx] tags needs exactly one "seam:*" tag`);
    }
    const local = p.dependencies.filter((d) => d.path && names.has(d.name) && d.name !== p.name);
    return { name: p.name, dir, tags: nx.tags, inputs: nx.inputs ?? [], deps: [...new Set(local.map((d) => d.name))].sort() };
  });
}

// What every Rust verdict depends on. Set per project, not in nx.json, so that a
// crate's extra inputs travel to its dependents through `^rust`.
function namedInputs(extra = []) {
  const workspaceFiles = ['Cargo.toml', 'Cargo.lock', 'rust-toolchain.toml', '.cargo/**/*', 'clippy.toml', '.clippy.toml', 'rustfmt.toml', '.rustfmt.toml'];
  return {
    rust: [
      '{projectRoot}/**/*',
      ...workspaceFiles.map((file) => `{workspaceRoot}/${file}`),
      { runtime: 'rustc -vV' },
      { env: 'RUSTFLAGS' },
      ...extra,
    ],
  };
}

function cached(command, inputs = ['rust', '^rust']) {
  return { executor: 'nx:run-commands', cache: true, inputs, options: { command, cwd: '{workspaceRoot}' } };
}

export function crateProject(crate) {
  return {
    name: crate.name,
    root: crate.dir,
    tags: crate.tags,
    namedInputs: namedInputs(crate.inputs),
    targets: {
      test: cached(`cargo test --locked -p ${crate.name}`),
      // Not cached: the binaries live in Cargo's target/, which Nx does not restore.
      build: { executor: 'nx:run-commands', cache: false, options: { command: `cargo build --locked -p ${crate.name}`, cwd: '{workspaceRoot}' } },
    },
  };
}

// Format and Clippy run once for the whole workspace, so they get one project of their own.
export const LINT_PROJECT = 'cargo-workspace';

const LINT_ROOT = 'tools/nx-cargo';

export function lintProject(crates) {
  return {
    name: LINT_PROJECT,
    // Must be a folder with files of its own: rooted at crates/, Nx's hasher reports "project not found".
    root: LINT_ROOT,
    tags: ['seam:engine', 'type:workspace'],
    implicitDependencies: crates.map((c) => c.name),
    namedInputs: namedInputs(),
    targets: {
      // This folder's files belong to this project, so their tests must run here.
      test: cached(`node --test "${LINT_ROOT}/*.test.mjs"`, ['{projectRoot}/**/*']),
      lint: {
        executor: 'nx:run-commands',
        cache: true,
        inputs: ['rust', '^rust'],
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
