import { type Client, ManjoError, mql } from '@manjodb/client';
import { z } from 'zod';
import {
  type Dependency,
  describeDependency,
  type Package,
  type PackageList,
} from './package-list.ts';
import type { Impact, ImportSummary, PackageStore } from './package-store.ts';
import { WriteBatch } from './write-batch.ts';

const MOST_SEARCH_RESULTS = 30;
const MOST_AFFECTED_PACKAGES = 5000;
const LONGEST_CHAIN = 32;

const packageSchema = z.object({
  key: z.string(),
  name: z.string(),
  version: z.string(),
  registry: z.enum(['npm', 'cargo', 'ours']),
});

const packageRowSchema = z
  .object({
    p_key: z.string(),
    p_name: z.string(),
    p_version: z.string(),
    p_registry: packageSchema.shape.registry,
  })
  .transform((row) => ({
    key: row.p_key,
    name: row.p_name,
    version: row.p_version,
    registry: row.p_registry,
  }));

const storedDependencySchema = z
  .object({ d_id: z.string(), a_key: z.string(), b_key: z.string() })
  .transform((row) => ({ id: row.d_id, from: row.a_key, to: row.b_key }));

type StoredDependency = z.output<typeof storedDependencySchema>;

/** Keeps the packages in ManjoDB. */
export class ManjoStore implements PackageStore {
  private readonly client: Client;

  constructor(client: Client) {
    this.client = client;
  }

  async findPackages(text: string): Promise<Package[]> {
    const result = await this.client.findNodes({
      text,
      in: { Package: ['name'] },
      limit: MOST_SEARCH_RESULTS,
    });
    const keys = result.candidates.map((candidate) => String(candidate.keys.key));

    return Promise.all(keys.map((key) => this.readPackage(key)));
  }

  private async readPackage(key: string): Promise<Package> {
    const page = await this.client.query(mql`
      find p: Package
      where p.key = ${key}
      show p.key, p.name, p.version, p.registry
    `);

    return packageRowSchema.parse(page.rows[0]);
  }

  async findImpact(key: string): Promise<Impact | undefined> {
    try {
      return await this.searchImpact(key);
    } catch (error) {
      if (error instanceof ManjoError && error.reason === 'not_found') {
        return undefined;
      }

      throw error;
    }
  }

  private async searchImpact(key: string): Promise<Impact> {
    const result = await this.client.reach({
      start: { type: 'Package', key: 'key', value: key },
      steps: [{ direction: 'in', types: ['DEPENDS_ON'] }],
      maxDepth: LONGEST_CHAIN,
      nearest: MOST_AFFECTED_PACKAGES,
      show: { nodes: { Package: ['key', 'name', 'version', 'registry'] } },
    });
    const readShownPackage = (id: string) =>
      packageSchema.parse(result.objects.nodes[id].properties);

    return {
      package: await this.readPackage(key),
      affected: result.results.map((found) => ({
        package: readShownPackage(found.node),
        chain: found.path.nodes.map(readShownPackage),
      })),
      isComplete: result.complete && result.total === result.results.length,
    };
  }

  async countPackages(): Promise<number> {
    const keys = await this.readPackageKeys();

    return keys.length;
  }

  async importPackages(list: PackageList): Promise<ImportSummary> {
    const oldKeys = new Set(await this.readPackageKeys());
    const newKeys = new Set(list.packages.map((item) => item.key));
    const oldDependencies = await this.readDependencies();
    const oldTexts = new Set(oldDependencies.map(describeDependency));
    const newTexts = new Set(list.dependencies.map(describeDependency));

    const addedPackages = list.packages.filter((item) => !oldKeys.has(item.key));
    const removedKeys = [...oldKeys].filter((key) => !newKeys.has(key));
    const addedDependencies = list.dependencies.filter(
      (dependency) => !oldTexts.has(describeDependency(dependency)),
    );
    const removedDependencies = oldDependencies.filter(
      (dependency) => !newTexts.has(describeDependency(dependency)),
    );

    await this.removeDependencies(removedDependencies);
    await this.removePackages(removedKeys);
    await this.addPackages(addedPackages);
    await this.addDependencies(addedDependencies);

    return {
      addedPackages: addedPackages.length,
      removedPackages: removedKeys.length,
      addedDependencies: addedDependencies.length,
      removedDependencies: removedDependencies.length,
    };
  }

  private async readPackageKeys(): Promise<string[]> {
    const keys: string[] = [];
    const pages = this.client.pages(mql`
      find p: Package
      show p.key
      take 1000
    `);

    for await (const page of pages) {
      keys.push(...page.rows.map((row) => String(row.p_key)));
    }

    return keys;
  }

  private async readDependencies(): Promise<StoredDependency[]> {
    const dependencies: StoredDependency[] = [];
    const pages = this.client.pages(mql`
      find a: Package
      follow a through d: DEPENDS_ON to b: Package
      show d._id, a.key, b.key
      take 1000
    `);

    for await (const page of pages) {
      dependencies.push(...z.array(storedDependencySchema).parse(page.rows));
    }

    return dependencies;
  }

  private async addPackages(packages: Package[]): Promise<void> {
    const batch = new WriteBatch(this.client);

    for (const [number, item] of packages.entries()) {
      const alias = `p${number}`;
      batch.addLine(`add ${alias}: Package`);
      batch.addLine(`set ${alias}.key = ${batch.addValue(item.key)}`);
      batch.addLine(`set ${alias}.name = ${batch.addValue(item.name)}`);
      batch.addLine(`set ${alias}.version = ${batch.addValue(item.version)}`);
      batch.addLine(`set ${alias}.registry = ${batch.addValue(item.registry)}`);
      await batch.sendIfFull();
    }

    await batch.send();
  }

  private async addDependencies(dependencies: Dependency[]): Promise<void> {
    const batch = new WriteBatch(this.client);

    for (const [number, { from, to }] of dependencies.entries()) {
      batch.addLine(`node from${number}: Package by key = ${batch.addValue(from)}`);
      batch.addLine(`node to${number}: Package by key = ${batch.addValue(to)}`);
      batch.addLine(`connect from${number} through d${number}: DEPENDS_ON to to${number}`);
      await batch.sendIfFull();
    }

    await batch.send();
  }

  private async removePackages(keys: string[]): Promise<void> {
    const batch = new WriteBatch(this.client);

    for (const [number, key] of keys.entries()) {
      batch.addLine(`node p${number}: Package by key = ${batch.addValue(key)}`);
      batch.addLine(`remove node p${number} with edges`);
      await batch.sendIfFull();
    }

    await batch.send();
  }

  private async removeDependencies(dependencies: StoredDependency[]): Promise<void> {
    const batch = new WriteBatch(this.client);

    for (const [number, { id }] of dependencies.entries()) {
      batch.addLine(`edge d${number}: DEPENDS_ON by _id = ${batch.addValue(id)}`);
      batch.addLine(`remove edge d${number}`);
      await batch.sendIfFull();
    }

    await batch.send();
  }
}
