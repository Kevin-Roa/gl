import { normalizeTitle } from "./normalize.ts";
import type { LookupQuery } from "./types.ts";

/** FNV-1a 64-bit, hex. Only for shortening keys, not security. */
export function fnv64(s: string): string {
  let h = 0xcbf29ce484222325n;
  for (const b of new TextEncoder().encode(s)) {
    h ^= BigInt(b);
    h = (h * 0x100000001b3n) & 0xffffffffffffffffn;
  }
  return h.toString(16).padStart(16, "0");
}

const MAX_KEY = 400;

export function lookupKey(q: LookupQuery): string {
  const ids = (q.platform_ids ?? []).map((p) => `${p.provider}:${p.id}`).sort().join(",");
  const key = `meta:v1:${normalizeTitle(q.title)}:${q.year ?? ""}:${ids}`;
  return key.length <= MAX_KEY ? key : `meta:v1:h:${fnv64(key)}`;
}

export const artKey = (igdbId: number): string => `art:v1:${igdbId}`;

export interface Policy {
  freshMs: number;
  staleMs: number;
}

export type Freshness = "fresh" | "stale" | "expired";

/** Stale-while-revalidate: fresh is served as is, stale is served and refreshed, expired is refetched. */
export function classify(at: number, now: number, p: Policy): Freshness {
  const age = now - at;
  if (age < p.freshMs) return "fresh";
  return age < p.freshMs + p.staleMs ? "stale" : "expired";
}

const DAY = 86_400_000;
export const FOUND_POLICY: Policy = { freshMs: 14 * DAY, staleMs: 76 * DAY };
export const MISSING_POLICY: Policy = { freshMs: 2 * DAY, staleMs: 10 * DAY };
export const ART_POLICY: Policy = { freshMs: 7 * DAY, staleMs: 83 * DAY };

export interface Entry<T> {
  at: number;
  v: T;
}

export function kvTtlSeconds(p: Policy): number {
  return Math.ceil((p.freshMs + p.staleMs) / 1000);
}

export function imageObjectKey(url: string, w: number | null, h: number | null): string {
  return `img/${fnv64(url)}${fnv64(url.split("").reverse().join(""))}/${w ?? 0}x${h ?? 0}`;
}
