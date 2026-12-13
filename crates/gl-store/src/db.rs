use crate::{
    blobs::BlobStore,
    crypto::Key,
    error::{Error, Result},
    types::*,
};
use gl_core::{
    Game, GameId, LaunchSpec, PlaySession, ProviderId, Source, SourceId, normalize_title,
};
use rusqlite::{
    Connection, OptionalExtension, Row, params, params_from_iter,
    types::{Type, Value},
};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
};

const DB_FILE: &str = "library.db";
const BLOB_FILE: &str = "blobs.db";
const WEEK_SECS: i64 = 7 * 24 * 3600;

/// Each entry upgrades the schema by one version (stored in `PRAGMA user_version`).
const MIGRATIONS: &[&str] = &["
    CREATE TABLE games (
        id           TEXT PRIMARY KEY,
        title        TEXT NOT NULL,
        title_norm   TEXT NOT NULL,
        summary      TEXT,
        genres       TEXT NOT NULL DEFAULT '[]',
        developers   TEXT NOT NULL DEFAULT '[]',
        publishers   TEXT NOT NULL DEFAULT '[]',
        release_year INTEGER,
        rating       REAL,
        igdb_id      INTEGER
    );
    CREATE INDEX games_title_norm ON games(title_norm);

    CREATE TABLE game_overrides (
        game_id    TEXT PRIMARY KEY REFERENCES games(id) ON DELETE CASCADE,
        title      TEXT,
        summary    TEXT,
        custom_art TEXT,
        hidden     INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX game_overrides_hidden ON game_overrides(hidden) WHERE hidden = 1;

    CREATE TABLE sources (
        id            TEXT PRIMARY KEY,
        game_id       TEXT NOT NULL REFERENCES games(id) ON DELETE CASCADE,
        provider      TEXT NOT NULL,
        account       TEXT,
        external_id   TEXT NOT NULL,
        install_path  TEXT,
        installed     INTEGER NOT NULL DEFAULT 0,
        launch        TEXT NOT NULL,
        playtime_secs INTEGER NOT NULL DEFAULT 0,
        last_played   INTEGER,
        size_bytes    INTEGER,
        art_url       TEXT
    );
    CREATE INDEX sources_game ON sources(game_id);
    CREATE INDEX sources_provider ON sources(provider, external_id);
    CREATE INDEX sources_installed ON sources(installed, game_id);

    CREATE TABLE play_sessions (
        id         INTEGER PRIMARY KEY,
        game_id    TEXT NOT NULL REFERENCES games(id) ON DELETE CASCADE,
        source_id  TEXT NOT NULL REFERENCES sources(id) ON DELETE CASCADE,
        started_at INTEGER NOT NULL,
        ended_at   INTEGER
    );
    CREATE INDEX play_sessions_game ON play_sessions(game_id, started_at);
    CREATE INDEX play_sessions_started ON play_sessions(started_at);

    CREATE TABLE tags (
        game_id TEXT NOT NULL REFERENCES games(id) ON DELETE CASCADE,
        tag     TEXT NOT NULL COLLATE NOCASE,
        PRIMARY KEY (game_id, tag)
    ) WITHOUT ROWID;
    CREATE INDEX tags_tag ON tags(tag, game_id);

    CREATE TABLE collections (
        id   INTEGER PRIMARY KEY,
        name TEXT NOT NULL UNIQUE COLLATE NOCASE
    );
    CREATE TABLE collection_games (
        collection_id INTEGER NOT NULL REFERENCES collections(id) ON DELETE CASCADE,
        game_id       TEXT NOT NULL REFERENCES games(id) ON DELETE CASCADE,
        PRIMARY KEY (collection_id, game_id)
    ) WITHOUT ROWID;
    CREATE INDEX collection_games_game ON collection_games(game_id);

    CREATE TABLE settings (
        key   TEXT PRIMARY KEY,
        value TEXT NOT NULL
    ) WITHOUT ROWID;

    CREATE TABLE accounts (
        provider TEXT NOT NULL,
        name     TEXT NOT NULL,
        config   TEXT NOT NULL DEFAULT '{}',
        PRIMARY KEY (provider, name)
    ) WITHOUT ROWID;

    CREATE TABLE merge_overrides (
        a    TEXT NOT NULL,
        b    TEXT NOT NULL,
        kind TEXT NOT NULL CHECK (kind IN ('merge', 'split')),
        PRIMARY KEY (a, b)
    ) WITHOUT ROWID;
    "];

/// An unlocked per-profile library database. Dropping or [`lock`](Self::lock)ing it closes the
/// connection and zeroizes the key.
pub struct ProfileDb {
    conn: Connection,
    dir: Option<PathBuf>,
    key: Key,
}

impl std::fmt::Debug for ProfileDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProfileDb")
            .field("dir", &self.dir)
            .finish_non_exhaustive()
    }
}

impl ProfileDb {
    /// Opens (creating if needed) `<dir>/library.db` with `key` and applies migrations.
    pub fn open(dir: &Path, key: &Key) -> Result<Self> {
        let conn = Connection::open(dir.join(DB_FILE))?;
        Self::init(conn, Some(dir.to_path_buf()), key.clone(), true)
    }

