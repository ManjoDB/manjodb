import type { Package, PackageList } from './package-list.ts';

/** A package that is affected, and the reason. */
export interface AffectedPackage {
  package: Package;
  /** From the package with the problem to this one. Each needs the one before it. */
  chain: Package[];
}

/** Everything that a problem in one package can break. */
export interface Impact {
  package: Package;
  affected: AffectedPackage[];
  /** False if there are more affected packages than these. */
  isComplete: boolean;
}

export interface ImportSummary {
  addedPackages: number;
  removedPackages: number;
  addedDependencies: number;
  removedDependencies: number;
}

/** What the application needs from a database. */
export interface PackageStore {
  /** Makes the database equal to a list. */
  importPackages(list: PackageList): Promise<ImportSummary>;
  findPackages(text: string): Promise<Package[]>;
  /** Returns nothing if there is no such package. */
  findImpact(key: string): Promise<Impact | undefined>;
  countPackages(): Promise<number>;
}
