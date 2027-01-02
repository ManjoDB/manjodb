import { z } from 'zod';
import { InvalidSchemaError } from './errors.ts';

export type PropertyKind = 'string' | 'int' | 'float' | 'boolean';

/** What the database does with a property, besides storing it. */
export interface PropertyOptions {
  /** No two nodes of the type have the same value. Only for nodes. */
  unique?: boolean;
  /** Makes it fast to find a node by this property. Only for nodes. */
  index?: boolean;
}

/** Everything that the schema document says about a property. */
export interface PropertyDetails extends PropertyOptions {
  kind: PropertyKind;
  optional?: boolean;
}

// A property is a Zod schema. What Zod does not know about it is kept here.
const detailsOfProperty = z.registry<PropertyDetails>();

/** A text. */
export function string(options: PropertyOptions = {}) {
  return z.string().register(detailsOfProperty, { kind: 'string', ...options });
}

/** A text that is one of a few. ManjoDB stores any text, so only your program checks this. */
export function choice<const Choices extends readonly string[]>(
  choices: Choices,
  options: PropertyOptions = {},
) {
  return z.enum(choices).register(detailsOfProperty, { kind: 'string', ...options });
}

/** A whole number that JavaScript can hold exactly. A larger one is an error, and is not rounded. */
export function int(options: PropertyOptions = {}) {
  return z.int().register(detailsOfProperty, { kind: 'int', ...options });
}

/** A whole number of any size that ManjoDB can store. Your program always gets a `bigint`. */
export function largeInt(options: PropertyOptions = {}) {
  const anyInt = z.union([z.int(), z.int64()]).transform((value) => BigInt(value));

  return anyInt.register(detailsOfProperty, { kind: 'int', ...options });
}

/** A number with a decimal point. */
export function float(options: PropertyOptions = {}) {
  return z.number().register(detailsOfProperty, { kind: 'float', ...options });
}

/** True or false. */
export function boolean(options: PropertyOptions = {}) {
  return z.boolean().register(detailsOfProperty, { kind: 'boolean', ...options });
}

/** A property that a node or edge may lack. Your program gets `null` then. */
export function optional<Property extends z.ZodType>(property: Property) {
  const optionalProperty = property.nullable();
  rememberDetails(optionalProperty, { ...readPropertyDetails(property), optional: true });

  return optionalProperty;
}

function rememberDetails(property: z.ZodType, details: PropertyDetails): void {
  property.register(detailsOfProperty, details);
}

/** Finds out what the schema document says about a property. */
export function readPropertyDetails(property: z.core.$ZodType): PropertyDetails {
  const details = detailsOfProperty.get(property);
  if (!details) {
    throw new InvalidSchemaError(
      'a property is made with string(), choice(), int(), largeInt(), float(), or boolean()',
    );
  }

  return details;
}
