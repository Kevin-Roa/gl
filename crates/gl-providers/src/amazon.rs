//! Amazon Games: installed games from the launcher's `GameInstallInfo.sqlite` (best effort, the schema
//! is not documented). Windows only; elsewhere the database never exists and nothing is scanned.

use crate::{sanitize_text, sqlite};
use gl_core::{
    Capability, DiscoveredGame, Error, LaunchSpec, Provider, ProviderId, Result, ScanOptions,
};
use std::path::{Path, PathBuf};

pub const AMAZON_ID: &str = "amazon";

pub fn amazon_uri(product_id: &str) -> String {
    format!("amazon-games://play/{product_id}")
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// Default database location under `%LOCALAPPDATA%`.
pub(crate) fn db_for(local_app_data: Option<&Path>) -> Option<PathBuf> {
    local_app_data.map(|p| p.join(r"Amazon Games\Data\Games\Sql\GameInstallInfo.sqlite"))
}

/// Build a game from one `DbSet` row. Rows without a plausible id or title are dropped.
pub fn game_from_row(id: &str, title: &str, install_dir: Option<&str>) -> Option<DiscoveredGame> {
    if !valid_id(id) {
        return None;
    }
    let title = sanitize_text(title, 256);
    if title.is_empty() {
        return None;
    }
    Some(DiscoveredGame {
        external_id: id.to_string(),
        title,
        install_path: install_dir.filter(|d| !d.is_empty()).map(PathBuf::from),
        installed: true,
        launch: LaunchSpec::Uri(amazon_uri(id)),
        playtime_secs: None,
        last_played: None,
        size_bytes: None,
        art_url: None,
        xrefs: vec![(AMAZON_ID.into(), id.to_string())],
    })
}

pub struct AmazonProvider {
    db: Option<PathBuf>,
}

impl Default for AmazonProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl AmazonProvider {
    pub fn new() -> Self {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        Self {
            db: db_for(local.as_deref()),
        }
    }

    pub fn with_db(mut self, p: Option<PathBuf>) -> Self {
        self.db = p;
        self
    }

    fn read(path: &Path) -> Result<Vec<DiscoveredGame>> {
        let copy = sqlite::open_copy(path, "amazon")?;
        let err = |e: rusqlite::Error| Error::Other(format!("amazon games db: {e}"));
        let cols = sqlite::table_columns(&copy.conn, "DbSet");
        let has = |c: &str| cols.iter().any(|x| x == c);
        if !has("Id") || !has("ProductTitle") {
            return Err(Error::Unsupported(
                "unrecognised Amazon Games database".into(),
            ));
        }
        let dir = if has("InstallDirectory") {
            "InstallDirectory"
        } else {
            "NULL"
        };
        let installed = if has("Installed") {
            " WHERE Installed = 1"
        } else {
            ""
        };
        let mut st = copy
            .conn
            .prepare(&format!(
                "SELECT Id, ProductTitle, {dir} FROM DbSet{installed}"
            ))
            .map_err(err)?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(err)?;
        let mut out: Vec<DiscoveredGame> = rows
            .flatten()
            .filter_map(|(id, title, dir)| game_from_row(&id, &title, dir.as_deref()))
            .collect();
        out.sort_by(|a, b| a.external_id.cmp(&b.external_id));
        out.dedup_by(|a, b| a.external_id == b.external_id);
        Ok(out)
    }
}

impl Provider for AmazonProvider {
    fn id(&self) -> ProviderId {
        ProviderId::new(AMAZON_ID)
    }

    fn name(&self) -> &'static str {
        "Amazon Games"
    }

    fn capabilities(&self) -> Vec<Capability> {
        vec![Capability::ScanInstalled, Capability::Launch]
    }

    fn scan_installed(&self, _opts: &ScanOptions) -> Result<Vec<DiscoveredGame>> {
        match &self.db {
            Some(p) if p.is_file() => Self::read(p),
            _ => Ok(Vec::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_validate() {
        let g = game_from_row("amzn1.adg.product.abc-1", " Fallout ", Some("C:/Amazon/F")).unwrap();
        assert_eq!(g.title, "Fallout");
        assert!(
            matches!(&g.launch, LaunchSpec::Uri(u) if u == "amazon-games://play/amzn1.adg.product.abc-1")
        );
        assert!(game_from_row("bad id/", "X", None).is_none());
        assert!(game_from_row("ok", "  ", None).is_none());
    }

    #[test]
    fn scan_reads_installed_rows_only() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("GameInstallInfo.sqlite");
        let c = rusqlite::Connection::open(&db).unwrap();
        c.execute_batch(
            "CREATE TABLE DbSet(Id TEXT, ProductTitle TEXT, InstallDirectory TEXT, Installed INTEGER);
             INSERT INTO DbSet VALUES ('a1','Game One','C:/g/one',1),('a2','Gone','C:/g/two',0);",
        )
        .unwrap();
        drop(c);
        let p = AmazonProvider::new().with_db(Some(db));
        let games = p.scan_installed(&ScanOptions::default()).unwrap();
        assert_eq!(games.len(), 1);
        assert_eq!(games[0].external_id, "a1");
    }

    #[test]
    fn missing_db_scans_nothing() {
        let p = AmazonProvider::new().with_db(Some(PathBuf::from("/no/such.sqlite")));
        assert!(
            p.scan_installed(&ScanOptions::default())
                .unwrap()
                .is_empty()
        );
        assert!(
            AmazonProvider::new()
                .with_db(None)
                .scan_installed(&ScanOptions::default())
                .unwrap()
                .is_empty()
        );
    }
}
