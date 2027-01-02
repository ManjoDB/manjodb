// Values as the protocol writes them (RFC-0005 §2).

/** The ID of a node. It is a text, because a number of JavaScript cannot hold all of them. */
export type NodeId = string & { readonly __id: 'node' };
/** The ID of an edge. */
export type EdgeId = string & { readonly __id: 'edge' };

/**
 * A Float that JavaScript cannot tell from an Int, such as 1.0. Make one with {@link float}.
 * Others, such as 1.5, need no help.
 */
export class Float {
  readonly value: number;
  constructor(value: number) {
    if (!Number.isFinite(value)) throw new TypeError('ManjoDB has no NaN and no Infinity');
    this.value = value;
  }
}
/** Says that a number is a Float: `float(1)` is 1.0, and `1` is an Int. */
export const float = (value: number): Float => new Float(value);

/** What a parameter can be. A property that is missing is no value: leave it out of the document. */
export type Parameter = string | boolean | number | bigint | Float;
export type Parameters = Readonly<Record<string, Parameter>>;

/**
 * What a cell of a result can be. An Int is a `number` if that is exact, and a `bigint` if
 * it is not. `null` is a property that is missing.
 */
export type Value = string | boolean | number | bigint | null;

type Json = null | boolean | number | string | readonly Json[] | { readonly [name: string]: Json };

const LEAST = -(2n ** 63n);
const MOST = 2n ** 63n - 1n;

const spell = (value: number): string => {
  const text = String(value);
  return /[.e]/.test(text) ? text : `${text}.0`;
};

/** A value as it is sent. Nothing is rounded: what does not fit is an error. */
export function encode(value: unknown): Json {
  switch (typeof value) {
    case 'string':
    case 'boolean':
      return value;
    case 'bigint':
      if (value < LEAST || value > MOST) throw new RangeError('an Int has 64 bits');
      return { $int: String(value) };
    case 'number':
      if (Number.isSafeInteger(value)) return Object.is(value, -0) ? 0 : value;
      if (Number.isInteger(value)) {
        throw new RangeError(`${value} may have lost digits already. Use a bigint for an Int, or float() for a Float`);
      }
      return { $float: spell(new Float(value).value) };
    default:
      if (value instanceof Float) return { $float: spell(value.value) };
      throw new TypeError('a value is a string, a boolean, a number, a bigint, or a float()');
  }
}

/** A value as it was received. */
export function decode(json: unknown): Value {
  if (json === null || typeof json === 'string' || typeof json === 'boolean') return json;
  if (typeof json === 'number' && Number.isSafeInteger(json)) return json;
  if (typeof json === 'object') {
    const [[tag, text] = [], ...others] = Object.entries(json);
    if (others.length === 0 && typeof text === 'string') {
      if (tag === '$int' && /^-?\d+$/.test(text)) {
        const exact = BigInt(text);
        const number = Number(exact);
        return Number.isSafeInteger(number) ? number : exact;
      }
      // ManjoDB has one zero, and adding 0 turns -0 into it.
      if (tag === '$float' && Number.isFinite(Number(text))) return Number(text) + 0;
    }
  }
  // A newer server may know more kinds. A guess would be worse than an error.
  throw new TypeError(`this client does not know such a value: ${JSON.stringify(json)}`);
}
