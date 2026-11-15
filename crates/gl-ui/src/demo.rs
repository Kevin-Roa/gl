//! In-memory backend with fake games modeled on the visual reference sample.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Mutex,
    time::Instant,
};

use gl_core::{Error, Game, GameId, LaunchSpec, Profile, ProfileId, Result, Source, SourceId};
use serde_json::Value;

use crate::backend::*;

struct Seed {
    id: &'static str,
    title: &'static str,
    genre: &'static str,
    prov: &'static [&'static str],
    hours: f32,
    /// Seconds since last played (0 = never).
    ago: i64,
    installed: bool,
    hue: f32,
    sat: f32,
    tags: &'static [&'static str],
    hidden: bool,
    year: i32,
    rating: f32,
    gb: f32,
    chapter: &'static str,
}

#[allow(clippy::too_many_arguments)]
const fn s(
    id: &'static str,
    title: &'static str,
    genre: &'static str,
    prov: &'static [&'static str],
    hours: f32,
    ago: i64,
    installed: bool,
    hue: f32,
    sat: f32,
    tags: &'static [&'static str],
    hidden: bool,
    year: i32,
    rating: f32,
    gb: f32,
    chapter: &'static str,
) -> Seed {
    Seed { id, title, genre, prov, hours, ago, installed, hue, sat, tags, hidden, year, rating, gb, chapter }
}

const H: i64 = 3600;
const D: i64 = 86_400;

const SEEDS: &[Seed] = &[
    s("hollow", "Hollow Meridian", "Action RPG", &["steam", "xbox"], 38.2, 2 * H, true, 178.0, 0.45, &["Story", "Controller"], false, 2023, 91.0, 71.4, "Chapter IV - The Drowned Archive"),
    s("saltglass", "Saltglass", "Exploration", &["itch"], 12.6, D, true, 352.0, 0.45, &["Cozy"], false, 2022, 84.0, 23.0, "The Long Shore - 62% explored"),
    s("kestrel", "Kestrel Run", "Racing", &["steam"], 61.0, 3 * D, true, 34.0, 0.75, &["Multiplayer", "Controller"], false, 2021, 79.0, 88.9, "Season 3 - Dust Circuit"),
    s("nullwave", "Nullwave", "Rhythm", &["itch"], 4.1, 8 * D, true, 258.0, 0.6, &["Short sessions"], false, 2024, 86.0, 9.2, "Set 2 - Track 7 of 12"),
    s("orbit", "Low Orbit", "Simulation", &["xbox"], 0.0, 0, false, 218.0, 0.55, &[], false, 2024, 74.0, 48.3, "New in your library - ready to install"),
    s("ashfall", "Ashfall Protocol", "Tactics", &["steam"], 22.4, 14 * D, true, 12.0, 0.65, &["Story"], false, 2020, 88.0, 54.7, "Operation 9 - Cinder Line"),
    s("tidewright", "Tidewright", "Puzzle", &["itch"], 6.8, 26 * D, true, 196.0, 0.5, &["Short sessions"], false, 2023, 90.0, 1.4, "Basin 5 - 41 of 60 solved"),
    s("lanterns", "Paper Lanterns", "Narrative", &["steam"], 3.2, 35 * D, true, 44.0, 0.5, &["Story"], false, 2022, 82.0, 4.8, "Night 3 of 5"),
    s("ironveil", "Ironveil", "Strategy", &["steam"], 112.5, 40 * D, true, 210.0, 0.2, &[], false, 2019, 93.0, 32.1, "Campaign - Turn 214"),
    s("harbor", "Quiet Harbor", "Life sim", &["xbox"], 27.0, 48 * D, true, 150.0, 0.4, &["Cozy", "Controller"], false, 2021, 80.0, 12.3, "Year 2 - Autumn"),
    s("bloom", "Static Bloom", "Roguelite", &["steam", "itch"], 44.9, 54 * D, true, 318.0, 0.55, &["Short sessions"], false, 2022, 87.0, 2.2, "Best run - Depth 19"),
    s("cobalt", "Cobalt Fathom", "Survival", &["steam"], 0.0, 0, false, 206.0, 0.65, &["Multiplayer"], false, 2023, 71.0, 39.6, "New in your library - ready to install"),
    s("burrow", "Sky Burrow", "Platformer", &["emu"], 9.5, 70 * D, true, 96.0, 0.55, &["Retro", "Controller"], false, 1993, 85.0, 0.002, "World 6-2 - Save slot 1"),
    s("comet", "Pocket Comet", "Arcade", &["emu"], 1.9, 78 * D, true, 286.0, 0.6, &["Retro", "Short sessions"], false, 1989, 76.0, 0.0005, "High score 184,220"),
    s("driftline", "Driftline", "Racing", &["manual"], 15.3, 90 * D, true, 24.0, 0.4, &["Controller"], false, 2018, 73.0, 6.0, "Time trial - Coast Road"),
    s("hearth", "Hearthbound", "Card game", &["steam"], 70.1, 100 * D, true, 22.0, 0.5, &["Multiplayer"], false, 2020, 89.0, 3.9, "Ranked - Tier 4"),
    s("mire", "Mire & Mantle", "Metroidvania", &["itch"], 18.0, 120 * D, true, 120.0, 0.45, &["Controller"], false, 2021, 92.0, 3.1, "Sunken Spire - 71% map"),
    s("northlight", "Northlight", "Adventure", &["xbox"], 0.0, 0, false, 200.0, 0.25, &["Story"], false, 2024, 78.0, 62.0, "New in your library - ready to install"),
    s("signal", "Signal Lost", "Horror", &["steam"], 2.1, 160 * D, true, 0.0, 0.06, &[], true, 2019, 68.0, 18.5, "Hidden from library"),
    s("orchard", "Brass Orchard", "City builder", &["manual"], 30.6, 170 * D, true, 48.0, 0.55, &[], false, 2020, 81.0, 7.7, "Colony 3 - 1,240 citizens"),
    s("epicfall", "Verdant Reach", "Open world", &["epic"], 8.4, 9 * D, true, 98.0, 0.5, &["Story", "Controller"], false, 2024, 83.0, 44.0, "Region 2 - The Wildmarch"),
];

