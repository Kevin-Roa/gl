// Linked-account tests; included at the end of tests.rs so they share its fakes.

struct SteamMock;

impl gl_providers::link::Transport for SteamMock {
    fn get(&self, url: &str, _h: &[(&str, &str)]) -> Result<gl_providers::link::HttpResponse> {
        let body = if url.contains("GetPlayerSummaries") {
            let who = if url.ends_with('2') { "Second" } else { "First" };
            format!(r#"{{"response":{{"players":[{{"personaname":"{who}"}}]}}}}"#)
        } else if url.contains("GetOwnedGames") {
            // Alpha Quest (appid 1) is installed locally; 99 is owned only.
            r#"{"response":{"game_count":2,"games":[{"appid":1,"name":"Alpha Quest","playtime_forever":30},{"appid":99,"name":"Zeta Zone","playtime_forever":0}]}}"#.to_string()
        } else {
            return Ok(gl_providers::link::HttpResponse { status: 404, body: String::new() });
        };
        Ok(gl_providers::link::HttpResponse { status: 200, body })
    }
    fn post_form(&self, _u: &str, _f: &[(&str, &str)], _h: &[(&str, &str)]) -> Result<gl_providers::link::HttpResponse> {
        Ok(gl_providers::link::HttpResponse { status: 404, body: String::new() })
    }
}

fn link_rig() -> (Rig, Arc<Mutex<Vec<String>>>) {
    let r = unlocked(false);
    r.be.set_linkers(gl_providers::link::LinkerRegistry::with_transport(Arc::new(SteamMock), Arc::new(gl_providers::ProcessRunner)));
    let opened = Arc::new(Mutex::new(Vec::new()));
    let o = opened.clone();
    r.be.set_uri_opener(Arc::new(move |u: &str| {
        o.lock().unwrap().push(u.to_string());
        Ok(())
    }));
    (r, opened)
}

fn steam_fields(id: &str) -> BTreeMap<String, String> {
    BTreeMap::from([("api_key".to_string(), "SECRETKEY".to_string()), ("account".to_string(), id.to_string())])
}

#[test]
fn linked_accounts_show_owned_uninstalled_games_without_duplicates() {
    let (r, opened) = link_rig();
    assert!(r.be.link_methods().iter().any(|m| m.provider == "steam" && m.fields.len() == 2));
    let a = r.be.link_account("steam", steam_fields("76561198000000001")).unwrap();
    assert_eq!(a.label, "First");
    assert!(r.be.wait_idle(Duration::from_secs(10)));
    let second = r.be.link_account("steam", steam_fields("76561198000000002")).unwrap();
    assert_ne!(second.id, a.id);
    assert!(r.be.wait_idle(Duration::from_secs(10)));
    sync_now(&r);

    let accts = r.be.linked_accounts();
    assert_eq!(accts.len(), 2, "several accounts per store");
    assert!(accts.iter().all(|a| a.error.is_none() && a.last_sync.is_some() && a.games == 2), "{accts:?}");

    // Alpha is installed and owned: one game. Zeta is owned only.
    let names = titles(&r);
    assert_eq!(names.iter().filter(|t| t.as_str() == "Alpha Quest").count(), 1, "{names:?}");
    assert_eq!(names.iter().filter(|t| t.as_str() == "Zeta Zone").count(), 1, "{names:?}");
    let rows = r.be.list_games(&GameFilter::default());
    let zeta = rows.iter().find(|g| g.title == "Zeta Zone").unwrap();
    assert!(!zeta.installed);
    let alpha = rows.iter().find(|g| g.title == "Alpha Quest").unwrap();
    assert!(alpha.installed);
    assert_eq!(r.be.game_detail(&alpha.id).unwrap().sources.len(), 1, "installed copy is not duplicated by account copies");
    let not_installed = r.be.list_games(&GameFilter { installed: InstalledFilter::NotInstalled, ..Default::default() });
    assert!(not_installed.iter().any(|g| g.title == "Zeta Zone"));

    // Install deep link; installed games refuse.
    let msg = r.be.install_game(&zeta.id, None).unwrap();
    assert!(msg.contains("Zeta Zone"));
    assert_eq!(opened.lock().unwrap().as_slice(), ["steam://install/99"]);
    assert!(r.be.install_game(&alpha.id, None).is_err());
    // Launching an uninstalled game fails clearly instead of starting anything.
    assert!(r.be.launch(&zeta.id, None).unwrap_err().to_string().contains("not installed"));
}

#[test]
fn account_secrets_are_per_profile_and_removed_on_unlink() {
    let (r, _) = link_rig();
    let a = r.be.link_account("steam", steam_fields("76561198000000001")).unwrap();
    assert!(r.be.wait_idle(Duration::from_secs(10)));
    let pid = r.be.active_profile().unwrap().id;
    let name = format!("{pid}/account.steam.{}.api_key", a.id);
    assert_eq!(r.secrets.get(&name).as_deref(), Some("SECRETKEY"));
    assert!(!format!("{:?}", r.be.settings_all()).contains("SECRETKEY"));
    let ctx = r.be.inner.ctx().unwrap();
    let rows = ctx.db.lock().unwrap().list_accounts().unwrap();
    assert!(!format!("{rows:?}").contains("SECRETKEY"));
    drop(ctx);

    // A second profile sees no accounts.
    let other = r.be.create_profile("Other", 10.0).unwrap();
    r.be.unlock_profile(&other.id, None).unwrap();
    assert!(r.be.linked_accounts().is_empty());
    r.be.unlock_profile(&pid, None).unwrap();
    assert_eq!(r.be.linked_accounts().len(), 1);

    sync_now(&r);
    assert!(titles(&r).contains(&"Zeta Zone".to_string()));
    r.be.unlink_account("steam", &a.id).unwrap();
    assert!(r.be.linked_accounts().is_empty());
    assert!(r.secrets.get(&name).is_none());
    assert!(!titles(&r).contains(&"Zeta Zone".to_string()), "owned-only games leave with the account");
    assert!(titles(&r).contains(&"Alpha Quest".to_string()), "installed games stay");
    assert!(r.be.unlink_account("steam", &a.id).is_err());
}

#[test]
fn failed_account_sync_is_reported_on_the_account() {
    let (r, _) = link_rig();
    let a = r.be.link_account("steam", steam_fields("76561198000000001")).unwrap();
    assert!(r.be.wait_idle(Duration::from_secs(10)));
    // Lose the key from the keychain: the next sync reports an error instead of failing silently.
    let pid = r.be.active_profile().unwrap().id;
    r.secrets.delete(&format!("{pid}/account.steam.{}.api_key", a.id)).unwrap();
    sync_now(&r);
    let acct = &r.be.linked_accounts()[0];
    assert!(acct.error.as_deref().unwrap_or("").contains("Sign-in needed"), "{:?}", acct.error);
    assert!(r.be.sync_notes().iter().any(|n| n.contains("account")));
    assert!(r.be.link_account("steam", BTreeMap::new()).is_err());
}

struct FakeDl(Vec<u8>);

impl gl_providers::legendary::Downloader for FakeDl {
    fn fetch(&self, url: &str, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<Vec<u8>> {
        if url.contains("api.github.com") {
            let name = gl_providers::legendary::asset_name(std::env::consts::OS, std::env::consts::ARCH).unwrap_or_default();
            let sha = gl_providers::legendary::sha256_hex(&self.0);
            return Ok(format!(
                r#"{{"tag_name":"0.21.1","assets":[{{"name":"{name}","browser_download_url":"https://github.com/legendary-gl/legendary/releases/download/0.21.1/{name}","digest":"sha256:{sha}"}}]}}"#
            )
            .into_bytes());
        }
        progress(self.0.len() as u64, Some(self.0.len() as u64));
        Ok(self.0.clone())
    }
}

#[test]
fn legendary_installs_into_the_data_dir() {
    let r = unlocked(false);
    *r.be.inner.legendary.downloader.write().unwrap() = Arc::new(FakeDl(vec![9u8; 4096]));
    let before = Backend::legendary_status(&r.be);
    assert!(before.supported && !before.installed);
    Backend::install_legendary(&r.be).unwrap();
    let after = Backend::legendary_status(&r.be);
    assert!(after.installed && after.installing.is_none() && after.error.is_none());
    assert_eq!(after.version.as_deref(), Some("0.21.1"));
    assert!(r.be.inner.managed_legendary().unwrap().starts_with(&r.be.inner.data_dir));
}
