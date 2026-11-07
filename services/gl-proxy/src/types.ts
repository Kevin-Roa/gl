export interface PlatformId {
  provider: string;
  id: string;
}

export interface LookupQuery {
  title: string;
  year?: number;
  platform_ids?: PlatformId[];
}

export interface GameMetadata {
  igdb_id: number;
  name: string;
  summary: string | null;
  genres: string[];
  developers: string[];
  publishers: string[];
  release_year: number | null;
  rating: number | null;
  cover_url: string | null;
  hero_url: string | null;
  screenshots: string[];
}

export interface ArtOptions {
  heroes: string[];
  logos: string[];
  grids: string[];
  screenshots: string[];
}

// Minimal Cloudflare binding shapes so the code type-checks without workers-types.
export interface KV {
  get(key: string, type: "json"): Promise<unknown>;
  put(key: string, value: string, opts?: { expirationTtl?: number }): Promise<void>;
}

export interface R2Obj {
  body: ReadableStream;
  httpMetadata?: { contentType?: string };
}

export interface R2 {
  get(key: string): Promise<R2Obj | null>;
  put(key: string, value: ArrayBuffer, opts?: { httpMetadata?: { contentType?: string } }): Promise<unknown>;
}

export interface DONamespace {
  idFromName(name: string): unknown;
  get(id: unknown): { fetch(url: string): Promise<Response> };
}

export interface Env {
  CACHE: KV;
  IMAGES: R2;
  IGDB_GATE: DONamespace;
  TWITCH_CLIENT_ID: string;
  TWITCH_CLIENT_SECRET: string;
  SGDB_KEY: string;
  RATE_LIMIT_PER_MIN?: string;
}

export interface Ctx {
  waitUntil(p: Promise<unknown>): void;
}