fn provider_name(p: &str) -> &'static str {
    match p {
        "steam" => "Steam",
        "epic" => "Epic Games",
        "itch" => "itch.io",
        "xbox" => "Xbox",
        "gog" => "GOG",
        "emu" => "Emulator",
        "manual" => "Manual",
        _ => "Other",
    }
}

struct State {
    games: Vec<(Game, Vec<Source>, &'static Seed)>,
    settings: BTreeMap<String, Value>,
    profiles: Vec<Profile>,
    active: Option<ProfileId>,
    running: Option<(GameId, Instant)>,
    launch_opts: BTreeMap<GameId, LaunchOptions>,
    connected: BTreeMap<String, bool>,
    notes: BTreeMap<GameId, String>,
    collections: Vec<CollectionInfo>,
    memberships: std::collections::BTreeSet<(i64, GameId)>,
    edits: BTreeMap<GameId, GameEdit>,
    /// (game, is_cover) -> chosen url or path.
    art_over: BTreeMap<(GameId, bool), String>,
}

pub struct DemoBackend {
    st: Mutex<State>,
    update_found: std::sync::atomic::AtomicBool,
}

impl Default for DemoBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl DemoBackend {
    pub fn new() -> Self {
        Self::with_extra(0)
    }

    /// The demo library plus `extra` synthetic games (for virtualization and cache stress).
    pub fn with_extra(extra: usize) -> Self {
        let now = now_unix();
        let mut seeds: Vec<&'static Seed> = SEEDS.iter().collect();
        const GENRES: [&str; 8] = ["Action", "Puzzle", "Racing", "Strategy", "Platformer", "Roguelite", "Sim", "Adventure"];
        const PROVS: [&[&str]; 4] = [&["steam"], &["epic"], &["xbox"], &["itch"]];
        for i in 0..extra {
            let h = gl_core::stable_hash(&format!("synthetic{i}"));
            let title: &'static str = Box::leak(format!("Synthetic Game {:04}", i + 1).into_boxed_str());
            let id: &'static str = Box::leak(format!("syn{i}").into_boxed_str());
            seeds.push(Box::leak(Box::new(s(
                id,
                title,
                GENRES[(h % 8) as usize],
                PROVS[((h >> 8) % 4) as usize],
                (h % 900) as f32 / 10.0,
                if h.is_multiple_of(3) { 0 } else { ((h >> 16) % 300) as i64 * D },
                !h.is_multiple_of(5),
                (h % 360) as f32,
                0.35 + (h % 40) as f32 / 100.0,
                &[],
                false,
                1995 + (h % 30) as i32,
                50.0 + (h % 50) as f32,
                (h % 80) as f32,
                "Synthetic",
            ))));
        }
        let games = seeds
            .iter()
            .copied()
            .map(|sd| {
                let gid = GameId::new(sd.id);
                let game = Game {
                    id: gid.clone(),
                    title: sd.title.into(),
                    summary: Some(summary(sd)),
                    genres: vec![sd.genre.into()],
                    developers: vec![format!("{} Studio", sd.title.split(' ').next().unwrap_or("Indie"))],
                    publishers: vec![if sd.prov.contains(&"steam") { "Fieldnote Games".into() } else { "Self-published".into() }],
                    release_year: Some(sd.year),
                    rating: Some(sd.rating),
                    igdb_id: None,
                    hidden: sd.hidden,
                    tags: sd.tags.iter().map(|t| t.to_string()).collect(),
                    custom_art: None,
                };
                let n = sd.prov.len() as f32;
                let sources = sd
                    .prov
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let first = i == 0;
                        let installed = sd.installed && first;
                        let share = if first { 1.0 - 0.3 * (n - 1.0) / n.max(1.0) } else { 0.3 / n.max(1.0) };
                        Source {
                            id: SourceId::new(format!("{}:{}", sd.id, p)),
                            game_id: gid.clone(),
                            provider: gl_core::ProviderId::new(*p),
                            account: matches!(*p, "steam" | "epic" | "xbox").then(|| "kevin_roa".to_string()),
                            external_id: format!("{}", 1000 + gl_core::stable_hash(sd.id) % 9000),
                            install_path: installed.then(|| PathBuf::from(format!("D:/Games/{}/{}", provider_name(p), sd.title))),
                            installed,
                            launch: if *p == "steam" { LaunchSpec::Uri("steam://rungameid/0".into()) } else { LaunchSpec::Provider },
                            playtime_secs: (sd.hours as f64 * 3600.0 * share as f64) as u64,
                            last_played: (sd.ago > 0 && first).then(|| now - sd.ago),
                            size_bytes: Some((sd.gb as f64 * 1e9) as u64),
                            art_url: None,
                        }
                    })
                    .collect();
                (game, sources, sd)
            })
            .collect();
        let profiles = vec![
            Profile { id: ProfileId::new("kevin"), name: "Kevin".into(), hue: 190.0, has_pin: false },
            Profile { id: ProfileId::new("guest"), name: "Guest".into(), hue: 40.0, has_pin: false },
            Profile { id: ProfileId::new("kids"), name: "Kids".into(), hue: 120.0, has_pin: true },
        ];
        let connected = [("steam", true), ("epic", false), ("xbox", true), ("itch", true), ("gog", false)]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v))
            .collect();
        Self {
            st: Mutex::new(State {
                games,
                settings: BTreeMap::new(),
                profiles,
                active: None,
                running: None,
                launch_opts: BTreeMap::new(),
                connected,
                notes: BTreeMap::new(),
                collections: vec![CollectionInfo { id: 1, name: "Weekend".into() }, CollectionInfo { id: 2, name: "Co-op".into() }],
                memberships: Default::default(),
                edits: BTreeMap::new(),
                art_over: BTreeMap::new(),
            }),
            update_found: std::sync::atomic::AtomicBool::new(false),
        }
    }
}

