import type { Server } from 'node:http';

/** Finds the port that the system has chosen for a server. */
export function findPort(server: Server): number {
  const address = server.address();
  if (address === null || typeof address === 'string') {
    throw new Error('the server is not listening on a port');
  }

  return address.port;
}
