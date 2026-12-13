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
