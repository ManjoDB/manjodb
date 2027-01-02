const ID_BYTES = 16;
const TIMESTAMP_HEX_DIGITS = 12;

/**
 * Creates the ID under which a write happens at most once.
 * It is a UUID of version 7: it starts with the time, so that the server can forget old ones.
 */
export function createRequestId(createdAtMs: number = Date.now()): string {
  const timestamp = createdAtMs.toString(16).padStart(TIMESTAMP_HEX_DIGITS, '0');
  const random = createRandomHex();

  return [
    timestamp.slice(0, 8),
    timestamp.slice(8, 12),
    // The UUID standard asks for a 7 here, and for a digit from 8 to b in the next part.
    `7${random.slice(0, 3)}`,
    `8${random.slice(3, 6)}`,
    random.slice(6, 18),
  ].join('-');
}

function createRandomHex(): string {
  const bytes = crypto.getRandomValues(new Uint8Array(ID_BYTES));

  return Array.from(bytes, (byte) => byte.toString(16).padStart(2, '0')).join('');
}
