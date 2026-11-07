/** Pure helpers for rate limiting and the global IGDB slot allocator. */

export const IGDB_INTERVAL_MS = 250;
export const MAX_GATE_WAIT_MS = 8000;

/** Hand out the next free request slot. `nextFree` is the earliest time the next request may start. */
export function reserveSlot(nextFree: number, now: number, intervalMs = IGDB_INTERVAL_MS): { waitMs: number; nextFree: number } {
  const start = Math.max(nextFree, now);
  return { waitMs: start - now, nextFree: start + intervalMs };
}

export async function sha256Hex(s: string): Promise<string> {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(s));
  return [...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export const RATE_WINDOW_SEC = 60;

/**
 * Per-window key for a client. The IP is hashed together with the day, so the stored identifier
 * cannot be linked across days and the raw address is never persisted.
 */
export async function rateKey(ip: string, nowMs: number, windowSec = RATE_WINDOW_SEC): Promise<string> {
  const day = Math.floor(nowMs / 86_400_000);
  const window = Math.floor(nowMs / 1000 / windowSec);
  return `rl:${(await sha256Hex(`${ip}|${day}`)).slice(0, 24)}:${window}`;
}

export function decide(current: number, cost: number, limit: number): { allowed: boolean; next: number } {
  if (current + cost > limit) return { allowed: false, next: current };
  return { allowed: true, next: current + cost };
}
