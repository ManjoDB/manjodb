import { InvalidValueError } from './errors.ts';

const SMALLEST_INT = -(2n ** 63n);
const LARGEST_INT = 2n ** 63n - 1n;

/** What a query parameter can be. */
export type Parameter = string | boolean | number | bigint | Float;
export type Parameters = Record<string, Parameter>;

/** What a result can contain. `null` means that the property is missing. */
export type Value = string | boolean | number | bigint | null;
export type Row = Record<string, Value>;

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
      throw new InvalidValueError(`the parameter \`${name}\`: ${(error as Error).message}`);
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

/** Reads a whole row of a result. */
export function decodeRow(row: Record<string, unknown>): Row {
  const decoded: Row = {};

  for (const [name, value] of Object.entries(row)) {
    decoded[name] = decodeValue(value);
  }

  return decoded;
}

/** Reads a value in the form of the protocol. An unknown form is an error, because a guess could be wrong. */
export function decodeValue(value: unknown): Value {
  if (value === null || typeof value === 'string' || typeof value === 'boolean') {
    return value;
  }

  if (typeof value === 'number' && Number.isSafeInteger(value)) {
    return value;
  }

  const int = readOnlyField(value, '$int');
  if (int !== undefined) {
    return decodeInt(int);
  }

  const float = readOnlyField(value, '$float');
  if (float !== undefined) {
    return decodeFloat(float);
  }

  throw new InvalidValueError(`this client does not know such a value: ${JSON.stringify(value)}`);
}

// The protocol writes special numbers as an object with one field, such as { "$int": "5" }.
function readOnlyField(value: unknown, name: string): string | undefined {
  if (typeof value !== 'object' || value === null) {
    return undefined;
  }

  const fields = Object.entries(value);
  if (fields.length !== 1) {
    return undefined;
  }

  const [fieldName, fieldValue] = fields[0]!;
  if (fieldName !== name || typeof fieldValue !== 'string') {
    return undefined;
  }

  return fieldValue;
}

function decodeInt(text: string): number | bigint {
  const isWholeNumber = /^(0|-?[1-9][0-9]*)$/.test(text);
  if (!isWholeNumber) {
    throw new InvalidValueError(`this is not an Int: ${text}`);
  }

  const exactValue = BigInt(text);
  if (exactValue < SMALLEST_INT || exactValue > LARGEST_INT) {
    throw new InvalidValueError(`this Int has more than 64 bits: ${text}`);
  }

  const number = Number(exactValue);
  return Number.isSafeInteger(number) ? number : exactValue;
}

function decodeFloat(text: string): number {
  const number = Number(text);
  if (text.trim() === '' || !Number.isFinite(number)) {
    throw new InvalidValueError(`this is not a Float: ${text}`);
  }

  // ManjoDB has only one zero, and adding 0 turns -0 into it.
  return number + 0;
}
