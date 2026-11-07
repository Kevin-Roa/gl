import assert from "node:assert/strict";
import { test } from "node:test";
import {
  buildGameQuery,
  buildMultiquery,
  escapeApicalypse,
  mapGame,
  parseMultiquery,
  runLookup,
  titleQuery,
} from "../src/apicalypse.ts";
import { classify, fnv64, imageObjectKey, lookupKey } from "../src/cachekeys.ts";
import { decide, rateKey, reserveSlot } from "../src/limits.ts";
import { normalizeTitle, pickBest } from "../src/normalize.ts";
import type { GameMetadata } from "../src/types.ts";
import {
  b64urlDecode,
  b64urlEncode,
  isAllowedImageUrl,
  parseDim,
  resizeIgdbUrl,
  validateLookup,
} from "../src/validate.ts";

const game = (id: number, name: string, year: number | null = null): GameMetadata => ({
  igdb_id: id, name, summary: null, genres: [], developers: [], publishers: [],
  release_year: year, rating: null, cover_url: null, hero_url: null, screenshots: [],
});

test("normalizeTitle matches the Rust implementation", () => {
  assert.equal(normalizeTitle("The Witcher 3: Wild Hunt - Definitive Edition"), "the witcher 3 wild hunt");
  assert.equal(normalizeTitle("  Half-Life™ 2 "), "half life 2");
});

test("pickBest prefers exact match, uses year, rejects weak matches", () => {
  const witcher = [game(1, "The Witcher 3: Wild Hunt - Blood and Wine"), game(2, "The Witcher 3: Wild Hunt")];
  assert.equal(pickBest({ title: "The Witcher 3: Wild Hunt - Definitive Edition" }, witcher)?.igdb_id, 2);
  assert.equal(pickBest({ title: "Doom" }, [game(1, "Doom Eternal")]), null);
  assert.equal(pickBest({ title: "DOOM", year: 1993 }, [game(1, "Doom", 2016), game(2, "Doom", 1993)])?.igdb_id, 2);
});

test("apicalypse escaping and queries", () => {
  assert.equal(escapeApicalypse('a "b" \\ c\n'), 'a \\"b\\" \\\\ c');
  assert.match(titleQuery('Say "hi"'), /^search "Say \\"hi\\"";/);
  const byId = buildGameQuery({ title: "Portal", platform_ids: [{ provider: "steam", id: "400" }] });
  assert.match(byId, /external_games\.uid = "400"/);
  const injected = buildGameQuery({ title: "Portal", platform_ids: [{ provider: "steam", id: '4" | x' }] });
  assert.match(injected, /^search/);
});

test("multiquery build and parse", () => {
  const text = buildMultiquery(['search "a";', 'search "b";']);
  assert.match(text, /query games "q1" \{ search "b"; \};/);
  const r = parseMultiquery([{ name: "q1", result: [{ id: 2 }] }, { name: "q0", result: [{ id: 1 }] }], 3);
  assert.equal(r[0][0].id, 1);
  assert.equal(r[1][0].id, 2);
  assert.deepEqual(r[2], []);
});

test("mapGame maps and dedupes fields", () => {
  const m = mapGame({
    id: 113112, name: "Hades", summary: "Escape.",
    genres: [{ name: "Roguelike" }],
    involved_companies: [
      { developer: true, publisher: false, company: { name: "Supergiant Games" } },
      { developer: true, publisher: true, company: { name: "Supergiant Games" } },
    ],
    first_release_date: 1600300800, total_rating: 92.6,
    cover: { image_id: "co1" }, artworks: [{ image_id: "ar1" }], screenshots: [{ image_id: "sc1" }],
  })!;
  assert.deepEqual(m.developers, ["Supergiant Games"]);
  assert.deepEqual(m.publishers, ["Supergiant Games"]);
  assert.equal(m.release_year, 2020);
  assert.equal(m.rating, 93);
  assert.equal(m.cover_url, "https://images.igdb.com/igdb/image/upload/t_cover_big/co1.jpg");
  assert.match(m.hero_url!, /t_1080p\/ar1/);
  assert.equal(mapGame({ name: "no id" }), null);
});

test("runLookup falls back to title search when an id misses", async () => {
  const calls: string[][] = [];
  const hades = { id: 1, name: "Hades" };
  const out = await runLookup(
    [
      { title: "Hades", platform_ids: [{ provider: "steam", id: "1145360" }] },
      { title: "" },
      { title: "Hades" },
    ],
    async (qs) => {
      calls.push(qs);
      return qs.map((q) => (q.startsWith("search") ? [hades] : []));
    },
  );
  assert.equal(out[0]?.igdb_id, 1);
  assert.equal(out[1], null);
  assert.equal(out[2]?.igdb_id, 1);
  assert.deepEqual(calls.map((c) => c.length), [2, 1]);
});

test("runLookup splits into batches of 10", async () => {
  const sizes: number[] = [];
  await runLookup(Array.from({ length: 25 }, (_, i) => ({ title: `g${i}` })), async (qs) => {
    sizes.push(qs.length);
    return qs.map(() => []);
  });
  assert.deepEqual(sizes, [10, 10, 5]);
});

