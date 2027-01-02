// The web page with a real database, and the real packages of this project.
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import type { Server } from 'node:http';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { ManjoServer } from './manjo-server.ts';
import { ManjoStore } from './manjo-store.ts';
import { readProjectPackages } from './project-packages.ts';
import { WebServer } from './web-server.ts';

const folder = mkdtempSync(join(tmpdir(), 'manjo-package-impact-'));
const manjoServer = await ManjoServer.start(join(folder, 'database'));
const store = new ManjoStore(manjoServer.client);
await store.importPackages(await readProjectPackages());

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

async function openPage(path: string, options: RequestInit = {}) {
  const response = await fetch(baseUrl + path, options);

  return { status: response.status, text: await response.text() };
}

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
