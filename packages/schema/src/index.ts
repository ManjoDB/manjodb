/** Describes the data of a ManjoDB database in TypeScript, and gives it types. */
export {
  node,
  relationship,
  type NodeDefinition,
  type RelationshipDefinition,
  type RelationshipEnds,
  type TypeOptions,
} from './definitions.ts';
export { InvalidSchemaError } from './errors.ts';
export {
  boolean,
  choice,
  float,
  int,
  largeInt,
  optional,
  string,
  type PropertyOptions,
} from './properties.ts';
export { defineSchema, type SchemaDefinition, type SchemaDocument } from './schema-document.ts';
