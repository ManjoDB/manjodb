// What the application needs from a database, with the real packages of this project.
// PostgreSQL is tested too if POSTGRES_URL says where it is.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { ManjoServer } from './manjo-server.ts';
import { ManjoStore } from './manjo-store.ts';
import type { Package, PackageList } from './package-list.ts';
import type { PackageStore } from './package-store.ts';
import { openPostgres } from './postgres-database.ts';
import { PostgresStore } from './postgres-store.ts';
import { readProjectPackages } from './project-packages.ts';
import { settings } from './settings.ts';

const WITHOUT_CHANGES = {
  addedPackages: 0,
  removedPackages: 0,
  addedDependencies: 0,
  removedDependencies: 0,
};

const projectPackages = await readProjectPackages();

const folder = mkdtempSync(join(tmpdir(), 'manjo-package-impact-'));
const manjoServer = await ManjoServer.start(join(folder, 'database'));
testStore('ManjoDB', new ManjoStore(manjoServer.client));

after(() => {
  manjoServer.stop();
  rmSync(folder, { recursive: true, force: true, maxRetries: 20, retryDelay: 50 });
});

if (settings.POSTGRES_URL) {
  const pool = await openPostgres(settings.POSTGRES_URL);
  testStore('PostgreSQL', new PostgresStore(pool));
  after(() => pool.end());
}

/** Finds everything that depends on a package, without a database. */
function findAffectedKeys(list: PackageList, startKey: string): string[] {
  const affected = new Set([startKey]);
  for (const key of affected) {
    for (const dependency of list.dependencies.filter((candidate) => candidate.to === key)) {
      affected.add(dependency.from);
    }
  }

  affected.delete(startKey);
  return [...affected];
}

/** Checks that each package of a chain really needs the one before it. */
function checkChain(chain: Package[]): void {
  for (const [index, item] of chain.slice(1).entries()) {
    const needed = chain[index];
    const exists = projectPackages.dependencies.some(
      ({ from, to }) => from === item.key && to === needed.key,
    );
    assert.ok(exists, `${item.key} does not need ${needed.key}`);
  }
}

/** Runs the same tests for each database. */
function testStore(name: string, store: PackageStore): void {
  test(`${name}: a list can be imported`, async () => {
    await store.importPackages({ packages: [], dependencies: [] });
    const summary = await store.importPackages(projectPackages);

    assert.equal(summary.addedPackages, projectPackages.packages.length);
    assert.equal(summary.addedDependencies, projectPackages.dependencies.length);
  });

  test(`${name}: a search finds a part of a name, and the exact name first`, async () => {
    const found = await store.findPackages('ZOD');
    const nothing = await store.findPackages('no such package');

    assert.equal(found[0].name, 'zod');
    assert.deepEqual(nothing, []);
  });

  test(`${name}: a package that is not there has no impact`, async () => {
    assert.equal(await store.findImpact('npm:gone@1'), undefined);
  });

  test(`${name}: the impact of every 20th package is right, with a chain that exists`, async () => {
    const examples = projectPackages.packages.filter((_, index) => index % 20 === 0);

    for (const { key } of examples) {
      const affected = (await store.findImpact(key))?.affected ?? [];
      const affectedKeys = affected.map((item) => item.package.key);

      assert.deepEqual(affectedKeys.toSorted(), findAffectedKeys(projectPackages, key).toSorted());
      affected.forEach((item) => checkChain(item.chain));
    }
  });

  test(`${name}: reading the same lists again changes nothing`, async () => {
    assert.deepEqual(await store.importPackages(projectPackages), WITHOUT_CHANGES);
  });

  test(`${name}: a new version of the lists replaces the old one`, async () => {
    const [, ...otherPackages] = projectPackages.packages;
    const keys = new Set(otherPackages.map((item) => item.key));
    const smallerList: PackageList = {
      packages: otherPackages,
      dependencies: projectPackages.dependencies.filter(
        ({ from, to }) => keys.has(from) && keys.has(to),
      ),
    };

    const removed = await store.importPackages(smallerList);
    const added = await store.importPackages(projectPackages);

    assert.equal(removed.removedPackages, 1);
    assert.equal(added.addedPackages, 1);
    assert.equal(added.addedDependencies, removed.removedDependencies);
    assert.equal(await store.countPackages(), projectPackages.packages.length);
  });
}
