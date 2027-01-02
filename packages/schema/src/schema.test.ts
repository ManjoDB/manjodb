import assert from 'node:assert/strict';
import { test } from 'node:test';
import { z } from 'zod';
import { defineSchema, InvalidSchemaError, node, relationship, string } from './index.ts';
import exampleSchema, { DependsOn, Service } from './testing/example-schema.ts';

const SERVICE = {
  key: 'billing',
  level: 'high',
  tier: 1,
  requests: 5,
  weight: 0.5,
  isPublic: false,
} as const;

test('the document is what ManjoDB reads', () => {
  assert.deepEqual(exampleSchema, {
    format: 1,
    nodeTypes: {
      Team: {
        properties: { key: { kind: 'string', unique: true }, name: { kind: 'string' } },
      },
      Service: {
        undeclared: 'allow',
        properties: {
          key: { kind: 'string', unique: true },
          level: { kind: 'string', index: true },
          tier: { kind: 'int', optional: true },
          requests: { kind: 'int', optional: true },
          weight: { kind: 'float', optional: true },
          isPublic: { kind: 'boolean' },
        },
      },
    },
    relationshipTypes: {
      OWNS: {
        endpoints: [
          { from: 'Team', to: 'Service' },
          { from: 'Team', to: 'Team' },
        ],
        properties: {},
      },
      DEPENDS_ON: {
        endpoints: [{ from: 'Service', to: 'Service' }],
        properties: { since: { kind: 'int', optional: true } },
      },
    },
  });
});

test('a row gets the types of its properties', () => {
  const service = Service.rowSchema.parse(SERVICE);

  // These lines only compile because TypeScript knows the types.
  const level: 'low' | 'high' = service.level;
  const tier: number | null = service.tier;
  const requests: bigint | null = service.requests;
  assert.deepEqual([level, tier, requests], ['high', 1, 5n]);
});

test('a row that does not fit the schema is refused', () => {
  const wrongRows = [
    { ...SERVICE, level: 'medium' },
    { ...SERVICE, tier: 1.5 },
    { ...SERVICE, tier: 2 ** 60 },
    { ...SERVICE, tier: 9007199254740993n },
    { ...SERVICE, key: null },
    { ...SERVICE, kye: 'typing mistake' },
  ];

  for (const row of wrongRows) {
    assert.throws(() => Service.rowSchema.parse(row), z.ZodError);
  }
});

test('a property that is missing is null', () => {
  assert.deepEqual(DependsOn.rowSchema.parse({ since: null }), { since: null });
});

test('the names of the properties can be asked for', () => {
  assert.deepEqual(DependsOn.propertyNames, ['since']);
});

test('a mistake in the schema is found before the database sees it', () => {
  const Team = node('Team', { key: string() });
  const Other = node('Other', { key: string() });
  const ends = { from: Team, to: Team };

  const mistakes = [
    { nodes: [Team, Team] },
    { nodes: [node('_Team', {})] },
    { nodes: [node('Team', { $key: string() })] },
    { nodes: [node('', {})] },
    { nodes: [node('a\nb', {})] },
    { nodes: [node('x'.repeat(257), {})] },
    { nodes: [node('Team', { key: z.string() })] },
    { nodes: [Team], relationships: [relationship('OWNS', { from: Team, to: Other }, {})] },
    { nodes: [Team], relationships: [relationship('OWNS', ends, { a: string({ unique: true }) })] },
  ];

  for (const [number, mistake] of mistakes.entries()) {
    assert.throws(() => defineSchema(mistake), InvalidSchemaError, `mistake ${number}`);
  }
});
