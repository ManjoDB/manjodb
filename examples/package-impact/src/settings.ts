import { z } from 'zod';

const settingsSchema = z.object({
  /** Another ManjoDB program than the one that was built last. */
  MANJO_PROGRAM: z.string().min(1).optional(),
  /** Where PostgreSQL is, for the comparison. */
  POSTGRES_URL: z.url().optional(),
});

/** What the person who starts a program can choose. */
export const settings = settingsSchema.parse(process.env);
