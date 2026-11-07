import type { GameMetadata, LookupQuery } from "./types.ts";

const NOISE = [
  " game of the year edition",
  " goty edition",
  " definitive edition",
  " deluxe edition",
  " complete edition",
  " enhanced edition",
];

/** Mirrors gl_core::normalize_title so client and proxy agree on cache keys. */
export function normalizeTitle(title: string): string {
  let out = "";
  for (const c of title.toLowerCase()) {
    if (/[\p{L}\p{N}]/u.test(c)) out += c;
    else if (/\s/.test(c) || c === "-" || c === ":") {
      if (out !== "" && !out.endsWith(" ")) out += " ";
    }
  }
  for (const n of NOISE) if (out.endsWith(n)) out = out.slice(0, -n.length);
  return out.trim();
}

function tokens(s: string): Set<string> {
  return new Set(normalizeTitle(s).split(" ").filter(Boolean));
}

export const MIN_SCORE = 0.75;

export function score(q: LookupQuery, c: Pick<GameMetadata, "name" | "release_year">): number {
  let s: number;
  if (normalizeTitle(q.title) === normalizeTitle(c.name)) s = 1;
  else {
    const a = tokens(q.title);
    const b = tokens(c.name);
    let inter = 0;
    for (const t of a) if (b.has(t)) inter++;
    const union = a.size + b.size - inter;
    s = union === 0 ? 0 : inter / union;
  }
  if (q.year !== undefined && c.release_year !== null) {
    s += Math.abs(q.year - c.release_year) <= 1 ? 0.05 : -0.2;
  }
  return s;
}

/** Candidates arrive in IGDB relevance order; ties keep the earlier one. */
export function pickBest(q: LookupQuery, candidates: GameMetadata[]): GameMetadata | null {
  let best: GameMetadata | null = null;
  let bestScore = -Infinity;
  for (const c of candidates) {
    const s = score(q, c);
    if (s >= MIN_SCORE && s > bestScore) {
      best = c;
      bestScore = s;
    }
  }
  return best;
}
