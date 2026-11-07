//! Linked store accounts, scoped to the active profile.
//!
//! Storage: one row per account in the profile database's `accounts` table (`name` is the store's account id,
//! `config.linked` is true) holding only non-secret data and sync status. Secrets (API keys, refresh tokens)
//! go to the keychain under `<profile id>/account.<provider>.<account id>.<key>`, so they never cross
//! profiles. Several accounts per store are allowed. Rows without `linked` are the older single-account
//! "connect" toggles and are left alone.

use crate::{Ctx, Inner, util::se};
use gl_core::{DiscoveredGame, Error, GameId, ProviderId, Result, SourceId};
use gl_providers::link::{LinkedAccount, install_uri};
use gl_store::Account;
use gl_ui::backend::{LinkFieldInfo, LinkMethod, LinkedAccountInfo, now_unix};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// A database account row that is a linked account (not the legacy connect toggle).
pub(crate) fn is_linked(a: &Account) -> bool {
    a.config.get("linked").and_then(Value::as_bool) == Some(true)
}

fn secret_key(provider: &str, id: &str, key: &str) -> String {
    format!("account.{provider}.{id}.{key}")
}

fn secret_keys(row: &Account) -> Vec<String> {
    row.config
        .get("secret_keys")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

pub(crate) fn info(row: &Account) -> LinkedAccountInfo {
    let c = &row.config;
    LinkedAccountInfo {
        provider: row.provider.0.clone(),
        id: row.name.clone(),
        label: c.get("label").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(&row.name).to_string(),
        last_sync: c.get("last_sync").and_then(Value::as_i64),
        games: c.get("games").and_then(Value::as_u64).unwrap_or(0) as usize,
        error: c.get("error").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string),
    }
}

/// Plain-words error for the account list.
pub(crate) fn describe_error(e: &Error) -> String {
    match e {
        Error::Auth(m) => format!("Sign-in needed: {m}. Remove the account and add it again."),
        Error::Unsupported(m) => m.clone(),
        Error::Io(m) => format!("Could not reach the store ({m}). Will retry on the next sync."),
        other => other.to_string(),
    }
}

impl Inner {
    pub(crate) fn linked_rows(&self, ctx: &Ctx) -> Vec<Account> {
        ctx.db.lock().unwrap().list_accounts().unwrap_or_default().into_iter().filter(is_linked).collect()
    }

    /// Rebuild a full account (with secrets from the keychain) from its row.
    pub(crate) fn load_linked(&self, ctx: &Ctx, row: &Account) -> LinkedAccount {
        let id = &row.name;
        let provider = row.provider.as_str();
        let secrets = secret_keys(row)
            .into_iter()
            .filter_map(|k| self.secrets.get(&ctx.secret_name(&secret_key(provider, id, &k))).map(|v| (k, v)))
            .collect();
        let mut config = row.config.get("settings").cloned().unwrap_or_else(|| json!({}));
        if provider == "epic"
            && let Some(m) = self.managed_legendary()
            && config.get("legendary_path").and_then(Value::as_str).is_none_or(|p| p.is_empty() || p == "legendary")
        {
            // Accounts linked before the managed install stored the bare name.
            config["legendary_path"] = json!(m.to_string_lossy());
        }
        LinkedAccount {
            provider: provider.to_string(),
            id: id.clone(),
            label: info(row).label,
            config,
            secrets,
        }
    }

    fn store_secrets(&self, ctx: &Ctx, a: &LinkedAccount) -> Result<()> {
        for (k, v) in &a.secrets {
            self.secrets.set(&ctx.secret_name(&secret_key(&a.provider, &a.id, k)), v).map_err(Error::Other)?;
        }
        Ok(())
    }

