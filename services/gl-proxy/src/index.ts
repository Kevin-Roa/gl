import { runLookup } from "./apicalypse.ts";
import {
  ART_POLICY,
  FOUND_POLICY,
  MISSING_POLICY,
  artKey,
  classify,
  imageObjectKey,
  kvTtlSeconds,
  lookupKey,
  type Entry,
  type Policy,
} from "./cachekeys.ts";
import { decide, rateKey, RATE_WINDOW_SEC } from "./limits.ts";
import type { ArtOptions, Ctx, Env, GameMetadata, LookupQuery } from "./types.ts";
import { UpstreamError, fetchArt, igdbMulti } from "./upstream.ts";
import {
  MAX_BODY_BYTES,
  MAX_IMAGE_BYTES,
  b64urlDecode,
  b64urlEncode,
  isAllowedImageUrl,
  parseDim,
  parseIgdbId,
  resizeIgdbUrl,
  validateLookup,
} from "./validate.ts";

export { IgdbGate } from "./upstream.ts";

const BASE_HEADERS = { "X-Content-Type-Options": "nosniff", "Cache-Control": "no-store" };

function json(body: unknown, status = 200, extra: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json", ...BASE_HEADERS, ...extra },
  });
}

const err = (status: number, message: string, extra: Record<string, string> = {}): Response =>
  json({ error: message }, status, extra);

const viaProxy = (origin: string, url: string | null): string | null =>
  url === null ? null : `${origin}/v1/img/${b64urlEncode(url)}`;

async function checkRate(request: Request, env: Env, cost: number): Promise<Response | null> {
  const limit = Number(env.RATE_LIMIT_PER_MIN) || 120;
  const ip = request.headers.get("CF-Connecting-IP") ?? "unknown";
  const key = await rateKey(ip, Date.now());
  const current = Number(await env.CACHE.get(key, "json")) || 0;
  const d = decide(current, cost, limit);
  if (!d.allowed) return err(429, "rate limited", { "Retry-After": String(RATE_WINDOW_SEC) });
  await env.CACHE.put(key, String(d.next), { expirationTtl: RATE_WINDOW_SEC * 2 });
  return null;
}

async function readEntry<T>(env: Env, key: string): Promise<Entry<T> | null> {
  const e = (await env.CACHE.get(key, "json")) as Entry<T> | null;
  return e && typeof e.at === "number" ? e : null;
}

function lookupPolicy(v: GameMetadata | null): Policy {
  return v ? FOUND_POLICY : MISSING_POLICY;
}

function publicMeta(m: GameMetadata | null, origin: string): GameMetadata | null {
  if (!m) return null;
  return {
    ...m,
    cover_url: viaProxy(origin, m.cover_url),
    hero_url: viaProxy(origin, m.hero_url),
    screenshots: m.screenshots.map((s) => viaProxy(origin, s) as string),
  };
}

async function fetchAndStore(env: Env, queries: LookupQuery[], keys: string[]): Promise<(GameMetadata | null)[]> {
  const results = await runLookup(queries, (qs) => igdbMulti(env, qs));
  await Promise.all(
    results.map((r, i) =>
      env.CACHE.put(keys[i], JSON.stringify({ at: Date.now(), v: r } satisfies Entry<GameMetadata | null>), {
        expirationTtl: kvTtlSeconds(lookupPolicy(r)),
      }),
    ),
  );
  return results;
}

async function handleLookup(request: Request, env: Env, ctx: Ctx, origin: string): Promise<Response> {
  if (Number(request.headers.get("Content-Length") ?? 0) > MAX_BODY_BYTES) return err(413, "body too large");
  const text = await request.text();
  if (text.length > MAX_BODY_BYTES) return err(413, "body too large");
  let body: unknown;
  try {
    body = JSON.parse(text);
  } catch {
    return err(400, "invalid json");
  }
  const parsed = validateLookup(body);
  if (!parsed.ok) return err(400, parsed.error);
  const queries = parsed.value;

  const limited = await checkRate(request, env, 1 + Math.ceil(queries.length / 10));
  if (limited) return limited;

  // Dedupe by cache key so repeated titles cost one upstream query.
  const keys = queries.map(lookupKey);
  const unique = [...new Set(keys)];
  const firstIdx = unique.map((k) => keys.indexOf(k));
  const now = Date.now();
  const entries = await Promise.all(unique.map((k) => readEntry<GameMetadata | null>(env, k)));
  const values = new Map<string, GameMetadata | null>();
  const missing: number[] = [];
  const stale: number[] = [];
  unique.forEach((k, u) => {
    const e = entries[u];
    const state = e ? classify(e.at, now, lookupPolicy(e.v)) : "expired";
    if (e && state !== "expired") values.set(k, e.v);
    if (state === "expired") missing.push(u);
    if (state === "stale") stale.push(u);
  });

  const pick = (idx: number[]) => ({
    q: idx.map((u) => queries[firstIdx[u]]),
    k: idx.map((u) => unique[u]),
  });
  if (missing.length > 0) {
    const { q, k } = pick(missing);
    try {
      const fetched = await fetchAndStore(env, q, k);
      k.forEach((key, i) => values.set(key, fetched[i]));
    } catch (e) {
      if (e instanceof UpstreamError) return err(e.status, e.message);
      throw e;
    }
  }
  if (stale.length > 0) {
    const { q, k } = pick(stale);
    ctx.waitUntil(fetchAndStore(env, q, k).catch(() => undefined));
  }
  return json({ results: keys.map((k) => publicMeta(values.get(k) ?? null, origin)) });
}

