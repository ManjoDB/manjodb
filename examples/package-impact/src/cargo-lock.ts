import { parse } from 'smol-toml';
import { z } from 'zod';
import { createPackage, type Dependency, type Package, type PackageList } from './package-list.ts';

const lockFileSchema = z.object({
  package: z.array(
    z.object({
      name: z.string(),
      version: z.string(),
      /** Our own packages have no source. */
      source: z.string().optional(),
      dependencies: z.array(z.string()).default([]),
    }),
  ),
});

/** Thrown if the file names a package that is not in it. */
export class UnknownCratePackageError extends Error {
  override readonly name = 'UnknownCratePackageError';
}

/** Reads the Rust packages of a project from the text of its `Cargo.lock`. */
export function readCargoLock(text: string): PackageList {
  const lockFile = lockFileSchema.parse(parse(text));
  const packages = lockFile.package.map(({ name, version, source }) =>
    createPackage(source ? 'cargo' : 'ours', name, version),
  );
  const dependencies: Dependency[] = [];

  for (const [index, entry] of lockFile.package.entries()) {
    for (const reference of entry.dependencies) {
      const needed = findPackage(packages, reference);
      dependencies.push({ from: packages[index].key, to: needed.key });
    }
  }

  return { packages, dependencies };
}

// A reference is `name`, or `name version` if the file has several versions of the package.
function findPackage(packages: Package[], reference: string): Package {
  const [name, version] = reference.split(' ');
  const found = packages.find((candidate) => {
    const isRightVersion = version === undefined || candidate.version === version;
    return candidate.name === name && isRightVersion;
  });

  if (!found) {
    throw new UnknownCratePackageError(`Cargo.lock has no package ${reference}`);
  }

  return found;
}
