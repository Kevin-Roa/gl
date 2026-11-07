import { STEAM_SOURCE, buildMultiquery, idQuery, imageUrl, parseMultiquery } from "./apicalypse.ts";
import { MAX_GATE_WAIT_MS, reserveSlot } from "./limits.ts";
import type { ArtOptions, Env } from "./types.ts";

type Json = any; // eslint-disable-line @typescript-eslint/no-explicit-any

export class UpstreamError extends Error {
  status: number;
  constructor(message: string, status: number) {
    super(message);
    this.status = status;
  }
}

const TOKEN_KEY = "igdb:token";
const TOKEN_MARGIN_MS = 5 * 60_000;
const ART_LIMIT = 12;

/** Durable Object that serialises IGDB request slots (4 req/s across all isolates). */
export class IgdbGate {
  private nextFree = 0;
  async fetch(): Promise<Response> {
    const r = reserveSlot(this.nextFree, Date.now());
    if (r.waitMs > MAX_GATE_WAIT_MS) return Response.json({ waitMs: r.waitMs, busy: true });
    this.nextFree = r.nextFree;
    return Response.json({ waitMs: r.waitMs, busy: false });
  }
}

async function acquireSlot(env: Env): Promise<void> {
  const gate = env.IGDB_GATE.get(env.IGDB_GATE.idFromName("global"));
  const { waitMs, busy } = (await (await gate.fetch("https://gate/reserve")).json()) as { waitMs: number; busy: boolean };
  if (busy) throw new UpstreamError("metadata service busy", 503);
  if (waitMs > 0) await new Promise((r) => setTimeout(r, waitMs));
}

async function getToken(env: Env, force: boolean): Promise<string> {
  if (!force) {
    const t = (await env.CACHE.get(TOKEN_KEY, "json")) as { token: string; expiresAt: number } | null;
    if (t && t.expiresAt - TOKEN_MARGIN_MS > Date.now()) return t.token;
  }
  const url =
    "https://id.twitch.tv/oauth2/token?grant_type=client_credentials" +
    `&client_id=${encodeURIComponent(env.TWITCH_CLIENT_ID)}&client_secret=${encodeURIComponent(env.TWITCH_CLIENT_SECRET)}`;
  const res = await fetch(url, { method: "POST" });
  if (!res.ok) throw new UpstreamError("twitch auth failed", 502);
  const body = (await res.json()) as { access_token: string; expires_in: number };
  const expiresAt = Date.now() + body.expires_in * 1000;
  await env.CACHE.put(TOKEN_KEY, JSON.stringify({ token: body.access_token, expiresAt }), {
    expirationTtl: Math.max(60, body.expires_in - 60),
  });
  return body.access_token;
}

export async function igdbPost(env: Env, endpoint: string, body: string): Promise<Json> {
  for (let attempt = 0; attempt < 2; attempt++) {
    const token = await getToken(env, attempt === 1);
    await acquireSlot(env);
    const res = await fetch(`https://api.igdb.com/v4/${endpoint}`, {
      method: "POST",
      headers: { "Client-ID": env.TWITCH_CLIENT_ID, Authorization: `Bearer ${token}`, Accept: "application/json" },
      body,
    });
    if (res.status === 401 && attempt === 0) continue;
    if (res.status === 429) throw new UpstreamError("metadata service busy", 503);
    if (!res.ok) throw new UpstreamError(`igdb ${res.status}`, 502);
    return res.json();
  }
  throw new UpstreamError("igdb auth failed", 502);
}

export async function igdbMulti(env: Env, queries: string[]): Promise<Json[][]> {
  return parseMultiquery(await igdbPost(env, "multiquery", buildMultiquery(queries)), queries.length);
}

async function sgdbGet(env: Env, path: string): Promise<Json | null> {
  const res = await fetch(`https://www.steamgriddb.com/api/v2/${path}`, {
    headers: { Authorization: `Bearer ${env.SGDB_KEY}` },
  });
  if (res.status === 404) return null;
  if (!res.ok) throw new UpstreamError(`steamgriddb ${res.status}`, 502);
  return res.json();
}

async function sgdbUrls(env: Env, kind: string, gameId: number): Promise<string[]> {
  const v = await sgdbGet(env, `${kind}/game/${gameId}`);
  const data: Json[] = Array.isArray(v?.data) ? v.data : [];
  return data.map((x) => x?.url).filter((u): u is string => typeof u === "string").slice(0, ART_LIMIT);
}

/** Art with upstream (not yet proxied) URLs; null when IGDB does not know the id. */
export async function fetchArt(env: Env, igdbId: number): Promise<ArtOptions | null> {
  const games = await igdbPost(env, "games", idQuery(igdbId));
  const game = Array.isArray(games) ? games[0] : null;
  if (!game) return null;
  const art: ArtOptions = {
    heroes: [],
    logos: [],
    grids: [],
    screenshots: (game.screenshots ?? [])
      .map((s: Json) => s?.image_id)
      .filter((id: unknown): id is string => typeof id === "string")
      .slice(0, ART_LIMIT)
      .map((id: string) => imageUrl("screenshot_big", id)),
  };
  const steamUid: string | undefined = (game.external_games ?? []).find(
    (e: Json) => e?.external_game_source === STEAM_SOURCE,
  )?.uid;
  let sgdbId: number | null = null;
  if (steamUid && /^\d+$/.test(steamUid)) sgdbId = (await sgdbGet(env, `games/steam/${steamUid}`))?.data?.id ?? null;
  if (sgdbId === null && typeof game.name === "string") {
    const found = await sgdbGet(env, `search/autocomplete/${encodeURIComponent(game.name)}`);
    sgdbId = found?.data?.[0]?.id ?? null;
  }
  if (sgdbId !== null) {
    [art.heroes, art.logos, art.grids] = await Promise.all([
      sgdbUrls(env, "heroes", sgdbId),
      sgdbUrls(env, "logos", sgdbId),
      sgdbUrls(env, "grids", sgdbId),
    ]);
  }
  return art;
}
