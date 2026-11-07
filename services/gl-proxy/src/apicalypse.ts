import { pickBest } from "./normalize.ts";
import type { GameMetadata, LookupQuery } from "./types.ts";

export const GAME_FIELDS =
  "name,summary,genres.name,involved_companies.developer,involved_companies.publisher," +
  "involved_companies.company.name,first_release_date,total_rating,cover.image_id,artworks.image_id,screenshots.image_id";
export const STEAM_SOURCE = 1;
export const MULTIQUERY_MAX = 10;

type Json = any; // eslint-disable-line @typescript-eslint/no-explicit-any

export function escapeApicalypse(s: string): string {
  return s.replace(/[\u0000-\u001f\u007f]/g, "").replace(/["\\]/g, "\\$&");
}

export function steamId(q: LookupQuery): string | null {
  const p = q.platform_ids?.find((x) => x.provider === "steam" && /^\d{1,12}$/.test(x.id));
  return p ? p.id : null;
}

export function titleQuery(title: string): string {
  return `search "${escapeApicalypse(title)}"; fields ${GAME_FIELDS}; limit 8;`;
}

export function buildGameQuery(q: LookupQuery): string {
  const uid = steamId(q);
  if (uid === null) return titleQuery(q.title);
  return `fields ${GAME_FIELDS}; where external_games.uid = "${uid}" & external_games.external_game_source = ${STEAM_SOURCE}; limit 1;`;
}

export function idQuery(igdbId: number): string {
  return `fields name,screenshots.image_id,external_games.uid,external_games.external_game_source; where id = ${Math.trunc(igdbId)}; limit 1;`;
}

export function buildMultiquery(queries: string[]): string {
  return queries.map((q, i) => `query games "q${i}" { ${q} };`).join("\n");
}

export function parseMultiquery(body: Json, n: number): Json[][] {
  const out: Json[][] = Array.from({ length: n }, () => []);
  if (!Array.isArray(body)) throw new Error("multiquery: expected array");
  for (const item of body) {
    const m = /^q(\d+)$/.exec(String(item?.name));
    if (m && Array.isArray(item.result) && Number(m[1]) < n) out[Number(m[1])] = item.result;
  }
  return out;
}

export function imageUrl(size: string, imageId: string): string {
  return `https://images.igdb.com/igdb/image/upload/t_${size}/${imageId}.jpg`;
}

export function mapGame(v: Json): GameMetadata | null {
  if (typeof v?.id !== "number" || typeof v?.name !== "string") return null;
  const names = (a: Json): string[] => (Array.isArray(a) ? a.map((x) => x?.name).filter((n) => typeof n === "string") : []);
  const ids = (a: Json): string[] => (Array.isArray(a) ? a.map((x) => x?.image_id).filter((n) => typeof n === "string") : []);
  const companies = (flag: string): string[] => {
    const all = Array.isArray(v.involved_companies) ? v.involved_companies : [];
    const n = all.filter((c: Json) => c?.[flag] === true).map((c: Json) => c?.company?.name);
    return [...new Set<string>(n.filter((x: unknown) => typeof x === "string"))];
  };
  const art = ids(v.artworks)[0];
  return {
    igdb_id: v.id,
    name: v.name,
    summary: typeof v.summary === "string" ? v.summary : null,
    genres: names(v.genres),
    developers: companies("developer"),
    publishers: companies("publisher"),
    release_year: typeof v.first_release_date === "number" ? new Date(v.first_release_date * 1000).getUTCFullYear() : null,
    rating: typeof v.total_rating === "number" ? Math.round(v.total_rating) : null,
    cover_url: typeof v.cover?.image_id === "string" ? imageUrl("cover_big", v.cover.image_id) : null,
    hero_url: art ? imageUrl("1080p", art) : null,
    screenshots: ids(v.screenshots).slice(0, 8).map((id) => imageUrl("screenshot_big", id)),
  };
}

export type MultiExec = (queries: string[]) => Promise<Json[][]>;

/** Id queries first, then a title fallback for id misses. `exec` gets at most MULTIQUERY_MAX queries. */
export async function runLookup(queries: LookupQuery[], exec: MultiExec): Promise<(GameMetadata | null)[]> {
  const run = async (qs: string[]): Promise<Json[][]> => {
    const all: Json[][] = [];
    for (let i = 0; i < qs.length; i += MULTIQUERY_MAX) all.push(...(await exec(qs.slice(i, i + MULTIQUERY_MAX))));
    return all;
  };
  const resolve = (q: LookupQuery, raw: Json[], byId: boolean): GameMetadata | null => {
    const games = raw.map(mapGame).filter((g): g is GameMetadata => g !== null);
    return byId ? (games[0] ?? null) : pickBest(q, games);
  };

  const out: (GameMetadata | null)[] = queries.map(() => null);
  const valid = queries.map((q, i) => i).filter((i) => queries[i].title.trim() !== "" || steamId(queries[i]) !== null);
  const raw = await run(valid.map((i) => buildGameQuery(queries[i])));
  const retry: number[] = [];
  valid.forEach((i, k) => {
    const byId = steamId(queries[i]) !== null;
    out[i] = resolve(queries[i], raw[k], byId);
    if (out[i] === null && byId && queries[i].title.trim() !== "") retry.push(i);
  });
  if (retry.length > 0) {
    const raw2 = await run(retry.map((i) => titleQuery(queries[i].title)));
    retry.forEach((i, k) => {
      out[i] = resolve(queries[i], raw2[k], false);
    });
  }
  return out;
}
