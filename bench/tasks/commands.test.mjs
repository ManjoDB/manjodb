// One database from its first command to its copies (T20 of the M4 plan): it is made,
// migrated, and filled with D1, answers the tasks of D1, is backed up, restored, and
// moved by an export, and each copy gives the same answers.
import { strict as assert } from 'node:assert';
import { execFile } from 'node:child_process';
import { mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { test } from 'node:test';
import { fileURLToPath } from 'node:url';
import { promisify } from 'node:util';

import { write } from '../datasets/generate.mjs';
import { compare } from './check.mjs';
import { manjo, openCommands } from './commands.mjs';
import { inputs, load } from './expected.mjs';
import { tasks } from './mql.mjs';

const root = fileURLToPath(new URL('../..', import.meta.url));

test('a database lives, is copied, and answers the same', { timeout: 600_000 }, async () => {
  await promisify(execFile)('cargo', ['build', '-q', '-p', 'manjo'], { cwd: root });
  const program = join(root, 'target/debug', process.platform === 'win32' ? 'manjo.exe' : 'manjo');
  const folder = mkdtempSync(join(tmpdir(), 'manjo-life-'));
  const at = (name) => join(folder, name);
  const run = (...args) => manjo(program, ...args);
  try {
    write('d1', 'adversarial', at('d1'));
    await run('init', '--data-dir', at('db'));
    writeFileSync(at('empty.json'), '{"format": 1}');
    const migration = await run('migrate', 'generate', join(at('d1'), 'schema.json'), '--from', at('empty.json'), '--name', 'd1', '--number', '1', '--epoch', '0');
    writeFileSync(at('0001-d1.json'), migration);
    assert.match(await run('migrate', 'apply', at('0001-d1.json'), '--data-dir', at('db')), /1 applied/);
    await run('load', at('d1'), '--data-dir', at('db'));
    await run('backup', 'create', at('backup'), '--data-dir', at('db'), '--verify');
    await run('backup', 'restore', at('backup'), '--to', at('restored'));
    await run('export', at('export'), '--data-dir', at('db'));
    await run('import', '--from-export', at('export'), '--data-dir', at('imported'));

    const g = load('d1', 'adversarial');
    const answers = await Promise.all(
      ['db', 'restored', 'imported'].map(async (name) => {
        await run('check', '--data-dir', at(name), '--full');
        const db = openCommands(program, at(name));
        const all = [];
        for (const [task, { run: ask }] of Object.entries(tasks)) {
          if (!task.startsWith('D1')) continue;
          // check.mjs asks all of them; here each question starts the program again.
          for (const input of inputs[task].adversarial.filter((_, n) => n % 6 === 0)) {
            const answer = await ask(db, input);
            assert.equal(compare(g, task, input, answer), null, `${task} on ${name}`);
            all.push([task, input, answer]);
          }
        }
        db.close();
        return all;
      }),
    );
    assert.ok(answers[0].length > 45, `${answers[0].length} answers`);
    // Not only right, but the same, with the same paths and the same IDs.
    assert.deepEqual(answers[1], answers[0]);
    assert.deepEqual(answers[2], answers[0]);
  } finally {
    rmSync(folder, { recursive: true, maxRetries: 10, retryDelay: 200 });
  }
});
