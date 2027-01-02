import { readFile } from 'node:fs/promises';
import { Pool } from 'pg';

const SCHEMA_FILE = new URL('../postgres-schema.sql', import.meta.url);

/** Connects to PostgreSQL, and creates the tables if they are not there yet. */
export async function openPostgres(connectionString: string): Promise<Pool> {
  const pool = new Pool({ connectionString });
  await pool.query(await readFile(SCHEMA_FILE, 'utf8'));

  return pool;
}