fn summary(sd: &Seed) -> String {
    format!(
        "{} is a {} game for people who like to lose an evening. {} A quiet score, a handful of hard choices, and a world that remembers what you did. Current objective: {}.",
        sd.title,
        sd.genre.to_lowercase(),
        match sd.genre {
            "Racing" => "Tight handling, loose rules, and tracks that change with the weather.",
            "Puzzle" | "Rhythm" => "Short, sharp sessions that teach themselves.",
            "Strategy" | "Tactics" => "Every turn costs something and nothing is wasted.",
            "Horror" => "Better with the lights off.",
            _ => "Take it slow and look at the horizon.",
        },
        sd.chapter
    )
}

fn row(g: &Game, sources: &[Source], sd: &Seed) -> GameRow {
    GameRow {
        id: g.id.clone(),
        title: g.title.clone(),
        installed: sources.iter().any(|s| s.installed),
        providers: sources.iter().map(|s| s.provider.0.clone()).collect(),
        playtime_secs: sources.iter().map(|s| s.playtime_secs).sum(),
        last_played: sources.iter().filter_map(|s| s.last_played).max(),
        tags: g.tags.clone(),
        genres: g.genres.clone(),
        hidden: g.hidden,
        rating: g.rating,
        year: g.release_year,
        hue: sd.hue,
        sat: sd.sat,
        extra: extra(g, sources, sd),
    }
}

