// Local Nx plugin: every Cargo workspace member becomes an Nx project.
import { execFileSync } from 'node:child_process';
import { DependencyType } from '@nx/devkit';
import { cargoReader, crateEdges, crateProject, lintProject, readCrates } from './graph.mjs';

function crates(workspaceRoot) {
  const json = execFileSync('cargo', ['metadata', '--format-version', '1', '--no-deps'], {
    cwd: workspaceRoot,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    windowsHide: true, // Nx workers have no console; without this each call opens a window
    stdio: ['ignore', 'pipe', 'pipe'], // Cargo's error travels in the thrown message only
  });
  return readCrates(JSON.parse(json));
}

const cargo = cargoReader(crates);

export const createNodesV2 = [
  'Cargo.toml',
  (_files, _options, context) => {
    const all = cargo.forNodes(context.workspaceRoot);
    const projects = {};
    for (const crate of all) projects[crate.dir] = crateProject(crate);
    projects['tools/nx-cargo'] = lintProject(all);
    return [['Cargo.toml', { projects }]];
  },
];

export const createDependencies = (_options, context) =>
  crateEdges(cargo.forEdges(context.workspaceRoot)).map((edge) => ({ ...edge, type: DependencyType.static }));
