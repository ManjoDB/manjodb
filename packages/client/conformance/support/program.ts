import { execFileSync } from 'node:child_process';
import { cpSync, existsSync, mkdtempSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const PROGRAM_NAME = process.platform === 'win32' ? 'manjo.exe' : 'manjo';
const PROJECT_FOLDER = fileURLToPath(new URL('../../../../', import.meta.url));
const BUILT_PROGRAM = join(PROJECT_FOLDER, 'target', 'debug', PROGRAM_NAME);

const testFolder = mkdtempSync(join(tmpdir(), 'manjo-client-'));
let createdFolders = 0;

/** The `manjo` program. It is a copy, because Windows cannot rebuild a program that is running. */
export const programPath = join(testFolder, PROGRAM_NAME);

if (!existsSync(BUILT_PROGRAM)) {
  throw new Error('build the program first: cargo build -p manjo');
}

cpSync(BUILT_PROGRAM, programPath);
process.on('exit', removeTestFolder);

function removeTestFolder(): void {
  try {
    rmSync(testFolder, { recursive: true, force: true, maxRetries: 10, retryDelay: 50 });
  } catch {
    // Windows can still hold the program for a moment. The system cleans this folder up later.
  }
}

/** Runs a `manjo` command, and returns what it prints. */
export function runManjo(...commandArguments: string[]): string {
  return execFileSync(programPath, commandArguments, { encoding: 'utf8', stdio: 'pipe' });
}

/** Chooses a folder for a database. It does not exist yet. */
export function chooseNewFolder(): string {
  createdFolders++;
  return join(testFolder, `folder-${createdFolders}`);
}

/** Copies a database, so that a test can change it without disturbing others. */
export function copyDatabase(folder: string): string {
  const copy = chooseNewFolder();
  cpSync(folder, copy, { recursive: true });

  return copy;
}

/** Finds a file of the specification, which all clients share. */
export function findSpecFile(name: string): string {
  return join(PROJECT_FOLDER, 'spec', name);
}

/** Reads a file of the specification. */
export function readSpecFile(name: string): string {
  return readFileSync(findSpecFile(name), 'utf8');
}

/** Reads a JSON file of the specification. Its reader has to check what is in it. */
export function readSpecJson(name: string): unknown {
  return JSON.parse(readSpecFile(name));
}
