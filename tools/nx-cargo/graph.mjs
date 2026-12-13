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
