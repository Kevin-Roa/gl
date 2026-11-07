use super::*;
use gl_core::LaunchSpec;

fn disc(id: &str, title: &str, xrefs: &[(&str, &str)]) -> DiscoveredGame {
    DiscoveredGame {
        external_id: id.into(),
        title: title.into(),
        install_path: None,
        installed: true,
        launch: LaunchSpec::Provider,
        playtime_secs: None,
        last_played: None,
        size_bytes: None,
        art_url: None,
        xrefs: xrefs
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect(),
    }
}

fn batch(provider: &str, items: Vec<DiscoveredGame>) -> DiscoveredBatch {
    DiscoveredBatch {
        provider: ProviderId::new(provider),
        account: None,
        items,
    }
}

fn game(id: &str, title: &str) -> Game {
    Game {
        id: GameId::new(id),
        title: title.into(),
        ..Default::default()
    }
}

fn source(id: &str, game: &str, provider: &str, ext: &str) -> Source {
    Source {
        id: SourceId::new(id),
        game_id: GameId::new(game),
        provider: ProviderId::new(provider),
        account: None,
        external_id: ext.into(),
        install_path: None,
        installed: true,
        launch: LaunchSpec::Provider,
        playtime_secs: 0,
        last_played: None,
        size_bytes: None,
        art_url: None,
    }
}

fn run(
    games: &[Game],
    sources: &[Source],
    batches: &[DiscoveredBatch],
    ov: &Overrides,
) -> MergePlan {
    plan(games, sources, batches, ov, &MergeConfig::default())
}

fn witcher_library() -> (Vec<Game>, Vec<Source>) {
    (
        vec![game("w3", "The Witcher 3: Wild Hunt")],
        vec![source("s1", "w3", "steam", "292030")],
    )
}

#[test]
fn epic_edition_attaches_to_steam_game_by_title() {
    let (g, s) = witcher_library();
    let b = [batch(
        "epic",
        vec![disc(
            "Ladybug",
            "The Witcher 3: Wild Hunt - Game of the Year Edition",
            &[],
        )],
    )];
    let p = run(&g, &s, &b, &Overrides::default());
    assert!(p.new_games.is_empty() && p.suggestions.is_empty());
    assert_eq!(p.attachments.len(), 1);
    assert_eq!(p.attachments[0].game_id, GameId::new("w3"));
    assert_eq!(p.attachments[0].reason, MatchReason::Title);
}

#[test]
fn shared_xref_wins_over_different_titles() {
    let (g, s) = witcher_library();
    let b = [batch(
        "epic",
        vec![disc("e1", "Witcher III", &[("steam", "292030")])],
    )];
    let p = run(&g, &s, &b, &Overrides::default());
    assert_eq!(p.attachments[0].game_id, GameId::new("w3"));
    assert_eq!(
        p.attachments[0].reason,
        MatchReason::Xref("steam".into(), "292030".into())
    );
}

#[test]
fn igdb_id_matches_existing_game() {
    let mut g = game("x", "Totally Different Name");
    g.igdb_id = Some(1942);
    let b = [batch(
        "gog",
        vec![disc("1", "Whatever", &[("igdb", "1942")])],
    )];
    let p = run(&[g], &[], &b, &Overrides::default());
    assert_eq!(p.attachments[0].game_id, GameId::new("x"));
}

#[test]
fn sequels_do_not_merge_or_suggest() {
    let (g, s) = witcher_library();
    let b = [batch(
        "epic",
        vec![
            disc(
                "w2",
                "The Witcher 2: Assassins of Kings Enhanced Edition",
                &[],
            ),
            disc("w1", "The Witcher: Enhanced Edition", &[]),
        ],
    )];
    let p = run(&g, &s, &b, &Overrides::default());
    assert_eq!(p.new_games.len(), 2);
    assert!(
        p.attachments
            .iter()
            .all(|a| a.reason == MatchReason::Created)
    );
    assert!(
        p.suggestions
            .iter()
            .all(|s| s.candidate != GameId::new("w3")),
        "{:?}",
        p.suggestions
    );

    let b = [batch("epic", vec![disc("w2", "Witcher 2", &[])])];
    let p = run(&[game("a", "Witcher 3")], &[], &b, &Overrides::default());
    assert_eq!(p.new_games.len(), 1);
    assert!(p.suggestions.is_empty());
}