    /// Update sync status on a row. `Ok(n)` records a successful sync of `n` games.
    pub(crate) fn record_account_sync(&self, ctx: &Ctx, provider: &str, id: &str, res: &Result<usize>) {
        let db = ctx.db.lock().unwrap();
        let Some(mut row) = db.list_accounts().ok().and_then(|v| v.into_iter().find(|a| a.provider.as_str() == provider && a.name == id)) else {
            return;
        };
        match res {
            Ok(n) => {
                row.config["last_sync"] = json!(now_unix());
                row.config["games"] = json!(n);
                row.config["error"] = Value::Null;
            }
            Err(e) => row.config["error"] = json!(describe_error(e)),
        }
        let _ = db.upsert_account(&row);
    }

    pub(crate) fn link_methods(&self) -> Vec<LinkMethod> {
        self.linkers()
            .all()
            .iter()
            .filter(|l| self.cfg.registry.get(&ProviderId::new(l.provider())).is_some())
            .map(|l| LinkMethod {
                provider: l.provider().to_string(),
                fields: l
                    .fields()
                    .into_iter()
                    .map(|f| LinkFieldInfo { key: f.key.into(), label: f.label.into(), secret: f.secret, help: f.help.into() })
                    .collect(),
                instructions: l.instructions().to_string(),
                auth_url: l.auth_url(),
                browser_sign_in: l.supports_browser_sign_in(),
            })
            .collect()
    }

    pub(crate) fn link_account(&self, ctx: &Ctx, provider: &str, mut fields: BTreeMap<String, String>) -> Result<LinkedAccountInfo> {
        if provider == "epic" && !fields.contains_key("legendary_path") {
            if let Some(m) = self.managed_legendary() {
                fields.insert("legendary_path".into(), m.to_string_lossy().into_owned());
            }
        }
        if ctx.offline() {
            return Err(Error::Unsupported("Offline mode is on; turn it off to link an account".into()));
        }
        let linker = self.linkers().get(provider).ok_or_else(|| Error::NotFound(format!("no account linking for {provider}")))?;
        // Field values are secrets; only the field names are logged.
        tracing::info!(provider, fields = ?fields.keys().collect::<Vec<_>>(), "linking account");
        let acct = linker.link(&fields).inspect_err(|e| tracing::warn!(provider, error = %e, "account link failed"))?;
        tracing::info!(provider, account = %acct.id, "account linked");
        let pid = ProviderId::new(provider);
        let existing = self.linked_rows(ctx).into_iter().find(|r| r.provider == pid && r.name == acct.id);
        self.store_secrets(ctx, &acct)?;
        let row = Account {
            provider: pid,
            name: acct.id.clone(),
            config: json!({
                "linked": true,
                "connected": true,
                "label": acct.label,
                "settings": acct.config,
                "secret_keys": acct.secrets.keys().collect::<Vec<_>>(),
                // Relinking the same account keeps its history until the next sync replaces it.
                "last_sync": existing.as_ref().and_then(|r| r.config.get("last_sync")).cloned().unwrap_or(Value::Null),
                "games": existing.as_ref().and_then(|r| r.config.get("games")).cloned().unwrap_or(json!(0)),
                "error": Value::Null,
            }),
        };
        ctx.db.lock().unwrap().upsert_account(&row).map_err(se)?;
        self.bump();
        Ok(info(&row))
    }

    /// Sign in through the system browser (store-specific), then link the resulting account.
    pub(crate) fn link_account_browser(&self, ctx: &Ctx, provider: &str) -> Result<LinkedAccountInfo> {
        if ctx.offline() {
            return Err(Error::Unsupported("Offline mode is on; turn it off to link an account".into()));
        }
        let linker = self.linkers().get(provider).ok_or_else(|| Error::NotFound(format!("no account linking for {provider}")))?;
        let open = self.opener();
        tracing::info!(provider, "browser sign-in started");
        let fields = linker
            .browser_sign_in(&*open, std::time::Duration::from_secs(180))
            .inspect_err(|e| tracing::warn!(provider, error = %e, "browser sign-in failed"))?;
        self.link_account(ctx, provider, fields)
    }