    /// Unencrypted throwaway database; blobs are in memory too.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?, None, Key::random(), false)
    }

    fn init(conn: Connection, dir: Option<PathBuf>, key: Key, file: bool) -> Result<Self> {
        #[cfg(feature = "sqlcipher")]
        if file {
            conn.execute_batch(&format!("PRAGMA key = \"x'{}'\";", *key.hex()))?;
        }
        // Fails here when the key is wrong or the file is not a database.
        conn.query_row("SELECT count(*) FROM sqlite_master", [], |r| {
            r.get::<_, i64>(0)
        })
        .map_err(|e| {
            Error::Crypto(format!(
                "cannot read database (wrong key or corrupt file): {e}"
            ))
        })?;
        if file {
            conn.pragma_update(None, "journal_mode", "WAL")?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
        }
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrate(&conn)?;
        Ok(Self { conn, dir, key })
    }

    /// Closes the database and zeroizes the key.
    pub fn lock(self) {}

    /// Whether the database file is SQLCipher-encrypted (the `sqlcipher` feature).
    pub const fn is_encrypted() -> bool {
        cfg!(feature = "sqlcipher")
    }

    pub fn schema_version(&self) -> Result<u32> {
        Ok(self
            .conn
            .pragma_query_value(None, "user_version", |r| r.get(0))?)
    }

    /// The encrypted blob cache that lives beside this database.
    pub fn blob_store(&self, max_bytes: u64) -> Result<BlobStore> {
        match &self.dir {
            Some(dir) => BlobStore::open(&dir.join(BLOB_FILE), &self.key, max_bytes),
            None => BlobStore::open_in_memory(&self.key, max_bytes),
        }
    }

    // ---- games and sources -------------------------------------------------------------

    /// Inserts or updates fetched metadata. `hidden`, `tags` and `custom_art` on `game` are user
    /// state and are ignored here; see [`set_hidden`](Self::set_hidden), [`set_tags`](Self::set_tags)
    /// and [`set_override`](Self::set_override).
    pub fn upsert_game(&self, game: &Game) -> Result<()> {
        put_game(&self.conn, game)
    }

    /// Fills only the fetched fields that are still empty in the database (summary, genres,
    /// developers, publishers, year, rating, IGDB id). Never touches the title and never writes
    /// user overrides back into the base row, so "reset to fetched" stays possible.
    pub fn fill_game_details(&self, game: &Game) -> Result<()> {
        self.conn.execute(
            "UPDATE games SET
                 summary = CASE WHEN summary IS NULL OR summary = '' THEN ?2 ELSE summary END,
                 genres = CASE WHEN genres IS NULL OR genres = '[]' THEN ?3 ELSE genres END,
                 developers = CASE WHEN developers IS NULL OR developers = '[]' THEN ?4 ELSE developers END,
                 publishers = CASE WHEN publishers IS NULL OR publishers = '[]' THEN ?5 ELSE publishers END,
                 release_year = COALESCE(release_year, ?6),
                 rating = COALESCE(rating, ?7),
                 igdb_id = COALESCE(igdb_id, ?8)
             WHERE id = ?1",
            params![
                game.id.as_str(),
                game.summary,
                serde_json::to_string(&game.genres)?,
                serde_json::to_string(&game.developers)?,
                serde_json::to_string(&game.publishers)?,
                game.release_year,
                game.rating,
                game.igdb_id.map(|v| v as i64),
            ],
        )?;
        Ok(())
    }

    pub fn upsert_games(&mut self, games: &[Game]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for g in games {
            put_game(&tx, g)?;
        }
        Ok(tx.commit()?)
    }

    /// Inserts or updates a source. Playtime and last-played only ever move forward, so
    /// locally tracked time survives a provider sync that reports less.
    pub fn upsert_source(&self, source: &Source) -> Result<()> {
        put_source(&self.conn, source)
    }

    pub fn upsert_sources(&mut self, sources: &[Source]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for s in sources {
            put_source(&tx, s)?;
        }
        Ok(tx.commit()?)
    }

    pub fn delete_game(&self, id: &GameId) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM games WHERE id = ?1", [id.as_str()])?
            > 0)
    }

    pub fn delete_source(&self, id: &SourceId) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM sources WHERE id = ?1", [id.as_str()])?
            > 0)
    }

    /// Detaches `source` from its game into `game` (created if new) and records a split so later
    /// syncs keep it there. Play sessions from that source follow it. Atomic. Undo with
    /// [`merge_games`](Self::merge_games).
    pub fn split_source(&mut self, source: &SourceId, game: &Game) -> Result<()> {
        let tx = self.conn.transaction()?;
        put_game(&tx, game)?;
        let moved = tx.execute(
            "UPDATE sources SET game_id = ?2 WHERE id = ?1",
            params![source.as_str(), game.id.as_str()],
        )?;
        if moved == 0 {
            return Err(Error::NotFound(format!("source {source}")));
        }
        tx.execute(
            "UPDATE play_sessions SET game_id = ?2 WHERE source_id = ?1",
            params![source.as_str(), game.id.as_str()],
        )?;
        clear_overrides_of(&tx, source)?;
        // A source paired with itself marks only that source, not whatever it used to sit beside.
        tx.execute(
            "INSERT INTO merge_overrides(a, b, kind) VALUES(?1, ?1, 'split')",
            [source.as_str()],
        )?;
        Ok(tx.commit()?)
    }

    /// Folds game `from` into `into`: its sources, play sessions, tags and collection
    /// memberships move over and the `from` row is removed. Each moved source is recorded as
    /// force-merged with one of `into`'s sources. Returns how many sources moved. Atomic.
    pub fn merge_games(&mut self, from: &GameId, into: &GameId) -> Result<usize> {
        if from == into {
            return Err(Error::Other("a game cannot be merged into itself".into()));
        }
        let tx = self.conn.transaction()?;
        for id in [from, into] {
            let known = tx.query_row(
                "SELECT count(*) FROM games WHERE id = ?1",
                [id.as_str()],
                |r| r.get::<_, i64>(0),
            )?;
            if known == 0 {
                return Err(Error::NotFound(format!("game {id}")));
            }
        }
        let ids = |game: &GameId| -> Result<Vec<SourceId>> {
            let mut stmt = tx.prepare("SELECT id FROM sources WHERE game_id = ?1 ORDER BY id")?;
            let rows = stmt.query_map([game.as_str()], |r| {
                Ok(SourceId::new(r.get::<_, String>(0)?))
            })?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        };
        let anchor = ids(into)?.into_iter().next();
        let moved = ids(from)?;
        for s in &moved {
            clear_overrides_of(&tx, s)?;
            if let Some(a) = &anchor {
                let (x, y) = ordered(a, s);
                tx.execute(
                    "INSERT INTO merge_overrides(a, b, kind) VALUES(?1, ?2, 'merge')",
                    params![x.as_str(), y.as_str()],
                )?;
            }
        }
        let (f, i) = (from.as_str(), into.as_str());
        tx.execute(
            "UPDATE sources SET game_id = ?2 WHERE game_id = ?1",
            params![f, i],
        )?;
        tx.execute(
            "UPDATE play_sessions SET game_id = ?2 WHERE game_id = ?1",
            params![f, i],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO tags(game_id, tag) SELECT ?2, tag FROM tags WHERE game_id = ?1",
            params![f, i],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO collection_games(collection_id, game_id) SELECT collection_id, ?2 FROM collection_games WHERE game_id = ?1",
            params![f, i],
        )?;
        tx.execute("DELETE FROM games WHERE id = ?1", [f])?;
        tx.commit()?;
        Ok(moved.len())
    }

    pub fn get_game(&self, id: &GameId) -> Result<Option<Game>> {
        let mut f = GameFilter {
            hidden: HiddenFilter::Include,
            ..Default::default()
        };
        f.limit = Some(1);
        let mut games = self.query_games(&f, Some(id))?;
        Ok(games.pop())
    }

    pub fn get_game_with_sources(&self, id: &GameId) -> Result<Option<GameWithSources>> {
        let Some(game) = self.get_game(id)? else {
            return Ok(None);
        };
        let sources = self.sources_for_game(id)?;
        Ok(Some(GameWithSources { game, sources }))
    }

    pub fn sources_for_game(&self, id: &GameId) -> Result<Vec<Source>> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT {SOURCE_COLS} FROM sources WHERE game_id = ?1 ORDER BY id"
        ))?;
        let rows = stmt.query_map([id.as_str()], source_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Every source in the library, for sync and merge passes.
    pub fn all_sources(&self) -> Result<Vec<Source>> {
        let mut stmt = self
            .conn
            .prepare_cached(&format!("SELECT {SOURCE_COLS} FROM sources ORDER BY id"))?;
        let rows = stmt.query_map([], source_from_row)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn list_games(&self, filter: &GameFilter) -> Result<Vec<Game>> {
        self.query_games(filter, None)
    }

    pub fn recent_games(&self, limit: usize) -> Result<Vec<Game>> {
        self.list_games(&GameFilter {
            only_played: true,
            sort: GameSort::LastPlayed,
            limit: Some(limit),
            ..Default::default()
        })
    }

    pub fn set_hidden(&self, id: &GameId, hidden: bool) -> Result<()> {
        self.conn.execute(
            "INSERT INTO game_overrides(game_id, hidden) VALUES(?1, ?2)
             ON CONFLICT(game_id) DO UPDATE SET hidden = excluded.hidden",
            params![id.as_str(), hidden],
        )?;
        Ok(())
    }

    /// Replaces the user's tags for a game (case-insensitive, de-duplicated).
    pub fn set_tags(&mut self, id: &GameId, tags: &[String]) -> Result<()> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM tags WHERE game_id = ?1", [id.as_str()])?;
        {
            let mut ins =
                tx.prepare_cached("INSERT OR IGNORE INTO tags(game_id, tag) VALUES(?1, ?2)")?;
            for t in tags.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
                ins.execute(params![id.as_str(), t])?;
            }
        }
        Ok(tx.commit()?)
    }

    /// All tags in use with their game counts, most used first.
    pub fn all_tags(&self) -> Result<Vec<(String, usize)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT tag, COUNT(*) AS n FROM tags GROUP BY tag ORDER BY n DESC, tag",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as usize)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_override(&self, id: &GameId, o: &GameOverride) -> Result<()> {
        self.conn.execute(
            "INSERT INTO game_overrides(game_id, title, summary, custom_art) VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(game_id) DO UPDATE SET
                 title = excluded.title, summary = excluded.summary, custom_art = excluded.custom_art",
            params![
                id.as_str(),
                o.title,
                o.summary,
                o.custom_art.as_ref().map(|p| p.to_string_lossy().into_owned())
            ],
        )?;
        Ok(())
    }

    pub fn get_override(&self, id: &GameId) -> Result<GameOverride> {
        let o = self
            .conn
            .query_row(
                "SELECT title, summary, custom_art FROM game_overrides WHERE game_id = ?1",
                [id.as_str()],
                |r| {
                    Ok(GameOverride {
                        title: r.get(0)?,
                        summary: r.get(1)?,
                        custom_art: r.get::<_, Option<String>>(2)?.map(PathBuf::from),
                    })
                },
            )
            .optional()?;
        Ok(o.unwrap_or_default())
    }

    // ---- sessions and stats ------------------------------------------------------------

    /// Starts a play session at `started_at` (unix seconds) and returns its id.
    pub fn record_session_start(
        &self,
        game: &GameId,
        source: &SourceId,
        started_at: i64,
    ) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO play_sessions(game_id, source_id, started_at) VALUES(?1, ?2, ?3)",
            params![game.as_str(), source.as_str(), started_at],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Ends a session, adds its duration to the source's playtime and updates last-played.
    /// Returns the seconds added; ending an already-ended session adds nothing.
    pub fn record_session_end(&mut self, session: i64, ended_at: i64) -> Result<u64> {
        let tx = self.conn.transaction()?;
        let open: Option<(String, i64)> = tx
            .query_row(
                "SELECT source_id, started_at FROM play_sessions WHERE id = ?1 AND ended_at IS NULL",
                [session],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((source, started)) = open else {
            return Ok(0);
        };
        let ended_at = ended_at.max(started);
        let secs = ended_at - started;
        tx.execute(
            "UPDATE play_sessions SET ended_at = ?2 WHERE id = ?1",
            params![session, ended_at],
        )?;
        tx.execute(
            "UPDATE sources SET playtime_secs = playtime_secs + ?2,
                    last_played = COALESCE(MAX(last_played, ?3), ?3)
             WHERE id = ?1",
            params![source, secs, ended_at],
        )?;
        tx.commit()?;
        Ok(secs as u64)
    }

    pub fn sessions_for_game(&self, game: &GameId) -> Result<Vec<PlaySession>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT source_id, started_at, ended_at FROM play_sessions WHERE game_id = ?1 ORDER BY started_at",
        )?;
        let rows = stmt.query_map([game.as_str()], |r| {
            Ok(PlaySession {
                game_id: game.clone(),
                source_id: SourceId::new(r.get::<_, String>(0)?),
                started_at: r.get(1)?,
                ended_at: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn stats(&self) -> Result<Stats> {
        let total: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(playtime_secs), 0) FROM sources",
            [],
            |r| r.get(0),
        )?;

        let mut stmt = self.conn.prepare_cached(
            "SELECT provider, SUM(playtime_secs) AS t FROM sources GROUP BY provider ORDER BY t DESC, provider",
        )?;
        let by_provider = stmt
            .query_map([], |r| {
                Ok((
                    ProviderId::new(r.get::<_, String>(0)?),
                    r.get::<_, i64>(1)? as u64,
                ))
            })?
            .collect::<rusqlite::Result<_>>()?;

        let mut stmt = self.conn.prepare_cached(
            "SELECT started_at / ?1 * ?1 AS w, SUM(ended_at - started_at)
             FROM play_sessions WHERE ended_at IS NOT NULL GROUP BY w ORDER BY w",
        )?;
        let by_week = stmt
            .query_map([WEEK_SECS], |r| {
                Ok(WeekStat {
                    week_start: r.get(0)?,
                    secs: r.get::<_, i64>(1)? as u64,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;

        Ok(Stats {
            total_playtime_secs: total as u64,
            by_provider,
            by_week,
        })
    }

    // ---- collections -------------------------------------------------------------------

    pub fn create_collection(&self, name: &str) -> Result<i64> {
        self.conn
            .execute("INSERT INTO collections(name) VALUES(?1)", [name.trim()])?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn rename_collection(&self, id: i64, name: &str) -> Result<()> {
        self.conn.execute(
            "UPDATE collections SET name = ?2 WHERE id = ?1",
            params![id, name.trim()],
        )?;
        Ok(())
    }

    pub fn delete_collection(&self, id: i64) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM collections WHERE id = ?1", [id])?
            > 0)
    }

    pub fn list_collections(&self) -> Result<Vec<Collection>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT c.id, c.name, COUNT(cg.game_id) FROM collections c
             LEFT JOIN collection_games cg ON cg.collection_id = c.id
             GROUP BY c.id ORDER BY c.name",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(Collection {
                id: r.get(0)?,
                name: r.get(1)?,
                game_count: r.get::<_, i64>(2)? as usize,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn add_to_collection(&self, collection: i64, game: &GameId) -> Result<()> {
        self.conn.execute(
            "INSERT OR IGNORE INTO collection_games(collection_id, game_id) VALUES(?1, ?2)",
            params![collection, game.as_str()],
        )?;
        Ok(())
    }

    pub fn remove_from_collection(&self, collection: i64, game: &GameId) -> Result<()> {
        self.conn.execute(
            "DELETE FROM collection_games WHERE collection_id = ?1 AND game_id = ?2",
            params![collection, game.as_str()],
        )?;
        Ok(())
    }

    /// Every (collection, game) pair, for building membership maps in one query.
    pub fn collection_memberships(&self) -> Result<Vec<(i64, GameId)>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT collection_id, game_id FROM collection_games ORDER BY collection_id",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((r.get::<_, i64>(0)?, GameId::new(r.get::<_, String>(1)?)))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn collections_for_game(&self, game: &GameId) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT collection_id FROM collection_games WHERE game_id = ?1 ORDER BY collection_id",
        )?;
        let rows = stmt.query_map([game.as_str()], |r| r.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- settings, accounts, merge overrides ---------------------------------------------

    pub fn get_setting<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>> {
        let raw: Option<String> = self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
                r.get(0)
            })
            .optional()?;
        raw.map(|s| serde_json::from_str(&s))
            .transpose()
            .map_err(Into::into)
    }

    /// Every setting whose key matches the SQL `LIKE` pattern, with its parsed JSON value.
    /// Values that do not parse are skipped.
    pub fn settings_like(&self, pattern: &str) -> Result<Vec<(String, serde_json::Value)>> {
        let mut stmt = self
            .conn
            .prepare("SELECT key, value FROM settings WHERE key LIKE ?1")?;
        let rows = stmt.query_map([pattern], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (k, v) = row?;
            if let Ok(v) = serde_json::from_str(&v) {
                out.push((k, v));
            }
        }
        Ok(out)
    }

    pub fn set_setting<T: Serialize + ?Sized>(&self, key: &str, value: &T) -> Result<()> {
        self.conn.execute(
            "INSERT INTO settings(key, value) VALUES(?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, serde_json::to_string(value)?],
        )?;
        Ok(())
    }

    pub fn delete_setting(&self, key: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM settings WHERE key = ?1", [key])?
            > 0)
    }

    pub fn upsert_account(&self, account: &Account) -> Result<()> {
        self.conn.execute(
            "INSERT INTO accounts(provider, name, config) VALUES(?1, ?2, ?3)
             ON CONFLICT(provider, name) DO UPDATE SET config = excluded.config",
            params![
                account.provider.as_str(),
                account.name,
                serde_json::to_string(&account.config)?
            ],
        )?;
        Ok(())
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT provider, name, config FROM accounts ORDER BY provider, name",
        )?;
        let rows = stmt.query_map([], |r| {
            let config: String = r.get(2)?;
            Ok(Account {
                provider: ProviderId::new(r.get::<_, String>(0)?),
                name: r.get(1)?,
                config: serde_json::from_str(&config).map_err(|e| {
                    rusqlite::Error::FromSqlConversionFailure(2, Type::Text, Box::new(e))
                })?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn delete_account(&self, provider: &ProviderId, name: &str) -> Result<bool> {
        Ok(self.conn.execute(
            "DELETE FROM accounts WHERE provider = ?1 AND name = ?2",
            params![provider.as_str(), name],
        )? > 0)
    }

    /// Records a forced merge or split between two sources, replacing any earlier decision.
    pub fn set_merge_override(&self, a: &SourceId, b: &SourceId, kind: MergeKind) -> Result<()> {
        let (a, b) = ordered(a, b);
        self.conn.execute(
            "INSERT INTO merge_overrides(a, b, kind) VALUES(?1, ?2, ?3)
             ON CONFLICT(a, b) DO UPDATE SET kind = excluded.kind",
            params![a.as_str(), b.as_str(), kind_str(kind)],
        )?;
        Ok(())
    }

    pub fn clear_merge_override(&self, a: &SourceId, b: &SourceId) -> Result<bool> {
        let (a, b) = ordered(a, b);
        Ok(self.conn.execute(
            "DELETE FROM merge_overrides WHERE a = ?1 AND b = ?2",
            params![a.as_str(), b.as_str()],
        )? > 0)
    }

    pub fn list_merge_overrides(&self) -> Result<Vec<MergeOverride>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT a, b, kind FROM merge_overrides ORDER BY a, b")?;
        let rows = stmt.query_map([], |r| {
            Ok(MergeOverride {
                a: SourceId::new(r.get::<_, String>(0)?),
                b: SourceId::new(r.get::<_, String>(1)?),
                kind: if r.get::<_, String>(2)? == "split" {
                    MergeKind::Split
                } else {
                    MergeKind::Merge
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    // ---- query internals -----------------------------------------------------------------

    fn query_games(&self, f: &GameFilter, only_id: Option<&GameId>) -> Result<Vec<Game>> {
        let needs_agg =
            f.only_played || matches!(f.sort, GameSort::LastPlayed | GameSort::Playtime);
        let mut sql = format!(
            "SELECT {GAME_COLS} FROM games g LEFT JOIN game_overrides o ON o.game_id = g.id"
        );
        if needs_agg {
            sql.push_str(
                " LEFT JOIN (SELECT game_id, SUM(playtime_secs) AS pt, MAX(last_played) AS lp
                             FROM sources GROUP BY game_id) a ON a.game_id = g.id",
            );
        }
        let mut conds: Vec<String> = Vec::new();
        let mut args: Vec<Value> = Vec::new();
        let mut arg = |v: Value| {
            args.push(v);
            args.len()
        };

        if let Some(id) = only_id {
            conds.push(format!("g.id = ?{}", arg(Value::Text(id.0.clone()))));
        }
        match f.hidden {
            HiddenFilter::Exclude => conds.push("COALESCE(o.hidden, 0) = 0".into()),
            HiddenFilter::Only => conds.push("COALESCE(o.hidden, 0) = 1".into()),
            HiddenFilter::Include => {}
        }
        if f.only_played {
            conds.push("a.lp IS NOT NULL".into());
        }
        if let Some(text) = f.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
            let norm = normalize_title(text);
            let pat = |s: &str| {
                let esc = s
                    .replace('\\', "\\\\")
                    .replace('%', "\\%")
                    .replace('_', "\\_");
                Value::Text(format!("%{esc}%"))
            };
            let n2 = arg(pat(&text.to_lowercase()));
            let mut c = format!("LOWER(COALESCE(o.title, g.title)) LIKE ?{n2} ESCAPE '\\'");
            if !norm.is_empty() {
                let n1 = arg(pat(&norm));
                c = format!("(g.title_norm LIKE ?{n1} ESCAPE '\\' OR {c})");
            }
            conds.push(c);
        }
        if let Some(p) = &f.provider {
            let mut c = format!(
                "EXISTS (SELECT 1 FROM sources s WHERE s.game_id = g.id AND s.provider = ?{}",
                arg(Value::Text(p.0.clone()))
            );
            if f.installed == Some(true) {
                c.push_str(" AND s.installed = 1");
            }
            c.push(')');
            conds.push(c);
            if f.installed == Some(false) {
                conds.push("NOT EXISTS (SELECT 1 FROM sources s WHERE s.game_id = g.id AND s.installed = 1)".into());
            }
        } else {
            match f.installed {
                Some(true) => conds.push("EXISTS (SELECT 1 FROM sources s WHERE s.game_id = g.id AND s.installed = 1)".into()),
                Some(false) => conds.push("NOT EXISTS (SELECT 1 FROM sources s WHERE s.game_id = g.id AND s.installed = 1)".into()),
                None => {}
            }
        }
        if let Some(tag) = &f.tag {
            conds.push(format!(
                "EXISTS (SELECT 1 FROM tags t WHERE t.game_id = g.id AND t.tag = ?{})",
                arg(Value::Text(tag.clone()))
            ));
        }
        if let Some(c) = f.collection {
            conds.push(format!(
                "EXISTS (SELECT 1 FROM collection_games cg WHERE cg.game_id = g.id AND cg.collection_id = ?{})",
                arg(Value::Integer(c))
            ));
        }
        if !conds.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&conds.join(" AND "));
        }

        let title = "COALESCE(o.title, g.title) COLLATE NOCASE";
        let (asc, desc) = if f.reverse {
            ("DESC", "ASC")
        } else {
            ("ASC", "DESC")
        };
        let order = match f.sort {
            GameSort::Title => format!("{title} {asc}"),
            GameSort::LastPlayed => format!("a.lp IS NULL, a.lp {desc}, {title}"),
            GameSort::Playtime => format!("COALESCE(a.pt, 0) {desc}, {title}"),
            GameSort::ReleaseYear => {
                format!("g.release_year IS NULL, g.release_year {desc}, {title}")
            }
            GameSort::Rating => format!("g.rating IS NULL, g.rating {desc}, {title}"),
        };
        sql.push_str(&format!(" ORDER BY {order}, g.id"));
        let limit = f.limit.map_or(-1, |l| l as i64);
        sql.push_str(&format!(" LIMIT {limit} OFFSET {}", f.offset));

        let mut stmt = self.conn.prepare_cached(&sql)?;
        let mut games: Vec<Game> = stmt
            .query_map(params_from_iter(args.iter()), game_from_row)?
            .collect::<rusqlite::Result<_>>()?;
        self.attach_tags(&mut games)?;
        Ok(games)
    }

    fn attach_tags(&self, games: &mut [Game]) -> Result<()> {
        if games.is_empty() {
            return Ok(());
        }
        if games.len() <= 32 {
            let mut stmt = self
                .conn
                .prepare_cached("SELECT tag FROM tags WHERE game_id = ?1 ORDER BY tag")?;
            for g in games {
                g.tags = stmt
                    .query_map([g.id.as_str()], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
            }
            return Ok(());
        }
        let mut by_game: HashMap<String, Vec<String>> = HashMap::new();
        let mut stmt = self
            .conn
            .prepare_cached("SELECT game_id, tag FROM tags ORDER BY tag")?;
        for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
            let (id, tag) = row?;
            by_game.entry(id).or_default().push(tag);
        }
        for g in games {
            if let Some(tags) = by_game.remove(g.id.as_str()) {
                g.tags = tags;
            }
        }
        Ok(())
    }
}

const GAME_COLS: &str = "g.id, COALESCE(o.title, g.title), COALESCE(o.summary, g.summary), g.genres, g.developers, \
                         g.publishers, g.release_year, g.rating, g.igdb_id, COALESCE(o.hidden, 0), o.custom_art";

const SOURCE_COLS: &str = "id, game_id, provider, account, external_id, install_path, installed, launch, \
                           playtime_secs, last_played, size_bytes, art_url";

fn migrate(conn: &Connection) -> Result<()> {
    let current: usize =
        conn.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))? as usize;
    if current > MIGRATIONS.len() {
        tracing::error!(
            found = current,
            supported = MIGRATIONS.len(),
            "database schema is newer than this build"
        );
        return Err(Error::Other(format!(
            "database schema v{current} is newer than this build (v{})",
            MIGRATIONS.len()
        )));
    }
    if current < MIGRATIONS.len() {
        tracing::info!(
            from = current,
            to = MIGRATIONS.len(),
            "migrating database schema"
        );
    }
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current) {
        let t0 = std::time::Instant::now();
        let tx = conn.unchecked_transaction()?;
        let r = tx
            .execute_batch(sql)
            .and_then(|_| tx.pragma_update(None, "user_version", i as i64 + 1));
        if let Err(e) = r {
            tracing::error!(version = i + 1, error = %e, "database migration failed");
            return Err(e.into());
        }
        tx.commit()?;
        tracing::debug!(
            version = i + 1,
            elapsed_ms = t0.elapsed().as_millis() as u64,
            "migration applied"
        );
    }
    Ok(())
}

fn put_game(conn: &Connection, g: &Game) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO games(id, title, title_norm, summary, genres, developers, publishers, release_year, rating, igdb_id)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
             title = excluded.title, title_norm = excluded.title_norm, summary = excluded.summary,
             genres = excluded.genres, developers = excluded.developers, publishers = excluded.publishers,
             release_year = excluded.release_year, rating = excluded.rating, igdb_id = excluded.igdb_id",
    )?
    .execute(params![
        g.id.as_str(),
        g.title,
        normalize_title(&g.title),
        g.summary,
        serde_json::to_string(&g.genres)?,
        serde_json::to_string(&g.developers)?,
        serde_json::to_string(&g.publishers)?,
        g.release_year,
        g.rating,
        g.igdb_id.map(|v| v as i64),
    ])?;
    Ok(())
}

fn put_source(conn: &Connection, s: &Source) -> Result<()> {
    conn.prepare_cached(
        "INSERT INTO sources(id, game_id, provider, account, external_id, install_path, installed, launch,
                             playtime_secs, last_played, size_bytes, art_url)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
             game_id = excluded.game_id, provider = excluded.provider, account = excluded.account,
             external_id = excluded.external_id, install_path = excluded.install_path,
             installed = excluded.installed, launch = excluded.launch,
             playtime_secs = MAX(sources.playtime_secs, excluded.playtime_secs),
             last_played = COALESCE(MAX(sources.last_played, excluded.last_played), sources.last_played, excluded.last_played),
             size_bytes = excluded.size_bytes, art_url = excluded.art_url",
    )?
    .execute(params![
        s.id.as_str(),
        s.game_id.as_str(),
        s.provider.as_str(),
        s.account,
        s.external_id,
        s.install_path.as_ref().map(|p| p.to_string_lossy().into_owned()),
        s.installed,
        serde_json::to_string(&s.launch)?,
        s.playtime_secs as i64,
        s.last_played,
        s.size_bytes.map(|v| v as i64),
        s.art_url,
    ])?;
    Ok(())
}

