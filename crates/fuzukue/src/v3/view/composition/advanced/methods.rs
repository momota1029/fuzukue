use super::*;

fn name(key: &'static str) -> &'static str {
    match key {
        "layout" => tr!("v3-compose-basis"),
        "line_breaks" => tr!("v3-compose-lines"),
        "page_breaks" => tr!("v3-compose-pages"),
        "display_breaks" => tr!("v3-compose-displays"),
        "hyphen_patterns" => tr!("v3-compose-patterns"),
        "japanese" => tr!("v3-compose-japanese"),
        "equations" => tr!("v3-compose-equations"),
        "tags" => tr!("v3-compose-tags"),
        "mathtools" => tr!("v3-compose-braces"),
        "xurl" => tr!("v3-compose-xurl"),
        "microtype" => tr!("v3-compose-optical"),
        "overfull" => tr!("v3-compose-overfull"),
        "ragged_bottom" => tr!("v3-compose-ragged"),
        "english" => tr!("v3-compose-dictionary"),
        "lmodern" => "Latin Modern",
        _ => key,
    }
}

fn choice(key: &str, value: &'static str) -> &'static str {
    match value {
        r#""tex""# if key == "display_breaks" => tr!("v3-compose-display-tex"),
        r#""yumark""# if key == "display_breaks" => tr!("v3-compose-display-yumark"),
        r#""tex""# if key == "overfull" => tr!("v3-compose-overhang"),
        r#""tex""# => "TeX",
        r#""yumark""# => "Yumark",
        r#""ams""# => "AMS",
        r#""platex""# => "pLaTeX",
        r#""uplatex""# => "upLaTeX",
        r#""document""# => tr!("v3-compose-continuous"),
        r#""section""# => tr!("v3-compose-per-section"),
        r#""left""# => tr!("v3-compose-tag-left"),
        r#""right""# => tr!("v3-compose-tag-right"),
        "none" => tr!("v3-compose-no"),
        "protrusion" => tr!("v3-compose-protrusion"),
        "expansion" => tr!("v3-compose-expansion"),
        "microtype" => tr!("v3-compose-optical-both"),
        r#""auto""#
            if matches!(
                key,
                "overfull" | "hyphen_patterns" | "display_breaks" | "japanese"
            ) =>
        {
            tr!("v3-compose-auto")
        }
        r#""auto""# => tr!("v3-compose-inherit"),
        r#""reflow""# => tr!("v3-compose-reflow"),
        "true" if key == "ragged_bottom" => tr!("v3-compose-uneven"),
        "false" if key == "ragged_bottom" => tr!("v3-compose-even"),
        "true" => tr!("v3-compose-on"),
        "false" => tr!("v3-compose-no"),
        _ => value,
    }
}

pub(super) fn row(index: usize, m: &Method, compact: bool, cx: &Context<Panel>) -> Div {
    let mut row = h_flex()
        .gap_1()
        .w_full()
        .flex_none()
        .min_h(px(if compact { 41. } else { 46. }))
        .flex_wrap()
        .border_b_1()
        .border_color(rgb(LINE))
        .child(
            v_flex()
                .min_w(px(135.))
                .flex_1()
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(rgb(if m.changed() { GREEN } else { INK }))
                        .child(name(m.key)),
                )
                .child(label(m.key)),
        );
    let Some(active) = m.active() else {
        return row.child(label(tr!("v3-compose-code")));
    };
    for (i, &value) in m.options.iter().enumerate() {
        row = row.child(
            Button::new(format!("compose-method-{index}-{i}"))
                .small()
                .label(choice(m.key, value))
                .when(active == value, |b| b.primary())
                .on_click(cx.listener(move |s, _, w, cx| {
                    if w.has_marked_text(cx) {
                        return;
                    }
                    s.methods[index].choose(value);
                    cx.notify();
                })),
        );
    }
    row
}

impl Panel {
    pub(super) fn summary(&self) -> String {
        let mut parts = Vec::new();
        if !matches!(self.group, Group::Methods | Group::Typography) {
            parts.push(tr!("v3-compose-empty").to_owned())
        }
        for (key, title) in [
            ("line_breaks", tr!("v3-compose-lines")),
            ("page_breaks", tr!("v3-compose-pages")),
            ("display_breaks", tr!("v3-compose-displays")),
        ] {
            if let Some(mode) = engine(&self.methods, key) {
                parts.push(format!("{title}  {mode}"))
            }
        }
        if !self.methods.iter().any(|m| m.key == "layout") {
            let class = if self.methods.iter().any(|m| m.key == "lmodern") {
                tr!("v3-compose-article")
            } else {
                tr!("v3-compose-js")
            };
            parts.push(class.to_owned());
        }
        if parts.is_empty() {
            return tr!("v3-compose-code").to_owned();
        }
        parts.join("   ·   ")
    }
}
