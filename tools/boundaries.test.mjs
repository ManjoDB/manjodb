import assert from 'node:assert/strict';
import { test } from 'node:test';
import { findViolations } from './boundaries.mjs';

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