/// Demo values for the rule fields the seeds do not spell out, derived from the seed.
fn extra(g: &Game, sources: &[Source], sd: &Seed) -> crate::backend::RowExtra {
    let h = gl_core::stable_hash(sd.id);
    let pick = |v: &[&str], n: u64| v[(n % v.len() as u64) as usize].to_string();
    let retro = sd.tags.contains(&"Retro");
    let mut features = vec![if sd.tags.contains(&"Multiplayer") { "Multiplayer" } else { "Single-player" }.to_string()];
    if sd.tags.contains(&"Multiplayer") && h % 2 == 0 {
        features.push("Co-op".into());
    }
    if sd.tags.contains(&"Controller") {
        features.push("Controller support".into());
    }
    let release_day = crate::rules::civil_ts(sd.year, 1 + (h % 12) as u32, 1 + (h / 7 % 27) as u32).unwrap_or(0);
    crate::backend::RowExtra {
        developers: g.developers.clone(),
        publishers: g.publishers.clone(),
        platforms: if retro { vec![pick(&["NES", "Super Nintendo", "Game Boy"], h)] } else if sd.prov.contains(&"xbox") { vec!["Windows".into(), "Xbox".into()] } else { vec!["Windows".into()] },
        series: ["Hollow", "Kestrel", "Ironveil", "Ashfall"].iter().find(|p| sd.title.starts_with(**p)).map(|p| format!("{p} Saga")).or_else(|| (h % 5 == 0).then(|| "Fieldnote Anthology".to_string())),
        themes: vec![pick(&["Fantasy", "Science fiction", "Mystery", "Survival", "Comedy", "Historical"], h >> 3)],
        features,
        age_rating: Some(pick(&["Everyone", "Everyone 10+", "Teen", "Mature 17+"], h >> 5)),
        release_ts: Some(release_day),
        added_at: Some(now_unix() - (2 + (h >> 9) % 400) as i64 * 86_400),
        size_bytes: sources.iter().map(|s| s.size_bytes).sum(),
    }
}

impl Backend for DemoBackend {
    fn list_games(&self, f: &GameFilter) -> Vec<GameRow> {
        let st = self.st.lock().unwrap();
        let q = f.query.to_lowercase();
        let mut rows: Vec<GameRow> = st
            .games
            .iter()
            .filter(|(g, _, _)| f.include_hidden || !g.hidden)
            .map(|(g, s, sd)| row(g, s, sd))
            .filter(|r| q.is_empty() || r.title.to_lowercase().contains(&q) || r.genres.iter().any(|g| g.to_lowercase().contains(&q)))
            .filter(|r| f.providers.is_empty() || r.providers.iter().any(|p| f.providers.contains(p)))
            .filter(|r| match f.installed {
                InstalledFilter::Any => true,
                InstalledFilter::Installed => r.installed,
                InstalledFilter::NotInstalled => !r.installed,
            })
            .filter(|r| f.tag.as_ref().is_none_or(|t| r.tags.contains(t)))
            .collect();
        match f.sort {
            SortKey::Title => rows.sort_by_key(|r| r.title.to_lowercase()),
            SortKey::LastPlayed => rows.sort_by_key(|r| std::cmp::Reverse(r.last_played.unwrap_or(0))),
            SortKey::Playtime => rows.sort_by_key(|r| std::cmp::Reverse(r.playtime_secs)),
            SortKey::Rating => rows.sort_by(|a, b| b.rating.unwrap_or(0.0).total_cmp(&a.rating.unwrap_or(0.0))),
            SortKey::Year => rows.sort_by_key(|r| std::cmp::Reverse(r.year.unwrap_or(0))),
        }
        // Natural direction: title ascending, others descending; `descending` flips it.
        if f.descending {
            rows.reverse();
        }
        rows
    }

