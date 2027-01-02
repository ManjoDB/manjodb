import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readCargoLock, UnknownCratePackageError } from './cargo-lock.ts';
import { readPnpmLock } from './pnpm-lock.ts';

test('Cargo.lock: our packages have no source, and versions tell packages apart', () => {
  const list = readCargoLock(`
    [[package]]
    name = "app"
    version = "0.1.0"
    dependencies = ["log", "syn 2.0.0"]

    [[package]]
    name = "log"
    version = "0.4.0"
    source = "registry"

    [[package]]
    name = "syn"
    version = "1.0.0"
    source = "registry"

    [[package]]
    name = "syn"
    version = "2.0.0"
    source = "registry"
  `);

  assert.deepEqual(
    list.packages.map((item) => item.key),
    ['ours:app@0.1.0', 'cargo:log@0.4.0', 'cargo:syn@1.0.0', 'cargo:syn@2.0.0'],
  );
  assert.deepEqual(list.dependencies, [
    { from: 'ours:app@0.1.0', to: 'cargo:log@0.4.0' },
    { from: 'ours:app@0.1.0', to: 'cargo:syn@2.0.0' },
  ]);
});

test('Cargo.lock: a package that is not in the file is an error', () => {
  const text = '[[package]]\nname = "app"\nversion = "0.1.0"\ndependencies = ["gone"]';

  assert.throws(() => readCargoLock(text), UnknownCratePackageError);
});

test('pnpm-lock.yaml: links, other names, and neighbours are understood', () => {
  const list = readPnpmLock(`
lockfileVersion: '9.0'
---
importers:
  .:
    devDependencies:
      typescript: { specifier: 'npm:@scope/ts@6', version: '@scope/ts@6.0.0' }
  packages/app:
    dependencies:
      library: { specifier: 'workspace:*', version: 'link:../library' }
      eslint: { specifier: '^10', version: '10.0.0(peer@1.0.0)' }
  packages/library: {}
snapshots:
  '@scope/ts@6.0.0': {}
  'eslint@10.0.0(peer@1.0.0)':
    dependencies:
      peer: 1.0.0
  peer@1.0.0: {}
`);

  assert.deepEqual(list.dependencies, [
    { from: 'ours:this repository@here', to: 'npm:@scope/ts@6.0.0' },
    { from: 'ours:packages/app@here', to: 'ours:packages/library@here' },
    { from: 'ours:packages/app@here', to: 'npm:eslint@10.0.0' },
    { from: 'npm:eslint@10.0.0', to: 'npm:peer@1.0.0' },
  ]);
});
