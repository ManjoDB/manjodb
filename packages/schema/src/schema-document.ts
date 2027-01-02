import type { NodeDefinition, RelationshipDefinition } from './definitions.ts';
import { InvalidSchemaError } from './errors.ts';
import { type PropertyDetails, readPropertyDetails } from './properties.ts';

const LONGEST_NAME_BYTES = 256;
const CONTROL_CHARACTER = /\p{Cc}/u;

export interface Endpoint {
  from: string;
  to: string;
}

export interface NodeTypeDocument {
  undeclared?: 'allow';
  properties?: Record<string, PropertyDetails>;
}

export interface RelationshipTypeDocument extends NodeTypeDocument {
  endpoints: Endpoint[];
}

/** The schema in the form that ManjoDB reads (RFC-0003). */
export interface SchemaDocument {
  format: 1;
  nodeTypes: Record<string, NodeTypeDocument>;
  relationshipTypes: Record<string, RelationshipTypeDocument>;
}

export interface SchemaDefinition {
  nodes: NodeDefinition[];
  relationships?: RelationshipDefinition[];
}

/** Puts all types together, and finds mistakes before the database does. */
export function defineSchema(definition: SchemaDefinition): SchemaDocument {
  const relationships = definition.relationships ?? [];
  checkNames(definition.nodes.map((node) => node.name));
  checkNames(relationships.map((relationship) => relationship.name));

  const document: SchemaDocument = { format: 1, nodeTypes: {}, relationshipTypes: {} };
  for (const node of definition.nodes) {
    document.nodeTypes[node.name] = describeType(node);
  }

  for (const relationship of relationships) {
    checkRelationship(relationship, definition.nodes);
    document.relationshipTypes[relationship.name] = {
      endpoints: describeEndpoints(relationship),
      ...describeType(relationship),
    };
  }

  return document;
}

function describeType(type: NodeDefinition | RelationshipDefinition): NodeTypeDocument {
  checkNames(type.propertyNames);

  const properties: Record<string, PropertyDetails> = {};
  for (const [name, property] of Object.entries(type.rowSchema.shape)) {
    properties[name] = readPropertyDetails(property);
  }

  const document: NodeTypeDocument = { properties };
  if (type.allowsOtherProperties) {
    document.undeclared = 'allow';
  }

  return document;
}

// Every kind of node at one end can be joined with every kind at the other.
function describeEndpoints(relationship: RelationshipDefinition): Endpoint[] {
  return relationship.from.flatMap((from) =>
    relationship.to.map((to) => ({ from: from.name, to: to.name })),
  );
}

function checkRelationship(relationship: RelationshipDefinition, nodes: NodeDefinition[]): void {
  for (const end of [...relationship.from, ...relationship.to]) {
    if (!nodes.includes(end)) {
      throw new InvalidSchemaError(
        `\`${relationship.name}\` joins \`${end.name}\`, which is not in \`nodes\``,
      );
    }
  }

  for (const [name, property] of Object.entries(relationship.rowSchema.shape)) {
    const { unique, index } = readPropertyDetails(property);
    if (unique || index) {
      throw new InvalidSchemaError(
        `\`${relationship.name}.${name}\`: only a property of a node can be unique or have an index`,
      );
    }
  }
}

function checkNames(names: string[]): void {
  const knownNames = new Set<string>();

  for (const name of names) {
    if (knownNames.has(name)) {
      throw new InvalidSchemaError(`the name \`${name}\` is used twice`);
    }

    if (!isAllowedName(name)) {
      throw new InvalidSchemaError(
        `\`${name}\` cannot be a name: it has 1 to ${LONGEST_NAME_BYTES} bytes, and does not start with _ or $`,
      );
    }

    knownNames.add(name);
  }
}

function isAllowedName(name: string): boolean {
  const bytes = Buffer.byteLength(name);
  const hasAllowedLength = bytes >= 1 && bytes <= LONGEST_NAME_BYTES;
  const isReserved = name.startsWith('_') || name.startsWith('$');

  return hasAllowedLength && !isReserved && !CONTROL_CHARACTER.test(name);
}
