import { z } from 'zod';
import { InvalidValueError } from './errors.ts';

const SMALLEST_INT = -(2n ** 63n);
const LARGEST_INT = 2n ** 63n - 1n;

/** What a query parameter can be. */
export type Parameter = string | boolean | number | bigint | Float;
export type Parameters = Record<string, Parameter>;

// The protocol writes special numbers as an object with one field, such as { "$int": "5" }.
const intSchema = z
  .strictObject({ $int: z.string().regex(/^(0|-?[1-9][0-9]*)$/) })
  .transform((value) => BigInt(value.$int))
  .pipe(z.int64())
  .transform(useNumberIfExact);

const floatSchema = z
  .strictObject({ $float: z.string().trim().min(1) })
  .transform((value) => Number(value.$float))
  .pipe(z.number())
  .transform(removeNegativeZero);

/** Reads a value of a result. An unknown form is an error, because a guess could be wrong. */
export const valueSchema = z.union([
  z.null(),
  z.string(),
  z.boolean(),
  z.int(),
  intSchema,
  floatSchema,
]);

/** Reads a row of a result. */
export const rowSchema = z.record(z.string(), valueSchema);

/** What a result can contain. `null` means that the property is missing. */
export type Value = z.output<typeof valueSchema>;
export type Row = z.output<typeof rowSchema>;

function useNumberIfExact(value: bigint): number | bigint {
  const number = Number(value);

  return Number.isSafeInteger(number) ? number : value;
}

// ManjoDB has only one zero, and adding 0 turns -0 into it.
function removeNegativeZero(value: number): number {
  return value + 0;
}

/** A number with a decimal point, because JavaScript cannot tell 1.0 from 1. */
export class Float {
  readonly value: number;

  constructor(value: number) {
    if (!Number.isFinite(value)) {
      throw new InvalidValueError('ManjoDB has no NaN and no Infinity');
    }

    this.value = value;
  }
}

/** Sends a whole number as a Float: `float(1)` is 1.0, and `1` alone is an Int. */
export function float(value: number): Float {
  return new Float(value);
}

/** Writes all parameters in the form of the protocol, and names the one that is wrong. */
export function encodeParameters(parameters: Parameters): Record<string, unknown> {
  const encoded: Record<string, unknown> = {};

  for (const [name, value] of Object.entries(parameters)) {
    try {
      encoded[name] = encodeValue(value);
    } catch (error) {
      throw new InvalidValueError(`the parameter \`${name}\` cannot be sent`, { cause: error });
    }
  }

  return encoded;
}

/** Writes a value in the form of the protocol, and refuses to lose a digit. */
export function encodeValue(value: unknown): unknown {
  if (typeof value === 'string' || typeof value === 'boolean') {
    return value;
  }

  if (typeof value === 'bigint') {
    return encodeBigInt(value);
  }

  if (typeof value === 'number') {
    return encodeNumber(value);
  }

  if (value instanceof Float) {
    return encodeFloat(value);
  }

  throw new InvalidValueError('a value is a string, a boolean, a number, a bigint, or a float()');
}

function encodeBigInt(value: bigint): unknown {
  if (value < SMALLEST_INT || value > LARGEST_INT) {
    throw new InvalidValueError('an Int has at most 64 bits');
  }

  return { $int: String(value) };
}

function encodeNumber(value: number): unknown {
  if (Number.isSafeInteger(value)) {
    return value;
  }

  if (Number.isInteger(value)) {
    throw new InvalidValueError(
      `${value} may have lost digits: use a bigint for an Int, or float() for a Float`,
    );
  }

  return encodeFloat(new Float(value));
}

function encodeFloat(float: Float): unknown {
  const text = String(float.value);
  const looksLikeAnInt = !text.includes('.') && !text.includes('e');

  return { $float: looksLikeAnInt ? `${text}.0` : text };
}
