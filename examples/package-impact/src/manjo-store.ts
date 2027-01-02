import { type Client, ManjoError, mql } from '@manjodb/client';
import { z } from 'zod';
import type { Package, PackageList } from './package-list.ts';
import type { Impact, ImportSummary, PackageStore } from './package-store.ts';

const MOST_SEARCH_RESULTS = 30;
const MOST_AFFECTED_PACKAGES = 5000;
const LONGEST_CHAIN = 32;
const SHOWN_PROPERTIES = { Package: ['key', 'name', 'version', 'registry'] };
const PACKAGE_BY_KEY = { type: 'Package', key: 'key' };

const packageSchema = z.object({
  key: z.string(),
  name: z.string(),
  version: z.string(),
  registry: z.enum(['npm', 'cargo', 'ours']),
});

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
      show: SHOWN_PROPERTIES,
      limit: MOST_SEARCH_RESULTS,
    });

    return result.candidates.map((candidate) => packageSchema.parse(candidate.properties));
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
      start: { ...PACKAGE_BY_KEY, value: key },
      steps: [{ direction: 'in', types: ['DEPENDS_ON'] }],
      maxDepth: LONGEST_CHAIN,
      nearest: MOST_AFFECTED_PACKAGES,
      includeStart: true,
      show: { nodes: SHOWN_PROPERTIES },
    });
    const readPackage = (id: string) => packageSchema.parse(result.objects.nodes[id].properties);
    // The nearest result is the package itself.
    const [start, ...affected] = result.results;

    return {
      package: readPackage(start.node),
      affected: affected.map((found) => ({
        package: readPackage(found.node),
        chain: found.path.nodes.map(readPackage),
      })),
      isComplete: result.complete && result.total === result.results.length,
    };
  }

  async countPackages(): Promise<number> {
    return this.client.count(mql`
      find p: Package
      show p._id
    `);
  }

  async importPackages({ packages, dependencies }: PackageList): Promise<ImportSummary> {
    const { counts } = await this.client.sync({
      nodes: { Package: { key: 'key', rows: packages.map((item) => ({ ...item })) } },
      edges: { DEPENDS_ON: { from: PACKAGE_BY_KEY, to: PACKAGE_BY_KEY, rows: dependencies } },
      removeOthers: true,
    });

    return {
      addedPackages: counts.nodes.Package?.created ?? 0,
      removedPackages: counts.nodes.Package?.removed ?? 0,
      addedDependencies: counts.edges.DEPENDS_ON?.created ?? 0,
      removedDependencies: counts.edges.DEPENDS_ON?.removed ?? 0,
    };
  }
}
