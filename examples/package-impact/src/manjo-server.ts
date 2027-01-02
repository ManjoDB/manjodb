import { type ChildProcess, execFileSync, spawn } from 'node:child_process';
import { existsSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { createInterface } from 'node:readline';
import { Client } from '@manjodb/client';
import { PROJECT_FOLDER } from './project-packages.ts';
import schema from './schema.ts';
import { settings } from './settings.ts';

const PROGRAM_NAME = process.platform === 'win32' ? 'manjo.exe' : 'manjo';

/** Thrown if the ManjoDB program was not built, or does not start. */
export class ManjoServerError extends Error {
  override readonly name = 'ManjoServerError';
}

/** A ManjoDB server that runs as long as this application does. */
export class ManjoServer {
  readonly client: Client;
  private readonly process: ChildProcess;

  private constructor(process: ChildProcess, client: Client) {
    this.process = process;
    this.client = client;
  }

  /** Starts a server on a database, and creates the database if there is none yet. */
  static async start(databaseFolder: string): Promise<ManjoServer> {
    const program = findProgram();
    if (!existsSync(databaseFolder)) {
      execFileSync(program, ['init', '--data-dir', databaseFolder]);
    }

    // If the schema is still the same, this changes nothing.
    const schemaFile = join(databaseFolder, 'schema.json');
    writeFileSync(schemaFile, JSON.stringify(schema));
    execFileSync(program, ['schema', 'push', schemaFile, '--data-dir', databaseFolder]);

    // Port 0 means any port that is free.
    const server = spawn(program, ['serve', '--data-dir', databaseFolder, '--port', '0'], {
      stdio: ['ignore', 'ignore', 'pipe'],
    });
    process.on('exit', () => server.kill());

    const url = await readAddress(server);
    const token = readFileSync(join(databaseFolder, 'admin.token'), 'utf8');
    return new ManjoServer(server, new Client({ url, token }));
  }

  stop(): void {
    this.process.kill();
  }
}

function findProgram(): string {
  if (settings.MANJO_PROGRAM) {
    return settings.MANJO_PROGRAM;
  }

  const [newest] = ['release', 'debug']
    .map((kind) => join(PROJECT_FOLDER, 'target', kind, PROGRAM_NAME))
    .filter((path) => existsSync(path))
    .toSorted((first, second) => findBuildTime(second) - findBuildTime(first));

  if (!newest) {
    throw new ManjoServerError('build ManjoDB first: cargo build --release -p manjo');
  }

  return newest;
}

function findBuildTime(path: string): number {
  return statSync(path).mtimeMs;
}

// The first line of its log says: listening on http://127.0.0.1:7421
async function readAddress(server: ChildProcess): Promise<string> {
  if (!server.stderr) {
    throw new ManjoServerError('the server has no log');
  }

  const log = createInterface({ input: server.stderr });
  const firstLine = await new Promise<string>((resolve) => {
    log.once('line', resolve);
    log.once('close', () => resolve('it ended at once'));
  });
  // Somebody has to read the log, or the server would wait for that.
  log.on('line', () => {});

  const address = firstLine.match(/http:\/\/\S+/)?.[0];
  if (!address) {
    throw new ManjoServerError(`ManjoDB did not start: ${firstLine}`);
  }

  return address;
}
