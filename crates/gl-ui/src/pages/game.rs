//! Game page: header art with play/stop, favourite and hide; about, details, notes, achievements,
//! screenshots; playtime stats, owned copies, per-game launch settings, tags and collections,
//! separate cover and header art, and a metadata editor.

use gl_art::Mask;
use gl_core::GameId;
use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, px, relative,
};

use gl_input::controller::UiAction;

use crate::decrypt::Level;

use crate::{
    app::{AppRoot, Route},
    backend::{
        ArtChoice, ArtKind, EditForm, FAVORITE_TAG, GameDetail, GameEdit, LaunchOptions, fmt_ago, fmt_hours, list_or, now_unix,
    },
    components::{BtnKind, InputOutcome, InputState, button, eyebrow, hairline, input_box, list_row, tag},
    focus::add_scroller,
    pages::GmTab,
    pages::provider_label,
    style::{FONT_MONO, Theme, rgb_hsla},
};

/// The text fields on the game page.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GField {
    Args,
    Notes,
    Tag,
    Collection,
    Title,
    Summary,
    Devs,
    Pubs,
    Genres,
    Year,
}

/// Which optional sections of the game page are shown (`game.show_*`). The header, About and the
/// sources card (where each store's copy is launched or installed) are always there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GameSections {
    details: bool,
    achievements: bool,
    notes: bool,
    screenshots: bool,
    playtime: bool,
    duplicates: bool,
}

impl GameSections {
    fn from_prefs(p: &crate::style::Prefs) -> Self {
        Self {
            details: p.bool("game.show_details"),
            achievements: p.bool("game.show_achievements"),
            notes: p.bool("game.show_notes"),
            screenshots: p.bool("game.show_screenshots"),
            playtime: p.bool("game.show_playtime"),
            duplicates: p.bool("game.show_duplicates"),
        }
    }
}

impl AppRoot {
    fn gfield(&self, f: GField) -> &InputState {
        let g = &self.game;
        match f {
            GField::Args => &g.args,
            GField::Notes => &g.notes,
            GField::Tag => &g.tag,
            GField::Collection => &g.collection,
            GField::Title => &g.edit_title,
            GField::Summary => &g.edit_summary,
            GField::Devs => &g.edit_devs,
            GField::Pubs => &g.edit_pubs,
            GField::Genres => &g.edit_genres,
            GField::Year => &g.edit_year,
        }
    }

    fn gfield_mut(&mut self, f: GField) -> &mut InputState {
        let g = &mut self.game;
        match f {
            GField::Args => &mut g.args,
            GField::Notes => &mut g.notes,
            GField::Tag => &mut g.tag,
            GField::Collection => &mut g.collection,
            GField::Title => &mut g.edit_title,
            GField::Summary => &mut g.edit_summary,
            GField::Devs => &mut g.edit_devs,
            GField::Pubs => &mut g.edit_pubs,
            GField::Genres => &mut g.edit_genres,
            GField::Year => &mut g.edit_year,
        }
    }

