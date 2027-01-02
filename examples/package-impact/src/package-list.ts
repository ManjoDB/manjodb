/** Where a package comes from. `ours` are the packages of this project itself. */
export type Registry = 'npm' | 'cargo' | 'ours';

export interface Package {
  /** Different for every package and version, such as `npm:zod@4.6.7`. */
  key: string;
  name: string;
  version: string;
  registry: Registry;
}

/** One package needs another one. Both are named by their key. */
export interface Dependency {
  from: string;
  to: string;
}

export interface PackageList {
  packages: Package[];
  dependencies: Dependency[];
}

/** Creates a package with the key that belongs to it. */
export function createPackage(registry: Registry, name: string, version: string): Package {
  return { key: `${registry}:${name}@${version}`, name, version, registry };
}

/** Puts two lists together, and removes what is in them twice. */
export function mergePackageLists(first: PackageList, second: PackageList): PackageList {
  const packages = new Map<string, Package>();
  for (const item of [...first.packages, ...second.packages]) {
    packages.set(item.key, item);
  }

  const dependencies = new Map<string, Dependency>();
  for (const dependency of [...first.dependencies, ...second.dependencies]) {
    dependencies.set(describeDependency(dependency), dependency);
  }

  return { packages: [...packages.values()], dependencies: [...dependencies.values()] };
}

/** Writes a dependency as one text, so that two of them can be compared. */
export function describeDependency({ from, to }: Dependency): string {
  return `${from} -> ${to}`;
}
