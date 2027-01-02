// Writes the document, and gives it to the real ManjoDB.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { after, test } from 'node:test';
import { fileURLToPath } from 'node:url';
import exampleSchema from './testing/example-schema.ts';
import { writeDocument } from './write-document.ts';

const EXAMPLE_FILE = fileURLToPath(new URL('./testing/example-schema.ts', import.meta.url));
const FILE_WITHOUT_SCHEMA = fileURLToPath(new URL('./errors.ts', import.meta.url));
const PROGRAM_NAME = process.platform === 'win32' ? 'manjo.exe' : 'manjo';
const PROGRAM = fileURLToPath(new URL(`../../../target/debug/${PROGRAM_NAME}`, import.meta.url));

const folder = mkdtempSync(join(tmpdir(), 'manjo-schema-'));
after(() => rmSync(folder, { recursive: true, force: true, maxRetries: 20, retryDelay: 50 }));

function runManjo(...commandArguments: string[]): string {
  return execFileSync(PROGRAM, commandArguments, { encoding: 'utf8', stdio: 'pipe' });
}

test('ManjoDB accepts the document, and keeps it as it is', async () => {
  const schemaFile = join(folder, 'schema.json');
  const database = join(folder, 'database');

  await writeDocument(EXAMPLE_FILE, schemaFile);
  runManjo('init', '--data-dir', database);
  runManjo('schema', 'push', schemaFile, '--data-dir', database);

  assert.deepEqual(JSON.parse(readFileSync(schemaFile, 'utf8')), exampleSchema);
  // A second push has nothing to change, so ManjoDB has understood all of it.
  const secondPush = runManjo('schema', 'push', schemaFile, '--data-dir', database);
  assert.match(secondPush, /no changes/);
});

test('a file without a schema is explained', async () => {
  const target = join(folder, 'unused.json');

  await assert.rejects(writeDocument(FILE_WITHOUT_SCHEMA, target), /export default defineSchema/);
});