    /// A text field wired to this page: Enter commits (see [`game_submit`](Self::game_submit)),
    /// Escape leaves the field.
    pub(crate) fn field_el(&self, id: &'static str, f: GField, placeholder: &str, window: &Window, cx: &mut Context<Self>, t: &Theme) -> AnyElement {
        let focused = self.gfield(f).focus.is_focused(window);
        input_box(id, self.gfield(f), placeholder, focused, t)
            .on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                match AppRoot::input_key(ev, this.gfield_mut(f), cx) {
                    InputOutcome::Submit => this.game_submit(f, window, cx),
                    InputOutcome::Cancel => window.focus(&this.focus, cx),
                    _ => {}
                }
                cx.notify();
            }))
            .into_any_element()
    }

    /// The game the page fields act on: the one in the settings dialog, else the open game page.
    fn game_id(&self) -> Option<GameId> {
        if let Some(m) = &self.gm {
            return Some(m.id.clone());
        }
        match &self.route {
            Route::Game(id) => Some(id.clone()),
            _ => None,
        }
    }

    /// Fresh-enough details for `id`: the dialog's copy when it is open for that game, else the page's.
    pub(crate) fn detail_of(&self, id: &GameId) -> Option<GameDetail> {
        let from_modal = self.gm.as_ref().filter(|m| &m.id == id).and_then(|m| m.detail.clone());
        from_modal.or_else(|| self.detail.clone().filter(|d| &d.game.id == id))
    }

    /// Re-read the open game and the lists that show it.
    pub fn reload_game(&mut self, id: &GameId) {
        self.detail = self.backend.game_detail(id);
        if let Some(m) = self.gm.as_mut().filter(|m| &m.id == id) {
            m.detail = self.detail.clone();
        }
        self.home_detail = None;
        self.lib.detail_cache = None;
        self.recent = self.recent_rows(10);
        self.refresh_library();
    }

    /// Fill the text fields from the freshly opened game.
    pub fn load_game_fields(&mut self) {
        let Some(d) = self.detail.clone() else { return };
        self.game.args.set(&d.launch_options.args);
        self.game.notes.set(&d.notes);
        self.game.tag.clear();
        self.game.collection.clear();
        self.game.opts = Default::default();
    }

    /// First visit to a game that is missing details: try to fetch them in the background.
    pub fn maybe_auto_refresh(&mut self, id: &GameId, cx: &mut Context<Self>) {
        let missing = self.detail.as_ref().is_some_and(|d| d.metadata_note.is_some());
        if !missing || !self.game.refreshed.insert(id.clone()) {
            return;
        }
        self.refresh_details(id, false, cx);
    }

    pub fn refresh_details(&mut self, id: &GameId, announce: bool, cx: &mut Context<Self>) {
        if self.game.refreshing {
            return;
        }
        self.game.refreshing = true;
        let gid = id.clone();
        let gid2 = id.clone();
        self.run_bg_nowin(
            cx,
            move |b| b.refresh_metadata(&gid).map_err(|e| e.to_string()),
            move |this, res, cx| {
                this.game.refreshing = false;
                match res {
                    Ok(m) if announce => this.toast(m, cx),
                    Err(e) if announce => this.toast(e, cx),
                    _ => {}
                }
                if matches!(&this.route, Route::Game(g) if *g == gid2) || this.gm.as_ref().is_some_and(|m| m.id == gid2) {
                    this.reload_game(&gid2);
                }
                this.home_detail = None;
                cx.notify();
            },
        );
        cx.notify();
    }

    pub(crate) fn game_submit(&mut self, f: GField, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.game_id() else { return };
        match f {
            GField::Args => {
                let Some(d) = self.detail_of(&id) else { return };
                let opts = LaunchOptions { args: self.game.args.text(), ..d.launch_options.clone() };
                match self.backend.set_launch_options(&id, opts) {
                    Ok(()) => {
                        self.reload_game(&id);
                        self.toast("Launch arguments saved", cx)
                    }
                    Err(e) => self.toast(e.to_string(), cx),
                }
                window.focus(&self.focus, cx);
            }
            GField::Notes => {
                self.save_notes(&id, cx);
                window.focus(&self.focus, cx);
            }
            GField::Tag => self.add_tag(&id, cx),
            GField::Collection => self.create_collection(&id, cx),
            _ => self.save_editor(&id, cx),
        }
    }

    fn save_notes(&mut self, id: &GameId, cx: &mut Context<Self>) {
        match self.backend.set_notes(id, &self.game.notes.text()) {
            Ok(()) => {
                self.detail = self.backend.game_detail(id);
                self.toast("Notes saved", cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
    }

    pub(crate) fn set_tags(&mut self, id: &GameId, tags: Vec<String>, cx: &mut Context<Self>) {
        match self.backend.set_tags(id, tags) {
            Ok(()) => self.reload_game(id),
            Err(e) => self.toast(e.to_string(), cx),
        }
        cx.notify();
    }

    pub(crate) fn add_tag(&mut self, id: &GameId, cx: &mut Context<Self>) {
        let new = self.game.tag.text().trim().to_string();
        let Some(d) = self.detail_of(id) else { return };
        if new.is_empty() {
            return;
        }
        let mut tags = d.game.tags.clone();
        if !tags.iter().any(|t| t.eq_ignore_ascii_case(&new)) {
            tags.push(new);
        }
        self.game.tag.clear();
        self.set_tags(id, tags, cx);
    }

    fn toggle_favorite(&mut self, id: &GameId, cx: &mut Context<Self>) {
        let Some(d) = self.detail_of(id) else { return };
        let mut tags: Vec<String> = d.game.tags.iter().filter(|t| !t.eq_ignore_ascii_case(FAVORITE_TAG)).cloned().collect();
        if !d.favorite() {
            tags.push(FAVORITE_TAG.to_string());
        }
        let now_fav = !d.favorite();
        self.set_tags(id, tags, cx);
        self.toast(if now_fav { "Added to favorites" } else { "Removed from favorites" }, cx);
    }

    pub(crate) fn create_collection(&mut self, id: &GameId, cx: &mut Context<Self>) {
        let name = self.game.collection.text();
        match self.backend.create_collection(&name) {
            Ok(cid) => {
                let _ = self.backend.set_in_collection(id, cid, true);
                self.game.collection.clear();
                self.reload_game(id);
                self.toast(format!("Added to {}", name.trim()), cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
        cx.notify();
    }

    /// Fill the editor fields from a game's current details.
    pub(crate) fn open_editor(&mut self, id: &GameId) {
        let Some(d) = self.detail_of(id) else { return };
        let f = EditForm::of(&d.game);
        self.game.edit_title.set(&f.title);
        self.game.edit_summary.set(&f.summary);
        self.game.edit_devs.set(&f.developers);
        self.game.edit_pubs.set(&f.publishers);
        self.game.edit_genres.set(&f.genres);
        self.game.edit_year.set(&f.year);
    }

    pub(crate) fn save_editor(&mut self, id: &GameId, cx: &mut Context<Self>) {
        let Some(d) = self.detail_of(id) else { return };
        let form = EditForm {
            title: self.game.edit_title.text(),
            summary: self.game.edit_summary.text(),
            developers: self.game.edit_devs.text(),
            publishers: self.game.edit_pubs.text(),
            genres: self.game.edit_genres.text(),
            year: self.game.edit_year.text(),
        };
        let edit = GameEdit::from_form(&d.edit, &d.game, &form);
        match self.backend.set_game_edit(id, edit) {
            Ok(()) => {
                self.reload_game(id);
                self.toast("Details saved", cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
        cx.notify();
    }

    pub(crate) fn clear_edits(&mut self, id: &GameId, cx: &mut Context<Self>) {
        match self.backend.set_game_edit(id, GameEdit::default()) {
            Ok(()) => {
                self.reload_game(id);
                self.open_editor(id);
                self.toast("Back to the fetched details", cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
        cx.notify();
    }

    // ---- duplicates --------------------------------------------------------------------------

    /// Fold the entry `from` into the open game. Reversible: split its copies back out under Owned on.
    fn merge_duplicate(&mut self, from: &GameId, into: &GameId, title: &str, cx: &mut Context<Self>) {
        match self.backend.merge_games(from, into) {
            Ok(_) => {
                self.reload_game(into);
                self.toast(format!("Merged \u{201C}{title}\u{201D} into this game. Split a copy under Owned on to undo."), cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
        cx.notify();
    }

    fn split_copy(&mut self, game: &GameId, source: &gl_core::SourceId, cx: &mut Context<Self>) {
        match self.backend.split_source(game, source) {
            Ok(_) => {
                self.reload_game(game);
                self.toast("Split into its own game. Find it in your library.", cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
        cx.notify();
    }

    fn dismiss_duplicate(&mut self, game: &GameId, other: &GameId, cx: &mut Context<Self>) {
        match self.backend.dismiss_duplicate(game, other) {
            Ok(()) => {
                self.reload_game(game);
                self.toast("Okay, they stay separate", cx);
            }
            Err(e) => self.toast(e.to_string(), cx),
        }
        cx.notify();
    }

    // ---- art ---------------------------------------------------------------------------------

    pub(crate) fn apply_art(&mut self, id: &GameId, kind: ArtKind, choice: ArtChoice, done_msg: String, cx: &mut Context<Self>) {
        let (gid, gid2) = (id.clone(), id.clone());
        self.run_bg_nowin(
            cx,
            move |b| b.set_art(&gid, kind, choice).map_err(|e| e.to_string()),
            move |this, res, cx| {
                match res {
                    Ok(()) => {
                        this.art.borrow_mut().invalidate();
                        this.reload_game(&gid2);
                        this.gm_art_changed(&gid2, kind);
                        this.toast(done_msg, cx);
                    }
                    Err(e) => this.toast(e, cx),
                }
                cx.notify();
            },
        );
    }

    pub(crate) fn pick_art_file(&mut self, id: &GameId, kind: ArtKind, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose an image".into()),
        });
        let gid = id.clone();
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await
                && let Some(p) = paths.into_iter().next()
            {
                let _ = this.update(cx, |this, cx| this.apply_art(&gid, kind, ArtChoice::File(p), "Using your image".into(), cx));
            }
        })
        .detach();
    }

    // ---- options menu ------------------------------------------------------------------------

    /// The "..." button and its dropdown: refresh, hide, and the entries that open the settings dialog.
    fn options_menu(&self, id: &GameId, hidden: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let o = self.game.opts;
        let refreshing = self.game.refreshing;
        let item = |key: &'static str, label: String, t: &Theme| list_row(key, false, t).child(SharedString::from(label));
        let mut menu = div()
            .absolute()
            .top(t.s(38.0))
            .left_0()
            .w(t.s(250.0))
            .py(t.s(6.0))
            .flex()
            .flex_col()
            .bg(rgb_hsla(t.surface, 0.98))
            .border_1()
            .border_color(t.border_strong)
            .shadow(t.glow(1.0));
        let (a, b) = (id.clone(), id.clone());
        let open = |tab: GmTab, id: GameId| {
            cx.listener(move |this, _: &ClickEvent, window, cx| {
                this.game.opts.menu = false;
                this.open_game_modal(&id, tab, window, cx);
            })
        };
        menu = menu
            .child(item("om-refresh", if refreshing { "Fetching details...".into() } else { "Refresh details".into() }, &t).disabled(refreshing).on_click(
                cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.game.opts.menu = false;
                    this.refresh_details(&a, true, cx);
                }),
            ))
            .child(item("om-hide", if hidden { "Unhide game".into() } else { "Hide game".into() }, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.game.opts.menu = false;
                let _ = this.backend.set_hidden(&b, !hidden);
                this.reload_game(&b);
                this.toast(if hidden { "Game is visible again" } else { "Game hidden from library views" }, cx);
            })))
            .child(hairline(&t))
            .child(item("om-launch", "Launch settings".into(), &t).on_click(open(GmTab::Launch, id.clone())))
            .child(item("om-organise", "Tags and collections".into(), &t).on_click(open(GmTab::Organise, id.clone())))
            .child(item("om-art", "Artwork".into(), &t).on_click(open(GmTab::Artwork, id.clone())))
            .child(item("om-edit", "Edit details".into(), &t).on_click(open(GmTab::Details, id.clone())));
        div()
            .relative()
            .child(button("g-options", "...", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.game.opts.menu = !this.game.opts.menu;
                cx.notify();
            })))
            .children(o.menu.then(|| gpui::deferred(menu).with_priority(10)))
            .into_any_element()
    }

    // ---- page --------------------------------------------------------------------------------

    pub fn render_game(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let Route::Game(id) = self.route.clone() else { return div().into_any_element() };
        if self.detail.as_ref().map(|d| &d.game.id) != Some(&id) {
            self.detail = self.backend.game_detail(&id);
            self.load_game_fields();
        }
        let Some(d) = self.detail.clone() else {
            return div().p(t.s(40.0)).child("Game not found").into_any_element();
        };
        let now = now_unix();
        let running = self.backend.running();
        let this_running = running.as_ref() == Some(&id);
        let other_running = running.is_some() && !this_running;
        let installed = d.installed();
        let id_a = id.clone();
        let id_b = id.clone();
        let id_i = id.clone();
        let id_c = id.clone();
        let hero_h = crate::app::game_hero_height(t.scale, t.game_header);
        let pad = t.pad(44.0);
        add_scroller(&self.game.scroll);
        let launching = self.launching.as_ref() == Some(&id);
        let favorite = d.favorite();

        let primary: AnyElement = if this_running {
            button("g-stop", "Stop", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.stop(&id_a, cx))).into_any_element()
        } else if installed && !other_running {
            button("g-play", if launching { "Launching..." } else { "Play" }, BtnKind::Primary, &t)
                .w(t.s(120.0))
                .disabled(launching)
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.play_at(&id_a, "g-play", window, cx)))
                .into_any_element()
        } else if installed {
            button("g-play", "Another game is running", BtnKind::Ghost, &t).into_any_element()
        } else {
            button("g-install", "Install", BtnKind::Primary, &t)
                .w(t.s(120.0))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.install(&id_i, window, cx)))
                .into_any_element()
        };
        let hidden = d.game.hidden;
        let session = if this_running { self.session_started.map(|s| format!("Session {}", fmt_clock(s.elapsed().as_secs()))) } else { None };

        let subtitle = d.chapter.clone().unwrap_or_else(|| {
            let mut bits: Vec<String> = Vec::new();
            if !d.game.developers.is_empty() {
                bits.push(d.game.developers.join(", "));
            }
            if d.game.release_year.is_some() || d.release_date.is_some() {
                bits.push(d.release_label());
            }
            bits.join("  /  ")
        });

        let hero_block = div()
            .absolute()
            .left(pad)
            .bottom(t.s(36.0))
            .max_w(t.s(640.0))
            .flex()
            .flex_col()
            .gap(t.s(10.0))
            .p(t.s(14.0))
            .rounded(t.s(10.0))
            .bg(t.art_scrim)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(10.0))
                    .child(button("g-back", "Back", BtnKind::Subtle, &t).h(t.target(22.0)).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.back(cx))))
                    .child(eyebrow(&d.game.genres.join(" / "), &t)),
            )
            .child(div().text_size(t.s(42.0)).font_weight(FontWeight::BOLD).line_height(t.s(46.0)).child(crate::decrypt::decrypt("game.title", &d.game.title)))
            .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.dim).child(crate::decrypt::decrypt_at(Level::Detail, "game.subtitle", &subtitle)))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(t.s(10.0))
                    .items_center()
                    .mt(t.s(6.0))
                    .child(primary)
                    .child(
                        button("g-fav", if favorite { "Favorited" } else { "Favorite" }, if favorite { BtnKind::Primary } else { BtnKind::Ghost }, &t)
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.toggle_favorite(&id_b, cx))),
                    )
                    .child(self.options_menu(&id_c, hidden, &t, cx))
                    .children(session.map(|s| div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.ok).child(SharedString::from(s)))),
            );

        let g = &d.game;

        // About
        let refreshing = self.game.refreshing;
        let about_text: AnyElement = match g.summary.as_deref().filter(|s| !s.trim().is_empty()) {
            Some(s) => div().text_color(t.dim).line_height(t.s(21.0)).child(crate::decrypt::decrypt_at(Level::Description, "game.about", s)).into_any_element(),
            None => div().text_color(t.faint).line_height(t.s(21.0)).child("No description yet.").into_any_element(),
        };
        let about = div()
            .flex()
            .flex_col()
            .gap(t.s(8.0))
            .p(t.s(12.0))
            .rounded(t.s(10.0))
            .bg(t.art_scrim)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(eyebrow("About", &t))
                    .children(refreshing.then(|| div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child("Fetching..."))),
            )
            .child(about_text)
            .children(d.metadata_note.clone().map(|n| div().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(n))));

        // Metadata rows
        let meta = |k: &str, v: String| -> AnyElement {
            let unknown = v.is_empty() || v == "\u{2014}";
            let shown = if unknown { "Unknown".to_string() } else { v };
            div()
                .flex()
                .justify_between()
                .gap(t.s(12.0))
                .py(t.s(6.0))
                .border_b_1()
                .border_color(t.border)
                .child(div().flex_none().text_color(t.faint).font_family(FONT_MONO).text_size(t.s(11.0)).child(SharedString::from(k.to_uppercase())))
                .child(div().min_w_0().text_color(if unknown { t.faint } else { t.text }).child(crate::decrypt::decrypt_at(Level::Detail, &format!("game.meta.{k}"), &shown)))
                .into_any_element()
        };
        let mut meta_rows = vec![
            meta("Developer", list_or(&g.developers, "")),
            meta("Publisher", list_or(&g.publishers, "")),
            meta("Genres", list_or(&g.genres, "")),
            meta("Release", if d.game.release_year.is_some() || d.release_date.is_some() { d.release_label() } else { String::new() }),
            meta("Rating", g.rating.map(|r| format!("{r:.0} / 100")).unwrap_or_default()),
        ];
        if let Some((a, b)) = d.how_long_to_beat {
            meta_rows.push(meta("How long to beat", format!("{a:.0} h main / {b:.0} h complete")));
        }
        if let Some(p) = &d.protondb {
            meta_rows.push(meta("ProtonDB", p.clone()));
        }

        // Notes
        let id_n = id.clone();
        let notes = div()
            .flex()
            .flex_col()
            .gap(t.s(8.0))
            .child(eyebrow("Notes", &t))
            .children((!d.notes.is_empty()).then(|| div().text_color(t.dim).line_height(t.s(21.0)).child(SharedString::from(d.notes.clone()))))
            .child(self.field_el("g-notes", GField::Notes, "Your notes (Enter to save)", window, cx, &t))
            .child(
                div().flex().child(
                    button("g-notes-save", "Save notes", BtnKind::Ghost, &t)
                        .h(t.target(26.0))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.save_notes(&id_n, cx))),
                ),
            );

        // Achievements
        let achievements: AnyElement = match d.achievements {
            Some((got, total)) if total > 0 => div()
                .flex()
                .flex_col()
                .gap(t.s(6.0))
                .child(eyebrow("Achievements", &t))
                .child(div().font_family(FONT_MONO).text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(format!("{got} of {total} unlocked"))))
                .child(
                    div()
                        .w_full()
                        .h(t.s(8.0))
                        .bg(t.surface2_hsla())
                        .child(div().h_full().w(relative((got as f32 / total as f32).clamp(0.02, 1.0))).bg(t.accent)),
                )
                .into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .gap(t.s(6.0))
                .child(eyebrow("Achievements", &t))
                .child(div().text_color(t.faint).text_size(t.s(12.0)).child("Not reported by this game's stores yet."))
                .into_any_element(),
        };

        // Screenshots as generated art.
        let shots: Vec<AnyElement> = (0..d.screenshots)
            .map(|i| self.art_box(d.game.id.as_str(), 10 + i, (d.hue + i as f32 * 9.0) % 360.0, d.sat, (200.0 * t.scale.min(1.2), 112.0 * t.scale.min(1.2)), Mask::Shot, &t, window, cx))
            .collect();

        let sections = GameSections::from_prefs(self.prefs(cx));
        let left = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(t.s(22.0))
            .child(about)
            .children(sections.details.then(|| div().flex().flex_col().child(eyebrow("Details", &t)).child(div().h(t.s(6.0))).children(meta_rows)))
            .children(sections.achievements.then_some(achievements))
            .children(sections.notes.then_some(notes))
            .children((sections.screenshots && d.screenshots > 0).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(8.0))
                    .child(eyebrow("Screenshots", &t))
                    .child(div().id("shots").flex().gap(t.s(10.0)).overflow_x_scroll().children(shots))
            }));

        let right = div()
            .w(t.s(380.0))
            .flex_none()
            .flex()
            .flex_col()
            .gap(t.s(22.0))
            .children(sections.playtime.then(|| self.playtime_card(&d, &t, now)))
            .child(self.sources_card(&d, &t, this_running, window, cx))
            .children(if sections.duplicates { self.duplicates_card(&d, &t, cx) } else { None });

        let hints = self.hint_bar(&[(UiAction::Up, "Move"), (UiAction::Confirm, "Select"), (UiAction::Context, "Play / stop"), (UiAction::Back, "Back")], &t, cx);
        self.pin_hints(hints);

        let page = div()
            .id("game-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.game.scroll)
            .child(div().relative().w_full().h(px(hero_h)).child(hero_block))
            .child(div().px(pad).pb(t.s(48.0)).flex().gap(t.s(40.0)).child(left).child(right))
;
        div().relative().size_full().child(page).child(crate::components::scrollbar("sb-game", &self.game.scroll, &t)).into_any_element()
    }

    fn playtime_card(&self, d: &GameDetail, t: &Theme, now: i64) -> AnyElement {
        let t = *t;
        let stat = |k: &str, v: String| {
            div()
                .flex()
                .flex_col()
                .gap(t.s(2.0))
                .child(div().font_family(FONT_MONO).text_size(t.s(10.0)).text_color(t.faint).child(SharedString::from(k.to_uppercase())))
                .child(div().text_size(t.s(20.0)).child(crate::decrypt::decrypt_at(Level::Detail, &format!("game.stat.{k}"), &v)))
        };
        let small = |k: &str, v: String| {
            div()
                .flex()
                .justify_between()
                .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(k.to_uppercase())))
                .child(div().font_family(FONT_MONO).text_size(t.s(11.5)).text_color(t.dim).child(crate::decrypt::decrypt_at(Level::Detail, &format!("game.small.{k}"), &v)))
        };
        let p = &d.play;
        let recent: Vec<AnyElement> = p
            .recent
            .iter()
            .map(|s| small(&fmt_ago(Some(s.started_at), now), fmt_hours(s.secs)).into_any_element())
            .collect();
        div()
            .p(t.s(16.0))
            .bg(rgb_hsla(t.surface, 0.76))
            .border_1()
            .border_color(t.border)
            .flex()
            .flex_col()
            .gap(t.s(14.0))
            .child(
                div()
                    .flex()
                    .gap(t.s(28.0))
                    .child(stat("Playtime", fmt_hours(d.playtime_secs())))
                    .child(stat("Last played", fmt_ago(d.last_played(), now)))
                    .child(stat("Sources", d.sources.len().to_string())),
            )
            .children((p.sessions > 0).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(4.0))
                    .child(hairline(&t))
                    .child(small("Sessions", p.sessions.to_string()))
                    .child(small("Average session", fmt_hours(p.average_secs)))
                    .child(small("Longest session", fmt_hours(p.longest_secs)))
                    .child(small("Last 7 days", fmt_hours(p.last_7_days_secs)))
                    .child(small("Last 30 days", fmt_hours(p.last_30_days_secs)))
                    .child(div().h(t.s(4.0)))
                    .child(eyebrow("Recent sessions", &t))
                    .children(recent)
            }))
            .into_any_element()
    }

    fn sources_card(&self, d: &GameDetail, t: &Theme, this_running: bool, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let rows: Vec<AnyElement> = d
            .sources
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let gid = d.game.id.clone();
                let sid = s.id.clone();
                let installed = s.installed;
                let key = format!("src-play-{i}");
                // A lone copy has nothing to be split from.
                let split = (d.sources.len() > 1).then(|| {
                    let (gid, sid) = (d.game.id.clone(), s.id.clone());
                    button(SharedString::from(format!("src-split-{i}")), "Split", BtnKind::Subtle, &t)
                        .h(t.target(24.0))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.split_copy(&gid, &sid, cx)))
                });
                div()
                    .py(t.s(10.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(6.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().flex().items_center().gap(t.s(8.0)).child(div().text_size(t.s(14.0)).child(provider_label(&s.provider.0))).child(tag(if installed { "Installed" } else { "Not installed" }, &t)))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(t.s(6.0))
                                    .children(split)
                                    .child(
                                        button(SharedString::from(key.clone()), "Launch", if installed && !this_running { BtnKind::Ghost } else { BtnKind::Subtle }, &t)
                                            .h(t.target(24.0))
                                            .disabled(!installed || this_running)
                                            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| this.play_source(&gid, sid.clone(), &key, window, cx))),
                                    ),
                            ),
                    )
                    .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(format!(
                        "{}  /  {}  /  {}",
                        s.account.clone().unwrap_or_else(|| "local".into()),
                        fmt_hours(s.playtime_secs),
                        s.size_bytes.map(|b| format!("{:.1} GB", b as f64 / 1e9)).unwrap_or_default()
                    ))))
                    .children(s.install_path.as_ref().map(|p| div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(p.display().to_string()))))
                    .child(hairline(&t))
                    .into_any_element()
            })
            .collect();
        div().flex().flex_col().child(eyebrow("Owned on", &t)).children(rows).into_any_element()
    }

    /// Other entries that look like this game, each with Merge and "Not the same". Hidden when there are none.
    fn duplicates_card(&self, d: &GameDetail, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        if d.duplicates.is_empty() {
            return None;
        }
        let t = *t;
        let rows: Vec<AnyElement> = d
            .duplicates
            .iter()
            .enumerate()
            .map(|(i, dup)| {
                let (this_id, other, title) = (d.game.id.clone(), dup.id.clone(), dup.title.clone());
                let (this_id2, other2) = (this_id.clone(), other.clone());
                let stores = dup.providers.iter().map(|p| provider_label(p)).collect::<Vec<_>>().join(", ");
                div()
                    .py(t.s(10.0))
                    .flex()
                    .flex_col()
                    .gap(t.s(6.0))
                    .child(div().text_size(t.s(14.0)).child(SharedString::from(dup.title.clone())))
                    .child(div().font_family(FONT_MONO).text_size(t.s(10.5)).text_color(t.faint).child(SharedString::from(format!("{stores}  /  {:.0}% match", dup.score * 100.0))))
                    .child(
                        div()
                            .flex()
                            .gap(t.s(6.0))
                            .child(
                                button(SharedString::from(format!("dup-merge-{i}")), "Merge into this game", BtnKind::Ghost, &t)
                                    .h(t.target(24.0))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.merge_duplicate(&other, &this_id, &title, cx))),
                            )
                            .child(
                                button(SharedString::from(format!("dup-no-{i}")), "Not the same", BtnKind::Subtle, &t)
                                    .h(t.target(24.0))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.dismiss_duplicate(&this_id2, &other2, cx))),
                            ),
                    )
                    .child(hairline(&t))
                    .into_any_element()
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .child(eyebrow("Possible duplicates", &t))
                .child(div().pt(t.s(6.0)).text_size(t.s(12.0)).text_color(t.dim).child("These look like the same game. Merging moves their copies, playtime, tags and collections here."))
                .children(rows)
                .into_any_element(),
        )
    }
}

