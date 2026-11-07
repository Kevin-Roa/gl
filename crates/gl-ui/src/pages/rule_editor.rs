//! Smart-collection rule builder: a modal over the library with rule rows (field, operator
//! and value pickers), nested groups, and a live match count.

use gpui::{
    AnyElement, ClickEvent, Context, FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};

use crate::{
    app::AppRoot,
    backend::now_unix,
    components::{BtnKind, InputOutcome, button, chip, eyebrow, input_box, scrollbar, segmented},
    pages::org::Pick,
    rules::{Field, FieldKind, Mode, Node, Rule, RuleSet},
    style::{FONT_MONO, Theme, rgb_hsla},
};

fn pkey(path: &[usize]) -> String {
    path.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("-")
}

fn placeholder(f: Field) -> &'static str {
    match f {
        Field::Title => "text",
        Field::Playtime => "hours",
        Field::LastPlayed => "days",
        Field::ReleaseYear => "e.g. 2015",
        Field::Rating => "0-100",
        _ => "",
    }
}

impl AppRoot {
    fn rule_input(&self, path: &[usize], slot: u8, field: Field, window: &Window, t: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let st = self.org.editor.as_ref()?.inputs.get(&(path.to_vec(), slot))?;
        let focused = st.focus.is_focused(window);
        let p = path.to_vec();
        Some(
            div()
                .w(t.s(if field.kind() == FieldKind::Text { 200.0 } else { 100.0 }))
                .child(input_box(SharedString::from(format!("re-in-{}-{slot}", pkey(path))), st, placeholder(field), focused, t).on_key_down(cx.listener(move |this, ev: &KeyDownEvent, window, cx| {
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

    fn rule_row(&self, path: &[usize], r: &Rule, window: &Window, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let k = pkey(path);
        let open = self.org.editor.as_ref().and_then(|e| e.open.clone());
        let is_open = |p: Pick| open.as_ref().is_some_and(|(op, pk)| op == path && *pk == p);
        let (pf, po, pr) = (path.to_vec(), path.to_vec(), path.to_vec());

        let field_btn = button(SharedString::from(format!("re-f-{k}")), r.field.label(), if is_open(Pick::Field) { BtnKind::Primary } else { BtnKind::Ghost }, &t)
            .h(t.target(28.0))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(ed) = this.org.editor.as_mut() {
                    ed.open = if ed.open == Some((pf.clone(), Pick::Field)) { None } else { Some((pf.clone(), Pick::Field)) };
                }
                cx.notify();
            }));
        let op_btn = button(SharedString::from(format!("re-o-{k}")), r.op.label(), if is_open(Pick::Op) { BtnKind::Primary } else { BtnKind::Ghost }, &t)
            .h(t.target(28.0))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(ed) = this.org.editor.as_mut() {
                    ed.open = if ed.open == Some((po.clone(), Pick::Op)) { None } else { Some((po.clone(), Pick::Op)) };
                }
                cx.notify();
            }));
        let remove = button(SharedString::from(format!("re-x-{k}")), "Remove", BtnKind::Subtle, &t).h(t.target(28.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if let Some(ed) = this.org.editor.as_mut() {
                ed.rules.remove(&pr);
                ed.inputs.clear();
                ed.open = None;
            }
            cx.notify();
        }));

        let mut line = div().flex().flex_wrap().items_center().gap(t.s(8.0)).child(field_btn).child(op_btn);
        let kind = r.field.kind();
        if matches!(kind, FieldKind::Text | FieldKind::Number | FieldKind::Date) {
            if let Some(i) = self.rule_input(path, 0, r.field, window, &t, cx) {
                line = line.child(i);
            }
            if r.op.arity() == 2 {
                line = line.child(div().text_color(t.dim).text_size(t.s(12.0)).child("and"));
                if let Some(i) = self.rule_input(path, 1, r.field, window, &t, cx) {
                    line = line.child(i);
                }
            }
        }
        line = line.child(div().ml_auto().child(remove));