#[test]
fn numerals_and_symbols_normalize_to_exact_match() {
    let g = [game("hl", "Half-Life 2")];
    let b = [batch("gog", vec![disc("1", "Half-Life™ II", &[])])];
    assert_eq!(
        run(&g, &[], &b, &Overrides::default()).attachments[0].game_id,
        GameId::new("hl")
    );
}

#[test]
fn fuzzy_is_suggestion_only() {
    let g = [game("hk", "Hollow Knight")];
    let b = [batch("epic", vec![disc("1", "Hollow Knigth", &[])])];
    let p = run(&g, &[], &b, &Overrides::default());
    assert_eq!(p.new_games.len(), 1);
    assert_eq!(p.attachments[0].reason, MatchReason::Created);
    assert_eq!(p.suggestions.len(), 1);
    assert_eq!(p.suggestions[0].candidate, GameId::new("hk"));
    assert!(p.suggestions[0].score >= 0.88);

    let mut ov = Overrides::default();
    ov.dismiss(p.suggestions[0].sources[0].clone(), GameId::new("hk"));
    assert!(run(&g, &[], &b, &ov).suggestions.is_empty());
}

#[test]
fn subtitle_variant_is_suggested() {
    let g = [game("cp", "Cyberpunk 2077")];
    let b = [batch(
        "steam",
        vec![disc("1", "Cyberpunk 2077: Phantom Liberty", &[])],
    )];
    let p = run(&g, &[], &b, &Overrides::default());
    assert_eq!(p.suggestions.len(), 1);
}

#[test]
fn new_entries_from_two_providers_group_deterministically() {
    let steam = batch("steam", vec![disc("1245620", "ELDEN RING", &[])]);
    let epic = batch(
        "epic",
        vec![disc(
            "er",
            "Elden Ring Deluxe Edition",
            &[("steam", "1245620")],
        )],
    );
    let a = run(
        &[],
        &[],
        &[steam.clone(), epic.clone()],
        &Overrides::default(),
    );
    let b = run(&[], &[], &[epic, steam], &Overrides::default());
    assert_eq!(a.new_games.len(), 1);
    assert_eq!(a.attachments.len(), 2);
    assert_eq!(a.new_games, b.new_games);
    let id = &a.new_games[0].game_id;
    assert!(a.attachments.iter().all(|x| x.game_id == *id));
    assert_eq!(
        *id,
        new_game_id("Elden Ring", &ProviderId::new("epic"), "er")
    );
}

#[test]
fn known_sources_stay_put_even_if_title_changes() {
    let (g, s) = witcher_library();
    let b = [batch(
        "steam",
        vec![disc("292030", "Completely Renamed", &[])],
    )];
    let p = run(&g, &s, &b, &Overrides::default());
    assert_eq!(p.attachments[0].reason, MatchReason::Known);
    assert_eq!(p.attachments[0].game_id, GameId::new("w3"));
    assert!(p.new_games.is_empty());
}

#[test]
fn year_conflict_blocks_title_match() {
    let mut old = game("tr", "Tomb Raider");
    old.release_year = Some(1996);
    let b = [batch(
        "steam",
        vec![disc("203160", "Tomb Raider (2013)", &[])],
    )];
    let p = run(&[old.clone()], &[], &b, &Overrides::default());
    assert_eq!(p.new_games.len(), 1);
    assert_eq!(p.new_games[0].release_year, Some(2013));
    assert_eq!(p.new_games[0].title, "Tomb Raider");
    assert!(p.suggestions.is_empty());

    let b = [batch("steam", vec![disc("1", "Tomb Raider (1996)", &[])])];
    assert_eq!(
        run(&[old], &[], &b, &Overrides::default()).attachments[0].game_id,
        GameId::new("tr")
    );
}

