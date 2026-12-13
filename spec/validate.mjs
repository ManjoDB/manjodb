import { readdirSync, readFileSync } from 'node:fs';

const version = readFileSync(new URL('./VERSION', import.meta.url), 'utf8').trim();
if (!/^\d+\.\d+\.\d+$/.test(version)) {
  console.error(`spec/VERSION is not a MAJOR.MINOR.PATCH version: ${version}`);
  process.exit(1);
}
console.log(`spec ${version}`);

for (const file of readdirSync(new URL('.', import.meta.url), { recursive: true })) {
  if (!file.endsWith('.json')) continue;
  try {
    JSON.parse(readFileSync(new URL(file.replaceAll('\\', '/'), import.meta.url), 'utf8'));
  } catch (error) {
    console.error(`spec/${file}: ${error.message}`);
    process.exit(1);
  }
}
