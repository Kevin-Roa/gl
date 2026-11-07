import type { LookupQuery } from "./types.ts";

export const MAX_BODY_BYTES = 64 * 1024;
export const MAX_TITLES = 50;
const MAX_TITLE = 200;
const MAX_IDS = 5;

export type Parsed<T> = { ok: true; value: T } | { ok: false; error: string };

const fail = (error: string): { ok: false; error: string } => ({ ok: false, error });

export function validateLookup(body: unknown): Parsed<LookupQuery[]> {
  const titles = (body as { titles?: unknown } | null)?.titles;
  if (!Array.isArray(titles)) return fail("titles must be an array");
  if (titles.length === 0 || titles.length > MAX_TITLES) return fail(`titles must have 1..${MAX_TITLES} entries`);
  const out: LookupQuery[] = [];
  for (const t of titles) {
    if (typeof t?.title !== "string") return fail("title must be a string");
    const title = t.title.trim();
    if (title.length > MAX_TITLE) return fail("title too long");
    const q: LookupQuery = { title };
    if (t.year !== undefined && t.year !== null) {
      if (!Number.isInteger(t.year) || t.year < 1950 || t.year > 2100) return fail("invalid year");
      q.year = t.year;
    }
    if (t.platform_ids !== undefined) {
      if (!Array.isArray(t.platform_ids) || t.platform_ids.length > MAX_IDS) return fail("invalid platform_ids");
      q.platform_ids = [];
      for (const p of t.platform_ids) {
        if (typeof p?.provider !== "string" || !/^[a-z0-9_-]{1,32}$/.test(p.provider)) return fail("invalid provider");
        if (typeof p?.id !== "string" || !/^[\w.-]{1,64}$/.test(p.id)) return fail("invalid platform id");
        q.platform_ids.push({ provider: p.provider, id: p.id });
      }
    }
    if (title === "" && !q.platform_ids?.some((p) => p.provider === "steam")) return fail("empty title");
    out.push(q);
  }
  return { ok: true, value: out };
}

export function parseIgdbId(raw: string): number | null {
  return /^\d{1,10}$/.test(raw) && Number(raw) > 0 ? Number(raw) : null;
}

export function parseDim(raw: string | null): number | null | "bad" {
  if (raw === null || raw === "") return null;
  if (!/^\d{1,4}$/.test(raw)) return "bad";
  const n = Number(raw);
  return n >= 16 && n <= 2048 ? n : "bad";
}

const IMAGE_HOSTS = ["images.igdb.com"];
const IMAGE_HOST_SUFFIXES = [".steamgriddb.com"];

export function isAllowedImageUrl(raw: string): boolean {
  let u: URL;
  try {
    u = new URL(raw);
  } catch {
    return false;
  }
  if (u.protocol !== "https:" || u.username || u.password || u.port) return false;
  return IMAGE_HOSTS.includes(u.hostname) || IMAGE_HOST_SUFFIXES.some((s) => u.hostname.endsWith(s));
}

export function b64urlEncode(s: string): string {
  let bin = "";
  for (const b of new TextEncoder().encode(s)) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

export function b64urlDecode(s: string): string | null {
  if (!/^[A-Za-z0-9_-]{1,1500}$/.test(s)) return null;
  try {
    const bin = atob(s.replace(/-/g, "+").replace(/_/g, "/"));
    return new TextDecoder("utf-8", { fatal: true }).decode(Uint8Array.from(bin, (c) => c.charCodeAt(0)));
  } catch {
    return null;
  }
}

/** Map a width hint to the closest IGDB size token that is not smaller. */
export function pickIgdbSize(w: number): string {
  if (w <= 90) return "cover_small";
  if (w <= 264) return "cover_big";
  if (w <= 569) return "screenshot_med";
  if (w <= 889) return "screenshot_big";
  if (w <= 1280) return "720p";
  return "1080p";
}

export function resizeIgdbUrl(url: string, w: number | null): string {
  if (w === null) return url;
  return url.replace(/\/t_[a-z0-9_]+\//, `/t_${pickIgdbSize(w)}/`);
}

export const MAX_IMAGE_BYTES = 10 * 1024 * 1024;