fn fmt_clock(secs: u64) -> String {
    format!("{:02}:{:02}:{:02}", secs / 3600, (secs / 60) % 60, secs % 60)
}

#[cfg(test)]
mod tests {
    use super::{GameSections, fmt_clock};
    use serde_json::json;

    fn prefs(pairs: &[(&str, serde_json::Value)]) -> crate::style::Prefs {
        crate::style::Prefs::new(pairs.iter().map(|(k, v)| (k.to_string(), v.clone())).collect())
    }

    #[test]
    fn game_sections_default_to_all_shown_and_each_toggle_is_independent() {
        let keys = ["game.show_details", "game.show_achievements", "game.show_notes", "game.show_screenshots", "game.show_playtime", "game.show_duplicates"];
        for key in keys {
            assert_eq!(crate::schema::find_def(key).map(|d| d.default), Some(crate::schema::Dv::B(true)), "{key}");
        }
        let all = GameSections::from_prefs(&prefs(&[]));
        assert_eq!(all, GameSections { details: true, achievements: true, notes: true, screenshots: true, playtime: true, duplicates: true });
        assert_eq!(GameSections::from_prefs(&prefs(&[("game.show_notes", json!(false))])), GameSections { notes: false, ..all });
        assert_eq!(GameSections::from_prefs(&prefs(&[("game.show_screenshots", json!(false))])), GameSections { screenshots: false, ..all });
        assert_eq!(GameSections::from_prefs(&prefs(&[("game.show_playtime", json!(false))])), GameSections { playtime: false, ..all });
        assert_eq!(GameSections::from_prefs(&prefs(&[("game.show_duplicates", json!(false))])), GameSections { duplicates: false, ..all });
        // Everything off at once is allowed.
        let off: Vec<_> = keys.iter().map(|k| (*k, json!(false))).collect();
        let none = GameSections::from_prefs(&prefs(&off));
        assert_eq!(none, GameSections { details: false, achievements: false, notes: false, screenshots: false, playtime: false, duplicates: false });
    }

    #[test]
    fn clock_formats() {
        assert_eq!(fmt_clock(3661), "01:01:01");
        assert_eq!(fmt_clock(59), "00:00:59");
    }
}
