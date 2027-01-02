import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { readCargoLock } from './cargo-lock.ts';
import { mergePackageLists, type PackageList } from './package-list.ts';
import { readPnpmLock } from './pnpm-lock.ts';

/** The folder of the ManjoDB project itself, whose packages this application shows. */
export const PROJECT_FOLDER = fileURLToPath(new URL('../../../', import.meta.url));

/** Reads all packages that this project uses, as its files name them right now. */
export async function readProjectPackages(): Promise<PackageList> {
  const cargoLock = await readFile(`${PROJECT_FOLDER}Cargo.lock`, 'utf8');
  const pnpmLock = await readFile(`${PROJECT_FOLDER}pnpm-lock.yaml`, 'utf8');

  return mergePackageLists(readCargoLock(cargoLock), readPnpmLock(pnpmLock));
}
