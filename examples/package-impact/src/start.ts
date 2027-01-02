// Starts ManjoDB and the web page with one command: pnpm start
import { join } from 'node:path';
import { ManjoServer } from './manjo-server.ts';
import { ManjoStore } from './manjo-store.ts';
import { PROJECT_FOLDER, readProjectPackages } from './project-packages.ts';
import { WebServer } from './web-server.ts';

const WEB_PORT = 7422;
const DATABASE_FOLDER = join(PROJECT_FOLDER, 'target', 'package-impact');

const manjoServer = await ManjoServer.start(DATABASE_FOLDER);
const store = new ManjoStore(manjoServer.client);

console.log('Reading the package lists ...');
await store.importPackages(await readProjectPackages());

await new WebServer({ store, readPackages: readProjectPackages }).listen(WEB_PORT);
console.log(`Open http://localhost:${WEB_PORT}. Ctrl+C stops everything.`);

process.on('SIGINT', () => process.exit());
process.on('SIGTERM', () => process.exit());