    pub(crate) fn unlink_account(&self, ctx: &Ctx, provider: &str, id: &str) -> Result<()> {
        let pid = ProviderId::new(provider);
        tracing::info!(provider, account = id, "unlinking account");
        let row = self
            .linked_rows(ctx)
            .into_iter()
            .find(|r| r.provider == pid && r.name == id)
            .ok_or_else(|| Error::NotFound(format!("{provider} account {id}")))?;
        for k in secret_keys(&row) {
            let _ = self.secrets.delete(&ctx.secret_name(&secret_key(provider, id, &k)));
        }
        let db = ctx.db.lock().unwrap();
        // Owned-but-not-installed copies from this account go away; installed copies stay (they exist locally).
        let sources = db.all_sources().map_err(se)?;
        let mut touched: Vec<GameId> = Vec::new();
        for s in sources.iter().filter(|s| s.provider == pid && s.account.as_deref() == Some(id)) {
            if s.installed {
                let mut local = s.clone();
                local.account = None;
                // Same key as an existing local copy would collide; drop the account copy then.
                let dup = sources.iter().any(|o| o.id != s.id && o.provider == pid && o.account.is_none() && o.external_id == s.external_id);
                if dup {
                    db.delete_source(&s.id).map_err(se)?;
                } else {
                    db.delete_source(&s.id).map_err(se)?;
                    local.id = gl_merge::source_id_for(&gl_merge::SourceKey::of(&local));
                    db.upsert_source(&local).map_err(se)?;
                }
            } else {
                db.delete_source(&s.id).map_err(se)?;
            }
            touched.push(s.game_id.clone());
        }
        touched.sort();
        touched.dedup();
        for g in touched {
            if db.sources_for_game(&g).map(|v| v.is_empty()).unwrap_or(false) {
                let _ = db.delete_game(&g);
            }
        }
        db.delete_account(&pid, id).map_err(se)?;
        drop(db);
        self.bump();
        Ok(())
    }

    /// Install deep link for a game: its first uninstalled (or the requested) source.
    pub(crate) fn install_game(&self, ctx: &Ctx, id: &GameId, source: Option<&SourceId>) -> Result<String> {
        let gws = ctx.db.lock().unwrap().get_game_with_sources(id).map_err(se)?.ok_or_else(|| Error::NotFound(id.to_string()))?;
        if source.is_none() && gws.sources.iter().any(|s| s.installed) {
            return Err(Error::Other("This game is already installed".into()));
        }
        let candidates = gws.sources.iter().filter(|s| source.is_none_or(|w| &s.id == w));
        for s in candidates {
            if let Some(uri) = install_uri(s.provider.as_str(), &s.external_id, &s.launch) {
                (self.opener())(&uri)?;
                return Ok(format!("Opened {} to install {}", gl_ui::stores::store_name(s.provider.as_str()), gws.game.title));
            }
        }
        Err(Error::Unsupported("No store client link for this game; install it from the store".into()))
    }

    /// Owned games for every linked account of `provider`, after refreshing tokens. One result per account.
    pub(crate) fn fetch_linked_owned(&self, ctx: &Ctx, provider: &str) -> Vec<(String, Result<Vec<DiscoveredGame>>)> {
        let Some(linker) = self.linkers().get(provider) else { return Vec::new() };
        let pid = ProviderId::new(provider);
        self.linked_rows(ctx)
            .into_iter()
            .filter(|r| r.provider == pid && r.config.get("connected").and_then(Value::as_bool) != Some(false))
            .map(|row| {
                let mut acct = self.load_linked(ctx, &row);
                let before = acct.secrets.clone();
                let res = linker.list_owned(&mut acct);
                if acct.secrets != before {
                    let _ = self.store_secrets(ctx, &acct);
                }
                (row.name.clone(), res)
            })
            .collect()
    }
}