#[test]
fn force_merge_beats_everything() {
    let (g, s) = witcher_library();
    let key = SourceKey {
        provider: ProviderId::new("epic"),
        account: None,
        external_id: "weird".into(),
    };
    let mut ov = Overrides::default();
    ov.merge(key.clone(), GameId::new("w3"));
    let b = [batch("epic", vec![disc("weird", "Unrelated Title", &[])])];
    let p = run(&g, &s, &b, &ov);
    assert_eq!(p.attachments[0].reason, MatchReason::Forced);
    assert_eq!(p.attachments[0].game_id, GameId::new("w3"));
}

#[test]
fn split_is_reversible() {
    let (g, mut s) = witcher_library();
    s.push(source("s2", "w3", "epic", "Ladybug"));
    let out = split(&s[1], "The Witcher 3: Wild Hunt (Epic)");
    assert_ne!(out.new_game.game_id, GameId::new("w3"));
    assert_eq!(out.source.game_id, out.new_game.game_id);

    // Apply the split to the library and persist the rule.
    let mut ov = Overrides::default();
    ov.split.push(out.rule.clone());
    let mut g2 = g.clone();
    g2.push(game(out.new_game.game_id.as_str(), &out.new_game.title));
    let s2 = vec![s[0].clone(), out.source.clone()];

    // The split source is refreshed in place and neighbours do not re-attach to it.
    let b = [
        batch(
            "epic",
            vec![disc("Ladybug", "The Witcher 3: Wild Hunt", &[])],
        ),
        batch(
            "gog",
            vec![disc("1207664643", "The Witcher 3: Wild Hunt", &[])],
        ),
    ];
    let p = run(&g2, &s2, &b, &ov);
    let epic = p
        .attachments
        .iter()
        .find(|a| a.key.provider.as_str() == "epic")
        .unwrap();
    assert_eq!(epic.game_id, out.new_game.game_id);
    let gog = p
        .attachments
        .iter()
        .find(|a| a.key.provider.as_str() == "gog")
        .unwrap();
    assert_eq!(gog.game_id, GameId::new("w3"));

    // Reverse: merge the source back.
    ov.merge(out.rule.clone(), GameId::new("w3"));
    assert!(ov.split.is_empty());
    let p = run(&g2, &s2, &b, &ov);
    let epic = p
        .attachments
        .iter()
        .find(|a| a.key.provider.as_str() == "epic")
        .unwrap();
    assert_eq!(
        (epic.game_id.clone(), epic.reason.clone()),
        (GameId::new("w3"), MatchReason::Forced)
    );
}

#[test]
fn split_new_entry_creates_own_game() {
    let (g, s) = witcher_library();
    let key = SourceKey {
        provider: ProviderId::new("epic"),
        account: None,
        external_id: "Ladybug".into(),
    };
    let ov = Overrides {
        split: vec![key],
        ..Default::default()
    };
    let b = [batch(
        "epic",
        vec![disc(
            "Ladybug",
            "The Witcher 3: Wild Hunt",
            &[("steam", "292030")],
        )],
    )];
    let p = run(&g, &s, &b, &ov);
    assert_eq!(p.new_games.len(), 1);
    assert!(p.suggestions.is_empty());
}

#[test]
fn overrides_roundtrip_serde_shape() {
    let mut ov = Overrides::default();
    ov.merge(
        SourceKey {
            provider: ProviderId::new("a"),
            account: Some("me".into()),
            external_id: "1".into(),
        },
        GameId::new("g"),
    );
    assert_eq!(ov.force_merge.len(), 1);
    ov.unmerge(&ov.force_merge[0].source.clone());
    assert!(ov.force_merge.is_empty());
}
