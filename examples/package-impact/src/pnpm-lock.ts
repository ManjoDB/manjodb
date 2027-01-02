import { posix } from 'node:path';
import { parseAllDocuments } from 'yaml';
import { z } from 'zod';
import { createPackage, type Dependency, type Package, type PackageList } from './package-list.ts';

const OUR_VERSION = 'here';

const importedPackagesSchema = z.record(z.string(), z.object({ version: z.string() })).default({});
const neededPackagesSchema = z.record(z.string(), z.string()).default({});

const lockFileSchema = z.object({
  /** The packages of the project itself, by their folder. */
  importers: z.record(
    z.string(),
    z.object({
      dependencies: importedPackagesSchema,
      devDependencies: importedPackagesSchema,
      optionalDependencies: importedPackagesSchema,
    }),
  ),
  /** All other packages, such as `zod@4.6.7`, with what they need. */
  snapshots: z.record(
    z.string(),
    z.object({ dependencies: neededPackagesSchema, optionalDependencies: neededPackagesSchema }),
  ),
});

type LockFile = z.output<typeof lockFileSchema>;

/** Reads the npm packages of a project from the text of its `pnpm-lock.yaml`. */
export function readPnpmLock(text: string): PackageList {
  // The file can start with another document, which is about pnpm itself.
  const lastDocument = parseAllDocuments(text).at(-1);
  const lockFile = lockFileSchema.parse(lastDocument?.toJS());
  const ours = readOurPackages(lockFile);
  const others = readOtherPackages(lockFile);

  return {
    packages: [...ours.packages, ...others.packages],
    dependencies: [...ours.dependencies, ...others.dependencies],
  };
}

function readOurPackages({ importers }: LockFile): PackageList {
  const packages: Package[] = [];
  const dependencies: Dependency[] = [];

  for (const [folder, importer] of Object.entries(importers)) {
    const ourPackage = createOurPackage(folder);
    const needed = {
      ...importer.dependencies,
      ...importer.devDependencies,
      ...importer.optionalDependencies,
    };

    packages.push(ourPackage);
    for (const [name, { version }] of Object.entries(needed)) {
      dependencies.push({ from: ourPackage.key, to: findNeededKey(folder, name, version) });
    }
  }

  return { packages, dependencies };
}

function readOtherPackages({ snapshots }: LockFile): PackageList {
  const packages: Package[] = [];
  const dependencies: Dependency[] = [];

  for (const [reference, snapshot] of Object.entries(snapshots)) {
    const otherPackage = readReference(reference);
    const needed = { ...snapshot.dependencies, ...snapshot.optionalDependencies };

    packages.push(otherPackage);
    for (const [name, version] of Object.entries(needed)) {
      dependencies.push({ from: otherPackage.key, to: findNeededKey('.', name, version) });
    }
  }

  return { packages, dependencies };
}

function createOurPackage(folder: string): Package {
  const name = folder === '.' ? 'this repository' : folder;

  return createPackage('ours', name, OUR_VERSION);
}

function findNeededKey(folder: string, name: string, version: string): string {
  if (version.startsWith('link:')) {
    const linkedFolder = posix.join(folder, version.replace('link:', ''));
    return createOurPackage(linkedFolder).key;
  }

  // A package can be installed under another name. Then the version says its real name too.
  const versionWithoutPeers = removePeers(version);
  const hasOwnName = versionWithoutPeers.includes('@');
  const reference = hasOwnName ? versionWithoutPeers : `${name}@${versionWithoutPeers}`;

  return readReference(reference).key;
}

function readReference(reference: string): Package {
  const withoutPeers = removePeers(reference);
  // A name can start with `@`, so the version comes after the last one.
  const versionStart = withoutPeers.lastIndexOf('@');

  return createPackage(
    'npm',
    withoutPeers.slice(0, versionStart),
    withoutPeers.slice(versionStart + 1),
  );
}

// pnpm adds the neighbours of a package in parentheses: `eslint@10.17.0(supports-color@7.2.0)`.
function removePeers(reference: string): string {
  return reference.split('(')[0];
}
