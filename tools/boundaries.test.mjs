import assert from 'node:assert/strict';
import { test } from 'node:test';
import { findConfigProblems, findViolations } from './boundaries.mjs';

const rules = [{ sourceTag: 'seam:engine', onlyDependOnLibsWithTags: ['seam:engine'] }];
const node = (seam) => ({ data: { tags: [seam] } });
const graph = (type, seam = 'seam:typescript') => ({
  nodes: { a: node('seam:engine'), b: node(seam) },
  dependencies: { a: [{ target: 'b', type }] },
});

test('a source edge into another seam is refused', () => {
  assert.deepEqual(findViolations(graph('static'), rules), ['a (seam:engine) must not depend on b']);
});

test('an implicit (artifact) edge may cross seams', () => {
  assert.deepEqual(findViolations(graph('implicit'), rules), []);
});

test('an edge inside a seam is allowed', () => {
  assert.deepEqual(findViolations(graph('static', 'seam:engine'), rules), []);
});

test('a project that matches no rule is refused', () => {
  const orphan = { nodes: { a: node('seam:new') }, dependencies: { a: [] } };
  assert.deepEqual(findViolations(orphan, rules), ['a: no seam rule for its tags [seam:new]']);
});

test('nx.json must let Nx read TypeScript imports into the graph', () => {
  const on = { pluginsConfig: { '@nx/js': { analyzeSourceFiles: true } } };
  assert.deepEqual(findConfigProblems(on), []);
  for (const off of [{}, { pluginsConfig: { '@nx/js': { analyzeSourceFiles: false } } }]) {
    assert.match(findConfigProblems(off)[0], /analyzeSourceFiles/);
  }
});

test('a rule with "*" may depend on any seam', () => {
  const any = [{ sourceTag: 'scope:bench', onlyDependOnLibsWithTags: ['*'] }, ...rules];
  const bench = {
    nodes: { a: node('scope:bench'), b: node('seam:engine') },
    dependencies: { a: [{ target: 'b', type: 'static' }] },
  };
  assert.deepEqual(findViolations(bench, any), []);
});