test("cache keys are stable and normalized", () => {
  const a = lookupKey({ title: "Hades", platform_ids: [{ provider: "steam", id: "1" }, { provider: "epic", id: "x" }] });
  const b = lookupKey({ title: "  hades ", platform_ids: [{ provider: "epic", id: "x" }, { provider: "steam", id: "1" }] });
  assert.equal(a, b);
  assert.notEqual(lookupKey({ title: "Hades", year: 2020 }), lookupKey({ title: "Hades" }));
  assert.ok(lookupKey({ title: "x".repeat(900) }).length < 100);
  assert.equal(fnv64("a"), fnv64("a"));
  assert.notEqual(imageObjectKey("https://a/1", 100, null), imageObjectKey("https://a/1", 200, null));
});

test("classify implements stale-while-revalidate", () => {
  const p = { freshMs: 100, staleMs: 400 };
  assert.equal(classify(1000, 1050, p), "fresh");
  assert.equal(classify(1000, 1300, p), "stale");
  assert.equal(classify(1000, 1600, p), "expired");
});

test("validateLookup enforces limits", () => {
  assert.equal(validateLookup({}).ok, false);
  assert.equal(validateLookup({ titles: [] }).ok, false);
  assert.equal(validateLookup({ titles: Array.from({ length: 51 }, () => ({ title: "a" })) }).ok, false);
  assert.equal(validateLookup({ titles: [{ title: "a".repeat(201) }] }).ok, false);
  assert.equal(validateLookup({ titles: [{ title: "a", year: 1800 }] }).ok, false);
  assert.equal(validateLookup({ titles: [{ title: "a", platform_ids: [{ provider: "Steam!", id: "1" }] }] }).ok, false);
  assert.equal(validateLookup({ titles: [{ title: "  " }] }).ok, false);
  const ok = validateLookup({ titles: [{ title: " Portal ", year: 2007, platform_ids: [{ provider: "steam", id: "400" }], extra: 1 }] });
  assert.ok(ok.ok && ok.value[0].title === "Portal" && !("extra" in ok.value[0]));
  assert.equal(validateLookup({ titles: [{ title: "", platform_ids: [{ provider: "steam", id: "400" }] }] }).ok, true);
});

test("image url allowlist and key encoding", () => {
  assert.ok(isAllowedImageUrl("https://images.igdb.com/igdb/image/upload/t_cover_big/a.jpg"));
  assert.ok(isAllowedImageUrl("https://cdn2.steamgriddb.com/grid/a.png"));
  assert.ok(!isAllowedImageUrl("http://images.igdb.com/a.jpg"));
  assert.ok(!isAllowedImageUrl("https://evil.com/steamgriddb.com"));
  assert.ok(!isAllowedImageUrl("https://notsteamgriddb.com/a.png"));
  assert.ok(!isAllowedImageUrl("https://images.igdb.com@evil.com/a.png"));
  assert.ok(!isAllowedImageUrl("https://169.254.169.254/"));
  const url = "https://cdn2.steamgriddb.com/grid/é?x=1&y=2";
  assert.equal(b64urlDecode(b64urlEncode(url)), url);
  assert.equal(b64urlDecode("not base64!"), null);
});

test("size hints", () => {
  assert.equal(parseDim(null), null);
  assert.equal(parseDim("300"), 300);
  assert.equal(parseDim("5"), "bad");
  assert.equal(parseDim("99999"), "bad");
  assert.equal(parseDim("abc"), "bad");
  const u = "https://images.igdb.com/igdb/image/upload/t_1080p/ar1.jpg";
  assert.equal(resizeIgdbUrl(u, 200), "https://images.igdb.com/igdb/image/upload/t_cover_big/ar1.jpg");
  assert.equal(resizeIgdbUrl(u, null), u);
});

test("IGDB slot allocator spaces requests at 4 per second", () => {
  let next = 0;
  const waits: number[] = [];
  for (let i = 0; i < 5; i++) {
    const r = reserveSlot(next, 1000);
    waits.push(r.waitMs);
    next = r.nextFree;
  }
  assert.deepEqual(waits, [0, 250, 500, 750, 1000]);
  assert.equal(reserveSlot(next, 10_000).waitMs, 0);
});

test("rate limiting", async () => {
  assert.deepEqual(decide(0, 1, 2), { allowed: true, next: 1 });
  assert.deepEqual(decide(2, 1, 2), { allowed: false, next: 2 });
  const t = Date.UTC(2026, 0, 1, 12, 0, 5);
  const k = await rateKey("203.0.113.9", t);
  assert.ok(!k.includes("203.0.113.9"));
  assert.equal(k, await rateKey("203.0.113.9", t + 10_000));
  assert.notEqual(k, await rateKey("203.0.113.9", t + 120_000));
  assert.notEqual(k, await rateKey("203.0.113.10", t));
  assert.notEqual(await rateKey("203.0.113.9", t), await rateKey("203.0.113.9", t + 86_400_000));
});