async function refreshArt(env: Env, id: number): Promise<ArtOptions | null> {
  const art = await fetchArt(env, id);
  if (art) {
    await env.CACHE.put(artKey(id), JSON.stringify({ at: Date.now(), v: art } satisfies Entry<ArtOptions>), {
      expirationTtl: kvTtlSeconds(ART_POLICY),
    });
  }
  return art;
}

async function handleArt(request: Request, env: Env, ctx: Ctx, origin: string, rawId: string): Promise<Response> {
  const id = parseIgdbId(rawId);
  if (id === null) return err(400, "invalid id");
  const limited = await checkRate(request, env, 2);
  if (limited) return limited;

  const e = await readEntry<ArtOptions>(env, artKey(id));
  const state = e ? classify(e.at, Date.now(), ART_POLICY) : "expired";
  let art: ArtOptions | null = e && state !== "expired" ? e.v : null;
  try {
    if (state === "stale") ctx.waitUntil(refreshArt(env, id).catch(() => undefined));
    else if (art === null) art = await refreshArt(env, id);
  } catch (x) {
    if (x instanceof UpstreamError) return err(x.status, x.message);
    throw x;
  }
  if (!art) return err(404, "unknown game");
  const wrap = (list: string[]) => list.map((u) => viaProxy(origin, u) as string);
  return json(
    { heroes: wrap(art.heroes), logos: wrap(art.logos), grids: wrap(art.grids), screenshots: wrap(art.screenshots) },
    200,
    { "Cache-Control": "public, max-age=3600" },
  );
}

const IMAGE_HEADERS = { "Cache-Control": "public, max-age=31536000, immutable", "X-Content-Type-Options": "nosniff" };

async function handleImage(request: Request, env: Env, rawKey: string, params: URLSearchParams): Promise<Response> {
  const source = b64urlDecode(rawKey);
  const w = parseDim(params.get("w"));
  const h = parseDim(params.get("h"));
  if (source === null || !isAllowedImageUrl(source) || w === "bad" || h === "bad") return err(400, "invalid image request");
  const limited = await checkRate(request, env, 1);
  if (limited) return limited;

  const upstream = new URL(source).hostname === "images.igdb.com" ? resizeIgdbUrl(source, w) : source;
  const objKey = imageObjectKey(upstream, w, h);
  const hit = await env.IMAGES.get(objKey);
  if (hit) {
    return new Response(hit.body, {
      headers: { "Content-Type": hit.httpMetadata?.contentType ?? "image/jpeg", ...IMAGE_HEADERS },
    });
  }

  // Non-IGDB hosts: ask Cloudflare Image Resizing for a downscale (a no-op if the zone lacks it).
  const cf = upstream === source && (w !== null || h !== null) ? { image: { width: w ?? undefined, height: h ?? undefined, fit: "scale-down" } } : undefined;
  const res = await fetch(upstream, { cf, redirect: "error" } as RequestInit);
  if (!res.ok) return err(res.status === 404 ? 404 : 502, "image unavailable");
  const type = res.headers.get("Content-Type") ?? "";
  if (!type.startsWith("image/")) return err(502, "image unavailable");
  const data = await res.arrayBuffer();
  if (data.byteLength > MAX_IMAGE_BYTES) return err(502, "image too large");
  await env.IMAGES.put(objKey, data, { httpMetadata: { contentType: type } });
  return new Response(data, { headers: { "Content-Type": type, ...IMAGE_HEADERS } });
}

export default {
  async fetch(request: Request, env: Env, ctx: Ctx): Promise<Response> {
    const url = new URL(request.url);
    const path = url.pathname;
    try {
      if (path === "/health" && request.method === "GET") return json({ ok: true });
      if (path === "/v1/games/lookup") {
        return request.method === "POST" ? await handleLookup(request, env, ctx, url.origin) : err(405, "method not allowed", { Allow: "POST" });
      }
      const art = /^\/v1\/art\/([^/]+)$/.exec(path);
      if (art) return request.method === "GET" ? await handleArt(request, env, ctx, url.origin, art[1]) : err(405, "method not allowed", { Allow: "GET" });
      const img = /^\/v1\/img\/([^/]+)$/.exec(path);
      if (img) return request.method === "GET" ? await handleImage(request, env, img[1], url.searchParams) : err(405, "method not allowed", { Allow: "GET" });
      return err(404, "not found");
    } catch (e) {
      // Deliberately log nothing identifying; only the error class.
      console.error("unhandled", e instanceof Error ? e.name : "unknown");
      return err(500, "internal error");
    }
  },
};
