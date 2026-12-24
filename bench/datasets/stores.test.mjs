// node --test bench/datasets/
import { strict as assert } from 'node:assert';
import { execFile } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

import { write } from './generate.mjs';

const root = fileURLToPath(new URL('../..', import.meta.url));
const run = promisify(execFile);

test('each store holds the adversarial sets just as the evaluator does', { timeout: 240_000 }, async () => {
  const folder = mkdtempSync(join(tmpdir(), 'manjo-stores-'));
  try {
    await run('cargo', ['build', '-q', '-p', 'manjo-lab'], { cwd: root });
    const lab = join(root, 'target/debug', process.platform === 'win32' ? 'manjo-lab.exe' : 'manjo-lab');
    await Promise.all(
      ['d1', 'd2'].flatMap((app) => {
        const data = join(folder, app);
        write(app, 'adversarial', data);
        return ['redb', 'lmdb'].map(async (store) => {
          const { stdout } = await run(lab, ['load', data, store, '--compare']);
          assert.match(stdout, /sound .*same as the reference evaluator/, `${app} ${store}`);
        });
      }),
    );
  } finally {
    rmSync(folder, { recursive: true, maxRetries: 10, retryDelay: 200 });
  }
});
