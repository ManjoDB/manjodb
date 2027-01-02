import type { Client, Receipt, WriteOptions } from '../../src/index.ts';
import { copyDatabase } from './program.ts';
import { createSharedDatabase } from './shared-database.ts';

/** How many services the database has at the start of a test. */
export const INITIAL_SERVICES = 3;
/** How many regions the database has at the start of a test. */
export const INITIAL_REGIONS = 1;

export const ALL_SERVICES = 'find s: Service\nshow s._id, s.key, s.name';
export const ALL_REGIONS = 'find r: Region\nshow r._id\ntake 1000';
export const ADD_SERVICE =
  'write\n  add s: Service\n  set s.key = $key, s.name = "any"\n  show s._id\nend';
/** Nothing stops a second region, so a write that happens twice can be seen. */
export const ADD_REGION = 'write\n  add r: Region\n  show r._id\nend';

const originalDatabase = await createSharedDatabase('conformance');

/** Creates a small database of services for one test. */
export function createServiceDatabase(): string {
  return copyDatabase(originalDatabase);
}

/** Adds a service with this key. */
export async function addService(
  client: Client,
  key: string,
  options: WriteOptions = {},
): Promise<Receipt> {
  return client.write(ADD_SERVICE, { key }, options);
}
