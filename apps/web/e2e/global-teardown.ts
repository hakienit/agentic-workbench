// Stops the two servers, dumps the e2e database for the seed scan (5A-64), drops it.
// The launcher lives in global-setup.ts so that a failed setup can clean up after itself.
import { shutdown } from "./global-setup";

export default async function globalTeardown(): Promise<void> {
  await shutdown({ dump: true });
}
