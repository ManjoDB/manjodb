import assert from 'node:assert/strict';
import { join, resolve } from 'node:path';
import { test } from 'node:test';
import { cargoReader, crateEdges, crateProject, lintProject, readCrates } from './graph.mjs';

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

test('lint depends on every crate, build is uncached', () => {
  const extra = '{workspaceRoot}/spec/corpus/**/*';
  const crates = readCrates(metadata({ name: 'a', metadata: { nx: { tags: ['seam:engine'], inputs: [extra] } } }));
  assert.deepEqual(lintProject(crates).implicitDependencies, ['a']);
  assert.equal(crateProject(crates[0]).targets.build.cache, false);
});

test("a crate's extra inputs are part of its `rust` inputs, so `^rust` carries them to dependents", () => {
  const extra = '{workspaceRoot}/spec/corpus/**/*';
  const [crate] = readCrates(metadata({ name: 'a', metadata: { nx: { tags: ['seam:engine'], inputs: [extra] } } }));
  const project = crateProject(crate);
  assert.ok(project.namedInputs.rust.includes(extra));
  assert.deepEqual(project.targets.test.inputs, ['rust', '^rust']);
});

test('tool configuration and RUSTFLAGS are cache inputs of every Rust project', () => {
  const crates = readCrates(metadata({ name: 'a' }));
  for (const { namedInputs } of [crateProject(crates[0]), lintProject(crates)]) {
    for (const file of ['.cargo/**/*', 'clippy.toml', '.clippy.toml', 'rustfmt.toml', '.rustfmt.toml']) {
      assert.ok(namedInputs.rust.includes(`{workspaceRoot}/${file}`), file);
    }
    assert.ok(namedInputs.rust.some((input) => input.env === 'RUSTFLAGS'));
  }
});

test("the plugin's own tests are a target of the project that owns its files", () => {
  const { root, targets } = lintProject(readCrates(metadata({ name: 'a' })));
  assert.equal(targets.test.options.command, `node --test "${root}/*.test.mjs"`);
  assert.deepEqual(targets.test.inputs, ['{projectRoot}/**/*']);
});

test('refuses a crate with two seam tags', () => {
  const two = { nx: { tags: ['seam:engine', 'seam:spec'] } };
  assert.throws(() => readCrates(metadata({ name: 'a', metadata: two })), /exactly one "seam:\*" tag/);
});

test('nodes and edges of one graph share one Cargo run, and the next graph reads again', () => {
  let runs = 0;
  const reader = cargoReader(() => ++runs);
  assert.equal(reader.forNodes('/repo'), 1);
  assert.equal(reader.forEdges('/repo'), 1);
  assert.equal(reader.forNodes('/repo'), 2);
  assert.equal(reader.forEdges('/repo'), 2);
});

test('a Cargo failure is reported once: the edge pass adds nothing', () => {
  let runs = 0;
  const reader = cargoReader(() => {
    runs += 1;
    throw new Error('broken manifest');
  });
  assert.throws(() => reader.forNodes('/repo'), /broken manifest/);
  assert.deepEqual(reader.forEdges('/repo'), []);
  assert.equal(runs, 1);
});