    fn game_detail(&self, id: &GameId) -> Option<GameDetail> {
        let st = self.st.lock().unwrap();
        let (g, s, sd) = st.games.iter().find(|(g, _, _)| &g.id == id)?;
        let lo = st.launch_opts.get(id).cloned().unwrap_or(LaunchOptions { args: String::new(), compat_layer: "Default".into(), on_play: "Global".into() });
        let edit = st.edits.get(id).cloned().unwrap_or_default();
        let mut game = g.clone();
        edit.apply(&mut game);
        let now = now_unix();
        // Synthesize a believable session history from the seed's playtime.
        let total: u64 = s.iter().map(|x| x.playtime_secs).sum();
        let last = s.iter().filter_map(|x| x.last_played).max();
        let sessions: Vec<(i64, Option<i64>)> = match last {
            Some(lp) if total > 0 => {
                let n = ((total / 5400).clamp(1, 40)) as i64;
                (0..n).map(|i| (lp - i * 2 * D, Some(lp - i * 2 * D + (total / n as u64).min(4 * 3600) as i64))).collect()
            }
            _ => Vec::new(),
        };
        Some(GameDetail {
            release_date: Some(format!("{} {}, {}", ["Mar", "Jun", "Sep", "Nov"][(gl_core::stable_hash(sd.id) % 4) as usize], 1 + gl_core::stable_hash(sd.id) % 27, sd.year)),
            notes: st.notes.get(id).cloned().unwrap_or_default(),
            collections: st.memberships.iter().filter(|(_, gid)| gid == id).map(|(c, _)| *c).collect(),
            play: PlayStats::from_sessions(&sessions, now),
            edit,
            cover_custom: st.art_over.contains_key(&(id.clone(), true)),
            hero_custom: st.art_over.contains_key(&(id.clone(), false)),
            achievements: (sd.hours > 5.0 && s.iter().any(|x| x.provider.0 == "steam")).then(|| (((sd.hours * 1.7) as u32).min(40), 48)),
            metadata_note: None,
            duplicates: Vec::new(),
            game,
            sources: s.clone(),
            hue: sd.hue,
            sat: sd.sat,
            how_long_to_beat: (sd.gb > 1.0).then(|| (sd.hours.max(8.0) * 0.4, sd.hours.max(8.0) * 1.3)),
            protondb: s.iter().any(|x| x.provider.0 == "steam").then(|| "Platinum".to_string()),
            screenshots: 6,
            launch_options: lo,
            chapter: Some(sd.chapter.into()),
        })
    }

    fn recent(&self, limit: usize) -> Vec<GameRow> {
        let mut rows = self.list_games(&GameFilter { sort: SortKey::LastPlayed, ..Default::default() });
        rows.retain(|r| r.last_played.is_some());
        rows.truncate(limit);
        rows
    }

    fn all_tags(&self) -> Vec<String> {
        let st = self.st.lock().unwrap();
        let mut t: Vec<String> = st.games.iter().flat_map(|(g, _, _)| g.tags.iter().cloned()).collect();
        t.sort();
        t.dedup();
        t
    }

    fn providers(&self) -> Vec<(String, String)> {
        ["steam", "epic", "xbox", "itch", "emu", "manual"].iter().map(|p| (p.to_string(), provider_name(p).to_string())).collect()
    }

