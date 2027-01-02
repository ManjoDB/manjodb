import { float, type Parameter, type Parameters } from '../../src/index.ts';

/** The shared examples have a value that no program can give to the client. */
export class NotExpressibleError extends Error {
  override readonly name = 'NotExpressibleError';
}

/** Turns a value of a shared example into what a program would give to the client. */
export function toParameter(value: unknown): Parameter {
  if (typeof value === 'string' || typeof value === 'boolean') {
    return value;
  }

  if (typeof value === 'number' && Number.isSafeInteger(value)) {
    return value;
  }

  const { $int: int, $float: floatText } = Object(value);
  if (typeof int === 'string' && /^-?\d+$/.test(int)) {
    return BigInt(int);
  }

  if (typeof floatText === 'string') {
    return float(Number(floatText));
  }

  throw new NotExpressibleError(JSON.stringify(value));
}

/** Turns all parameters of a shared example into what a program would give to the client. */
export function toParameters(values: Record<string, unknown> = {}): Parameters {
  if (Array.isArray(values)) {
    throw new NotExpressibleError('parameters are not a list');
  }

  const parameters: Parameters = {};
  for (const [name, value] of Object.entries(values)) {
    parameters[name] = toParameter(value);
  }

  return parameters;
}

/** Tells whether a shared example can be sent with the client at all. */
export function isExpressible(convert: () => unknown): boolean {
  try {
    convert();
    return true;
  } catch (error) {
    if (error instanceof NotExpressibleError) {
      return false;
    }

    throw error;
  }
}
