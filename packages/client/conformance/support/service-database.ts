import {
  type Client,
  mql,
  type MqlQuery,
  type Receipt,
  type WriteOptions,
} from '../../src/index.ts';
import { copyDatabase } from './program.ts';
import { createSharedDatabase } from './shared-database.ts';

/** How many services the database has at the start of a test. */
export const INITIAL_SERVICES = 3;
/** How many regions the database has at the start of a test. */
export const INITIAL_REGIONS = 1;

export const ALL_SERVICES = mql`
  find s: Service
  show s._id, s.key
  take 1000
`;

export const ALL_REGIONS = mql`
  find r: Region
  show r._id
  take 1000
`;

/** Nothing stops a second region, so a write that happens twice can be seen. */
export const ADD_REGION = mql`
  write
    add r: Region
    show r._id
  end
`;

const originalDatabase = await createSharedDatabase('conformance');

/** Creates a small database of services for one test. */
export function createServiceDatabase(): string {
  return copyDatabase(originalDatabase);
}

/** Writes the query that adds a service. */
export function createServiceQuery(key: string): MqlQuery {
  return mql`
    write
      add s: Service
      set s.key = ${key}, s.name = "any"
      show s._id
    end
  `;
}

/** Adds a service with this key. */
export async function addService(
  client: Client,
  key: string,
  options: WriteOptions = {},
): Promise<Receipt> {
  return client.write(createServiceQuery(key), options);
}