    fn set_hidden(&self, id: &GameId, hidden: bool) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        let g = st.games.iter_mut().find(|(g, _, _)| &g.id == id).ok_or_else(|| Error::NotFound(id.to_string()))?;
        g.0.hidden = hidden;
        Ok(())
    }

    fn set_launch_options(&self, id: &GameId, opts: LaunchOptions) -> Result<()> {
        self.st.lock().unwrap().launch_opts.insert(id.clone(), opts);
        Ok(())
    }

    fn set_tags(&self, id: &GameId, tags: Vec<String>) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        let g = st.games.iter_mut().find(|(g, _, _)| &g.id == id).ok_or_else(|| Error::NotFound(id.to_string()))?;
        let mut out: Vec<String> = Vec::new();
        for t in tags.into_iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(&t)) {
                out.push(t);
            }
        }
        g.0.tags = out;
        Ok(())
    }

    fn set_notes(&self, id: &GameId, notes: &str) -> Result<()> {
        self.st.lock().unwrap().notes.insert(id.clone(), notes.to_string());
        Ok(())
    }

    fn collections(&self) -> Vec<CollectionInfo> {
        self.st.lock().unwrap().collections.clone()
    }

    fn create_collection(&self, name: &str) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::Other("Enter a collection name".into()));
        }
        let mut st = self.st.lock().unwrap();
        if let Some(c) = st.collections.iter().find(|c| c.name.eq_ignore_ascii_case(name)) {
            return Ok(c.id);
        }
        let id = st.collections.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        st.collections.push(CollectionInfo { id, name: name.to_string() });
        Ok(id)
    }

    fn set_in_collection(&self, id: &GameId, collection: i64, member: bool) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        if member {
            st.memberships.insert((collection, id.clone()));
        } else {
            st.memberships.remove(&(collection, id.clone()));
        }
        Ok(())
    }

    fn rename_collection(&self, id: i64, name: &str) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        if let Some(c) = st.collections.iter_mut().find(|c| c.id == id) {
            c.name = name.trim().to_string();
        }
        Ok(())
    }

    fn delete_collection(&self, id: i64) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        st.collections.retain(|c| c.id != id);
        st.memberships.retain(|(c, _)| *c != id);
        Ok(())
    }

    fn collection_memberships(&self) -> BTreeMap<GameId, Vec<i64>> {
        let mut out: BTreeMap<GameId, Vec<i64>> = BTreeMap::new();
        for (c, g) in &self.st.lock().unwrap().memberships {
            out.entry(g.clone()).or_default().push(*c);
        }
        out
    }

    fn set_game_edit(&self, id: &GameId, edit: GameEdit) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        if edit.is_empty() {
            st.edits.remove(id);
        } else {
            st.edits.insert(id.clone(), edit);
        }
        Ok(())
    }

    fn refresh_metadata(&self, _id: &GameId) -> Result<String> {
        Ok("Demo games already have details.".into())
    }

    fn art_candidates(&self, id: &GameId, kind: ArtKind) -> Vec<ArtCandidate> {
        let k = if kind == ArtKind::Cover { "cover" } else { "hero" };
        (1..=5).map(|i| ArtCandidate { url: format!("demo://{id}/{k}/{i}"), label: format!("Demo {k} {i}") }).collect()
    }

    fn art_preview(&self, url: &str, kind: ArtKind) -> Option<std::sync::Arc<crate::backend::ArtImage>> {
        // A synthetic picture per option: diagonal bands whose phase and hue come from the url.
        let h = gl_core::stable_hash(url);
        let (w, hgt) = if kind == ArtKind::Cover { (200usize, 300usize) } else { (480, 270) };
        let (fx, fy, ph) = (0.015 + (h % 7) as f32 * 0.006, 0.01 + ((h >> 8) % 5) as f32 * 0.008, (h % 360) as f32);
        let luma: Vec<u8> = (0..w * hgt)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let v = ((x * fx + y * fy + ph).sin() * 0.5 + 0.5) * 0.6 + (1.0 - y / hgt as f32) * 0.4;
                (v.clamp(0.0, 1.0) * 255.0) as u8
            })
            .collect();
        let hue = ((h >> 16) as f32 % 360.0, 0.6);
        // Colour copy: the luma mapped through a hue-shifted ramp, at 1/8 size.
        let lut = gl_art::smooth_lut(&gl_art::Palette::for_theme((hue.0 + 40.0) % 360.0, 0.8, false), [20, 20, 24]);
        let (cw, ch) = (w / 8, hgt / 8);
        let rgb = (0..cw * ch).flat_map(|i| lut[luma[(i / cw * 8) * w + (i % cw * 8)] as usize][..3].to_vec()).collect();
        Some(std::sync::Arc::new(crate::backend::ArtImage { w, h: hgt, luma, hue, chroma: Some(gl_art::Chroma { w: cw, h: ch, rgb }) }))
    }

    fn art_choice_url(&self, id: &GameId, kind: ArtKind) -> Option<String> {
        let st = self.st.lock().unwrap();
        st.art_over.get(&(id.clone(), kind == ArtKind::Cover)).filter(|u| u.starts_with("demo://")).cloned()
    }

    fn set_art(&self, id: &GameId, kind: ArtKind, choice: ArtChoice) -> Result<()> {
        let key = (id.clone(), kind == ArtKind::Cover);
        let mut st = self.st.lock().unwrap();
        match choice {
            ArtChoice::Reset => {
                st.art_over.remove(&key);
            }
            ArtChoice::Url(u) => {
                st.art_over.insert(key, u);
            }
            ArtChoice::File(p) => {
                st.art_over.insert(key, p.display().to_string());
            }
        }
        Ok(())
    }

    fn launch(&self, id: &GameId, _source: Option<&SourceId>) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        if st.running.is_some() {
            return Err(Error::Other("a game is already running".into()));
        }
        let g = st.games.iter().find(|(g, _, _)| &g.id == id).ok_or_else(|| Error::NotFound(id.to_string()))?;
        if !g.1.iter().any(|s| s.installed) {
            return Err(Error::Unsupported("not installed".into()));
        }
        st.running = Some((id.clone(), Instant::now()));
        Ok(())
    }

    fn stop(&self, id: &GameId) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        if let Some((rid, since)) = st.running.take() {
            if &rid == id {
                // Demo sessions are accelerated: one real second counts as 10 minutes.
                let secs = since.elapsed().as_secs().max(1) * 600;
                if let Some(g) = st.games.iter_mut().find(|(g, _, _)| g.id == rid)
                    && let Some(s) = g.1.iter_mut().find(|s| s.installed) {
                        s.playtime_secs += secs;
                        s.last_played = Some(now_unix());
                    }
            } else {
                st.running = Some((rid, since));
            }
        }
        Ok(())
    }

    fn running(&self) -> Option<GameId> {
        self.st.lock().unwrap().running.as_ref().map(|(i, _)| i.clone())
    }

    fn setting_get(&self, key: &str) -> Option<Value> {
        self.st.lock().unwrap().settings.get(key).cloned()
    }

    fn setting_set(&self, key: &str, value: Value) -> Result<()> {
        self.st.lock().unwrap().settings.insert(key.to_string(), value);
        Ok(())
    }

    fn settings_all(&self) -> BTreeMap<String, Value> {
        self.st.lock().unwrap().settings.clone()
    }

    fn list_profiles(&self) -> Vec<Profile> {
        self.st.lock().unwrap().profiles.clone()
    }

    fn active_profile(&self) -> Option<Profile> {
        let st = self.st.lock().unwrap();
        st.active.as_ref().and_then(|a| st.profiles.iter().find(|p| &p.id == a).cloned())
    }

    fn unlock_profile(&self, id: &ProfileId, pin: Option<&str>) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        let p = st.profiles.iter().find(|p| &p.id == id).ok_or_else(|| Error::NotFound(id.to_string()))?;
        if p.has_pin && pin != Some("1234") {
            return Err(Error::Auth("wrong PIN".into()));
        }
        st.active = Some(id.clone());
        Ok(())
    }

    fn lock_profile(&self) {
        self.st.lock().unwrap().active = None;
    }

    fn create_profile(&self, name: &str, hue: f32) -> Result<Profile> {
        let mut st = self.st.lock().unwrap();
        let p = Profile { id: ProfileId::new(format!("p{}", st.profiles.len() + 1)), name: name.to_string(), hue, has_pin: false };
        st.profiles.push(p.clone());
        Ok(p)
    }

    fn create_profile_full(&self, name: &str, hue: f32, pin: Option<&str>) -> Result<(Profile, Option<String>)> {
        let mut st = self.st.lock().unwrap();
        let has_pin = pin.is_some_and(|p| !p.is_empty());
        let p = Profile { id: ProfileId::new(format!("p{}", st.profiles.len() + 1)), name: name.trim().to_string(), hue, has_pin };
        st.profiles.push(p.clone());
        Ok((p, has_pin.then(|| "DEMO-KEY0-AAAA-BBBB-CCCC-DDDD-EEEE-FFFF".to_string())))
    }

    fn update_profile(&self, id: &ProfileId, name: &str, hue: f32) -> Result<Profile> {
        let mut st = self.st.lock().unwrap();
        let p = st.profiles.iter_mut().find(|p| &p.id == id).ok_or_else(|| Error::NotFound("profile".into()))?;
        p.name = name.trim().to_string();
        p.hue = hue;
        Ok(p.clone())
    }

    fn set_profile_pin(&self, id: &ProfileId, _current: Option<&str>, _new_pin: &str) -> Result<Option<String>> {
        let mut st = self.st.lock().unwrap();
        let p = st.profiles.iter_mut().find(|p| &p.id == id).ok_or_else(|| Error::NotFound("profile".into()))?;
        p.has_pin = true;
        Ok(Some("DEMO-KEY0-AAAA-BBBB-CCCC-DDDD-EEEE-FFFF".to_string()))
    }

    fn remove_profile_pin(&self, id: &ProfileId, _current: &str) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        let p = st.profiles.iter_mut().find(|p| &p.id == id).ok_or_else(|| Error::NotFound("profile".into()))?;
        p.has_pin = false;
        Ok(())
    }

    fn delete_profile(&self, id: &ProfileId) -> Result<()> {
        let mut st = self.st.lock().unwrap();
        if st.profiles.len() <= 1 {
            return Err(Error::Other("cannot delete the last profile".into()));
        }
        st.profiles.retain(|p| &p.id != id);
        if st.active.as_ref() == Some(id) {
            st.active = None;
        }
        Ok(())
    }

    fn stats(&self) -> ProfileStats {
        let st = self.st.lock().unwrap();
        let now = now_unix();
        let mut out = ProfileStats::default();
        let mut by_prov: BTreeMap<String, (usize, u64)> = BTreeMap::new();
        let mut by_genre: BTreeMap<String, u64> = BTreeMap::new();
        let mut top = Vec::new();
        for (g, s, _) in st.games.iter() {
            if g.hidden {
                out.hidden += 1;
            }
            out.games += 1;
            if s.iter().any(|x| x.installed) {
                out.installed += 1;
            }
            let t: u64 = s.iter().map(|x| x.playtime_secs).sum();
            out.total_secs += t;
            if s.iter().filter_map(|x| x.last_played).any(|lp| now - lp < 30 * D) {
                out.last_30_days_secs += t / 6;
            }
            for x in s {
                let e = by_prov.entry(x.provider.0.clone()).or_default();
                e.0 += 1;
                e.1 += x.playtime_secs;
            }
            for gn in &g.genres {
                *by_genre.entry(gn.clone()).or_default() += t;
            }
            if t > 0 && !g.hidden {
                top.push((g.id.clone(), g.title.clone(), t));
            }
        }
        top.sort_by_key(|x| std::cmp::Reverse(x.2));
        top.truncate(6);
        out.top = top;
        out.by_provider = by_prov.into_iter().map(|(k, v)| (provider_name(&k).to_string(), v.0, v.1)).collect();
        out.by_provider.sort_by_key(|x| std::cmp::Reverse(x.2));
        let mut g: Vec<_> = by_genre.into_iter().filter(|(_, t)| *t > 0).collect();
        g.sort_by_key(|x| std::cmp::Reverse(x.1));
        g.truncate(6);
        out.by_genre = g;
        out.weekly_hours = [4.0, 6.5, 3.0, 9.0, 12.5, 7.0, 2.5, 5.0, 8.5, 11.0, 6.0, 9.5].to_vec();
        out
    }

    fn accounts(&self) -> Vec<AccountInfo> {
        let st = self.st.lock().unwrap();
        ["steam", "epic", "xbox", "itch", "gog"]
            .iter()
            .map(|p| {
                let connected = st.connected.get(*p).copied().unwrap_or(false);
                AccountInfo {
                    provider: p.to_string(),
                    name: provider_name(p).to_string(),
                    connected,
                    account: connected.then(|| "kevin_roa".to_string()),
                    games: if connected { st.games.iter().filter(|(_, s, _)| s.iter().any(|x| x.provider.0 == *p)).count() } else { 0 },
                    note: match *p {
                        "steam" => "Local scan always on. Owned games need sign-in or an API key.".into(),
                        "epic" => "Uses the legendary sidecar for sign-in and library.".into(),
                        "gog" => "Planned.".into(),
                        _ => String::new(),
                    },
                }
            })
            .collect()
    }

    fn set_account_connected(&self, provider: &str, connected: bool) -> Result<()> {
        self.st.lock().unwrap().connected.insert(provider.to_string(), connected);
        Ok(())
    }

    fn check_updates(&self) -> Result<String> {
        self.update_found.store(true, std::sync::atomic::Ordering::SeqCst);
        Ok("Version 9.9.9 is available (demo).".into())
    }

    fn stage_update(&self) -> Result<String> {
        std::thread::sleep(std::time::Duration::from_millis(600));
        Ok("Demo: update 9.9.9 staged. Nothing was downloaded.".into())
    }

    fn update_available(&self) -> Option<String> {
        self.update_found.load(std::sync::atomic::Ordering::SeqCst).then(|| "9.9.9".to_string())
    }
}
