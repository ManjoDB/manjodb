/** A schema that ManjoDB would refuse. */
export class InvalidSchemaError extends Error {
  override readonly name = 'InvalidSchemaError';
}