fn json_col<T: DeserializeOwned + Default>(raw: String) -> T {
    serde_json::from_str(&raw).unwrap_or_default()
}

fn game_from_row(r: &Row<'_>) -> rusqlite::Result<Game> {
    Ok(Game {
        id: GameId::new(r.get::<_, String>(0)?),
        title: r.get(1)?,
        summary: r.get(2)?,
        genres: json_col(r.get(3)?),
        developers: json_col(r.get(4)?),
        publishers: json_col(r.get(5)?),
        release_year: r.get(6)?,
        rating: r.get::<_, Option<f64>>(7)?.map(|v| v as f32),
        igdb_id: r.get::<_, Option<i64>>(8)?.map(|v| v as u64),
        hidden: r.get(9)?,
        tags: Vec::new(),
        custom_art: r.get::<_, Option<String>>(10)?.map(PathBuf::from),
    })
}

fn source_from_row(r: &Row<'_>) -> rusqlite::Result<Source> {
    let launch: String = r.get(7)?;
    let launch: LaunchSpec = serde_json::from_str(&launch)
        .map_err(|e| rusqlite::Error::FromSqlConversionFailure(7, Type::Text, Box::new(e)))?;
    Ok(Source {
        id: SourceId::new(r.get::<_, String>(0)?),
        game_id: GameId::new(r.get::<_, String>(1)?),
        provider: ProviderId::new(r.get::<_, String>(2)?),
        account: r.get(3)?,
        external_id: r.get(4)?,
        install_path: r.get::<_, Option<String>>(5)?.map(PathBuf::from),
        installed: r.get(6)?,
        launch,
        playtime_secs: r.get::<_, i64>(8)? as u64,
        last_played: r.get(9)?,
        size_bytes: r.get::<_, Option<i64>>(10)?.map(|v| v as u64),
        art_url: r.get(11)?,
    })
}

