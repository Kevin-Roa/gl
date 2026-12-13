use crate::{
    crypto::{self, Key},
    error::Result,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

/// Encrypted key -> bytes cache with a byte budget and least-recently-used eviction.
///
/// Each value is sealed with ChaCha20-Poly1305 (the key name is bound as associated data) and
/// kept in a dedicated SQLite file, so large writes never contend with the library database.
/// Sizes are counted on the stored (encrypted) bytes.
pub struct BlobStore {
    conn: Connection,
    key: Key,
    max_bytes: u64,
}

impl BlobStore {
    pub fn open(path: &Path, key: &Key, max_bytes: u64) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        Self::init(conn, key, max_bytes)
    }

    pub fn open_in_memory(key: &Key, max_bytes: u64) -> Result<Self> {
        Self::init(Connection::open_in_memory()?, key, max_bytes)
    }

    fn init(conn: Connection, key: &Key, max_bytes: u64) -> Result<Self> {
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS blobs (
                 key       TEXT PRIMARY KEY,
                 data      BLOB NOT NULL,
                 size      INTEGER NOT NULL,
                 last_used INTEGER NOT NULL
             );
             CREATE INDEX IF NOT EXISTS blobs_lru ON blobs(last_used);",
        )?;
        let store = Self {
            conn,
            key: key.clone(),
            max_bytes,
        };
        store.evict()?;
        Ok(store)
    }

    /// Stores `data`, evicting the least recently used entries to stay within budget.
    /// Returns false (and stores nothing) if the value alone exceeds the budget.
    pub fn put(&mut self, name: &str, data: &[u8]) -> Result<bool> {
        let sealed = crypto::seal(&self.key, name.as_bytes(), data)?;
        if sealed.len() as u64 > self.max_bytes {
            self.remove(name)?;
            return Ok(false);
        }
        self.conn.execute(
            "INSERT INTO blobs(key, data, size, last_used)
             VALUES(?1, ?2, ?3, (SELECT COALESCE(MAX(last_used), 0) + 1 FROM blobs))
             ON CONFLICT(key) DO UPDATE SET data = excluded.data, size = excluded.size, last_used = excluded.last_used",
            params![name, sealed, sealed.len() as i64],
        )?;
        self.evict()?;
        Ok(true)
    }

    pub fn get(&mut self, name: &str) -> Result<Option<Vec<u8>>> {
        let sealed: Option<Vec<u8>> = self
            .conn
            .query_row("SELECT data FROM blobs WHERE key = ?1", [name], |r| {
                r.get(0)
            })
            .optional()?;
        let Some(sealed) = sealed else {
            return Ok(None);
        };
        let plain = match crypto::open(&self.key, name.as_bytes(), &sealed) {
            Ok(p) => p,
            Err(_) => {
                // Corrupt or foreign entry: treat as a cache miss.
                self.remove(name)?;
                return Ok(None);
            }
        };
        self.conn.execute(
            "UPDATE blobs SET last_used = (SELECT MAX(last_used) + 1 FROM blobs) WHERE key = ?1",
            [name],
        )?;
        Ok(Some(plain.to_vec()))
    }

    pub fn contains(&self, name: &str) -> Result<bool> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM blobs WHERE key = ?1)",
            [name],
            |r| r.get(0),
        )?)
    }

    pub fn remove(&mut self, name: &str) -> Result<bool> {
        Ok(self
            .conn
            .execute("DELETE FROM blobs WHERE key = ?1", [name])?
            > 0)
    }

    pub fn clear(&mut self) -> Result<()> {
        self.conn.execute("DELETE FROM blobs", [])?;
        Ok(())
    }

    pub fn total_bytes(&self) -> Result<u64> {
        let n: i64 = self
            .conn
            .query_row("SELECT COALESCE(SUM(size), 0) FROM blobs", [], |r| r.get(0))?;
        Ok(n as u64)
    }

    pub fn len(&self) -> Result<usize> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM blobs", [], |r| r.get(0))?;
        Ok(n as usize)
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.len()? == 0)
    }

    /// Stored (encrypted) bytes of entries whose key starts with `prefix`.
    pub fn bytes_with_prefix(&self, prefix: &str) -> Result<u64> {
        let n: i64 = self.conn.query_row(
            "SELECT COALESCE(SUM(size), 0) FROM blobs WHERE substr(key, 1, ?1) = ?2",
            params![prefix.chars().count() as i64, prefix],
            |r| r.get(0),
        )?;
        Ok(n as u64)
    }

    /// Delete entries whose key starts with `prefix`. Returns how many were removed.
    pub fn remove_prefix(&mut self, prefix: &str) -> Result<usize> {
        Ok(self.conn.execute(
            "DELETE FROM blobs WHERE substr(key, 1, ?1) = ?2",
            params![prefix.chars().count() as i64, prefix],
        )?)
    }

    /// Delete every entry whose key starts with none of `keep`. Returns how many were removed.
    pub fn remove_except_prefixes(&mut self, keep: &[&str]) -> Result<usize> {
        let mut n = 0;
        let keys: Vec<String> = {
            let mut stmt = self.conn.prepare("SELECT key FROM blobs")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<std::result::Result<_, _>>()?
        };
        for k in keys {
            if !keep.iter().any(|p| k.starts_with(p)) {
                n += self.conn.execute("DELETE FROM blobs WHERE key = ?1", [k])?;
            }
        }
        Ok(n)
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    pub fn set_max_bytes(&mut self, max_bytes: u64) -> Result<()> {
        self.max_bytes = max_bytes;
        self.evict()
    }

    fn evict(&self) -> Result<()> {
        let mut total = self.total_bytes()?;
        if total <= self.max_bytes {
            return Ok(());
        }
        let mut stmt = self
            .conn
            .prepare("SELECT key, size FROM blobs ORDER BY last_used ASC")?;
        let mut rows = stmt.query([])?;
        let mut victims = Vec::new();
        while total > self.max_bytes {
            let Some(row) = rows.next()? else { break };
            let (k, size): (String, i64) = (row.get(0)?, row.get(1)?);
            total = total.saturating_sub(size as u64);
            victims.push(k);
        }
        drop(rows);
        drop(stmt);
        for k in victims {
            self.conn.execute("DELETE FROM blobs WHERE key = ?1", [k])?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const OVERHEAD: u64 = 12 + 16;

    #[test]
    fn roundtrip_and_accounting() {
        let mut s = BlobStore::open_in_memory(&Key::random(), 10_000).unwrap();
        assert!(s.put("a", &[1; 100]).unwrap());
        assert!(s.put("b", &[2; 50]).unwrap());
        assert_eq!(s.get("a").unwrap().unwrap(), vec![1; 100]);
        assert_eq!(s.get("missing").unwrap(), None);
        assert_eq!(s.len().unwrap(), 2);
        assert_eq!(s.total_bytes().unwrap(), 150 + 2 * OVERHEAD);

        assert!(s.put("a", &[3; 10]).unwrap());
        assert_eq!(s.total_bytes().unwrap(), 60 + 2 * OVERHEAD);
        assert!(s.remove("b").unwrap());
        assert!(!s.contains("b").unwrap());
        s.clear().unwrap();
        assert!(s.is_empty().unwrap());
    }

    #[test]
    fn prefix_accounting_and_removal() {
        let mut s = BlobStore::open_in_memory(&Key::random(), 100_000).unwrap();
        s.put("mc/a", &[1; 100]).unwrap();
        s.put("mc/b", &[1; 40]).unwrap();
        s.put("art/x", &[1; 10]).unwrap();
        s.put("art-override/y", &[1; 10]).unwrap();
        assert_eq!(s.bytes_with_prefix("mc/").unwrap(), 140 + 2 * OVERHEAD);
        assert_eq!(s.bytes_with_prefix("art/").unwrap(), 10 + OVERHEAD);
        assert_eq!(
            s.remove_except_prefixes(&["mc/", "art-override/"]).unwrap(),
            1
        );
        assert!(!s.contains("art/x").unwrap());
        assert_eq!(s.remove_prefix("mc/").unwrap(), 2);
        assert_eq!(s.len().unwrap(), 1);
    }

    #[test]
    fn evicts_least_recently_used() {
        let per = 100 + OVERHEAD;
        let mut s = BlobStore::open_in_memory(&Key::random(), per * 3).unwrap();
        for k in ["a", "b", "c"] {
            s.put(k, &[0; 100]).unwrap();
        }
        s.get("a").unwrap();
        s.put("d", &[0; 100]).unwrap();
        assert!(s.contains("a").unwrap());
        assert!(!s.contains("b").unwrap());
        assert!(s.contains("c").unwrap() && s.contains("d").unwrap());
        assert!(s.total_bytes().unwrap() <= per * 3);

        s.set_max_bytes(per).unwrap();
        assert_eq!(s.len().unwrap(), 1);
        assert!(s.contains("d").unwrap());
    }

    #[test]
    fn oversized_value_is_rejected() {
        let mut s = BlobStore::open_in_memory(&Key::random(), 64).unwrap();
        assert!(!s.put("big", &[0; 1000]).unwrap());
        assert!(s.is_empty().unwrap());
    }

    #[test]
    fn data_is_encrypted_and_key_bound() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("blobs.db");
        let key = Key::random();
        let payload = b"PLAINTEXT-MARKER-PLAINTEXT-MARKER".to_vec();
        {
            let mut s = BlobStore::open(&path, &key, 1 << 20).unwrap();
            s.put("art", &payload).unwrap();
        }
        let raw = Connection::open(&path).unwrap();
        let stored: Vec<u8> = raw
            .query_row("SELECT data FROM blobs", [], |r| r.get(0))
            .unwrap();
        assert!(!stored.windows(9).any(|w| w == b"PLAINTEXT"));

        raw.execute("UPDATE blobs SET key = 'moved'", []).unwrap();
        let mut s = BlobStore::open(&path, &key, 1 << 20).unwrap();
        assert_eq!(s.get("moved").unwrap(), None);

        s.put("art", &payload).unwrap();
        let mut other = BlobStore::open(&path, &Key::random(), 1 << 20).unwrap();
        assert_eq!(other.get("art").unwrap(), None);
        assert!(other.is_empty().unwrap());
    }
}
