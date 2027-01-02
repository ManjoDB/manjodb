// The whole application with a real database, and the real packages of this project.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import type { Server } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { ManjoServer } from './manjo-server.ts';
import { ManjoStore } from './manjo-store.ts';
import type { Package, PackageList } from './package-list.ts';
import { readProjectPackages } from './project-packages.ts';
import { WebServer } from './web-server.ts';

const WITHOUT_CHANGES = {
  addedPackages: 0,
  removedPackages: 0,
  addedDependencies: 0,
  removedDependencies: 0,
};

const folder = mkdtempSync(join(tmpdir(), 'manjo-package-impact-'));
const manjoServer = await ManjoServer.start(join(folder, 'database'));
const store = new ManjoStore(manjoServer.client);
const projectPackages = await readProjectPackages();
await store.importPackages(projectPackages);

const webServer = new WebServer({ store, readPackages: readProjectPackages });
const listener = await webServer.listen(0);
const baseUrl = `http://localhost:${findPort(listener)}`;

after(() => {
  listener.close();
  manjoServer.stop();
  rmSync(folder, { recursive: true, force: true, maxRetries: 20, retryDelay: 50 });
});

function findPort(server: Server): number {
  const address = server.address();
  assert.ok(address !== null && typeof address === 'object');

  return address.port;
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

async function openPage(path: string, options: RequestInit = {}) {
  const response = await fetch(baseUrl + path, options);

  return { status: response.status, text: await response.text() };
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

test('the impact of every 20th package is right, with a chain that exists', async () => {
  const examples = projectPackages.packages.filter((_, index) => index % 20 === 0);

  for (const { key } of examples) {
    const affected = (await store.findImpact(key))?.affected ?? [];
    const affectedKeys = affected.map((item) => item.package.key);

    assert.deepEqual(affectedKeys.toSorted(), findAffectedKeys(projectPackages, key).toSorted());
    affected.forEach((item) => checkChain(item.chain));
  }
});

test('reading the same lists again changes nothing', async () => {
  assert.deepEqual(await store.importPackages(projectPackages), WITHOUT_CHANGES);
});

test('a new version of the lists replaces the old one', async () => {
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

test('a visitor can search for a package, and see what breaks', async () => {
  const search = await openPage('/search?text=zod');
  assert.equal(search.status, 200);
  assert.match(search.text, /href="\/package\?key=npm%3Azod%40/);

  const address = search.text.match(/\/package\?key=npm%3Azod%40[^"]+/)?.[0];
  const impact = await openPage(address ?? '');
  assert.match(impact.text, /Packages of this project/);
  assert.match(impact.text, /packages\/client/);
});

test('what a visitor types is shown as text', async () => {
  const page = await openPage(`/search?text=${encodeURIComponent('<script>alert(1)</script>')}`);

  assert.ok(!page.text.includes('<script>'));
  assert.match(page.text, /No package has this name/);
});

test('a wrong address is explained', async () => {
  assert.equal((await openPage('/nothing')).status, 404);
  assert.equal((await openPage('/package?key=npm:gone@1')).status, 404);
  assert.equal((await openPage('/search?text=')).status, 400);
});

test('only the own page can start an import', async () => {
  const headers = { 'sec-fetch-site': 'cross-site' };

  assert.equal((await openPage('/import', { method: 'POST', headers })).status, 403);
  assert.equal((await openPage('/import', { method: 'GET' })).status, 404);
});
