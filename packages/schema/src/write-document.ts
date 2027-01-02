// Writes the schema document of a TypeScript file:
//   node packages/schema/src/write-document.ts my-schema.ts my-schema.json
import { writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';
import { pathToFileURL } from 'node:url';
import { z } from 'zod';

const moduleSchema = z.object({
  default: z.looseObject({ format: z.literal(1) }),
});

/** Runs a file whose default export is a schema, and writes the document that ManjoDB reads. */
export async function writeDocument(sourceFile: string, targetFile: string): Promise<void> {
  const loadedModule: unknown = await import(pathToFileURL(resolve(sourceFile)).href);
  const result = moduleSchema.safeParse(loadedModule);
  if (!result.success) {
    throw new Error(`${sourceFile} needs: export default defineSchema({ ... })`);
  }

  await writeFile(targetFile, `${JSON.stringify(result.data.default, null, 2)}\n`);
}

if (import.meta.main) {
  const [sourceFile, targetFile] = process.argv.slice(2);
  if (!sourceFile || !targetFile) {
    throw new Error('usage: write-document.ts <schema.ts> <schema.json>');
  }

  await writeDocument(sourceFile, targetFile);
}
