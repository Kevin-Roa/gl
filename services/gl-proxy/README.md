# gl-proxy

Cloudflare Worker that fronts IGDB and SteamGridDB for the launcher, so the app ships no API secrets.

## API (all JSON, versioned)

| Endpoint | Purpose |
| --- | --- |
| `POST /v1/games/lookup` | Body `{titles:[{title, year?, platform_ids?:[{provider,id}]}]}` (1..50). Returns `{results:[GameMetadata\|null,...]}` in request order. |
| `GET /v1/art/:igdb_id` | `{heroes, logos, grids, screenshots}` as URLs through the image route. |
| `GET /v1/img/:key?w=&h=` | Cached image. `key` is the base64url of an allowed upstream URL (IGDB or SteamGridDB hosts only). `w`/`h` (16..2048) are downscale hints. |
| `GET /health` | Liveness. |

`GameMetadata`: `igdb_id, name, summary, genres, developers, publishers, release_year, rating (0..100), cover_url, hero_url, screenshots[]`.

CORS is off: the desktop app is not a browser. Cross-origin browser calls are not supported.

## How it works

- IGDB token (Twitch client credentials) is cached in KV and refreshed 5 minutes before expiry, or on a 401.
- Lookups use IGDB `multiquery` (10 sub-queries per call). A Steam id is tried first (`external_games`), with a title search fallback; title candidates are scored by normalized-title token overlap and year.
- A Durable Object (`IgdbGate`) hands out request slots so IGDB sees at most 4 req/s across all Worker instances. If the queue would exceed 8 s the request fails with 503.
- JSON results are cached in KV with stale-while-revalidate: lookups fresh 14 d (misses 2 d), art fresh 7 d, served stale up to 90 d while refreshed in the background.
- Images are stored in R2 per (url, w, h). IGDB images are downscaled by choosing a smaller IGDB size token; other hosts use Cloudflare Image Resizing when the zone has it enabled (otherwise the original is stored).
- Per-client limit: `RATE_LIMIT_PER_MIN` (default 120 cost units/min; a lookup costs 1 + titles/10). Counters live in KV, so limiting is approximate under concurrency.

## Deploy

```sh
cd services/gl-proxy
npm install
npx wrangler kv namespace create CACHE        # paste the id into wrangler.toml
npx wrangler r2 bucket create gl-proxy-images
npx wrangler secret put TWITCH_CLIENT_ID
npx wrangler secret put TWITCH_CLIENT_SECRET
npx wrangler secret put SGDB_KEY
npx wrangler deploy
```

Get Twitch credentials at dev.twitch.tv (register an application), and a key from steamgriddb.com preferences. Local dev: put the three secrets in `.dev.vars` (gitignored) and run `npx wrangler dev`.

Tests (pure modules, no install needed on Node 22.18+/24+): `npm test`. Type check: `npm run typecheck`.

## Privacy

- The client sends only game titles, optional release years, and store ids for those titles. Never a library listing as such, account names, tokens, or playtime. Requests are batched, so a batch may contain many titles, but nothing links them to a person.
- IP addresses are used only for rate limiting: hashed with the current day (SHA-256), truncated, stored in KV for about two minutes. The raw IP is never stored or logged, and the Worker logs no request data (errors log only the error class). Keep Workers Logs and Logpush disabled (`observability.enabled = false`).
- Twitch and SteamGridDB credentials exist only as Worker secrets and are never sent to clients.

## Before launch

Check IGDB/Twitch and SteamGridDB terms on caching and redistribution of their data and images (see docs/PLAN.md section 6).
