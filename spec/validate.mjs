import { readFileSync } from 'node:fs';

const version = readFileSync(new URL('./VERSION', import.meta.url), 'utf8').trim();
if (!/^\d+\.\d+\.\d+$/.test(version)) {
  console.error(`spec/VERSION is not a MAJOR.MINOR.PATCH version: ${version}`);
  process.exit(1);
}
console.log(`spec ${version}`);
