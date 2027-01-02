import { z } from 'zod';

/** One type of nodes. */
export interface NodeDefinition {
  name: string;
  /** Checks the properties of a node, and gives them their type. */
  rowSchema: z.ZodObject<z.ZodRawShape>;
  /** The names of all properties, for the `show` of a search. */
  propertyNames: string[];
  allowsOtherProperties: boolean;
}

/** One type of edges. */
export interface RelationshipDefinition {
  name: string;
  from: NodeDefinition[];
  to: NodeDefinition[];
  /** Checks the properties of an edge, and gives them their type. */
  rowSchema: z.ZodObject<z.ZodRawShape>;
  propertyNames: string[];
  allowsOtherProperties: boolean;
}

export interface TypeOptions {
  /** Stores properties that the schema does not name, too. Otherwise a typing mistake is an error. */
  allowOtherProperties?: boolean;
}

export interface RelationshipEnds extends TypeOptions {
  from: NodeDefinition | NodeDefinition[];
  to: NodeDefinition | NodeDefinition[];
}

/** Describes one type of nodes. */
export function node<Properties extends z.ZodRawShape>(
  name: string,
  properties: Properties,
  options: TypeOptions = {},
) {
  return {
    name,
    rowSchema: z.strictObject(properties),
    propertyNames: Object.keys(properties),
    allowsOtherProperties: options.allowOtherProperties ?? false,
  };
}

/** Describes one type of edges, and which nodes they join. */
export function relationship<Properties extends z.ZodRawShape>(
  name: string,
  ends: RelationshipEnds,
  properties: Properties,
) {
  return {
    name,
    from: makeList(ends.from),
    to: makeList(ends.to),
    rowSchema: z.strictObject(properties),
    propertyNames: Object.keys(properties),
    allowsOtherProperties: ends.allowOtherProperties ?? false,
  };
}

function makeList(nodes: NodeDefinition | NodeDefinition[]): NodeDefinition[] {
  return Array.isArray(nodes) ? nodes : [nodes];
}
