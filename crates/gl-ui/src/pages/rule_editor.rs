//! Smart-collection editor: a modal over the library.
//!
//! Left: name and icon, then the rule tree. Each rule is a card with field, operator and value
//! controls; groups nest to any sensible depth and are joined by AND / OR labels. Right: a live
//! preview with the match count, a plain-language summary and sample covers. Everything is
//! reachable with the keyboard or a controller: every control carries a focus node whose key
//! starts with `re-` (the app confines focus to those keys while the editor is open), and
//! Back closes the editor.

use gpui::{
    AnyElement, App, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::{
    app::AppRoot,
    backend::{GameRow, now_unix},
    components::{BtnKind, InputOutcome, button, chip, eyebrow, input_box, scrollbar, segmented},
    focus::add_scroller,
    pages::org::{Pick, RuleEditor},
    rules::{self, Field, FieldKind, Mode, Node, Rule, RuleSet},
    style::{FONT_MONO, FONT_UI, Theme, rgb_hsla},
};

/// Groups nest at most this deep; deeper trees are unreadable and never needed.
const MAX_DEPTH: usize = 4;
/// List fields show at most this many chips (selected ones are always shown).
const MAX_CHIPS: usize = 36;
/// Sample covers in the preview.
const SAMPLES: usize = 8;

fn pkey(path: &[usize]) -> String {
    path.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("-")
}

fn toggle_pick(ed: &mut RuleEditor, path: &[usize], pick: Pick) {
    let cur = (path.to_vec(), pick);
    ed.open = if ed.open.as_ref() == Some(&cur) { None } else { Some(cur) };
}

/// Forget cached text boxes (they are rebuilt from the rules) and close any open picker.
fn reset(ed: &mut RuleEditor) {
    ed.inputs.clear();
    ed.open = None;
}

impl AppRoot {
    /// A click handler that edits the open editor and repaints.
    fn edit_with(cx: &mut Context<Self>, f: impl Fn(&mut RuleEditor) + 'static) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _: &ClickEvent, _, cx| {
            if let Some(ed) = this.org.editor.as_mut() {
                f(ed);
            }
            cx.notify();
        })
    }

    fn rule_input(&self, path: &[usize], slot: u8, field: Field, width: f32, window: &Window, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let st = self.org.editor.as_ref()?.inputs.get(&(path.to_vec(), slot))?;
        let focused = st.focus.is_focused(window);
        let p = path.to_vec();
        Some(
            div()
                .w(t.s(width))
                .flex_none()
                .child(input_box(SharedString::from(format!("re-in-{}-{slot}", pkey(path))), st, field.placeholder(), focused, t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
                    let Some(ed) = this.org.editor.as_mut() else { return };
                    let Some(inp) = ed.inputs.get_mut(&(p.clone(), slot)) else { return };
                    match AppRoot::input_key(ev, inp, cx) {
                        InputOutcome::Changed => {
                            let txt = inp.text();
                            ed.set_value(&p, slot, txt);
                            cx.notify();
                        }
                        InputOutcome::Submit | InputOutcome::Cancel => window.focus(&this.focus, cx),
                        InputOutcome::Moved => cx.notify(),
                        InputOutcome::Ignored => {}
                    }
                })))
                .into_any_element(),
        )
    }

    /// The chips under a rule: field or operator choices while a picker is open, quick values,
    /// and the values to toggle for list fields.
    fn rule_chips(&self, path: &[usize], r: &Rule, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *t;
        let k = pkey(path);
        let mut out = Vec::new();
        let Some(ed) = self.org.editor.as_ref() else { return out };
        let wrap = || div().flex().flex_wrap().items_center().gap(t.s(6.0));
        let heading = |s: &str| div().w_full().pt(t.s(4.0)).child(eyebrow(s, &t)).into_any_element();

        match ed.open.as_ref().filter(|(p, _)| p == path).map(|(_, pick)| *pick) {
            Some(Pick::Field) => {
                for (group, fields) in Field::GROUPS {
                    let mut row = wrap();
                    for f in fields.iter().copied() {
                        let p = path.to_vec();
                        row = row.child(chip(SharedString::from(format!("re-fo-{k}-{}", f.label())), f.label(), f == r.field, &t).on_click(Self::edit_with(cx, move |ed| {
                            if let Some(r) = ed.rule_mut(&p) {
                                r.set_field(f);
                            }
                            reset(ed);
                        })));
                    }
                    out.push(heading(group));
                    out.push(row.into_any_element());
                }
            }
            Some(Pick::Op) => {
                let mut row = wrap();
                for o in r.field.ops().iter().copied() {
                    let p = path.to_vec();
                    row = row.child(chip(SharedString::from(format!("re-oo-{k}-{}", o.label())), r.field.op_label(o), o == r.op, &t).on_click(Self::edit_with(cx, move |ed| {
                        if let Some(r) = ed.rule_mut(&p) {
                            r.set_op(o);
                        }
                        reset(ed);
                    })));
                }
                out.push(row.into_any_element());
            }
            None => {}
        }

        // Quick values for numbers and "within the last N days".
        let presets = r.presets();
        if !presets.is_empty() && r.op.arity() == 1 && matches!(r.field.kind(), FieldKind::Number | FieldKind::Date) {
            let mut row = wrap().pl(t.s(2.0)).child(div().text_size(t.s(11.0)).text_color(t.faint).child("Quick:"));
            for v in presets {
                let (p, v) = (path.to_vec(), *v);
                row = row.child(chip(SharedString::from(format!("re-pre-{k}-{v}")), v, r.value.trim() == v, &t).on_click(Self::edit_with(cx, move |ed| {
                    if let Some(r) = ed.rule_mut(&p) {
                        r.value = v.to_string();
                    }
                    ed.inputs.clear();
                })));
            }
            out.push(row.into_any_element());
        }

        // Studios and series already in the library.
        if r.field.kind() == FieldKind::Text && r.field != Field::Title && r.op.arity() == 1 {
            let found = rules::suggest(&ed.pool, r.field, &r.value, 6);
            if !found.is_empty() {
                let mut row = wrap().pl(t.s(2.0)).child(div().text_size(t.s(11.0)).text_color(t.faint).child("In your library:"));
                for (i, name) in found.into_iter().enumerate() {
                    let (p, v) = (path.to_vec(), name.clone());
                    row = row.child(chip(SharedString::from(format!("re-sug-{k}-{i}")), name, false, &t).on_click(Self::edit_with(cx, move |ed| {
                        if let Some(r) = ed.rule_mut(&p) {
                            r.value = v.clone();
                        }
                        ed.inputs.clear();
                    })));
                }
                out.push(row.into_any_element());
            }
        }

        // Values to toggle for list fields.
        if r.field.kind() == FieldKind::List {
            let mut options = ed.options.choices(r.field);
            let have = r.tokens();
            // A selected value that is no longer offered must stay visible so it can be removed.
            for tok in &have {
                if !options.iter().any(|(v, _)| v.eq_ignore_ascii_case(tok)) {
                    options.push((tok.clone(), tok.clone()));
                }
            }
            let hidden = options.len().saturating_sub(MAX_CHIPS);
            let mut shown = 0;
            let mut row = wrap();
            if options.is_empty() {
                row = row.child(div().text_size(t.s(11.5)).text_color(t.faint).child(match r.field {
                    Field::Tag => "No tags yet. Tag a game by right-clicking it.",
                    Field::Collection => "No collections yet.",
                    _ => "Nothing to choose from yet. Sync or refresh game details to fill this in.",
                }));
            }
            for (value, label) in options {
                let on = have.contains(&value.to_lowercase());
                if !on && shown >= MAX_CHIPS {
                    continue;
                }
                shown += 1;
                let (p, v) = (path.to_vec(), value.clone());
                row = row.child(chip(SharedString::from(format!("re-v-{k}-{value}")), label, on, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(r) = this.org.editor.as_mut().and_then(|ed| ed.rule_mut(&p)) {
                        r.toggle_token(&v);
                    }
                    cx.notify();
                })));
            }
            if hidden > 0 {
                row = row.child(div().text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(format!("+{hidden} more in your library"))));
            }
            out.push(row.into_any_element());
        }
        out
    }

    fn rule_row(&self, path: &[usize], r: &Rule, window: &Window, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let k = pkey(path);
        let open = self.org.editor.as_ref().and_then(|e| e.open.clone());
        let open_here = open.as_ref().filter(|(p, _)| p == path).map(|(_, pick)| *pick);
        let (pf, po, pr) = (path.to_vec(), path.to_vec(), path.to_vec());
        let kind = r.field.kind();
        let complete = r.is_complete();

        let picker = |id: String, label: String, on: bool| button(SharedString::from(id), label, if on { BtnKind::Primary } else { BtnKind::Ghost }, &t).h(t.target(30.0));
        let field_btn = picker(format!("re-f-{k}"), format!("{} \u{25BE}", r.field.label()), open_here == Some(Pick::Field))
            .min_w(t.s(150.0))
            .on_click(Self::edit_with(cx, move |ed| toggle_pick(ed, &pf, Pick::Field)));
        let mut line = div().flex().flex_wrap().items_center().gap(t.s(8.0)).child(
            // Status pip: lit once the rule is complete and counted.
            div().w(t.s(6.0)).h(t.s(6.0)).flex_none().bg(if complete { t.accent } else { t.border_strong }),
        );
        line = line.child(field_btn);
        let op_btn = picker(format!("re-o-{k}"), format!("{} \u{25BE}", r.field.op_label(r.op)), open_here == Some(Pick::Op))
            .min_w(t.s(if kind == FieldKind::Bool { 70.0 } else { 120.0 }))
            .on_click(Self::edit_with(cx, move |ed| toggle_pick(ed, &po, Pick::Op)));
        line = line.child(op_btn);

        if matches!(kind, FieldKind::Text | FieldKind::Number | FieldKind::Date) && r.op.arity() > 0 {
            let width = match kind {
                FieldKind::Text => 220.0,
                FieldKind::Date if !r.op.is_relative() => 124.0,
                _ => 92.0,
            };
            let unit = |s: Option<&'static str>| s.map(|s| div().text_color(t.dim).text_size(t.s(12.0)).child(s).into_any_element());
            if let Some(i) = self.rule_input(path, 0, r.field, width, window, &t, cx) {
                line = line.child(i);
            }
            if r.op.arity() == 2 {
                line = line.child(div().text_color(t.dim).text_size(t.s(12.0)).child("and"));
                if let Some(i) = self.rule_input(path, 1, r.field, width, window, &t, cx) {
                    line = line.child(i);
                }
            }
            line = line.children(unit(r.op.suffix().or(r.field.unit())));
        }

        let hint = if let Some(p) = r.problem() {
            Some((p, t.danger))
        } else if !complete {
            Some((if kind == FieldKind::List { "Pick at least one value" } else { "Needs a value. Until then this rule is ignored." }, t.faint))
        } else {
            None
        };
        let remove = button(SharedString::from(format!("re-x-{k}")), "Remove", BtnKind::Subtle, &t).h(t.target(30.0)).on_click(Self::edit_with(cx, move |ed| {
            ed.rules.remove(&pr);
            reset(ed);
        }));
        line = line.child(div().ml_auto().child(remove));

        let mut col = div()
            .flex()
            .flex_col()
            .gap(t.s(8.0))
            .px(t.s(12.0))
            .py(t.s(10.0))
            .bg(t.surface2_hsla())
            .border_1()
            .border_color(if open_here.is_some() { t.accent } else { t.border })
            .child(line);
        if let Some((msg, color)) = hint {
            col = col.child(div().pl(t.s(14.0)).text_size(t.s(11.5)).text_color(color).child(msg));
        }
        let chips = self.rule_chips(path, r, &t, cx);
        if !chips.is_empty() {
            col = col.child(div().flex().flex_col().gap(t.s(6.0)).pl(t.s(14.0)).children(chips));
        }
        col.into_any_element()
    }

    /// Children of a rule set (the root when `group` is empty), recursively, joined by AND / OR.
    fn rule_nodes(&self, group: &[usize], set: &RuleSet, window: &Window, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *t;
        let mut out = Vec::new();
        for (i, n) in set.nodes.iter().enumerate() {
            let mut path = group.to_vec();
            path.push(i);
            if i > 0 {
                out.push(
                    div()
                        .pl(t.s(14.0))
                        .font_family(FONT_MONO)
                        .text_size(t.s(10.0))
                        .text_color(t.faint)
                        .child(if set.mode == Mode::All { "AND" } else { "OR" })
                        .into_any_element(),
                );
            }
            match n {
                Node::Rule(r) => out.push(self.rule_row(&path, r, window, &t, cx)),
                Node::Group(g) => out.push(self.rule_group(&path, g, window, &t, cx)),
            }
        }
        out
    }

    fn mode_toggle(&self, id: String, path: Vec<usize>, mode: Mode, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let h = cx.entity();
        segmented(&id, &["All", "Any"], if mode == Mode::All { 0 } else { 1 }, t, move |i, _, cx| {
            let path = path.clone();
            h.update(cx, |this, cx| {
                if let Some(g) = this.org.editor.as_mut().and_then(|e| e.group_mut(&path)) {
                    g.mode = if i == 0 { Mode::All } else { Mode::Any };
                }
                cx.notify();
            })
        })
    }

    /// "Add rule" / "Add group" for the set at `group`. A new rule opens its field picker so
    /// choosing what to filter on is the first step.
    fn add_buttons(&self, k: &str, group: Vec<usize>, allow_group: bool, primary: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let g1 = group.clone();
        let kind = if primary { BtnKind::Primary } else { BtnKind::Ghost };
        let mut row = div().flex().gap(t.s(8.0)).child(button(SharedString::from(format!("re-add-{k}")), "+ Add rule", kind, t).h(t.target(30.0)).on_click(Self::edit_with(cx, move |ed| {
            if let Some(g) = ed.group_mut(&g1) {
                g.nodes.push(Node::Rule(Rule::new(Field::Title)));
                let mut path = g1.clone();
                path.push(g.nodes.len() - 1);
                ed.inputs.clear();
                ed.open = Some((path, Pick::Field));
            }
        })));
        if allow_group {
            row = row.child(button(SharedString::from(format!("re-addg-{k}")), "+ Add group", BtnKind::Ghost, t).h(t.target(30.0)).on_click(Self::edit_with(cx, move |ed| {
                if let Some(g) = ed.group_mut(&group) {
                    g.nodes.push(Node::Group(RuleSet::new(Mode::Any)));
                    let mut path = group.clone();
                    path.push(g.nodes.len() - 1);
                    // Start the group with one rule, picking its field.
                    if let Some(Node::Group(sub)) = ed.rules.node_mut(&path) {
                        sub.nodes.push(Node::Rule(Rule::new(Field::Title)));
                    }
                    path.push(0);
                    ed.inputs.clear();
                    ed.open = Some((path, Pick::Field));
                }
            })));
        }
        row.into_any_element()
    }

    fn rule_group(&self, path: &[usize], g: &RuleSet, window: &Window, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let k = pkey(path);
        let p = path.to_vec();
        let depth = path.len();
        let rail = if depth % 2 == 1 { t.accent } else { t.border_strong };
        let mut col = div()
            .relative()
            .flex()
            .flex_col()
            .gap(t.s(8.0))
            .pl(t.s(16.0))
            .pr(t.s(10.0))
            .py(t.s(10.0))
            .border_1()
            .border_color(t.border)
            .bg(rgb_hsla(t.bg, 0.35))
            .child(div().absolute().left_0().top_0().bottom_0().w(px(3.0)).bg(rail))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(t.s(8.0))
                    .child(div().text_color(t.dim).text_size(t.s(12.5)).child("Group: match"))
                    .child(self.mode_toggle(format!("re-gm-{k}"), path.to_vec(), g.mode, &t, cx))
                    .child(div().text_color(t.dim).text_size(t.s(12.5)).child("of"))
                    .child(div().ml_auto().child(button(SharedString::from(format!("re-gx-{k}")), "Remove group", BtnKind::Subtle, &t).h(t.target(30.0)).on_click(Self::edit_with(cx, move |ed| {
                        ed.rules.remove(&p);
                        reset(ed);
                    })))),
            );
        if g.nodes.is_empty() {
            col = col.child(div().text_size(t.s(11.5)).text_color(t.faint).child("Empty group. It is ignored until you add a rule."));
        }
        col.children(self.rule_nodes(path, g, window, &t, cx)).child(self.add_buttons(&k, path.to_vec(), depth < MAX_DEPTH, false, &t, cx)).into_any_element()
    }

    /// Shown instead of the rule list while there are no rules.
    fn rules_empty(&self, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let mut starters = div().flex().flex_wrap().gap(t.s(6.0));
        for (i, (label, rule)) in rules::starters().into_iter().enumerate() {
            starters = starters.child(chip(SharedString::from(format!("re-st-{i}")), label, false, &t).on_click(Self::edit_with(cx, move |ed| {
                ed.rules.nodes.push(Node::Rule(rule.clone()));
                ed.inputs.clear();
            })));
        }
        div()
            .flex()
            .flex_col()
            .gap(t.s(10.0))
            .p(t.s(20.0))
            .border_1()
            .border_color(t.border_strong)
            .child(div().font_weight(FontWeight::SEMIBOLD).child("No rules yet"))
            .child(div().text_color(t.dim).text_size(t.s(12.5)).child("Until you add a rule this collection holds every game in your library. Each rule narrows it down, and the preview updates as you go."))
            .child(self.add_buttons("root", vec![], false, true, &t, cx))
            .child(div().pt(t.s(4.0)).child(eyebrow("Or start from", &t)))
            .child(starters)
            .into_any_element()
    }

    /// The live preview column.
    #[allow(clippy::too_many_arguments)]
    fn rule_preview(&self, matched: &[GameRow], n: usize, total: usize, active: usize, summary: String, t: &Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let frac = if total == 0 { 0.0 } else { n as f32 / total as f32 };
        let verdict: String = if total == 0 {
            "Your library is empty.".into()
        } else if active == 0 {
            "No rules yet, so every game matches.".into()
        } else if n == 0 {
            "No games match. Loosen a rule, or switch Match all to Match any.".into()
        } else if n == total {
            "Every game matches. Add a rule to narrow it down.".into()
        } else {
            format!("{:.0}% of your library", frac * 100.0)
        };
        let mut covers = div().flex().flex_wrap().gap(t.s(8.0));
        for r in matched.iter().take(SAMPLES) {
            covers = covers.child(self.cover(r, 58.0, &t, window, cx));
        }
        let rest = n.saturating_sub(SAMPLES.min(matched.len()));
        div()
            .w(t.s(300.0))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .gap(t.s(12.0))
            .p(t.s(20.0))
            .border_l_1()
            .border_color(t.border)
            .bg(rgb_hsla(t.bg, 0.4))
            .child(eyebrow("Live preview", &t))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(t.s(8.0))
                    .child(div().font_family(FONT_MONO).text_size(t.s(40.0)).line_height(t.s(42.0)).text_color(if n == 0 && active > 0 { t.danger } else { t.accent_hi }).child(SharedString::from(n.to_string())))
                    .child(div().pb(t.s(4.0)).text_color(t.dim).text_size(t.s(12.5)).child(SharedString::from(format!("of {total} games")))),
            )
            .child(div().w_full().h(t.s(4.0)).bg(t.border).child(div().h_full().w(gpui::relative(frac.clamp(0.0, 1.0))).bg(t.accent)))
            .child(div().text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(verdict)))
            .child(div().flex().flex_col().gap(t.s(2.0)).child(eyebrow("In plain words", &t)).child(div().text_size(t.s(12.0)).text_color(t.text).child(SharedString::from(format!("Games where {summary}.")))))
            .child(if matched.is_empty() {
                div().into_any_element()
            } else {
                div()
                    .flex()
                    .flex_col()
                    .gap(t.s(8.0))
                    .child(eyebrow("Sample", &t))
                    .child(covers)
                    .children((rest > 0).then(|| div().text_size(t.s(11.5)).text_color(t.faint).child(SharedString::from(format!("+{rest} more")))))
                    .into_any_element()
            })
            .into_any_element()
    }

    pub fn render_rule_editor(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.org.editor.as_ref()?;
        self.editor_prepare(cx);
        add_scroller(&self.org.editor_scroll);
        let t = *t;
        let ed = self.org.editor.as_ref()?;
        let now = now_unix();
        let matched: Vec<GameRow> = ed.matching(&self.org.memberships, now).into_iter().take(SAMPLES).cloned().collect();
        let n = ed.matching(&self.org.memberships, now).len();
        let total = ed.pool.len();
        let existing = ed.id;
        let mode = ed.rules.mode;
        let active = ed.rules.active_rules();
        let icon = ed.icon.clone();
        let rules = ed.rules.clone();
        let summary = rules.describe_with(&|f, tok| ed.options.label(f, tok));
        let name_focused = self.org.name.focus.is_focused(window);
        let name_empty = self.org.name.text().trim().is_empty();
        let vw = f32::from(window.viewport_size().width);
        let max_h = f32::from(window.viewport_size().height) * 0.9;
        let wide = vw > 880.0;

        // Header: icon preview, name, icon choices.
        let name = input_box("re-name", &self.org.name, "Name, e.g. Short co-op games", name_focused, &t).on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            match AppRoot::input_key(ev, &mut this.org.name, cx) {
                InputOutcome::Submit | InputOutcome::Cancel => window.focus(&this.focus, cx),
                InputOutcome::Changed | InputOutcome::Moved => cx.notify(),
                InputOutcome::Ignored => {}
            }
        }));
        let mut icons = div().flex().flex_wrap().items_center().gap(t.s(6.0));
        icons = icons.child(chip("re-ic-none", "None", icon.is_none(), &t).on_click(Self::edit_with(cx, |ed| ed.icon = None)));
        for (i, g) in rules::ICONS.iter().enumerate() {
            icons = icons.child(chip(SharedString::from(format!("re-ic-{i}")), *g, icon.as_deref() == Some(*g), &t).font_family(FONT_UI).on_click(Self::edit_with(cx, move |ed| ed.icon = Some(g.to_string()))));
        }
        let header = div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(t.s(10.0))
            .px(t.s(24.0))
            .pt(t.s(18.0))
            .pb(t.s(14.0))
            .border_b_1()
            .border_color(t.border)
            .child(eyebrow(if existing.is_some() { "Edit smart collection" } else { "New smart collection" }, &t))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(t.s(10.0))
                    .child(
                        div()
                            .w(t.s(36.0))
                            .h(t.s(36.0))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .border_1()
                            .border_color(t.border_strong)
                            .bg(t.surface2_hsla())
                            .font_family(FONT_UI)
                            .text_size(t.s(18.0))
                            .text_color(if icon.is_some() { t.accent_hi } else { t.faint })
                            .child(SharedString::from(icon.clone().unwrap_or_else(|| "\u{2022}".into()))),
                    )
                    .child(div().flex_1().min_w_0().child(name)),
            )
            .child(div().flex().flex_wrap().items_center().gap(t.s(8.0)).child(div().text_size(t.s(11.5)).text_color(t.faint).child("Icon")).child(icons));

        // Rule tree.
        let rules_section: AnyElement = if rules.nodes.is_empty() {
            self.rules_empty(&t, cx)
        } else {
            div()
                .flex()
                .flex_col()
                .gap(t.s(8.0))
                .children(self.rule_nodes(&[], &rules, window, &t, cx))
                .child(div().pt(t.s(4.0)).child(self.add_buttons("root", vec![], true, false, &t, cx)))
                .into_any_element()
        };
        let body = div()
            .id("rule-editor-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.org.editor_scroll)
            .px(t.s(24.0))
            .py(t.s(18.0))
            .flex()
            .flex_col()
            .gap(t.s(14.0))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(t.s(10.0))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child("Show games that match"))
                    .child(self.mode_toggle("re-mode".into(), vec![], mode, &t, cx))
                    .child(div().text_color(t.dim).child("of these rules")),
            )
            .child(rules_section)
            .child(if wide { div().into_any_element() } else { div().text_size(t.s(12.0)).text_color(t.dim).child(SharedString::from(format!("Games where {summary}."))).into_any_element() });

        let status = if active == 0 { format!("All {total} games (no rules set)") } else { format!("{n} of {total} games match") };
        let footer = div()
            .flex_none()
            .px(t.s(24.0))
            .py(t.s(12.0))
            .border_t_1()
            .border_color(t.border)
            .flex()
            .items_center()
            .gap(t.s(12.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(if name_empty {
                        div().text_size(t.s(12.0)).text_color(t.faint).child("Give it a name to save.").into_any_element()
                    } else if !wide {
                        div().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(status)).into_any_element()
                    } else {
                        div().into_any_element()
                    }),
            )
            .children(existing.map(|id| button("re-delete", "Delete", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.ask_delete_smart(id, cx)))))
            .child(button("re-cancel", "Cancel", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.close_rule_editor(cx))))
            .child(button("re-save", if existing.is_some() { "Save changes" } else { "Create collection" }, BtnKind::Primary, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_rule_editor(cx))));

        let main = div().flex_1().min_w_0().h_full().flex().flex_col().child(header).child(div().relative().flex_1().min_h_0().child(body).child(scrollbar("sb-rule-editor", &self.org.editor_scroll, &t))).child(footer);
        let mut panel = div()
            .relative()
            .w(t.s(1040.0))
            .max_w_full()
            .h(px(max_h))
            .flex()
            .bg(t.surface_hsla())
            .border_1()
            .border_color(t.border_strong)
            .child(main);
        if wide {
            panel = panel.child(self.rule_preview(&matched, n, total, active, summary, &t, window, cx));
        }

        Some(
            div()
                .id("rule-editor-scrim")
                .absolute()
                .top_0()
                .left_0()
                .size_full()
                .occlude()
                .bg(t.scrim)
                .flex()
                .items_center()
                .justify_center()
                .p(t.s(24.0))
                .child(panel)
                .into_any_element(),
        )
    }
}