        let mut col = div().flex().flex_col().gap(t.s(6.0)).py(t.s(6.0)).child(line);
        if let Some((_, pick)) = open.as_ref().filter(|(op, _)| op == path) {
            let mut chips = div().flex().flex_wrap().gap(t.s(6.0)).pl(t.s(8.0));
            match pick {
                Pick::Field => {
                    for f in Field::ALL {
                        let p = path.to_vec();
                        chips = chips.child(chip(SharedString::from(format!("re-fo-{k}-{}", f.label())), f.label(), f == r.field, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(ed) = this.org.editor.as_mut() {
                                if let Some(r) = ed.rule_mut(&p) {
                                    r.set_field(f);
                                }
                                ed.inputs.clear();
                                ed.open = None;
                            }
                            cx.notify();
                        })));
                    }
                }
                Pick::Op => {
                    for o in r.field.ops() {
                        let (p, o) = (path.to_vec(), *o);
                        chips = chips.child(chip(SharedString::from(format!("re-oo-{k}-{}", o.label())), o.label(), o == r.op, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(ed) = this.org.editor.as_mut() {
                                if let Some(r) = ed.rule_mut(&p) {
                                    r.set_op(o);
                                }
                                ed.inputs.clear();
                                ed.open = None;
                            }
                            cx.notify();
                        })));
                    }
                }
            }
            col = col.child(chips);
        }
        if kind == FieldKind::List
            && let Some(ed) = self.org.editor.as_ref()
        {
            let options: Vec<(String, String)> = match r.field {
                Field::Tag => ed.options.tags.iter().map(|x| (x.clone(), x.clone())).collect(),
                Field::Genre => ed.options.genres.iter().map(|x| (x.clone(), x.clone())).collect(),
                Field::Store => ed.options.stores.clone(),
                Field::Collection => ed.options.collections.iter().map(|(id, n)| (id.to_string(), n.clone())).collect(),
                _ => vec![],
            };
            let have = r.tokens();
            let mut chips = div().flex().flex_wrap().gap(t.s(6.0)).pl(t.s(8.0));
            if options.is_empty() {
                chips = chips.child(div().text_size(t.s(11.5)).text_color(t.faint).child(match r.field {
                    Field::Tag => "No tags yet. Tag a game by right-clicking it.",
                    Field::Collection => "No collections yet.",
                    _ => "Nothing to choose from yet.",
                }));
            }
            for (value, label) in options {
                let on = have.contains(&value.to_lowercase());
                let p = path.to_vec();
                let v = value.clone();
                chips = chips.child(chip(SharedString::from(format!("re-v-{k}-{value}")), label, on, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    if let Some(r) = this.org.editor.as_mut().and_then(|ed| ed.rule_mut(&p)) {
                        r.toggle_token(&v);
                    }
                    cx.notify();
                })));
            }
            col = col.child(chips);
        }
        col.into_any_element()
    }

    /// Children of a rule set (the root when `group` is empty), recursively.
    fn rule_nodes(&self, group: &[usize], set: &RuleSet, window: &Window, t: &Theme, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let t = *t;
        let mut out = Vec::new();
        for (i, n) in set.nodes.iter().enumerate() {
            let mut path = group.to_vec();
            path.push(i);
            match n {
                Node::Rule(r) => out.push(self.rule_row(&path, r, window, &t, cx)),
                Node::Group(g) => out.push(self.rule_group(&path, g, window, &t, cx)),
            }
        }
        out
    }

    fn mode_toggle(&self, id: String, path: Vec<usize>, mode: Mode, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let h = cx.entity();
        segmented(&id, &["Match all", "Match any"], if mode == Mode::All { 0 } else { 1 }, t, move |i, _, cx| {
            let path = path.clone();
            h.update(cx, |this, cx| {
                if let Some(g) = this.org.editor.as_mut().and_then(|e| e.group_mut(&path)) {
                    g.mode = if i == 0 { Mode::All } else { Mode::Any };
                }
                cx.notify();
            })
        })
    }

    fn add_buttons(&self, k: &str, group: Vec<usize>, allow_group: bool, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let g1 = group.clone();
        let mut row = div().flex().gap(t.s(8.0)).pt(t.s(4.0)).child(button(SharedString::from(format!("re-add-{k}")), "Add rule", BtnKind::Ghost, t).h(t.target(28.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            if let Some(g) = this.org.editor.as_mut().and_then(|e| e.group_mut(&g1)) {
                g.nodes.push(Node::Rule(Rule::new(Field::Tag)));
            }
            cx.notify();
        })));
        if allow_group {
            row = row.child(button(SharedString::from(format!("re-addg-{k}")), "Add group", BtnKind::Ghost, t).h(t.target(28.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                if let Some(g) = this.org.editor.as_mut().and_then(|e| e.group_mut(&group)) {
                    let mut sub = RuleSet::new(Mode::Any);
                    sub.nodes.push(Node::Rule(Rule::new(Field::Tag)));
                    g.nodes.push(Node::Group(sub));
                }
                cx.notify();
            })));
        }
        row.into_any_element()
    }

    fn rule_group(&self, path: &[usize], g: &RuleSet, window: &Window, t: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let t = *t;
        let k = pkey(path);
        let p = path.to_vec();
        div()
            .flex()
            .flex_col()
            .gap(t.s(2.0))
            .my(t.s(6.0))
            .p(t.s(10.0))
            .border_1()
            .border_color(t.border_strong)
            .bg(rgb_hsla(t.surface, 0.5))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().flex().items_center().gap(t.s(8.0)).child(eyebrow("Group", &t)).child(self.mode_toggle(format!("re-gm-{k}"), path.to_vec(), g.mode, &t, cx)))
                    .child(button(SharedString::from(format!("re-gx-{k}")), "Remove group", BtnKind::Subtle, &t).h(t.target(26.0)).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        if let Some(ed) = this.org.editor.as_mut() {
                            ed.rules.remove(&p);
                            ed.inputs.clear();
                            ed.open = None;
                        }
                        cx.notify();
                    }))),
            )
            .children(self.rule_nodes(path, g, window, &t, cx))
            .child(self.add_buttons(&k, path.to_vec(), false, &t, cx))
            .into_any_element()
    }

    pub fn render_rule_editor(&mut self, t: &Theme, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.org.editor.as_ref()?;
        self.editor_prepare(cx);
        let t = *t;
        let ed = self.org.editor.as_ref()?;
        let now = now_unix();
        let matched = ed.matching(&self.org.memberships, now);
        let total = ed.pool.len();
        let sample = matched.iter().take(5).map(|r| r.title.clone()).collect::<Vec<_>>().join(", ");
        let n = matched.len();
        let existing = ed.id;
        let mode = ed.rules.mode;
        let active = ed.rules.active_rules();
        let name_focused = self.org.name.focus.is_focused(window);
        let nodes = self.rule_nodes(&[], &ed.rules.clone(), window, &t, cx);
        let max_h = f32::from(window.viewport_size().height) * 0.88;

        let name = input_box("re-name", &self.org.name, "Name, e.g. Short co-op games", name_focused, &t).on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
            match AppRoot::input_key(ev, &mut this.org.name, cx) {
                InputOutcome::Submit | InputOutcome::Cancel => window.focus(&this.focus, cx),
                InputOutcome::Changed | InputOutcome::Moved => cx.notify(),
                InputOutcome::Ignored => {}
            }
        }));

        let body = div()
            .id("rule-editor-body")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.org.editor_scroll)
            .p(t.s(20.0))
            .flex()
            .flex_col()
            .gap(t.s(10.0))
            .child(name)
            .child(div().flex().items_center().gap(t.s(10.0)).pt(t.s(6.0)).child(div().text_color(t.dim).child("Show games that")).child(self.mode_toggle("re-mode".into(), vec![], mode, &t, cx)).child(div().text_color(t.dim).child("of these rules")))
            .children(nodes)
            .child(self.add_buttons("root", vec![], true, &t, cx));

        let footer = div()
            .flex_none()
            .px(t.s(20.0))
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
                    .flex()
                    .flex_col()
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(SharedString::from(if active == 0 { format!("All {total} games (no rules set)") } else { format!("{n} of {total} games match") })))
                    .child(div().overflow_hidden().whitespace_nowrap().font_family(FONT_MONO).text_size(t.s(11.0)).text_color(t.faint).child(SharedString::from(sample))),
            )
            .children(existing.map(|id| button("re-delete", "Delete", BtnKind::Danger, &t).on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.delete_smart(id, cx)))))
            .child(button("re-cancel", "Cancel", BtnKind::Ghost, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.org.editor = None;
                cx.notify();
            })))
            .child(button("re-save", "Save", BtnKind::Primary, &t).on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_rule_editor(cx))));

        let panel = div()
            .relative()
            .w(t.s(720.0))
            .max_w_full()
            .h(px(max_h))
            .flex()
            .flex_col()
            .bg(t.surface_hsla())
            .border_1()
            .border_color(t.border_strong)
            .child(
                div()
                    .flex_none()
                    .px(t.s(20.0))
                    .pt(t.s(16.0))
                    .child(eyebrow(if existing.is_some() { "Edit smart collection" } else { "New smart collection" }, &t)),
            )
            .child(div().relative().flex_1().min_h_0().child(body).child(scrollbar("sb-rule-editor", &self.org.editor_scroll, &t)))
            .child(footer);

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