fn ordered<'a>(a: &'a SourceId, b: &'a SourceId) -> (&'a SourceId, &'a SourceId) {
    if a <= b { (a, b) } else { (b, a) }
}

/// Forget every merge or split decision that mentions `source`.
fn clear_overrides_of(conn: &Connection, source: &SourceId) -> Result<()> {
    conn.execute(
        "DELETE FROM merge_overrides WHERE a = ?1 OR b = ?1",
        [source.as_str()],
    )?;
    Ok(())
}

fn kind_str(k: MergeKind) -> &'static str {
    match k {
        MergeKind::Merge => "merge",
        MergeKind::Split => "split",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{collections::BTreeMap, time::Instant};

    fn game(id: &str, title: &str) -> Game {
        Game {
            id: GameId::new(id),
            title: title.into(),
            ..Default::default()
        }
    }

    fn source(id: &str, game: &str, provider: &str, installed: bool) -> Source {
        Source {
            id: SourceId::new(id),
            game_id: GameId::new(game),
            provider: ProviderId::new(provider),
            account: None,
            external_id: id.into(),
            install_path: installed.then(|| PathBuf::from("C:/Games/x")),
            installed,
            launch: LaunchSpec::Exe {
                path: "x.exe".into(),
                args: vec!["-a".into()],
                cwd: None,
                env: BTreeMap::from([("K".into(), "V".into())]),
            },
            playtime_secs: 0,
            last_played: None,
            size_bytes: Some(10),
            art_url: None,
        }
    }

    fn db() -> ProfileDb {
        ProfileDb::open_in_memory().unwrap()
    }

    fn ids(games: &[Game]) -> Vec<&str> {
        games.iter().map(|g| g.id.as_str()).collect()
    }

    #[test]
    fn merge_then_split_moves_sources_sessions_and_user_data() {
        let mut d = db();
        d.upsert_game(&game("a", "Hades")).unwrap();
        d.upsert_game(&game("b", "Hades II")).unwrap();
        d.upsert_source(&source("s-a", "a", "steam", true)).unwrap();
        d.upsert_source(&source("s-b", "b", "gog", true)).unwrap();
        d.set_tags(&GameId::new("b"), &["Roguelike".into()])
            .unwrap();
        let c = d.create_collection("Run").unwrap();
        d.add_to_collection(c, &GameId::new("b")).unwrap();
        d.record_session_start(&GameId::new("b"), &SourceId::new("s-b"), 100)
            .unwrap();

        assert_eq!(
            d.merge_games(&GameId::new("b"), &GameId::new("a")).unwrap(),
            1
        );
        assert!(d.get_game(&GameId::new("b")).unwrap().is_none());
        assert_eq!(d.sources_for_game(&GameId::new("a")).unwrap().len(), 2);
        assert_eq!(d.sessions_for_game(&GameId::new("a")).unwrap().len(), 1);
        assert_eq!(
            d.get_game(&GameId::new("a")).unwrap().unwrap().tags,
            vec!["Roguelike".to_string()]
        );
        assert_eq!(d.collections_for_game(&GameId::new("a")).unwrap(), vec![c]);
        let o = d.list_merge_overrides().unwrap();
        assert_eq!((o.len(), o[0].kind), (1, MergeKind::Merge));

        d.split_source(&SourceId::new("s-b"), &game("b2", "Hades II"))
            .unwrap();
        assert_eq!(d.sources_for_game(&GameId::new("a")).unwrap().len(), 1);
        assert_eq!(d.sources_for_game(&GameId::new("b2")).unwrap().len(), 1);
        assert_eq!(d.sessions_for_game(&GameId::new("b2")).unwrap().len(), 1);
        assert!(d.sessions_for_game(&GameId::new("a")).unwrap().is_empty());
        let o = d.list_merge_overrides().unwrap();
        assert_eq!(
            (o.len(), o[0].kind, &o[0].a, &o[0].b),
            (
                1,
                MergeKind::Split,
                &SourceId::new("s-b"),
                &SourceId::new("s-b")
            )
        );
    }

    #[test]
    fn merge_and_split_reject_bad_input_without_changes() {
        let mut d = db();
        d.upsert_game(&game("a", "A")).unwrap();
        d.upsert_source(&source("s-a", "a", "steam", true)).unwrap();
        assert!(d.merge_games(&GameId::new("a"), &GameId::new("a")).is_err());
        assert!(
            d.merge_games(&GameId::new("a"), &GameId::new("nope"))
                .is_err()
        );
        assert!(
            d.split_source(&SourceId::new("missing"), &game("x", "X"))
                .is_err()
        );
        assert!(
            d.get_game(&GameId::new("x")).unwrap().is_none(),
            "failed split must roll back the new game"
        );
        assert!(d.list_merge_overrides().unwrap().is_empty());
        assert_eq!(d.sources_for_game(&GameId::new("a")).unwrap().len(), 1);
    }

    #[test]
    fn migrations_set_version_and_are_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let key = Key::random();
        let a = ProfileDb::open(tmp.path(), &key).unwrap();
        assert_eq!(a.schema_version().unwrap() as usize, MIGRATIONS.len());
        a.lock();
        let b = ProfileDb::open(tmp.path(), &key).unwrap();
        assert_eq!(b.schema_version().unwrap() as usize, MIGRATIONS.len());
    }

    #[test]
    fn newer_schema_is_refused() {
        let conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 999).unwrap();
        assert!(migrate(&conn).is_err());
    }

    #[cfg(feature = "sqlcipher")]
    #[test]
    fn wrong_key_cannot_open_encrypted_db() {
        let tmp = tempfile::tempdir().unwrap();
        ProfileDb::open(tmp.path(), &Key::random())
            .unwrap()
            .upsert_game(&game("a", "A"))
            .unwrap();
        assert!(matches!(
            ProfileDb::open(tmp.path(), &Key::random()),
            Err(Error::Crypto(_))
        ));
        let bytes = std::fs::read(tmp.path().join(DB_FILE)).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3"));
        assert!(ProfileDb::is_encrypted());
    }

    #[test]
    fn game_roundtrip_and_user_state_survives_resync() {
        let mut d = db();
        let mut g = game("g1", "Hollow Knight");
        g.genres = vec!["Metroidvania".into()];
        g.developers = vec!["Team Cherry".into()];
        g.release_year = Some(2017);
        g.rating = Some(92.5);
        g.igdb_id = Some(1234);
        g.summary = Some("bugs".into());
        d.upsert_game(&g).unwrap();
        d.set_hidden(&g.id, true).unwrap();
        d.set_tags(
            &g.id,
            &["Fav".into(), "fav".into(), " ".into(), "Indie".into()],
        )
        .unwrap();
        d.set_override(
            &g.id,
            &GameOverride {
                title: Some("HK".into()),
                custom_art: Some("a.png".into()),
                ..Default::default()
            },
        )
        .unwrap();

        g.rating = Some(95.0);
        g.title = "Hollow Knight (fetched v2)".into();
        d.upsert_game(&g).unwrap();

        let got = d.get_game(&g.id).unwrap().unwrap();
        assert_eq!(got.title, "HK");
        assert_eq!(got.summary.as_deref(), Some("bugs"));
        assert_eq!(got.rating, Some(95.0));
        assert!(got.hidden);
        assert_eq!(got.tags, vec!["Fav", "Indie"]);
        assert_eq!(got.custom_art, Some(PathBuf::from("a.png")));
        assert_eq!(got.genres, g.genres);
        assert_eq!(got.igdb_id, Some(1234));

        d.set_override(&g.id, &GameOverride::default()).unwrap();
        assert_eq!(
            d.get_game(&g.id).unwrap().unwrap().title,
            "Hollow Knight (fetched v2)"
        );
        assert!(d.get_game(&GameId::new("nope")).unwrap().is_none());
    }

    #[test]
    fn fill_details_only_fills_gaps_and_keeps_overrides_out_of_base() {
        let d = db();
        d.upsert_game(&game("g", "Base Title")).unwrap();
        d.set_override(
            &GameId::new("g"),
            &GameOverride {
                title: Some("Mine".into()),
                summary: Some("my text".into()),
                ..Default::default()
            },
        )
        .unwrap();
        let mut f = game("g", "Mine");
        f.summary = Some("my text".into());
        f.genres = vec!["RPG".into()];
        f.developers = vec!["Dev".into()];
        f.release_year = Some(2001);
        d.fill_game_details(&f).unwrap();
        let got = d.get_game(&GameId::new("g")).unwrap().unwrap();
        assert_eq!(
            (got.title.as_str(), got.summary.as_deref()),
            ("Mine", Some("my text"))
        );
        assert_eq!(
            (got.genres.clone(), got.developers.clone(), got.release_year),
            (vec!["RPG".to_string()], vec!["Dev".to_string()], Some(2001))
        );
        // Reset: the base row never absorbed the override.
        d.set_override(&GameId::new("g"), &GameOverride::default())
            .unwrap();
        let got = d.get_game(&GameId::new("g")).unwrap().unwrap();
        assert_eq!(got.title, "Base Title");
        // Existing values are not replaced.
        let mut g2 = game("g", "x");
        g2.genres = vec!["Other".into()];
        g2.release_year = Some(1999);
        d.fill_game_details(&g2).unwrap();
        let got = d.get_game(&GameId::new("g")).unwrap().unwrap();
        assert_eq!(
            (got.genres, got.release_year),
            (vec!["RPG".to_string()], Some(2001))
        );
    }

    #[test]
    fn sources_roundtrip_and_playtime_never_regresses() {
        let d = db();
        d.upsert_game(&game("g", "G")).unwrap();
        let mut s = source("s1", "g", "steam", true);
        s.playtime_secs = 100;
        s.last_played = Some(50);
        d.upsert_source(&s).unwrap();
        d.upsert_source(&source("s2", "g", "epic", false)).unwrap();

        let both = d.get_game_with_sources(&GameId::new("g")).unwrap().unwrap();
        assert_eq!(both.sources.len(), 2);
        assert_eq!(both.sources[0], s);

        s.playtime_secs = 40;
        s.last_played = None;
        s.installed = false;
        d.upsert_source(&s).unwrap();
        let got = &d.sources_for_game(&GameId::new("g")).unwrap()[0];
        assert_eq!(
            (got.playtime_secs, got.last_played, got.installed),
            (100, Some(50), false)
        );

        assert!(
            d.upsert_source(&source("orphan", "missing", "steam", false))
                .is_err()
        );
        assert!(d.delete_source(&SourceId::new("s2")).unwrap());
        assert_eq!(d.all_sources().unwrap().len(), 1);
    }

    #[test]
    fn filters_and_sorting() {
        let mut d = db();
        let mut a = game("a", "Alpha");
        a.release_year = Some(2001);
        a.rating = Some(50.0);
        let mut b = game("b", "beta: Deluxe Edition");
        b.release_year = Some(2020);
        b.rating = Some(90.0);
        let c = game("c", "Gamma_100%");
        d.upsert_games(&[a, b, c]).unwrap();
        let mut sa = source("sa", "a", "steam", true);
        sa.playtime_secs = 10;
        sa.last_played = Some(100);
        let mut sb = source("sb", "b", "epic", false);
        sb.playtime_secs = 500;
        sb.last_played = Some(200);
        d.upsert_sources(&[sa, sb, source("sc", "c", "steam", false)])
            .unwrap();
        d.set_tags(&GameId::new("a"), &["coop".into()]).unwrap();
        d.set_hidden(&GameId::new("c"), true).unwrap();
        let col = d.create_collection("Backlog").unwrap();
        d.add_to_collection(col, &GameId::new("b")).unwrap();
        d.add_to_collection(col, &GameId::new("b")).unwrap();

        let list = |f: GameFilter| {
            ids(&d.list_games(&f).unwrap())
                .into_iter()
                .map(String::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(list(GameFilter::default()), ["a", "b"]);
        assert_eq!(
            list(GameFilter {
                hidden: HiddenFilter::Include,
                ..Default::default()
            }),
            ["a", "b", "c"]
        );
        assert_eq!(
            list(GameFilter {
                hidden: HiddenFilter::Only,
                ..Default::default()
            }),
            ["c"]
        );
        assert_eq!(
            list(GameFilter {
                text: Some("BETA".into()),
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            list(GameFilter {
                text: Some("bet".into()),
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            list(GameFilter {
                text: Some("100%".into()),
                hidden: HiddenFilter::Include,
                ..Default::default()
            }),
            ["c"]
        );
        assert!(
            list(GameFilter {
                text: Some("%".into()),
                ..Default::default()
            })
            .is_empty()
        );
        assert_eq!(
            list(GameFilter {
                provider: Some(ProviderId::new("epic")),
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            list(GameFilter {
                installed: Some(true),
                ..Default::default()
            }),
            ["a"]
        );
        assert_eq!(
            list(GameFilter {
                installed: Some(false),
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            list(GameFilter {
                provider: Some(ProviderId::new("steam")),
                installed: Some(true),
                ..Default::default()
            }),
            ["a"]
        );
        assert_eq!(
            list(GameFilter {
                tag: Some("COOP".into()),
                ..Default::default()
            }),
            ["a"]
        );
        assert_eq!(
            list(GameFilter {
                collection: Some(col),
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(
            list(GameFilter {
                sort: GameSort::Playtime,
                ..Default::default()
            }),
            ["b", "a"]
        );
        assert_eq!(
            list(GameFilter {
                sort: GameSort::LastPlayed,
                reverse: true,
                ..Default::default()
            }),
            ["a", "b"]
        );
        assert_eq!(
            list(GameFilter {
                sort: GameSort::ReleaseYear,
                ..Default::default()
            }),
            ["b", "a"]
        );
        assert_eq!(
            list(GameFilter {
                sort: GameSort::Rating,
                reverse: true,
                ..Default::default()
            }),
            ["a", "b"]
        );
        assert_eq!(
            list(GameFilter {
                limit: Some(1),
                offset: 1,
                ..Default::default()
            }),
            ["b"]
        );
        assert_eq!(d.list_collections().unwrap()[0].game_count, 1);
        assert_eq!(d.collections_for_game(&GameId::new("b")).unwrap(), [col]);
        assert_eq!(
            d.collection_memberships().unwrap(),
            [(col, GameId::new("b"))]
        );
        assert_eq!(d.all_tags().unwrap(), [("coop".to_string(), 1)]);

        d.remove_from_collection(col, &GameId::new("b")).unwrap();
        assert!(
            list(GameFilter {
                collection: Some(col),
                ..Default::default()
            })
            .is_empty()
        );
        d.delete_collection(col).unwrap();
        assert!(d.list_collections().unwrap().is_empty());
    }

    #[test]
    fn sessions_playtime_recent_and_stats() {
        let mut d = db();
        d.upsert_games(&[game("a", "A"), game("b", "B"), game("n", "Never")])
            .unwrap();
        d.upsert_sources(&[
            source("sa", "a", "steam", true),
            source("sb", "b", "epic", true),
        ])
        .unwrap();
        let week = WEEK_SECS;

        let s1 = d
            .record_session_start(&GameId::new("a"), &SourceId::new("sa"), 1000)
            .unwrap();
        assert_eq!(d.record_session_end(s1, 1600).unwrap(), 600);
        assert_eq!(d.record_session_end(s1, 9999).unwrap(), 0);
        let s2 = d
            .record_session_start(&GameId::new("b"), &SourceId::new("sb"), 2 * week + 5)
            .unwrap();
        d.record_session_end(s2, 2 * week + 105).unwrap();
        let s3 = d
            .record_session_start(&GameId::new("a"), &SourceId::new("sa"), 2 * week + 500)
            .unwrap();
        d.record_session_end(s3, 2 * week + 800).unwrap();
        d.record_session_start(&GameId::new("a"), &SourceId::new("sa"), 3 * week)
            .unwrap();

        let a = &d.sources_for_game(&GameId::new("a")).unwrap()[0];
        assert_eq!(
            (a.playtime_secs, a.last_played),
            (900, Some(2 * week + 800))
        );
        assert_eq!(ids(&d.recent_games(10).unwrap()), ["a", "b"]);
        assert_eq!(ids(&d.recent_games(1).unwrap()), ["a"]);
        assert_eq!(d.sessions_for_game(&GameId::new("a")).unwrap().len(), 3);

        let st = d.stats().unwrap();
        assert_eq!(st.total_playtime_secs, 1000);
        assert_eq!(
            st.by_provider,
            [
                (ProviderId::new("steam"), 900),
                (ProviderId::new("epic"), 100)
            ]
        );
        assert_eq!(
            st.by_week,
            [
                WeekStat {
                    week_start: 0,
                    secs: 600
                },
                WeekStat {
                    week_start: 2 * week,
                    secs: 400
                }
            ]
        );
    }

    #[test]
    fn settings_accounts_and_merge_overrides() {
        let d = db();
        assert_eq!(d.get_setting::<u32>("scale").unwrap(), None);
        d.set_setting("scale", &2u32).unwrap();
        d.set_setting("dirs", &vec!["C:/a", "D:/b"]).unwrap();
        d.set_setting("scale", &3u32).unwrap();
        assert_eq!(d.get_setting::<u32>("scale").unwrap(), Some(3));
        assert_eq!(
            d.get_setting::<Vec<String>>("dirs").unwrap().unwrap().len(),
            2
        );
        assert!(d.get_setting::<String>("scale").is_err());
        assert!(d.delete_setting("scale").unwrap());
        d.set_setting("game.a.info", &serde_json::json!({"series": "X"}))
            .unwrap();
        d.set_setting("game.b.edit", &serde_json::json!({}))
            .unwrap();
        let found = d.settings_like("game.%.info").unwrap();
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].0, "game.a.info");
        assert_eq!(found[0].1["series"], "X");

        let acc = Account {
            provider: ProviderId::new("steam"),
            name: "kev".into(),
            config: serde_json::json!({"id": "7656"}),
        };
        d.upsert_account(&acc).unwrap();
        d.upsert_account(&Account {
            config: serde_json::json!({"id": "1"}),
            ..acc.clone()
        })
        .unwrap();
        assert_eq!(d.list_accounts().unwrap().len(), 1);
        assert_eq!(d.list_accounts().unwrap()[0].config["id"], "1");
        assert!(d.delete_account(&acc.provider, "kev").unwrap());

        let (x, y) = (SourceId::new("x"), SourceId::new("y"));
        d.set_merge_override(&y, &x, MergeKind::Merge).unwrap();
        d.set_merge_override(&x, &y, MergeKind::Split).unwrap();
        let l = d.list_merge_overrides().unwrap();
        assert_eq!(
            l,
            [MergeOverride {
                a: x.clone(),
                b: y.clone(),
                kind: MergeKind::Split
            }]
        );
        assert!(d.clear_merge_override(&y, &x).unwrap());
        assert!(d.list_merge_overrides().unwrap().is_empty());
    }

    #[test]
    fn deleting_a_game_cascades() {
        let mut d = db();
        d.upsert_game(&game("g", "G")).unwrap();
        d.upsert_source(&source("s", "g", "steam", true)).unwrap();
        d.set_tags(&GameId::new("g"), &["t".into()]).unwrap();
        d.set_hidden(&GameId::new("g"), true).unwrap();
        d.record_session_start(&GameId::new("g"), &SourceId::new("s"), 1)
            .unwrap();
        assert!(d.delete_game(&GameId::new("g")).unwrap());
        assert!(d.all_sources().unwrap().is_empty());
        assert!(d.all_tags().unwrap().is_empty());
        assert!(d.sessions_for_game(&GameId::new("g")).unwrap().is_empty());
    }

    #[test]
    fn blob_store_is_per_profile_dir() {
        let tmp = tempfile::tempdir().unwrap();
        let d = ProfileDb::open(tmp.path(), &Key::random()).unwrap();
        let mut b = d.blob_store(1 << 20).unwrap();
        b.put("k", b"v").unwrap();
        assert!(tmp.path().join(BLOB_FILE).exists());
        assert_eq!(b.get("k").unwrap().unwrap(), b"v");
    }

    #[test]
    fn five_thousand_games_list_fast() {
        let mut d = db();
        let games: Vec<Game> = (0..5000)
            .map(|i| Game {
                id: GameId::new(format!("g{i}")),
                title: format!("Game Number {i}"),
                genres: vec!["Action".into(), "RPG".into()],
                developers: vec!["Dev".into()],
                release_year: Some(1990 + (i % 35)),
                ..Default::default()
            })
            .collect();
        let sources: Vec<Source> = (0..5000)
            .map(|i| {
                let mut s = source(
                    &format!("s{i}"),
                    &format!("g{i}"),
                    if i % 2 == 0 { "steam" } else { "epic" },
                    i % 3 == 0,
                );
                s.playtime_secs = i as u64;
                s.last_played = Some(i as i64);
                s
            })
            .collect();
        let t = Instant::now();
        d.upsert_games(&games).unwrap();
        d.upsert_sources(&sources).unwrap();
        let insert = t.elapsed();
        for i in (0..5000).step_by(5) {
            d.set_tags(&GameId::new(format!("g{i}")), &["fav".into()])
                .unwrap();
        }

        let mut best = std::time::Duration::MAX;
        for _ in 0..5 {
            let t = Instant::now();
            let all = d.list_games(&GameFilter::default()).unwrap();
            best = best.min(t.elapsed());
            assert_eq!(all.len(), 5000);
        }
        let t = Instant::now();
        let recent = d
            .list_games(&GameFilter {
                sort: GameSort::LastPlayed,
                limit: Some(50),
                ..Default::default()
            })
            .unwrap();
        let filtered = d
            .list_games(&GameFilter {
                text: Some("number 4".into()),
                provider: Some(ProviderId::new("steam")),
                installed: Some(true),
                ..Default::default()
            })
            .unwrap();
        let tagged = d
            .list_games(&GameFilter {
                tag: Some("fav".into()),
                ..Default::default()
            })
            .unwrap();
        let other = t.elapsed();
        eprintln!("insert {insert:?}, list-all {best:?}, recent+filtered+tagged {other:?}");
        assert_eq!(recent.len(), 50);
        assert!(!filtered.is_empty());
        assert_eq!(tagged.len(), 1000);
        assert!(best.as_millis() < 50, "list_games took {best:?}");
    }
}
